//! Outbound connections: the [`NetworkTransport`] trait for a connection to one remote
//! endpoint, its WebSocket implementation, and a mock for tests.

pub mod mock;
pub mod websocket;

/// A connection to one remote endpoint, which its owner reconnects when it is lost.
pub trait NetworkTransport: Send {
    /// Connect or reconnect the transport. Destroys any existing connection.
    fn connect(&mut self) -> Result<(), NetworkError>;

    /// Send one message.
    fn send(&mut self, payload: &[u8]) -> Result<(), NetworkError>;

    /// The messages received since the last call, waiting at most briefly for any.
    fn receive(&mut self) -> Vec<Vec<u8>>;

    /// Close the connection cleanly, so that the peer sees it closed rather than dropped.
    fn disconnect(&mut self);

    fn is_connected(&self) -> bool;

    /// `host:port` of the endpoint
    fn get_endpoint_str(&self) -> String;

    /// Why the transport dropped the connection by itself (closed by the peer, heartbeat
    /// timeout, read error), for its owner to report. Taken once, after `is_connected` turned
    /// false; None if the owner disconnected or the transport cannot tell.
    fn take_disconnect_reason(&mut self) -> Option<String> {
        None
    }
}

/// Network-related errors
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NetworkError {
    ConnectionFailed(String),
    SendFailed(String),
    SerializationError(String),
    /// The server refused the WebSocket subprotocol; `remote` is the one it expects, if it said so.
    SubprotocolMismatch {
        remote: Option<String>,
    },
}

impl std::fmt::Display for NetworkError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NetworkError::ConnectionFailed(msg) => f.write_str(msg),
            NetworkError::SendFailed(msg) => write!(f, "send failed: {}", msg),
            NetworkError::SerializationError(msg) => write!(f, "serialization error: {}", msg),
            NetworkError::SubprotocolMismatch { remote } => {
                write!(
                    f,
                    "subprotocol refused, remote expects {}",
                    remote.as_deref().unwrap_or("an unknown one")
                )
            }
        }
    }
}

impl std::error::Error for NetworkError {}
