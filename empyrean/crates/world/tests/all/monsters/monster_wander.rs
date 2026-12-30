//! Not ACE (V-monster-wander): idle monsters wandering round their spawn with the `monster_wander` option.
//! Fixture: the monster AI harness's synthetic dats and flat land; retail dats and world.pack in
//! the real-content tier.

#![allow(clippy::disallowed_methods)]

use std::sync::Arc;

use empyrean_entity::enums::{PropertyBool, PropertyDataId, PropertyFloat};
use empyrean_entity::{ObjectGuid, Position};
use empyrean_world::dispatch::Class;
use empyrean_world::managers::landblock_manager as lm;
use empyrean_world::managers::property_manager as pm;
use empyrean_world::network::game_messages::game_message::{start_capture, take_sent};
use empyrean_world::network::game_messages::game_message_opcode::GameMessageOpcode;
use empyrean_world::world_objects::monster::{self, State};
use empyrean_world::world_objects::monster_awareness as awareness;
use empyrean_world::world_objects::monster_combat as combat;
use empyrean_world::world_objects::monster_wander::{self as wander, Outing};
use empyrean_world::world_objects::{creature_death, player_monster};

use super::monster_ai::{lb_id, H, MONSTER, PLAYER};

/// A group's spawner (only its guid is compared).
const GEN: ObjectGuid = ObjectGuid::new(0x7A9B_4F00);
const STEP: f64 = 0.1;

fn on(h: &H) {
    pm::modify_bool(&h.w, "monster_wander", true);
}

/// A harness with the player far off in the corner (keeping the landblock awake, out of every
/// monster's sight).
fn harness() -> H {
    let mut h = H::new();
    lm::get_landblock(&mut h.w, lb_id(), false, false);
    h.player(10.0, 10.0);
    h
}

/// A lone monster at `x, y` (a test monster has a dynamic guid and no generator, which would rot it
/// away after five minutes like a dropped item: it never rots).
fn lone(h: &mut H, g: ObjectGuid, x: f32, y: f32) {
    h.monster_as(g, x, y);
    h.w.objects
        .get_mut(g)
        .unwrap()
        .set_property(PropertyFloat::TimeToRot, -1.0);
}

fn across(a: &Position, b: &Position) -> f32 {
    (a.position_x - b.position_x).hypot(a.position_y - b.position_y)
}

fn from_home(h: &H, g: ObjectGuid, home: &Position) -> f32 {
    across(&h.pos(g), home)
}

/// Runs `secs` of game time in steps of [`STEP`], calling `each` after every step.
fn run(h: &mut H, secs: f64, mut each: impl FnMut(&H)) {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let steps = (secs / STEP).round() as u32;
    for _ in 0..steps {
        h.advance(STEP);
        h.tick();
        each(h);
    }
}

/// Runs until `until` holds, at most `secs`.
fn run_until(h: &mut H, secs: f64, mut until: impl FnMut(&H) -> bool) -> bool {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let steps = (secs / STEP).round() as u32;
    for _ in 0..steps {
        h.advance(STEP);
        h.tick();
        if until(h) {
            return true;
        }
    }
    false
}

/// The MoveToPosition motions sent about `g`: each one's MoveTo flag word.
fn move_to_positions_sent(g: ObjectGuid) -> Vec<u32> {
    take_sent()
        .into_iter()
        .filter_map(|(_, _, b)| {
            let word = |at: usize| u32::from_le_bytes(b[at..at + 4].try_into().unwrap());
            (b.len() >= 40
                && word(0) == GameMessageOpcode::Motion.0
                && word(4) == g.full()
                && b[16] == 7)
                .then(|| word(36))
        })
        .collect()
}

/// With the option off (the default) an idle monster stays on its spot for half an hour.
#[test]
fn with_the_option_off_an_idle_monster_never_leaves_home() {
    let mut h = harness();
    lone(&mut h, MONSTER, 100.0, 100.0);
    let home = h.pos(MONSTER);
    assert!(!wander::enabled(&h.w));
    let mut furthest = 0.0f32;
    run(&mut h, 1800.0, |h| {
        furthest = furthest.max(from_home(h, MONSTER, &home));
    });
    assert!(furthest < 0.01, "moved {furthest} m");
    assert_eq!(monster::monster_state(&h.w, MONSTER), State::Idle);
}

