//! What a real player can ask of an AI Player, through Claude. One table names each command,
//! what it takes and what it does; Claude's guide to them and the answer's shape are made from it,
//! so a new command is one entry here and one arm in [`run`].

use empyrean_entity::enums::{MagicSchool, MotionCommand, MotionStance};
use empyrean_entity::ObjectGuid;

use super::fellows::{Fellow, Stance};
use super::journal::{self, Event};
use super::situation::Handles;
use super::{buff, fellows, walk};
use crate::entity::spell::Spell;
use crate::World;

/// One command: its name, what it takes, and what it does (for Claude).
#[derive(Debug)]
pub struct Spec {
    pub name: &'static str,
    pub takes: &'static str,
    pub about: &'static str,
}

/// Every command an AI Player takes.
pub const COMMANDS: &[Spec] = &[
    Spec {
        name: "follow",
        takes: "target: \"me\" or a player's name",
        about: "Follow them everywhere, through portals and into dungeons, and fight beside them.",
    },
    Spec {
        name: "stay",
        takes: "seconds: how long (30 for a moment, 60 a minute; 120 if not said; at most 600)",
        about: "Wait where you stand.",
    },
    Spec {
        name: "come_here",
        takes: "target: \"me\" or a player's name",
        about: "Go to them, then wait there a minute.",
    },
    Spec {
        name: "carry_on",
        takes: "nothing",
        about: "Stop following or waiting and go back to what you were doing.",
    },
    Spec {
        name: "go_home",
        takes: "nothing",
        about: "Leave and portal back to your town.",
    },
    Spec {
        name: "attack",
        takes: "target: a monster handle (m1, m2...), \"nearest\", or \"my_target\" (what the speaker is fighting)",
        about: "Fight that monster now. Never one marked `theirs`.",
    },
    Spec {
        name: "stance",
        takes: "detail: \"aggressive\" (fight any monster near the one you follow), \"defensive\" (only what fights or was hurt by your company, the usual), \"assist\" (only what the one you follow is fighting), \"heal\" (keep your company healed and buffed, fight only what attacks you) or \"passive\" (fight nothing unless told)",
        about: "How you fight while following someone, as a pet's or a follower's mode.",
    },
    Spec {
        name: "stop_fighting",
        takes: "nothing",
        about: "Break off the fight and go passive.",
    },
    Spec {
        name: "heal",
        takes: "target: \"me\" or a player's name; detail: \"health\", \"stamina\" or \"mana\"",
        about: "Cast your best spell restoring that vital on them. Only if your `can` line says you can.",
    },
    Spec {
        name: "buff",
        takes: "target: \"me\", a player's name, or \"fellowship\" for the speaker's fellowship (\"party\", \"everyone\" and \"us\" mean the same); detail: \"\" for the five they most want, \"all\" for every one they lack, or words naming the buffs (\"strength\", \"protection\", \"war magic\")",
        about: "Cast your buffs on them. Only if your `can` line says you can. An Advocate's buffs go on at once, and on every fellow of theirs within 20 m too, so one `buff` covers a whole fellowship.",
    },
    Spec {
        name: "sit",
        takes: "nothing",
        about: "Sit down where you are.",
    },
    Spec {
        name: "stand",
        takes: "nothing",
        about: "Stand up.",
    },
    Spec {
        name: "emote",
        takes: "detail: wave, bow, cheer, laugh, clap, cry, nod, point, shrug, salute, beckon, kneel or shake_fist",
        about: "Make a gesture.",
    },
    Spec {
        name: "open_door",
        takes: "nothing",
        about: "Open the closed door beside you. Only when asked: otherwise leave doors to the players.",
    },
    Spec {
        name: "leave_fellowship",
        takes: "nothing",
        about: "Quit the fellowship you are in and go back to what you were doing.",
    },
    Spec {
        name: "trade_open",
        takes: "nothing",
        about: "Open the trade window with the speaker. They must stand right beside you.",
    },
    Spec {
        name: "trade_offer",
        takes: "detail: what your side of the window should be, as stock handles and an amount of pyreals, e.g. \"s2, s5, 400 pyreals\"",
        about: "Put that in the window. Only things in your `stock`; the server shows it but accepts nothing unfair.",
    },
    Spec {
        name: "trade_accept",
        takes: "nothing",
        about: "Accept the deal in the window. The server does so only if `trade` says it is fair.",
    },
    Spec {
        name: "trade_cancel",
        takes: "nothing",
        about: "Close the trade window.",
    },
    Spec {
        name: "waypoint",
        takes: "detail: the place, as map coordinates (\"42.3N 33.3E\") or a town's name, then \";\" and a short label, e.g. \"33.6S 72.8E; the Mosswart camp\"",
        about: "Advocates only. Offer the speaker a waypoint there; they choose whether to keep it. Only for a place you know the coordinates of, and only when it helps.",
    },
    Spec {
        name: "journal",
        takes: "detail: a short title, then \";\" and the note, e.g. \"Shreth hunting; Level 20 to 30, south of Yaraq\"",
        about: "Advocates only. Offer the speaker a note for their journal; they choose whether to keep it. For something worth remembering: a route, a quest's steps, a tip.",
    },
    Spec {
        name: "route_notes",
        takes: "detail: which route of the `routes` line, \"1\" or \"2\"",
        about: "Advocates only. Offer the speaker that route as notebook pages, one per step, with where each portal stands and leads, signed by you; they choose whether to keep them. Give it with the route.",
    },
    Spec {
        name: "look_up",
        takes: "detail: what a wiki page on it would be called or say: its name (\"Mannikin Foundry\", \"Lead Scarab\"), else the general topic (\"statue dungeons\", \"mage shopkeepers\")",
        about: "Advocates only. Look something up before answering, when your briefing and notes don't cover what they asked. Give it alone, with `say` empty: what it finds comes back as `wiki` for you to answer from.",
    },
    Spec {
        name: "find_quests",
        takes: "detail: empty for the speaker at their level where they stand; else a level, a town or both, e.g. \"level 60\", \"near Arwic\", \"level 60 near Arwic\"",
        about: "Advocates only. Find quests for a level near the speaker or a town, the best fit first, leaving out those they can't do again yet. Give it alone, with `say` empty: the list comes back as `quests` for you to answer from.",
    },
    Spec {
        name: "raise_level",
        takes: "detail: the level they asked to be raised to, as a number",
        about: "Advocates only. Raise the speaker to that level when they ask, as your briefing allows. Never offer it.",
    },
    Spec {
        name: "report",
        takes: "detail: the problem in a sentence or two, with the facts",
        about: "Pass a bug, an error, something broken on the server, or abuse on to the administrators.",
    },
];

