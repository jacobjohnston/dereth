//! Divergence: V-map-marks
//! The world's map marks, read from the server's own content: its creatures' emotes tell a
//! collector, its encounters make spawn areas, and a dungeon is summed up at its entrance; `/marks`
//! serves them, and `/places?version=2` still serves the places followed by the marks' lines,
//! with the towns and landmarks as marks first for the old reader.
//! Fixture: a small in-memory world around Holtburg, a dungeon and a swamp region; for the towns,
//! Holtburg's vendors and a portal to it, and Arwic named as a point of interest.

use std::sync::Arc;

use empyrean_content::models::world::{
    Encounter, LandblockInstance, PointsOfInterest, Weenie, WeeniePropertiesEmote,
    WeeniePropertiesGenerator,
};
use empyrean_content::MemContent;
use empyrean_entity::enums::{
    EmoteCategory, PositionType, PropertyBool, PropertyInt, PropertyString, WeenieType,
};
use empyrean_server::portal_table::{self, PortalTable};
use empyrean_server::status_endpoint::{respond_with_portals, StatusSnapshot};

const NORTH: [f32; 4] = [1.0, 0.0, 0.0, 0.0];
const HOLTBURG: u32 = 0xA9B4_0000;
const DUNGEON: u32 = 0x01AC_0000;

fn named(id: u32, class: &str, t: WeenieType, name: &str) -> Weenie {
    Weenie::new(id, class, t).with_string(PropertyString::Name, name)
}

fn world() -> MemContent {
    let mut collector = named(1, "collector", WeenieType::Creature, "Ilsin the Collector")
        .with_bool(PropertyBool::Attackable, false);
    collector
        .weenie_properties_emote
        .push(WeeniePropertiesEmote {
            category: u32::try_from(EmoteCategory::Refuse.0).expect("a category"),
            probability: 1.0,
            ..Default::default()
        });
    let mut region = named(4, "regiongen", WeenieType::Generic, "Low Swamp Generator");
    region
        .weenie_properties_generator
        .push(WeeniePropertiesGenerator {
            weenie_class_id: 3,
            probability: 1.0,
            max_create: 1,
            ..Default::default()
        });
    let encounter = |landblock: i32| Encounter {
        landblock,
        weenie_class_id: 4,
        cell_x: 2,
        cell_y: 3,
        ..Default::default()
    };
    MemContent::new()
        .weenie(collector)
        .weenie(
            named(2, "portaldungeon", WeenieType::Portal, "Drudge Hideout").with_position(
                PositionType::Destination,
                DUNGEON | 0x118,
                [60.0, -50.0, 0.0],
                NORTH,
            ),
        )
        .weenie(
            named(3, "drudge", WeenieType::Creature, "Drudge Skulker")
                .with_int(PropertyInt::Level, 10),
        )
        .weenie(region)
        .landblock_instance(LandblockInstance::new(
            0x7000_0001,
            1,
            HOLTBURG | 0x03,
            [50.0, 50.0, 0.0],
        ))
        .landblock_instance(LandblockInstance::new(
            0x7000_0002,
            2,
            HOLTBURG | 0x03,
            [40.0, 40.0, 0.0],
        ))
        .landblock_instance(LandblockInstance::new(
            0x7000_0003,
            3,
            DUNGEON | 0x11A,
            [80.0, -50.0, 0.0],
        ))
        .encounter(encounter(0x1010))
        .encounter(encounter(0x1011))
        .encounter(encounter(0x1111))
}

fn marks(text: &str) -> Vec<Vec<&str>> {
    text.lines()
        .filter(|l| l.starts_with("mark\t"))
        .map(|l| l.split('\t').collect())
        .collect()
}

