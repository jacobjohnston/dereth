//! AI Players who talk. A real player's tell to an AI Player, a say near one that is meant for it,
//! or a fellowship line in a fellowship with one goes to Claude with the lore and persona prompt
//! and what the AI Player knows of itself and where it stands. The answer comes back on the same
//! channel in the AI Player's own words, with what it does: follow the player, wait where it is,
//! or carry on. Off unless `[ai_chat]` is on with a key. A fellow's remark (`remarks`) is asked
//! the same way, a cue in place of the player's words, and is one line said with no commands.
//!
//! Claude is asked on threads of the AI Players' own, so the world never waits on it. Each
//! conversation is sent append-only (the player's words, a `system` turn of the facts that
//! changed, Claude's own answer verbatim) so all but the newest exchange is read from the cache.
//! An Advocate's answer may first ask to look something up in the wiki (`look_up`) or find quests
//! for a level (`find_quests`): the thread searches it and asks again with what it found, at most
//! [`MOST_LOOK_UPS`] times.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};

use empyrean_entity::ObjectGuid;

use super::situation::Handles;
use super::Stage;
use crate::World;

/// The lore and persona prompt used when `[ai_chat] prompt_file` names none.
pub const BUILT_IN_PROMPT: &str = include_str!("chat_prompt.md");

/// The API version the requests are written for.
const API_VERSION: &str = "2026-10-21";
/// Threads asking Claude, and the most questions waiting at once.
const THREADS: usize = 2;
const MOST_WAITING: usize = 16;
/// Exchanges with one player kept past which the oldest are dropped, and seconds of quiet that
/// forget them.
const KEEP_EXCHANGES: usize = 12;
const DROP_EXCHANGES: usize = 6;
const FORGET_AFTER: f64 = 600.0;
/// Seconds nothing is asked after the API says it is busy, when it doesn't say how long.
const BUSY_PAUSE: f64 = 20.0;
/// Output tokens one answer may take, its thinking included, and seconds to wait for it.
const MOST_TOKENS: u32 = 4096;
const WAIT: u64 = 60;
/// The longest reply sent, and the longest line heard, in characters.
const LONGEST: usize = 200;
/// Lines a reply may run to: an ordinary AI Player's, an Advocate's.
const MOST_LINES: usize = 3;
const MOST_LINES_ADVOCATE: usize = 5;
/// Seconds between the lines of one reply.
const LINE_GAP: f64 = 1.5;
const LONGEST_HEARD: usize = 300;
/// Commands run from one answer.
const MOST_COMMANDS: usize = 4;
/// Wiki look-ups one question may make before it must be answered.
const MOST_LOOK_UPS: usize = 2;
/// What a remark is asked with, in the player's place.
const REMARK: &str = "(No one spoke to you. If something new in your events is worth a word to \
                      your fellowship, say one short line about it in your own voice; else say \
                      nothing. No commands.)";
/// Failures in a row the server reports.
const FAILING: u32 = 5;
/// Metres within which an AI Player hears a say: as far as a say carries.
const HEARS: f64 = crate::world_objects::world_object::LOCAL_BROADCAST_RANGE as f64;
/// An unnamed say is for an AI Player following the speaker this close, or else for the nearest
/// one this close with no other real player near.
const FOLLOWER: f64 = 20.0;
const CLOSE: f64 = 6.0;

/// How a player spoke to an AI Player, and so how it answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Channel {
    Tell,
    Say,
    Fellowship,
    /// Overheard in the Trade room; answered by tell.
    Trade,
    /// Overheard in the LFG room; answered by tell.
    Lfg,
}

impl Channel {
    /// A room overheard, answered once by tell, not a line said to the AI Player.
    #[must_use]
    pub const fn overheard(self) -> bool {
        matches!(self, Self::Trade | Self::Lfg)
    }
}

/// One part of a conversation: what the player said, the server's facts that came with it, or the
/// answer's content blocks as the API returned them.
#[derive(Debug, Clone, PartialEq)]
pub enum Part {
    Said(String),
    Context(String),
    Answer(serde_json::Value),
}

/// One question for the backend: the system prompt, an Advocate's briefings, and the conversation
/// oldest first, ending with what was just said and its context.
#[derive(Debug, Clone)]
pub struct Turn {
    pub system: Arc<str>,
    /// More `system` blocks, each cached an hour: the world's and the town's briefings.
    pub extra: Vec<Arc<str>>,
    pub parts: Vec<Part>,
}

/// Tokens one answer took.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Usage {
    pub input: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    pub output: u64,
}

impl Usage {
    /// As input tokens: a cache write is 1.25, a cache read 0.1, an output token 5.
    #[must_use]
    #[allow(clippy::cast_precision_loss)]
    pub fn weighed(&self) -> f64 {
        self.input as f64
            + 1.25 * self.cache_write as f64
            + 0.1 * self.cache_read as f64
            + 5.0 * self.output as f64
    }
}

/// An answer: its text (the JSON the output schema asks for), its content blocks verbatim, and
/// what it cost.
#[derive(Debug, Clone)]
pub struct Reply {
    pub text: String,
    pub content: serde_json::Value,
    pub usage: Usage,
}

/// Why there is no answer, and for how many seconds to ask nothing more (the API is busy).
#[derive(Debug, Clone)]
pub struct Failure {
    pub why: String,
    pub pause: Option<f64>,
    /// The API's HTTP status, 0 when it was not reached.
    pub status: u16,
}

impl From<String> for Failure {
    fn from(why: String) -> Self {
        Self {
            why,
            pause: None,
            status: 0,
        }
    }
}

/// What answers: Claude, or a stand-in in tests.
pub trait Backend: Send + Sync + std::fmt::Debug {
    /// # Errors
    /// Why there is no answer.
    fn answer(&self, turn: &Turn) -> Result<Reply, Failure>;
}

/// Claude, through the Messages API.
pub struct Claude {
    agent: ureq::Agent,
    key: String,
    model: String,
    /// The model takes no `system` turns: context goes in the user's turn instead.
    fold: AtomicBool,
}

impl std::fmt::Debug for Claude {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Claude")
            .field("model", &self.model)
            .finish_non_exhaustive()
    }
}

impl Claude {
    #[must_use]
    pub fn new(key: String, model: String) -> Self {
        let agent = ureq::Agent::config_builder()
            .user_agent(concat!("empyrean-server/", env!("CARGO_PKG_VERSION")))
            .timeout_global(Some(std::time::Duration::from_secs(WAIT)))
            .http_status_as_error(false)
            .build()
            .into();
        Self {
            agent,
            key,
            model,
            fold: AtomicBool::new(false),
        }
    }
}

/// The answer's shape: what to say, and the commands that do what was asked.
fn schema() -> serde_json::Value {
    serde_json::json!({
        "type": "object",
        "properties": {
            "say": {"type": "string"},
            "commands": {"type": "array", "items": super::commands::schema()}
        },
        "required": ["say", "commands"],
        "additionalProperties": false
    })
}

