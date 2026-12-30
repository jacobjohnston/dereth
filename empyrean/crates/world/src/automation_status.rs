//! Not ACE: Pyreal's automation status (Py sub-opcode `0x0006`, the `automation_status`
//! extension). A client that agreed to it in its Py handshake says which automation features run and whether the
//! player is at the keyboard, when that changes and at most once every 10 seconds. The server
//! logs each feature starting and stopping per character and keeps it for the `automation`
//! command. It is the client's own word, a signal for staff rather than enforcement.

use std::collections::VecDeque;

use dereth_protocol::extensions::{AutomationStatus, AUTOMATION_STATUS};
use empyrean_common::dotnet::datetime::DotNetDateTime;
use empyrean_entity::ObjectGuid;
use empyrean_net::SessionId;

use crate::network::managers::inbound_message_manager::{HandlerResult, Payload};
use crate::World;

/// The changes kept per character for the `automation` command.
pub const HISTORY: usize = 20;
/// Messages closer together than this are dropped: an honest client sends one every 10 seconds
/// at most.
pub const LEAST_SECONDS: f64 = 5.0;

/// Pyreal's name for each feature key; a key this table doesn't name is shown as it is.
const NAMES: [(&str, &str); 17] = [
    ("self_buff", "Auto-Buff"),
    ("vitals", "Auto-Heal"),
    ("loot", "Auto-Loot"),
    ("vendor_trip", "Auto-Sell"),
    ("follow", "Follow and Assist"),
    ("macros", "Repeating commands"),
    ("buff_bot", "Buff Others"),
    ("buff_bot_ai", "AI answers for Buff Others"),
    ("buff_bot_advertise", "Advertising for Buff Others"),
    ("shop", "Shop"),
    ("shop_ai", "AI answers for the Shop"),
    ("shop_advertise", "Advertising for the Shop"),
    ("multi_client", "Several characters at once"),
    ("combat", "Auto-Combat"),
    ("combat_route", "Hunting a route"),
    ("combat_roam", "Hunting an area"),
    ("combat_unattended", "Keep Hunting While I Am Away"),
];

/// A feature by Pyreal's name and its key.
#[must_use]
pub fn named(key: &str) -> String {
    NAMES
        .iter()
        .find(|(k, _)| *k == key)
        .map_or_else(|| key.to_owned(), |(_, n)| format!("{n} ({key})"))
}

/// One change, for the `automation` command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub at: DotNetDateTime,
    pub text: String,
}

/// What one character's client last said.
#[derive(Debug, Clone)]
pub struct Reported {
    pub player: ObjectGuid,
    pub at_keyboard: bool,
    /// The features running, each with when it started.
    pub running: Vec<(String, DotNetDateTime)>,
    pub changes: VecDeque<Change>,
    /// When the last message was taken.
    pub last: DotNetDateTime,
    /// Messages dropped: unreadable, or too soon after the last.
    pub refused: u32,
}

impl Reported {
    fn new(player: ObjectGuid) -> Self {
        Self {
            player,
            at_keyboard: true,
            running: Vec::new(),
            changes: VecDeque::new(),
            last: DotNetDateTime::MIN_VALUE,
            refused: 0,
        }
    }

    fn note(&mut self, at: DotNetDateTime, text: String) {
        if self.changes.len() == HISTORY {
            self.changes.pop_front();
        }
        self.changes.push_back(Change { at, text });
    }
}

/// Whether `session`'s client agreed to the message in its handshake.
#[must_use]
pub fn agreed(w: &World, session: SessionId) -> bool {
    w.sessions
        .get(session)
        .is_some_and(|s| s.extensions.contains(&AUTOMATION_STATUS))
}

fn who(w: &World, session: SessionId, player: ObjectGuid) -> String {
    let name = crate::world_objects::player::player_name(w, player)
        .unwrap_or_else(|| format!("{:#010x}", player.full()));
    let account = w
        .sessions
        .get(session)
        .and_then(|s| s.account.clone())
        .unwrap_or_default();
    format!("{name} (account {account})")
}

