//! Running away: an AI Player outside a real player's fellowship runs from a monster 20 or more
//! levels above it that comes for it, straight away until it is out of the monster's awareness,
//! then goes back to what it was doing. A hunter keeps away from that monster a while. Fellows in
//! a fellowship stay with their player and fight.

use dereth_primitives::num::math as m;
use empyrean_entity::enums::{CombatMode, PropertyInt};
use empyrean_entity::ObjectGuid;

use super::walk;
use crate::world_objects::{
    creature_combat, monster_awareness, monster_combat, monster_navigation, player_combat,
};
use crate::World;

/// Levels above its own from which an AI Player runs from a monster.
pub const MARGIN: i32 = 20;
/// Seconds between looks for a monster to run from.
const LOOK_EVERY: f64 = 1.0;
/// Metres ahead it runs to, and degrees the way away turns before it picks a new spot.
const LEG: f32 = 30.0;
const RETURN_AFTER: f32 = 45.0;
/// Metres beyond a monster's awareness it runs before it stops.
const CLEAR: f32 = 10.0;
/// Seconds it keeps away from a monster it ran from.
const AVOID_FOR: f64 = 300.0;
/// Seconds without a metre gained that count as blocked, and degrees it turns aside each time.
const BLOCKED_AFTER: f64 = 2.0;
const VEER: f32 = 60.0;

/// An AI Player's running away.
#[derive(Debug, Clone, Default)]
pub struct Flee {
    /// The monster it is running from.
    pub from: Option<ObjectGuid>,
    /// Radians it runs aside of straight away, and turns made.
    veer: f32,
    turns: u32,
    /// Where it is running to, in world metres.
    goal: Option<[f32; 2]>,
    /// Where it stood at the last check for progress, and when.
    check: Option<([f32; 2], f64)>,
    next_look: f64,
    /// Monsters it ran from, and until when it keeps away from each.
    pub feared: Vec<(ObjectGuid, f64)>,
    /// Times it has run (for operators).
    pub flights: u32,
}

/// Whether `monster` is MARGIN or more levels above AI Player `p`.
#[must_use]
pub fn too_strong(w: &World, p: ObjectGuid, monster: ObjectGuid) -> bool {
    let mine = w.objects.get(p).and_then(|o| o.level()).unwrap_or(1);
    w.objects.get(monster).is_some_and(|o| {
        !o.is_player()
            && o.get_property(PropertyInt::Level)
                .is_some_and(|l| l >= mine.saturating_add(MARGIN))
    })
}

/// Whether world metres `at` are near a monster AI Player `id` keeps away from.
#[must_use]
pub fn near_feared(w: &World, id: u32, at: [f32; 2]) -> bool {
    w.ai_players.bots.get(&id).is_some_and(|b| {
        b.flee.feared.iter().any(|(g, _)| {
            w.objects
                .get(*g)
                .and_then(|o| o.location())
                .is_some_and(|l| {
                    let c = walk::global(&l);
                    m::hypotf(c[0] - at[0], c[1] - at[1]) <= awareness(w, *g) + CLEAR
                })
        })
    })
}

/// Metres a monster sees.
fn awareness(w: &World, monster: ObjectGuid) -> f32 {
    monster_awareness::visual_awareness_range_sq_of(w, monster).sqrt()
}

/// Whether AI Player `id` runs at all: not an Advocate, and not in a real player's fellowship.
fn runs(w: &World, id: u32) -> bool {
    w.ai_players
        .bots
        .get(&id)
        .is_some_and(|b| !b.advocate && b.fellow.as_ref().is_none_or(|f| !f.in_fellowship))
}

/// Whether `monster` is too strong for `p`, alive and outdoors, and coming for it.
fn after(w: &World, p: ObjectGuid, monster: ObjectGuid) -> bool {
    w.objects.get(monster).is_some_and(|o| {
        o.creature.is_some()
            && !monster_combat::is_dead(o)
            && o.location().is_some_and(|l| !l.indoors())
    }) && too_strong(w, p, monster)
        && monster_awareness::is_awake(w, monster)
        && monster_combat::attack_target(w, monster) == Some(p)
}

/// The nearest monster too strong for `p` that is coming for it, within its chase.
fn threat(w: &World, p: ObjectGuid) -> Option<ObjectGuid> {
    let h = w.objects.get(p)?.phys?;
    let mut best: Option<(ObjectGuid, f64)> = None;
    for monster in crate::physics::object_maint::get_visible_objects_values_of_type_creature(w, h) {
        if !after(w, p, monster) {
            continue;
        }
        let Some(d) = super::body_distance(w, p, monster) else {
            continue;
        };
        if d > f64::from(monster_navigation::MAX_CHASE_RANGE) {
            continue;
        }
        if best.is_none_or(|(_, bd)| d < bd) {
            best = Some((monster, d));
        }
    }
    best.map(|(g, _)| g)
}

