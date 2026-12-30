//! A town AI Player's day: a round of errands worked out from its name, so each keeps its own. It
//! shops inside, through the shop's door; looks in at the lifestone and a portal; has a word with
//! a townsperson; sits a while. A real player talking to it, or asking it to wait or follow,
//! pauses the round, and it takes it up again after. About every half hour (`town_hunt_minutes`)
//! one that fights goes out to hunt, and a hunter comes back to town.

use dereth_primitives::num::math as m;
use empyrean_entity::{ObjectGuid, Position};

use super::places::{self, Kind, Place};
use super::{hunt, towns, walk};
use crate::World;

/// Seconds a line said to it holds its day.
pub const TALK_PAUSE: f64 = 30.0;
/// Seconds without its day's turn that count as a pause (it waited, followed, traded or buffed).
const AWAY: f64 = 5.0;
/// Metres from a shopkeeper it shops at, and seconds to get in or out before it gives up.
const COUNTER: f32 = 2.5;
const DOORWAY: f64 = 60.0;
/// Seconds at a shop's door before it goes in (the door swings open).
const DOOR_OPENS: f64 = 1.0;
/// Metres within which it turns to face a real player talking to it.
const FACE_WITHIN: f32 = 30.0;
/// Metres from the town's centre a hunter's ground lies, and how far above its level it hunts.
const GROUND_RADIUS: f64 = 1500.0;
const GROUND_OVER: u32 = 3;

/// One step of its day.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Errand {
    /// Shopping, inside when the shopkeeper is.
    Shop,
    Lifestone,
    /// Looking over a portal's destination, well back from it.
    Portal,
    /// A word with a townsperson.
    Townsfolk,
    /// A sit in the open.
    Sit,
}

/// A step: what, where, and seconds it spends there.
#[derive(Debug, Clone, Copy)]
pub struct Step {
    pub errand: Errand,
    pub place: Place,
    pub dwell: f64,
}

/// Where it is in a step.
#[derive(Debug, Clone, Copy)]
pub enum Phase {
    /// Setting off.
    Start,
    /// Walking there.
    Going,
    /// At a shop's door, outdoors at `outside`, going in at `since + DOOR_OPENS`.
    AtDoor { outside: Position, since: f64 },
    /// Walking in to the shopkeeper.
    Entering { outside: Position, since: f64 },
    /// With the shopkeeper until `until`.
    Shopping { outside: Position, until: f64 },
    /// Walking back out to `outside`.
    Leaving { outside: Position, since: f64 },
    /// At the place until `until`.
    Staying { until: f64 },
}

/// A town AI Player's day.
#[derive(Debug, Clone)]
pub struct Day {
    pub steps: Vec<Step>,
    pub at: usize,
    pub phase: Phase,
    /// Rounds and steps done.
    pub rounds: u32,
    pub done: u32,
    /// Until when it stands talking, and to whom.
    pub paused_until: f64,
    pub listening_to: Option<ObjectGuid>,
    /// Pauses it came back from.
    pub resumed: u32,
    /// Whether it stands at an outdoor step's place now.
    pub there: bool,
    /// Shop doors it opened, and shopkeepers it reached inside.
    pub doors_opened: u32,
    pub shopped: u32,
    seed: u64,
    town: usize,
    last_turn: f64,
}

/// A small seeded generator (xorshift64*), so a day is the same each time for a name.
struct Dice(u64);

impl Dice {
    fn next(&mut self) -> u64 {
        if self.0 == 0 {
            self.0 = 0x9E37_79B9_7F4A_7C15;
        }
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn unit(&mut self) -> f64 {
        #[allow(clippy::cast_precision_loss)]
        let v = (self.next() >> 11) as f64 / (1u64 << 53) as f64;
        v
    }

    fn below(&mut self, n: usize) -> usize {
        usize::try_from(self.next() % (n.max(1) as u64)).unwrap_or(0)
    }
}

/// `name`'s seed: FNV-1a over it, without case or the marker.
#[must_use]
pub fn seed_of(name: &str) -> u64 {
    let bare = crate::managers::player_manager::bare_name(name).to_lowercase();
    bare.bytes().fold(0xCBF2_9CE4_8422_2325, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01B3)
    })
}

