//! Fellows' remarks: now and then an AI Player in a real player's fellowship says a line to it,
//! unasked, about what just happened (a tough kill or a run of them, a dungeon or a portal, its
//! player's new level, a death or a close call). Through Claude, so only when AI Players can talk;
//! at random gaps averaging `[ai_chat] remark_seconds` each, never two fellows of a fellowship
//! together, never while its player is talking with them, and only when there is something to say.

use std::collections::HashMap;

use empyrean_entity::ObjectGuid;

use super::Stage;
use crate::world_objects::{monster_combat, player_fellowship};
use crate::World;

/// Seconds between looks.
const LOOK_EVERY: f64 = 2.0;
/// Seconds two fellows of one fellowship keep between their remarks.
const APART: f64 = 30.0;
/// Seconds since its player last spoke to an AI Player before a fellow remarks.
const QUIET: f64 = 60.0;
/// Seconds old at most what a remark is about.
const FRESH: f64 = 120.0;
/// Health shares below which a fellow or its player has had a close call, and above which the
/// next one counts.
const CLOSE: f32 = 0.25;
const RECOVERED: f32 = 0.5;

/// Each fellow's next remark.
#[derive(Debug, Default)]
pub struct Remarks {
    by_bot: HashMap<u32, Due>,
    next_look: f64,
    /// `[ai_chat] remark_seconds` over the configuration's (tests).
    pub seconds_override: Option<u32>,
}

#[derive(Debug, Clone, Copy)]
struct Due {
    /// When it may next remark, and when it last did.
    at: f64,
    last: f64,
    /// The last journal entry it remarked on.
    seq: u64,
    /// Whether it, and its player, are down near a close call.
    low: bool,
    their_low: bool,
}

fn mean(w: &World) -> f64 {
    let s = w.ai_players.remarks.seconds_override.unwrap_or_else(|| {
        empyrean_common::config_manager::ConfigManager::try_config()
            .map_or(180, |c| c.ai_chat.remark_seconds)
    });
    f64::from(s)
}

/// A gap averaging `mean`: half of it, and an exponential wait for the rest (at most three times
/// it all).
fn gap(w: &mut World, mean: f64) -> f64 {
    let u = f64::from(w.ai_players.unit()).min(0.999);
    mean * (0.5 - 0.5 * dereth_primitives::num::math::log(1.0 - u)).min(3.0)
}

/// Its health share, when it is alive.
fn health(w: &mut World, p: ObjectGuid) -> Option<f32> {
    let o = w.objects.get(p).filter(|o| !monster_combat::is_dead(o))?;
    let h = o.health();
    let current = h.current(o);
    let max =
        h.max_value(&mut crate::world_objects::entity::creature_attribute::StatCtx::in_world(w, p));
    #[allow(clippy::cast_precision_loss)]
    (max > 0).then(|| current as f32 / max as f32)
}

/// Fellows in a fellowship look whether they have something to say.
pub fn tick(w: &mut World, now: f64) {
    if now < w.ai_players.remarks.next_look {
        return;
    }
    w.ai_players.remarks.next_look = now + LOOK_EVERY;
    let mean = mean(w);
    let fellows: Vec<(u32, ObjectGuid)> = w
        .ai_players
        .bots
        .iter()
        .filter(|(_, b)| b.stage == Stage::InWorld && b.placed)
        .filter_map(|(id, b)| Some((*id, b.fellow.as_ref().filter(|f| f.in_fellowship)?.follow)))
        .collect();
    w.ai_players
        .remarks
        .by_bot
        .retain(|id, _| fellows.iter().any(|(f, _)| f == id));
    if mean <= 0.0 {
        return;
    }
    for (id, player) in fellows {
        let bot = ObjectGuid::new(id);
        let due = match w.ai_players.remarks.by_bot.get(&id) {
            Some(d) => *d,
            None => {
                let at = now + gap(w, mean);
                let seq = super::journal::latest(w, id);
                Due {
                    at,
                    last: f64::NEG_INFINITY,
                    seq,
                    low: false,
                    their_low: false,
                }
            }
        };
        let due = close_calls(w, id, player, due);
        w.ai_players.remarks.by_bot.insert(id, due);
        if now < due.at || super::chat::talking(w, bot, player, QUIET) {
            continue;
        }
        if crowded(w, id, now) {
            continue;
        }
        let Some(seq) = super::journal::worth_a_word(w, id, due.seq, FRESH) else {
            continue;
        };
        if super::chat::remark(w, bot, player) {
            let at = now + gap(w, mean);
            if let Some(d) = w.ai_players.remarks.by_bot.get_mut(&id) {
                d.at = at;
                d.last = now;
                d.seq = seq;
            }
            hush(w, id, now);
        }
    }
}

/// AI Player `id` just remarked: the others of its fellowship wait 30 s and a random while more.
fn hush(w: &mut World, id: u32, now: f64) {
    let Some(mine) = player_fellowship::fellowship(w, ObjectGuid::new(id)) else {
        return;
    };
    let others: Vec<u32> = w
        .ai_players
        .remarks
        .by_bot
        .keys()
        .copied()
        .filter(|o| *o != id && player_fellowship::fellowship(w, ObjectGuid::new(*o)) == Some(mine))
        .collect();
    for o in others {
        let at = now + APART * (1.0 + 0.5 * f64::from(w.ai_players.unit()));
        if let Some(d) = w.ai_players.remarks.by_bot.get_mut(&o) {
            d.at = d.at.max(at);
        }
    }
}

/// Whether another fellow of AI Player `id`'s fellowship remarked too lately.
fn crowded(w: &World, id: u32, now: f64) -> bool {
    let Some(mine) = player_fellowship::fellowship(w, ObjectGuid::new(id)) else {
        return true;
    };
    w.ai_players.remarks.by_bot.iter().any(|(other, d)| {
        *other != id
            && now - d.last < APART
            && player_fellowship::fellowship(w, ObjectGuid::new(*other)) == Some(mine)
    })
}

/// A close call for fellow `id` or its `player`, noted once until they recover.
fn close_calls(w: &mut World, id: u32, player: ObjectGuid, mut due: Due) -> Due {
    let bot = ObjectGuid::new(id);
    for (p, low) in [(bot, &mut due.low), (player, &mut due.their_low)] {
        let Some(share) = health(w, p) else {
            continue;
        };
        if share >= RECOVERED {
            *low = false;
        } else if share < CLOSE && !*low {
            *low = true;
            let whom = (p != bot).then(|| super::journal::who(w, p));
            super::journal::note(w, id, super::journal::Event::CloseCall { whom });
        }
    }
    due
}
