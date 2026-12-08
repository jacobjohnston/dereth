//! Behaviour: none (the builder's reading of a world database into its map marks).
//! Fixture: a small world around Holtburg, a dungeon, a meeting hall, two spawn regions and a camp.

use super::*;
use crate::content::{id, spawn_where, Spawn, Spot, Weenie, WorldContent};

const HOLTBURG: u32 = 0xA9B4_0000;
const DUNGEON: u32 = 0x01AC_0000;
const HALL: u32 = 0x01AD_0000;
const ARWIC: Spot = Spot::at(0xC6A9_0000, [30.0, 100.0, 12.5]);

fn named(wcid: u32, kind: u32, name: &str) -> Weenie {
    Weenie::new(wcid, &format!("w{wcid}"), kind).with_string(id::string::NAME, name)
}

fn spawning(w: Weenie, wcid: u32) -> Weenie {
    w.with_spawn(Spawn {
        wcid,
        probability: 1.0,
        init_create: 1,
        max_create: 1,
        when_create: 2,
        where_create: spawn_where::ON_TOP,
        at: Spot::at(0, [0.0; 3]),
    })
}

fn world() -> WorldContent {
    let creature = id::kind::CREATURE;
    let mut c = WorldContent::new()
        .with_weenie(named(1, id::kind::VENDOR, "Jonathan the Grocer"))
        .with_weenie(named(2, id::kind::LIFESTONE, "Life Stone"))
        .with_weenie(named(3, creature, "Drudge Skulker").with_int(id::int::LEVEL, 10))
        .with_weenie(
            named(4, id::kind::PORTAL, "Drudge Hideout")
                .with_int(id::int::MIN_LEVEL, 5)
                .with_position(
                    id::position::DESTINATION,
                    Spot::at(DUNGEON | 0x118, [60.0, -50.0, 0.0]),
                ),
        )
        .with_weenie(
            named(5, id::kind::PORTAL, "Arwic Portal")
                .with_position(id::position::DESTINATION, ARWIC),
        )
        .with_weenie(
            named(6, id::kind::PORTAL, "Holtburg Meeting Hall Portal").with_position(
                id::position::DESTINATION,
                Spot::at(HALL | 0x100, [10.0, 10.0, 0.0]),
            ),
        )
        .with_weenie(
            named(7, creature, "Ilsin the Collector")
                .with_bool(id::bool::ATTACKABLE, false)
                .with_emote(id::emote::REFUSE),
        )
        .with_weenie(
            named(8, creature, "Town Crier")
                .with_bool(id::bool::ATTACKABLE, false)
                .with_emote(7),
        )
        .with_weenie(named(9, creature, "Mana Barrier").with_bool(id::bool::ATTACKABLE, false))
        .with_weenie(named(10, id::kind::SLUMLORD, "Cottage").with_int(id::int::HOUSE_TYPE, 1))
        .with_weenie(named(11, creature, "Mosswart").with_int(id::int::LEVEL, 5))
        .with_weenie(spawning(
            Weenie::new(12, "mosswartgen", id::kind::GENERIC),
            11,
        ))
        // A spawner of spawners.
        .with_weenie(spawning(
            named(13, id::kind::GENERIC, "Low Swamp Mix Generator"),
            12,
        ))
        .with_weenie(named(14, creature, "Mud Golem").with_int(id::int::LEVEL, 30))
        .with_weenie(spawning(Weenie::new(15, "golemgen", id::kind::GENERIC), 14));
    let mut guid = 0x7000_0000;
    let mut place = |c: WorldContent, wcid: u32, cell: u32, x: f32, y: f32| {
        guid += 1;
        c.with_placement(guid, wcid, Spot::at(cell, [x, y, 0.0]), &[])
    };
    // Holtburg: three vendors and a lifestone outdoors, one vendor in a building's room.
    for (x, y) in [(14.0, 55.0), (20.0, 60.0), (24.0, 50.0)] {
        c = place(c, 1, HOLTBURG | 0x03, x, y);
    }
    c = place(c, 1, HOLTBURG | 0x105, 30.0, 70.0);
    c = place(c, 2, HOLTBURG | 0x03, 16.0, 58.0);
    c = place(c, 4, HOLTBURG | 0x03, 40.0, 40.0);
    c = place(c, 5, HOLTBURG | 0x03, 42.0, 40.0);
    c = place(c, 6, HOLTBURG | 0x03, 44.0, 40.0);
    c = place(c, 7, HOLTBURG | 0x03, 50.0, 50.0);
    c = place(c, 8, HOLTBURG | 0x03, 52.0, 50.0);
    c = place(c, 9, HOLTBURG | 0x03, 54.0, 50.0);
    c = place(c, 10, HOLTBURG | 0x11, 100.0, 100.0);
    // The dungeon: a lifestone, a vendor and a drudge, none of them marked.
    c = place(c, 2, DUNGEON | 0x118, 60.0, -50.0);
    c = place(c, 1, DUNGEON | 0x119, 70.0, -50.0);
    c = place(c, 3, DUNGEON | 0x11A, 80.0, -50.0);
    // A golem camp placed outdoors.
    c = place(c, 15, 0x5050_0001, 10.0, 10.0);
    // Three landblocks of a swamp region, and one too few to mark.
    c.with_encounter(0x1010, 13)
        .with_encounter(0x1011, 13)
        .with_encounter(0x1111, 13)
        .with_encounter(0x2020, 12)
}