/// The request: the system prompt and each extra block cached an hour, the conversation's tail
/// cached as it grows, each context a `system` turn after the words it came with (or, `fold`ed,
/// inside them; after an answer, a user turn).
fn body(model: &str, turn: &Turn, fold: bool) -> serde_json::Value {
    let mut messages: Vec<serde_json::Value> = Vec::new();
    for part in &turn.parts {
        match part {
            Part::Said(s) => messages.push(serde_json::json!({"role": "user", "content": s})),
            Part::Context(c) if fold => match messages.last_mut() {
                Some(last) if last["role"] == "user" => {
                    let said = last["content"].as_str().unwrap_or_default();
                    last["content"] = format!("{said}\n\n<context>\n{c}\n</context>").into();
                }
                // After a look-up's answer: the context is the next turn.
                _ => messages.push(serde_json::json!({
                    "role": "user",
                    "content": format!("<context>\n{c}\n</context>")
                })),
            },
            // A `system` turn only after the user's words; joined to one just before it, and
            // after an answer (a look-up's), a user turn.
            Part::Context(c) => match messages.last_mut() {
                Some(last) if last["role"] == "user" => {
                    messages.push(serde_json::json!({"role": "system", "content": c}));
                }
                Some(last) if last["role"] == "system" => {
                    let had = last["content"].as_str().unwrap_or_default();
                    last["content"] = format!("{had}\n\n{c}").into();
                }
                _ => messages.push(serde_json::json!({
                    "role": "user",
                    "content": format!("<context>\n{c}\n</context>")
                })),
            },
            Part::Answer(v) => {
                messages.push(serde_json::json!({"role": "assistant", "content": v}));
            }
        }
    }
    let system: Vec<serde_json::Value> = std::iter::once(&turn.system)
        .chain(&turn.extra)
        .map(|text| {
            serde_json::json!({
                "type": "text",
                "text": &**text,
                "cache_control": {"type": "ephemeral", "ttl": "1h"}
            })
        })
        .collect();
    serde_json::json!({
        "model": model,
        "max_tokens": MOST_TOKENS,
        "cache_control": {"type": "ephemeral"},
        "system": system,
        "messages": messages,
        "output_config": {
            "effort": "low",
            "format": {"type": "json_schema", "schema": schema()}
        }
    })
}

/// The answer's text, content blocks and usage, from the API's response.
fn reply(v: &serde_json::Value) -> Result<Reply, Failure> {
    match v["stop_reason"].as_str() {
        Some("refusal") => return Err("Claude declined".to_owned().into()),
        Some("max_tokens") => {
            let out = v["usage"]["output_tokens"].as_u64().unwrap_or(0);
            return Err(format!("the answer ran too long ({out} tokens out)").into());
        }
        _ => {}
    }
    let text = v["content"]
        .as_array()
        .and_then(|blocks| {
            blocks
                .iter()
                .find(|b| b["type"] == "text")
                .and_then(|b| b["text"].as_str())
        })
        .map(str::to_owned)
        .ok_or_else(|| "the answer had no text".to_owned())?;
    let u = &v["usage"];
    let n = |k: &str| u[k].as_u64().unwrap_or(0);
    Ok(Reply {
        text,
        content: v["content"].clone(),
        usage: Usage {
            input: n("input_tokens"),
            cache_read: n("cache_read_input_tokens"),
            cache_write: n("cache_creation_input_tokens"),
            output: n("output_tokens"),
        },
    })
}

impl Backend for Claude {
    fn answer(&self, turn: &Turn) -> Result<Reply, Failure> {
        loop {
            let fold = self.fold.load(Ordering::Relaxed);
            let mut response = self
                .agent
                .post("https://api.anthropic.com/v1/messages")
                .header("content-type", "application/json")
                .header("x-api-key", &self.key)
                .header("anthropic-version", API_VERSION)
                .send(body(&self.model, turn, fold).to_string())
                .map_err(|e| format!("could not reach the Claude API: {e}"))?;
            let status = response.status().as_u16();
            if status == 429 || status == 529 {
                let pause = response
                    .headers()
                    .get("retry-after")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|s| s.trim().parse::<f64>().ok())
                    .unwrap_or(BUSY_PAUSE);
                return Err(Failure {
                    why: format!("the Claude API is busy ({status})"),
                    pause: Some(pause),
                    status,
                });
            }
            let text = response
                .body_mut()
                .read_to_string()
                .map_err(|e| format!("reading the Claude API's answer: {e}"))?;
            let v: serde_json::Value = serde_json::from_str(&text)
                .map_err(|e| format!("the Claude API answered {status}: {e}"))?;
            if status != 200 {
                let why = v["error"]["message"].as_str().unwrap_or("no message");
                if status == 400 && !fold && why.contains("role 'system' is not supported") {
                    log::warn!(
                        "AI chat: {} takes no system turns; context goes with the player's words",
                        self.model
                    );
                    self.fold.store(true, Ordering::Relaxed);
                    continue;
                }
                return Err(Failure {
                    why: format!("the Claude API answered {status}: {why}"),
                    pause: None,
                    status,
                });
            }
            return reply(&v);
        }
    }
}

struct Ask {
    bot: u32,
    player: ObjectGuid,
    channel: Channel,
    turn: Turn,
    handles: Handles,
    /// What the conversation will have sent, once answered.
    sent: HashMap<&'static str, u64>,
    events_seq: u64,
    /// The wiki passages this question adds.
    wiki: Vec<u32>,
    /// The wiki to look things up in (an Advocate's), and the passages sent before.
    index: Option<Arc<super::wiki::Index>>,
    seen: Vec<u32>,
    /// The speaker, for an Advocate's `find_quests`.
    quester: Option<Quester>,
    /// A remark of its own, unasked: one line, no commands.
    remark: bool,
}

/// A speaker's level, where they stand (map coordinates) and the quests they can't do now.
#[derive(Debug, Clone)]
struct Quester {
    level: i32,
    at: Option<(f64, f64)>,
    not_now: Vec<String>,
}

/// An answer from the backend, for the world to act on.
#[derive(Debug)]
pub(super) struct Answer {
    bot: u32,
    player: ObjectGuid,
    channel: Channel,
    result: Result<Reply, Failure>,
    /// What was said and its context, kept once answered.
    asked: Vec<Part>,
    handles: Handles,
    sent: HashMap<&'static str, u64>,
    events_seq: u64,
    wiki: Vec<u32>,
    /// Each look-up made (what was looked for, what was found), and the tokens they took.
    looked: Vec<String>,
    looking: Usage,
    remark: bool,
}

/// One AI Player's conversation with one player: append-only parts, which sections it has sent,
/// its monster handles, the last journal entry it told of.
#[derive(Debug, Default)]
struct Conversation {
    parts: Vec<Part>,
    started: f64,
    last: f64,
    sent: HashMap<&'static str, u64>,
    handles: Handles,
    events_seq: u64,
    in_flight: bool,
    /// The wiki passages it has sent.
    wiki: Vec<u32>,
}

/// What an answer asks to look up (`look_up` or `find_quests`), if it does, and its detail.
fn look_up_of(text: &str) -> Option<(String, String)> {
    let v: serde_json::Value = serde_json::from_str(text).ok()?;
    super::commands::parse(&v)
        .into_iter()
        .find(|c| c.name == "find_quests" || (c.name == "look_up" && !c.detail.trim().is_empty()))
        .map(|c| (c.name, c.detail.trim().to_owned()))
}

/// The `quests` line for `find_quests` with `detail`: its level, else the speaker's, near the
/// town it names, else the speaker.
fn quests_line(index: &super::wiki::Index, quester: Option<&Quester>, detail: &str) -> String {
    let digits: String = detail
        .chars()
        .skip_while(|c| !c.is_ascii_digit())
        .take_while(char::is_ascii_digit)
        .collect();
    let level = digits
        .parse()
        .ok()
        .or(quester.map(|q| q.level))
        .unwrap_or(1);
    let lower = detail.to_lowercase();
    let town = lower
        .find("near ")
        .map(|i| detail[i + 5..].trim().trim_end_matches(['.', '?', '!']));
    let (at, place) = match town.map(|t| (t, index.town_at(t))) {
        Some((t, Some(at))) => (Some(at), format!("near {t}")),
        Some((t, None)) => (
            quester.and_then(|q| q.at),
            format!("near the speaker (no town {t:?} known)"),
        ),
        None => (quester.and_then(|q| q.at), "near the speaker".to_owned()),
    };
    let not_now = quester.map(|q| q.not_now.as_slice()).unwrap_or_default();
    let text = super::wiki::quests_text(index, level, at, &place, |title| {
        let t = super::dossier::squash(title);
        t.len() >= 5 && not_now.iter().any(|k| k.starts_with(&t))
    });
    format!("quests: {text}")
}

