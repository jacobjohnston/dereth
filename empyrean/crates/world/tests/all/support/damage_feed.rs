//! The `damage_dealt` feed (Py `0x000A`) as a test reads it: a session agrees to it, and each
//! session's hits come back decoded after a flush.

use dereth_protocol::extensions::{sub, sub_opcode, DamageDealt, DamageHit, DAMAGE_DEALT};
use empyrean_net::SessionId;
use empyrean_world::network::game_messages::game_message::{start_capture, take_sent};
use empyrean_world::World;

/// `s`'s client agreed to the feed.
pub(crate) fn agree(w: &mut World, s: SessionId) {
    w.sessions.get_mut(s).expect("the session").extensions = vec![DAMAGE_DEALT];
}

/// Flushes the feed: each DamageDealt message sent, its session and hits. Starts a new capture.
pub(crate) fn flushed(w: &mut World) -> Vec<(SessionId, Vec<DamageHit>)> {
    start_capture();
    empyrean_world::damage_feed::flush(w);
    take_sent()
        .into_iter()
        .filter(|(_, _, b)| b[..4] == 0x5950_0000u32.to_le_bytes())
        .filter(|(_, _, b)| sub_opcode(&b[4..]) == Some(sub::DAMAGE_DEALT))
        .map(|(s, _, b)| {
            let m: DamageDealt = dereth_protocol::read_body(&b[4..]).expect("decodes");
            (s, m.hits)
        })
        .collect()
}

/// The hits flushed, all sessions together.
pub(crate) fn hits(w: &mut World) -> Vec<DamageHit> {
    flushed(w).into_iter().flat_map(|(_, h)| h).collect()
}
