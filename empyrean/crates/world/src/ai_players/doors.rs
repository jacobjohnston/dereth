//! Doors in an AI Player's way, worked as a client works them: a door used, a key or lockpick
//! used on its lock, or the lever that opens it pulled; each through the server's own use
//! handlers, from within the object's use radius. A door that says it cannot be used is left to
//! its lever, as the client leaves it.

use dereth_primitives::ObjectId;
use dereth_protocol::items::{InventoryUseEvent, InventoryUseWithTargetEvent};
use empyrean_entity::enums::{Skill, SkillAdvancementClass, Usable, WeenieType};
use empyrean_entity::{LandblockId, ObjectGuid, Position};

use super::walk;
use crate::World;

/// Seconds between tries at one door, lockpick tries before it gives up on a lock, and seconds
/// after which a try is forgotten.
const RETRY: f64 = 2.0;
const FORGET: f64 = 60.0;
const PICKS: u32 = 5;
/// Metres short of a door's leaf it steps up to, the farthest off it does so, and seconds between
/// its strides there.
const SHORT: f32 = 0.5;
const STEP_UP: f32 = 8.0;
const STRIDE_EVERY: f64 = 0.5;
/// Metres inside an object's use radius it stands to use it.
const MARGIN: f32 = 0.3;

/// What a closed door in its way asks of an AI Player.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shut {
    /// Being opened, or out of reach yet.
    Opening,
    /// Used just now, or a key or lockpick used on it.
    Used,
    /// Only a lever opens it: this one.
    Lever(ObjectGuid),
    /// Locked, with nothing it carries that opens it.
    Locked,
    /// Says it cannot be used, and no lever for it stands in its landblock.
    NoLever,
}

/// A try at a door: which, when it may try again, and the lockpick tries spent on it.
#[derive(Debug, Clone, Copy)]
pub struct Try {
    door: ObjectGuid,
    next: f64,
    picks: u32,
}

/// AI Player `id` (character `p`) works closed door `door`: unlocks it with a key it carries that
/// fits or picks its lock, then uses it; out of reach, it steps up to it first when it is in its
/// way (`ahead`). A door that cannot be used, and a locked one it cannot open, are answered for
/// the caller.
pub fn work(
    w: &mut World,
    id: u32,
    p: ObjectGuid,
    door: ObjectGuid,
    ahead: bool,
    now: f64,
) -> Shut {
    let Some(o) = w.objects.get(door) else {
        return Shut::Opening;
    };
    if o.is_open() {
        return Shut::Opening;
    }
    let (locked, by_hand) = (o.is_locked(), o.item_useable() != Some(Usable::No));
    let tried = w
        .ai_players
        .bots
        .get(&id)
        .and_then(|b| b.doors.iter().find(|t| t.door == door).copied());
    let ready = tried.is_none_or(|t| now >= t.next);
    let picks = tried.map_or(0, |t| t.picks);
    let unlocker = if locked {
        key_for(w, p, door).or_else(|| (picks < PICKS).then(|| lockpick(w, p, door)).flatten())
    } else {
        None
    };
    if !by_hand || (locked && unlocker.is_none()) {
        return lever_of(w, p, door).map_or(
            if by_hand { Shut::Locked } else { Shut::NoLever },
            Shut::Lever,
        );
    }
    if !ready {
        return Shut::Opening;
    }
    if !in_reach(w, p, door) {
        if ahead && step_up(w, id, p, door) {
            tried_at(w, id, door, now + STRIDE_EVERY, picks);
        }
        return Shut::Opening;
    }
    let is_pick = unlocker
        .and_then(|u| w.objects.get(u))
        .is_some_and(|u| u.biota.weenie_type == WeenieType::Lockpick);
    tried_at(w, id, door, now + RETRY, picks + u32::from(is_pick));
    match unlocker {
        Some(u) => walk::send(
            w,
            id,
            &InventoryUseWithTargetEvent {
                object: ObjectId(u.full()),
                target: ObjectId(door.full()),
            },
        ),
        None => use_it(w, id, door),
    }
    Shut::Used
}

/// Notes AI Player `id`'s try at `door`: when it may try again, and its lockpick tries.
fn tried_at(w: &mut World, id: u32, door: ObjectGuid, next: f64, picks: u32) {
    let Some(b) = w.ai_players.bots.get_mut(&id) else {
        return;
    };
    b.doors.retain(|t| t.door != door && t.next > next - FORGET);
    b.doors.push(Try { door, next, picks });
}

/// AI Player `id` uses `g` (a door, a lever, a portal) as its client's Use does.
pub fn use_it(w: &mut World, id: u32, g: ObjectGuid) {
    walk::send(
        w,
        id,
        &InventoryUseEvent {
            object: ObjectId(g.full()),
        },
    );
}

/// Whether AI Player `p` stands within `g`'s use radius, as the server reckons it.
#[must_use]
pub fn in_reach(w: &World, p: ObjectGuid, g: ObjectGuid) -> bool {
    use crate::world_objects::world_object_use::{get_cylinder_distance, is_within_use_radius_of};
    // A little inside it, so the server's own check finds it there too, with no MoveTo.
    let Some(radius) = w.objects.get(g).map(|o| o.use_radius().unwrap_or(0.6)) else {
        return false;
    };
    is_within_use_radius_of(w, p, g, None) && get_cylinder_distance(w, p, g) <= radius - MARGIN
}