/// `ask` answered, each look-up its answer makes searched and asked again with what was found;
/// the answer, the look-ups, and the tokens they took.
fn answer_looking_up(
    backend: &dyn Backend,
    ask: &mut Ask,
) -> (Result<Reply, Failure>, Vec<String>, Usage) {
    let mut looked = Vec::new();
    let mut spent = Usage::default();
    loop {
        let result = backend.answer(&ask.turn);
        let (Some(index), Ok(reply)) = (&ask.index, &result) else {
            return (result, looked, spent);
        };
        let Some((name, query)) = look_up_of(&reply.text).filter(|_| looked.len() < MOST_LOOK_UPS)
        else {
            return (result, looked, spent);
        };
        spent.input += reply.usage.input;
        spent.cache_read += reply.usage.cache_read;
        spent.cache_write += reply.usage.cache_write;
        spent.output += reply.usage.output;
        let seen: Vec<u32> = ask.seen.iter().chain(&ask.wiki).copied().collect();
        let found = (name == "look_up").then(|| super::wiki::found(index, &query, &seen));
        let mut line = match found {
            None => {
                looked.push(format!("quests {query:?}"));
                quests_line(index, ask.quester.as_ref(), &query)
            }
            Some(found) => match found {
                Some((text, ids)) => {
                    let titles: Vec<&str> = index
                        .passages
                        .iter()
                        .filter(|p| ids.contains(&p.id))
                        .map(|p| &*p.title)
                        .collect();
                    looked.push(format!("{query:?}: {}", titles.join(", ")));
                    ask.wiki.extend(ids);
                    format!("wiki (looked up {query:?}): {text}")
                }
                None => {
                    looked.push(format!("{query:?}: nothing"));
                    format!("wiki (looked up {query:?}): nothing more found")
                }
            },
        };
        if looked.len() >= MOST_LOOK_UPS {
            line.push_str("\nno more look-ups: answer now from what you have");
        }
        ask.turn.parts.push(Part::Answer(reply.content.clone()));
        ask.turn.parts.push(Part::Context(line));
    }
}

/// The world's half of the chat.
pub struct Chat {
    requests: Sender<Ask>,
    answers: Receiver<Answer>,
    waiting: usize,
    system: Arc<str>,
    /// By AI Player and player.
    conversations: HashMap<(u32, u32), Conversation>,
    /// When each player was last answered.
    last_heard: HashMap<u32, f64>,
    /// Until when nothing is asked: the API said it is busy.
    paused_until: f64,
    /// The day (UTC, days since 1970) and its tokens so far, as input tokens.
    day: u64,
    spent: f64,
    /// Today's tokens by player, as input tokens: none may spend more than a quarter of the day's.
    spent_by: HashMap<u32, f64>,
    /// Questions in a row that got no answer.
    failing: u32,
    /// Replies sent, questions that got none, and tokens (for operators).
    pub replies: u64,
    pub failures: u64,
    pub requests_made: u64,
    pub usage: Usage,
}

impl std::fmt::Debug for Chat {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Chat")
            .field("waiting", &self.waiting)
            .field("replies", &self.replies)
            .field("failures", &self.failures)
            .field("usage", &self.usage)
            .finish_non_exhaustive()
    }
}

fn settings() -> empyrean_common::master_configuration::AiChatConfiguration {
    empyrean_common::config_manager::ConfigManager::try_config()
        .map(|c| c.ai_chat.clone())
        .unwrap_or_default()
}

/// The legend for the context lines, the same for every AI Player.
const LEGEND: &str = include_str!("chat_legend.md");

/// The prompt: `[ai_chat] prompt_file`, else the built-in one, with the commands' guide. The
/// same text for every AI Player and question, so it is cached once for all.
fn system_prompt(file: &str) -> Arc<str> {
    let persona = if file.is_empty() {
        BUILT_IN_PROMPT.to_owned()
    } else {
        std::fs::read_to_string(file).unwrap_or_else(|e| {
            log::warn!("AI chat: prompt file {file}: {e}; using the built-in prompt");
            BUILT_IN_PROMPT.to_owned()
        })
    };
    Arc::from(format!(
        "{persona}\n\n{LEGEND}\n\n{}",
        super::commands::guide()
    ))
}

impl Chat {
    fn start(backend: Arc<dyn Backend>, system: Arc<str>) -> Self {
        let (requests, inbox) = channel::<Ask>();
        let (outbox, answers) = channel::<Answer>();
        let inbox = Arc::new(Mutex::new(inbox));
        for i in 0..THREADS {
            let inbox = Arc::clone(&inbox);
            let outbox = outbox.clone();
            let backend = Arc::clone(&backend);
            std::thread::Builder::new()
                .name(format!("ai-chat-{i}"))
                .spawn(move || loop {
                    let next = inbox.lock().ok().and_then(|r| r.recv().ok());
                    let Some(mut ask) = next else { break };
                    let at = ask.turn.parts.len().saturating_sub(2);
                    let (result, looked, looking) = answer_looking_up(&*backend, &mut ask);
                    let asked = ask.turn.parts.split_off(at);
                    let answer = Answer {
                        bot: ask.bot,
                        player: ask.player,
                        channel: ask.channel,
                        result,
                        asked,
                        handles: ask.handles,
                        sent: ask.sent,
                        events_seq: ask.events_seq,
                        wiki: ask.wiki,
                        looked,
                        looking,
                        remark: ask.remark,
                    };
                    if outbox.send(answer).is_err() {
                        break;
                    }
                })
                .expect("the chat thread starts");
        }
        Self {
            requests,
            answers,
            waiting: 0,
            system,
            conversations: HashMap::new(),
            last_heard: HashMap::new(),
            paused_until: 0.0,
            day: 0,
            spent: 0.0,
            spent_by: HashMap::new(),
            failing: 0,
            replies: 0,
            failures: 0,
            requests_made: 0,
            usage: Usage::default(),
        }
    }

    /// Waits up to `limit` for every question asked: for a test running on virtual time.
    pub fn wait(w: &mut World, limit: std::time::Duration) {
        let Some(c) = w.ai_players.chat.as_mut() else {
            return;
        };
        let until = std::time::Instant::now() + limit;
        let mut got = Vec::new();
        while got.len() < c.waiting {
            let left = until.saturating_duration_since(std::time::Instant::now());
            match c.answers.recv_timeout(left) {
                Ok(a) => got.push(a),
                Err(_) => break,
            }
        }
        c.waiting -= got.len();
        let pending = std::mem::take(&mut w.ai_players.chat_ready);
        w.ai_players.chat_ready = pending.into_iter().chain(got).collect();
    }

    /// The share of input tokens read from the cache, in percent.
    #[must_use]
    pub fn cached_share(&self) -> u64 {
        let all = self.usage.input + self.usage.cache_read + self.usage.cache_write;
        (self.usage.cache_read * 100).checked_div(all).unwrap_or(0)
    }
}

/// Whether AI Players can talk: switched on with a key, or a stand-in backend (tests).
#[must_use]
pub fn available(w: &World) -> bool {
    w.ai_players.chat.is_some() || w.ai_players.chat_backend.is_some() || {
        let s = settings();
        s.enabled && !key(&s).is_empty()
    }
}

