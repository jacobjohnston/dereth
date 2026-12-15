//! Not ACE: idle monsters wandering round their spawn, with the `monster_wander` server option.
//!
//! DIVERGE: V-monster-wander. A local option, off by default; ACE's and retail's idle monsters stand at home.
//! A lone monster now and then walks a few legs out (each swept through the world's collision
//! first, within `monster_wander_radius` of home and its leash) and back. Monsters that spawned
//! together (the same generator, or none, with homes within [`GROUP_LINK`] of each other) stay
//! home but for a rare shuffle, while one of them at a time goes out as the group's scout; a scout
//! that wakes on a player calls the group to it after `monster_wander_call_delay_ms`.

use dereth_physics::PhysHandle;
use dereth_primitives::num::math;
use dereth_primitives::{Position as PPosition, Quat, Vec3};
use empyrean_common::thread_safe_random::ThreadSafeRandom;
use empyrean_entity::enums::{EmoteType, MotionCommand, PhysicsState, PositionType, Tolerance};
use empyrean_entity::ObjectGuid;

use crate::dispatch::{class_of, Class};
use crate::entity::actions::action_chain::ActionChain;
use crate::entity::actions::i_actor::Actor;
use crate::managers::property_manager;
use crate::physics::{motion, motion_table, phys_ext};
use crate::world_objects::monster::{self, State};
use crate::world_objects::player_tick::physics_position_to_location;
use crate::world_objects::world_object::WorldObject;
use crate::world_objects::{
    creature_combat, creature_navigation, monster_awareness, monster_combat, monster_navigation,
};
use crate::World;

/// Monsters of one spawner whose homes are this close (metres) are a group.
pub const GROUP_LINK: f32 = 10.0;
/// The longest leg of a wander, in metres.
pub const LEG_MAX: f32 = 15.0;
/// The shortest leg worth walking, in metres.
const LEG_MIN: f32 = 1.0;
/// How far inside its leash a wander stays, in metres.
const LEASH_MARGIN: f32 = 8.0;
/// The length of one piece of a reachability sweep, in metres.
const SWEEP_PIECE: f32 = 2.0;
/// How close a sweep or a walk must end to its spot, in metres.
const REACHED: f32 = 0.3;
/// How close to home counts as home, in metres.
const AT_HOME: f32 = 1.0;
/// A monster further than this from home (beyond its wander radius) is left where it is.
const STRAY: f32 = 2.0;
/// The pause between the legs of one wander, in seconds.
const LEG_PAUSE: (f32, f32) = (2.0, 6.0);
/// How often an idle monster not due to wander looks again, in seconds.
const RECHECK: f64 = 5.0;
/// The chance a grouped monster that is not scouting shuffles when its pause ends.
const SHUFFLE_CHANCE: f32 = 0.15;
/// How many times a monster tries to walk home before it gives the wander up.
const HOME_TRIES: u8 = 8;

/// What a monster is out doing.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Outing {
    /// At home.
    #[default]
    None,
    /// A lone monster's wander.
    Stroll,
    /// A grouped monster's wander as the group's scout.
    Scout,
    /// A grouped monster's step or two from home.
    Shuffle,
}

/// A monster's wander state, kept on its navigation fields.
#[derive(Debug, Default)]
pub struct WanderState {
    /// When the monster next looks at wandering (unix seconds).
    pub next_time: f64,
    /// Whether the monster may ever wander, once worked out.
    pub can_wander: Option<bool>,
    /// Whether its first pause since the option was turned on is drawn.
    pub scheduled: bool,
    pub outing: Outing,
    /// Legs still to walk before heading home.
    pub legs_left: u8,
    /// The spot the current leg walks to.
    pub leg: Option<PPosition>,
    /// Where each leg started, to retrace home by.
    pub trail: Vec<PPosition>,
    pub home_tries: u8,
}

fn state(w: &World, this: ObjectGuid) -> &WanderState {
    &monster_navigation::fields(w, this).wander
}