fn keyboard(at: bool) -> &'static str {
    if at {
        "at the keyboard"
    } else {
        "away from the keyboard"
    }
}

fn running_words(running: &[(String, DotNetDateTime)]) -> String {
    if running.is_empty() {
        "nothing running".to_owned()
    } else {
        let names: Vec<String> = running.iter().map(|(k, _)| named(k)).collect();
        format!("running {}", names.join(", "))
    }
}

/// Py automation status from a client. Dropped unread from a client that did not agree to it, as a server
/// without the message would drop it; an unreadable one, or one too soon after the last, is
/// dropped and counted. The session goes on either way.
pub fn handle(w: &mut World, message: &mut Payload<'_>, session: SessionId) -> HandlerResult {
    let rest = message.read_bytes(message.remaining());
    if !agreed(w, session) {
        return Ok(());
    }
    let Some(player) = w.sessions.player(session) else {
        return Ok(());
    };
    let now = w.now.utc;
    let read = dereth_protocol::read_body::<AutomationStatus>(&rest)
        .map_err(|_| "does not read")
        .and_then(|m| m.check().map(|()| m));
    let too_soon = w
        .sessions
        .get(session)
        .and_then(|s| s.automation.as_ref())
        .is_some_and(|r| r.player == player && now < r.last.add_seconds(LEAST_SECONDS));
    let status = match (read, too_soon) {
        (Ok(m), false) => m,
        (read, _) => {
            let why = read.err().unwrap_or("came too soon after the last");
            refuse(w, session, player, why);
            return Ok(());
        }
    };
    for line in take(w, session, player, &status, now) {
        log::info!("[Automation] {line}");
    }
    Ok(())
}

fn refuse(w: &mut World, session: SessionId, player: ObjectGuid, why: &str) {
    let name = who(w, session, player);
    let Some(s) = w.sessions.get_mut(session) else {
        return;
    };
    let r = s.automation.get_or_insert_with(|| Reported::new(player));
    r.refused += 1;
    // The first and then every hundredth, so a client sending junk can't fill the log.
    if r.refused % 100 == 1 {
        log::warn!(
            "[Automation] {name} sent an automation status that {why}; dropped ({} so far)",
            r.refused
        );
    }
}

/// Takes a status from `session`'s client for `player`, and answers the log lines for what
/// changed: each feature started or stopped, and the keyboard.
pub fn take(
    w: &mut World,
    session: SessionId,
    player: ObjectGuid,
    status: &AutomationStatus,
    now: DotNetDateTime,
) -> Vec<String> {
    let name = who(w, session, player);
    let Some(s) = w.sessions.get_mut(session) else {
        return Vec::new();
    };
    // A new character on the session starts afresh.
    if s.automation.as_ref().is_some_and(|r| r.player != player) {
        s.automation = None;
    }
    let first = s.automation.is_none();
    let r = s.automation.get_or_insert_with(|| Reported::new(player));
    r.last = now;
    let mut lines = Vec::new();
    let stopped: Vec<String> = r
        .running
        .iter()
        .filter(|(k, _)| !status.features.contains(k))
        .map(|(k, _)| k.clone())
        .collect();
    let started: Vec<String> = status
        .features
        .iter()
        .filter(|k| !r.running.iter().any(|(r, _)| r == *k))
        .cloned()
        .collect();
    // In the client's order, each with when it started.
    r.running = status
        .features
        .iter()
        .map(|k| {
            let since = r
                .running
                .iter()
                .find(|(r, _)| r == k)
                .map_or(now, |(_, t)| *t);
            (k.clone(), since)
        })
        .collect();
    let keyboard_changed = first || r.at_keyboard != status.at_keyboard;
    r.at_keyboard = status.at_keyboard;
    let state = format!("{}; {}", running_words(&r.running), keyboard(r.at_keyboard));
    for k in &stopped {
        let text = format!("stopped {}", named(k));
        lines.push(format!("{name} {text}; {state}"));
        r.note(now, text);
    }
    for k in &started {
        let text = format!("started {}", named(k));
        lines.push(format!("{name} {text}; {state}"));
        r.note(now, text);
    }
    if lines.is_empty() && keyboard_changed {
        let text = format!("is {}", keyboard(r.at_keyboard));
        lines.push(format!("{name} {text}; {}", running_words(&r.running)));
        r.note(now, text);
    } else if keyboard_changed && !first {
        r.note(now, format!("is {}", keyboard(r.at_keyboard)));
    }
    lines
}