/// Round `round` of the day for `seed` in a town of `places` (centre `centre`): two shops, a
/// townsperson, the lifestone, a portal and a sit, in an order of its own.
#[must_use]
pub fn plan(places: &[Place], centre: [f32; 2], seed: u64, round: u32) -> Vec<Step> {
    let mut dice = Dice(seed ^ u64::from(round).wrapping_mul(0x9E37_79B9_7F4A_7C15));
    let of = |k: Kind| places.iter().filter(move |p| p.kind == k).copied();
    let pick = |from: Vec<Place>, dice: &mut Dice| -> Option<Place> {
        (!from.is_empty()).then(|| from[dice.below(from.len())])
    };
    let mut steps = Vec::new();
    let shops: Vec<Place> = of(Kind::Shop).collect();
    let first = pick(shops.clone(), &mut dice);
    if let Some(a) = first {
        steps.push((Errand::Shop, a));
        // Another shop, not the first's building.
        let others: Vec<Place> = shops
            .iter()
            .filter(|s| m::hypotf(s.at[0] - a.at[0], s.at[1] - a.at[1]) > 6.0)
            .copied()
            .collect();
        if let Some(b) = pick(others, &mut dice) {
            steps.push((Errand::Shop, b));
        }
    }
    let outdoors = |k: Kind| of(k).filter(|p| !p.indoors).collect::<Vec<_>>();
    if let Some(t) = pick(outdoors(Kind::Townsfolk), &mut dice) {
        steps.push((Errand::Townsfolk, t));
    }
    if let Some(l) = pick(outdoors(Kind::Lifestone), &mut dice) {
        steps.push((Errand::Lifestone, l));
    }
    if let Some(p) = pick(outdoors(Kind::Portal), &mut dice) {
        steps.push((Errand::Portal, p));
    }
    // A sit near the lifestone or a townsperson, or the town's centre.
    let open: Vec<Place> = places
        .iter()
        .filter(|p| !p.indoors && matches!(p.kind, Kind::Lifestone | Kind::Townsfolk))
        .copied()
        .collect();
    let seat = pick(open, &mut dice).unwrap_or(Place {
        kind: Kind::Townsfolk,
        at: centre,
        indoors: false,
        cell: 0,
        local: [0.0; 3],
    });
    steps.push((Errand::Sit, seat));
    // Its own order.
    for i in (1..steps.len()).rev() {
        let j = dice.below(i + 1);
        steps.swap(i, j);
    }
    steps
        .into_iter()
        .map(|(errand, place)| {
            let (low, high) = dwell(errand);
            Step {
                errand,
                place,
                dwell: low + dice.unit() * (high - low),
            }
        })
        .collect()
}

/// Seconds it spends at an errand: shopping and sitting take longest.
const fn dwell(e: Errand) -> (f64, f64) {
    match e {
        Errand::Shop => (40.0, 120.0),
        Errand::Lifestone => (10.0, 30.0),
        Errand::Portal => (15.0, 40.0),
        Errand::Townsfolk => (20.0, 50.0),
        Errand::Sit => (45.0, 120.0),
    }
}

/// Town `town`'s centre in world metres.
fn centre_of(w: &World, town: usize) -> [f32; 2] {
    let t = towns::get(w, town);
    #[allow(clippy::cast_possible_truncation)]
    let c = [
        ((t.ew + 101.95) * 240.0) as f32,
        ((t.ns + 101.95) * 240.0) as f32,
    ];
    c
}

/// AI Player `id`'s day, made the first time from its name.
fn day(w: &mut World, id: u32, now: f64) -> Option<Day> {
    let b = w.ai_players.bots.get(&id)?;
    let town = b.town;
    if let Some(d) = b.day.as_ref().filter(|d| d.town == town) {
        return Some(d.clone());
    }
    let name = super::name_of(w, ObjectGuid::new(id)).unwrap_or_default();
    let seed = seed_of(&name);
    let places = places::of_town(w, town);
    let steps = plan(&places, centre_of(w, town), seed, 0);
    Some(Day {
        steps,
        at: 0,
        phase: Phase::Start,
        rounds: 0,
        done: 0,
        paused_until: 0.0,
        listening_to: None,
        resumed: 0,
        there: false,
        doors_opened: 0,
        shopped: 0,
        seed,
        town,
        last_turn: now,
    })
}

fn put(w: &mut World, id: u32, d: Day) {
    if let Some(b) = w.ai_players.bots.get_mut(&id) {
        b.day = Some(d);
    }
}

/// Whether AI Player `id`'s day is paused: talking, waiting or following.
#[must_use]
pub fn paused(w: &World, id: u32, now: f64) -> bool {
    w.ai_players.bots.get(&id).is_some_and(|b| {
        b.hold_until > now
            || b.fellow.is_some()
            || b.day.as_ref().is_some_and(|d| d.paused_until > now)
    })
}

