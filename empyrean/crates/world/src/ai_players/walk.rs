//! AI Players walk as a client does: the motion (`MoveToState`) when they start, stop or sit,
//! and their position (`AutonomousPosition`) as they go, each through the server's own handlers,
//! so the server checks and broadcasts the movement as it does a client's.

use dereth_protocol::movement::{
    AutonomousPosition, MoveTimestamps, MoveToStatePack, MovementAutonomousPosition,
    MovementMoveToState, RawMotionState,
};
use dereth_protocol::types::space::{Frame, PositionWire, Quat, Vec3};
use dereth_protocol::Message;
use empyrean_entity::{LandblockId, ObjectGuid, Position};
use empyrean_net::ClientMessage;

use super::planner::Planner;
use crate::entity::position_extensions;
use crate::network::managers::inbound_message_manager;
use crate::World;
use dereth_primitives::num::math as m;

/// `MotionCommand.WalkForward` (run with the run key held), `Sitting`, and the hold keys.
const WALK_FORWARD: u32 = 0x4500_0005;
const SITTING: u32 = 0x4100_0013;
const HOLD_NONE: u32 = 1;
const HOLD_RUN: u32 = 2;

/// Seconds between position steps.
const STEP: f64 = 0.5;
/// The longest route planned at once; a longer trip goes in hops.
const HOP: f32 = 180.0;
/// Close enough to a corner to turn for the next.
const ARRIVE: f32 = 1.0;
/// Seconds without a metre of progress that count as stuck.
const STUCK_AFTER: f64 = 3.0;
/// Routes planned again before a walk is given up.
const REPLANS: u32 = 3;
/// `MotionInterp.RunAnimSpeed`: metres a second at a run rate of 1.
const RUN_ANIM_SPEED: f32 = 4.0;
/// `MotionInterp.WalkAnimSpeed`: metres a second at a walk.
pub const WALK_SPEED: f32 = 3.12;
/// Metres from its town's centre within which an AI Player walks rather than runs.
pub const TOWN_PACE: f32 = 180.0;
/// Metres short of its last stride that count as the stride not taken, and metres from where it
/// took it that count as held there.
const MISSED: f32 = 0.5;
const HELD: f32 = 0.2;
/// Metres it backs off a wall it is stuck against.
const BACK_OFF: f32 = 1.2;

/// How a walk ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Arrived,
    Failed,
}

/// A walk under way.
#[derive(Debug, Clone)]
pub struct Walk {
    /// Where to, in world metres, and how close counts.
    pub to: [f32; 2],
    pub reach: f32,
    /// The current hop's corners, once planned.
    route: Option<Vec<[f32; 3]>>,
    next: usize,
    moving: bool,
    next_step: f64,
    check_at: f64,
    check_from: [f32; 2],
    replans: u32,
    pub outcome: Option<Outcome>,
    /// Walks rather than runs in town, and keeps off the walls; whether its motion is a walk now.
    stroll: bool,
    wide: bool,
    walking: bool,
    /// Where its last stride was from and to.
    sent: Option<([f32; 2], [f32; 2])>,
}

/// A position in world metres: x east, y north, z up.
#[must_use]
pub fn global(p: &Position) -> [f32; 3] {
    let raw = p.landblock_id().raw();
    #[allow(clippy::cast_precision_loss)]
    let block = |n: u32| (n & 0xFF) as f32 * 192.0;
    [
        block(raw >> 24) + p.position_x,
        block(raw >> 16) + p.position_y,
        p.position_z,
    ]
}

/// The outdoor position at world metres `x`, `y`, on the ground, facing `heading` (radians,
/// clockwise from north).
#[must_use]
pub fn ground_at(w: &World, x: f32, y: f32, heading: f32) -> Position {
    let max = 256.0 * 192.0 - 0.01;
    let (x, y) = (x.clamp(0.0, max), y.clamp(0.0, max));
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let (bx, by) = ((x / 192.0) as u32, (y / 192.0) as u32);
    #[allow(clippy::cast_precision_loss)]
    let (lx, ly) = (x - bx as f32 * 192.0, y - by as f32 * 192.0);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let cell = ((lx / 24.0) as u32).min(7) * 8 + ((ly / 24.0) as u32).min(7) + 1;
    let mut p = Position::new();
    p.set_landblock_id(LandblockId::new(bx << 24 | by << 16 | cell));
    p.position_x = lx;
    p.position_y = ly;
    p.position_z = 0.0;
    p.position_z = position_extensions::get_terrain_z(w, &p);
    // A turn of `heading` clockwise about the up axis.
    let half = -heading / 2.0;
    p.rotation_w = m::cosf(half);
    p.rotation_x = 0.0;
    p.rotation_y = 0.0;
    p.rotation_z = m::sinf(half);
    p
}

pub(crate) fn wire(p: &Position) -> PositionWire {
    PositionWire {
        objcell_id: p.cell(),
        frame: Frame {
            origin: Vec3 {
                x: p.position_x,
                y: p.position_y,
                z: p.position_z,
            },
            orientation: Quat {
                w: p.rotation_w,
                x: p.rotation_x,
                y: p.rotation_y,
                z: p.rotation_z,
            },
        },
    }
}

