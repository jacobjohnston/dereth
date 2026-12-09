//! Not ACE: the `loot_all` Py extension (sub-opcodes `0x000B`/`0x000C`), and the single take and
//! stack merge it shares its rules with. The single paths' bytes are pinned in
//! `single_take_transcript.txt`, recorded before they were split into shared steps.
//! Fixture: synthetic content on flat land in virtual time, one player beside a box and a corpse.

use std::fmt::Write as _;
use std::sync::Arc;
use std::time::Duration;

use dereth_protocol::extensions::{
    sub_opcode, LootAll, LootAllEnd, LootAllResult, LootRefused, LootTaken, LOOT_ALL,
};
use empyrean_common::clock::{ClockSnapshot, VirtualClock};
use empyrean_common::dotnet::datetime::{DotNetDateTime, TimeSpan};
use empyrean_common::thread_safe_random::ThreadSafeRandom;
use empyrean_content::models::world::{Quest, Weenie as ContentWeenie};
use empyrean_content::MemContent;
use empyrean_dat::FakeDats;
use empyrean_entity::enums::{
    PropertyAttribute, PropertyDataId, PropertyInt, PropertyString, WeenieError, WeenieType,
};
use empyrean_entity::{LandblockId, ObjectGuid, Position};
use empyrean_net::SessionId;
use empyrean_net::{ClientMessage, SessionState};
use empyrean_testkit::{land, EmptyShard};
use empyrean_world::dispatch::{self, Class};
use empyrean_world::entity::actions::delay_manager;
use empyrean_world::entity::timers::TimersState;
use empyrean_world::factories::world_object_factory as factory;
use empyrean_world::managers::guid_manager as gm;
use empyrean_world::managers::landblock_manager as lm;
use empyrean_world::managers::property_manager as pm;
use empyrean_world::managers::quest_manager::{self as qm, QuestOwner};
use empyrean_world::network::game_messages::game_message::{start_capture, take_sent};
use empyrean_world::network::managers::inbound_message_manager::{
    handle_client_message, run_inbound_message_queue,
};
use empyrean_world::sessions::SessionData;
use empyrean_world::world_objects::world_object::{CtorEnv, WorldObject};
use empyrean_world::world_objects::{container, corpse, player_inventory as pi};
use empyrean_world::World;

const LB: u32 = 0xA9B4_0000;
const P: ObjectGuid = ObjectGuid::new(0x5000_0001);
const S: SessionId = SessionId {
    client_id: 1,
    generation: 1,
};

const PLAYER_WCID: u32 = 1;
const BOX: u32 = 2;
const CORPSE: u32 = 3;
const GEM: u32 = 4;
const COINS: u32 = 5;
const PACK: u32 = 6;
const RING: u32 = 7; // unique, one at most
const STAMPED: u32 = 8; // carries a quest stamp
const ANVIL: u32 = 9; // heavy
const STAMPED_COINS: u32 = 10; // a stack with a quest stamp
const QUEST: &str = "StampedGemPickup";

fn weenie(wcid: u32, name: &str, weenie_type: WeenieType) -> ContentWeenie {
    ContentWeenie::new(wcid, name, weenie_type)
        .with_string(PropertyString::Name, name)
        .with_did(PropertyDataId::Setup, land::TEST_SETUP)
}