/// Whether AI Player `id` stands listening to a real player.
#[must_use]
pub fn listening(w: &World, id: u32, now: f64) -> bool {
    w.ai_players
        .bots
        .get(&id)
        .and_then(|b| b.day.as_ref())
        .is_some_and(|d| d.paused_until > now)
}

/// Real player `speaker` says something to AI Player `id`: a town AI Player stops, turns to them
/// and listens, its day held a while.
pub fn pause(w: &mut World, id: u32, speaker: ObjectGuid, now: f64) {
    let Some(b) = w.ai_players.bots.get(&id) else {
        return;
    };
    if b.hunt.is_some() || b.fellow.is_some() || b.advocate {
        return;
    }
    let Some(mut d) = day(w, id, now) else {
        return;
    };
    d.paused_until = now + TALK_PAUSE;
    d.listening_to = Some(speaker);
    put(w, id, d);
    let p = ObjectGuid::new(id);
    walk::halt_here(w, id, p);
    let near = match (
        w.objects.get(p).and_then(|o| o.location()),
        w.objects.get(speaker).and_then(|o| o.location()),
    ) {
        (Some(a), Some(b)) => {
            super::chat::metres(&a, &b).is_some_and(|m| m <= f64::from(FACE_WITHIN))
        }
        _ => false,
    };
    if near {
        walk::turn_to(w, id, p, speaker);
    }
}

/// A town AI Player's turn: on with its day, or still while it is paused.
pub fn live(w: &mut World, id: u32, p: ObjectGuid, now: f64) {
    let Some(mut d) = day(w, id, now) else {
        return;
    };
    if d.paused_until > now {
        d.last_turn = now;
        put(w, id, d);
        return;
    }
    if d.listening_to.take().is_some() || now - d.last_turn > AWAY {
        resume(w, id, p, &mut d, now);
    }
    d.last_turn = now;
    if d.steps.is_empty() {
        put(w, id, d);
        return;
    }
    let step = d.steps[d.at % d.steps.len()];
    d.phase = turn(w, id, p, &mut d, step, now);
    put(w, id, d);
}

/// Back from a pause: a walk it was on is set off again; a step it was in the middle of
/// outdoors, started again.
fn resume(w: &mut World, id: u32, p: ObjectGuid, d: &mut Day, now: f64) {
    d.resumed += 1;
    let indoors = w
        .objects
        .get(p)
        .and_then(|o| o.location())
        .is_some_and(|l| l.indoors());
    d.phase = match d.phase {
        Phase::Going | Phase::AtDoor { .. } => Phase::Start,
        Phase::Entering { .. } | Phase::Shopping { .. } | Phase::Leaving { .. } if !indoors => {
            walk::forget_indoor(w, id);
            Phase::Start
        }
        Phase::Entering { outside, .. } => Phase::Entering {
            outside,
            since: now,
        },
        Phase::Leaving { outside, .. } => Phase::Leaving {
            outside,
            since: now,
        },
        Phase::Staying { until } => Phase::Staying {
            until: until.max(now + 3.0),
        },
        other => other,
    };
}

