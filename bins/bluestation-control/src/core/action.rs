//! Operations a frontend can ask the core to perform on a node.
//!
//! [`Action`] is core-internal: frontends construct it from their own validated input (the web
//! dashboard's closed `WebAction` set), and only the core turns it into a [`NetcomRequest`]. No
//! frontend forwards a Netcom request it received from outside.

use serde::{Serialize, Serializer};
use tetra_netcom::protocols::netcom::request::{NetcomRequest, NetcomRequestType};
use tetra_netcom::protocols::netcom::response::NetcomResponse;
use tetra_netcom::protocols::netcom::subscriber_provisioning::SubscriberProvisioningEdit;
use tetra_netcom::protocols::netcom::tetra::AieAlg;

use crate::core::event::CommandStatus;

/// Its `Serialize` form is what the command log stores, so it never holds key material: an
/// authentication key is logged only as set or wiped.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Action {
    ControlLst {
        enter_lst: bool,
    },
    /// Sent to the authoritative subscriber service only
    EditSubscriberProvisioning {
        #[serde(serialize_with = "serialize_edit")]
        edit: SubscriberProvisioningEdit,
    },
    /// Sent to the authoritative subscriber service only
    GenerateCck,
}

fn serialize_edit<S: Serializer>(edit: &SubscriberProvisioningEdit, s: S) -> Result<S::Ok, S::Error> {
    #[derive(Serialize)]
    enum Logged<'a> {
        SetMsKey {
            issi: u32,
            key_set: bool,
        },
        PutMs {
            issi: u32,
            label: &'a Option<String>,
            tei: Option<u64>,
            enabled: bool,
            profiles: &'a [u32],
            aie_alg: Option<AieAlg>,
            key_set: bool,
        },
    }
    match edit {
        SubscriberProvisioningEdit::SetMsKey { issi, key } => Logged::SetMsKey {
            issi: *issi,
            key_set: key.is_some(),
        }
        .serialize(s),
        SubscriberProvisioningEdit::PutMs {
            issi,
            label,
            tei,
            enabled,
            profiles,
            aie_alg,
            key,
        } => Logged::PutMs {
            issi: *issi,
            label,
            tei: *tei,
            enabled: *enabled,
            profiles,
            aie_alg: *aie_alg,
            key_set: key.is_some(),
        }
        .serialize(s),
        other => other.serialize(s),
    }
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
            Action::EditSubscriberProvisioning { .. } => "edit_subscriber_provisioning",
            Action::GenerateCck => "generate_cck",
        }
    }

    /// Whether the action goes to the authoritative subscriber service rather than a chosen node.
    pub fn is_provisioning(&self) -> bool {
        matches!(self, Action::EditSubscriberProvisioning { .. } | Action::GenerateCck)
    }

    pub fn request_type(&self) -> NetcomRequestType {
        match self {
            Action::ControlLst { .. } => NetcomRequestType::ControlLst,
            Action::EditSubscriberProvisioning { .. } => NetcomRequestType::EditSubscriberProvisioning,
            Action::GenerateCck => NetcomRequestType::GenerateCck,
        }
    }

    pub(crate) fn to_request(&self, handle: u32) -> NetcomRequest {
        match self {
            Action::ControlLst { enter_lst } => NetcomRequest::ControlLst {
                handle,
                enter_lst: *enter_lst,
            },
            Action::EditSubscriberProvisioning { edit } => NetcomRequest::EditSubscriberProvisioning {
                handle,
                edit: edit.clone(),
            },
            Action::GenerateCck => NetcomRequest::GenerateCck { handle },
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logged_form_never_holds_the_key() {
        let key = [0xAB; 16];
        let set = Action::EditSubscriberProvisioning {
            edit: SubscriberProvisioningEdit::SetMsKey {
                issi: 1001,
                key: Some(key),
            },
        };
        let logged = serde_json::to_string(&set).unwrap();
        assert_eq!(
            logged,
            r#"{"type":"edit_subscriber_provisioning","edit":{"SetMsKey":{"issi":1001,"key_set":true}}}"#
        );
        assert!(!format!("{set:?}").contains("171"), "Debug redacts the key too");
        let put = Action::EditSubscriberProvisioning {
            edit: SubscriberProvisioningEdit::PutMs {
                issi: 1001,
                label: None,
                tei: None,
                enabled: true,
                profiles: vec![1],
                aie_alg: None,
                key: Some(key),
            },
        };
        let logged = serde_json::to_string(&put).unwrap();
        assert!(logged.contains(r#""key_set":true"#) && !logged.contains("171"), "{logged}");
        assert!(!format!("{put:?}").contains("171"));
        let wipe = Action::EditSubscriberProvisioning {
            edit: SubscriberProvisioningEdit::SetMsKey { issi: 1001, key: None },
        };
        assert!(serde_json::to_string(&wipe).unwrap().contains(r#""key_set":false"#));
        match set.to_request(7) {
            NetcomRequest::EditSubscriberProvisioning {
                edit: SubscriberProvisioningEdit::SetMsKey { key: Some(sent), .. },
                ..
            } => assert_eq!(sent, key, "the subscriber service gets the key"),
            other => panic!("unexpected {other:?}"),
        }
    }
}