/// With the option on, a lone idle monster goes out on wanders of a few legs, at walking speed
/// and with the walk sent to the player, beyond 10 m but within the wander radius, and pauses at
/// home between them.
#[test]
fn a_lone_monster_walks_out_and_back_within_its_radius_and_pauses_between() {
    let mut h = harness();
    lone(&mut h, MONSTER, 100.0, 100.0);
    let home = h.pos(MONSTER);
    on(&h);
    start_capture();

    let mut furthest = 0.0f32;
    let mut fastest = 0.0f32;
    let mut window: std::collections::VecDeque<Position> = std::collections::VecDeque::new();
    let mut outings = 0;
    let mut out = false;
    let mut still = 0.0f64;
    let mut long_pauses = 0;
    run(&mut h, 3600.0, |h| {
        let at = h.pos(MONSTER);
        let d = across(&at, &home);
        furthest = furthest.max(d);
        if d > 3.0 && !out {
            out = true;
            outings += 1;
        } else if d < 1.0 {
            out = false;
        }
        if window.back().is_some_and(|p| across(p, &at) < 1e-4) {
            still += STEP;
        } else {
            if still >= 10.0 {
                long_pauses += 1;
            }
            still = 0.0;
        }
        window.push_back(at);
        if window.len() > 10 {
            window.pop_front();
            // across one second
            fastest = fastest.max(across(&window[0], window.back().unwrap()));
        }
        assert!(!awareness::is_awake(&h.w, MONSTER));
    });
    assert!(furthest > 10.0, "ranged {furthest} m");
    assert!(furthest <= 35.0, "beyond its radius: {furthest} m");
    assert!(outings >= 5, "{outings} wanders");
    assert!(long_pauses >= outings - 1, "{long_pauses} pauses of 10 s");
    // the walk cycle is 3.12 m/s, the run 4 m/s and more
    assert!(
        (2.5..=3.3).contains(&fastest),
        "{fastest} m/s at the fastest"
    );

    let sent = move_to_positions_sent(MONSTER);
    assert!(sent.len() >= outings * 2, "{} walks sent", sent.len());
    for flags in sent {
        assert_eq!(flags & 0x1, 0x1, "CanWalk: {flags:#X}");
        assert_eq!(flags & 0x2, 0, "no CanRun: {flags:#X}");
    }
}

/// A monster whose home radius (its leash) is shorter than the wander radius keeps inside it,
/// with a margin.
#[test]
fn a_lone_monster_never_wanders_past_its_leash() {
    let mut h = harness();
    lone(&mut h, MONSTER, 100.0, 100.0);
    h.w.objects
        .get_mut(MONSTER)
        .unwrap()
        .set_property(PropertyFloat::HomeRadius, 25.0);
    let home = h.pos(MONSTER);
    on(&h);
    let mut furthest = 0.0f32;
    run(&mut h, 3600.0, |h| {
        furthest = furthest.max(from_home(h, MONSTER, &home));
    });
    assert!(furthest > 10.0, "ranged {furthest} m");
    assert!(furthest <= 17.0, "the leash of 25 m less 8: {furthest} m");
}