/// One turn of step `step`; answers the phase after it.
fn turn(w: &mut World, id: u32, p: ObjectGuid, d: &mut Day, step: Step, now: f64) -> Phase {
    let inside = step.errand == Errand::Shop && step.place.indoors;
    match d.phase {
        Phase::Start => {
            d.there = false;
            let indoors = w
                .objects
                .get(p)
                .and_then(|o| o.location())
                .is_some_and(|l| l.indoors());
            if indoors {
                // Inside with no way out it knows: it stops playing there, as a player does.
                super::log_out(w, id);
                return Phase::Start;
            }
            let sitting = w.ai_players.bots.get(&id).is_some_and(|b| b.sitting);
            if sitting {
                walk::stand(w, id, p);
            }
            if let Some(b) = w.ai_players.bots.get_mut(&id) {
                b.sitting = false;
                b.errand = Some(step.place.kind);
                b.errand_at = Some(step.place.at);
            }
            if inside {
                walk::go_to_door(w, id, step.place.at);
            } else {
                // Beside a townsperson or the lifestone, well back from a portal.
                let (near, far) = match step.errand {
                    Errand::Portal => (5.0, 9.0),
                    Errand::Sit => (3.0, 8.0),
                    _ => (2.0, 4.0),
                };
                let to = places::free_spot(w, id, step.place.at, near, far);
                walk::go(w, id, to, 1.5);
            }
            Phase::Going
        }
        Phase::Going => {
            let outcome = w
                .ai_players
                .bots
                .get(&id)
                .and_then(|b| b.walk.as_ref())
                .map(|wk| wk.outcome);
            match outcome {
                None => Phase::Start,
                Some(None) => {
                    walk::step(w, id, p, now);
                    Phase::Going
                }
                Some(Some(walk::Outcome::Failed)) => {
                    clear_walk(w, id);
                    Phase::Staying { until: now + 3.0 }
                }
                Some(Some(walk::Outcome::Arrived)) => {
                    clear_walk(w, id);
                    arrived(w, id, p, d, step, now)
                }
            }
        }
        Phase::AtDoor { outside, since } => {
            d.doors_opened += u32::try_from(walk::open_doors_near(w, p)).unwrap_or(0);
            if now - since < DOOR_OPENS {
                return d.phase;
            }
            walk::forget_indoor(w, id);
            Phase::Entering {
                outside,
                since: now,
            }
        }
        Phase::Entering { outside, since } => {
            d.doors_opened += u32::try_from(walk::open_doors_near(w, p)).unwrap_or(0);
            let keeper = places::position(&step.place);
            let there = walk::walk_through(w, id, p, &keeper, COUNTER, now);
            let (ended, failed) = walk::indoor_ended(w, id);
            if there || ended {
                walk::halt_here(w, id, p);
                walk::face_spot(w, id, p, step.place.at);
                appraise_keeper(w, id, p, step.place.at);
                d.shopped += 1;
                return Phase::Shopping {
                    outside,
                    until: now + step.dwell,
                };
            }
            if (failed && walk::indoor_failures(w, id) >= 3) || now - since > DOORWAY {
                walk::forget_indoor(w, id);
                return Phase::Leaving {
                    outside,
                    since: now,
                };
            }
            d.phase
        }
        Phase::Shopping { outside, until } => {
            if now < until {
                return d.phase;
            }
            walk::forget_indoor(w, id);
            Phase::Leaving {
                outside,
                since: now,
            }
        }
        Phase::Leaving { outside, since } => {
            d.doors_opened += u32::try_from(walk::open_doors_near(w, p)).unwrap_or(0);
            let out = walk::walk_through(w, id, p, &outside, 1.0, now);
            let outdoors = w
                .objects
                .get(p)
                .and_then(|o| o.location())
                .is_some_and(|l| !l.indoors());
            let (ended, _) = walk::indoor_ended(w, id);
            if (out || ended) && outdoors {
                walk::forget_indoor(w, id);
                walk::halt_here(w, id, p);
                return Phase::Staying { until: now + 1.0 };
            }
            if out || ended {
                // In the doorway still: the last stride out.
                walk::forget_indoor(w, id);
                walk::step_onto(w, id, &outside);
            }
            if now - since > DOORWAY {
                // Lost inside: it stops playing there, as a player does.
                walk::forget_indoor(w, id);
                super::log_out(w, id);
                return Phase::Staying { until: now + 1.0 };
            }
            d.phase
        }
        Phase::Staying { until } => {
            if now < until {
                return d.phase;
            }
            d.there = false;
            d.done += 1;
            d.at += 1;
            if d.at >= d.steps.len() {
                d.at = 0;
                d.rounds += 1;
                let places = places::of_town(w, d.town);
                d.steps = plan(&places, centre_of(w, d.town), d.seed, d.rounds);
            }
            Phase::Start
        }
    }
}

/// At a step's place: a shop's door, or the place itself.
fn arrived(w: &mut World, id: u32, p: ObjectGuid, d: &mut Day, step: Step, now: f64) -> Phase {
    let Some(here) = w.objects.get(p).and_then(|o| o.location()) else {
        return Phase::Staying { until: now + 1.0 };
    };
    if step.errand == Errand::Shop && step.place.indoors {
        d.doors_opened += u32::try_from(walk::open_doors_near(w, p)).unwrap_or(0);
        return Phase::AtDoor {
            outside: here,
            since: now,
        };
    }
    d.there = true;
    match step.errand {
        Errand::Sit => {
            walk::sit(w, id, p);
            if let Some(b) = w.ai_players.bots.get_mut(&id) {
                b.sitting = true;
            }
        }
        _ => walk::face_spot(w, id, p, step.place.at),
    }
    Phase::Staying {
        until: now + step.dwell,
    }
}

