//! Not ACE: the Py handshake (`0x59500000`, sub-opcodes Version and Extensions). A client says its
//! Py version and names the extensions it knows before entering the world; the server answers
//! with its own version and keeps and answers those it has, and drops both once the session is in
//! the world. An older Pyreal's `0xF7F8` is not answered and its player is told to update.

use dereth_protocol::extensions::{
    sub, sub_opcode, DerethExtensions, PyVersion, ADVOCATE_OFFERS, AI_FELLOWS, DAMAGE_DEALT,
};
use dereth_protocol::write_blob;
use empyrean_entity::ObjectGuid;
use empyrean_net::SessionState;
use empyrean_world::network::game_messages::game_message::{start_capture, take_sent};

use super::dispatch::{dispatch, world_with, PLAYER, S};

fn version(v: PyVersion) -> Vec<u8> {
    write_blob(&v).expect("encode")
}

fn hello() -> Vec<u8> {
    write_blob(&DerethExtensions {
        names: vec![
            "someone_elses".to_owned(),
            ADVOCATE_OFFERS.to_owned(),
            AI_FELLOWS.to_owned(),
        ],
    })
    .expect("encode")
}

/// The Py messages sent, by sub-opcode, with their bodies after the opcode.
fn py_sent() -> Vec<(u16, Vec<u8>)> {
    take_sent()
        .into_iter()
        .filter(|(_, _, b)| b[..4] == 0x5950_0000u32.to_le_bytes())
        .map(|(_, _, b)| (sub_opcode(&b[4..]).expect("a sub-opcode"), b[4..].to_vec()))
        .collect()
}

fn answered_names(sent: &[(u16, Vec<u8>)]) -> Vec<String> {
    let (_, body) = sent
        .iter()
        .find(|(s, _)| *s == sub::EXTENSIONS)
        .expect("an extensions answer");
    dereth_protocol::read_body::<DerethExtensions>(body)
        .expect("decodes")
        .names
}

#[test]
fn a_client_is_answered_with_the_version_and_the_extensions_both_sides_have() {
    let mut w = world_with(SessionState::AuthConnected, false);
    start_capture();
    dispatch(&mut w, version(PyVersion::OURS));
    dispatch(&mut w, hello());
    let s = w.sessions.get(S).expect("the session");
    assert_eq!(s.py_version, Some(PyVersion::OURS.version));
    assert_eq!(s.extensions, [AI_FELLOWS, ADVOCATE_OFFERS]);
    let sent = py_sent();
    assert_eq!(sent[0].0, sub::VERSION, "the version is answered first");
    let ours: PyVersion = dereth_protocol::read_body(&sent[0].1).expect("decodes");
    assert_eq!(ours, PyVersion::OURS);
    assert_eq!(answered_names(&sent), [AI_FELLOWS, ADVOCATE_OFFERS]);
}

#[test]
fn a_client_too_old_or_silent_about_its_version_is_answered_with_no_extensions() {
    for first in [
        Some(PyVersion {
            version: 0,
            oldest: 0,
        }),
        None,
    ] {
        let mut w = world_with(SessionState::AuthConnected, false);
        start_capture();
        if let Some(v) = first {
            dispatch(&mut w, version(v));
        }
        dispatch(&mut w, hello());
        let s = w.sessions.get(S).expect("the session");
        assert_eq!(s.py_version, None);
        assert!(s.extensions.is_empty());
        assert!(answered_names(&py_sent()).is_empty());
    }
}

#[test]
fn a_client_in_the_world_is_not_answered() {
    let mut w = world_with(SessionState::WorldConnected, true);
    start_capture();
    dispatch(&mut w, version(PyVersion::OURS));
    dispatch(&mut w, hello());
    assert!(w
        .sessions
        .get(S)
        .expect("the session")
        .extensions
        .is_empty());
    assert!(take_sent().is_empty());
}

#[test]
fn an_unknown_sub_opcode_is_dropped() {
    let mut w = world_with(SessionState::AuthConnected, false);
    start_capture();
    let mut blob = version(PyVersion::OURS);
    blob[4..6].copy_from_slice(&0x7FFFu16.to_le_bytes());
    dispatch(&mut w, blob);
    assert_eq!(w.sessions.get(S).expect("the session").py_version, None);
    assert!(take_sent().is_empty());
}

#[test]
fn an_older_pyreal_is_not_answered_and_is_told_once_in_the_world_to_update() {
    let mut w = world_with(SessionState::AuthConnected, false);
    start_capture();
    let mut old = hello();
    old[..4].copy_from_slice(&0xF7F8u32.to_le_bytes());
    // The old handshake had no sub-opcode or flags.
    old.drain(4..8);
    dispatch(&mut w, old);
    assert!(take_sent().is_empty());
    let s = w.sessions.get_mut(S).expect("the session");
    assert!(s.old_pyreal);
    assert!(s.extensions.is_empty());
    s.state = SessionState::WorldConnected;
    s.set_player(Some(ObjectGuid::new(PLAYER)));
    empyrean_world::py::on_enter_world(&mut w, ObjectGuid::new(PLAYER));
    let told = take_sent();
    assert_eq!(told.len(), 1, "one line");
    assert!(told[0].2.windows(14).any(|win| win == b"Update Pyreal "));
    empyrean_world::py::on_enter_world(&mut w, ObjectGuid::new(PLAYER));
    assert!(take_sent().is_empty(), "once a session");
}

#[test]
fn a_client_naming_damage_dealt_is_answered_with_it() {
    let mut w = world_with(SessionState::AuthConnected, false);
    start_capture();
    dispatch(&mut w, version(PyVersion::OURS));
    dispatch(
        &mut w,
        write_blob(&DerethExtensions {
            names: vec![DAMAGE_DEALT.to_owned()],
        })
        .expect("encode"),
    );
    assert_eq!(answered_names(&py_sent()), [DAMAGE_DEALT]);
    assert_eq!(
        w.sessions.get(S).expect("the session").extensions,
        [DAMAGE_DEALT]
    );
}