/// AI Player `id` pulls `lever`: walks up to it, then uses it. Answers whether it used it.
pub fn pull(w: &mut World, id: u32, p: ObjectGuid, lever: ObjectGuid, now: f64) -> bool {
    if in_reach(w, p, lever) {
        walk::halt_here(w, id, p);
        use_it(w, id, lever);
        return true;
    }
    walk::close_in(w, id, p, lever, 0.3, now);
    false
}

/// A key AI Player `p` carries that fits `door`'s lock.
fn key_for(w: &World, p: ObjectGuid, door: ObjectGuid) -> Option<ObjectGuid> {
    let code = crate::world_objects::lock::get_lock_code(w.objects.get(door)?)
        .filter(|c| !c.is_empty())?;
    super::carried(w, p).into_iter().find(|k| {
        w.objects.get(*k).is_some_and(|o| {
            o.is_key()
                && (o.opens_any_lock()
                    || o.key_code().is_some_and(|c| c.eq_ignore_ascii_case(&code)))
        })
    })
}

/// A lockpick AI Player `p` carries, when it is trained in Lockpick and `door` can be picked.
fn lockpick(w: &World, p: ObjectGuid, door: ObjectGuid) -> Option<ObjectGuid> {
    let o = w.objects.get(p)?;
    let trained = o.skills().get(&Skill::Lockpick).is_some_and(|s| {
        matches!(
            s.advancement_class(o),
            SkillAdvancementClass::Trained | SkillAdvancementClass::Specialized
        )
    });
    if !trained || !crate::world_objects::lock::is_pickable(w.objects.get(door)?) {
        return None;
    }
    super::carried(w, p).into_iter().find(|g| {
        w.objects
            .get(*g)
            .is_some_and(|o| o.biota.weenie_type == WeenieType::Lockpick)
    })
}

/// The lever (or switch) in AI Player `p`'s landblock that works `door`: the one whose
/// activation target it is, the nearest to `p`.
#[must_use]
pub fn lever_of(w: &World, p: ObjectGuid, door: ObjectGuid) -> Option<ObjectGuid> {
    let lb = w.objects.get(p)?.current_landblock?;
    let here = walk::global(&w.objects.get(p)?.location()?);
    w.landblock_manager
        .landblocks
        .get(lb)?
        .get_all_world_objects_for_diagnostics()
        .into_iter()
        .filter(|g| {
            *g != door
                && w.objects
                    .get(*g)
                    .is_some_and(|o| o.activation_target() == door.full() && !o.is_creature())
        })
        .filter_map(|g| Some((g, walk::global(&w.objects.get(g)?.location()?))))
        .min_by(|a, b| far(a.1, here).total_cmp(&far(b.1, here)))
        .map(|(g, _)| g)
}

fn far(a: [f32; 3], b: [f32; 3]) -> f32 {
    use dereth_primitives::num::math::hypotf;
    hypotf(hypotf(a[0] - b[0], a[1] - b[1]), a[2] - b[2])
}

/// AI Player `id` steps toward `door`, a stride at a time, to just short of its leaf on its own
/// side, when that is a few strides away. Answers whether it stepped.
fn step_up(w: &mut World, id: u32, p: ObjectGuid, door: ObjectGuid) -> bool {
    use dereth_primitives::num::math as m;
    let (Some(me), Some(d)) = (
        w.objects.get(p).and_then(|o| o.location()),
        w.objects.get(door).and_then(|o| o.location()),
    ) else {
        return false;
    };
    let (here, at) = (walk::global(&me), walk::global(&d));
    let yaw = 2.0 * m::atan2f(d.rotation_z, d.rotation_w);
    // The way through runs along the leaf's y.
    let (nx, ny) = (-m::sinf(yaw), m::cosf(yaw));
    let side = if (here[0] - at[0]) * nx + (here[1] - at[1]) * ny >= 0.0 {
        1.0
    } else {
        -1.0
    };
    let mut spot = [at[0] + nx * SHORT * side, at[1] + ny * SHORT * side];
    let off = m::hypotf(spot[0] - here[0], spot[1] - here[1]);
    if off > STEP_UP || off < 0.05 {
        return false;
    }
    // At a walk, as a player steps up to a door.
    #[allow(clippy::cast_possible_truncation)]
    let stride = walk::WALK_SPEED * STRIDE_EVERY as f32;
    if off > stride {
        let k = stride / off;
        spot = [
            here[0] + (spot[0] - here[0]) * k,
            here[1] + (spot[1] - here[1]) * k,
        ];
    }
    let heading = m::atan2f(at[0] - spot[0], at[1] - spot[1]);
    let to = if me.indoors() {
        let mut to = me;
        to.position_x += spot[0] - here[0];
        to.position_y += spot[1] - here[1];
        let Some(cell) = walk::cell_of(w, &to) else {
            return false;
        };
        to.set_landblock_id(LandblockId::new(cell));
        walk::face(&mut to, at);
        to
    } else {
        walk::ground_at(w, spot[0], spot[1], heading)
    };
    walk::step_onto(w, id, &to);
    true
}

/// The compass point of `at` from `from`, in words.
#[must_use]
pub fn direction(from: &Position, at: &Position) -> &'static str {
    let (a, b) = (walk::global(from), walk::global(at));
    match super::knowledge::compass([a[0], a[1]], [b[0], b[1]]) {
        "N" => "north",
        "NE" => "northeast",
        "E" => "east",
        "SE" => "southeast",
        "S" => "south",
        "SW" => "southwest",
        "W" => "west",
        _ => "northwest",
    }
}