/// It appraises the shopkeeper standing at world metres `at`, as a player looks a vendor over.
fn appraise_keeper(w: &mut World, id: u32, p: ObjectGuid, at: [f32; 2]) {
    let Some(lb) = w.objects.get(p).and_then(|o| o.current_landblock) else {
        return;
    };
    let keeper = w
        .landblock_manager
        .landblocks
        .get(lb)
        .map(|l| l.get_all_world_objects_for_diagnostics())
        .unwrap_or_default()
        .into_iter()
        .find(|g| {
            w.objects.get(*g).is_some_and(|o| {
                o.biota.weenie_type == empyrean_entity::enums::WeenieType::Vendor
                    && o.location().is_some_and(|l| {
                        let g = walk::global(&l);
                        m::hypotf(g[0] - at[0], g[1] - at[1]) <= 2.0
                    })
            })
        });
    if let Some(k) = keeper {
        walk::send(
            w,
            id,
            &dereth_protocol::objects::ItemAppraise {
                target: dereth_primitives::ObjectId(k.full()),
            },
        );
    }
}

fn clear_walk(w: &mut World, id: u32) {
    if let Some(b) = w.ai_players.bots.get_mut(&id) {
        b.walk = None;
    }
}

/// Seconds between a town AI Player's turns in town and out hunting: `town_hunt_minutes`, or the
/// tests' override; none at 0.
#[must_use]
pub fn period(w: &World) -> Option<f64> {
    let s = w
        .ai_players
        .town_hunt_seconds_override
        .unwrap_or_else(|| f64::from(super::settings().town_hunt_minutes) * 60.0);
    (s > 0.0).then_some(s)
}

/// About every [`period`], an AI Player between things changes over: one in town that fights goes
/// out to a hunting ground near its town, and a hunter comes back to town. Never an Advocate, a
/// fellow, one that is paused, or one in a fight, looting or inside.
pub fn shift(w: &mut World, id: u32, p: ObjectGuid, now: f64, anchors: &[(f64, f64)]) {
    let Some(period) = period(w) else {
        return;
    };
    let Some(b) = w.ai_players.bots.get(&id) else {
        return;
    };
    if b.advocate || b.fellow.is_some() {
        return;
    }
    if b.shift_at == 0.0 {
        // The first after a login: anywhere in the next period and a half.
        let due = now + period * (0.5 + f64::from(w.ai_players.unit()));
        if let Some(b) = w.ai_players.bots.get_mut(&id) {
            b.shift_at = due;
        }
        return;
    }
    if now < b.shift_at || paused(w, id, now) || b.trade.is_some() || b.buffing.is_some() {
        return;
    }
    let fighting = b
        .hunt
        .as_ref()
        .map(|h| h.target.is_some() || !h.loot.is_empty());
    let inside = b.day.as_ref().is_some_and(|d| {
        matches!(
            d.phase,
            Phase::AtDoor { .. }
                | Phase::Entering { .. }
                | Phase::Shopping { .. }
                | Phase::Leaving { .. }
        )
    });
    match fighting {
        Some(true) => return,
        Some(false) => to_town(w, id, p, now),
        None if inside => return,
        None => to_hunt(w, id, p, anchors),
    }
    let next = now + period * (0.85 + 0.3 * f64::from(w.ai_players.unit()));
    if let Some(b) = w.ai_players.bots.get_mut(&id) {
        b.shift_at = next;
    }
}

/// Hunter `id` leaves its ground for its town's day.
fn to_town(w: &mut World, id: u32, p: ObjectGuid, now: f64) {
    walk::halt_here(w, id, p);
    if crate::world_objects::creature_combat::combat_mode(w, p)
        != empyrean_entity::enums::CombatMode::NonCombat
    {
        crate::world_objects::player_combat::handle_action_change_combat_mode(
            w,
            p,
            empyrean_entity::enums::CombatMode::NonCombat,
            false,
            None,
        );
    }
    let Some(b) = w.ai_players.bots.get_mut(&id) else {
        return;
    };
    b.hunt = None;
    b.walk = None;
    b.indoor = None;
    b.errand = None;
    if let Some(d) = b.day.as_mut() {
        d.phase = Phase::Start;
        d.last_turn = now;
    }
}