/// A wandering monster notices a player who comes near, chases and attacks, and after losing the
/// player goes home, sleeps and wanders again.
#[test]
fn a_wandering_monster_still_attacks_a_player_and_then_wanders_again() {
    let mut h = harness();
    lone(&mut h, MONSTER, 100.0, 100.0);
    let home = h.pos(MONSTER);
    on(&h);
    assert!(
        run_until(&mut h, 600.0, |h| from_home(h, MONSTER, &home) > 4.0),
        "out on a wander"
    );

    let at = h.pos(MONSTER);
    h.move_player(at.position_x + 5.0, at.position_y);
    player_monster::check_monsters(&mut h.w, PLAYER);
    assert!(awareness::is_awake(&h.w, MONSTER), "noticed");
    assert_eq!(combat::attack_target(&h.w, MONSTER), Some(PLAYER));
    let health = h.o(PLAYER).health().current(h.o(PLAYER));
    assert!(
        run_until(&mut h, 30.0, |h| h.o(PLAYER).health().current(h.o(PLAYER))
            < health),
        "attacked"
    );

    // the far corner: out of chase range
    let at = h.pos(MONSTER);
    let corner = |v: f32| if v < 96.0 { 190.0 } else { 2.0 };
    h.move_player(corner(at.position_x), corner(at.position_y));
    assert!(
        run_until(&mut h, 60.0, |h| !awareness::is_awake(&h.w, MONSTER)
            && monster::monster_state(&h.w, MONSTER) == State::Idle),
        "gave up and slept"
    );
    // ACE's way home stops 0.6 m short, edge to edge, which frame-stepped bodies (V594) end
    // a little over a metre from the spot
    assert!(
        run_until(&mut h, 120.0, |h| from_home(h, MONSTER, &home) < 1.5),
        "home"
    );
    assert!(
        run_until(&mut h, 600.0, |h| from_home(h, MONSTER, &home) > 4.0),
        "wandering again"
    );
}

/// NPCs, vendors, immobile and walkless creatures, and creatures moved by their emotes stay put;
/// a plain monster beside them wanders.
#[test]
fn npcs_vendors_and_static_creatures_never_wander() {
    use empyrean_entity::models::properties_emote::PropertiesEmote;
    use empyrean_entity::models::properties_emote_action::PropertiesEmoteAction;

    let mut h = harness();
    let npc = ObjectGuid::new(0x8000_0301);
    let vendor = ObjectGuid::new(0x8000_0302);
    let immobile = ObjectGuid::new(0x8000_0303);
    let walkless = ObjectGuid::new(0x8000_0304);
    let scripted = ObjectGuid::new(0x8000_0305);
    h.creature(Class::Creature, npc, "Guard", 60.0, 60.0);
    h.w.objects
        .get_mut(npc)
        .unwrap()
        .set_property(PropertyBool::Attackable, false);
    h.creature(Class::Vendor, vendor, "Vendor", 60.0, 140.0);
    h.w.objects
        .get_mut(vendor)
        .unwrap()
        .set_property(PropertyBool::Attackable, false);
    h.creature(Class::Creature, immobile, "Totem", 140.0, 60.0);
    h.w.objects
        .get_mut(immobile)
        .unwrap()
        .set_property(PropertyBool::AiImmobile, true);
    h.creature(Class::Creature, walkless, "Pillar", 140.0, 140.0);
    h.w.objects
        .get_mut(walkless)
        .unwrap()
        .set_property(PropertyDataId::MotionTable, 0x0900_0399);
    h.creature(Class::Creature, scripted, "Dancer", 100.0, 170.0);
    let set = PropertiesEmote {
        category: empyrean_entity::enums::EmoteCategory::HeartBeat,
        probability: 0.0,
        properties_emote_action: vec![PropertiesEmoteAction {
            r#type: empyrean_entity::enums::EmoteType::MoveToPos
                .0
                .cast_unsigned(),
            ..PropertiesEmoteAction::default()
        }],
        ..PropertiesEmote::default()
    };
    h.w.objects
        .get_mut(scripted)
        .unwrap()
        .biota
        .properties_emote = Some(Arc::new(vec![set]));
    let kept = [npc, vendor, immobile, walkless, scripted];
    for g in kept {
        h.w.objects
            .get_mut(g)
            .unwrap()
            .set_property(PropertyFloat::TimeToRot, -1.0);
        h.place(g);
    }
    lone(&mut h, MONSTER, 100.0, 100.0);
    let homes: Vec<Position> = kept.iter().map(|&g| h.pos(g)).collect();
    let home = h.pos(MONSTER);
    on(&h);

    let mut moved = [0.0f32; 5];
    let mut furthest = 0.0f32;
    run(&mut h, 1800.0, |h| {
        for (i, g) in kept.iter().enumerate() {
            moved[i] = moved[i].max(from_home(h, *g, &homes[i]));
        }
        furthest = furthest.max(from_home(h, MONSTER, &home));
    });
    for (i, g) in kept.iter().enumerate() {
        assert!(moved[i] < 0.01, "{g} moved {} m", moved[i]);
        assert!(!wander::can_wander(&mut h.w, *g), "{g}");
    }
    assert!(furthest > 3.0, "the plain monster wandered: {furthest} m");
}