fn key(s: &empyrean_common::master_configuration::AiChatConfiguration) -> String {
    if s.api_key.trim().is_empty() {
        std::env::var("ANTHROPIC_API_KEY").unwrap_or_default()
    } else {
        s.api_key.trim().to_owned()
    }
}

fn ensure(w: &mut World) -> bool {
    if w.ai_players.chat.is_some() {
        return true;
    }
    let s = settings();
    let backend: Arc<dyn Backend> = if let Some(b) = w.ai_players.chat_backend.clone() {
        b
    } else {
        let key = key(&s);
        if !s.enabled || key.is_empty() {
            return false;
        }
        Arc::new(Claude::new(key, s.model.clone()))
    };
    w.ai_players.chat = Some(Chat::start(backend, system_prompt(&s.prompt_file)));
    true
}

fn now(w: &World) -> f64 {
    super::now(w)
}

/// AI Player `bot` is spoken to by real player `player`: asks Claude what it says. Answers
/// whether it will answer (else the caller says it can't).
pub fn heard(
    w: &mut World,
    bot: ObjectGuid,
    player: ObjectGuid,
    channel: Channel,
    text: &str,
) -> bool {
    heard_together(w, bot, player, channel, text, false)
}

/// As [`heard`]; `together` when several AI Players hear the same line at once (a fellowship
/// line to all of them), which counts once against the speaker's pace.
fn heard_together(
    w: &mut World,
    bot: ObjectGuid,
    player: ObjectGuid,
    channel: Channel,
    text: &str,
    together: bool,
) -> bool {
    if super::activity::on() {
        let from = super::name_of(w, player).unwrap_or_default();
        super::activity::note(
            w,
            bot.full(),
            "heard",
            &format!("{channel:?} from {from}: {text}"),
        );
    }
    // A fellowship control word is done at once, on the server.
    if super::control::quick(w, bot, player, channel, text) {
        return true;
    }
    if !available(w) || super::is_ai_player(w, player.full()) {
        return false;
    }
    // Spoken to, a town AI Player stops and listens.
    if !channel.overheard() {
        let now = now(w);
        super::schedule::pause(w, bot.full(), player, now);
    }
    let ready = w
        .ai_players
        .bots
        .get(&bot.full())
        .is_some_and(|b| b.stage == Stage::InWorld && b.placed);
    if !ready || !ensure(w) {
        return false;
    }
    if !spendable(w, player) {
        return false;
    }
    let now = now(w);
    let every = f64::from(settings().per_player_seconds);
    let Some(c) = w.ai_players.chat.as_mut() else {
        return false;
    };
    let key = (bot.full(), player.full());
    let busy = c.conversations.get(&key).is_some_and(|v| v.in_flight);
    if busy
        || c.last_heard
            .get(&player.full())
            .is_some_and(|t| now - *t < every && !(together && (now - *t).abs() < f64::EPSILON))
    {
        // Talking too fast: this line goes unanswered, but the AI Player still heard it.
        super::activity::note(
            w,
            bot.full(),
            "not asked",
            "an answer is due, or the player talks too fast",
        );
        return true;
    }
    if now < c.paused_until {
        super::activity::note(w, bot.full(), "not asked", "Claude is paused after failing");
        if !channel.overheard() {
            unanswered(w, bot.full(), player);
        }
        return true;
    }
    c.last_heard.insert(player.full(), now);
    if let Some(f) = w
        .ai_players
        .bots
        .get_mut(&bot.full())
        .and_then(|b| b.fellow.as_mut())
        .filter(|f| f.follow == player)
    {
        f.active_at = Some(now);
    }
    ask(w, bot, player, channel, &clean(text), false)
}

/// Whether a question for `player` may be asked: today's tokens and their share of them not spent,
/// and room in the queue.
fn spendable(w: &mut World, player: ObjectGuid) -> bool {
    let limit = w
        .ai_players
        .chat_token_limit
        .unwrap_or_else(|| settings().daily_token_limit);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let today = (w.now.unix_time / 86_400.0) as u64;
    let Some(c) = w.ai_players.chat.as_mut() else {
        return false;
    };
    if c.day != today {
        c.day = today;
        c.spent = 0.0;
        c.spent_by.clear();
    }
    #[allow(clippy::cast_precision_loss)]
    if limit > 0 && c.spent >= limit as f64 {
        if c.spent.is_finite() {
            log::warn!(
                "AI chat: today's {limit} tokens are spent; AI Players don't answer until tomorrow (UTC)"
            );
            // Logged once a day.
            c.spent = f64::INFINITY;
            super::reports::by_server(
                w,
                "limit",
                &format!(
                    "Today's AI chat token limit ({limit}) is spent; AI Players don't answer until tomorrow (UTC)."
                ),
            );
        }
        return false;
    }
    #[allow(clippy::cast_precision_loss)]
    if limit > 0 && c.spent_by.get(&player.full()).copied().unwrap_or(0.0) >= limit as f64 / 4.0 {
        return false;
    }
    c.waiting < MOST_WAITING
}

/// Asks Claude what AI Player `bot` says to `player`, after `said` (a player's words, or a remark's
/// cue), as the next exchange of their conversation.
fn ask(
    w: &mut World,
    bot: ObjectGuid,
    player: ObjectGuid,
    channel: Channel,
    said: &str,
    remark: bool,
) -> bool {
    let now = now(w);
    let key = (bot.full(), player.full());
    let Some(c) = w.ai_players.chat.as_mut() else {
        return false;
    };
    c.conversations
        .retain(|_, v| v.in_flight || now - v.last < FORGET_AFTER);
    let mut talk = c
        .conversations
        .remove(&key)
        .unwrap_or_else(|| Conversation {
            started: now,
            ..Conversation::default()
        });
    talk.last = now;
    let (context, sent, events_seq, wiki) = context(w, bot, player, channel, &mut talk, said);
    if super::activity::on() {
        super::activity::note(
            w,
            bot.full(),
            "asked Claude",
            &format!("said: {said}\ncontext: {context}"),
        );
    }
    let Some(c) = w.ai_players.chat.as_mut() else {
        return false;
    };
    let mut parts = talk.parts.clone();
    parts.push(Part::Said(said.to_owned()));
    parts.push(Part::Context(context));
    let system = Arc::clone(&c.system);
    let extra = super::knowledge::blocks(w, bot.full());
    let turn = Turn {
        system,
        extra,
        parts,
    };
    let handles = talk.handles.clone();
    let index = super::advocates::is(w, bot)
        .then(|| super::wiki::ready(w))
        .flatten();
    let seen = talk.wiki.clone();
    let quester = index.as_ref().map(|_| Quester {
        level: w.objects.get(player).and_then(|o| o.level()).unwrap_or(1),
        at: w
            .objects
            .get(player)
            .and_then(|o| o.location())
            .map(|p| super::map_coords(&p)),
        not_now: super::dossier::not_now(w, player),
    });
    let Some(c) = w.ai_players.chat.as_mut() else {
        return false;
    };
    talk.in_flight = true;
    c.waiting += 1;
    let asked = c
        .requests
        .send(Ask {
            bot: bot.full(),
            player,
            channel,
            turn,
            handles,
            sent,
            events_seq,
            wiki,
            index,
            seen,
            quester,
            remark,
        })
        .is_ok();
    if !asked {
        c.waiting -= 1;
        talk.in_flight = false;
    }
    c.conversations.insert(key, talk);
    asked
}