fn state_mut(w: &mut World, this: ObjectGuid) -> &mut WanderState {
    &mut monster_navigation::fields_mut(w, this).wander
}

/// What the monster is out doing.
#[must_use]
pub fn outing(w: &World, this: ObjectGuid) -> Outing {
    state(w, this).outing
}

/// Whether the `monster_wander` option is on.
#[must_use]
pub fn enabled(w: &World) -> bool {
    property_manager::get_bool(w, "monster_wander", false, true).item
}

fn long_option(w: &World, key: &str, fallback: i64) -> i64 {
    property_manager::get_long(w, key, fallback, true).item
}

#[allow(clippy::cast_precision_loss)] // small option values
fn wander_radius(w: &World) -> f32 {
    long_option(w, "monster_wander_radius", 35).max(0) as f32
}

#[allow(clippy::cast_precision_loss)] // small option values
fn group_radius(w: &World) -> f32 {
    long_option(w, "monster_wander_group_radius", 2).max(0) as f32
}

#[allow(clippy::cast_precision_loss)] // small option values
fn pause(w: &World) -> f64 {
    let min = long_option(w, "monster_wander_pause_min", 10).max(0) as f32;
    let max = (long_option(w, "monster_wander_pause_max", 40) as f32).max(min);
    ThreadSafeRandom::next_float(min, max)
}

#[allow(clippy::cast_precision_loss)] // small option values
fn call_delay(w: &World) -> f64 {
    long_option(w, "monster_wander_call_delay_ms", 1500).max(0) as f64 / 1000.0
}

/// The asleep monster's wander think, from its monster tick.
pub fn tick(w: &mut World, this: ObjectGuid, now: f64) {
    if now < state(w, this).next_time {
        return;
    }
    let on = enabled(w);
    if !on && state(w, this).outing == Outing::None {
        let s = state_mut(w, this);
        s.next_time = now + RECHECK;
        s.scheduled = false;
        return;
    }
    if !can_wander(w, this) {
        state_mut(w, this).next_time = f64::INFINITY;
        return;
    }
    let Some(h) = w.objects.get(this).and_then(|o| o.phys) else {
        return;
    };
    if monster::monster_state(w, this) != State::Idle
        || monster_combat::is_dead(w.objects.get(this).expect("ticking"))
        || monster_awareness::emote_manager_is_busy(w, this)
    {
        state_mut(w, this).next_time = now + 1.0;
        return;
    }
    if motion::is_moving_to(w, h) {
        state_mut(w, this).next_time = now + 0.5;
        return;
    }
    let Some(pos) = phys_ext::position(w, h) else {
        return;
    };

    // a leg has ended: look round, and give the wander up if it was stopped short
    if let Some(leg) = state_mut(w, this).leg.take() {
        if flat_distance(&pos, &leg) > AT_HOME {
            state_mut(w, this).legs_left = 0;
        }
        monster_awareness::check_targets(w, this);
        state_mut(w, this).next_time = now + leg_pause();
        return;
    }

    let Some(own_home) = home(w, this) else {
        return;
    };
    let s = state(w, this);
    if s.outing == Outing::None {
        if on {
            start_outing(w, this, h, &pos, &own_home, now);
        }
        return;
    }
    if on && s.legs_left > 0 {
        state_mut(w, this).legs_left -= 1;
        let radius = outing_radius(w, this);
        if !walk_leg(w, this, h, &pos, &own_home, radius) {
            state_mut(w, this).legs_left = 0;
        }
        state_mut(w, this).next_time = now + 0.5;
        return;
    }
    go_home(w, this, h, &pos, &own_home, now);
}