/// Three monsters of one generator standing together, with sight shortened to 10 m.
fn group(h: &mut H) -> [ObjectGuid; 3] {
    let members = [
        ObjectGuid::new(0x8000_0401),
        ObjectGuid::new(0x8000_0402),
        ObjectGuid::new(0x8000_0403),
    ];
    for (g, (x, y)) in members
        .iter()
        .zip([(150.0, 100.0), (152.0, 101.0), (149.0, 102.5)])
    {
        h.monster_as(*g, x, y);
        let o = h.w.objects.get_mut(*g).unwrap();
        o.wo.world_object_generators.generator = Some(GEN);
        o.set_property(PropertyFloat::VisualAwarenessRange, 10.0);
    }
    members
}

/// In a group one member at a time goes out as the scout, well beyond the group's spot, and
/// comes back; the others stay within a couple of metres of home. A lone monster nearby wanders
/// on its own.
#[test]
fn a_group_sends_out_one_scout_at_a_time_and_the_rest_stay_home() {
    let mut h = harness();
    let members = group(&mut h);
    lone(&mut h, MONSTER, 60.0, 100.0);
    let homes: Vec<Position> = members.iter().map(|&g| h.pos(g)).collect();
    let lone_home = h.pos(MONSTER);
    on(&h);
    h.advance(STEP);
    h.tick();
    assert_eq!(wander::group_of(&mut h.w, members[0]).len(), 2);
    assert!(wander::group_of(&mut h.w, MONSTER).is_empty());

    let mut furthest = [0.0f32; 3];
    let mut lone_furthest = 0.0f32;
    let mut most_away = 0;
    let mut returns = 0;
    let mut was_away = [false; 3];
    run(&mut h, 3600.0, |h| {
        let mut away = 0;
        for (i, g) in members.iter().enumerate() {
            let d = from_home(h, *g, &homes[i]);
            furthest[i] = furthest[i].max(d);
            if d > 3.0 {
                away += 1;
                was_away[i] = true;
            } else if d < 1.0 && was_away[i] {
                was_away[i] = false;
                returns += 1;
            }
        }
        most_away = most_away.max(away);
        lone_furthest = lone_furthest.max(from_home(h, MONSTER, &lone_home));
    });
    assert_eq!(most_away, 1, "one scout out at a time");
    assert!(returns >= 2, "scouts came back {returns} times");
    let scout_range = furthest.iter().copied().fold(0.0f32, f32::max);
    assert!(scout_range > 10.0, "scouted {scout_range} m out");
    assert!(
        lone_furthest > 10.0,
        "the lone monster ranged {lone_furthest} m"
    );
}

/// Waits for a scout to be more than 20 m out, then brings the player 3 m beyond it and lets it
/// notice the player: the scout, and the members at home (out of their 10 m sight).
fn scout_notices_the_player(h: &mut H, members: &[ObjectGuid; 3]) -> (ObjectGuid, Vec<ObjectGuid>) {
    let homes: Vec<Position> = members.iter().map(|&g| h.pos(g)).collect();
    on(h);
    let mut scout = None;
    assert!(
        run_until(h, 7200.0, |h| {
            scout = members
                .iter()
                .zip(&homes)
                .find(|(g, home)| from_home(h, **g, home) > 20.0)
                .map(|(g, _)| *g);
            scout.is_some()
        }),
        "a scout went out"
    );
    let scout = scout.unwrap();
    assert_eq!(
        wander::outing(&h.w, scout),
        Outing::Scout,
        "out as the scout"
    );
    let home = homes[members.iter().position(|&g| g == scout).unwrap()];
    let at = h.pos(scout);
    let (dx, dy) = (
        at.position_x - home.position_x,
        at.position_y - home.position_y,
    );
    let len = dx.hypot(dy);
    h.move_player(
        at.position_x + dx / len * 3.0,
        at.position_y + dy / len * 3.0,
    );
    player_monster::check_monsters(&mut h.w, PLAYER);
    assert!(awareness::is_awake(&h.w, scout), "the scout noticed");
    let others: Vec<ObjectGuid> = members.iter().copied().filter(|&g| g != scout).collect();
    for &g in &others {
        assert!(!awareness::is_awake(&h.w, g), "{g} too far to notice");
    }
    (scout, others)
}