/// The building's rooms are seen from outside; the dungeon's and the hall's are not.
fn rooms(cell: u32) -> Option<bool> {
    match cell >> 16 {
        0xA9B4 => Some(true),
        0x01AC | 0x01AD => Some(false),
        _ => None,
    }
}

fn marks_of(world: &WorldContent, rooms: Option<&dyn Fn(u32) -> Option<bool>>) -> Vec<Mark> {
    marks(world, &WorldPlaces::of(world), rooms)
}

fn of(all: &[Mark], kind: MarkKind) -> Vec<&Mark> {
    all.iter().filter(|m| m.kind == kind).collect()
}

fn names(all: &[Mark], kind: MarkKind) -> Vec<&str> {
    of(all, kind).iter().map(|m| m.name.as_str()).collect()
}

const HIDEOUT: &str =
    "For levels 5 and up.\nHolds a lifestone and a vendor.\nDrudge Skulker spawns here at level 10.";

#[test]
fn what_stands_on_the_land_is_marked_and_a_dungeon_is_summed_up_at_its_entrance() {
    let all = marks_of(&world(), Some(&rooms));
    assert_eq!(
        names(&all, MarkKind::Vendor).len(),
        4,
        "Holtburg's four, the one in a building's room among them, none in the dungeon"
    );
    assert_eq!(
        names(&all, MarkKind::Lifestone),
        ["Life Stone"],
        "the dungeon's is not marked"
    );
    assert_eq!(names(&all, MarkKind::Collector), ["Ilsin the Collector"]);
    assert_eq!(
        names(&all, MarkKind::Npc),
        ["Town Crier"],
        "a creature with nothing to say is no NPC"
    );
    assert_eq!(names(&all, MarkKind::Cottage), ["Cottage"]);
    assert_eq!(
        names(&all, MarkKind::MeetingHall),
        ["Holtburg Meeting Hall Portal"]
    );

    let dungeon = of(&all, MarkKind::Dungeon);
    assert_eq!(dungeon.len(), 1);
    assert_eq!(dungeon[0].name, "Drudge Hideout");
    assert_eq!(dungeon[0].detail.as_deref(), Some(HIDEOUT));

    let portal = of(&all, MarkKind::Portal);
    assert_eq!(portal.len(), 1);
    assert_eq!(portal[0].detail.as_deref(), Some("Leads to 33.7N 56.6E."));
    let drop = of(&all, MarkKind::Drop);
    assert_eq!(drop.len(), 1);
    assert_eq!(drop[0].name, "Arwic Portal");
    assert!(
        (drop[0].ns - 33.67).abs() < 0.011 && (drop[0].ew - 56.57).abs() < 0.011,
        "{drop:?}"
    );
}