/// The asleep monster at home decides whether to go out, and starts the first leg.
fn start_outing(
    w: &mut World,
    this: ObjectGuid,
    h: PhysHandle,
    pos: &PPosition,
    home: &PPosition,
    now: f64,
) {
    // first look: spread the monsters' wanders out
    if !state(w, this).scheduled {
        let first = ThreadSafeRandom::next_float(0.0, 1.0) * pause(w);
        let s = state_mut(w, this);
        s.scheduled = true;
        s.next_time = now + first;
        return;
    }
    if flat_distance(pos, home) > STRAY.max(group_radius(w)) {
        // somewhere else (put there, or not quite home): left as ACE leaves it
        state_mut(w, this).next_time = now + RECHECK;
        return;
    }
    let group = group_of(w, this);
    #[allow(clippy::cast_precision_loss)] // a handful of monsters
    let outing = if group.is_empty() {
        Outing::Stroll
    } else if !group.iter().any(|&g| state(w, g).outing == Outing::Scout)
        && ThreadSafeRandom::next_float(0.0, 1.0) < 1.0 / (group.len() + 1) as f64
    {
        Outing::Scout
    } else if ThreadSafeRandom::next_float(0.0, 1.0) < f64::from(SHUFFLE_CHANCE) {
        Outing::Shuffle
    } else {
        state_mut(w, this).next_time = now + pause(w);
        return;
    };
    let legs = if outing == Outing::Shuffle {
        1
    } else {
        u8::try_from(ThreadSafeRandom::next(2, 4)).expect("2 to 4")
    };
    {
        let s = state_mut(w, this);
        s.outing = outing;
        s.legs_left = legs - 1;
        s.trail.clear();
        s.home_tries = 0;
    }
    let radius = outing_radius(w, this);
    if walk_leg(w, this, h, pos, home, radius) {
        state_mut(w, this).next_time = now + 0.5;
    } else {
        // nowhere to go this time
        let s = state_mut(w, this);
        s.outing = Outing::None;
        s.legs_left = 0;
        s.next_time = now + RECHECK;
    }
}

/// How far from home this outing may go: the shuffle's radius, or the wander radius kept inside
/// the monster's leash.
fn outing_radius(w: &mut World, this: ObjectGuid) -> f32 {
    if state(w, this).outing == Outing::Shuffle {
        return group_radius(w);
    }
    let leash = monster_navigation::home_radius_sq(w, this).sqrt() - LEASH_MARGIN;
    wander_radius(w).min(leash).max(0.0)
}

/// Picks a spot within `radius` of home and a leg's walk from `pos` that the monster can walk to,
/// and starts walking there; false when none is found.
fn walk_leg(
    w: &mut World,
    this: ObjectGuid,
    h: PhysHandle,
    pos: &PPosition,
    home: &PPosition,
    radius: f32,
) -> bool {
    if radius < LEG_MIN {
        return false;
    }
    let mut sweeps = 0;
    for _ in 0..24 {
        if sweeps == 3 {
            break;
        }
        #[allow(clippy::cast_possible_truncation)] // a point in a landblock
        let (a, r) = (
            ThreadSafeRandom::next_float(0.0, std::f32::consts::TAU) as f32,
            radius * (ThreadSafeRandom::next_float(0.0, 1.0) as f32).sqrt(),
        );
        let mut spot = *home;
        spot.frame.origin.x += r * math::cosf(a);
        spot.frame.origin.y += r * math::sinf(a);
        let leg = flat_distance(pos, &spot);
        if !(LEG_MIN..=LEG_MAX).contains(&leg) {
            continue;
        }
        sweeps += 1;
        if let Some(end) = sweep(w, this, h, pos, &spot) {
            state_mut(w, this).trail.push(*pos);
            walk(w, this, end);
            return true;
        }
    }
    false
}

/// Walks home: straight there when the way is clear, else back along the legs it came by.
fn go_home(
    w: &mut World,
    this: ObjectGuid,
    h: PhysHandle,
    pos: &PPosition,
    home: &PPosition,
    now: f64,
) {
    if flat_distance(pos, home) <= AT_HOME || state(w, this).home_tries >= HOME_TRIES {
        let scout = state(w, this).outing == Outing::Scout;
        // a scout stands with its group a while longer
        let rest = pause(w) * if scout { 2.0 } else { 1.0 };
        let s = state_mut(w, this);
        s.outing = Outing::None;
        s.trail.clear();
        s.legs_left = 0;
        s.next_time = now + rest;
        return;
    }
    state_mut(w, this).home_tries += 1;
    let to = if sweep(w, this, h, pos, home).is_some() {
        state_mut(w, this).trail.clear();
        *home
    } else if let Some(back) = state_mut(w, this).trail.pop() {
        let mut back = back;
        back.frame.rotation = facing(pos, &back);
        back
    } else {
        *home
    };
    walk(w, this, to);
    state_mut(w, this).next_time = now + 0.5;
}

