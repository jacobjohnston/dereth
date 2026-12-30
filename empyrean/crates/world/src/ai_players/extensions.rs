//! The Py messages for AI Players (`dereth_protocol::extensions`), sent only to a client that
//! named them in its Py Extensions: the AI Players in a player's company and their modes, and an
//! Advocate's waypoints and journal notes, each confirmed by the player first. A client without
//! them gets the same as chat lines.

use dereth_protocol::extensions::{
    AiFellow, AiFellows, DerethExtensions, JournalEntry, Waypoint, ADVOCATE_OFFERS, AI_FELLOWS,
    AUTOMATION_STATUS, CHARACTER_LOOKS, DAMAGE_DEALT, HEALTH_BARS, LOOT_ALL,
};
use empyrean_entity::enums::ChatMessageType;
use empyrean_entity::{ObjectGuid, Position};
use empyrean_net::SessionId;

use crate::network::managers::inbound_message_manager::{HandlerResult, Payload};
use crate::World;

/// The extensions this server has (`automation_status` is [`crate::automation_status`],
/// `character_looks` [`crate::character_looks`], `health_bars` [`crate::health_bars`], `damage_dealt`
/// [`crate::damage_feed`], `loot_all` [`crate::loot_all`]).
pub const KNOWN: [&str; 7] = [
    AI_FELLOWS,
    ADVOCATE_OFFERS,
    AUTOMATION_STATUS,
    CHARACTER_LOOKS,
    HEALTH_BARS,
    DAMAGE_DEALT,
    LOOT_ALL,
];

/// Py Extensions from a client: the extensions it knows. Keeps those this server has too, and says
/// which; a client whose Py Version is too old, or unsaid, is answered with none.
pub fn handshake(w: &mut World, message: &mut Payload<'_>, session: SessionId) -> HandlerResult {
    let rest = message.read_bytes(message.remaining());
    let Ok(asked) = dereth_protocol::read_body::<DerethExtensions>(&rest) else {
        return Ok(());
    };
    let agreed = w.sessions.get(session).and_then(|s| s.py_version).is_some();
    let both: Vec<&'static str> = KNOWN
        .iter()
        .copied()
        .filter(|k| agreed && asked.names.iter().any(|n| n == k))
        .collect();
    let answer = DerethExtensions {
        names: both.iter().map(|s| (*s).to_owned()).collect(),
    };
    if let Some(s) = w.sessions.get_mut(session) {
        s.extensions = both;
    }
    crate::py::send(w, session, &answer);
    crate::character_looks::send(w, session);
    Ok(())
}

/// Whether real player `player`'s client has extension `name`.
#[must_use]
pub fn has(w: &World, player: ObjectGuid, name: &str) -> bool {
    crate::managers::player_manager::player_session(w, player)
        .and_then(|s| w.sessions.get(s))
        .is_some_and(|s| s.extensions.contains(&name))
}

fn say(w: &mut World, player: ObjectGuid, text: &str) {
    if let Some(s) = crate::managers::player_manager::player_session(w, player) {
        crate::network::chat_packet::send_server_message(
            w,
            Some(s),
            text,
            ChatMessageType::Broadcast,
        );
    }
}

/// The AI Players in `player`'s company: those following them, and those in their fellowship;
/// each with its mode and whether it is in the fellowship.
#[must_use]
pub fn company(w: &World, player: ObjectGuid) -> Vec<(ObjectGuid, String, bool)> {
    let fs = crate::world_objects::player_fellowship::fellowship(w, player);
    w.ai_players
        .bots
        .iter()
        .filter_map(|(id, b)| {
            let bot = ObjectGuid::new(*id);
            let f = b.fellow.as_ref()?;
            let together =
                fs.is_some() && crate::world_objects::player_fellowship::fellowship(w, bot) == fs;
            (f.follow == player || together).then(|| (bot, f.stance.as_str().to_owned(), together))
        })
        .collect()
}

fn fellows_of(w: &World, player: ObjectGuid) -> Vec<AiFellow> {
    company(w, player)
        .into_iter()
        .map(|(g, mode, in_fellowship)| AiFellow {
            guid: g.full(),
            name: crate::world_objects::player::player_name(w, g).unwrap_or_default(),
            mode,
            in_fellowship,
        })
        .collect()
}

/// Seconds between looks at whether a client's AI fellows changed.
const LOOK_EVERY: f64 = 1.0;

/// Each client with [`AI_FELLOWS`] is sent its AI fellows when they changed since it was last told
/// (one joined or left, or a mode changed).
pub fn tick(w: &mut World, now: f64) {
    if now < w.ai_players.next_fellows_look {
        return;
    }
    w.ai_players.next_fellows_look = now + LOOK_EVERY;
    let players: Vec<(SessionId, ObjectGuid)> = w
        .sessions
        .iter()
        .filter(|(_, s)| s.extensions.contains(&AI_FELLOWS))
        .filter_map(|(id, s)| Some((id, s.player?)))
        .collect();
    w.ai_players
        .fellows_sent
        .retain(|g, _| players.iter().any(|(_, p)| p.full() == *g));
    for (session, player) in players {
        let fellows = fellows_of(w, player);
        let told = w.ai_players.fellows_sent.get(&player.full());
        // Nothing to say to a client never told of any.
        if told == Some(&fellows) || told.is_none() && fellows.is_empty() {
            continue;
        }
        w.ai_players
            .fellows_sent
            .insert(player.full(), fellows.clone());
        crate::py::send(w, session, &AiFellows { fellows });
    }
}