fn content() -> MemContent {
    MemContent::new()
        .weenie(
            weenie(PLAYER_WCID, "human", WeenieType::Creature)
                .with_did(PropertyDataId::CombatTable, 0x3000_0000)
                .with_int(PropertyInt::ItemsCapacity, 102)
                .with_int(PropertyInt::ContainersCapacity, 7),
        )
        .weenie(
            weenie(BOX, "Box", WeenieType::Container)
                .with_int(PropertyInt::ItemsCapacity, 24)
                .with_int(PropertyInt::ContainersCapacity, 2),
        )
        .weenie(
            weenie(CORPSE, "Corpse of Drudge", WeenieType::Corpse)
                .with_int(PropertyInt::ItemsCapacity, 120)
                .with_int(PropertyInt::ContainersCapacity, 2),
        )
        .weenie(
            weenie(GEM, "Gem", WeenieType::Generic)
                .with_int(PropertyInt::EncumbranceVal, 5)
                .with_int(PropertyInt::Value, 50),
        )
        .weenie(
            weenie(COINS, "Pyreal", WeenieType::Coin)
                .with_int(PropertyInt::MaxStackSize, 100)
                .with_int(PropertyInt::StackSize, 1)
                .with_int(PropertyInt::StackUnitEncumbrance, 0)
                .with_int(PropertyInt::StackUnitValue, 1)
                .with_int(PropertyInt::Value, 1),
        )
        .weenie(
            weenie(PACK, "Pack", WeenieType::Container)
                .with_int(PropertyInt::ItemsCapacity, 24)
                .with_int(PropertyInt::EncumbranceVal, 10)
                .with_bool(
                    empyrean_entity::enums::PropertyBool::RequiresBackpackSlot,
                    true,
                ),
        )
        .weenie(
            weenie(RING, "Unique Ring", WeenieType::Generic)
                .with_int(PropertyInt::EncumbranceVal, 1)
                .with_int(PropertyInt::Unique, 1),
        )
        .weenie(
            weenie(STAMPED, "Stamped Gem", WeenieType::Generic)
                .with_int(PropertyInt::EncumbranceVal, 1)
                .with_string(PropertyString::Quest, QUEST),
        )
        .weenie(
            weenie(ANVIL, "Anvil", WeenieType::Generic)
                .with_int(PropertyInt::EncumbranceVal, 60_000),
        )
        .weenie(
            weenie(STAMPED_COINS, "Stamped Token", WeenieType::Stackable)
                .with_int(PropertyInt::MaxStackSize, 100)
                .with_int(PropertyInt::StackSize, 1)
                .with_string(PropertyString::Quest, QUEST),
        )
        .quest(Quest {
            id: 1,
            name: QUEST.to_owned(),
            min_delta: 72_000,
            max_solves: -1,
            message: None,
            last_modified: DotNetDateTime::new(2026, 1, 1),
        })
}

fn at(x: f32, y: f32) -> Position {
    Position::from_components(LB | 0x0001, x, y, 0.0, 0.0, 0.0, 0.0, 1.0, false)
}

