//! Divergence: V-door-commands
//! `open` and `close` open or close a door whatever its state: locked, busy, already open or
//! already shut. The door is the one named by its id, else the selected one.
//! Fixture: synthetic dats and weenies, flat land, a door with no motion table, isolated world
//! state.

use std::sync::Arc;
use std::time::Duration;

use empyrean_command::command_manager;
use empyrean_command::empyrean::door_commands as dc;
use empyrean_common::clock::{ClockSnapshot, VirtualClock};
use empyrean_common::dotnet::datetime::TimeSpan;
use empyrean_content::models::world::Weenie;
use empyrean_content::MemContent;
use empyrean_dat::FakeDats;
use empyrean_entity::enums::{AccessLevel, PropertyDataId, PropertyString, WeenieType};
use empyrean_entity::{LandblockId, ObjectGuid, Position};
use empyrean_net::SessionId;
use empyrean_testkit::{land, EmptyShard};
use empyrean_world::dispatch::{self, Class};
use empyrean_world::entity::actions::delay_manager;
use empyrean_world::entity::timers::TimersState;
use empyrean_world::factories::world_object_factory as factory;
use empyrean_world::managers::guid_manager as gm;
use empyrean_world::managers::landblock_manager as lm;
use empyrean_world::managers::property_manager as pm;
use empyrean_world::network::game_messages::game_message::{start_capture, take_sent};
use empyrean_world::network::game_messages::game_message_opcode::GameMessageOpcode;
use empyrean_world::sessions::SessionData;
use empyrean_world::world_objects::world_object::{CtorEnv, WorldObject};
use empyrean_world::World;

const LB: u32 = 0xA9B4_0000;
const P: ObjectGuid = ObjectGuid::new(0x5000_0001);
const S: SessionId = SessionId {
    client_id: 1,
    generation: 1,
};
const PLAYER_WCID: u32 = 1;
const DOOR: u32 = 2;
const TORCH: u32 = 3;

fn weenie(wcid: u32, name: &str, weenie_type: WeenieType) -> Weenie {
    Weenie::new(wcid, name, weenie_type)
        .with_string(PropertyString::Name, name)
        .with_did(PropertyDataId::Setup, land::TEST_SETUP)
}

/// A world on flat land in virtual time, with an admin player P on session S.
struct H {
    w: World,
    clock: VirtualClock,
}

impl H {
    fn new() -> Self {
        let clock = VirtualClock::default();
        let timers = TimersState::new(&clock);
        let now = ClockSnapshot::take(&clock, timers.portal_year_ticks);
        let mut w = World::new(
            now,
            empyrean_testkit::dats::with_stat_tables(FakeDats::new())
                .build()
                .expect("fake dats"),
        );
        w.timers = timers;
        w.content = Arc::new(
            MemContent::new()
                .weenie(
                    weenie(PLAYER_WCID, "human", WeenieType::Creature)
                        .with_did(PropertyDataId::CombatTable, 0x3000_0000),
                )
                .weenie(weenie(DOOR, "Door", WeenieType::Door))
                .weenie(weenie(TORCH, "Torch", WeenieType::Generic)),
        );
        gm::initialize(&mut w, &mut EmptyShard);
        land::use_flat_land_with_test_setup(&mut w, &[0xA9B4], 0);
        pm::initialize(&mut w, true);
        let mut h = H { w, clock };

        let weenie =
            h.w.content
                .get_cached_weenie(PLAYER_WCID)
                .expect("player weenie");
        let mut o = CtorEnv::with_world(&h.w, |env| {
            empyrean_world::world_objects::player::player_from_weenie(
                env,
                Class::Player,
                weenie,
                P,
                1,
            )
        });
        o.set_location(Some(at(20.0, 20.0)));
        o.player.as_mut().unwrap().player.character =
            Some(empyrean_store::models::shard::Character::default());
        h.w.objects.insert(o).expect("fresh");
        let mut s = SessionData::default();
        s.set_account(7, "acct".to_owned(), AccessLevel::Admin);
        s.set_player(Some(P));
        h.w.sessions.insert(S, s);
        lm::get_landblock(&mut h.w, LandblockId::new(LB | 0xFFFF), false, false);
        assert!(lm::add_object(&mut h.w, P, false), "the player is placed");
        h
    }