/// Sends `m` as AI Player `id`'s client would, through the server's own handler.
pub fn send<M: Message>(w: &mut World, id: u32, m: &M) {
    let Some(bot) = w.ai_players.bots.get_mut(&id) else {
        return;
    };
    bot.stamp = bot.stamp.wrapping_add(1);
    let (stamp, session) = (bot.stamp, bot.session);
    let Ok(data) = dereth_protocol::actions::pack_action(stamp, m) else {
        return;
    };
    if let Some(message) = ClientMessage::new(data) {
        inbound_message_manager::handle_client_message(w, message, session);
    }
}

/// The motion an AI Player last sent: standing (or sitting), at a walk or at a run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Gait {
    #[default]
    Still,
    Walk,
    Run,
}

/// Seconds without a step after which an AI Player still walking or running stops, as a client
/// lets go of its keys.
const SETTLE: f64 = 0.8;

/// The movement timestamps AI Player `id`'s client sends: its character's own, as the server last
/// sent them.
fn stamps(w: &mut World, id: u32) -> MoveTimestamps {
    let p = w
        .ai_players
        .bots
        .get(&id)
        .and_then(|b| w.sessions.player(b.session));
    p.map_or_else(MoveTimestamps::default, |p| stamps_of(w, p))
}

/// Character `p`'s own movement timestamps, as the server last sent them.
pub(crate) fn stamps_of(w: &mut World, p: ObjectGuid) -> MoveTimestamps {
    use crate::network::game_messages::game_message::ushort_sequence;
    use crate::network::sequence::sequence_type::SequenceType as S;
    let Some(o) = w.objects.get_mut(p) else {
        return MoveTimestamps::default();
    };
    let mut of = |t| ushort_sequence(&o.sequences.get_current_sequence(t));
    MoveTimestamps {
        instance: of(S::ObjectInstance),
        server_control: of(S::ObjectServerControl),
        teleport: of(S::ObjectTeleport),
        force_position: of(S::ObjectForcePosition),
    }
}

/// Sends AI Player `id`'s motion at `at`, as its `gait` now.
fn motion(w: &mut World, id: u32, at: &Position, raw_motion_state: RawMotionState, gait: Gait) {
    let m = MovementMoveToState(MoveToStatePack {
        raw_motion_state,
        position: wire(at),
        timestamps: stamps(w, id),
        contact: true,
        longjump_mode: false,
    });
    let now = super::now(w);
    if let Some(b) = w.ai_players.bots.get_mut(&id) {
        b.gait = gait;
        b.stepped_at = now;
    }
    send(w, id, &m);
}

/// The motion of a run forward, and of standing still.
pub(crate) fn running() -> RawMotionState {
    RawMotionState {
        current_holdkey: Some(HOLD_RUN),
        forward_command: Some(WALK_FORWARD),
        forward_holdkey: Some(HOLD_RUN),
        ..RawMotionState::default()
    }
}

pub(crate) fn standing() -> RawMotionState {
    RawMotionState {
        current_holdkey: Some(HOLD_NONE),
        ..RawMotionState::default()
    }
}

fn run(w: &mut World, id: u32, at: &Position) {
    motion(w, id, at, running(), Gait::Run);
}

fn stroll(w: &mut World, id: u32, at: &Position) {
    let raw = RawMotionState {
        current_holdkey: Some(HOLD_NONE),
        forward_command: Some(WALK_FORWARD),
        forward_holdkey: Some(HOLD_NONE),
        ..RawMotionState::default()
    };
    motion(w, id, at, raw, Gait::Walk);
}

/// Steps on to `to`, at a walk or a run: a new motion when it was not already moving so. Opens a
/// closed door in its way first; stops short of one it cannot open.
fn pace(w: &mut World, id: u32, to: &Position, walking: bool) {
    // A door it cannot open in the way: it stops short, as a client's body would.
    if open_doors_ahead(w, id, to) {
        let p = w
            .ai_players
            .bots
            .get(&id)
            .filter(|b| b.gait != Gait::Still)
            .and_then(|b| w.sessions.player(b.session));
        if let Some(p) = p {
            stand(w, id, p);
        }
        return;
    }
    let gait = w.ai_players.bots.get(&id).map_or(Gait::Still, |b| b.gait);
    match (gait, walking) {
        (Gait::Walk, true) | (Gait::Run, false) => moved(w, id, to),
        (_, true) => stroll(w, id, to),
        (_, false) => run(w, id, to),
    }
}

fn halt(w: &mut World, id: u32, at: &Position) {
    motion(w, id, at, standing(), Gait::Still);
}

fn moved(w: &mut World, id: u32, at: &Position) {
    let m = MovementAutonomousPosition(AutonomousPosition {
        position: wire(at),
        timestamps: stamps(w, id),
        contact: 1,
    });
    let now = super::now(w);
    if let Some(b) = w.ai_players.bots.get_mut(&id) {
        b.stepped_at = now;
    }
    send(w, id, &m);
}

/// AI Player `id` sits down where it stands.
pub fn sit(w: &mut World, id: u32, p: ObjectGuid) {
    let Some(at) = w.objects.get(p).and_then(|o| o.location()) else {
        return;
    };
    let raw = RawMotionState {
        current_holdkey: Some(HOLD_NONE),
        forward_command: Some(SITTING),
        ..RawMotionState::default()
    };
    motion(w, id, &at, raw, Gait::Still);
}