/// A world on flat land in virtual time, with the player P (session S, at 20,20, every attribute
/// 100, burden 0) and ACE's default server properties.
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
        w.content = Arc::new(content());
        gm::initialize(&mut w, &mut EmptyShard);
        land::use_flat_land_with_test_setup(&mut w, &[0xA9B4], 0);
        pm::initialize(&mut w, true);
        ThreadSafeRandom::seed(514);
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
        for a in [
            PropertyAttribute::Strength,
            PropertyAttribute::Endurance,
            PropertyAttribute::Coordination,
            PropertyAttribute::Quickness,
            PropertyAttribute::Focus,
            PropertyAttribute::Self_,
        ] {
            o.biota
                .properties_attribute
                .get_or_insert_with(Default::default)
                .get_or_insert_with(a, Default::default)
                .init_level = 100;
        }
        o.set_encumbrance_val(Some(0));
        o.set_value(Some(0));
        o.set_location(Some(at(20.0, 20.0)));
        o.player.as_mut().unwrap().player.character =
            Some(empyrean_store::models::shard::Character::default());
        h.w.objects.insert(o).expect("fresh");
        let mut s = SessionData::default();
        s.set_account(
            7,
            "acct".to_owned(),
            empyrean_entity::enums::AccessLevel::Player,
        );
        s.set_player(Some(P));
        h.w.sessions.insert(S, s);
        lm::get_landblock(&mut h.w, LandblockId::new(LB | 0xFFFF), false, false);
        assert!(lm::add_object(&mut h.w, P, false), "the player is placed");
        h
    }

    fn spawn(&mut self, wcid: u32) -> ObjectGuid {
        let weenie = self.w.content.get_cached_weenie(wcid).expect("test weenie");
        let guid = gm::new_dynamic_guid(&mut self.w);
        let o = CtorEnv::with_world(&self.w, |env| {
            factory::create_world_object(env, Some(weenie), guid)
        })
        .expect("constructible");
        assert!(self.w.objects.insert(o).is_ok());
        guid
    }

    /// A new object of `wcid` on the landblock beside the player.
    fn place(&mut self, wcid: u32) -> ObjectGuid {
        let g = self.spawn(wcid);
        self.o_mut(g).set_location(Some(at(20.5, 20.0)));
        assert!(lm::add_object(&mut self.w, g, false));
        g
    }

    /// A monster's corpse beside the player.
    fn monster_corpse(&mut self) -> ObjectGuid {
        let c = self.place(CORPSE);
        corpse::set_is_monster(&mut self.w, c, true);
        self.o_mut(c).set_victim_id(Some(0x8000_0F00));
        self.o_mut(c).set_killer_id(Some(P.full()));
        c
    }

    /// A new object of `wcid` (a stack of `size` when given) inside `c`.
    fn put(&mut self, c: ObjectGuid, wcid: u32, size: Option<i32>) -> ObjectGuid {
        let g = self.spawn(wcid);
        if let Some(n) = size {
            let o = self.o_mut(g);
            o.set_stack_size_prop(Some(n));
            o.set_encumbrance_val(Some(o.stack_unit_encumbrance().unwrap_or(0) * n));
            o.set_value(Some(o.stack_unit_value().unwrap_or(0) * n));
        }
        assert!(container::try_add_to_inventory(
            &mut self.w,
            c,
            g,
            0,
            false,
            false
        ));
        g
    }

    /// A new object of `wcid` in the player's pack.
    fn give(&mut self, wcid: u32, size: Option<i32>) -> ObjectGuid {
        self.put(P, wcid, size)
    }

    /// The player opens `c` (`ActOnUse`).
    fn open(&mut self, c: ObjectGuid) {
        dispatch::act_on_use::act_on_use(&mut self.w, c, P);
        self.settle();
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

    /// Five seconds in quarter steps: long enough for a walk, a pickup and the return to stance.
    fn settle(&mut self) {
        for _ in 0..20 {
            self.run(0.25);
        }
    }

    fn holds(&self, item: ObjectGuid) -> bool {
        container::get_inventory_item(&self.w, P, item).is_some()
    }

    /// The session is in the world, and its client agreed to Loot All when `agreed`.
    fn in_world(&mut self, agreed: bool) {
        let s = self.w.sessions.get_mut(S).expect("the session");
        s.state = SessionState::WorldConnected;
        s.extensions = if agreed { vec![LOOT_ALL] } else { Vec::new() };
    }

    fn stack(&self, g: ObjectGuid) -> Option<i32> {
        self.o(g).stack_size()
    }

    /// Stamps the quest on the player, as a solve now.
    fn stamp(&mut self) {
        qm::stamp(&mut self.w, &mut QuestOwner::Creature(P), QUEST);
    }
}

/// What the world sent the session S, each message in hex.
fn sent_to_s() -> Vec<String> {
    take_sent()
        .into_iter()
        .filter(|(s, _, _)| *s == S)
        .map(|(_, _, b)| {
            b.iter().fold(String::new(), |mut s, x| {
                let _ = write!(s, "{x:02x}");
                s
            })
        })
        .collect()
}

// ------------------------------------------------------------------ the single paths' bytes