/// AI Player `bot` remarks to its fellowship, unasked, on what just happened, as part of its
/// conversation with `player`: asked only when Claude is free to answer and the day's tokens allow.
/// Answers whether it was asked.
pub fn remark(w: &mut World, bot: ObjectGuid, player: ObjectGuid) -> bool {
    if !available(w) || !ensure(w) || !spendable(w, player) {
        return false;
    }
    let key = (bot.full(), player.full());
    let free = w.ai_players.chat.as_ref().is_some_and(|c| {
        now(w) >= c.paused_until && c.conversations.get(&key).is_none_or(|t| !t.in_flight)
    });
    free && ask(w, bot, player, Channel::Fellowship, REMARK, true)
}

/// Whether `player` is talking with AI Player `bot`: spoke to any AI Player within `quiet`
/// seconds, or is waiting on or hearing its answer.
#[must_use]
pub fn talking(w: &World, bot: ObjectGuid, player: ObjectGuid, quiet: f64) -> bool {
    let saying = w
        .ai_players
        .bots
        .get(&bot.full())
        .is_some_and(|b| !b.lines.is_empty());
    saying
        || w.ai_players.chat.as_ref().is_some_and(|c| {
            c.last_heard
                .get(&player.full())
                .is_some_and(|t| now(w) - *t < quiet)
                || c.conversations
                    .get(&(bot.full(), player.full()))
                    .is_some_and(|t| t.in_flight)
        })
}

/// The monster handles of AI Player `bot`'s conversation with `player`, if they are talking.
#[must_use]
pub fn handles(w: &World, bot: ObjectGuid, player: ObjectGuid) -> Option<Handles> {
    w.ai_players
        .chat
        .as_ref()?
        .conversations
        .get(&(bot.full(), player.full()))
        .map(|t| t.handles.clone())
}

/// The player's words as sent: one line, no control characters, 300 characters at most.
fn clean(text: &str) -> String {
    text.chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .take(LONGEST_HEARD)
        .collect::<String>()
        .trim()
        .to_owned()
}

/// An answer's words as safe to say: one line, no control characters, no leading `@` or `/` (a
/// command to the server), no links.
#[must_use]
pub fn clean_speech(text: &str) -> String {
    let line: String = text
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect();
    let words: Vec<&str> = line
        .split_whitespace()
        .filter(|t| {
            let t = t.to_lowercase();
            !(t.contains("http://") || t.contains("https://") || t.contains("www."))
        })
        .collect();
    words
        .join(" ")
        .trim_start_matches(|c: char| c == '@' || c == '/' || c.is_whitespace())
        .trim_end()
        .to_owned()
}

/// Whether `text` holds a word the world's taboo table bans (as in a character's name).
#[must_use]
pub fn taboo(w: &World, text: &str) -> bool {
    let Some(table) = w.dats.portal_dat().try_taboo_table() else {
        return false;
    };
    let words: String = text
        .to_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect();
    dereth_rules::taboo::contains_taboo_word(
        table,
        &dereth_primitives::text::cp1252::Cp1252,
        &words,
    )
}

/// What an AI Player says of Claude's `say`: lines of at most 200 characters, at most `most` of
/// them, each cleaned; nothing when empty or taboo.
fn safe_say(w: &World, say: &str, most: usize) -> Vec<String> {
    let text = clean_speech(say);
    if text.is_empty() || taboo(w, &text) {
        return Vec::new();
    }
    split_reply(&text, LONGEST, most)
        .into_iter()
        .map(|l| clean_speech(&l))
        .filter(|l| !l.is_empty())
        .collect()
}

/// `text` in lines of at most `width` characters: whole sentences where they fit, else broken at
/// a clause mark, else at a space, never inside a word; at most `most` lines, the rest dropped.
#[must_use]
pub fn split_reply(text: &str, width: usize, most: usize) -> Vec<String> {
    let len = |s: &str| s.chars().count();
    // Sentences, each with its closing mark.
    let mut sentences: Vec<String> = Vec::new();
    let mut cur = String::new();
    let chars: Vec<char> = text.chars().collect();
    for (i, c) in chars.iter().enumerate() {
        cur.push(*c);
        let end =
            matches!(c, '.' | '!' | '?') && chars.get(i + 1).is_none_or(|n| n.is_whitespace());
        if end {
            sentences.push(cur.trim().to_owned());
            cur.clear();
        }
    }
    if !cur.trim().is_empty() {
        sentences.push(cur.trim().to_owned());
    }
    // A sentence too long for a line, in pieces: at clause marks, then at spaces.
    let mut pieces: Vec<String> = Vec::new();
    for s in sentences {
        if len(&s) <= width {
            pieces.push(s);
            continue;
        }
        let mut rest = s.as_str();
        while len(rest) > width {
            let head: String = rest.chars().take(width).collect();
            let cut = head
                .rfind([',', ';', ':'])
                .map(|i| i + 1)
                .filter(|i| *i > width / 3)
                .or_else(|| head.rfind(' '))
                .filter(|i| *i > 0)
                .unwrap_or(head.len());
            pieces.push(rest[..cut].trim().to_owned());
            rest = rest[cut..].trim_start();
        }
        if !rest.is_empty() {
            pieces.push(rest.to_owned());
        }
    }
    // Whole pieces to a line while they fit.
    let mut lines: Vec<String> = Vec::new();
    for p in pieces {
        match lines.last_mut() {
            Some(l) if len(l) + 1 + len(&p) <= width => {
                l.push(' ');
                l.push_str(&p);
            }
            _ => lines.push(p),
        }
    }
    lines.truncate(most);
    lines
}

/// The facts for this question: `now`, then each section new or changed since the conversation
/// last sent it, then the journal's new entries, then for an Advocate the wiki passages found for
/// the question. Answers the text, what will have been sent, the last journal entry told of, and
/// the wiki passages added.
fn context(
    w: &mut World,
    bot: ObjectGuid,
    player: ObjectGuid,
    channel: Channel,
    talk: &mut Conversation,
    said: &str,
) -> (String, HashMap<&'static str, u64>, u64, Vec<u32>) {
    let mut lines = vec![format!(
        "now: {} via {}",
        super::journal::stamp(now(w), talk.started),
        how(channel)
    )];
    let mut sent = talk.sent.clone();
    for (key, value) in super::situation::sections(w, bot, player, &mut talk.handles, said) {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        value.hash(&mut h);
        let h = h.finish();
        // The speaker's dossier (`them...`) is sent again whenever it changes.
        let once = matches!(key, "world" | "me");
        match sent.get(key) {
            Some(_) if once => continue,
            Some(old) if *old == h => continue,
            None if value == "none" => continue,
            _ => {}
        }
        sent.insert(key, h);
        lines.push(format!("{key}: {value}"));
    }
    if channel.overheard() {
        if let Some(ad) = w
            .ai_players
            .ad_readings
            .remove(&(bot.full(), player.full()))
        {
            lines.push(format!("ad: {ad}"));
        }
    }
    let (events, seq) = super::journal::since(w, bot.full(), talk.events_seq, talk.started);
    if !events.is_empty() {
        lines.push(format!("events: {}", events.join("; ")));
    }
    let mut wiki = Vec::new();
    if super::advocates::is(w, bot) {
        let before = talk.parts.iter().rev().find_map(|p| match p {
            Part::Said(s) => Some(s.as_str()),
            _ => None,
        });
        if let Some((text, ids)) = super::wiki::section(w, said, before, &talk.wiki) {
            lines.push(format!("wiki: {text}"));
            wiki = ids;
        }
        if let Some(text) = super::spells::section(w, said) {
            lines.push(format!("spells: {text}"));
        }
        if let Some(text) = super::routes::section(w, player, said, before) {
            lines.push(format!("routes: {text}"));
        }
    }
    (lines.join("\n"), sent, seq, wiki)
}