/// Town AI Player `id` sets out for a hunting ground of its level near its town, if it fights and
/// one is free of real players.
fn to_hunt(w: &mut World, id: u32, p: ObjectGuid, anchors: &[(f64, f64)]) {
    let Some(o) = w.objects.get(p) else {
        return;
    };
    if !hunt::fights(&o.biota) {
        return;
    }
    let level = o.level().and_then(|l| u32::try_from(l).ok()).unwrap_or(1);
    let Some(b) = w.ai_players.bots.get(&id) else {
        return;
    };
    let t = towns::get(w, b.town);
    // The ground of the nearest level to its own, not above what it can take.
    let mut best: Option<(u32, u16)> = None;
    for _ in 0..8 {
        let Some(g) = hunt::pick_ground(w, (t.ns, t.ew), GROUND_RADIUS, anchors, 150.0) else {
            continue;
        };
        let Some(l) = hunt::level_for(w, g) else {
            continue;
        };
        if l > level + GROUND_OVER {
            continue;
        }
        let gap = level - l.min(level);
        if best.is_none_or(|(b, _)| gap < b) {
            best = Some((gap, g));
        }
    }
    let Some((_, ground)) = best else {
        return;
    };
    let sitting = w.ai_players.bots.get(&id).is_some_and(|b| b.sitting);
    if sitting {
        walk::stand(w, id, p);
    }
    walk::halt_here(w, id, p);
    let Some(b) = w.ai_players.bots.get_mut(&id) else {
        return;
    };
    b.sitting = false;
    b.walk = None;
    b.indoor = None;
    b.errand = None;
    b.hunt = Some(hunt::Hunt::new(ground));
    if let Some(d) = b.day.as_mut() {
        d.phase = Phase::Start;
    }
}

/// Sets AI Player `id`'s day to a shop step at `shop` next (tests).
pub fn shop_next(w: &mut World, id: u32, shop: Place) {
    let now = super::now(w);
    let Some(mut d) = day(w, id, now) else {
        return;
    };
    walk::halt_here(w, id, ObjectGuid::new(id));
    d.steps.insert(
        0,
        Step {
            errand: Errand::Shop,
            place: shop,
            dwell: 10.0,
        },
    );
    d.at = 0;
    d.phase = Phase::Start;
    d.last_turn = now;
    put(w, id, d);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn place(kind: Kind, x: f32, indoors: bool) -> Place {
        Place {
            kind,
            at: [x, 0.0],
            indoors,
            cell: 0,
            local: [0.0; 3],
        }
    }

    #[test]
    fn a_day_is_the_same_for_a_name_and_holds_each_kind_of_errand() {
        let town = vec![
            place(Kind::Shop, 0.0, true),
            place(Kind::Shop, 20.0, true),
            place(Kind::Lifestone, 40.0, false),
            place(Kind::Portal, 60.0, false),
            place(Kind::Townsfolk, 80.0, false),
        ];
        let seed = seed_of("~Aldric");
        assert_eq!(seed, seed_of("aldric"), "case and the marker don't count");
        let a = plan(&town, [0.0, 0.0], seed, 0);
        let b = plan(&town, [0.0, 0.0], seed, 0);
        let errands = |s: &[Step]| s.iter().map(|x| x.errand).collect::<Vec<_>>();
        assert_eq!(errands(&a), errands(&b));
        assert_eq!(a.len(), 6, "{:?}", errands(&a));
        for e in [
            Errand::Shop,
            Errand::Lifestone,
            Errand::Portal,
            Errand::Townsfolk,
            Errand::Sit,
        ] {
            assert!(a.iter().any(|s| s.errand == e), "{e:?}");
        }
        let shops: Vec<f32> = a
            .iter()
            .filter(|s| s.errand == Errand::Shop)
            .map(|s| s.place.at[0])
            .collect();
        assert_ne!(shops[0], shops[1], "two different shops");
        assert!(a.iter().all(|s| s.dwell >= 10.0));
        let other = plan(&town, [0.0, 0.0], seed_of("Brienne"), 0);
        let rounds: Vec<Vec<Errand>> = (0..4)
            .map(|r| errands(&plan(&town, [0.0, 0.0], seed, r)))
            .collect();
        assert!(
            errands(&other) != errands(&a) || rounds.iter().any(|r| *r != errands(&a)),
            "days differ between names or rounds"
        );
    }

    #[test]
    fn a_town_with_no_places_still_has_a_sit() {
        let steps = plan(&[], [10.0, 20.0], 7, 0);
        assert_eq!(steps.len(), 1);
        assert_eq!(steps[0].errand, Errand::Sit);
        assert_eq!(steps[0].place.at, [10.0, 20.0]);
    }
}