/// Starts the walk to `to` (a MoveToPosition with no running), sent to the clients around.
fn walk(w: &mut World, this: ObjectGuid, to: PPosition) {
    let to_location = physics_position_to_location(&to);
    creature_navigation::creature_move_to_position(w, this, &to_location, 0.0, true, None, None);
    state_mut(w, this).leg = Some(to);
}

/// Sweeps the monster's body from `from` to `spot` (across) in pieces along the ground, through
/// the world's collision with the creatures about set aside: where it ends, facing the way it went,
/// when it reaches the spot on walkable dry ground, outdoors or indoors as it started and on the
/// same landblock; nothing when it is stopped, falls or wades on the way.
fn sweep(
    w: &mut World,
    this: ObjectGuid,
    h: PhysHandle,
    from: &PPosition,
    spot: &PPosition,
) -> Option<PPosition> {
    let indoors = !from.cell.is_outdoor();
    let landblock = from.cell.landblock();
    with_creatures_set_aside(w, this, |w| {
        let mut at = *from;
        let mut ground: Option<Vec3> = None;
        for _ in 0..64 {
            let left = Vec3::new(
                spot.frame.origin.x - at.frame.origin.x,
                spot.frame.origin.y - at.frame.origin.y,
                0.0,
            );
            let across = (left.x * left.x + left.y * left.y).sqrt();
            if across <= REACHED {
                let mut end = at;
                end.frame.rotation = facing(from, &end);
                return Some(end);
            }
            let part = (SWEEP_PIECE / across).min(1.0);
            let (dx, dy) = (left.x * part, left.y * part);
            let mut to = at;
            to.frame.origin.x += dx;
            to.frame.origin.y += dy;
            to.frame.origin.z += ground.map_or(0.0, |n| -(n.x * dx + n.y * dy) / n.z);
            let t = phys_ext::transition(w, h, &at, &to, false)?;
            let c = &t.collision_info;
            if !c.contact_plane_valid
                || c.contact_plane_is_water
                || !dereth_physics::is_valid_walkable(c.contact_plane.normal)
            {
                return None;
            }
            let end = t.sphere_path.curr_pos;
            if end.cell.landblock() != landblock || end.cell.is_outdoor() == indoors {
                return None;
            }
            let moved = math::hypotf(
                end.frame.origin.x - at.frame.origin.x,
                end.frame.origin.y - at.frame.origin.y,
            );
            if moved + REACHED < (dx * dx + dy * dy).sqrt() {
                return None;
            }
            ground = Some(c.contact_plane.normal);
            at = end;
        }
        None
    })
}

/// Runs `f` with the other creatures on the monster's landblock ethereal and ignoring collisions,
/// putting their states back afterwards.
fn with_creatures_set_aside<T>(
    w: &mut World,
    this: ObjectGuid,
    f: impl FnOnce(&mut World) -> T,
) -> T {
    let bodies: Vec<PhysHandle> = landblock_creatures(w, this)
        .into_iter()
        .filter(|&g| g != this)
        .filter_map(|g| w.objects.get(g).and_then(|o| o.phys))
        .collect();
    let mut kept = Vec::with_capacity(bodies.len());
    for b in bodies {
        if let Some(o) = w.physics.get_mut(b) {
            kept.push((b, o.state));
            o.state.set_ethereal_bit(true);
            o.state.set_ignores_collisions(true);
        }
    }
    let r = f(w);
    for (b, s) in kept {
        if let Some(o) = w.physics.get_mut(b) {
            o.state = s;
        }
    }
    r
}

