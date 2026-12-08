//! Not ACE: Pyreal's automation status (Py sub-opcode `0x0006`). A client that agreed to it says which
//! automation features run and whether the player is at the keyboard; the server logs each
//! feature starting and stopping and keeps it for the `automation` command. A bad message is
//! dropped and the session kept.
//! Fixture: `core/protocol/tests/fixtures/automation_status.txt`, the bytes Pyreal's own tests
//! check its encoder against; synthetic sessions.

use dereth_protocol::extensions::{
    sub, sub_opcode, AutomationStatus, DerethExtensions, PyVersion, AUTOMATION_STATUS,
};
use dereth_protocol::write_blob;
use empyrean_entity::enums::PropertyString;
use empyrean_entity::ObjectGuid;
use empyrean_net::SessionState;
use empyrean_world::automation_status::{self, HISTORY};
use empyrean_world::dispatch::Class;
use empyrean_world::network::game_messages::game_message::{start_capture, take_sent};
use empyrean_world::network::managers::inbound_message_manager::message_handler;
use empyrean_world::world_objects::world_object::WorldObject;
use empyrean_world::World;

use super::dispatch::{dispatch, world_with, PLAYER, S};
use crate::support::log_capture::capture_at;

struct Case {
    ok: bool,
    name: String,
    at_keyboard: bool,
    features: Vec<String>,
    bytes: Vec<u8>,
}

fn fixture() -> Vec<Case> {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../core/protocol/tests/fixtures/automation_status.txt"
    );
    std::fs::read_to_string(path)
        .unwrap_or_else(|e| panic!("{path}: {e}"))
        .lines()
        .filter(|l| !l.starts_with('#') && !l.is_empty())
        .map(|l| {
            let c: Vec<&str> = l.split('\t').collect();
            assert_eq!(c.len(), 5, "five columns: {l}");
            Case {
                ok: c[0] == "ok",
                name: c[1].to_owned(),
                at_keyboard: c[2] == "1",
                features: if c[3] == "-" {
                    Vec::new()
                } else {
                    c[3].split(',').map(str::to_owned).collect()
                },
                bytes: (0..c[4].len())
                    .step_by(2)
                    .map(|i| u8::from_str_radix(&c[4][i..i + 2], 16).expect("hex"))
                    .collect(),
            }
        })
        .collect()
}

/// An in-world session whose client agreed (or not) to the message, its player named Alba.
fn world(agreed: bool) -> World {
    let mut w = world_with(SessionState::WorldConnected, true);
    let mut o = WorldObject::allocate(Class::Player);
    o.guid = ObjectGuid::new(PLAYER);
    o.biota.id = PLAYER;
    o.set_property(PropertyString::Name, "Alba".to_owned());
    assert!(w.objects.insert(o).is_ok());
    if agreed {
        w.sessions.get_mut(S).expect("the session").extensions = vec![AUTOMATION_STATUS];
    }
    w
}

fn status(at_keyboard: bool, features: &[&str]) -> Vec<u8> {
    write_blob(&AutomationStatus {
        at_keyboard,
        features: features.iter().map(|f| (*f).to_owned()).collect(),
    })
    .expect("encode")
}

/// Hands one message over after `secs` more seconds, answering the info lines it logged.
fn send(w: &mut World, secs: f64, bytes: Vec<u8>) -> Vec<String> {
    w.now.utc = w.now.utc.add_seconds(secs);
    capture_at(log::Level::Info, || {
        dispatch(w, bytes);
    })
    .1
    .into_iter()
    .filter(|l| l.starts_with("[Automation]"))
    .collect()
}

fn reported(w: &World) -> Option<&automation_status::Reported> {
    w.sessions
        .get(S)
        .expect("the session is kept")
        .automation
        .as_ref()
}

fn running(w: &World) -> Vec<String> {
    reported(w).map_or_else(Vec::new, |r| {
        r.running.iter().map(|(k, _)| k.clone()).collect()
    })
}

#[test]
fn the_handler_is_registered_in_the_world_and_the_handshake_names_it() {
    let h = empyrean_world::py::HANDLERS
        .iter()
        .find(|h| h.sub == sub::AUTOMATION_STATUS)
        .expect("a handler");
    assert_eq!(h.name, "Py_AutomationStatus");
    assert_eq!(h.state, SessionState::WorldConnected);
    let mut w = world_with(SessionState::AuthConnected, false);
    start_capture();
    dispatch(&mut w, write_blob(&PyVersion::OURS).expect("encode"));
    dispatch(
        &mut w,
        write_blob(&DerethExtensions {
            names: vec![AUTOMATION_STATUS.to_owned()],
        })
        .expect("encode"),
    );
    let sent = take_sent();
    let answer = sent
        .iter()
        .find(|(_, _, b)| {
            b[..4] == 0x5950_0000u32.to_le_bytes() && sub_opcode(&b[4..]) == Some(sub::EXTENSIONS)
        })
        .expect("an answer");
    let answer: DerethExtensions = dereth_protocol::read_body(&answer.2[4..]).expect("decodes");
    assert_eq!(answer.names, [AUTOMATION_STATUS]);
}

