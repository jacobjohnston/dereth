//! Divergence: V-served-art-pack
//! The status endpoint's art pack: `/art-pack` is not served unless `server.art_pack_path` names
//! one, and when it does, the status document names its size and SHA-256 beside the keys it had,
//! `/art-pack` answers the file, a rebuilt file is served anew, and a missing one is named `null`.
//! Fixture: small files in a temporary folder.

use empyrean_common::clock::{ClockSnapshot, VirtualClock};
use empyrean_dat::FakeDats;
use empyrean_server::art_pack::{self, ServedArtPack};
use empyrean_server::status_endpoint::{respond_with_all, StatusSnapshot};
use empyrean_world::World;
use sha2::{Digest, Sha256};

fn snapshot() -> Option<StatusSnapshot> {
    let clock = VirtualClock::default();
    let world = World::new(
        ClockSnapshot::take(&clock, 0.0),
        FakeDats::new().build().expect("empty fake dats"),
    );
    Some(StatusSnapshot::take(&world, "Test", 1))
}

fn body(answer: &[u8]) -> &[u8] {
    let at = answer
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .expect("a head");
    &answer[at + 4..]
}

fn status(pack: Option<&ServedArtPack>) -> serde_json::Value {
    let answer = respond_with_all("GET /status HTTP/1.1", snapshot, None, None, pack);
    serde_json::from_slice(body(&answer)).expect("the status is JSON")
}

fn folder() -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("empyrean-art-pack-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn no_art_pack_is_served_unless_one_is_named() {
    assert!(
        empyrean_common::master_configuration::MasterConfiguration::default()
            .server
            .art_pack_path
            .is_empty()
    );
    let off = respond_with_all("GET /art-pack HTTP/1.1", snapshot, None, None, None);
    assert!(off.starts_with(b"HTTP/1.0 404 Not Found\r\n"));
    let s = status(None);
    assert!(s["art_pack"].is_null());
    assert_eq!(s["world_name"], "Test", "the other keys stay");
    let config =
        empyrean_common::toml_config::from_toml_str("[server]\nart_pack_path = \"pack.dat\"\n")
            .unwrap()
            .config;
    assert_eq!(
        config.server.art_pack_path, "pack.dat",
        "the key is server.art_pack_path"
    );
}

#[test]
fn a_named_art_pack_is_served_with_its_size_and_hash() {
    let path = folder().join("served.dat");
    std::fs::write(&path, b"DAPK one").unwrap();
    let pack = ServedArtPack::new(&path);
    let s = status(Some(&pack));
    assert_eq!(s["art_pack"]["path"], "/art-pack");
    assert_eq!(s["art_pack"]["bytes"], 8);
    let hex = |b: &[u8]| -> String {
        Sha256::digest(b)
            .iter()
            .map(|x| format!("{x:02x}"))
            .collect()
    };
    assert_eq!(s["art_pack"]["sha256"], hex(b"DAPK one"));
    let got = respond_with_all("GET /art-pack HTTP/1.1", snapshot, None, None, Some(&pack));
    assert!(got.starts_with(b"HTTP/1.0 200 OK\r\nContent-Type: application/octet-stream\r\n"));
    assert_eq!(body(&got), b"DAPK one");
    let head = respond_with_all("HEAD /art-pack HTTP/1.1", snapshot, None, None, Some(&pack));
    assert!(body(&head).is_empty());
    assert!(String::from_utf8_lossy(&head).contains("Content-Length: 8\r\n"));
    let head = respond_with_all("HEAD /status HTTP/1.1", snapshot, None, None, Some(&pack));
    assert!(head.starts_with(b"HTTP/1.0 200 OK\r\n") && body(&head).is_empty());

    // Rebuilt: served anew without a restart.
    std::thread::sleep(std::time::Duration::from_millis(20));
    std::fs::write(&path, b"DAPK two, longer").unwrap();
    assert_eq!(
        status(Some(&pack))["art_pack"]["sha256"],
        hex(b"DAPK two, longer")
    );
    let got = respond_with_all("GET /art-pack HTTP/1.1", snapshot, None, None, Some(&pack));
    assert_eq!(body(&got), b"DAPK two, longer");

    // Gone: named null, and asked for, unavailable.
    std::fs::remove_file(&path).unwrap();
    assert!(status(Some(&pack))["art_pack"].is_null());
    let gone = respond_with_all("GET /art-pack HTTP/1.1", snapshot, None, None, Some(&pack));
    assert!(gone.starts_with(b"HTTP/1.0 503 "));
}

#[test]
fn the_art_pack_is_the_status_documents_last_key() {
    assert_eq!(
        art_pack::with_art_pack("{\"a\":1}\n", "null"),
        "{\"a\":1,\"art_pack\":null}\n"
    );
    assert_eq!(
        art_pack::with_art_pack("{}\n", "null"),
        "{\"art_pack\":null}\n"
    );
    assert_eq!(art_pack::with_art_pack("oops", "null"), "oops");
}