#[test]
fn the_servers_content_gives_the_marks_its_emotes_and_encounters() {
    let text = portal_table::marks_document("Test World", &world(), None);
    assert!(text.starts_with("dereth-marks-store\t1\nworld\tTest World\n"));
    let lines = marks(&text);
    let kinds: Vec<(&str, &str)> = lines.iter().map(|f| (f[1], f[2])).collect();
    assert_eq!(
        kinds,
        [
            ("dungeon", "Drudge Hideout"),
            ("collector", "Ilsin the Collector"),
            ("spawn", "Low Swamp"),
        ]
    );
    assert_eq!(lines[0][4], "Drudge Skulker spawns here at level 10.");
    assert_eq!(
        lines[1][3], "0xA9B40013 50.400 50.400 0.000",
        "to a hundredth"
    );
    assert_eq!(lines[2][4], "Drudge Skulker spawns here at level 10.");
}

fn snapshot() -> Option<StatusSnapshot> {
    None
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8(bytes.to_vec()).expect("utf-8 response")
}

#[test]
fn marks_are_served_alone_and_after_the_places_to_a_client_asking_for_version_2() {
    let table = PortalTable::new("Test World", Arc::new(world()));
    let (places, marks_text) = (table.places().to_owned(), table.marks().to_owned());
    let with_marks = table.places_with_marks_ready().expect("built").to_owned();
    assert!(places.starts_with("dereth-places-store\t1\n") && !places.contains("\nmark\t"));
    assert_eq!(
        with_marks,
        format!(
            "dereth-places-store\t2\n{}{}",
            places
                .strip_prefix("dereth-places-store\t1\n")
                .expect("the places' header"),
            marks_text
                .strip_prefix("dereth-marks-store\t1\nworld\tTest World\n")
                .expect("the marks' header")
        ),
        "version 2 is the places with the marks' lines after them"
    );
    for (request, body) in [
        ("GET /marks HTTP/1.1", &marks_text),
        ("GET /places HTTP/1.1", &places),
        ("GET /places?version=1 HTTP/1.1", &places),
        ("GET /places?version=2 HTTP/1.1", &with_marks),
        ("GET /places?x=1&version=2 HTTP/1.1", &with_marks),
    ] {
        let r = text(&respond_with_portals(request, snapshot, Some(&table)));
        assert!(r.starts_with("HTTP/1.0 200 OK\r\n"), "{request}: {r}");
        assert!(
            r.contains("Content-Type: text/tab-separated-values"),
            "{request}"
        );
        assert!(r.ends_with(&format!("\r\n\r\n{body}")), "{request}");
    }
    for request in ["GET /marks HTTP/1.1", "GET /places?version=2 HTTP/1.1"] {
        let off = text(&respond_with_portals(request, snapshot, None));
        assert!(off.starts_with("HTTP/1.0 404 "), "{request}: {off}");
    }
}

#[test]
fn the_real_worlds_marks_hold_its_houses_dungeons_collectors_and_spawn_areas() {
    if !cfg!(feature = "real-content") {
        return;
    }
    let path = empyrean_common::test_paths::world_pack();
    let content = empyrean_content::PackContent::open(&path).unwrap_or_else(|e| {
        panic!(
            "the real-content tier needs world.pack at {} (EMPYREAN_TEST_WORLD_PACK): {e}",
            path.display()
        )
    });
    let started = std::time::Instant::now();
    let text = portal_table::marks_document("Dereth", &content, None);
    eprintln!("the marks took {:?}", started.elapsed());
    let mut kinds = std::collections::BTreeMap::<&str, usize>::new();
    for f in marks(&text) {
        *kinds.entry(f[1]).or_default() += 1;
    }
    eprintln!("{kinds:?}, {} bytes", text.len());
    let count = |kind: &str| kinds.get(kind).copied().unwrap_or(0);
    assert!(count("cottage") > 1000 && count("villa") > 100 && count("mansion") > 10);
    assert!(count("dungeon") > 300 && count("drop") > 50 && count("meeting_hall") > 10);
    assert!(count("collector") > 50 && count("npc") > 100 && count("vendor") > 500);
    assert!(count("spawn") > 20 && count("camp") > 50 && count("bindstone") > 0);
    assert!(
        marks(&text)
            .iter()
            .any(|f| f[1] == "dungeon" && f[4].contains("spawn")),
        "a dungeon's entrance says what spawns in it"
    );
    let legacy = portal_table::Published::of("Dereth", &content, None).places_with_marks;
    let towns: Vec<&str> = marks(&legacy)
        .iter()
        .filter(|f| f[1] == "town")
        .map(|f| f[2])
        .collect();
    eprintln!("{} towns for the old reader", towns.len());
    assert!(towns.contains(&"Holtburg") && towns.len() > 20, "{towns:?}");
}

