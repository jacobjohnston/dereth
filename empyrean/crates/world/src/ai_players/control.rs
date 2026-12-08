//! A fellowship's controls, as a pet or follower bar gives them in other games: a word to an AI
//! Player in the speaker's company (following them, or in their fellowship) sets its mode or
//! sends it at once, on the server, without asking Claude, and works with chat off.
//!
//! Modes: `aggressive`, `defensive`, `assist`, `heal`, `passive`. Orders: `attack` (what the
//! speaker is fighting), `follow`, `stay`, `come`. Said alone, or after the AI Player's name.

use empyrean_entity::ObjectGuid;

use super::chat::Channel;
use super::fellows::Stance;
use super::{commands, fellows};
use crate::World;

/// What a word asks.
enum Order {
    Mode(Stance),
    Attack,
    Follow,
    Stay,
    Come,
}

fn order(phrase: &str) -> Option<Order> {
    Some(match phrase {
        "attack" | "attack that" | "attack my target" | "kill it" => Order::Attack,
        "follow" | "follow me" => Order::Follow,
        "stay" | "stay here" | "wait" | "wait here" | "hold" | "hold here" => Order::Stay,
        "come" | "come here" | "to me" => Order::Come,
        "assist" | "assist me" => Order::Mode(Stance::Assist),
        other => Order::Mode(Stance::named(other.strip_suffix(" mode").unwrap_or(other))?),
    })
}

/// The words of `text` that matter: lower case, no punctuation, without the AI Player's name in
/// front or a `please`.
fn phrase(first_name: &str, text: &str) -> String {
    let words: Vec<String> = text
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|x| !x.is_empty() && *x != "please")
        .map(str::to_owned)
        .collect();
    let start = usize::from(words.first().is_some_and(|x| x == first_name));
    words[start..].join(" ")
}

/// Whether AI Player `bot` is in `speaker`'s company: following them, or in their fellowship.
fn with(w: &World, bot: ObjectGuid, speaker: ObjectGuid) -> bool {
    let following = w
        .ai_players
        .bots
        .get(&bot.full())
        .and_then(|b| b.fellow.as_ref())
        .is_some_and(|f| f.follow == speaker);
    let fellowship = crate::world_objects::player_fellowship::fellowship(w, bot);
    following
        || fellowship.is_some()
            && fellowship == crate::world_objects::player_fellowship::fellowship(w, speaker)
}

/// A control word from `speaker` to AI Player `bot`, done at once. Answers whether it was one.
pub fn quick(
    w: &mut World,
    bot: ObjectGuid,
    speaker: ObjectGuid,
    channel: Channel,
    text: &str,
) -> bool {
    if channel.overheard() || !with(w, bot, speaker) {
        return false;
    }
    // A line to the whole fellowship carries a note for each AI Player in front.
    let (lead, text) = match text.strip_prefix('[').and_then(|t| t.split_once(']')) {
        Some((note, rest)) => (note.contains("you answer"), rest),
        None => (true, text),
    };
    let first = crate::world_objects::player::player_name(w, bot)
        .unwrap_or_default()
        .trim_start_matches(super::MARKER)
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .to_lowercase();
    let Some(order) = order(&phrase(&first, text)) else {
        return false;
    };
    let id = bot.full();
    let now = super::now(w);
    let run = |w: &mut World, name: &str, detail: &str, seconds: i64| {
        let cmd = commands::Command {
            name: name.to_owned(),
            target: "me".to_owned(),
            detail: detail.to_owned(),
            seconds,
        };
        commands::run(
            w,
            id,
            speaker,
            &cmd,
            &super::situation::Handles::default(),
            now,
        );
    };
    let said = match order {
        Order::Mode(stance) => {
            run(w, "stance", stance.as_str(), 0);
            match stance {
                Stance::Aggressive => "Aggressive: I'll take on anything near you.",
                Stance::Defensive => "Defensive: I'll fight what fights us.",
                Stance::Assist => "Assisting: I'll hit what you hit.",
                Stance::Heal => "Healing: I'll keep you up and buffed.",
                Stance::Passive => "Passive: I'll hold back.",
            }
        }
        Order::Attack => {
            let target = w
                .ai_players
                .bots
                .get(&id)
                .and_then(|b| b.fellow.as_ref())
                .and_then(|_| fellows::players_target(w, bot, speaker));
            let Some(t) = target else {
                if lead {
                    super::chat::speak(
                        w,
                        id,
                        speaker,
                        channel,
                        "I don't see what you're fighting.",
                    );
                }
                return true;
            };
            if let Some(f) = w
                .ai_players
                .bots
                .get_mut(&id)
                .and_then(|b| b.fellow.as_mut())
            {
                if matches!(f.stance, Stance::Passive | Stance::Heal) {
                    f.stance = Stance::Defensive;
                }
                f.fight.target = Some(t);
            }
            if let Some(b) = w.ai_players.bots.get_mut(&id) {
                b.hold_until = 0.0;
            }
            "On it!"
        }
        Order::Follow => {
            run(w, "follow", "", 0);
            "Right behind you."
        }
        Order::Stay => {
            run(w, "stay", "", 120);
            "Holding here."
        }
        Order::Come => {
            run(w, "come_here", "", 0);
            "Coming."
        }
    };
    if lead {
        super::chat::speak(w, id, speaker, channel, said);
    }
    true
}