/// The player on `session` is logging out: whatever its client said runs has stopped. Answers the
/// log line, if anything ran.
pub fn logged_out(w: &mut World, session: SessionId) -> Option<String> {
    let player = w.sessions.player(session)?;
    let name = who(w, session, player);
    let r = w.sessions.get_mut(session)?.automation.take()?;
    if r.player != player || r.running.is_empty() {
        return None;
    }
    let names: Vec<String> = r.running.iter().map(|(k, _)| named(k)).collect();
    let line = format!("{name} logged out with {} running", names.join(", "));
    log::info!("[Automation] {line}");
    Some(line)
}

fn spoken(span: f64) -> String {
    // Whole minutes past the first, seconds before.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let secs = span.max(0.0) as u64;
    match secs {
        0..=59 => format!("{secs} s"),
        60..=3599 => format!("{} min", secs / 60),
        _ => format!("{} h {} min", secs / 3600, (secs % 3600) / 60),
    }
}

/// The `automation` command's view: one line per character in the world whose client reports its
/// automation, then how many clients don't.
#[must_use]
pub fn describe(w: &World) -> Vec<String> {
    let now = w.now.utc;
    let mut rows = Vec::new();
    let mut others = 0;
    for (id, s) in w.sessions.iter() {
        let Some(player) = s.player else { continue };
        if crate::ai_players::holds(w, id) {
            continue;
        }
        if !s.extensions.contains(&AUTOMATION_STATUS) {
            others += 1;
            continue;
        }
        let name = crate::world_objects::player::player_name(w, player)
            .unwrap_or_else(|| format!("{:#010x}", player.full()));
        let line = match s.automation.as_ref().filter(|r| r.player == player) {
            Some(r) if !r.running.is_empty() => {
                let names: Vec<String> = r
                    .running
                    .iter()
                    .map(|(k, since)| {
                        let span = (now - *since).total_seconds();
                        format!("{} for {}", named(k), spoken(span))
                    })
                    .collect();
                format!("{name}: {}; {}.", names.join(", "), keyboard(r.at_keyboard))
            }
            Some(r) if r.refused > 0 => {
                format!("{name}: nothing running; {} messages dropped.", r.refused)
            }
            _ => format!("{name}: nothing running."),
        };
        rows.push(line);
    }
    rows.sort();
    let mut out = if rows.is_empty() {
        vec!["No one in the world uses a client that reports its automation.".to_owned()]
    } else {
        let mut v = vec!["Automation, as each player's client reports it:".to_owned()];
        v.extend(rows);
        v
    };
    if others > 0 {
        out.push(format!(
            "{others} more in the world use a client that doesn't report its automation."
        ));
    }
    out
}

/// The `automation <name>` view: that character's last changes, oldest first.
#[must_use]
pub fn history(w: &World, name: &str) -> Vec<String> {
    for (_, s) in w.sessions.iter() {
        let Some(player) = s.player else { continue };
        let Some(n) = crate::world_objects::player::player_name(w, player) else {
            continue;
        };
        if !n.eq_ignore_ascii_case(name) {
            continue;
        }
        let Some(r) = s.automation.as_ref().filter(|r| r.player == player) else {
            return vec![format!("{n}'s client has reported no automation.")];
        };
        let mut out = vec![format!(
            "{n}: {}; {}.",
            running_words(&r.running),
            keyboard(r.at_keyboard)
        )];
        out.extend(
            r.changes
                .iter()
                .map(|c| format!("{} {}", c.at.format("HH:mm:ss"), c.text)),
        );
        return out;
    }
    vec![format!("No one named {name} is in the world.")]
}
