//! Foundation types and utilities shared by the BlueStation TETRA stack.
//!
//! This crate depends on no other workspace crate; the protocol crates (`tetra-saps`,
//! `tetra-pdus`, `tetra-entities`, ...) and the binaries build on it.
//!
//! - Bit-level encoding: [`bitbuffer`], [`typed_pdu_fields`], [`pdu_parse_error`]
//! - Addressing and identities: [`address`], [`ssiset`], [`tetra_entities`]
//! - Timing and radio: [`tdma_time`], [`freqs`]
//! - Security: [`security`], [`secret`]
//! - Logging: [`debug`]
//!
//! Commonly used types are re-exported at the crate root.

pub mod address;
pub mod bitbuffer;
pub mod debug;
pub mod dtmf;
pub mod freqs;
pub mod pdu_parse_error;
pub mod secret;
pub mod security;
pub mod ssiset;
pub mod tdma_time;
pub mod tetra_entities;
pub mod typed_pdu_fields;

// Re-export commonly used items
pub use address::*;
pub use bitbuffer::BitBuffer;
pub use pdu_parse_error::PduParseErr;
pub use security::{AieAlg, GckN, SecurityClass};
pub use tdma_time::{SharedTdmaTime, TdmaTime};

/// Git version string, set at compile time
pub const GIT_VERSION: &str = git_version::git_version!(fallback = "unknown");
/// Stack version followed by git version string, e.g., "0.1.0-aabbccdd"
pub const STACK_VERSION: &str = const_format::formatcp!("{}-{}", env!("CARGO_PKG_VERSION"), GIT_VERSION);