/// Each single take and merge scenario, and what it sent.
fn single_take_transcript() -> String {
    type Scenario = fn(&mut H);
    let scenarios: [(&str, Scenario); 11] = [
        ("a_gem_from_an_open_box", |h| {
            let b = h.place(BOX);
            let gem = h.put(b, GEM, None);
            h.open(b);
            start_capture();
            pi::handle_action_put_item_in_container(&mut h.w, P, gem.full(), P.full(), 0);
        }),
        ("coins_from_a_monster_corpse", |h| {
            let c = h.monster_corpse();
            let coins = h.put(c, COINS, Some(40));
            h.open(c);
            start_capture();
            pi::handle_action_put_item_in_container(&mut h.w, P, coins.full(), P.full(), 0);
        }),
        ("a_pack_with_a_gem_in_it", |h| {
            let b = h.place(BOX);
            let pack = h.put(b, PACK, None);
            h.put(pack, GEM, None);
            h.open(b);
            start_capture();
            pi::handle_action_put_item_in_container(&mut h.w, P, pack.full(), P.full(), 0);
        }),
        ("a_second_unique_ring", |h| {
            h.give(RING, None);
            let b = h.place(BOX);
            let ring = h.put(b, RING, None);
            h.open(b);
            start_capture();
            pi::handle_action_put_item_in_container(&mut h.w, P, ring.full(), P.full(), 0);
        }),
        ("a_stamped_gem_solved_too_recently", |h| {
            h.stamp();
            let c = h.monster_corpse();
            let gem = h.put(c, STAMPED, None);
            h.open(c);
            start_capture();
            pi::handle_action_put_item_in_container(&mut h.w, P, gem.full(), P.full(), 0);
        }),
        ("an_anvil_too_heavy", |h| {
            let b = h.place(BOX);
            let anvil = h.put(b, ANVIL, None);
            h.open(b);
            start_capture();
            pi::handle_action_put_item_in_container(&mut h.w, P, anvil.full(), P.full(), 0);
        }),
        ("a_gem_from_a_box_not_opened", |h| {
            let b = h.place(BOX);
            let gem = h.put(b, GEM, None);
            start_capture();
            pi::handle_action_put_item_in_container(&mut h.w, P, gem.full(), P.full(), 0);
        }),
        ("a_gem_while_busy", |h| {
            let b = h.place(BOX);
            let gem = h.put(b, GEM, None);
            h.open(b);
            pi::start_pickup(&mut h.w, P);
            start_capture();
            pi::handle_action_put_item_in_container(&mut h.w, P, gem.full(), P.full(), 0);
        }),
        ("a_gem_into_a_full_main_pack", |h| {
            h.o_mut(P).set_item_capacity(Some(1));
            h.give(GEM, None);
            let b = h.place(BOX);
            let gem = h.put(b, GEM, None);
            h.open(b);
            start_capture();
            pi::handle_action_put_item_in_container(&mut h.w, P, gem.full(), P.full(), 0);
        }),
        ("coins_merged_from_a_corpse", |h| {
            let mine = h.give(COINS, Some(10));
            let c = h.monster_corpse();
            let coins = h.put(c, COINS, Some(30));
            h.open(c);
            start_capture();
            pi::handle_action_stackable_merge(&mut h.w, P, coins.full(), mine.full(), 30);
        }),
        ("part_of_the_coins_merged_from_a_corpse", |h| {
            let mine = h.give(COINS, Some(90));
            let c = h.monster_corpse();
            let coins = h.put(c, COINS, Some(30));
            h.open(c);
            start_capture();
            pi::handle_action_stackable_merge(&mut h.w, P, coins.full(), mine.full(), 10);
        }),
    ];
    let mut out = String::new();
    for (name, setup) in scenarios {
        let mut h = H::new();
        setup(&mut h);
        h.settle();
        for (i, m) in sent_to_s().iter().enumerate() {
            let _ = writeln!(out, "{name}\t{i}\t{m}");
        }
    }
    out
}

