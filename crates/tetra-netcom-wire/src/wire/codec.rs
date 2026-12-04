//! The frame format: every WebSocket binary message carries exactly one bitcode-encoded
//! [`NetcomMessage`].

use bitcode::{Decode, Encode};
use serde::{Deserialize, Serialize};

use super::request::NetcomRequest;
use super::response::NetcomResponse;
use super::telemetry::TelemetryEvent;

/// Everything two netcom nodes exchange. Requests and responses flow in both
/// directions; an incoming response always answers a request the receiver sent.
#[derive(Debug, Clone, Encode, Decode, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum NetcomMessage {
    /// A request the receiver must answer with exactly one response
    Request(NetcomRequest),
    /// The answer to a request the receiver sent earlier
    Response(NetcomResponse),
    /// A telemetry event the receiver subscribed to
    Telemetry(TelemetryEvent),
}

/// Encodes a message into the payload of one WebSocket binary message.
pub fn encode(msg: &NetcomMessage) -> Vec<u8> {
    bitcode::encode(msg)
}

/// Decodes the payload of one WebSocket binary message. Fails if the frame is not a valid
/// encoding of a [`NetcomMessage`].
pub fn decode(frame: &[u8]) -> Result<NetcomMessage, bitcode::Error> {
    bitcode::decode(frame)
}