/// A scout far from its group that finds a player calls it after a moment: the members wake with
/// the scout's target and come to fight.
#[test]
fn a_scout_calls_its_group_which_comes_and_attacks_the_player() {
    let mut h = harness();
    let members = group(&mut h);
    let (_scout, others) = scout_notices_the_player(&mut h, &members);
    run(&mut h, 1.0, |_| {});
    for &g in &others {
        assert!(!awareness::is_awake(&h.w, g), "{g}: not called yet");
    }
    run(&mut h, 1.0, |_| {});
    for &g in &others {
        assert!(awareness::is_awake(&h.w, g), "{g}: called");
        assert_eq!(combat::attack_target(&h.w, g), Some(PLAYER));
    }
    let player = h.pos(PLAYER);
    assert!(
        run_until(&mut h, 30.0, |h| others
            .iter()
            .all(|&g| across(&h.pos(g), &player) < 2.5)),
        "the group came to the fight"
    );
}

/// A scout killed before it calls brings nobody; one killed after has already called.
#[test]
fn a_scout_killed_before_its_call_brings_nobody_and_one_killed_after_already_has() {
    let mut h = harness();
    let members = group(&mut h);
    let homes: Vec<Position> = members.iter().map(|&g| h.pos(g)).collect();
    let (scout, others) = scout_notices_the_player(&mut h, &members);
    run(&mut h, 0.5, |_| {});
    creature_death::smite(&mut h.w, scout, PLAYER, false);
    run(&mut h, 10.0, |_| {});
    for &g in &others {
        assert!(!awareness::is_awake(&h.w, g), "{g} was called");
        let i = members.iter().position(|&m| m == g).unwrap();
        assert!(from_home(&h, g, &homes[i]) < 3.0, "{g} left home");
    }

    let mut h = harness();
    let members = group(&mut h);
    let (scout, others) = scout_notices_the_player(&mut h, &members);
    run(&mut h, 2.0, |_| {});
    creature_death::smite(&mut h.w, scout, PLAYER, false);
    run(&mut h, 1.0, |_| {});
    for &g in &others {
        assert!(
            awareness::is_awake(&h.w, g),
            "{g}: called before the scout died"
        );
        assert_eq!(combat::attack_target(&h.w, g), Some(PLAYER));
    }
}

#[cfg(feature = "real-content")]
mod real_content {
    use std::time::Duration;

    use empyrean_common::clock::{ClockSnapshot, VirtualClock};
    use empyrean_common::dotnet::datetime::TimeSpan;
    use empyrean_common::thread_safe_random::ThreadSafeRandom;
    use empyrean_content::PackContent;
    use empyrean_dat::{DatManager, RealDats};
    use empyrean_entity::LandblockId;
    use empyrean_world::entity::actions::delay_manager;
    use empyrean_world::entity::timers::{self, TimersState};
    use empyrean_world::managers::guid_manager as gm;
    use empyrean_world::physics::phys_ext;
    use empyrean_world::World;

    use super::*;

    /// The Drudge Hideout, under Holtburg.
    const HIDEOUT: u32 = 0x019E;