/// AI Player `id` stops if it has taken no step for a while but its motion still walks or runs
/// it (the server moves it on its motion): whatever it was doing, it stopped.
pub fn settle(w: &mut World, id: u32, p: ObjectGuid, now: f64) {
    let moving = w
        .ai_players
        .bots
        .get(&id)
        .is_some_and(|b| b.gait != Gait::Still && now - b.stepped_at > SETTLE);
    if moving {
        stand(w, id, p);
    }
}

/// AI Player `id` stands still (up, if it was sitting).
pub fn stand(w: &mut World, id: u32, p: ObjectGuid) {
    if let Some(at) = w.objects.get(p).and_then(|o| o.location()) {
        halt(w, id, &at);
    }
}

/// AI Player `id` sets off for world metres `to`, to within `reach`: walking in town, and
/// keeping off the walls unless it hunts or keeps a post.
pub fn go(w: &mut World, id: u32, to: [f32; 2], reach: f32) {
    let Some(bot) = w.ai_players.bots.get(&id) else {
        return;
    };
    let wide = bot.hunt.is_none() && bot.fellow.is_none() && !bot.advocate;
    set_off(w, id, to, reach, wide);
}

/// AI Player `id` walks to a building's door at world metres `to`: by a route that may pass close
/// to walls.
pub fn go_to_door(w: &mut World, id: u32, to: [f32; 2]) {
    set_off(w, id, to, 1.0, false);
}

fn set_off(w: &mut World, id: u32, to: [f32; 2], reach: f32, wide: bool) {
    let Some(bot) = w.ai_players.bots.get_mut(&id) else {
        return;
    };
    let stroll = bot.fellow.is_none();
    bot.walk = Some(Walk {
        to,
        reach,
        route: None,
        next: 0,
        moving: false,
        next_step: 0.0,
        check_at: 0.0,
        check_from: [0.0, 0.0],
        replans: 0,
        outcome: None,
        stroll,
        wide,
        walking: false,
        sent: None,
    });
    plan(w, id);
}

/// AI Player `id` runs straight at world metres `to` (a monster that moves), to within `reach`.
pub fn chase(w: &mut World, id: u32, p: ObjectGuid, to: [f32; 2], reach: f32, now: f64) {
    head_for(w, id, p, to, reach, now, false);
}

/// As [`chase`]; at a walk in town when `stroll`.
fn head_for(
    w: &mut World,
    id: u32,
    p: ObjectGuid,
    to: [f32; 2],
    reach: f32,
    now: f64,
    stroll: bool,
) {
    let Some(bot) = w.ai_players.bots.get_mut(&id) else {
        return;
    };
    let moved = bot.walk.as_ref().is_none_or(|wk| {
        wk.outcome.is_some() || m::hypotf(wk.to[0] - to[0], wk.to[1] - to[1]) > 2.0
    });
    if moved {
        let carried = bot.walk.take();
        let running = std::mem::take(&mut bot.running);
        bot.walk = Some(Walk {
            to,
            reach,
            route: Some(vec![[to[0], to[1], 0.0]]),
            next: 0,
            moving: running
                || carried
                    .as_ref()
                    .is_some_and(|wk| wk.moving && wk.outcome.is_none()),
            next_step: 0.0,
            check_at: 0.0,
            check_from: [0.0, 0.0],
            replans: REPLANS,
            outcome: None,
            stroll,
            wide: false,
            walking: carried.as_ref().is_some_and(|wk| wk.walking),
            sent: None,
        });
    }
    step(w, id, p, now);
}

/// AI Player `id` stops where it is, if it was walking.
pub fn halt_here(w: &mut World, id: u32, p: ObjectGuid) {
    let Some(bot) = w.ai_players.bots.get_mut(&id) else {
        return;
    };
    let walking = bot
        .walk
        .take()
        .is_some_and(|wk| wk.moving && wk.outcome.is_none());
    let running = std::mem::take(&mut bot.running);
    if walking || running || bot.gait != Gait::Still {
        stand(w, id, p);
    }
}

/// Metres from a closed door an AI Player works it when asked.
const DOOR_REACH: f32 = 5.0;
/// Metres either side of a doorway's middle a way goes through it, and metres past its stride an
/// AI Player looks for a door to open.
const DOOR_WIDE: f32 = 1.5;
const DOOR_AHEAD: f32 = 3.0;

/// The doors of AI Player `p`'s landblock, found once the landblock has made its objects, and
/// where it stands.
fn doors_here(w: &mut World, p: ObjectGuid) -> Option<(Vec<ObjectGuid>, Position)> {
    let (lb, at) = w
        .objects
        .get(p)
        .and_then(|o| Some((o.current_landblock?, o.location()?)))?;
    let key = lb.landblock();
    let made = w
        .landblock_manager
        .landblocks
        .get(lb)
        .is_some_and(|l| l.create_world_objects_completed());
    if made && !w.ai_players.doors.contains_key(&key) {
        let doors: Vec<ObjectGuid> = w
            .landblock_manager
            .landblocks
            .get(lb)
            .map(|l| l.get_all_world_objects_for_diagnostics())
            .unwrap_or_default()
            .into_iter()
            .filter(|g| {
                w.objects.get(*g).is_some_and(|o| {
                    o.biota.weenie_type == empyrean_entity::enums::WeenieType::Door
                })
            })
            .collect();
        w.ai_players.doors.insert(key, doors);
    }
    Some((w.ai_players.doors.get(&key)?.clone(), at))
}

