//! Operations a frontend can ask the core to perform on a node.
//!
//! [`Action`] is core-internal: frontends construct it from their own validated input (the web
//! dashboard's closed `WebAction` set), and only the core turns it into a [`NetcomRequest`]. No
//! frontend forwards a Netcom request it received from outside.

use serde::Serialize;
use tetra_netcom::protocols::netcom::request::{NetcomRequest, NetcomRequestType};
use tetra_netcom::protocols::netcom::response::NetcomResponse;

use crate::core::event::CommandStatus;

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Action {
    ControlLst { enter_lst: bool },
}

/// Who asked for an action, for the command log.
#[derive(Debug, Clone, PartialEq)]
pub enum Origin {
    Web { username: String },
}

impl Origin {
    pub fn name(&self) -> &'static str {
        match self {
            Origin::Web { .. } => "web",
        }
    }

    pub fn operator(&self) -> Option<&str> {
        match self {
            Origin::Web { username } => Some(username),
        }
    }
}

impl Action {
    pub fn name(&self) -> &'static str {
        match self {
            Action::ControlLst { .. } => "control_lst",
        }
    }

    pub fn request_type(&self) -> NetcomRequestType {
        match self {
            Action::ControlLst { .. } => NetcomRequestType::ControlLst,
        }
    }

    pub(crate) fn to_request(&self, handle: u32) -> NetcomRequest {
        match *self {
            Action::ControlLst { enter_lst } => NetcomRequest::ControlLst { handle, enter_lst },
        }
    }
}

/// Outcome status of a response to an action.
pub fn response_status(resp: &NetcomResponse) -> CommandStatus {
    match resp {
        NetcomResponse::Error { .. } => CommandStatus::Failed,
        _ => CommandStatus::Ok,
    }
}

/// Result of an executed action.
#[derive(Debug, Clone)]
pub struct ActionOutcome {
    pub cmd_id: String,
    pub status: CommandStatus,
    pub response: NetcomResponse,
}
