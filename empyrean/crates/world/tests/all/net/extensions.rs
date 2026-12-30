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

/// Health bars (Py `0x0008` Healths and `0x0009` HealthWatch): a player and a drudge in the
/// monster arena, the player's client agreed to `health_bars`.
mod health_bars {
    use dereth_protocol::extensions::{sub, Health, HealthWatch, Healths, HEALTH_BARS};
    use dereth_protocol::write_blob;
    use empyrean_entity::enums::PropertyAttribute2nd;
    use empyrean_entity::ObjectGuid;
    use empyrean_world::health_bars::{self, FLUSH_EVERY};
    use empyrean_world::network::game_messages::game_message::start_capture;
    use empyrean_world::physics::{object_maint, phys_ext};
    use empyrean_world::world_objects::entity::creature_attribute::StatCtx;
    use empyrean_world::world_objects::{creature, player_tracking};

    use super::py_sent;
    use crate::monsters::monster_ai::{lb_id, H, MONSTER, PLAYER};
    use crate::net::dispatch::{dispatch, S};

    fn arena(agreed: bool) -> H {
        let mut h = H::new();
        empyrean_world::managers::landblock_manager::get_landblock(&mut h.w, lb_id(), false, false);
        h.player(100.0, 110.0);
        h.monster(100.0, 100.0);
        // Enough health that half a percent is a step of its own.
        let o = h.w.objects.get_mut(MONSTER).expect("the drudge");
        let v = o
            .biota
            .properties_attribute_2nd
            .as_mut()
            .and_then(|a| a.get_mut(&PropertyAttribute2nd::MaxHealth))
            .expect("its health");
        v.init_level = 1000;
        v.current_level = 1000;
        if agreed {
            h.w.sessions.get_mut(S).expect("the session").extensions = vec![HEALTH_BARS];
        }
        h
    }

    fn most(h: &mut H, g: ObjectGuid) -> u32 {
        let vital = h.o(g).health();
        vital.max_value(&mut StatCtx::in_world(&mut h.w, g))
    }

    /// Sets `g`'s health to `share` of its most, without telling anyone.
    fn set_share(h: &mut H, g: ObjectGuid, share: f32) {
        let vital = h.o(g).health();
        let most = most(h, g);
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let current = (most as f32 * share).round() as u32;
        vital.set_current(h.w.objects.get_mut(g).expect("in store"), current);
    }

    /// Sets `g`'s health to `share` and runs the hook its damage and healing run.
    fn hurt(h: &mut H, g: ObjectGuid, share: f32) {
        set_share(h, g, share);
        creature::on_health_update(&mut h.w, g);
    }

    /// One flush later: the Healths sent.
    fn flush(h: &mut H) -> Vec<Healths> {
        h.advance(FLUSH_EVERY);
        health_bars::tick(&mut h.w);
        py_sent()
            .into_iter()
            .filter(|(s, _)| *s == sub::HEALTHS)
            .map(|(_, b)| dereth_protocol::read_body::<Healths>(&b).expect("decodes"))
            .collect()
    }

    fn guids(m: &Healths) -> Vec<u32> {
        m.healths.iter().map(|h| h.guid).collect()
    }

    #[test]
    fn a_snapshot_of_what_the_player_knows_comes_once_the_extension_is_agreed() {
        let mut h = arena(true);
        set_share(&mut h, MONSTER, 0.5);
        start_capture();
        let sent = flush(&mut h);
        assert_eq!(sent.len(), 1, "{sent:?}");
        assert!(sent[0].full);
        assert_eq!(
            sent[0].healths,
            [Health {
                guid: MONSTER.full(),
                share: 0.5
            }],
            "the drudge, not the player itself"
        );
        assert!(flush(&mut h).is_empty(), "nothing changed since");
    }

    #[test]
    fn a_change_of_one_percent_is_sent_and_a_smaller_one_is_not() {
        let mut h = arena(true);
        start_capture();
        assert!(flush(&mut h)[0].full);
        hurt(&mut h, MONSTER, 0.995);
        assert!(flush(&mut h).is_empty(), "half a percent");
        hurt(&mut h, MONSTER, 0.99);
        let sent = flush(&mut h);
        assert_eq!(sent.len(), 1);
        assert!(!sent[0].full);
        assert_eq!(guids(&sent[0]), [MONSTER.full()]);
        assert!((sent[0].healths[0].share - 0.99).abs() < 1e-3);
        // Measured from what was last sent, so small steps add up.
        hurt(&mut h, MONSTER, 0.985);
        assert!(flush(&mut h).is_empty());
        hurt(&mut h, MONSTER, 0.98);
        assert_eq!(flush(&mut h).len(), 1);
        // Back to full is always sent, however small the step.
        let most = most(&mut h, MONSTER);
        assert!(most > 200, "a point is well under 1%");
        hurt(&mut h, MONSTER, 0.99);
        assert_eq!(flush(&mut h).len(), 1);
        let vital = h.o(MONSTER).health();
        vital.set_current(h.w.objects.get_mut(MONSTER).unwrap(), most - 1);
        creature::on_health_update(&mut h.w, MONSTER);
        assert!(flush(&mut h).is_empty(), "under 1% from 0.99");
        hurt(&mut h, MONSTER, 1.0);
        let sent = flush(&mut h);
        assert_eq!(sent[0].healths[0].share, 1.0);
    }