/// The closed doors of `doors` that `near` accepts.
fn closed_doors(
    w: &World,
    doors: &[ObjectGuid],
    near: impl Fn(&Position) -> bool,
) -> Vec<ObjectGuid> {
    doors
        .iter()
        .copied()
        .filter(|g| {
            w.objects
                .get(*g)
                .is_some_and(|o| !o.is_open() && o.location().is_some_and(|l| near(&l)))
        })
        .collect()
}

/// Whether the way from world metres `from` to `to` goes through the doorway of the door at
/// `door`: across the plane of its leaf, within [`DOOR_WIDE`] of its middle.
fn through_door(from: [f32; 3], to: [f32; 3], door: &Position) -> bool {
    let d = global(door);
    if (d[2] - from[2]).abs() > 2.5 {
        return false;
    }
    let yaw = 2.0 * m::atan2f(door.rotation_z, door.rotation_w);
    let (s, c) = (m::sinf(yaw), m::cosf(yaw));
    // The leaf lies along its x; the way through is along its y.
    let side = |p: [f32; 3]| -(p[0] - d[0]) * s + (p[1] - d[1]) * c;
    let (a, b) = (side(from), side(to));
    if a * b > 0.0 || (a - b).abs() < 1e-4 {
        return false;
    }
    let k = a / (a - b);
    let x = [
        from[0] + (to[0] - from[0]) * k,
        from[1] + (to[1] - from[1]) * k,
    ];
    ((x[0] - d[0]) * c + (x[1] - d[1]) * s).abs() <= DOOR_WIDE
}

/// AI Player `p` works the closed doors within reach ([`super::doors`]): when a real player asks,
/// or on its way into or out of a shop.
pub fn open_doors(w: &mut World, p: ObjectGuid) {
    open_doors_near(w, p);
}

/// As [`open_doors`]; answers how many it used.
pub fn open_doors_near(w: &mut World, p: ObjectGuid) -> usize {
    let Some((doors, at)) = doors_here(w, p) else {
        return 0;
    };
    let here = global(&at);
    let near = closed_doors(w, &doors, |l| {
        let d = global(l);
        m::hypotf(m::hypotf(d[0] - here[0], d[1] - here[1]), d[2] - here[2]) <= DOOR_REACH
    });
    let id = p.full();
    let now = super::now(w);
    let mut used = 0;
    for door in near {
        used +=
            usize::from(super::doors::work(w, id, p, door, false, now) == super::doors::Shut::Used);
    }
    used
}

/// AI Player `id` works a closed door in its way to `to` and a little beyond ([`super::doors`]),
/// as a player opens one to go through. Answers whether a door still shuts its way to `to`, noting
/// it and what it asks.
fn open_doors_ahead(w: &mut World, id: u32, to: &Position) -> bool {
    let Some(p) = w
        .ai_players
        .bots
        .get(&id)
        .and_then(|b| w.sessions.player(b.session))
    else {
        return false;
    };
    let Some((doors, at)) = doors_here(w, p) else {
        return false;
    };
    if doors.is_empty() {
        return false;
    }
    let (here, there) = (global(&at), global(to));
    let (dx, dy) = (there[0] - here[0], there[1] - here[1]);
    let len = m::hypotf(dx, dy);
    if len < 0.01 {
        return false;
    }
    let beyond = |k: f32| {
        let r = k / len;
        [here[0] + dx * r, here[1] + dy * r, there[2]]
    };
    let ahead = beyond(len + DOOR_AHEAD);
    let now = super::now(w);
    let mut shut = None;
    for door in closed_doors(w, &doors, |l| through_door(here, ahead, l)) {
        let s = super::doors::work(w, id, p, door, true, now);
        shut = Some((door, s));
    }
    // A body's width past the stride.
    let stride = beyond(len + 0.5);
    let blocked = !closed_doors(w, &doors, |l| through_door(here, stride, l)).is_empty();
    if let (true, Some((door, s)), Some(b)) = (blocked, shut, w.ai_players.bots.get_mut(&id)) {
        b.shut = Some((door, s, now));
    }
    blocked
}

/// AI Player `id` runs on to `to`, a spot it can stand on, sent as its client's next position.
pub fn run_to(w: &mut World, id: u32, to: &Position) {
    let Some(bot) = w.ai_players.bots.get_mut(&id) else {
        return;
    };
    bot.walk = None;
    bot.running = true;
    pace(w, id, to, false);
}

/// AI Player `id` turns where it stands to face `t`, as a client turns before it attacks.
pub fn turn_to(w: &mut World, id: u32, p: ObjectGuid, t: ObjectGuid) {
    let (Some(mut at), Some(them)) = (
        w.objects.get(p).and_then(|o| o.location()),
        w.objects.get(t).and_then(|o| o.location()),
    ) else {
        return;
    };
    face(&mut at, global(&them));
    halt(w, id, &at);
}

/// AI Player `id` steps onto `to`, a stride away, and stops there.
pub fn step_onto(w: &mut World, id: u32, to: &Position) {
    moved(w, id, to);
    halt(w, id, to);
}

