//! `automation`: what each player's Pyreal client says of its automation, from Dereth's
//! automation status message (`empyrean_world::automation_status`). Not ACE.

use empyrean_entity::enums::{AccessLevel, ChatMessageType};
use empyrean_net::SessionId;
use empyrean_world::automation_status;
use empyrean_world::World;

use crate::command_handler_attribute::CommandHandlerAttribute;
use crate::command_handler_flag::CommandHandlerFlag;
use crate::command_handler_info::CommandHandlerInfo;
use crate::handlers::command_handler_helper::write_output_info;

/// The `automation` row (a new name, added after ACE's rows).
#[must_use]
pub fn command_handlers() -> Vec<CommandHandlerInfo> {
    let (handler, handler_name) = crate::handler!(handle_automation);
    vec![CommandHandlerInfo {
        handler,
        handler_name,
        attribute: CommandHandlerAttribute::with_count(
            "automation",
            AccessLevel::Sentinel,
            CommandHandlerFlag::None,
            0,
            "Lists the automation each player's client says is running, or one character's last changes.",
            "[character name]",
        ),
    }]
}

pub fn handle_automation(w: &mut World, session: Option<SessionId>, parameters: &[String]) {
    let lines = if parameters.is_empty() {
        automation_status::describe(w)
    } else {
        automation_status::history(w, &parameters.join(" "))
    };
    for line in lines {
        write_output_info(w, session, &line, ChatMessageType::Broadcast);
    }
}
