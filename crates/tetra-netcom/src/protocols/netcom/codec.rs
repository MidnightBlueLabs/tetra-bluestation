//! Codec for [`NetcomMessage`]s, the frames of a Netcom connection.

pub use tetra_netcom_wire::codec::NetcomMessage;

use crate::transports::NetworkError;

/// Codec using bitcode for serialization.
#[derive(Default)]
pub struct ControlCodecBitcode;

impl ControlCodecBitcode {
    pub fn encode(&self, msg: &NetcomMessage) -> Vec<u8> {
        tetra_netcom_wire::codec::encode(msg)
    }

    pub fn decode(&self, payload: &[u8]) -> Result<NetcomMessage, NetworkError> {
        tetra_netcom_wire::codec::decode(payload).map_err(|e| NetworkError::SerializationError(format!("decode: {}", e)))
    }
}