/// `@aifellow [name|all] [mode]` from `player`: lists the AI Players in their company and their
/// modes, or sets one's mode (or all's). A player sets the mode of those following them, and a
/// fellowship's leader that of those in it. Answers the lines to show.
pub fn command(w: &mut World, player: ObjectGuid, params: &[String]) -> Vec<String> {
    let leader = crate::world_objects::player_fellowship::fellowship(w, player)
        .is_some_and(|fs| fs.leader_guid(w) == player.full());
    let mine: Vec<(ObjectGuid, String, String, bool)> = company(w, player)
        .into_iter()
        .filter_map(|(g, mode, together)| {
            let follows = w
                .ai_players
                .bots
                .get(&g.full())
                .and_then(|b| b.fellow.as_ref())
                .is_some_and(|f| f.follow == player);
            let name = crate::world_objects::player::player_name(w, g).unwrap_or_default();
            (follows || together).then_some((g, name, mode, follows || leader))
        })
        .collect();
    if params.is_empty() {
        if mine.is_empty() {
            return vec!["No AI Players are with you.".to_owned()];
        }
        return mine
            .iter()
            .map(|(_, name, mode, _)| format!("{name}: {mode}"))
            .collect();
    }
    let (who, mode) = match params {
        [mode] => ("all".to_owned(), mode),
        [who @ .., mode] => (who.join(" "), mode),
        [] => unreachable!(),
    };
    let Some(stance) = super::fellows::Stance::named(mode) else {
        return vec![format!(
            "{mode} isn't a mode. Modes: aggressive, defensive, assist, heal, passive."
        )];
    };
    let who = who.trim().trim_start_matches(super::MARKER).to_lowercase();
    let picked: Vec<&(ObjectGuid, String, String, bool)> = mine
        .iter()
        .filter(|(g, name, _, _)| {
            who == "all"
                || name.trim_start_matches(super::MARKER).to_lowercase() == who
                || name
                    .trim_start_matches(super::MARKER)
                    .split_whitespace()
                    .next()
                    .is_some_and(|first| first.to_lowercase() == who)
                || parse_guid(&who) == Some(g.full())
        })
        .collect();
    if picked.is_empty() {
        return vec![format!("No AI Player called {who} is with you.")];
    }
    let now = super::now(w);
    let mut out = Vec::new();
    for (g, name, _, may) in picked {
        if !may {
            out.push(format!("Only your fellowship's leader sets {name}'s mode."));
            continue;
        }
        let cmd = super::commands::Command {
            name: "stance".to_owned(),
            target: "me".to_owned(),
            detail: stance.as_str().to_owned(),
            seconds: 0,
        };
        super::commands::run(
            w,
            g.full(),
            player,
            &cmd,
            &super::situation::Handles::default(),
            now,
        );
        out.push(format!("{name}: {}", stance.as_str()));
    }
    // Told at once, not at the next look.
    w.ai_players.next_fellows_look = 0.0;
    out
}

fn parse_guid(text: &str) -> Option<u32> {
    let t = text.trim();
    match t.strip_prefix("0x") {
        Some(hex) => u32::from_str_radix(hex, 16).ok(),
        None => t.parse().ok(),
    }
}

/// Map coordinates as text: `42.3N 33.3E`.
fn coords(at: &Position) -> String {
    let (ns, ew) = super::map_coords(at);
    format!(
        "{:.1}{} {:.1}{}",
        ns.abs(),
        if ns < 0.0 { 'S' } else { 'N' },
        ew.abs(),
        if ew < 0.0 { 'W' } else { 'E' }
    )
}

/// Map coordinates read from text like `42.3N 33.3E` (or `42.3n, 33.3e`): north, then east.
#[must_use]
pub fn read_coords(text: &str) -> Option<(f64, f64)> {
    let mut ns = None;
    let mut ew = None;
    for part in text.split(|c: char| c.is_whitespace() || c == ',') {
        let part = part.trim();
        let (num, dir) = part.split_at(part.len().checked_sub(1)?);
        let v: f64 = num.parse().ok()?;
        match dir.to_ascii_uppercase().as_str() {
            "N" => ns = Some(v),
            "S" => ns = Some(-v),
            "E" => ew = Some(v),
            "W" => ew = Some(-v),
            _ => return None,
        }
    }
    Some((ns?, ew?))
}

/// The spot `place` names: map coordinates, else a town by name.
#[must_use]
pub fn spot(w: &mut World, place: &str) -> Option<Position> {
    let (ns, ew) =
        read_coords(place).or_else(|| super::towns::named(w, place).map(|(_, t)| (t.ns, t.ew)))?;
    #[allow(clippy::cast_possible_truncation)]
    let mut pos =
        Position::from_map_coordinates(empyrean_entity::Vector2::new(ew as f32, ns as f32));
    crate::entity::position_extensions::adjust_map_coords(w, &mut pos).ok()?;
    Some(pos)
}