/// AI Player `id` turns where it stands to face world metres `toward`.
pub fn face_spot(w: &mut World, id: u32, p: ObjectGuid, toward: [f32; 2]) {
    let Some(mut at) = w.objects.get(p).and_then(|o| o.location()) else {
        return;
    };
    let mut t = global(&at);
    t[0] = toward[0];
    t[1] = toward[1];
    face(&mut at, t);
    halt(w, id, &at);
}

/// Turns `at` to face world metres `toward`.
pub fn face(at: &mut Position, toward: [f32; 3]) {
    let here = global(at);
    let (dx, dy) = (toward[0] - here[0], toward[1] - here[1]);
    if dx.abs() < 0.01 && dy.abs() < 0.01 {
        return;
    }
    let half = -m::atan2f(dx, dy) / 2.0;
    at.rotation_w = m::cosf(half);
    at.rotation_x = 0.0;
    at.rotation_y = 0.0;
    at.rotation_z = m::sinf(half);
}

/// A route indoors, through a dungeon's or a building's cells: where it goes, and once planned,
/// each corner's cell and place in its landblock.
#[derive(Debug, Clone)]
pub struct Indoor {
    goal: [f32; 3],
    stops: Option<Vec<(u32, [f32; 3])>>,
    next: usize,
    asked_at: f64,
    failed: bool,
    /// Plans in a row that found no way.
    pub failures: u32,
    /// Walks rather than runs, and whether its motion is a walk now.
    stroll: bool,
    walking: bool,
    /// Since when, and from where, it has looked for a metre of progress; and times it was stuck
    /// since it last reached a route's end.
    check_at: f64,
    check_from: [f32; 3],
    stuck: u32,
}

/// Metres a goal moves before an indoor route is planned again, and seconds between plans.
const REPLAN_AFTER: f32 = 3.0;
const REPLAN_EVERY: f64 = 1.0;

/// AI Player `id` closes in on `t` to within `reach`: outdoors running at it, indoors along a
/// route the planner makes through the cells' doorways and corridors.
pub fn close_in(w: &mut World, id: u32, p: ObjectGuid, t: ObjectGuid, reach: f32, now: f64) {
    close_in_at(w, id, p, t, reach, now, false);
}

/// As [`close_in`], at a walk in town (a town AI Player going to someone it buffs).
pub fn walk_up_to(w: &mut World, id: u32, p: ObjectGuid, t: ObjectGuid, reach: f32, now: f64) {
    close_in_at(w, id, p, t, reach, now, true);
}

fn close_in_at(
    w: &mut World,
    id: u32,
    p: ObjectGuid,
    t: ObjectGuid,
    reach: f32,
    now: f64,
    stroll: bool,
) {
    let (Some(me), Some(them)) = (
        w.objects.get(p).and_then(|o| o.location()),
        w.objects.get(t).and_then(|o| o.location()),
    ) else {
        return;
    };
    let g = global(&them);
    if !me.indoors() && !them.indoors() {
        head_for(w, id, p, [g[0], g[1]], reach, now, stroll);
        return;
    }
    indoor_route(w, id, p, &me, &them, reach, now, stroll);
}

/// AI Player `id` walks into or out of a building to `goal`, to within `reach`, by a route through
/// its cells; answers whether it is there.
pub fn walk_through(
    w: &mut World,
    id: u32,
    p: ObjectGuid,
    goal: &Position,
    reach: f32,
    now: f64,
) -> bool {
    let Some(me) = w.objects.get(p).and_then(|o| o.location()) else {
        return false;
    };
    let (a, b) = (global(&me), global(goal));
    if m::hypotf(a[0] - b[0], a[1] - b[1]) <= reach + ARRIVE && (a[2] - b[2]).abs() < 2.0 {
        halt_here(w, id, p);
        return true;
    }
    indoor_route(w, id, p, &me, goal, reach, now, true);
    false
}

/// Whether AI Player `id`'s indoor route was planned and walked to its end, or found no way.
#[must_use]
pub fn indoor_ended(w: &World, id: u32) -> (bool, bool) {
    w.ai_players
        .bots
        .get(&id)
        .and_then(|b| b.indoor.as_ref())
        .map_or((false, false), |r| {
            (
                r.stops.as_ref().is_some_and(|s| r.next >= s.len()),
                r.failures > 0,
            )
        })
}

#[allow(clippy::too_many_arguments)]
fn indoor_route(
    w: &mut World,
    id: u32,
    p: ObjectGuid,
    me: &Position,
    them: &Position,
    reach: f32,
    now: f64,
    stroll: bool,
) {
    let g = global(them);
    let Some(bot) = w.ai_players.bots.get_mut(&id) else {
        return;
    };
    if now < bot.step_at {
        return;
    }
    bot.step_at = now + STEP;
    let stale = bot.indoor.as_ref().is_none_or(|r| {
        let moved = m::hypotf(
            m::hypotf(r.goal[0] - g[0], r.goal[1] - g[1]),
            r.goal[2] - g[2],
        );
        (moved > REPLAN_AFTER || r.failed) && now - r.asked_at >= REPLAN_EVERY
    });
    if stale {
        let (failures, stuck) = bot
            .indoor
            .as_ref()
            .map_or((0, 0), |r| (r.failures, r.stuck));
        bot.indoor = Some(Indoor {
            goal: g,
            stops: None,
            next: 0,
            asked_at: now,
            failed: false,
            failures,
            stroll,
            walking: false,
            check_at: 0.0,
            check_from: [0.0; 3],
            stuck,
        });
        Planner::ask_route(w, id, me, them, reach, true);
        return;
    }
    walk_indoors(w, id, p, me, now);
}