    #[test]
    fn changes_wait_for_the_flush() {
        let mut h = arena(true);
        start_capture();
        flush(&mut h);
        hurt(&mut h, MONSTER, 0.5);
        health_bars::tick(&mut h.w);
        assert!(py_sent().is_empty(), "not before the flush is due");
        hurt(&mut h, MONSTER, 0.4);
        let sent = flush(&mut h);
        assert_eq!(sent.len(), 1);
        assert!((sent[0].healths[0].share - 0.4).abs() < 1e-3, "the latest");
    }

    #[test]
    fn an_object_the_player_does_not_know_is_not_sent() {
        let mut h = arena(true);
        // A second drudge in the store but in no landblock.
        let far = ObjectGuid::new(0x8000_0200);
        h.creature(
            empyrean_world::dispatch::Class::Creature,
            far,
            "Drudge",
            10.0,
            10.0,
        );
        set_share(&mut h, far, 0.5);
        start_capture();
        let sent = flush(&mut h);
        assert_eq!(guids(&sent[0]), [MONSTER.full()], "only the known one");
        hurt(&mut h, far, 0.2);
        assert!(flush(&mut h).is_empty());
        // The known drudge, once forgotten, is not sent either.
        let me = phys_ext::physics_obj(&h.w, PLAYER).unwrap();
        let it = phys_ext::physics_obj(&h.w, MONSTER).unwrap();
        object_maint::remove_known_object(&mut h.w, me, it, false);
        hurt(&mut h, MONSTER, 0.3);
        assert!(flush(&mut h).is_empty());
    }

    #[test]
    fn a_creature_first_tracked_below_full_has_its_share_sent_once() {
        let mut h = arena(true);
        start_capture();
        flush(&mut h);
        let me = phys_ext::physics_obj(&h.w, PLAYER).unwrap();
        let it = phys_ext::physics_obj(&h.w, MONSTER).unwrap();
        object_maint::remove_known_object(&mut h.w, me, it, false);
        object_maint::remove_visible_object(&mut h.w, me, it, false);
        set_share(&mut h, MONSTER, 0.6);
        assert!(player_tracking::add_tracked_object(
            &mut h.w, PLAYER, MONSTER
        ));
        let sent = flush(&mut h);
        assert_eq!(sent.len(), 1);
        assert!(!sent[0].full);
        assert_eq!(guids(&sent[0]), [MONSTER.full()]);
        assert!((sent[0].healths[0].share - 0.6).abs() < 1e-3);
        assert!(flush(&mut h).is_empty(), "once");
    }

    #[test]
    fn health_watch_off_stops_the_traffic_and_on_sends_a_snapshot() {
        let mut h = arena(true);
        start_capture();
        flush(&mut h);
        dispatch(
            &mut h.w,
            write_blob(&HealthWatch { on: 0 }).expect("encode"),
        );
        hurt(&mut h, MONSTER, 0.5);
        assert!(flush(&mut h).is_empty());
        dispatch(
            &mut h.w,
            write_blob(&HealthWatch { on: 1 }).expect("encode"),
        );
        let sent = flush(&mut h);
        assert_eq!(sent.len(), 1);
        assert!(sent[0].full);
        assert_eq!(
            sent[0].healths,
            [Health {
                guid: MONSTER.full(),
                share: 0.5
            }]
        );
    }

    /// The session goes to character select and back into the world with the same character.
    fn reenter(h: &mut H) {
        let s = h.w.sessions.get_mut(S).expect("the session");
        s.state = empyrean_net::SessionState::AuthConnected;
        s.set_player(None);
        assert!(flush(h).is_empty(), "nothing at character select");
        let s = h.w.sessions.get_mut(S).expect("the session");
        s.state = empyrean_net::SessionState::WorldConnected;
        s.set_player(Some(PLAYER));
    }

    #[test]
    fn entering_the_world_again_sends_a_snapshot_and_keeps_the_watch_off() {
        let mut h = arena(true);
        start_capture();
        flush(&mut h);
        reenter(&mut h);
        let sent = flush(&mut h);
        assert_eq!(sent.len(), 1);
        assert!(sent[0].full);
        dispatch(
            &mut h.w,
            write_blob(&HealthWatch { on: 0 }).expect("encode"),
        );
        reenter(&mut h);
        hurt(&mut h, MONSTER, 0.5);
        assert!(flush(&mut h).is_empty());
    }

    #[test]
    fn a_client_without_the_extension_gets_nothing() {
        let mut h = arena(false);
        start_capture();
        flush(&mut h);
        hurt(&mut h, MONSTER, 0.5);
        flush(&mut h);
        dispatch(
            &mut h.w,
            write_blob(&HealthWatch { on: 1 }).expect("encode"),
        );
        flush(&mut h);
        assert!(py_sent().is_empty());
    }

    #[test]
    fn the_extension_is_one_the_server_has() {
        assert!(empyrean_world::ai_players::extensions::KNOWN.contains(&HEALTH_BARS));
    }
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