/// The single take and merge send byte for byte what they sent before they were split into the
/// steps Loot All shares. `BLESS_SINGLE_TAKE=1` rewrites the file.
#[test]
fn single_takes_and_merges_send_what_they_sent_before() {
    let got = single_take_transcript();
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/all/inventory/single_take_transcript.txt"
    );
    if std::env::var_os("BLESS_SINGLE_TAKE").is_some() {
        std::fs::write(path, &got).unwrap();
        return;
    }
    let want = std::fs::read_to_string(path).unwrap();
    for (n, (g, w)) in got.lines().zip(want.lines()).enumerate() {
        assert_eq!(g, w, "line {n} differs");
    }
    assert_eq!(got.lines().count(), want.lines().count());
}

// ------------------------------------------------------------------ Loot All

/// What a Loot All of `items` (all when empty) from `c` sent the session S: its answer, if any,
/// and the kind of each message (the game-event type inside a `0xF7B0`, else the opcode).
fn loot(h: &mut H, c: ObjectGuid, items: &[ObjectGuid]) -> (Option<LootAllResult>, Vec<u32>) {
    let request = LootAll {
        request_id: 42,
        container: c.full(),
        flags: 0,
        items: items.iter().map(|g| g.full()).collect(),
    };
    let blob = dereth_protocol::write_blob(&request).unwrap();
    start_capture();
    handle_client_message(&mut h.w, ClientMessage::new(blob).expect("opcode"), S);
    run_inbound_message_queue(&mut h.w);
    h.settle();
    let sent: Vec<Vec<u8>> = take_sent()
        .into_iter()
        .filter(|(s, _, _)| *s == S)
        .map(|(_, _, b)| b)
        .collect();
    let word = |b: &[u8], i: usize| u32::from_le_bytes(b[i..i + 4].try_into().unwrap());
    let mut answers: Vec<LootAllResult> = sent
        .iter()
        .filter(|b| word(b, 0) == 0x5950_0000 && sub_opcode(&b[4..]) == Some(0x000C))
        .map(|b| dereth_protocol::read_body::<LootAllResult>(&b[4..]).unwrap())
        .collect();
    assert!(answers.len() <= 1, "one answer at most: {answers:?}");
    let result = answers.pop();
    if let Some(r) = &result {
        assert_eq!((r.request_id, r.container), (42, c.full()));
    }
    let kinds = sent
        .iter()
        .map(|b| {
            if word(b, 0) == 0xF7B0 {
                word(b, 12)
            } else {
                word(b, 0)
            }
        })
        .collect();
    (result, kinds)
}

fn count(kinds: &[u32], kind: u32) -> usize {
    kinds.iter().filter(|&&k| k == kind).count()
}

fn taken(item: ObjectGuid, into: ObjectGuid, amount: u32) -> LootTaken {
    LootTaken {
        item: item.full(),
        into: into.full(),
        amount,
    }
}

const MOTION: u32 = 0xF74C;
const SOUND: u32 = 0xF750;
const INSTANCE_ID: u32 = 0x02DA;
const CONTAIN_ID: u32 = 0x0022;
const VIEW_CONTENTS: u32 = 0x0196;
const SET_STACK_SIZE: u32 = 0x0197;
const REMOVE_OBJECT: u32 = 0x0024;
const ENCUMBRANCE: u32 = 0x02CD;

fn error(e: WeenieError) -> u32 {
    u32::try_from(e.0).unwrap()
}