    /// A new object of `wcid` on the landblock at (x, y).
    fn place(&mut self, wcid: u32, x: f32, y: f32) -> ObjectGuid {
        let weenie = self.w.content.get_cached_weenie(wcid).expect("test weenie");
        let g = gm::new_dynamic_guid(&mut self.w);
        let mut o = CtorEnv::with_world(&self.w, |env| {
            factory::create_world_object(env, Some(weenie), g)
        })
        .expect("constructible");
        o.set_location(Some(at(x, y)));
        assert!(self.w.objects.insert(o).is_ok());
        assert!(lm::add_object(&mut self.w, g, false));
        g
    }

    fn o(&self, g: ObjectGuid) -> &WorldObject {
        self.w.objects.get(g).expect("live object")
    }

    fn o_mut(&mut self, g: ObjectGuid) -> &mut WorldObject {
        self.w.objects.get_mut(g).expect("live object")
    }

    /// Advances virtual time by `secs`, then one pass: the delay manager, then the landblocks.
    fn run(&mut self, secs: f64) {
        let d = Duration::from_secs_f64(secs);
        self.clock.advance(d);
        empyrean_world::entity::timers::advance_portal_year_ticks(
            &mut self.w,
            TimeSpan::from_ticks(i64::try_from(d.as_nanos() / 100).unwrap()),
        );
        self.w.now = ClockSnapshot::take(&self.clock, self.w.timers.portal_year_ticks);
        delay_manager::run_actions(&mut self.w);
        let pyt = self.w.timers.portal_year_ticks;
        lm::tick(&mut self.w, pyt);
    }

    /// What `command` says on the console, given `parameters`.
    fn console(
        &mut self,
        command: fn(&mut World, Option<SessionId>, &[String]),
        parameters: &[&str],
    ) -> Vec<String> {
        let parameters: Vec<String> = parameters.iter().map(|p| (*p).to_owned()).collect();
        command_manager::start_console_capture();
        command(&mut self.w, None, &parameters);
        command_manager::take_console_output()
    }

    /// `command` from player P, with `selected` appraised.
    fn as_player(
        &mut self,
        command: fn(&mut World, Option<SessionId>, &[String]),
        selected: ObjectGuid,
    ) {
        self.o_mut(P)
            .set_current_appraisal_target(Some(selected.full()));
        command(&mut self.w, Some(S), &[]);
    }

    /// Whether the door is open, and whether its body lets a player through.
    fn state(&self, d: ObjectGuid) -> (bool, bool) {
        (self.o(d).is_open(), self.o(d).ethereal() == Some(true))
    }
}

fn at(x: f32, y: f32) -> Position {
    Position::from_components(LB | 0x0001, x, y, 0.0, 0.0, 0.0, 0.0, 1.0, false)
}

fn id(g: ObjectGuid) -> String {
    format!("0x{:08X}", g.full())
}

/// How many motions reached player P since the capture began.
fn motions() -> usize {
    take_sent()
        .into_iter()
        .filter(|(s, _, b)| {
            *s == S
                && u32::from_le_bytes(b[0..4].try_into().unwrap()) == GameMessageOpcode::Motion.0
        })
        .count()
}

#[test]
fn a_door_id_is_read_with_or_without_0x() {
    assert_eq!(
        dc::parse_id("0x78A020C7"),
        Some(ObjectGuid::new(0x78A0_20C7))
    );
    assert_eq!(dc::parse_id("78a020c7"), Some(ObjectGuid::new(0x78A0_20C7)));
    assert_eq!(dc::parse_id("door"), None);
}

#[test]
fn open_opens_a_shut_door_named_by_its_id() {
    let mut h = H::new();
    let d = h.place(DOOR, 21.0, 20.0);
    start_capture();
    assert_eq!(
        h.console(dc::handle_open, &[&id(d)]),
        [format!("Opened Door ({}).", id(d))]
    );
    assert_eq!(h.state(d), (true, true));
    assert_eq!(motions(), 1, "the open motion reaches the player");
}