/// A say by real player `speaker`: answered by the AI Player it names within earshot, else one
/// following them close by, else the nearest one standing close when no other real player is near.
pub fn overheard(w: &mut World, speaker: ObjectGuid, text: &str) {
    if super::is_ai_player(w, speaker.full()) {
        return;
    }
    let Some(at) = w.objects.get(speaker).and_then(|o| o.location()) else {
        return;
    };
    let mut near: Vec<(ObjectGuid, f64)> = super::bots_in_world(w)
        .into_iter()
        .filter_map(|b| {
            let l = w.objects.get(b)?.location()?;
            let d = metres(&at, &l)?;
            (d <= HEARS).then_some((b, d))
        })
        .collect();
    near.sort_by(|a, b| a.1.total_cmp(&b.1));
    let named = near
        .iter()
        .find(|(b, _)| names_it(w, *b, text))
        .map(|(b, _)| *b);
    let following = || {
        near.iter()
            .find(|(b, d)| {
                *d <= FOLLOWER
                    && w.ai_players
                        .bots
                        .get(&b.full())
                        .and_then(|x| x.fellow.as_ref())
                        .is_some_and(|f| f.follow == speaker)
            })
            .map(|(b, _)| *b)
    };
    let alone_with = || {
        let others = super::real_players_online(w).into_iter().any(|p| {
            p != speaker
                && w.objects
                    .get(p)
                    .and_then(|o| o.location())
                    .and_then(|l| metres(&at, &l))
                    .is_some_and(|d| d <= CLOSE * 2.0)
        });
        near.first()
            .filter(|(_, d)| *d <= CLOSE && !others)
            .map(|(b, _)| *b)
    };
    if let Some(bot) = named.or_else(following).or_else(alone_with) {
        heard(w, bot, speaker, Channel::Say, text);
    }
}

/// A fellowship line from real player `speaker`: answered by the fellowship's AI Player it names,
/// else its only one.
pub fn fellowship_line(w: &mut World, speaker: ObjectGuid, members: &[ObjectGuid], text: &str) {
    if super::is_ai_player(w, speaker.full()) {
        return;
    }
    let bots: Vec<ObjectGuid> = members
        .iter()
        .copied()
        .filter(|m| super::is_ai_player(w, m.full()))
        .collect();
    if let Some(bot) = bots.iter().copied().find(|b| names_it(w, *b, text)) {
        heard(w, bot, speaker, Channel::Fellowship, text);
        return;
    }
    if bots.len() == 1 {
        heard(w, bots[0], speaker, Channel::Fellowship, text);
        return;
    }
    // To the whole fellowship: every AI Player in it hears it, and does what it asks of them; the
    // one nearest the speaker answers the talk, the rest only when they have their own part.
    let Some(at) = w.objects.get(speaker).and_then(|o| o.location()) else {
        return;
    };
    let mut by_distance: Vec<(f64, ObjectGuid)> = bots
        .iter()
        .map(|b| {
            let d = w
                .objects
                .get(*b)
                .and_then(|o| o.location())
                .and_then(|l| metres(&at, &l))
                .unwrap_or(f64::INFINITY);
            (d, *b)
        })
        .collect();
    by_distance.sort_by(|a, b| a.0.total_cmp(&b.0));
    for (i, (_, bot)) in by_distance.into_iter().enumerate() {
        let line = if i == 0 {
            format!("[to all; you answer] {text}")
        } else {
            format!("[to all; another answers: say nothing unless asked, but obey] {text}")
        };
        heard_together(w, bot, speaker, Channel::Fellowship, &line, true);
    }
}

/// Whether `text` names AI Player `bot`: the first word of its name, as a word.
fn names_it(w: &World, bot: ObjectGuid, text: &str) -> bool {
    let Some(name) = crate::world_objects::player::player_name(w, bot) else {
        return false;
    };
    let name = name.trim_start_matches(super::MARKER).to_lowercase();
    // An Advocate answers to either word of `Advocate <name>`.
    let called: Vec<&str> = if super::advocates::named(&name.replace("advocate ", "Advocate ")) {
        name.split_whitespace().take(2).collect()
    } else {
        name.split_whitespace().take(1).collect()
    };
    !called.is_empty()
        && text
            .to_lowercase()
            .split(|c: char| !c.is_alphanumeric() && c != '\'' && c != '-')
            .any(|word| called.contains(&word))
}

pub(super) fn metres(a: &empyrean_entity::Position, b: &empyrean_entity::Position) -> Option<f64> {
    if a.indoors() != b.indoors() && a.landblock() != b.landblock() {
        return None;
    }
    let (ga, gb) = (super::walk::global(a), super::walk::global(b));
    let (dx, dy, dz) = (ga[0] - gb[0], ga[1] - gb[1], ga[2] - gb[2]);
    Some(f64::from(dereth_primitives::num::math::hypotf(
        dereth_primitives::num::math::hypotf(dx, dy),
        dz,
    )))
}

fn how(channel: Channel) -> &'static str {
    match channel {
        Channel::Tell => "tell",
        Channel::Say => "say",
        Channel::Fellowship => "fellowship",
        Channel::Trade => "trade channel (overheard, not said to you)",
        Channel::Lfg => "LFG channel (overheard, not said to you)",
    }
}

/// The answers come back: each AI Player says its piece and does what it said it would.
pub fn take_answers(w: &mut World) {
    let Some(c) = w.ai_players.chat.as_mut() else {
        return;
    };
    let mut got: Vec<Answer> = std::mem::take(&mut w.ai_players.chat_ready);
    let mut fresh: Vec<Answer> = c.answers.try_iter().collect();
    c.waiting = c.waiting.saturating_sub(fresh.len());
    got.append(&mut fresh);
    for a in got {
        answer(w, a);
    }
}

/// The player is told AI Player `bot` doesn't answer, so they aren't left wondering.
fn unanswered(w: &mut World, bot: u32, player: ObjectGuid) {
    let name =
        crate::world_objects::player::player_name(w, ObjectGuid::new(bot)).unwrap_or_default();
    if let Some(s) = crate::managers::player_manager::player_session(w, player) {
        crate::network::chat_packet::send_server_message(
            w,
            Some(s),
            &format!("{name} doesn't answer right now."),
            empyrean_entity::enums::ChatMessageType::Broadcast,
        );
    }
}

