//! `open` and `close`: open or close a door whatever its state, for doors that are stuck. Not ACE
//! (V-door-commands).
//!
//! The door is the one named by its id, or else the selected object. A locked door opens and stays
//! locked; a busy one is opened or closed at once; an open door told to open, or a shut one told to
//! close, plays the motion again. The door then closes after its usual time, as after a use. Named
//! by id, the commands also work on the console.

use empyrean_entity::enums::{AccessLevel, ChatMessageType};
use empyrean_entity::ObjectGuid;
use empyrean_net::SessionId;
use empyrean_world::dispatch;
use empyrean_world::world_objects::door;
use empyrean_world::World;

use crate::command_handler_attribute::CommandHandlerAttribute;
use crate::command_handler_flag::CommandHandlerFlag;
use crate::command_handler_info::CommandHandlerInfo;
use crate::handler_common::name_of;
use crate::handlers::command_handler_helper::write_output_info;

/// The `open` and `close` rows (new names, added after ACE's rows).
#[must_use]
pub fn command_handlers() -> Vec<CommandHandlerInfo> {
    let row =
        |name: &str, description: &str, usage: &str, (handler, handler_name)| CommandHandlerInfo {
            handler,
            handler_name,
            attribute: CommandHandlerAttribute::with_count(
                name,
                AccessLevel::Envoy,
                CommandHandlerFlag::None,
                0,
                description,
                usage,
            ),
        };
    vec![
        row(
            "open",
            "Opens the selected door, or the one named, even if it is locked, busy or already open.",
            "(door id)\nWith no id, opens the selected door. A locked door stays locked and closes again after its usual time.",
            crate::handler!(handle_open),
        ),
        row(
            "close",
            "Closes the selected door, or the one named, even if it is busy or already shut.",
            "(door id)\nWith no id, closes the selected door.",
            crate::handler!(handle_close),
        ),
    ]
}

/// A door id as `0x78A020C7` or `78A020C7`.
#[must_use]
pub fn parse_id(s: &str) -> Option<ObjectGuid> {
    let hex = s
        .strip_prefix("0x")
        .or_else(|| s.strip_prefix("0X"))
        .unwrap_or(s);
    u32::from_str_radix(hex, 16).ok().map(ObjectGuid::new)
}

/// `HealthQueryTarget`, else `ManaQueryTarget`, else `CurrentAppraisalTarget`, as ACE's admin
/// commands select.
fn selected(w: &World, session: Option<SessionId>) -> Option<ObjectGuid> {
    let p = w.objects.get(w.sessions.player(session?)?)?;
    p.health_query_target()
        .or_else(|| p.mana_query_target())
        .or_else(|| p.current_appraisal_target())
        .map(ObjectGuid::new)
}

/// The door the command acts on, or what to say instead.
fn target(
    w: &World,
    session: Option<SessionId>,
    parameters: &[String],
) -> Result<ObjectGuid, String> {
    let guid = match parameters.first() {
        Some(p) => {
            parse_id(p).ok_or_else(|| format!("{p} is not a door id, such as 0x78A020C7."))?
        }
        None => selected(w, session).ok_or("Select a door, or name one by its id.")?,
    };
    if w.objects.get(guid).is_none() {
        return Err(format!(
            "There is no object 0x{:08X} in the world.",
            guid.full()
        ));
    }
    if dispatch::class_of(w, guid) != dispatch::Class::Door {
        return Err(format!(
            "{} (0x{:08X}) is not a door.",
            name_of(w, guid),
            guid.full()
        ));
    }
    Ok(guid)
}

fn force(w: &mut World, session: Option<SessionId>, parameters: &[String], open_it: bool) {
    let message = match target(w, session, parameters) {
        Ok(guid) => {
            let by = session
                .and_then(|s| w.sessions.player(s))
                .unwrap_or(ObjectGuid::INVALID);
            door::force(w, guid, open_it, by);
            let name = name_of(w, guid);
            let done = if open_it { "Opened" } else { "Closed" };
            format!("{done} {name} (0x{:08X}).", guid.full())
        }
        Err(message) => message,
    };
    write_output_info(w, session, &message, ChatMessageType::Broadcast);
}

/// `open (door id)`.
pub fn handle_open(w: &mut World, session: Option<SessionId>, parameters: &[String]) {
    force(w, session, parameters, true);
}

/// `close (door id)`.
pub fn handle_close(w: &mut World, session: Option<SessionId>, parameters: &[String]) {
    force(w, session, parameters, false);
}