#[test]
fn open_opens_a_locked_door_and_leaves_it_locked() {
    let mut h = H::new();
    let d = h.place(DOOR, 21.0, 20.0);
    h.o_mut(d).set_is_locked(true);
    h.o_mut(d).set_default_locked(true);
    h.console(dc::handle_open, &[&id(d)]);
    assert_eq!(h.state(d), (true, true));
    assert!(h.o(d).is_locked(), "still locked");
    // it closes after its usual time, as after a use
    h.run(30.5);
    assert!(!h.o(d).is_open() && h.o(d).is_locked());
}

#[test]
fn open_opens_a_door_busy_closing() {
    let mut h = H::new();
    let d = h.place(DOOR, 21.0, 20.0);
    dispatch::act_on_use::act_on_use(&mut h.w, d, P);
    h.run(0.1);
    dispatch::act_on_use::act_on_use(&mut h.w, d, P);
    assert!(
        h.o(d).wo.world_object.is_busy && !h.o(d).is_open(),
        "closing"
    );
    h.console(dc::handle_open, &[&id(d)]);
    h.run(1.0);
    assert_eq!(h.state(d), (true, true), "the close's end leaves it open");
}

#[test]
fn open_plays_the_open_motion_again_on_an_open_door() {
    let mut h = H::new();
    let d = h.place(DOOR, 21.0, 20.0);
    h.console(dc::handle_open, &[&id(d)]);
    h.run(0.1);
    start_capture();
    h.console(dc::handle_open, &[&id(d)]);
    assert_eq!(h.state(d), (true, true));
    assert_eq!(motions(), 1);
}

#[test]
fn close_closes_an_open_door_selected_by_the_player() {
    let mut h = H::new();
    let d = h.place(DOOR, 21.0, 20.0);
    dispatch::act_on_use::act_on_use(&mut h.w, d, P);
    h.run(0.1);
    h.as_player(dc::handle_close, d);
    h.run(1.0);
    assert_eq!(h.state(d), (false, false));
}

#[test]
fn close_closes_a_door_busy_opening() {
    let mut h = H::new();
    let d = h.place(DOOR, 21.0, 20.0);
    dispatch::act_on_use::act_on_use(&mut h.w, d, P);
    assert!(
        h.o(d).wo.world_object.is_busy && h.o(d).is_open(),
        "opening"
    );
    assert_eq!(
        h.console(dc::handle_close, &[&id(d)]),
        [format!("Closed Door ({}).", id(d))]
    );
    h.run(1.0);
    assert_eq!(h.state(d), (false, false));
}

#[test]
fn close_closes_an_open_locked_door() {
    let mut h = H::new();
    let d = h.place(DOOR, 21.0, 20.0);
    h.console(dc::handle_open, &[&id(d)]);
    h.o_mut(d).set_is_locked(true);
    h.run(0.1);
    h.console(dc::handle_close, &[&id(d)]);
    h.run(1.0);
    assert_eq!(h.state(d), (false, false));
    assert!(h.o(d).is_locked());
}

#[test]
fn close_plays_the_close_motion_again_on_a_shut_door() {
    let mut h = H::new();
    let d = h.place(DOOR, 21.0, 20.0);
    start_capture();
    h.as_player(dc::handle_close, d);
    assert_eq!(motions(), 1);
    h.run(1.0);
    assert_eq!(h.state(d), (false, false));
}

#[test]
fn a_door_opened_by_the_player_selecting_it_opens() {
    let mut h = H::new();
    let d = h.place(DOOR, 21.0, 20.0);
    h.as_player(dc::handle_open, d);
    assert_eq!(h.state(d), (true, true));
}

#[test]
fn what_is_not_a_door_is_refused_and_said_so() {
    let mut h = H::new();
    let t = h.place(TORCH, 21.0, 20.0);
    assert_eq!(
        h.console(dc::handle_open, &[&id(t)]),
        [format!("Torch ({}) is not a door.", id(t))]
    );
    assert_eq!(
        h.console(dc::handle_close, &["0x7FFFFFFF"]),
        ["There is no object 0x7FFFFFFF in the world."]
    );
    assert_eq!(
        h.console(dc::handle_open, &["door"]),
        ["door is not a door id, such as 0x78A020C7."]
    );
    assert_eq!(
        h.console(dc::handle_open, &[]),
        ["Select a door, or name one by its id."]
    );
}
