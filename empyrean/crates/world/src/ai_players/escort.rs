//! Escorts: an AI Player more than 10 levels above a real player who asks it to follow (by command
//! or fellowship) escorts them: it follows without fighting, keeps them healed and buffed for
//! `[ai_players] escort_minutes`, then waves and goes home. It won't escort the same player again
//! while its journal remembers doing so.

use empyrean_entity::ObjectGuid;

use super::journal::{self, Event};
use super::{buff, commands, fellows};
use crate::world_objects::entity::creature_attribute::StatCtx;
use crate::World;

/// Levels above a player past which an AI Player only escorts them.
pub const GAP: i32 = 10;
/// Seconds between looks at its player's vitals and buffs.
const CARE_EVERY: f64 = 3.0;
/// Seconds after a buff round before another.
const ROUND_AFTER: f64 = 60.0;

/// An escort under way.
#[derive(Debug, Clone)]
pub struct Escort {
    pub started: f64,
    pub until: f64,
    next_care: f64,
    last_round: f64,
    rounding: bool,
}

/// Minutes an escort lasts.
#[must_use]
pub fn minutes(w: &World) -> u32 {
    w.ai_players.escort_minutes_override.unwrap_or_else(|| {
        empyrean_common::config_manager::ConfigManager::try_config()
            .map(|c| c.ai_players.escort_minutes)
            .unwrap_or(15)
    })
}

/// Whether AI Player `bot` is more than 10 levels above `player`.
#[must_use]
pub fn far_above(w: &World, bot: ObjectGuid, player: ObjectGuid) -> bool {
    let level = |g: ObjectGuid| w.objects.get(g).and_then(|o| o.level());
    matches!((level(bot), level(player)), (Some(a), Some(b)) if a > b + GAP)
}

/// Why AI Player `id` won't escort `player`, or `None` when it will.
#[must_use]
pub fn refusal(w: &World, id: u32, player: ObjectGuid) -> Option<&'static str> {
    let p = ObjectGuid::new(id);
    if super::advocates::is(w, p) {
        return Some("an Advocate keeps its post");
    }
    if crate::world_objects::creature_equipment::get_equipped_wand(w, p).is_none() {
        return Some("no caster held, so no heals or buffs");
    }
    if commands::boost_spell(w, p, "health").is_none() && buff::buffs_of(w, p).is_empty() {
        return Some("no heals or buffs for others");
    }
    let theirs = w
        .ai_players
        .bots
        .get(&id)
        .and_then(|b| b.fellow.as_ref())
        .is_some_and(|f| f.follow == player);
    if !theirs && super::companions(w, player, p) >= super::max_companions(w) {
        return Some("they have as many AI Players with them as they may");
    }
    if journal::escorted(w, id, player) {
        return Some("you already escorted them not long ago");
    }
    None
}

/// The `can` line on escorting `speaker`, for an AI Player far above them.
#[must_use]
pub fn can_line(w: &World, id: u32, speaker: ObjectGuid) -> Option<String> {
    if !far_above(w, ObjectGuid::new(id), speaker) || escorting(w, id).is_some() {
        return None;
    }
    Some(match refusal(w, id, speaker) {
        None => format!("escort: yes, {} min, heals and buffs only", minutes(w)),
        Some(why) => format!("escort: no ({why})"),
    })
}

/// The player AI Player `id` escorts, and minutes left.
#[must_use]
pub fn escorting(w: &World, id: u32) -> Option<(ObjectGuid, f64)> {
    let f = w.ai_players.bots.get(&id)?.fellow.as_ref()?;
    let e = f.escort.as_ref()?;
    Some((f.follow, ((e.until - super::now(w)) / 60.0).max(0.0)))
}

/// AI Player `id`, now following `player`, escorts them: no fighting, and its journal notes it.
pub fn start(w: &mut World, id: u32, player: ObjectGuid, now: f64) {
    let until = now + f64::from(minutes(w)) * 60.0;
    let Some(f) = w
        .ai_players
        .bots
        .get_mut(&id)
        .and_then(|b| b.fellow.as_mut())
    else {
        return;
    };
    f.stance = fellows::Stance::Passive;
    f.fight.target = None;
    f.escort = Some(Escort {
        started: now,
        until,
        next_care: now + 1.0,
        last_round: f64::NEG_INFINITY,
        rounding: false,
    });
    let whom = journal::who(w, player);
    journal::note(
        w,
        id,
        Event::Escorted {
            whom,
            guid: player.full(),
            minutes: None,
        },
    );
}