    fn world() -> (World, VirtualClock) {
        let dir = dereth_dat::testing::dat_dir();
        let dats = DatManager::initialize(Arc::new(RealDats::open(&dir).unwrap_or_else(|e| {
            panic!(
                "the real-content tier needs the retail dats under {} (set DERETH_TEST_DAT_DIR): {e}",
                dir.display()
            )
        })))
        .expect("retail dats");
        let path = empyrean_common::test_paths::world_pack();
        let pack = PackContent::open(&path).unwrap_or_else(|e| {
            panic!(
                "the real-content tier needs world.pack at {} (set EMPYREAN_TEST_WORLD_PACK): {e}",
                path.display()
            )
        });
        let clock = VirtualClock::default();
        let t = TimersState::new(&clock);
        let mut w = World::new(ClockSnapshot::take(&clock, t.portal_year_ticks), dats);
        w.timers = t;
        w.content = Arc::new(pack);
        gm::initialize(&mut w, &mut empyrean_testkit::EmptyShard);
        pm::initialize(&mut w, true);
        ThreadSafeRandom::seed(565);
        (w, clock)
    }

    fn step(w: &mut World, clock: &VirtualClock, secs: f64) {
        let d = Duration::from_secs_f64(secs);
        clock.advance(d);
        timers::advance_portal_year_ticks(
            w,
            TimeSpan::from_ticks(i64::try_from(d.as_nanos() / 100).unwrap()),
        );
        w.now = ClockSnapshot::take(clock, w.timers.portal_year_ticks);
        delay_manager::run_actions(w);
        let pyt = w.timers.portal_year_ticks;
        lm::tick(w, pyt);
    }

    /// Whether the body of `g` stands inside the room (interior cell) it is in.
    fn in_its_room(w: &World, g: ObjectGuid) -> bool {
        let Some(at) = w
            .objects
            .get(g)
            .and_then(|o| o.phys)
            .and_then(|b| phys_ext::position(w, b))
        else {
            return false;
        };
        let land = w.physics.land();
        !at.cell.is_outdoor()
            && land.env_cell(at.cell).is_some_and(|geom| {
                dereth_physics::cell::Cell::Env { id: at.cell, geom }.point_in_cell(at.frame.origin)
            })
    }

    /// In the Drudge Hideout the drudges wander about their rooms: every one stays inside the
    /// dungeon's rooms (never in a wall or out of the dungeon) for half an hour, and some move.
    #[test]
    fn monsters_in_a_dungeon_wander_without_passing_through_walls() {
        let (mut w, clock) = world();
        let lb = LandblockId::new(HIDEOUT << 16 | 0xFFFF);
        lm::get_landblock(&mut w, lb, false, false);
        step(&mut w, &clock, 0.2);
        w.landblock_manager.landblocks.expect_mut(lb).permaload = true;
        let drudges: Vec<ObjectGuid> = w
            .landblock_manager
            .landblocks
            .expect(lb)
            .world_object_guids()
            .copied()
            .collect::<Vec<_>>()
            .into_iter()
            .filter(|&g| {
                w.objects
                    .get(g)
                    .and_then(|o| o.location())
                    .is_some_and(|l| l.indoors())
                    && wander::can_wander(&mut w, g)
            })
            .collect();
        assert!(
            drudges.len() >= 5,
            "{} monsters that can wander",
            drudges.len()
        );
        let homes: Vec<Position> = drudges
            .iter()
            .map(|&g| w.objects.get(g).unwrap().location().unwrap())
            .collect();
        for &g in &drudges {
            assert!(in_its_room(&w, g), "{g} placed in its room");
        }
        pm::modify_bool(&w, "monster_wander", true);

        let mut furthest = vec![0.0f32; drudges.len()];
        for _ in 0..9000 {
            step(&mut w, &clock, 0.2);
            for (i, &g) in drudges.iter().enumerate() {
                let Some(at) = w.objects.get(g).and_then(|o| o.location()) else {
                    continue;
                };
                assert!(in_its_room(&w, g), "{g} left the rooms at {at:?}");
                assert_eq!(at.landblock(), HIDEOUT, "{g}");
                furthest[i] = furthest[i].max(across(&at, &homes[i]));
            }
        }
        let wandered = furthest.iter().filter(|&&d| d > 3.0).count();
        assert!(wandered >= 2, "{wandered} wandered: {furthest:?}");
    }
}