/// A corpse of loose items, a stack and a pack: one walk, one pickup and one return to stance;
/// the stack joins the player's own, loose items go before the pack, and each move sends what
/// a single take sends.
#[test]
fn loot_all_takes_a_corpse_of_mixed_items_and_stacks_in_one_pickup() {
    let mut h = H::new();
    h.in_world(true);
    let mine = h.give(COINS, Some(10));
    let c = h.monster_corpse();
    let pack = h.put(c, PACK, None);
    let inner = h.put(pack, GEM, None);
    let coins = h.put(c, COINS, Some(30));
    let gem = h.put(c, GEM, None);
    h.open(c);

    let (result, kinds) = loot(&mut h, c, &[]);
    let r = result.expect("an answer");
    assert_eq!(r.end, LootAllEnd::DONE);
    assert_eq!(r.refused, []);
    assert_eq!(
        r.taken,
        [taken(gem, P, 1), taken(coins, mine, 30), taken(pack, P, 1)],
        "loose items first, the stack merged, then the pack"
    );
    assert!(container::inventory_values(&h.w, c).is_empty());
    assert!(h.holds(gem) && h.holds(pack) && h.holds(inner));
    assert_eq!(h.stack(mine), Some(40));
    assert!(h.w.objects.get(coins).is_none(), "the merged stack is gone");

    assert_eq!(
        count(&kinds, MOTION),
        2,
        "one pickup and one return to stance"
    );
    assert_eq!(count(&kinds, SOUND), 1, "one pickup sound");
    assert_eq!(
        count(&kinds, INSTANCE_ID),
        2,
        "the gem's and the pack's container"
    );
    assert_eq!(count(&kinds, CONTAIN_ID), 2);
    assert_eq!(
        (count(&kinds, REMOVE_OBJECT), count(&kinds, SET_STACK_SIZE)),
        (1, 1)
    );
    assert_eq!(count(&kinds, VIEW_CONTENTS), 1, "the pack's contents");
    assert!(
        count(&kinds, ENCUMBRANCE) >= 3,
        "the burden after each move"
    );
    assert_eq!(h.o(P).encumbrance_val(), Some(5 + 10 + 5));
}

/// Only the listed items are taken, and a stack bigger than the room left in the player's stack
/// fills it and takes a slot with the rest.
#[test]
fn loot_all_takes_only_the_listed_items_and_splits_a_stack_over_the_room_left() {
    let mut h = H::new();
    h.in_world(true);
    let mine = h.give(COINS, Some(90));
    let b = h.place(BOX);
    let coins = h.put(b, COINS, Some(30));
    let gem = h.put(b, GEM, None);
    h.open(b);

    let (result, _) = loot(&mut h, b, &[coins]);
    let r = result.expect("an answer");
    assert_eq!(r.end, LootAllEnd::DONE);
    assert_eq!(r.taken, [taken(coins, mine, 10), taken(coins, P, 20)]);
    assert_eq!((h.stack(mine), h.stack(coins)), (Some(100), Some(20)));
    assert!(h.holds(coins));
    assert!(!h.holds(gem), "not listed");
}

/// A unique item the player already has is left with the unique error; of two in the corpse
/// only the first is taken, as the count includes it.
#[test]
fn a_unique_item_the_player_already_has_is_refused() {
    let mut h = H::new();
    h.in_world(true);
    h.give(RING, None);
    let c = h.monster_corpse();
    let ring = h.put(c, RING, None);
    let gem = h.put(c, GEM, None);
    h.open(c);
    let (result, _) = loot(&mut h, c, &[]);
    let r = result.expect("an answer");
    assert_eq!(r.taken, [taken(gem, P, 1)]);
    assert_eq!(
        r.refused,
        [LootRefused {
            item: ring.full(),
            weenie_error: error(WeenieError::TooManyUniqueItems),
            text: String::new(),
        }]
    );
    assert_eq!(r.end, LootAllEnd::DONE);

    let mut h = H::new();
    h.in_world(true);
    let c = h.monster_corpse();
    let first = h.put(c, RING, None);
    let second = h.put(c, RING, None);
    h.open(c);
    let (result, _) = loot(&mut h, c, &[]);
    let r = result.expect("an answer");
    assert_eq!(r.taken.len(), 1);
    assert_eq!(r.refused.len(), 1);
    assert!(h.holds(first) != h.holds(second), "one ring of the two");
}