/// Advocate `bot` offers `player` a waypoint at `at`, labelled `label`: the player confirms in the
/// Yes/No dialog, and on yes it is sent (as a chat line to a client without the extension).
pub fn offer_waypoint(
    w: &mut World,
    bot: ObjectGuid,
    player: ObjectGuid,
    label: &str,
    at: Position,
) {
    let from_name = crate::world_objects::player::player_name(w, bot).unwrap_or_default();
    let label = label.trim().chars().take(80).collect::<String>();
    let label = if label.is_empty() { coords(&at) } else { label };
    let text = format!(
        "{from_name} offers you a waypoint: {label} ({}). Add it?",
        coords(&at)
    );
    let waypoint = Waypoint {
        from: bot.full(),
        from_name,
        label,
        cell: at.landblock_id().raw(),
        x: at.position_x,
        y: at.position_y,
        z: at.position_z,
    };
    let action: crate::entity::confirmation::CustomAction = Box::new(move |w: &mut World| {
        if has(w, player, ADVOCATE_OFFERS) {
            if let Some(s) = crate::managers::player_manager::player_session(w, player) {
                crate::py::send(w, s, &waypoint);
            }
        } else {
            let line = format!(
                "Waypoint from {}: {} at {}.",
                waypoint.from_name,
                waypoint.label,
                coords(&Position::from_components(
                    waypoint.cell,
                    waypoint.x,
                    waypoint.y,
                    waypoint.z,
                    1.0,
                    0.0,
                    0.0,
                    0.0,
                    false,
                ))
            );
            say(w, player, &line);
        }
    });
    confirm(w, player, action, &text);
}

/// Advocate `bot` offers `player` a journal note: confirmed as a waypoint is.
pub fn offer_journal(w: &mut World, bot: ObjectGuid, player: ObjectGuid, title: &str, note: &str) {
    let from_name = crate::world_objects::player::player_name(w, bot).unwrap_or_default();
    let title = title.trim().chars().take(80).collect::<String>();
    let note = note.trim().chars().take(1000).collect::<String>();
    if note.is_empty() {
        return;
    }
    let title = if title.is_empty() {
        "A note".to_owned()
    } else {
        title
    };
    let text = format!("{from_name} offers a note for your journal: \"{title}\". Add it?");
    let entry = JournalEntry {
        from: bot.full(),
        from_name,
        title,
        text: note,
        location: None,
    };
    let action: crate::entity::confirmation::CustomAction = Box::new(move |w: &mut World| {
        if has(w, player, ADVOCATE_OFFERS) {
            if let Some(s) = crate::managers::player_manager::player_session(w, player) {
                crate::py::send(w, s, &entry);
            }
        } else {
            let line = format!(
                "Journal note from {}: {}: {}",
                entry.from_name, entry.title, entry.text
            );
            say(w, player, &line);
        }
    });
    confirm(w, player, action, &text);
}

/// Advocate `bot` of `town` offers `player` a route to `to` as notebook pages, one confirmation
/// for them all, each signed.
pub fn offer_journal_pages(
    w: &mut World,
    bot: ObjectGuid,
    player: ObjectGuid,
    to: &str,
    town: &str,
    pages: &[super::routes::Page],
) {
    if pages.is_empty() {
        return;
    }
    let from_name = crate::world_objects::player::player_name(w, bot).unwrap_or_default();
    let signed = format!(
        "Signed, {} of {town}.",
        from_name.trim_start_matches(super::MARKER)
    );
    let entries: Vec<JournalEntry> = pages
        .iter()
        .map(|p| JournalEntry {
            from: bot.full(),
            from_name: from_name.clone(),
            title: p.title.chars().take(80).collect(),
            text: format!("{}\n{signed}", p.text).chars().take(1000).collect(),
            location: p.at,
        })
        .collect();
    let text = format!(
        "{from_name} offers {} notebook pages with the way to {to}. Add them?",
        entries.len()
    );
    let action: crate::entity::confirmation::CustomAction = Box::new(move |w: &mut World| {
        if has(w, player, ADVOCATE_OFFERS) {
            if let Some(s) = crate::managers::player_manager::player_session(w, player) {
                for e in &entries {
                    crate::py::send(w, s, e);
                }
            }
        } else {
            for e in &entries {
                let line = format!("{}: {}", e.title, e.text.replace('\n', " "));
                say(w, player, &line);
            }
        }
    });
    confirm(w, player, action, &text);
}

fn confirm(
    w: &mut World,
    player: ObjectGuid,
    action: crate::entity::confirmation::CustomAction,
    text: &str,
) {
    let c = crate::entity::confirmation::Confirmation::custom(player, action);
    if !crate::world_objects::managers::confirmation_manager::enqueue_send(w, player, c, text) {
        say(
            w,
            player,
            "You have a question waiting already; ask again once it's answered.",
        );
    }
}