#[test]
fn a_regions_landblocks_are_one_spawn_area_and_what_is_placed_outdoors_is_a_camp() {
    let all = marks_of(&world(), Some(&rooms));
    let spawns = of(&all, MarkKind::Spawn);
    assert_eq!(
        spawns.len(),
        1,
        "a lone landblock is not marked: {spawns:?}"
    );
    assert_eq!(spawns[0].name, "Low Swamp");
    assert_eq!(
        spawns[0].detail.as_deref(),
        Some("Mosswart spawns here at level 5.")
    );
    let camps = of(&all, MarkKind::Camp);
    assert_eq!(camps.len(), 1, "{camps:?}");
    assert_eq!(camps[0].name, "Mud Golem");
    assert_eq!(
        camps[0].detail.as_deref(),
        Some("Mud Golem spawns here at level 30.")
    );
}

#[test]
fn without_the_cell_dat_a_room_in_a_landblock_with_land_is_a_buildings() {
    let all = marks_of(&world(), None);
    assert_eq!(of(&all, MarkKind::Vendor).len(), 4);
    assert_eq!(of(&all, MarkKind::Dungeon).len(), 1);
    assert_eq!(of(&all, MarkKind::MeetingHall).len(), 1);
}

#[test]
fn a_portal_a_spawner_makes_on_the_land_is_marked_too() {
    let world = WorldContent::new()
        .with_weenie(
            named(5, id::kind::PORTAL, "Arwic Portal")
                .with_position(id::position::DESTINATION, ARWIC),
        )
        .with_weenie(spawning(Weenie::new(20, "portalgen", id::kind::GENERIC), 5))
        .with_placement(1, 20, Spot::at(HOLTBURG | 0x03, [42.0, 40.0, 0.0]), &[]);
    let all = marks_of(&world, None);
    assert_eq!(names(&all, MarkKind::Portal), ["Arwic Portal"]);
    assert_eq!(names(&all, MarkKind::Drop), ["Arwic Portal"]);
    assert!(
        of(&all, MarkKind::Camp).is_empty(),
        "a portal is no creature"
    );
}

#[test]
fn the_document_lists_the_marks_in_kind_order_each_at_its_spot_out_of_doors() {
    let all = marks_of(&world(), Some(&rooms));
    let text = document("Test\tWorld", &all);
    assert!(text.starts_with("dereth-marks-store\t1\nworld\tTest World\n"));
    let lines: Vec<Vec<&str>> = text
        .lines()
        .skip(2)
        .map(|l| l.split('\t').collect())
        .collect();
    assert_eq!(lines.len(), all.len());
    let kinds: Vec<MarkKind> = lines
        .iter()
        .map(|f| {
            assert_eq!((f.len(), f[0]), (5, "mark"), "{f:?}");
            MarkKind::parse(f[1]).expect("a kind")
        })
        .collect();
    assert!(kinds.windows(2).all(|w| w[0] <= w[1]), "{kinds:?}");
    let hideout = lines
        .iter()
        .find(|f| f[1] == "dungeon")
        .expect("the dungeon");
    assert_eq!(hideout[4], HIDEOUT.replace('\n', "\\n"));
    for (m, f) in all.iter().zip(&lines) {
        assert_eq!(f[2], m.name);
        let at = m.at();
        assert_eq!(f[3], position(&at));
        assert!(!at.indoors() && at.origin[2] == 0.0, "{}", m.name);
        let (ns, ew) = coords(&at);
        assert!(
            (ns - m.ns).abs() < 0.001 && (ew - m.ew).abs() < 0.001,
            "{}: {ns} {ew} for {} {}",
            m.name,
            m.ns,
            m.ew
        );
    }
    assert_eq!(
        lines.iter().find(|f| f[1] == "camp").expect("the camp")[4],
        "Mud Golem spawns here at level 30."
    );
    assert!(lines.iter().any(|f| f[1] == "lifestone" && f[4] == "-"));
}

#[test]
fn a_spot_is_written_as_the_land_cell_it_falls_in() {
    assert_eq!(
        position(&spot((42.28, 33.31))),
        "0xA9B40003 14.400 55.200 0.000",
        "Holtburg"
    );
    assert_eq!(
        position(&spot((-101.95, -101.95))),
        "0x00000001 0.000 0.000 0.000"
    );
}