/// One step along AI Player `id`'s indoor route, once it is planned.
fn walk_indoors(w: &mut World, id: u32, p: ObjectGuid, me: &Position, now: f64) {
    let Some(mut route) = w.ai_players.bots.get(&id).and_then(|b| b.indoor.clone()) else {
        return;
    };
    let Some(stops) = route.stops.clone() else {
        return;
    };
    let here = [me.position_x, me.position_y, me.position_z];
    let dist =
        |a: [f32; 3], b: [f32; 3]| m::hypotf(m::hypotf(a[0] - b[0], a[1] - b[1]), a[2] - b[2]);
    // Past the corners reached.
    while route.next < stops.len() && dist(stops[route.next].1, here) <= ARRIVE {
        route.next += 1;
    }
    if route.next >= stops.len() {
        route.stuck = 0;
        set_indoor(w, id, route);
        halt_here(w, id, p);
        return;
    }
    // Stuck (a locked door, or one it could not open): it stops and plans again from here, and
    // stuck twice it counts as no way.
    if route.check_at == 0.0 {
        route.check_at = now;
        route.check_from = here;
    } else if now - route.check_at >= STUCK_AFTER {
        let gained = dist(here, route.check_from);
        route.check_at = now;
        route.check_from = here;
        if gained < 1.0 {
            route.stuck += 1;
            route.failed = true;
            set_indoor(w, id, route);
            open_doors_near(w, p);
            halt_here(w, id, p);
            return;
        }
    }
    let speed = if route.stroll {
        WALK_SPEED
    } else {
        run_speed(w, p)
    };
    #[allow(clippy::cast_possible_truncation)]
    let mut left = speed * STEP as f32;
    let mut at = here;
    let mut cell = me.landblock_id().raw();
    while route.next < stops.len() {
        let (c, stop) = stops[route.next];
        let d = dist(at, stop);
        if d <= left {
            left -= d;
            at = stop;
            cell = c;
            route.next += 1;
            continue;
        }
        let k = left / d;
        at = [
            at[0] + (stop[0] - at[0]) * k,
            at[1] + (stop[1] - at[1]) * k,
            at[2] + (stop[2] - at[2]) * k,
        ];
        // Partway along a leg: the cell holding the spot, else the one the leg ends in.
        let mut probe = *me;
        probe.position_x = at[0];
        probe.position_y = at[1];
        probe.position_z = at[2];
        let cells = position_extensions::adjust_cell_get(w, me.landblock());
        cell = position_extensions::adjust_cell_get_cell(w, &cells, probe.pos()).unwrap_or(c);
        break;
    }
    let mut next = *me;
    next.set_landblock_id(LandblockId::new(cell));
    next.position_x = at[0];
    next.position_y = at[1];
    next.position_z = at[2];
    let ahead = stops.get(route.next).map_or(at, |s| s.1);
    let toward = {
        let mut t = next;
        t.position_x = ahead[0];
        t.position_y = ahead[1];
        global(&t)
    };
    face(&mut next, toward);
    if route.stroll {
        let Some(bot) = w.ai_players.bots.get_mut(&id) else {
            return;
        };
        bot.running = true;
        route.walking = true;
        set_indoor(w, id, route);
        pace(w, id, &next, true);
        return;
    }
    route.walking = false;
    set_indoor(w, id, route);
    run_to(w, id, &next);
}

/// Indoor plans in a row that found no way for AI Player `id` (another part of a dungeon).
#[must_use]
pub fn indoor_failures(w: &World, id: u32) -> u32 {
    w.ai_players
        .bots
        .get(&id)
        .and_then(|b| b.indoor.as_ref())
        .map_or(0, |r| r.failures.max(r.stuck))
}

/// Forgets AI Player `id`'s indoor route.
pub fn forget_indoor(w: &mut World, id: u32) {
    if let Some(b) = w.ai_players.bots.get_mut(&id) {
        b.indoor = None;
    }
}

/// The corners of AI Player `id`'s indoor route, once planned.
#[must_use]
pub fn indoor_corners(w: &World, id: u32) -> usize {
    w.ai_players
        .bots
        .get(&id)
        .and_then(|b| b.indoor.as_ref())
        .and_then(|r| r.stops.as_ref())
        .map_or(0, Vec::len)
}

/// Whether indoor position `p` stands inside one of its landblock's cells, not in a wall.
#[must_use]
pub fn in_a_cell(w: &World, p: &Position) -> bool {
    cell_of(w, p).is_some()
}

/// The cell of its landblock that indoor position `p` stands in.
#[must_use]
pub fn cell_of(w: &World, p: &Position) -> Option<u32> {
    let cells = position_extensions::adjust_cell_get(w, p.landblock());
    position_extensions::adjust_cell_get_cell(w, &cells, p.pos())
}

fn set_indoor(w: &mut World, id: u32, route: Indoor) {
    if let Some(b) = w.ai_players.bots.get_mut(&id) {
        b.indoor = Some(route);
    }
}