fn answer(w: &mut World, a: Answer) {
    if super::activity::on() {
        match &a.result {
            Ok(r) => {
                let u = r.usage;
                super::activity::note(
                    w,
                    a.bot,
                    "Claude answered",
                    &format!(
                        "{} (tokens: {} in, {} cache read, {} cache written, {} out)",
                        r.text, u.input, u.cache_read, u.cache_write, u.output
                    ),
                );
            }
            Err(f) => super::activity::note(w, a.bot, "Claude failed", &f.why),
        }
        for l in &a.looked {
            super::activity::note(w, a.bot, "looked up", l);
        }
    }
    let now = now(w);
    let Some(c) = w.ai_players.chat.as_mut() else {
        return;
    };
    c.requests_made += 1 + a.looked.len() as u64;
    let l = a.looking;
    c.usage.input += l.input;
    c.usage.cache_read += l.cache_read;
    c.usage.cache_write += l.cache_write;
    c.usage.output += l.output;
    c.spent += l.weighed();
    *c.spent_by.entry(a.player.full()).or_default() += l.weighed();
    let key = (a.bot, a.player.full());
    if let Some(talk) = c.conversations.get_mut(&key) {
        talk.in_flight = false;
    }
    let parsed = match a.result {
        Ok(reply) => {
            let u = reply.usage;
            c.usage.input += u.input;
            c.usage.cache_read += u.cache_read;
            c.usage.cache_write += u.cache_write;
            c.usage.output += u.output;
            c.spent += u.weighed();
            *c.spent_by.entry(a.player.full()).or_default() += u.weighed();
            c.failing = 0;
            serde_json::from_str::<serde_json::Value>(&reply.text)
                .map(|v| (v, reply.content))
                .map_err(|e| format!("not the answer's shape: {e}"))
        }
        Err(f) => {
            if let Some(p) = f.pause {
                c.paused_until = c.paused_until.max(now + p);
            }
            c.failing += 1;
            let failing = c.failing;
            if matches!(f.status, 401 | 403) {
                super::reports::by_server(
                    w,
                    "key",
                    &format!("The Claude API refused the AI chat key ({}).", f.status),
                );
            } else if failing >= FAILING {
                super::reports::by_server(
                    w,
                    "failing",
                    &format!("The Claude API failed {failing} times in a row: {}", f.why),
                );
            }
            Err(f.why)
        }
    };
    let Some(c) = w.ai_players.chat.as_mut() else {
        return;
    };
    let (v, content) = match parsed {
        Ok(v) => v,
        Err(e) => {
            log::warn!("AI chat: no answer for {:#x}: {e}", a.bot);
            c.failures += 1;
            if !a.channel.overheard() && !a.remark {
                unanswered(w, a.bot, a.player);
            }
            return;
        }
    };
    c.replies += 1;
    if let Some(talk) = c.conversations.get_mut(&key) {
        talk.parts.extend(a.asked);
        talk.parts.push(Part::Answer(content));
        talk.sent = a.sent;
        talk.events_seq = a.events_seq;
        talk.wiki.extend(a.wiki);
        if talk.parts.len() > KEEP_EXCHANGES * 3 {
            // The oldest dropped, from a question on: the next context is told in full again.
            let cut = (DROP_EXCHANGES * 3..talk.parts.len())
                .find(|i| matches!(talk.parts[*i], Part::Said(_)))
                .unwrap_or(talk.parts.len());
            talk.parts.drain(..cut);
            talk.sent.clear();
            talk.events_seq = 0;
            talk.wiki.clear();
        }
    }
    let most = if a.channel.overheard() || a.remark {
        1
    } else if super::advocates::is(w, ObjectGuid::new(a.bot)) {
        MOST_LINES_ADVOCATE
    } else {
        MOST_LINES
    };
    let say = safe_say(w, v["say"].as_str().unwrap_or_default(), most);
    let commands = super::commands::parse(&v);
    let Some(b) = w.ai_players.bots.get(&a.bot) else {
        return;
    };
    if b.stage != Stage::InWorld {
        return;
    }
    // The first line at once, the rest after it, a moment apart.
    let mut lines = say.into_iter();
    if let Some(first) = lines.next() {
        speak(w, a.bot, a.player, a.channel, &first);
    }
    if let Some(b) = w.ai_players.bots.get_mut(&a.bot) {
        for (k, line) in lines.enumerate() {
            #[allow(clippy::cast_precision_loss)]
            let at = now + LINE_GAP * (k + 1) as f64;
            b.lines.push_back((at, a.player, a.channel, line));
        }
    }
    // A room overheard is only answered; a remark only said.
    if a.channel.overheard() || a.remark {
        return;
    }
    for cmd in commands
        .iter()
        .filter(|c| c.name != "look_up" && c.name != "find_quests")
        .take(MOST_COMMANDS)
    {
        // What it couldn't do, said after the reply.
        if let Some(line) = super::commands::run(w, a.bot, a.player, cmd, &a.handles, now) {
            if let Some(b) = w.ai_players.bots.get_mut(&a.bot) {
                let at = b.lines.back().map_or(now, |l| l.0) + LINE_GAP;
                b.lines.push_back((at, a.player, a.channel, line));
            }
        }
    }
}

/// Each AI Player says the next line of a reply when its time comes; lines for a player gone
/// offline are dropped.
pub fn say_lines(w: &mut World) {
    let now = now(w);
    let due: Vec<(u32, ObjectGuid, Channel, String)> = w
        .ai_players
        .bots
        .iter_mut()
        .filter_map(|(id, b)| {
            let (at, ..) = b.lines.front()?;
            if *at > now {
                return None;
            }
            let (_, p, c, t) = b.lines.pop_front()?;
            Some((*id, p, c, t))
        })
        .collect();
    for (id, player, channel, text) in due {
        if crate::managers::player_manager::get_online_player(w, player.full()).is_some() {
            speak(w, id, player, channel, &text);
        } else if let Some(b) = w.ai_players.bots.get_mut(&id) {
            b.lines.clear();
        }
    }
}