#[test]
fn every_good_message_in_the_shared_fixture_is_taken_as_pyreal_meant_it() {
    let cases = fixture();
    assert!(cases.iter().filter(|c| c.ok).count() >= 5);
    let mut w = world(true);
    for c in cases.iter().filter(|c| c.ok) {
        send(&mut w, 11.0, c.bytes.clone());
        let r = reported(&w).unwrap_or_else(|| panic!("{}: nothing kept", c.name));
        assert_eq!(running(&w), c.features, "{}", c.name);
        assert_eq!(r.at_keyboard, c.at_keyboard, "{}", c.name);
        assert_eq!(r.refused, 0, "{}", c.name);
    }
}

#[test]
fn every_bad_message_in_the_shared_fixture_is_dropped_and_the_session_kept() {
    let cases = fixture();
    assert!(cases.iter().filter(|c| !c.ok).count() >= 6);
    let mut w = world(true);
    send(&mut w, 0.0, status(true, &["self_buff"]));
    let mut dropped = 0;
    for c in cases.iter().filter(|c| !c.ok) {
        let lines = send(&mut w, 11.0, c.bytes.clone());
        dropped += 1;
        let r = reported(&w).expect("still kept");
        assert_eq!(running(&w), ["self_buff"], "{} changed nothing", c.name);
        assert_eq!(r.refused, dropped, "{} counted", c.name);
        if dropped == 1 {
            assert_eq!(lines.len(), 1, "{}: {lines:?}", c.name);
            assert!(lines[0].contains("dropped (1 so far)"), "{lines:?}");
        } else {
            assert!(
                lines.is_empty(),
                "only the first of a run is logged: {lines:?}"
            );
        }
        assert_eq!(
            w.sessions.get(S).expect("kept").state,
            SessionState::WorldConnected
        );
    }
    // A good one after them is taken.
    send(&mut w, 11.0, status(true, &["loot"]));
    assert_eq!(running(&w), ["loot"]);
}

#[test]
fn each_feature_starting_and_stopping_is_logged_for_the_character() {
    let mut w = world(true);
    let lines = send(&mut w, 0.0, status(true, &["self_buff", "loot"]));
    assert_eq!(
        lines,
        [
            "[Automation] Alba (account acct) started Auto-Buff (self_buff); running Auto-Buff (self_buff), Auto-Loot (loot); at the keyboard",
            "[Automation] Alba (account acct) started Auto-Loot (loot); running Auto-Buff (self_buff), Auto-Loot (loot); at the keyboard",
        ]
    );
    let lines = send(&mut w, 10.0, status(true, &["self_buff", "combat"]));
    assert_eq!(
        lines,
        [
            "[Automation] Alba (account acct) stopped Auto-Loot (loot); running Auto-Buff (self_buff), Auto-Combat (combat); at the keyboard",
            "[Automation] Alba (account acct) started Auto-Combat (combat); running Auto-Buff (self_buff), Auto-Combat (combat); at the keyboard",
        ]
    );
    let lines = send(&mut w, 10.0, status(false, &["self_buff", "combat"]));
    assert_eq!(
        lines,
        ["[Automation] Alba (account acct) is away from the keyboard; running Auto-Buff (self_buff), Auto-Combat (combat)"]
    );
    let lines = send(&mut w, 10.0, status(false, &[]));
    assert_eq!(lines.len(), 2);
    assert!(lines
        .iter()
        .all(|l| l.ends_with("nothing running; away from the keyboard")));
    // A key a later Pyreal adds is logged by its key.
    let lines = send(&mut w, 10.0, status(true, &["fishing"]));
    assert_eq!(
        lines,
        ["[Automation] Alba (account acct) started fishing; running fishing; at the keyboard"]
    );
}

#[test]
fn the_same_state_again_logs_nothing() {
    let mut w = world(true);
    send(&mut w, 0.0, status(true, &["vitals"]));
    assert!(send(&mut w, 10.0, status(true, &["vitals"])).is_empty());
}

#[test]
fn a_message_too_soon_after_the_last_is_dropped_and_counted() {
    let mut w = world(true);
    send(&mut w, 0.0, status(true, &["vitals"]));
    let lines = send(&mut w, 1.0, status(true, &[]));
    assert_eq!(running(&w), ["vitals"]);
    assert_eq!(reported(&w).expect("kept").refused, 1);
    assert!(
        lines[0].contains("came too soon after the last"),
        "{lines:?}"
    );
    // Pyreal's 10 seconds is well past the server's least.
    send(&mut w, 10.0, status(true, &[]));
    assert!(running(&w).is_empty());
}

#[test]
fn a_good_message_just_after_a_dropped_first_one_is_taken() {
    let mut w = world(true);
    send(&mut w, 0.0, vec![0xFD, 0xF7, 0, 0, 1, 0]);
    send(&mut w, 0.1, status(true, &["loot"]));
    assert_eq!(running(&w), ["loot"]);
}