/// AI Player `id` (character `p`) runs from a monster far above it that comes for it, outdoors.
/// Answers whether it is running.
pub fn live(w: &mut World, id: u32, p: ObjectGuid, now: f64) -> bool {
    let Some(mut f) = w.ai_players.bots.get(&id).map(|b| b.flee.clone()) else {
        return false;
    };
    f.feared.retain(|(_, until)| *until > now);
    let able = runs(w, id)
        && w.objects.get(p).is_some_and(|o| {
            !monster_combat::is_dead(o) && o.location().is_some_and(|l| !l.indoors())
        });
    if !able {
        if f.from.is_some() {
            f.from = None;
            walk::halt_here(w, id, p);
        }
        set(w, id, f);
        return false;
    }
    if now >= f.next_look {
        f.next_look = now + LOOK_EVERY;
        if let Some(monster) = threat(w, p).filter(|g| f.from != Some(*g)) {
            start(w, id, p, &mut f, monster, now);
        }
    }
    let Some(from) = f.from else {
        set(w, id, f);
        return false;
    };
    if clear(w, p, from) {
        f.from = None;
        f.check = None;
        f.goal = None;
        walk::halt_here(w, id, p);
        set(w, id, f);
        if let Some(b) = w.ai_players.bots.get_mut(&id) {
            b.idle_until = now;
        }
        return false;
    }
    run_from(w, id, p, &mut f, from, now);
    set(w, id, f);
    true
}

fn set(w: &mut World, id: u32, f: Flee) {
    if let Some(b) = w.ai_players.bots.get_mut(&id) {
        b.flee = f;
    }
}

/// Whether `p` is clear of `monster`: it is gone or dead, out of its chase, or after something
/// else with `p` beyond its awareness.
fn clear(w: &World, p: ObjectGuid, monster: ObjectGuid) -> bool {
    if w.objects.get(monster).is_none_or(monster_combat::is_dead) {
        return true;
    }
    let Some(d) = super::body_distance(w, p, monster) else {
        return true;
    };
    #[allow(clippy::cast_possible_truncation)]
    let d = d as f32;
    let chasing = monster_awareness::is_awake(w, monster)
        && monster_combat::attack_target(w, monster) == Some(p);
    d > monster_navigation::MAX_CHASE_RANGE + CLEAR
        || (!chasing && d > awareness(w, monster) + CLEAR)
}

/// It turns to run from `monster`: its fight dropped, out of combat, and the monster feared.
fn start(w: &mut World, id: u32, p: ObjectGuid, f: &mut Flee, monster: ObjectGuid, now: f64) {
    f.from = Some(monster);
    f.veer = 0.0;
    f.turns = 0;
    f.check = None;
    f.goal = None;
    f.flights += 1;
    f.feared.retain(|(g, _)| *g != monster);
    f.feared.push((monster, now + AVOID_FOR));
    if let Some(b) = w.ai_players.bots.get_mut(&id) {
        b.sitting = false;
        b.indoor = None;
        if let Some(h) = b.hunt.as_mut().filter(|h| h.target.is_some()) {
            h.target = None;
            h.dropped += 1;
            h.why = "too strong";
        }
        if let Some(fl) = b.fellow.as_mut() {
            fl.fight.target = None;
        }
    }
    if creature_combat::combat_mode(w, p) != CombatMode::NonCombat {
        player_combat::handle_action_change_combat_mode(w, p, CombatMode::NonCombat, false, None);
    }
    let what = super::journal::who(w, monster);
    let level = w
        .objects
        .get(monster)
        .and_then(|o| o.get_property(PropertyInt::Level))
        .unwrap_or(0);
    let place = super::journal::place_of(w, p);
    super::journal::note(w, id, super::journal::Event::Fled { what, level, place });
}

/// A step straight away from `monster`, turned aside further each time something blocks it.
fn run_from(w: &mut World, id: u32, p: ObjectGuid, f: &mut Flee, monster: ObjectGuid, now: f64) {
    let (Some(me), Some(them)) = (
        w.objects.get(p).and_then(|o| o.location()),
        w.objects.get(monster).and_then(|o| o.location()),
    ) else {
        return;
    };
    let (a, b) = (walk::global(&me), walk::global(&them));
    let here = [a[0], a[1]];
    match f.check {
        Some((from, at)) if now - at >= BLOCKED_AFTER => {
            if m::hypotf(here[0] - from[0], here[1] - from[1]) < 1.0 {
                f.turns += 1;
                let side = if f.turns % 2 == 1 { 1.0 } else { -1.0 };
                #[allow(clippy::cast_precision_loss)]
                let k = (f.turns.div_ceil(2)).min(3) as f32;
                f.veer = side * k * VEER.to_radians();
                f.goal = None;
            }
            f.check = Some((here, now));
        }
        None => f.check = Some((here, now)),
        Some(_) => {}
    }
    let (dx, dy) = (a[0] - b[0], a[1] - b[1]);
    let away = if m::hypotf(dx, dy) < 0.1 {
        w.ai_players.unit() * std::f32::consts::TAU
    } else {
        m::atan2f(dx, dy)
    };
    let heading = away + f.veer;
    // A spot kept until it is near or no longer away (a walk re-made each step runs too fast).
    let keep = f.goal.is_some_and(|g| {
        let (gx, gy) = (g[0] - here[0], g[1] - here[1]);
        let d = m::hypotf(gx, gy);
        d > LEG / 2.0
            && (m::sinf(heading) * gx + m::cosf(heading) * gy) / d
                >= m::cosf(RETURN_AFTER.to_radians())
    });
    if !keep {
        f.goal = Some([
            here[0] + m::sinf(heading) * LEG,
            here[1] + m::cosf(heading) * LEG,
        ]);
    }
    if let Some(to) = f.goal {
        walk::chase(w, id, p, to, 1.0, now);
    }
}