/// The creatures on the monster's landblock.
fn landblock_creatures(w: &World, this: ObjectGuid) -> Vec<ObjectGuid> {
    let Some(lb) = w
        .objects
        .get(this)
        .and_then(|o| o.current_landblock)
        .and_then(|id| w.landblock_manager.landblocks.get(id))
    else {
        return Vec::new();
    };
    lb.world_object_guids()
        .copied()
        .filter(|&g| w.objects.get(g).is_some_and(WorldObject::is_creature))
        .collect()
}

/// The other monsters of this monster's group: on its landblock, able to wander, alive, spawned
/// by the same generator (or both by none) with homes within [`GROUP_LINK`] of its own.
#[must_use]
pub fn group_of(w: &mut World, this: ObjectGuid) -> Vec<ObjectGuid> {
    let Some(own_home) = home(w, this) else {
        return Vec::new();
    };
    let spawner = generator(w, this);
    let mut group = Vec::new();
    for g in landblock_creatures(w, this) {
        if g == this
            || generator(w, g) != spawner
            || w.objects.get(g).is_some_and(monster_combat::is_dead)
            || !home(w, g).is_some_and(|h| flat_distance(&h, &own_home) <= GROUP_LINK)
            || !can_wander(w, g)
        {
            continue;
        }
        group.push(g);
    }
    group
}

fn generator(w: &World, g: ObjectGuid) -> Option<ObjectGuid> {
    w.objects
        .get(g)
        .and_then(|o| o.wo.world_object_generators.generator)
}

fn home(w: &World, g: ObjectGuid) -> Option<PPosition> {
    w.objects
        .get(g)
        .and_then(|o| o.get_position(PositionType::Home))
        .map(|p| phys_ext::to_physics_position(&p))
}

/// Whether the monster may ever wander (worked out once): a plain attackable creature (no NPC,
/// vendor, pet or player), not immobile or static, with a walk in its motion table and no emote
/// that moves it.
pub fn can_wander(w: &mut World, this: ObjectGuid) -> bool {
    if !w.objects.get(this).is_some_and(|o| o.creature.is_some()) {
        return false;
    }
    if let Some(v) = state(w, this).can_wander {
        return v;
    }
    let v = can_wander_uncached(w, this);
    state_mut(w, this).can_wander = Some(v);
    v
}

fn can_wander_uncached(w: &World, this: ObjectGuid) -> bool {
    let Some(o) = w.objects.get(this) else {
        return false;
    };
    class_of(w, this) == Class::Creature
        && o.attackable()
        && !o.ai_immobile()
        && (o.tolerance().0 & Tolerance::NoAttack.0) == 0
        && !phys_ext::get_physics_state(w, this, PhysicsState::Static)
        && o.get_position(PositionType::Home).is_some()
        && !moves_by_emote(o)
        && motion_table::get_motion_data(w, o.motion_table_id(), MotionCommand::WalkForward.0, None)
            .is_some_and(|m| {
                m.velocity.is_some_and(|v| v.y != 0.0) || motion_table::get_anim_dist(w, &m) > 0.0
            })
}