/// [`world`] with a town, Holtburg (three vendors where a portal to it leads), and a landmark,
/// Arwic (a point of interest with no vendors at its drop point).
fn world_with_towns() -> MemContent {
    let mut c = world()
        .weenie(named(
            10,
            "vendor",
            WeenieType::Vendor,
            "Jonathan the Grocer",
        ))
        .weenie(
            named(
                11,
                "portalholtburg",
                WeenieType::Portal,
                "Portal to Holtburg",
            )
            .with_position(
                PositionType::Destination,
                HOLTBURG | 0x21,
                [84.0, 7.5, 94.0],
                NORTH,
            ),
        )
        .weenie(
            named(12, "portalarwic", WeenieType::Portal, "Arwic Portal").with_position(
                PositionType::Destination,
                0xC6A9_0000,
                [30.0, 100.0, 12.5],
                NORTH,
            ),
        )
        .landblock_instance(LandblockInstance::new(
            0x7000_0010,
            11,
            0x7D64_0001,
            [10.0, 10.0, 0.0],
        ))
        .point_of_interest(PointsOfInterest {
            name: "Arwic".to_owned(),
            weenie_class_id: 12,
            ..Default::default()
        });
    for (i, x) in [80.0, 86.0, 90.0].into_iter().enumerate() {
        c = c.landblock_instance(LandblockInstance::new(
            0x7000_0020 + u32::try_from(i).expect("a few"),
            10,
            HOLTBURG | 0x21,
            [x, 10.0, 94.0],
        ));
    }
    c
}

#[test]
fn version_2_gives_the_old_reader_towns_and_landmarks_as_marks_and_marks_alone_does_not() {
    let table = PortalTable::new("Test World", Arc::new(world_with_towns()));
    let places = table.places();
    assert!(
        places.contains("\nplace\ttown\tpublished\t-\tHoltburg\t"),
        "{places}"
    );
    assert!(
        places.contains("\nplace\tlandmark\tpublished\t-\tArwic\t"),
        "{places}"
    );
    let with_marks = table.places_with_marks_ready().expect("built");
    let lines = marks(with_marks);
    let kinds: Vec<&str> = lines.iter().map(|f| f[1]).collect();
    assert_eq!(kinds[..2], ["town", "landmark"], "{kinds:?}");
    assert!(kinds[2..].iter().all(|k| *k != "town" && *k != "landmark"));
    assert_eq!(lines[0][2], "Holtburg");
    assert_eq!(lines[1][2], "Arwic");
    assert_eq!((lines[0][4], lines[1][4]), ("-", "-"));
    assert!(
        lines[0][3].starts_with("0xA9B400"),
        "at its drop point: {:?}",
        lines[0]
    );
    assert!(
        lines[1][3].starts_with("0xC6A900"),
        "at its drop point: {:?}",
        lines[1]
    );
    assert!(
        lines[..2].iter().all(|f| f[3].ends_with(" 0.000")),
        "on the land, at height 0"
    );
    assert!(
        with_marks.ends_with(
            table
                .marks()
                .strip_prefix("dereth-marks-store\t1\nworld\tTest World\n")
                .expect("the marks' header")
        ),
        "the other marks follow as /marks has them"
    );
    let alone = marks(table.marks());
    assert!(
        alone.iter().all(|f| f[1] != "town" && f[1] != "landmark"),
        "/marks has none: {alone:?}"
    );
}
