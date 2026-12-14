//! Netcom: requests, responses and telemetry between nodes. The wire types and the
//! protocol version live in `tetra-netcom-wire` and are re-exported here; this module adds
//! what depends on the stack, such as conversions to and from stack types.

pub use tetra_netcom_wire::authorization::{NetcomAuthorization, NetcomServiceUsage};
pub use tetra_netcom_wire::{NETCOM_SUBPROTOCOL, custom, request, response, telemetry, tetra};

pub mod codec;
pub mod convert;
pub mod node;
pub mod subscriber_provisioning;
pub mod subscriber_service;

/// HTTP path on which a Netcom client authenticates and is handed its WebSocket endpoint
pub const NETCOM_ENDPOINT_PATH: &str = "/netcom/";
