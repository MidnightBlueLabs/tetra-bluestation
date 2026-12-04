//! CMCE PDUs for circuit mode call control and short data service (SDS), EN 300 392-2 clause 14.

pub mod enums;
pub mod fields;
pub mod pdus;

/// Call ID as allocated by CMCE
pub type CallId = u16;
