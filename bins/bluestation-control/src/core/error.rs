use tetra_netcom::protocols::netcom::request::NetcomRequestType;

use crate::core::identity::NodeKey;

/// Why the core refused or could not complete an operation.
#[derive(Debug, Clone, PartialEq)]
pub enum ControlError {
    UnknownNode(NodeKey),
    NotConnected(NodeKey),
    /// The node is connected but has not reported its capabilities yet
    NotIdentified(NodeKey),
    /// The node does not allow us this request
    NotAllowed(NetcomRequestType),
    /// Too many requests are queued for the node
    Busy,
    /// The command could not be logged, so it was not sent
    StoreUnavailable(String),
    Timeout,
    Disconnected,
    /// No single subscriber service to manage the subscriber provisioning at
    NoProvisioningAuthority(String),
}

impl std::fmt::Display for ControlError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ControlError::UnknownNode(k) => write!(f, "unknown node '{k}'"),
            ControlError::NotConnected(k) => write!(f, "node '{k}' is not connected"),
            ControlError::NotIdentified(k) => write!(f, "node '{k}' has not reported its capabilities yet"),
            ControlError::NotAllowed(r) => write!(f, "the node does not allow {r:?}"),
            ControlError::Busy => write!(f, "too many requests queued for the node"),
            ControlError::StoreUnavailable(e) => write!(f, "command log unavailable, command not sent: {e}"),
            ControlError::Timeout => write!(f, "no response in time"),
            ControlError::Disconnected => write!(f, "the node disconnected"),
            ControlError::NoProvisioningAuthority(reason) => f.write_str(reason),
        }
    }
}

impl std::error::Error for ControlError {}