/// A quest item already stamped too recently is left with the quest manager's error and lines;
/// of two unstamped ones the first is taken and stamps the quest, so the second is left.
#[test]
fn a_quest_item_already_stamped_is_refused() {
    let mut h = H::new();
    h.in_world(true);
    h.stamp();
    let c = h.monster_corpse();
    let stamped = h.put(c, STAMPED, None);
    let gem = h.put(c, GEM, None);
    h.open(c);
    let (result, _) = loot(&mut h, c, &[]);
    let r = result.expect("an answer");
    assert_eq!(r.taken, [taken(gem, P, 1)]);
    assert_eq!(r.refused.len(), 1);
    assert_eq!(r.refused[0].item, stamped.full());
    assert_eq!(
        r.refused[0].weenie_error,
        error(WeenieError::YouHaveSolvedThisQuestTooRecently)
    );
    assert!(
        r.refused[0].text.starts_with(
            "You have solved this quest too recently! You may complete this quest again in "
        ),
        "{}",
        r.refused[0].text
    );

    let mut h = H::new();
    h.in_world(true);
    let c = h.monster_corpse();
    h.put(c, STAMPED, None);
    h.put(c, STAMPED, None);
    h.open(c);
    let (result, _) = loot(&mut h, c, &[]);
    let r = result.expect("an answer");
    assert_eq!((r.taken.len(), r.refused.len()), (1, 1));
}

/// With room for two, two of four gems are taken and the rest left with a single take's no-room
/// line; the answer ends with pack full.
#[test]
fn a_full_pack_partway_ends_with_pack_full_after_taking_what_fits() {
    let mut h = H::new();
    h.in_world(true);
    h.o_mut(P).set_item_capacity(Some(2));
    let c = h.monster_corpse();
    let gems: Vec<ObjectGuid> = (0..4).map(|_| h.put(c, GEM, None)).collect();
    h.open(c);
    let (result, _) = loot(&mut h, c, &[]);
    let r = result.expect("an answer");
    assert_eq!(r.end, LootAllEnd::PACK_FULL);
    assert_eq!(r.taken.len(), 2);
    assert_eq!(r.refused.len(), 2);
    for f in &r.refused {
        assert_eq!(f.text, "Unable to put Gem into container");
    }
    assert_eq!(gems.iter().filter(|&&g| h.holds(g)).count(), 2);
}

/// The main pack fills first, then the side packs.
#[test]
fn the_main_pack_fills_then_the_side_packs() {
    let mut h = H::new();
    h.in_world(true);
    h.o_mut(P).set_item_capacity(Some(1));
    let side = h.give(PACK, None);
    let b = h.place(BOX);
    let first = h.put(b, GEM, None);
    let second = h.put(b, GEM, None);
    h.open(b);
    let (result, _) = loot(&mut h, b, &[]);
    let r = result.expect("an answer");
    assert_eq!(r.end, LootAllEnd::DONE);
    let order = container::inventory_values(&h.w, b);
    assert!(order.is_empty());
    assert_eq!(r.taken.len(), 2);
    assert_eq!(r.taken[0].into, P.full());
    assert_eq!(r.taken[1].into, side.full());
    assert!(h.holds(first) && h.holds(second));
}

/// An item too heavy is left with the burden line, the rest taken; the answer ends overloaded.
#[test]
fn an_item_too_heavy_ends_overloaded() {
    let mut h = H::new();
    h.in_world(true);
    let b = h.place(BOX);
    let anvil = h.put(b, ANVIL, None);
    let gem = h.put(b, GEM, None);
    h.open(b);
    let (result, _) = loot(&mut h, b, &[]);
    let r = result.expect("an answer");
    assert_eq!(r.end, LootAllEnd::OVERLOADED);
    assert_eq!(r.taken, [taken(gem, P, 1)]);
    assert_eq!(
        r.refused,
        [LootRefused {
            item: anvil.full(),
            weenie_error: 0,
            text: pi::TOO_ENCUMBERED.to_owned(),
        }]
    );
}

