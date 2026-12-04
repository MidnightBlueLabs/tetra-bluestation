//! Node identity and capabilities, exchanged with `GetCapabilities`.

use bitcode::{Decode, Encode};
use serde::{Deserialize, Serialize};

use super::request::NetcomRequestType;
use super::telemetry::TelemetryEventType;

/// The role of a node in a netcom network.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Encode, Decode, Serialize, Deserialize)]
pub enum NodeType {
    /// A base station (`bluestation-bs` or `bluestation-bs-virtual`)
    BaseStation,
    /// `bluestation-subscriber-service`
    SubscriberService,
    /// `bluestation-control`
    Control,
    /// `bluestation-network-core`
    NetworkCore,
}

/// Answer to `GetCapabilities`: who the node is, and what the asking peer may use.
#[derive(Debug, Clone, PartialEq, Encode, Decode, Serialize, Deserialize)]
pub struct NodeCapabilities {
    /// The role of the node
    pub node_type: NodeType,
    /// Software version of the node
    pub version: String,
    /// Random per process start, so a peer can tell a restarted node from a reconnect
    pub boot_id: u64,
    /// Requests the node supports and the asking peer is authorized for
    pub allowed_requests: Vec<NetcomRequestType>,
    /// Telemetry the node produces and the asking peer is authorized to subscribe to
    pub allowed_telemetry: Vec<TelemetryEventType>,
}
