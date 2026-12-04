//! Node identity and capabilities, exchanged with `GetCapabilities`.

use std::collections::HashSet;
use std::sync::OnceLock;

pub use tetra_netcom_wire::node::{NodeCapabilities, NodeType};

use crate::protocols::netcom::NetcomAuthorization;
use crate::protocols::netcom::request::NetcomRequestType;
use crate::protocols::netcom::telemetry::TelemetryEventType;

/// What a node, or one of its connection roles, supports. Turned into the
/// [`NodeCapabilities`] for a peer by filtering on the peer's authorizations.
#[derive(Debug, Clone)]
pub struct NodeProfile {
    pub node_type: NodeType,
    pub supported_requests: Vec<NetcomRequestType>,
    pub supported_telemetry: Vec<TelemetryEventType>,
}

impl NodeProfile {
    pub fn supports(&self, request: NetcomRequestType) -> bool {
        self.supported_requests.contains(&request)
    }

    pub fn supports_telemetry(&self, kind: TelemetryEventType) -> bool {
        self.supported_telemetry.contains(&kind)
    }

    /// Capabilities as seen by a peer holding the given authorizations.
    pub fn capabilities_for(&self, peer_authorizations: &HashSet<NetcomAuthorization>) -> NodeCapabilities {
        let authorized = |auth: Option<NetcomAuthorization>| auth.is_none_or(|a| peer_authorizations.contains(&a));
        let telemetry_allowed = peer_authorizations.contains(&NetcomAuthorization::Telemetry);
        NodeCapabilities {
            node_type: self.node_type,
            version: tetra_core::STACK_VERSION.to_string(),
            boot_id: boot_id(),
            allowed_requests: self
                .supported_requests
                .iter()
                .copied()
                .filter(|r| authorized(r.authorization()))
                .collect(),
            allowed_telemetry: if telemetry_allowed {
                self.supported_telemetry.clone()
            } else {
                Vec::new()
            },
        }
    }
}

/// Random identifier of this process, fixed for its lifetime.
pub fn boot_id() -> u64 {
    static BOOT_ID: OnceLock<u64> = OnceLock::new();
    *BOOT_ID.get_or_init(|| uuid::Uuid::new_v4().as_u64_pair().0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_capabilities_are_filtered_by_peer_authorizations() {
        let profile = NodeProfile {
            node_type: NodeType::BaseStation,
            supported_requests: vec![
                NetcomRequestType::GetCapabilities,
                NetcomRequestType::SendSds,
                NetcomRequestType::GetCallStates,
            ],
            supported_telemetry: vec![TelemetryEventType::CallState],
        };

        let caps = profile.capabilities_for(&HashSet::from([NetcomAuthorization::ControlSendSds]));
        assert_eq!(caps.node_type, NodeType::BaseStation);
        assert_eq!(
            caps.allowed_requests,
            vec![NetcomRequestType::GetCapabilities, NetcomRequestType::SendSds]
        );
        assert!(caps.allowed_telemetry.is_empty());
        assert_eq!(caps.boot_id, boot_id());

        let caps = profile.capabilities_for(&HashSet::from([NetcomAuthorization::Telemetry]));
        assert_eq!(
            caps.allowed_requests,
            vec![NetcomRequestType::GetCapabilities, NetcomRequestType::GetCallStates]
        );
        assert_eq!(caps.allowed_telemetry, vec![TelemetryEventType::CallState]);
    }
}
