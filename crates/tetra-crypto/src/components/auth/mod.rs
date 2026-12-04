//! Air interface authentication (TS 100 392-7 clause 4.1) with the TAA1 algorithm set.
//!
//! - [`keys`]: the authentication key K and the session keys KS and KS'.
//! - [`funcs`]: response and derived cipher key computation, and building the
//!   "Authentication downlink" element of a class 3 registration.
//! - [`keystore`]: a store of authentication keys that hands out session keys only.
//!
//! The protocol state machine lives in the MM entity of `tetra-entities`
//! (`mm/components/auth_flow.rs`).

pub mod funcs;
pub mod keys;
pub mod keystore;

/// T354, authentication protocol timer: 30 seconds (TS 100 392-7 annex C.1). Started when an
/// authentication challenge is sent or received. On expiry both parties revert to the state
/// before the challenge (clause 4.4.2.0).
pub const TIMER_T354_SECONDS: u32 = 30;