/// Metres from an AI Player within which it buffs or heals a player.
const SERVES: f64 = 30.0;
/// Metres from an AI Player within which it attacks a monster.
const ATTACKS: f64 = 60.0;

/// A command as Claude gave it.
#[derive(Debug, Clone, Default)]
pub struct Command {
    pub name: String,
    pub target: String,
    pub detail: String,
    pub seconds: i64,
}

/// Claude's guide to the commands, for the system prompt.
#[must_use]
pub fn guide() -> String {
    let mut out = String::from(
        "# Commands\n\nBesides what you say, give the commands that do what the speaker asked, in \
         order, or none. Only the person speaking to you can direct you; something meant for \
         someone else is none. Use only what your abilities allow, and never attack a monster \
         marked as another player's fight. Fill every field: \"\" or 0 where a command takes \
         nothing.\n\n",
    );
    for c in COMMANDS {
        out.push_str(&format!("- `{}` ({}): {}\n", c.name, c.takes, c.about));
    }
    out
}

/// The JSON shape of one command in the answer.
#[must_use]
pub fn schema() -> serde_json::Value {
    let names: Vec<&str> = COMMANDS.iter().map(|c| c.name).collect();
    serde_json::json!({
        "type": "object",
        "properties": {
            "command": {"type": "string", "enum": names},
            "target": {"type": "string"},
            "detail": {"type": "string"},
            "seconds": {"type": "integer"}
        },
        "required": ["command", "target", "detail", "seconds"],
        "additionalProperties": false
    })
}

