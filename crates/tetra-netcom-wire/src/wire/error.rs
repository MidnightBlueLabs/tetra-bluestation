//! Errors returned in a generic error response.

use bitcode::{Decode, Encode};
use serde::{Deserialize, Serialize};

/// Error category carried by a [`NetcomResponse::Error`](super::response::NetcomResponse::Error).
#[derive(Debug, Clone, PartialEq, Eq, Encode, Decode, Serialize, Deserialize)]
pub enum NetErrorType {
    /// The endpoint is not authorized to issue this command.
    Unauthorized,

    /// The command was not recognized
    InvalidCommand(String),

    /// One of the command's argument was malformed or invalid in this context
    InvalidArgument(String),

    /// No answer arrived before the correlation entry expired.
    Timeout,

    /// No peer or entity able to serve the request was reachable.
    Unavailable(String),
}