/// Plans AI Player `id`'s next hop from where it stands.
fn plan(w: &mut World, id: u32) {
    let Some(p) = w
        .ai_players
        .bots
        .get(&id)
        .and_then(|b| w.sessions.player(b.session))
    else {
        return;
    };
    let Some(walk) = w.ai_players.bots.get(&id).and_then(|b| b.walk.clone()) else {
        return;
    };
    let Some(from) = w.objects.get(p).and_then(|o| o.location()) else {
        return;
    };
    let here = global(&from);
    let (dx, dy) = (walk.to[0] - here[0], walk.to[1] - here[1]);
    let d = m::hypotf(dx, dy);
    let (target, reach) = if d > HOP {
        let k = HOP / d;
        ([here[0] + dx * k, here[1] + dy * k], 20.0)
    } else {
        (walk.to, walk.reach)
    };
    let to = ground_at(w, target[0], target[1], 0.0);
    if walk.wide {
        Planner::ask_wide(w, id, &from, &to, reach);
    } else {
        Planner::ask(w, id, &from, &to, reach);
    }
}

/// Takes the planner's answers.
pub fn take_routes(w: &mut World) {
    for answer in Planner::answers(w) {
        if answer.indoors {
            if let Some(r) = w
                .ai_players
                .bots
                .get_mut(&answer.bot)
                .and_then(|b| b.indoor.as_mut())
            {
                match answer.route {
                    Ok(_) => {
                        r.stops = Some(answer.stops);
                        r.next = 0;
                        r.failures = 0;
                    }
                    Err(e) => {
                        log::debug!("AI Players: no indoor route for {:#x}: {e}", answer.bot);
                        r.failed = true;
                        r.failures += 1;
                    }
                }
            }
            continue;
        }
        let Some(walk) = w
            .ai_players
            .bots
            .get_mut(&answer.bot)
            .and_then(|b| b.walk.as_mut())
        else {
            continue;
        };
        match answer.route {
            Ok((route, door)) if !route.is_empty() => {
                let last = route.last().map(|c| [c[0], c[1]]);
                let short = last.is_some_and(|l| {
                    answer.wide
                        && m::hypotf(l[0] - walk.to[0], l[1] - walk.to[1])
                            <= super::planner::WIDE_REACH + ARRIVE
                });
                // Cut short at a building's door, or off a wall: that is where it is going.
                if let Some(last) = last.filter(|_| door || short) {
                    walk.to = last;
                    walk.reach = 1.0;
                }
                walk.route = Some(route);
                walk.next = 0;
            }
            Ok(_) => walk.outcome = Some(Outcome::Arrived),
            Err(e) => {
                log::debug!("AI Players: no route for {:#x}: {e}", answer.bot);
                walk.outcome = Some(Outcome::Failed);
            }
        }
    }
}

/// One step of AI Player `id`'s walk, when one is due.
pub fn step(w: &mut World, id: u32, p: ObjectGuid, now: f64) {
    let Some(bot) = w.ai_players.bots.get(&id) else {
        return;
    };
    let Some(mut walk) = bot.walk.clone() else {
        return;
    };
    // One stride a step, whichever walk it is on.
    if walk.outcome.is_some() || now < walk.next_step || now < bot.step_at {
        return;
    }
    let Some(route) = walk.route.clone() else {
        return;
    };
    let Some(at) = w.objects.get(p).and_then(|o| o.location()) else {
        return;
    };
    let here = global(&at);
    walk.next_step = now + STEP;

    // Past the corners reached.
    while walk.next < route.len() {
        let c = route[walk.next];
        if m::hypotf(c[0] - here[0], c[1] - here[1]) > ARRIVE {
            break;
        }
        walk.next += 1;
    }
    if walk.next >= route.len() {
        let done = m::hypotf(walk.to[0] - here[0], walk.to[1] - here[1]) <= walk.reach + ARRIVE;
        walk.route = None;
        if done {
            walk.outcome = Some(Outcome::Arrived);
            halt(w, id, &at);
            set(w, id, walk);
        } else {
            // The next hop.
            set(w, id, walk);
            plan(w, id);
        }
        return;
    }

    // Stuck: no metre gained for a while.
    if walk.check_at == 0.0 {
        walk.check_at = now;
        walk.check_from = [here[0], here[1]];
    } else if now - walk.check_at >= STUCK_AFTER {
        let gained = m::hypotf(here[0] - walk.check_from[0], here[1] - walk.check_from[1]);
        walk.check_at = now;
        walk.check_from = [here[0], here[1]];
        if gained < 1.0 {
            walk.replans += 1;
            walk.route = None;
            walk.moving = false;
            // Back off whatever holds it, a little aside, then a route from there.
            let c = route[walk.next];
            let (dx, dy) = (c[0] - here[0], c[1] - here[1]);
            let d = m::hypotf(dx, dy).max(0.01);
            let side = if walk.replans % 2 == 0 { 0.6 } else { -0.6 };
            let (bx, by) = (-dx / d, -dy / d);
            let back = ground_at(
                w,
                here[0] + (bx - by * side) * BACK_OFF,
                here[1] + (by + bx * side) * BACK_OFF,
                m::atan2f(dx, dy),
            );
            moved(w, id, &back);
            let at = w.objects.get(p).and_then(|o| o.location()).unwrap_or(at);
            halt(w, id, &at);
            if walk.replans > REPLANS {
                walk.outcome = Some(Outcome::Failed);
                set(w, id, walk);
            } else {
                set(w, id, walk);
                plan(w, id);
            }
            return;
        }
    }

    // Its last stride not taken, not a step gained (a body in the way): it stops, so the server
    // carries it no further on its motion, and strides on from where it stands.
    if walk.sent.take().is_some_and(|(from, to)| {
        m::hypotf(from[0] - here[0], from[1] - here[1]) < HELD
            && m::hypotf(to[0] - here[0], to[1] - here[1]) > MISSED
    }) {
        halt(w, id, &at);
        walk.moving = false;
        set(w, id, walk);
        return;
    }
    let c = route[walk.next];
    let (dx, dy) = (c[0] - here[0], c[1] - here[1]);
    let d = m::hypotf(dx, dy);
    let walking = walk.stroll && in_town(w, id, here);
    let speed = if walking { WALK_SPEED } else { run_speed(w, p) };
    #[allow(clippy::cast_possible_truncation)]
    let stride = (speed * STEP as f32).min(d);
    let heading = m::atan2f(dx, dy);
    let next = ground_at(
        w,
        here[0] + dx / d * stride,
        here[1] + dy / d * stride,
        heading,
    );
    pace(w, id, &next, walking);
    if let Some(b) = w.ai_players.bots.get_mut(&id) {
        b.step_at = now + STEP;
    }
    // The stride that ends the walk stops there, so its motion carries it no further.
    let last = walk.next + 1 == route.len()
        && stride >= d
        && m::hypotf(walk.to[0] - c[0], walk.to[1] - c[1]) <= walk.reach + ARRIVE;
    let going = w
        .ai_players
        .bots
        .get(&id)
        .is_some_and(|b| b.gait != Gait::Still);
    if last && going {
        halt(w, id, &next);
        walk.route = None;
        walk.moving = false;
        walk.outcome = Some(Outcome::Arrived);
        set(w, id, walk);
        return;
    }
    let g = global(&next);
    walk.sent = Some(([here[0], here[1]], [g[0], g[1]]));
    walk.moving = true;
    walk.walking = walking;
    set(w, id, walk);
}