/// Someone else's corpse the player may not loot doesn't open, so Loot All takes nothing.
#[test]
fn someone_elses_corpse_without_permission_is_refused() {
    let mut h = H::new();
    h.in_world(true);
    let c = h.place(CORPSE);
    h.o_mut(c).set_victim_id(Some(0x5000_0002));
    h.o_mut(c).set_killer_id(Some(0x8000_0F00));
    h.o_mut(c).set_level(Some(20));
    let gem = h.put(c, GEM, None);
    h.open(c);
    assert!(!h.o(c).is_open(), "the corpse refused to open");
    let (result, kinds) = loot(&mut h, c, &[]);
    assert_eq!(result.expect("an answer").end, LootAllEnd::CLOSED);
    assert_eq!(count(&kinds, MOTION), 0, "no walk and no pickup");
    assert!(!h.holds(gem));
}

/// A container never opened, or opened and closed again, is refused.
#[test]
fn a_container_not_open_is_refused() {
    let mut h = H::new();
    h.in_world(true);
    let b = h.place(BOX);
    let gem = h.put(b, GEM, None);
    let (result, _) = loot(&mut h, b, &[]);
    assert_eq!(result.expect("an answer").end, LootAllEnd::CLOSED);

    h.open(b);
    dispatch::close::close(&mut h.w, b, P);
    h.settle();
    let (result, _) = loot(&mut h, b, &[]);
    let r = result.expect("an answer");
    assert_eq!(r.end, LootAllEnd::CLOSED);
    assert!(r.taken.is_empty());
    assert!(!h.holds(gem));
}

/// A busy player takes nothing.
#[test]
fn a_busy_player_is_refused() {
    let mut h = H::new();
    h.in_world(true);
    let b = h.place(BOX);
    let gem = h.put(b, GEM, None);
    h.open(b);
    pi::start_pickup(&mut h.w, P);
    let (result, kinds) = loot(&mut h, b, &[]);
    assert_eq!(result.expect("an answer").end, LootAllEnd::BUSY);
    assert_eq!(count(&kinds, MOTION), 0);
    assert!(!h.holds(gem));
}

/// A client that didn't agree to the extension gets no answer and takes nothing.
#[test]
fn a_client_without_the_extension_cannot_use_it() {
    let mut h = H::new();
    h.in_world(false);
    let b = h.place(BOX);
    let gem = h.put(b, GEM, None);
    h.open(b);
    let (result, kinds) = loot(&mut h, b, &[]);
    assert!(result.is_none());
    assert_eq!(count(&kinds, MOTION), 0, "no walk and no pickup");
    assert_eq!(count(&kinds, CONTAIN_ID), 0);
    assert!(!h.holds(gem));
}

// ------------------------------------------------------------------ the single merge's new checks

/// Not ACE's: a single merge from the world waits for a pickup as a take does, and checks the
/// quest stamp as a take does.
#[test]
fn a_single_merge_now_checks_busy_and_the_quest_stamp() {
    let mut h = H::new();
    let mine = h.give(COINS, Some(10));
    let c = h.monster_corpse();
    let coins = h.put(c, COINS, Some(30));
    h.open(c);
    pi::start_pickup(&mut h.w, P);
    start_capture();
    pi::handle_action_stackable_merge(&mut h.w, P, coins.full(), mine.full(), 30);
    h.settle();
    assert_eq!(h.stack(mine), Some(10), "refused while busy");
    let _ = take_sent();

    let mut h = H::new();
    h.stamp();
    let mine = h.give(STAMPED_COINS, Some(10));
    let c = h.monster_corpse();
    let tokens = h.put(c, STAMPED_COINS, Some(5));
    h.open(c);
    start_capture();
    pi::handle_action_stackable_merge(&mut h.w, P, tokens.full(), mine.full(), 5);
    h.settle();
    assert_eq!(h.stack(mine), Some(10), "solved too recently");
    assert_eq!(h.stack(tokens), Some(5));
    let sent = sent_to_s();
    assert!(
        sent.iter()
            .any(|m| m.starts_with("b0f7") && m[24..32] == *"a0000000"),
        "a save-failed"
    );
}