#[test]
fn a_feature_that_goes_on_keeps_when_it_started() {
    let mut w = world(true);
    send(&mut w, 0.0, status(true, &["loot"]));
    let first = reported(&w).expect("kept").running[0].1;
    send(&mut w, 10.0, status(true, &["self_buff", "loot"]));
    let r = reported(&w).expect("kept");
    assert_eq!(running(&w), ["self_buff", "loot"], "the client's order");
    assert_eq!(r.running[1].1, first);
    assert!(r.running[0].1 > first);
}

#[test]
fn a_client_that_did_not_agree_is_not_heard_and_keeps_its_session() {
    let mut w = world(false);
    let lines = send(&mut w, 0.0, status(true, &["combat"]));
    assert!(lines.is_empty());
    assert!(reported(&w).is_none());
    assert_eq!(
        w.sessions.get(S).expect("kept").state,
        SessionState::WorldConnected
    );
}

#[test]
fn a_session_not_in_the_world_yet_is_not_heard() {
    let mut w = world_with(SessionState::AuthConnected, false);
    w.sessions.get_mut(S).expect("the session").extensions = vec![AUTOMATION_STATUS];
    send(&mut w, 0.0, status(true, &["combat"]));
    assert!(reported(&w).is_none());
}

#[test]
fn a_py_sub_opcode_a_server_has_no_handler_for_is_dropped_and_the_session_kept() {
    // What a server from before this message does with it: no handler for its sub-opcode.
    let mut w = world(true);
    let mut bytes = status(true, &["combat"]);
    bytes[4..6].copy_from_slice(&0x7FFEu16.to_le_bytes());
    send(&mut w, 0.0, bytes);
    assert!(reported(&w).is_none());
    assert_eq!(
        w.sessions.get(S).expect("kept").state,
        SessionState::WorldConnected
    );
}

#[test]
fn an_older_pyreal_s_automation_status_is_dropped_quietly() {
    let h = message_handler(0xF7FD).expect("a handler");
    assert_eq!(h.attribute.state, SessionState::WorldConnected);
    let mut w = world(true);
    let before = w.sessions.inbound.unhandled_messages;
    let mut old = status(true, &["combat"]);
    old[..4].copy_from_slice(&0xF7FDu32.to_le_bytes());
    old.drain(4..8);
    send(&mut w, 0.0, old);
    assert!(reported(&w).is_none());
    assert_eq!(w.sessions.inbound.unhandled_messages, before);
}

#[test]
fn logging_out_with_automation_running_says_so_and_forgets_it() {
    let mut w = world(true);
    send(&mut w, 0.0, status(true, &["shop"]));
    let line = automation_status::logged_out(&mut w, S);
    assert_eq!(
        line.as_deref(),
        Some("Alba (account acct) logged out with Shop (shop) running")
    );
    assert!(reported(&w).is_none());
    assert_eq!(automation_status::logged_out(&mut w, S), None, "once");
}

#[test]
fn the_admin_view_lists_each_reporting_character_and_its_changes() {
    let mut w = world(false);
    assert_eq!(
        automation_status::describe(&w),
        [
            "No one in the world uses a client that reports its automation.",
            "1 more in the world use a client that doesn't report its automation.",
        ]
    );
    w.sessions.get_mut(S).expect("the session").extensions = vec![AUTOMATION_STATUS];
    assert_eq!(
        automation_status::describe(&w),
        [
            "Automation, as each player's client reports it:",
            "Alba: nothing running."
        ]
    );
    send(&mut w, 0.0, status(true, &["self_buff"]));
    send(&mut w, 30.0, status(false, &["self_buff", "combat"]));
    w.now.utc = w.now.utc.add_seconds(150.0);
    assert_eq!(
        automation_status::describe(&w),
        [
            "Automation, as each player's client reports it:",
            "Alba: Auto-Buff (self_buff) for 3 min, Auto-Combat (combat) for 2 min; away from the keyboard.",
        ]
    );
    let h = automation_status::history(&w, "alba");
    assert_eq!(
        h[0],
        "Alba: running Auto-Buff (self_buff), Auto-Combat (combat); away from the keyboard."
    );
    assert_eq!(h.len(), 4, "{h:?}");
    assert!(h[1].ends_with(" started Auto-Buff (self_buff)"), "{h:?}");
    assert!(h[2].ends_with(" started Auto-Combat (combat)"), "{h:?}");
    assert!(h[3].ends_with(" is away from the keyboard"), "{h:?}");
    assert_eq!(
        automation_status::history(&w, "Nobody"),
        ["No one named Nobody is in the world."]
    );
}

#[test]
fn the_history_keeps_the_last_twenty_changes() {
    let mut w = world(true);
    for i in 0..30 {
        let f = if i % 2 == 0 { &["loot"][..] } else { &[][..] };
        send(&mut w, 10.0, status(true, f));
    }
    let r = reported(&w).expect("kept");
    assert_eq!(r.changes.len(), HISTORY);
    assert_eq!(
        r.changes.back().expect("a change").text,
        "stopped Auto-Loot (loot)"
    );
}