/// Whether one of the creature's emotes moves it.
fn moves_by_emote(o: &WorldObject) -> bool {
    o.biota.properties_emote.as_ref().is_some_and(|sets| {
        sets.iter().any(|set| {
            set.properties_emote_action.iter().any(|a| {
                [EmoteType::Move, EmoteType::MoveHome, EmoteType::MoveToPos]
                    .iter()
                    .any(|t| a.r#type == t.0.cast_unsigned())
            })
        })
    })
}

/// The awake monster's wander is over: a leg under way is stopped, and once asleep again it walks
/// home (a scout stays its group's scout until then).
pub fn on_awake(w: &mut World, this: ObjectGuid) {
    let s = state(w, this);
    if s.outing == Outing::None && s.leg.is_none() {
        return;
    }
    let walking = state_mut(w, this).leg.take().is_some();
    state_mut(w, this).legs_left = 0;
    if walking {
        if let Some(h) = w.objects.get(this).and_then(|o| o.phys) {
            motion::cancel_move_to(w, h, empyrean_entity::enums::WeenieError::ActionCancelled);
        }
    }
}

/// A scout woken by a player calls its group after the call delay, if it is still alive and
/// fighting then.
pub fn on_wake_up(w: &mut World, this: ObjectGuid) {
    if !enabled(w) || state(w, this).outing != Outing::Scout {
        return;
    }
    let mut chain = ActionChain::new();
    chain.add_delay_seconds(w, call_delay(w));
    chain.add_action(Actor::Object(this), move |w| call_group(w, this));
    chain.enqueue_chain(w);
}

/// The scout's call: each asleep member of its group whose leash reaches the scout's target, and
/// that can walk to it, wakes with that target, as a friend alerted nearby would.
pub fn call_group(w: &mut World, this: ObjectGuid) {
    let Some(o) = w.objects.get(this) else {
        return;
    };
    if monster_combat::is_dead(o) || !monster_awareness::is_awake(w, this) {
        return;
    }
    let Some(target) = monster_combat::attack_target(w, this) else {
        return;
    };
    let Some(target_pos) = w
        .objects
        .get(target)
        .and_then(|t| t.phys)
        .and_then(|t| phys_ext::position(w, t))
    else {
        return;
    };
    for member in group_of(w, this) {
        if monster_awareness::is_awake(w, member)
            || monster::monster_state(w, member) != State::Idle
            || w.objects
                .get(member)
                .is_some_and(|m| (m.tolerance().0 & creature_combat::ALERT_EXCLUDE.0) != 0)
        {
            continue;
        }
        let (Some(member_home), Some(h)) =
            (home(w, member), w.objects.get(member).and_then(|m| m.phys))
        else {
            continue;
        };
        let leash = monster_navigation::home_radius_sq(w, member).sqrt() - LEASH_MARGIN;
        let Some(pos) = phys_ext::position(w, h) else {
            continue;
        };
        if flat_distance(&member_home, &target_pos) > leash
            || flat_distance(&pos, &target_pos) > monster_navigation::MAX_CHASE_RANGE
            || sweep(w, member, h, &pos, &target_pos).is_none()
        {
            continue;
        }
        if creature_combat::same_faction(w, member, target) {
            creature_combat::add_retaliate_target(w, member, target);
        }
        if creature_combat::potential_foe(w, this, target) {
            if creature_combat::potential_foe(w, member, target) {
                creature_combat::add_retaliate_target(w, member, target);
            } else {
                continue;
            }
        }
        monster_combat::set_attack_target(w, member, Some(target));
        monster_awareness::wake_up(w, member, false);
    }
}

/// The distance across between two positions, in metres (landblocks are 192 m).
#[must_use]
pub fn flat_distance(a: &PPosition, b: &PPosition) -> f32 {
    let block = |c: u32, shift: u32| f32::from(u8::try_from((c >> shift) & 0xFF).expect("a byte"));
    let dx =
        (block(b.cell.0, 24) - block(a.cell.0, 24)) * 192.0 + b.frame.origin.x - a.frame.origin.x;
    let dy =
        (block(b.cell.0, 16) - block(a.cell.0, 16)) * 192.0 + b.frame.origin.y - a.frame.origin.y;
    math::hypotf(dx, dy)
}

/// The rotation facing from `from` towards `to` (heading 0 is north, +y).
fn facing(from: &PPosition, to: &PPosition) -> Quat {
    let (dx, dy) = (
        to.frame.origin.x - from.frame.origin.x,
        to.frame.origin.y - from.frame.origin.y,
    );
    if dx == 0.0 && dy == 0.0 {
        return from.frame.rotation;
    }
    let half = math::atan2f(-dx, dy) / 2.0;
    Quat::new(math::cosf(half), 0.0, 0.0, math::sinf(half))
}

#[allow(clippy::cast_possible_truncation)] // seconds
fn leg_pause() -> f64 {
    ThreadSafeRandom::next_float(LEG_PAUSE.0, LEG_PAUSE.1)
}