/// Whether world metres `at` are within [`TOWN_PACE`] of AI Player `id`'s town's centre.
fn in_town(w: &World, id: u32, at: [f32; 3]) -> bool {
    let Some(b) = w.ai_players.bots.get(&id) else {
        return false;
    };
    let t = super::towns::get(w, b.town);
    #[allow(clippy::cast_possible_truncation)]
    let centre = [
        ((t.ew + 101.95) * 240.0) as f32,
        ((t.ns + 101.95) * 240.0) as f32,
    ];
    m::hypotf(at[0] - centre[0], at[1] - centre[1]) <= TOWN_PACE
}

/// Whether AI Player `id`'s walk is at a walk now, not a run.
#[must_use]
pub fn walking(w: &World, id: u32) -> bool {
    w.ai_players.bots.get(&id).is_some_and(|b| {
        b.walk
            .as_ref()
            .is_some_and(|wk| wk.moving && wk.walking && wk.outcome.is_none())
            || b.indoor.as_ref().is_some_and(|r| r.walking && b.running)
    })
}

fn set(w: &mut World, id: u32, walk: Walk) {
    if let Some(b) = w.ai_players.bots.get_mut(&id) {
        b.walk = Some(walk);
    }
}

/// How fast AI Player `p` runs, metres a second.
pub fn run_speed(w: &mut World, p: ObjectGuid) -> f32 {
    RUN_ANIM_SPEED * crate::world_objects::monster_navigation::get_run_rate(w, p).max(0.5)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A door in landblock 0x8602 at local (190, -225), turned `yaw` radians.
    fn door(yaw: f32) -> Position {
        let mut p = Position::new();
        p.set_landblock_id(LandblockId::new(0x8602_0114));
        p.position_x = 190.0;
        p.position_y = -225.0;
        p.rotation_w = m::cosf(yaw / 2.0);
        p.rotation_z = m::sinf(yaw / 2.0);
        p
    }

    #[test]
    fn a_way_goes_through_a_doorway_only_across_its_leaf_near_its_middle() {
        let d = global(&door(0.0));
        let at = |dx: f32, dy: f32| [d[0] + dx, d[1] + dy, d[2]];
        // Facing north: the way through runs north and south.
        assert!(through_door(at(0.0, -3.0), at(0.0, 3.0), &door(0.0)));
        assert!(through_door(at(1.0, 2.0), at(0.5, -2.0), &door(0.0)));
        // Short of it, alongside it, or wide of its middle: not through.
        assert!(!through_door(at(0.0, -3.0), at(0.0, -0.5), &door(0.0)));
        assert!(!through_door(at(-3.0, 0.5), at(3.0, 0.5), &door(0.0)));
        assert!(!through_door(at(2.5, -3.0), at(2.5, 3.0), &door(0.0)));
        // A floor below: not through.
        assert!(!through_door(
            [d[0], d[1] - 3.0, d[2] - 6.0],
            [d[0], d[1] + 3.0, d[2] - 6.0],
            &door(0.0)
        ));
        // Turned a quarter: the way through runs east and west.
        let quarter = door(std::f32::consts::FRAC_PI_2);
        assert!(through_door(at(-3.0, 0.0), at(3.0, 0.0), &quarter));
        assert!(!through_door(at(0.0, -3.0), at(0.0, 3.0), &quarter));
    }
}