/// AI Player `id` says `text` to `player` the way it was spoken to, through its client's own
/// messages.
pub(super) fn speak(w: &mut World, id: u32, player: ObjectGuid, channel: Channel, text: &str) {
    if super::activity::on() {
        let to = super::name_of(w, player).unwrap_or_default();
        super::activity::note(w, id, "said", &format!("{channel:?} to {to}: {text}"));
    }
    match channel {
        Channel::Tell | Channel::Trade | Channel::Lfg => {
            // The bare name: an admin's shown name carries a `+` its own name lacks.
            let Some(name) = super::name_of(w, player) else {
                return;
            };
            super::walk::send(
                w,
                id,
                &dereth_protocol::comms::CommunicationTalkDirectByName {
                    message: text.to_owned(),
                    target_name: name,
                },
            );
        }
        Channel::Say => super::walk::send(
            w,
            id,
            &dereth_protocol::comms::CommunicationTalk {
                message: text.to_owned(),
            },
        ),
        Channel::Fellowship => super::walk::send(
            w,
            id,
            &dereth_protocol::comms::CommunicationChannelBroadcast {
                channel: u32::try_from(empyrean_entity::enums::Channel::Fellow.0).unwrap_or(0x800),
                message: text.to_owned(),
            },
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_reply_splits_at_sentences_then_clauses_then_spaces() {
        let s = "The forge is east of the lifestone. ".repeat(12);
        let lines = split_reply(s.trim(), 200, 3);
        assert_eq!(lines.len(), 3);
        for l in &lines {
            assert!(l.chars().count() <= 200 && l.ends_with('.'), "{l}");
        }
        let long = format!(
            "{}, and then {}",
            "word ".repeat(30).trim(),
            "more ".repeat(40).trim()
        );
        let lines = split_reply(&long, 200, 5);
        assert!(lines.len() >= 2 && lines[0].ends_with(','), "{lines:?}");
        let words: Vec<&str> = long.split_whitespace().collect();
        for l in &lines {
            assert!(l.chars().count() <= 200);
            for w in l.split_whitespace() {
                assert!(words.contains(&w), "no word cut: {w}");
            }
        }
        assert_eq!(split_reply("Hi.", 200, 3), vec!["Hi."]);
        // A sentence that would open a line with a command loses it, as `safe_say` cleans each.
        let first = format!("{}.", "word ".repeat(38).trim());
        let lines = split_reply(&format!("{first} @teleloc 0 0 0 now."), 200, 3);
        assert_eq!(lines[1], "@teleloc 0 0 0 now.");
        assert_eq!(clean_speech(&lines[1]), "teleloc 0 0 0 now.");
        assert!(split_reply("", 200, 3).is_empty());
    }

    #[test]
    fn the_request_caches_the_prompt_an_hour_and_replays_answers_verbatim() {
        let answer = serde_json::json!([
            {"type": "thinking", "thinking": "", "signature": "abc"},
            {"type": "text", "text": "{\"say\":\"Hi\",\"commands\":[]}"}
        ]);
        let turn = Turn {
            system: Arc::from("persona"),
            extra: Vec::new(),
            parts: vec![
                Part::Said("hello".into()),
                Part::Context("now: T+0 via tell".into()),
                Part::Answer(answer.clone()),
                Part::Said("me: level 99".into()),
                Part::Context("now: T+1 via tell".into()),
            ],
        };
        let b = body("claude-haiku-5-5", &turn, false);
        assert_eq!(b["cache_control"]["type"], "ephemeral");
        assert_eq!(b["system"][0]["cache_control"]["ttl"], "1h");
        assert_eq!(b["system"][0]["text"], "persona");
        assert_eq!(b["system"].as_array().map(Vec::len), Some(1));
        assert!(b.get("thinking").is_none());
        assert_eq!(b["output_config"]["effort"], "low");
        let roles: Vec<&str> = b["messages"]
            .as_array()
            .map(|m| m.iter().filter_map(|x| x["role"].as_str()).collect())
            .unwrap_or_default();
        assert_eq!(roles, ["user", "system", "assistant", "user", "system"]);
        assert_eq!(b["messages"][2]["content"], answer);
        assert_eq!(b["messages"][3]["content"], "me: level 99");

        // Without system turns, the context rides inside the user's.
        let f = body("claude-haiku-5-5", &turn, true);
        let roles: Vec<&str> = f["messages"]
            .as_array()
            .map(|m| m.iter().filter_map(|x| x["role"].as_str()).collect())
            .unwrap_or_default();
        assert_eq!(roles, ["user", "assistant", "user"]);
        assert_eq!(
            f["messages"][0]["content"],
            "hello\n\n<context>\nnow: T+0 via tell\n</context>"
        );
    }

    #[test]
    fn find_quests_takes_a_level_and_a_town_else_the_speaker_s() {
        let quest = |title: &str, level: &str| super::super::wiki::Quest {
            title: title.into(),
            level: level.into(),
            max_xp: None,
            kind: String::new(),
            era: "launch".into(),
        };
        let towns = HashMap::from([
            (
                "Holtburg".to_owned(),
                super::super::wiki::Town {
                    quests: vec![quest("Low One", "5+"), quest("Mid One", "50+")],
                    dungeons: Vec::new(),
                },
            ),
            (
                "Arwic".to_owned(),
                super::super::wiki::Town {
                    quests: vec![quest("Arwic Mid", "50+")],
                    dungeons: Vec::new(),
                },
            ),
        ]);
        let index =
            super::super::wiki::Index::build(&b""[..], towns, dereth_primitives::era::EraId::Eor);
        let me = Quester {
            level: 10,
            at: index.town_at("Holtburg"),
            not_now: vec!["lowone".into()],
        };
        let mine = quests_line(&index, Some(&me), "");
        assert!(
            mine.starts_with("quests: quests for level 10 near the speaker"),
            "{mine}"
        );
        assert!(
            !mine.contains("Low One") && !mine.contains("Mid One"),
            "{mine}"
        );
        let there = quests_line(&index, Some(&me), "level 60 near Arwic?");
        assert!(there.contains("level 60 near Arwic"), "{there}");
        assert!(there.find("Arwic Mid") < there.find("Mid One"), "{there}");
        let nowhere = quests_line(&index, Some(&me), "near Atlantis");
        assert!(nowhere.contains("no town \"Atlantis\" known"), "{nowhere}");
    }

    #[test]
    fn a_look_up_s_context_after_an_answer_is_a_user_turn() {
        let turn = Turn {
            system: Arc::from("persona"),
            extra: Vec::new(),
            parts: vec![
                Part::Said("who is the snowman".into()),
                Part::Context("now: T+0".into()),
                Part::Context("more".into()),
                Part::Answer(serde_json::json!("look it up")),
                Part::Context("wiki: snowman".into()),
            ],
        };
        let b = body("claude-haiku-5-5", &turn, false);
        let roles: Vec<&str> = b["messages"]
            .as_array()
            .map(|m| m.iter().filter_map(|x| x["role"].as_str()).collect())
            .unwrap_or_default();
        assert_eq!(roles, ["user", "system", "assistant", "user"]);
        assert_eq!(b["messages"][1]["content"], "now: T+0\n\nmore");
        assert_eq!(
            b["messages"][3]["content"],
            "<context>\nwiki: snowman\n</context>"
        );
    }

    #[test]
    fn an_advocate_s_briefings_are_two_more_cached_blocks_after_the_shared_one() {
        let turn = Turn {
            system: Arc::from("persona"),
            extra: vec![Arc::from("the world"), Arc::from("the town")],
            parts: vec![Part::Said("hi".into()), Part::Context("now: T+0".into())],
        };
        let b = body("claude-haiku-5-5", &turn, false);
        let system = b["system"].as_array().expect("blocks");
        let texts: Vec<&str> = system.iter().filter_map(|x| x["text"].as_str()).collect();
        assert_eq!(texts, ["persona", "the world", "the town"]);
        for x in system {
            assert_eq!(x["cache_control"]["type"], "ephemeral");
            assert_eq!(x["cache_control"]["ttl"], "1h");
        }
        // With the automatic breakpoint, four in all: the most the API takes.
        assert_eq!(b["cache_control"]["type"], "ephemeral");
    }

    #[test]
    fn a_reply_keeps_its_content_and_usage() {
        let v = serde_json::json!({
            "stop_reason": "end_turn",
            "content": [{"type": "thinking", "thinking": ""}, {"type": "text", "text": "{}"}],
            "usage": {"input_tokens": 10, "cache_read_input_tokens": 1000,
                      "cache_creation_input_tokens": 100, "output_tokens": 20}
        });
        let r = reply(&v).expect("a reply");
        assert_eq!(r.text, "{}");
        assert_eq!(r.content, v["content"]);
        assert_eq!(r.usage.cache_read, 1000);
        assert!((r.usage.weighed() - (10.0 + 125.0 + 100.0 + 100.0)).abs() < 1e-9);
        let refused = serde_json::json!({"stop_reason": "refusal", "content": []});
        assert!(reply(&refused).is_err());
    }

    #[test]
    fn an_answer_has_room_to_think_and_says_what_it_spent_when_cut_off() {
        let turn = Turn {
            system: Arc::from("persona"),
            extra: Vec::new(),
            parts: vec![Part::Said("the way to the Obsidian Plains?".into())],
        };
        let b = body("claude-haiku-5-5", &turn, false);
        assert_eq!(b["max_tokens"], 4096);
        let cut = serde_json::json!({
            "stop_reason": "max_tokens",
            "content": [{"type": "thinking", "thinking": ""}, {"type": "text", "text": "{\"say\":\"Walk"}],
            "usage": {"input_tokens": 2, "output_tokens": 4096}
        });
        let why = reply(&cut).expect_err("cut off").why;
        assert_eq!(why, "the answer ran too long (4096 tokens out)");
    }

    #[test]
    fn speech_never_starts_a_command_or_carries_a_link() {
        assert_eq!(
            clean_speech("@teleloc 0x7D640013 1 2 3"),
            "teleloc 0x7D640013 1 2 3"
        );
        assert_eq!(clean_speech(" @die"), "die");
        assert_eq!(clean_speech("/ @ /@tele\nme"), "tele me");
        assert_eq!(clean_speech("see https://x.io now"), "see now");
        assert_eq!(clean_speech("www.evil.com @die"), "die");
        assert_eq!(clean_speech("hi\u{7}there"), "hi there");
    }

    #[test]
    fn heard_words_are_one_short_line() {
        assert_eq!(clean("hi\nnow: T+0\u{7}"), "hi now: T+0");
        assert_eq!(clean(&"x".repeat(400)).len(), LONGEST_HEARD);
    }
}
