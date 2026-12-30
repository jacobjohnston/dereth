//! Not ACE: the Py messages a Pyreal client sends (`0x59500000`, `dereth_protocol::extensions`),
//! routed by their 16-bit sub-opcode, each at the session state its handler needs. An unknown
//! sub-opcode is dropped. Also the client's Py Version, and the note an older Pyreal gets.

use dereth_protocol::extensions::{sub, sub_opcode, PyVersion};
use empyrean_entity::enums::ChatMessageType;
use empyrean_entity::ObjectGuid;
use empyrean_net::{ClientMessage, SessionId, SessionState};

use crate::entity::actions::i_action::Action;
use crate::network::game_messages::game_message::{enqueue_send, GameMessage};
use crate::network::game_messages::game_message_opcode::GameMessageOpcode;
use crate::network::managers::inbound_message_manager::{invoke, Handler, HandlerResult, Payload};
use crate::World;

/// One Py message a client may send: its sub-opcode, name and the session state it is read in.
#[derive(Debug)]
pub struct PyHandler {
    pub sub: u16,
    pub name: &'static str,
    pub state: SessionState,
    pub handler: Handler,
}

/// The Py messages this server reads.
pub static HANDLERS: &[PyHandler] = &[
    PyHandler {
        sub: sub::VERSION,
        name: "Py_Version",
        state: SessionState::AuthConnected,
        handler: version,
    },
    PyHandler {
        sub: sub::EXTENSIONS,
        name: "Py_Extensions",
        state: SessionState::AuthConnected,
        handler: crate::ai_players::extensions::handshake,
    },
    PyHandler {
        sub: sub::AUTOMATION_STATUS,
        name: "Py_AutomationStatus",
        state: SessionState::WorldConnected,
        handler: crate::automation_status::handle,
    },
    PyHandler {
        sub: sub::HEALTH_WATCH,
        name: "Py_HealthWatch",
        state: SessionState::WorldConnected,
        handler: crate::health_bars::handle,
    },
    PyHandler {
        sub: sub::LOOT_ALL,
        name: "Py_LootAll",
        state: SessionState::WorldConnected,
        handler: crate::loot_all::handle,
    },
];

/// A Py message from `session`: run its handler when the session is in that handler's state, as
/// ACE runs a game message's.
pub fn receive(w: &mut World, message: ClientMessage, session: SessionId) {
    let Some(h) = message
        .data
        .get(4..)
        .and_then(sub_opcode)
        .and_then(|s| HANDLERS.iter().find(|h| h.sub == s))
    else {
        log::debug!("Dropped a Py message with an unknown sub-opcode");
        return;
    };
    if w.sessions.get(session).map(|s| s.state) != Some(h.state) {
        return;
    }
    let opcode = message.opcode;
    w.sessions
        .inbound
        .inbound_message_queue
        .enqueue_action(Action::delegate(move |w: &mut World| {
            if h.state == SessionState::WorldConnected && w.sessions.player(session).is_none() {
                return;
            }
            let mut payload = Payload::new(&message.data);
            invoke(w, "GameMessage", opcode, h.name, session, |w| {
                (h.handler)(w, &mut payload, session)
            });
        }));
}

/// Sends `m` to `session` on the UI queue.
pub fn send<M: dereth_protocol::Message>(w: &mut World, session: SessionId, m: &M) {
    let msg = GameMessage::from_proto(
        GameMessageOpcode::Py,
        empyrean_net::GameMessageGroup::UIQueue,
        m,
    );
    enqueue_send(w, session, msg);
}

/// Py Version from a client: answers with this server's and keeps the version both speak.
pub fn version(w: &mut World, message: &mut Payload<'_>, session: SessionId) -> HandlerResult {
    let rest = message.read_bytes(message.remaining());
    let Ok(theirs) = dereth_protocol::read_body::<PyVersion>(&rest) else {
        return Ok(());
    };
    if let Some(s) = w.sessions.get_mut(session) {
        s.py_version = PyVersion::OURS.agreed(theirs);
    }
    send(w, session, &PyVersion::OURS);
    Ok(())
}

/// `0xF7F8` from an older Pyreal: not answered, so it uses none of its extensions; it is told to
/// update once its player is in the world.
pub fn old_handshake(
    w: &mut World,
    _message: &mut Payload<'_>,
    session: SessionId,
) -> HandlerResult {
    if let Some(s) = w.sessions.get_mut(session) {
        s.old_pyreal = true;
    }
    Ok(())
}

/// Another message from an older Pyreal, before Py: dropped quietly.
pub fn old_message(
    _w: &mut World,
    message: &mut Payload<'_>,
    _session: SessionId,
) -> HandlerResult {
    let _ = message.read_bytes(message.remaining());
    Ok(())
}

/// The line an older Pyreal's player sees on entering the world.
pub const OLD_PYREAL: &str = "Your copy of Pyreal is older than this world's. Update Pyreal to see your AI fellows and your characters at character select.";

/// On entering the world: an older Pyreal's player is told to update, once a session.
pub fn on_enter_world(w: &mut World, player: ObjectGuid) {
    let Some(session) = crate::managers::player_manager::player_session(w, player) else {
        return;
    };
    let Some(s) = w.sessions.get_mut(session) else {
        return;
    };
    if !std::mem::take(&mut s.old_pyreal) {
        return;
    }
    crate::network::chat_packet::send_server_message(
        w,
        Some(session),
        OLD_PYREAL,
        ChatMessageType::Broadcast,
    );
}