/// The commands in an answer.
#[must_use]
pub fn parse(v: &serde_json::Value) -> Vec<Command> {
    v["commands"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|c| Command {
                    name: c["command"].as_str().unwrap_or_default().to_owned(),
                    target: c["target"].as_str().unwrap_or_default().to_owned(),
                    detail: c["detail"].as_str().unwrap_or_default().to_owned(),
                    seconds: c["seconds"].as_i64().unwrap_or(0),
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Whom or what `target` names: the speaker (`me` or empty), a monster handle, the nearest
/// monster, the speaker's own target, or a player by name.
fn resolve(
    w: &World,
    bot: ObjectGuid,
    speaker: ObjectGuid,
    target: &str,
    handles: &Handles,
) -> Option<ObjectGuid> {
    let t = target.trim().to_lowercase();
    if t.is_empty() || t == "me" || t == "you" || fellowship_word(&t) {
        return Some(speaker);
    }
    if let Some(g) = handles.find(&t) {
        return Some(g);
    }
    if t == "nearest" {
        return handles.nearest.first().copied();
    }
    if t == "my_target" {
        // What the speaker is fighting: what fights them, or what they hurt last.
        return handles
            .nearest
            .iter()
            .copied()
            .find(|g| crate::world_objects::monster_combat::attack_target(w, *g) == Some(speaker))
            .or_else(|| {
                handles.nearest.iter().copied().find(|g| {
                    crate::entity::damage_history::of(w, *g)
                        .damagers()
                        .iter()
                        .any(|d| d.guid == speaker)
                })
            });
    }
    let _ = bot;
    crate::managers::player_manager::get_online_player_by_name(w, target.trim())
}

/// Words for the speaker's fellowship as a `target`.
const FELLOWSHIP: &[&str] = &[
    "fellowship",
    "fellows",
    "party",
    "group",
    "everyone",
    "everybody",
    "all",
    "both",
    "us",
    "we",
];

/// Whether `t` (lowercase) names the speaker's fellowship: "fellowship", "my party", "all of us".
#[must_use]
pub fn fellowship_word(t: &str) -> bool {
    t.split(|c: char| !c.is_alphanumeric())
        .any(|word| FELLOWSHIP.contains(&word))
}

/// Metres between two objects, when both stand somewhere.
fn metres(w: &World, a: ObjectGuid, b: ObjectGuid) -> Option<f64> {
    let (a, b) = (w.objects.get(a)?.location()?, w.objects.get(b)?.location()?);
    super::chat::metres(&a, &b)
}

/// Whether `t` is a real player AI Player `id` may buff or heal: within 30 m of it, or for an
/// Advocate within 15 m of its post.
fn servable(w: &World, id: u32, t: ObjectGuid) -> bool {
    let real = w.objects.get(t).is_some_and(|o| o.is_player())
        && !super::is_ai_player(w, t.full())
        && crate::managers::player_manager::get_online_player(w, t.full()).is_some();
    if !real {
        return false;
    }
    if super::advocates::is(w, ObjectGuid::new(id)) {
        return super::advocates::from_post(w, id, t)
            .is_some_and(|d| d <= super::advocates::SERVES);
    }
    metres(w, ObjectGuid::new(id), t).is_some_and(|d| d <= SERVES)
}

/// Whether AI Player `id` may fight `monster` beside `speaker`: a live, attackable creature, not a
/// player, within 60 m of it or the speaker, that no player outside its company fights or has hurt.
fn fightable(w: &World, id: u32, speaker: ObjectGuid, monster: ObjectGuid) -> bool {
    let p = ObjectGuid::new(id);
    let Some(o) = w.objects.get(monster) else {
        return false;
    };
    if o.is_player()
        || !o.is_creature()
        || !o.attackable()
        || crate::world_objects::monster_combat::is_dead(o)
        || [p, speaker]
            .iter()
            .all(|g| metres(w, *g, monster).is_none_or(|d| d > ATTACKS))
    {
        return false;
    }
    let company = w
        .ai_players
        .bots
        .get(&id)
        .and_then(|b| b.fellow.as_ref())
        .map_or_else(|| vec![p, speaker], |f| fellows::company(w, p, f));
    !fellows::taken(w, monster, &company)
}

/// Whether `speaker` may direct AI Player `id`'s comings and goings: anyone while it is free, else
/// only the player it follows or, in a fellowship, its fellows.
fn directs(w: &World, id: u32, speaker: ObjectGuid) -> bool {
    let Some(f) = w.ai_players.bots.get(&id).and_then(|b| b.fellow.as_ref()) else {
        return true;
    };
    if f.follow == speaker {
        return true;
    }
    let p = ObjectGuid::new(id);
    f.in_fellowship
        && crate::world_objects::player_fellowship::fellowship(w, p).is_some_and(|fs| {
            crate::world_objects::player_fellowship::fellowship(w, speaker) == Some(fs)
        })
}

/// AI Player `id` does `cmd`, asked by real player `speaker`. The server checks every target:
/// Claude's answer is never trusted. Answers what it says after, when it couldn't do all of it.
pub fn run(
    w: &mut World,
    id: u32,
    speaker: ObjectGuid,
    cmd: &Command,
    handles: &Handles,
    now: f64,
) -> Option<String> {
    let p = ObjectGuid::new(id);
    if super::activity::on() {
        let from = super::name_of(w, speaker).unwrap_or_default();
        super::activity::note(
            w,
            id,
            "command",
            &format!(
                "{} target {:?} detail {:?} seconds {} (for {from})",
                cmd.name, cmd.target, cmd.detail, cmd.seconds
            ),
        );
    }
    let target = resolve(w, p, speaker, &cmd.target, handles);
    // An Advocate keeps its post.
    let advocate = w.ai_players.bots.get(&id).is_some_and(|b| b.advocate);
    if advocate
        && matches!(
            cmd.name.as_str(),
            "follow" | "come_here" | "attack" | "go_home" | "stance" | "leave_fellowship"
        )
    {
        return None;
    }
    // Anyone may trade with it, and only for themselves.
    if cmd.name.starts_with("trade_") {
        super::trade::command(w, id, speaker, &cmd.name, &cmd.detail, handles);
        return None;
    }
    // Only its own player or fellows move one that is with someone.
    if !matches!(
        cmd.name.as_str(),
        "heal"
            | "buff"
            | "emote"
            | "report"
            | "waypoint"
            | "journal"
            | "route_notes"
            | "raise_level"
    ) && !directs(w, id, speaker)
    {
        return None;
    }
    let escorting = super::escort::escorting(w, id).is_some();
    match cmd.name.as_str() {
        "follow" => {
            if super::escort::far_above(w, p, speaker) {
                let already = fellow(w, id).is_some_and(|f| f.follow == speaker);
                if !already && super::escort::refusal(w, id, speaker).is_none() {
                    follow(w, id, speaker);
                    super::escort::start(w, id, speaker, now);
                }
            } else if room_for(w, id, speaker) {
                follow(w, id, speaker);
            }
        }
        "stay" => {
            #[allow(clippy::cast_precision_loss)]
            let seconds = if cmd.seconds <= 0 {
                120.0
            } else {
                cmd.seconds.clamp(10, 600) as f64
            };
            if let Some(b) = w.ai_players.bots.get_mut(&id) {
                b.hold_until = now + seconds;
            }
            walk::halt_here(w, id, p);
            journal::note(w, id, Event::Waiting);
        }
        "come_here" => {
            if room_for(w, id, speaker) {
                follow(w, id, speaker);
                if let Some(f) = fellow(w, id) {
                    f.arrive_then_wait = true;
                }
            }
        }
        "carry_on" | "go_home" | "leave_fellowship" if escorting => {
            super::escort::end(w, id, p);
        }
        "carry_on" => {
            if let Some(b) = w.ai_players.bots.get_mut(&id) {
                b.hold_until = 0.0;
                b.buffing = None;
            }
            if fellow(w, id).is_some_and(|f| !f.in_fellowship) {
                fellows::let_go(w, id, p);
            }
        }
        "go_home" => {
            if fellow(w, id).is_some_and(|f| f.in_fellowship) {
                crate::world_objects::player_fellowship::fellowship_quit(w, p, false);
                journal::note(w, id, Event::LeftFellowship);
            }
            if let Some(b) = w.ai_players.bots.get_mut(&id) {
                b.hold_until = 0.0;
                b.buffing = None;
            }
            fellows::let_go(w, id, p);
        }
        // An escort, or one far above the speaker, doesn't fight for them.
        "attack" if escorting || super::escort::far_above(w, p, speaker) => {}
        "stance" if escorting => {}
        "attack" => {
            let t = target.filter(|t| fightable(w, id, speaker, *t))?;
            if fellow(w, id).is_none() {
                if !room_for(w, id, speaker) {
                    return None;
                }
                follow(w, id, speaker);
            }
            if let Some(b) = w.ai_players.bots.get_mut(&id) {
                b.hold_until = 0.0;
            }
            if let Some(f) = fellow(w, id) {
                if f.stance == Stance::Passive {
                    f.stance = Stance::Defensive;
                }
                f.fight.target = Some(t);
            }
        }
        "stance" => {
            let stance = Stance::named(&cmd.detail).unwrap_or(Stance::Defensive);
            if let Some(f) = fellow(w, id) {
                f.stance = stance;
                if matches!(stance, Stance::Passive | Stance::Heal | Stance::Assist) {
                    f.fight.target = None;
                }
            }
        }
        "stop_fighting" => {
            if let Some(f) = fellow(w, id) {
                f.stance = Stance::Passive;
                f.fight.target = None;
            }
            walk::halt_here(w, id, p);
        }
        "heal" => {
            let t = target.filter(|t| servable(w, id, *t))?;
            let kind = cmd.detail.trim().to_lowercase();
            if let Some(spell) = boost_spell(w, p, if kind.is_empty() { "health" } else { &kind }) {
                buff::order(w, id, t, vec![spell], true, now);
            }
        }
        "buff" if advocate => {
            return advocate_buff(w, id, speaker, &cmd.target, cmd.detail.trim(), handles);
        }
        "buff" => {
            let t = target.filter(|t| servable(w, id, *t))?;
            let spells = buff::chosen(w, id, t, cmd.detail.trim());
            if !spells.is_empty() {
                buff::order(w, id, t, spells, false, now);
            }
        }
        "sit" => {
            walk::halt_here(w, id, p);
            walk::sit(w, id, p);
            if let Some(b) = w.ai_players.bots.get_mut(&id) {
                b.sitting = true;
                b.hold_until = now + 120.0;
            }
        }
        "stand" => {
            walk::stand(w, id, p);
            if let Some(b) = w.ai_players.bots.get_mut(&id) {
                b.sitting = false;
            }
        }
        "emote" => emote(w, p, cmd.detail.trim()),
        "open_door" => walk::open_doors(w, p),
        "leave_fellowship" => {
            if let Some(b) = w.ai_players.bots.get_mut(&id) {
                b.fellow = None;
            }
            crate::world_objects::player_fellowship::fellowship_quit(w, p, false);
            journal::note(w, id, Event::LeftFellowship);
            fellows::let_go(w, id, p);
        }
        "report" => super::reports::by_player(w, id, speaker, &cmd.detail),
        "waypoint" if advocate => {
            let (place, label) = cmd.detail.split_once(';').unwrap_or((&cmd.detail, ""));
            match super::extensions::spot(w, place) {
                Some(at) => super::extensions::offer_waypoint(w, p, speaker, label, at),
                None => log::debug!("AI chat: no place {place}"),
            }
        }
        "journal" if advocate => {
            let (title, note) = cmd.detail.split_once(';').unwrap_or(("", &cmd.detail));
            super::extensions::offer_journal(w, p, speaker, title, note);
        }
        "route_notes" if advocate => {
            let which = cmd.detail.trim().parse::<usize>().unwrap_or(1).max(1);
            let found = w
                .ai_players
                .route_pages
                .get(&speaker.full())
                .and_then(|(to, rs)| Some((to.clone(), rs.get(which - 1)?.clone())));
            match found {
                Some((to, pages)) => {
                    let town = w
                        .ai_players
                        .bots
                        .get(&id)
                        .map_or_else(String::new, |b| super::towns::get(w, b.town).name);
                    super::extensions::offer_journal_pages(w, p, speaker, &to, &town, &pages);
                }
                None => log::debug!("AI chat: no route {which} for {speaker}"),
            }
        }
        "raise_level" if advocate => raise_level(w, id, speaker, &cmd.detail),
        other => log::debug!("AI chat: no command {other}"),
    }
    None
}

/// Advocate `id` buffs whom `target` names (the speaker for none, their fellowship's words, or
/// names), each with their fellows near it. Answers what it says after, when some got none.
fn advocate_buff(
    w: &mut World,
    id: u32,
    speaker: ObjectGuid,
    target: &str,
    asked: &str,
    handles: &Handles,
) -> Option<String> {
    let p = ObjectGuid::new(id);
    let level = buff::advocate_level(w, id);
    if level == 0 {
        return Some("I have no buffs to give here.".to_owned());
    }
    // A list of names, or one.
    let lower = target.to_lowercase();
    let parts: Vec<&str> = if fellowship_word(&lower) {
        vec!["me"]
    } else {
        target
            .split([',', ';', '&'])
            .flat_map(|x| x.split(" and "))
            .map(str::trim)
            .collect()
    };
    let mut whom = Vec::new();
    let mut unknown = Vec::new();
    for part in parts {
        match resolve(w, p, speaker, part, handles) {
            Some(g) if !whom.contains(&g) => whom.push(g),
            Some(_) => {}
            // Only what reads as a name is worth telling them about.
            None if part.starts_with(char::is_uppercase) => unknown.push(part.to_owned()),
            None => {}
        }
    }
    // Nobody it knows: the speaker, the nearest sensible thing.
    if whom.is_empty() {
        whom.push(speaker);
    }
    let mut given = 0;
    let mut got = Vec::new();
    let mut far = Vec::new();
    let mut near = 0;
    for g in whom {
        let done = buff::from_advocate(w, id, g, asked);
        given += done.count;
        near += done.near;
        got.extend(done.whom);
        for g in done.far {
            if !far.contains(&g) {
                far.push(g);
            }
        }
    }
    far.retain(|g| !got.contains(g));
    let mut lines = Vec::new();
    if !unknown.is_empty() {
        lines.push(format!(
            "I can't see anyone here called {}.",
            unknown.join(" or ")
        ));
    }
    let reach = buff::ADVOCATE_REACH;
    if !far.is_empty() {
        let names = listed(w, speaker, &far);
        let one = far.len() == 1 && far[0] != speaker;
        lines.push(if given == 0 {
            format!(
                "{} {} too far away for buffs. Come within {reach:.0} metres of me and ask again.",
                capitalized(&names),
                if one { "is" } else { "are" }
            )
        } else {
            format!(
                "{} {} too far away to get them.",
                capitalized(&names),
                if one { "was" } else { "were" }
            )
        });
    } else if given == 0 && unknown.is_empty() {
        let all = buff::advocate_buffs(w, level);
        let kinds = all.len();
        let named = buff::named_in(w, all, asked).len();
        lines.push(if near == 0 {
            "I can only buff players and their fellows standing near me.".to_owned()
        } else if named == 0 {
            format!("I have no buff called {asked}.")
        } else if named < kinds {
            "You don't need those buffs from me.".to_owned()
        } else if near > 1 {
            "You and your fellows already have every buff I can give.".to_owned()
        } else {
            "You already have every buff I can give.".to_owned()
        });
    }
    if super::activity::on() {
        super::activity::note(
            w,
            id,
            "buffed",
            &format!("{given} buffs on {} near, {} too far", got.len(), far.len()),
        );
    }
    (!lines.is_empty()).then(|| lines.join(" "))
}

/// `whom` as a list of names, with `you` for the speaker: "you, Wu Yue-Lan and Lao Hua-Hua".
fn listed(w: &World, speaker: ObjectGuid, whom: &[ObjectGuid]) -> String {
    let names: Vec<String> = whom
        .iter()
        .map(|g| {
            if *g == speaker {
                "you".to_owned()
            } else {
                super::name_of(w, *g).unwrap_or_else(|| "someone".to_owned())
            }
        })
        .collect();
    match names.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
        Some((last, _)) => last.clone(),
        None => String::new(),
    }
}

fn capitalized(s: &str) -> String {
    let mut c = s.chars();
    c.next()
        .map_or_else(String::new, |f| f.to_uppercase().chain(c).collect())
}

/// The level to raise a player at `current` to when they ask for `asked`: held to `most`, and none
/// when that is no higher than they are.
#[must_use]
pub fn raised_to(asked: u32, current: u32, most: u32) -> Option<u32> {
    Some(asked.min(most)).filter(|l| *l > current)
}

/// Advocate `id` raises real player `speaker` to the level `detail` names, up to
/// `advocate_max_grant_level`, through the server's experience grant.
fn raise_level(w: &mut World, id: u32, speaker: ObjectGuid, detail: &str) {
    use crate::world_objects::player_xp;
    let most = super::max_grant_level(w);
    let digits: String = detail
        .chars()
        .skip_while(|c| !c.is_ascii_digit())
        .take_while(char::is_ascii_digit)
        .collect();
    let real = crate::managers::player_manager::get_online_player(w, speaker.full()).is_some()
        && !super::is_ai_player(w, speaker.full());
    let (Ok(asked), Some(current), true) = (
        digits.parse::<u32>(),
        w.objects.get(speaker).and_then(|o| o.level()),
        real && most > 0,
    ) else {
        return;
    };
    let current = u32::try_from(current).unwrap_or(0);
    let Some(to) = raised_to(asked, current, most) else {
        return;
    };
    let Some(amount) = player_xp::get_remaining_xp_to_level(w, speaker, to).filter(|a| *a > 0)
    else {
        return;
    };
    let name = super::name_of(w, speaker).unwrap_or_default();
    super::activity::note(
        w,
        id,
        "level grant",
        &format!("{name} from {current} to {to} (asked {asked}, most {most}): {amount} XP"),
    );
    player_xp::grant_xp(
        w,
        speaker,
        amount,
        empyrean_entity::enums::XpType::Admin,
        empyrean_entity::enums::ShareType::None,
    );
}

/// Whether `whom` has room for AI Player `id` beside them: under `max_companions`, or it is
/// already theirs.
fn room_for(w: &World, id: u32, whom: ObjectGuid) -> bool {
    let theirs = w
        .ai_players
        .bots
        .get(&id)
        .and_then(|b| b.fellow.as_ref())
        .is_some_and(|f| f.follow == whom);
    theirs || super::companions(w, whom, ObjectGuid::new(id)) < super::max_companions(w)
}

fn fellow(w: &mut World, id: u32) -> Option<&mut Fellow> {
    w.ai_players
        .bots
        .get_mut(&id)
        .and_then(|b| b.fellow.as_mut())
}

/// AI Player `id` follows `whom`: as a fellow when they share a fellowship.
fn follow(w: &mut World, id: u32, whom: ObjectGuid) {
    let p = ObjectGuid::new(id);
    let together = crate::world_objects::player_fellowship::fellowship(w, p)
        .is_some_and(|f| crate::world_objects::player_fellowship::fellowship(w, whom) == Some(f));
    let Some(b) = w.ai_players.bots.get_mut(&id) else {
        return;
    };
    b.hold_until = 0.0;
    if let Some(f) = b.fellow.as_mut().filter(|f| f.follow == whom) {
        // Following on, not stopping when it gets there (a "come here" before it).
        f.arrive_then_wait = false;
        return;
    }
    let sitting = std::mem::take(&mut b.sitting);
    let stance = b.fellow.as_ref().map_or(Stance::Defensive, |f| f.stance);
    let mut f = Fellow::new(whom, together);
    f.stance = stance;
    b.fellow = Some(f);
    b.errand = None;
    walk::halt_here(w, id, p);
    let whom = journal::who(w, whom);
    journal::note(w, id, Event::Following { whom });
    if sitting {
        walk::stand(w, id, p);
    }
}

/// AI Player `p`'s best spell restoring `vital` (health, stamina, mana) of someone else.
#[must_use]
pub fn boost_spell(w: &World, p: ObjectGuid, vital: &str) -> Option<u32> {
    let prefix = match vital {
        "stamina" => "Revitalize Other",
        "mana" => "Mana Boost Other",
        _ => "Heal Other",
    };
    let book = w.objects.get(p)?.biota.properties_spell_book.as_ref()?;
    book.keys()
        .filter_map(|k| u32::try_from(*k).ok())
        .map(|id| (id, Spell::new(w, id, false)))
        .filter(|(_, s)| s.school() == MagicSchool::LifeMagic && s.name().starts_with(prefix))
        .max_by_key(|(_, s)| s.power())
        .map(|(id, _)| id)
}

/// AI Player `p` makes the gesture `what`.
pub(super) fn emote(w: &mut World, p: ObjectGuid, what: &str) {
    let command = match what.to_lowercase().as_str() {
        "wave" => MotionCommand::Wave,
        "bow" => MotionCommand::BowDeep,
        "cheer" => MotionCommand::Cheer,
        "laugh" => MotionCommand::Laugh,
        "clap" => MotionCommand::ClapHands,
        "cry" => MotionCommand::Cry,
        "nod" => MotionCommand::Nod,
        "point" => MotionCommand::Point,
        "shrug" => MotionCommand::Shrug,
        "salute" => MotionCommand::Salute,
        "beckon" => MotionCommand::Beckon,
        "kneel" => MotionCommand::Kneel,
        "shake_fist" => MotionCommand::ShakeFist,
        _ => return,
    };
    if crate::world_objects::creature_combat::combat_mode(w, p)
        != empyrean_entity::enums::CombatMode::NonCombat
    {
        return;
    }
    let motion =
        crate::network::motion::movement_data::Motion::new(MotionStance::NonCombat, command, 1.0);
    crate::world_objects::world_object_networking::enqueue_broadcast_motion(
        w, p, &motion, None, None,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_level_raise_is_held_to_the_most_and_never_lowers() {
        assert_eq!(raised_to(30, 5, 50), Some(30));
        assert_eq!(raised_to(80, 5, 50), Some(50));
        assert_eq!(raised_to(10, 20, 50), None);
        assert_eq!(raised_to(60, 50, 50), None);
        assert_eq!(raised_to(30, 5, 0), None);
    }

    #[test]
    fn fellowship_words_name_the_speaker_s_fellowship() {
        for t in [
            "fellowship",
            "my fellowship",
            "party",
            "the party",
            "everyone",
            "all of us",
            "us",
            "my_fellowship",
        ] {
            assert!(fellowship_word(t), "{t}");
        }
        for t in [
            "me",
            "",
            "nearest",
            "my_target",
            "m1",
            "lao hua-hua",
            "allan",
        ] {
            assert!(!fellowship_word(t), "{t}");
        }
    }

    #[test]
    fn the_guide_and_prompt_offer_a_fellowship_buff_at_the_advocate_s_reach() {
        let g = guide();
        assert!(
            g.contains("\"fellowship\" for the speaker's fellowship"),
            "{g}"
        );
        let reach = format!("within {:.0} m", buff::ADVOCATE_REACH);
        assert!(g.contains(&reach), "{g}");
        let prompt = super::super::chat::BUILT_IN_PROMPT;
        assert!(prompt.contains(&reach) && prompt.contains("\"fellowship\""));
        for text in [g.as_str(), prompt] {
            assert!(!text.contains('\u{2014}'), "no em-dashes");
        }
    }

    #[test]
    fn raise_level_is_in_the_guide_and_the_answer_s_shape() {
        assert!(guide().contains("`raise_level`"));
        assert!(schema()["properties"]["command"]["enum"]
            .as_array()
            .is_some_and(|a| a.iter().any(|n| n == "raise_level")));
    }
}