/// The escort ends: it waves, leaves any fellowship and goes home by portal.
pub fn end(w: &mut World, id: u32, p: ObjectGuid) {
    let Some((player, started)) = w
        .ai_players
        .bots
        .get(&id)
        .and_then(|b| b.fellow.as_ref())
        .and_then(|f| f.escort.as_ref().map(|e| (f.follow, e.started)))
    else {
        return;
    };
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let m = ((super::now(w) - started) / 60.0).round().max(0.0) as u32;
    journal::escort_ended(w, id, player, m);
    if let Some(b) = w.ai_players.bots.get_mut(&id) {
        b.buffing = None;
        b.hold_until = 0.0;
    }
    commands::emote(w, p, "wave");
    if crate::world_objects::player_fellowship::fellowship(w, p).is_some() {
        crate::world_objects::player_fellowship::fellowship_quit(w, p, false);
        journal::note(w, id, Event::LeftFellowship);
    }
    fellows::let_go(w, id, p);
    if let Some(b) = w.ai_players.bots.get_mut(&id) {
        b.fellow = None;
    }
}

/// Its player's health, stamina and mana as shares of their most.
fn shares(w: &mut World, g: ObjectGuid) -> Option<[f32; 3]> {
    let o = w.objects.get(g)?;
    let all = [o.health(), o.stamina(), o.mana()];
    let now = all.map(|v| v.current(o));
    let most = all.map(|v| v.max_value(&mut StatCtx::in_world(w, g)));
    #[allow(clippy::cast_precision_loss)]
    Some(std::array::from_fn(|i| {
        if most[i] == 0 {
            1.0
        } else {
            now[i] as f32 / most[i] as f32
        }
    }))
}

/// An escort's turn: ends it when its time is up or its player is gone, else heals or buffs them
/// when due. Answers whether it ended.
pub fn tend(w: &mut World, id: u32, p: ObjectGuid, now: f64) -> bool {
    let Some((player, mut e, in_fellowship)) = w
        .ai_players
        .bots
        .get(&id)
        .and_then(|b| b.fellow.as_ref())
        .and_then(|f| f.escort.clone().map(|e| (f.follow, e, f.in_fellowship)))
    else {
        return false;
    };
    let online = w.objects.get(player).is_some()
        && crate::managers::player_manager::get_online_player(w, player.full()).is_some();
    let parted = in_fellowship && {
        let mine = crate::world_objects::player_fellowship::fellowship(w, p);
        mine.is_none() || crate::world_objects::player_fellowship::fellowship(w, player) != mine
    };
    if now >= e.until || !online || parted {
        end(w, id, p);
        return true;
    }
    let busy = w
        .ai_players
        .bots
        .get(&id)
        .is_some_and(|b| b.buffing.is_some());
    if busy {
        return false;
    }
    if e.rounding {
        e.rounding = false;
        e.last_round = now;
    }
    if now >= e.next_care {
        e.next_care = now + CARE_EVERY;
        let [h, s, m] = shares(w, player).unwrap_or([1.0; 3]);
        let vital = if h < 0.6 {
            Some("health")
        } else if s < 0.4 {
            Some("stamina")
        } else if m < 0.3 {
            Some("mana")
        } else {
            None
        };
        if let Some(spell) = vital.and_then(|v| commands::boost_spell(w, p, v)) {
            buff::order(w, id, player, vec![spell], true, now);
        } else if now - e.last_round > ROUND_AFTER {
            let round = buff::chosen(w, id, player, "");
            if !round.is_empty() {
                buff::order(w, id, player, round, false, now);
                e.rounding = true;
            }
        }
    }
    if let Some(f) = w
        .ai_players
        .bots
        .get_mut(&id)
        .and_then(|b| b.fellow.as_mut())
    {
        f.escort = Some(e);
    }
    false
}
