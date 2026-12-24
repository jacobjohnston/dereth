//! Divergence: V-weenie-list
//! The status endpoint's weenie list: `/weenies` is not served unless `server.publish_weenies` is
//! on, and when it is, the document lists every weenie in class id order with its kinds, level,
//! icon and escaped name.
//! Fixture: a small in-memory world of a creature, an item and a weenie with no name.

use std::sync::Arc;

use empyrean_content::models::world::Weenie;
use empyrean_content::MemContent;
use empyrean_entity::enums::{PropertyDataId, PropertyInt, PropertyString, WeenieType};
use empyrean_server::status_endpoint::{respond, respond_with_lists, StatusSnapshot};
use empyrean_server::weenie_list::{self, WeenieList};

fn world() -> MemContent {
    MemContent::new()
        .weenie(
            Weenie::new(35, "drudgeskulker", WeenieType::Creature)
                .with_string(PropertyString::Name, "Drudge Skulker")
                .with_int(PropertyInt::ItemType, 16)
                .with_int(PropertyInt::CreatureType, 3)
                .with_int(PropertyInt::Level, 5)
                .with_did(PropertyDataId::Icon, 0x0600_1036),
        )
        .weenie(
            Weenie::new(7, "swordlong", WeenieType::MeleeWeapon)
                .with_string(PropertyString::Name, "Long\tSword \\ Fine")
                .with_int(PropertyInt::ItemType, 1)
                .with_did(PropertyDataId::Icon, 0x0600_1F5E),
        )
        .weenie(Weenie::new(1000, "nameless", WeenieType::Generic))
}

const EXPECTED: &str = "dereth-weenie-list\t1\n\
world\tTest World\n\
weenie\t7\tswordlong\t6\t1\t-\t-\t0x06001F5E\tLong Sword \\\\ Fine\n\
weenie\t35\tdrudgeskulker\t10\t16\t3\t5\t0x06001036\tDrudge Skulker\n\
weenie\t1000\tnameless\t1\t-\t-\t-\t-\tnameless\n";

fn snapshot() -> Option<StatusSnapshot> {
    None
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8(bytes.to_vec()).expect("utf-8 response")
}

#[test]
fn the_weenie_list_names_every_weenie_in_class_id_order_with_its_kinds_level_and_icon() {
    assert_eq!(weenie_list::document("Test\tWorld", &world()), EXPECTED);
}

#[test]
fn weenies_are_not_served_unless_publishing_is_on() {
    assert!(
        !empyrean_common::master_configuration::MasterConfiguration::default()
            .server
            .publish_weenies,
        "off by default"
    );
    let off = text(&respond("GET /weenies HTTP/1.1", snapshot));
    assert!(off.starts_with("HTTP/1.0 404 Not Found\r\n"), "{off}");
    let config = empyrean_common::toml_config::from_toml_str("[server]\npublish_weenies = true\n")
        .unwrap()
        .config;
    assert!(
        config.server.publish_weenies,
        "the key is server.publish_weenies"
    );
}

#[test]
fn published_weenies_are_served_as_tab_separated_values_once_built() {
    let (release, gate) = std::sync::mpsc::channel::<()>();
    let list = WeenieList::building(move || {
        let _ = gate.recv_timeout(std::time::Duration::from_secs(5));
        weenie_list::document("Test\tWorld", &world())
    });
    let r = text(&respond_with_lists(
        "GET /weenies HTTP/1.1",
        snapshot,
        None,
        Some(&list),
    ));
    assert!(r.starts_with("HTTP/1.0 503 "), "not ready yet: {r}");
    release.send(()).unwrap();
    assert_eq!(list.document(), EXPECTED);
    let r = text(&respond_with_lists(
        "GET /weenies HTTP/1.1",
        snapshot,
        None,
        Some(&list),
    ));
    assert!(r.starts_with("HTTP/1.0 200 OK\r\n"), "{r}");
    assert!(
        r.contains("Content-Type: text/tab-separated-values; charset=utf-8\r\n"),
        "{r}"
    );
    assert!(r.ends_with(&format!("\r\n\r\n{EXPECTED}")), "{r}");
    let portals = text(&respond_with_lists(
        "GET /portals HTTP/1.1",
        snapshot,
        None,
        Some(&list),
    ));
    assert!(
        portals.starts_with("HTTP/1.0 404 "),
        "the portals are apart: {portals}"
    );
    let built = WeenieList::new("Test\tWorld", Arc::new(world()));
    assert_eq!(built.document(), EXPECTED);
}

/// Not a claim: an instrument that builds the list from a real `world.pack` and writes it out.
/// `EMPYREAN_WEENIE_PACK` names the pack, `EMPYREAN_WEENIE_OUT` the file the list goes to.
#[test]
#[ignore = "an instrument: set EMPYREAN_WEENIE_PACK and EMPYREAN_WEENIE_OUT"]
fn write_the_weenie_list_of_a_real_pack() {
    let (Some(pack), Some(out)) = (
        std::env::var_os("EMPYREAN_WEENIE_PACK"),
        std::env::var_os("EMPYREAN_WEENIE_OUT"),
    ) else {
        return;
    };
    let content = empyrean_content::PackContent::open(std::path::Path::new(&pack)).expect("pack");
    let started = std::time::Instant::now();
    let document = weenie_list::document("Real", &content);
    println!("{} lines in {:?}", document.lines().count(), started.elapsed());
    std::fs::write(out, document).expect("written");
}
