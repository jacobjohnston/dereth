//! Divergence: V-telepoi-towns
//! A world database with no `points_of_interest` row for a name finds the town of that name its
//! portals lead to, at the portal of the lowest class id that leads there.
//! Fixture: synthetic placed portals and vendors, as the 16PY dump has them with an empty POI
//! table.

use empyrean_content::models::world::{LandblockInstance, PointsOfInterest, Weenie};
use empyrean_content::{MemContent, WorldDatabase};
use empyrean_entity::enums::{PositionType, PropertyString, WeenieType};

const HOLTBURG: u32 = 0xA9B4_0019;
const GLENDEN: u32 = 0xA0A4_0025;

fn portal(class_id: u32, name: &str, weenie_type: WeenieType, to: Option<u32>) -> Weenie {
    let w = Weenie::new(class_id, "portal", weenie_type).with_string(PropertyString::Name, name);
    match to {
        Some(cell) => w.with_position(
            PositionType::Destination,
            cell,
            [84.0, 7.1, 94.0],
            [1.0, 0.0, 0.0, 0.0],
        ),
        None => w,
    }
}

/// Portals to Holtburg, whose drop point has three vendors round it, and to Glenden Wood, whose
/// has none; a portal with no destination and a portal-named thing that is no portal.
fn era_without_points_of_interest() -> MemContent {
    let mut c = MemContent::new()
        .weenie(portal(
            8989,
            "Portal to Holtburg",
            WeenieType::Portal,
            Some(HOLTBURG),
        ))
        .weenie(portal(
            1020,
            "Portal to Holtburg",
            WeenieType::Portal,
            Some(HOLTBURG),
        ))
        .weenie(portal(
            1025,
            "Portal to Glenden Wood",
            WeenieType::Portal,
            Some(GLENDEN),
        ))
        .weenie(portal(1013, "Portal to Arwic", WeenieType::Portal, None))
        .weenie(portal(
            1030,
            "Portal to Yaraq",
            WeenieType::Generic,
            Some(HOLTBURG),
        ))
        .weenie(
            Weenie::new(1100, "shopkeep", WeenieType::Vendor)
                .with_string(PropertyString::Name, "Shopkeep"),
        );
    for (guid, wcid, cell) in [
        (0x7C6A_9001, 8989, 0xC6A9_0021),
        (0x77D6_4001, 1020, 0x7D64_0001),
        (0x77D6_4002, 1025, 0x7D64_0002),
        (0x77D6_4003, 1013, 0x7D64_0003),
        (0x77D6_4004, 1030, 0x7D64_0004),
        (0x7A9B_4001, 1100, 0xA9B4_0019),
        (0x7A9B_4002, 1100, 0xA9B4_0021),
        (0x7A9B_4003, 1100, 0xA9B4_0011),
    ] {
        c = c.landblock_instance(LandblockInstance::new(guid, wcid, cell, [20.0, 20.0, 0.0]));
    }
    c
}

#[test]
fn a_town_with_no_point_of_interest_row_is_found_by_the_lowest_portal_leading_there() {
    let db = era_without_points_of_interest();
    let poi = db.get_cached_point_of_interest("holtburg").unwrap();
    assert_eq!((poi.name.as_str(), poi.weenie_class_id), ("Holtburg", 1020));
    assert!(
        db.get_cached_point_of_interest("Glenden Wood").is_none(),
        "a drop point with no vendors round it is no town"
    );
    assert!(
        db.get_cached_point_of_interest("Arwic").is_none(),
        "a portal with no destination leads nowhere"
    );
    assert!(
        db.get_cached_point_of_interest("Yaraq").is_none(),
        "only a portal weenie counts"
    );
    assert!(db.get_cached_point_of_interest("Nowhere").is_none());
}

#[test]
fn the_list_holds_the_towns_the_portals_lead_to() {
    let db = era_without_points_of_interest();
    db.cache_all_points_of_interest();
    let names: Vec<String> = db
        .get_points_of_interest_cache()
        .into_iter()
        .filter(|(_, v)| v.is_some())
        .map(|(k, _)| k)
        .collect();
    assert_eq!(names, ["holtburg"]);
}

#[test]
fn a_point_of_interest_row_wins_over_the_town() {
    let db = era_without_points_of_interest().point_of_interest(PointsOfInterest {
        id: 72,
        name: "Holtburg".into(),
        weenie_class_id: 8989,
        ..PointsOfInterest::default()
    });
    assert_eq!(
        db.get_cached_point_of_interest("Holtburg")
            .unwrap()
            .weenie_class_id,
        8989
    );
    db.cache_all_points_of_interest();
    assert_eq!(db.get_points_of_interest_cache_count(), 1);
    assert_eq!(
        db.get_cached_point_of_interest("holtburg")
            .unwrap()
            .weenie_class_id,
        8989
    );
}
