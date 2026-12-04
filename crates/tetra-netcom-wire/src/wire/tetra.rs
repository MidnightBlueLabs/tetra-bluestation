//! Wire forms of TETRA values that the stack represents with its own types.

use bitcode::{Decode, Encode};
use serde::{Deserialize, Serialize};

/// Air interface encryption algorithm (TEA)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Encode, Decode, Serialize, Deserialize)]
pub enum AieAlg {
    /// TEA1
    Tea1,
    /// TEA2
    Tea2,
    /// TEA3
    Tea3,
    /// TEA4
    Tea4,
    /// TEA5
    Tea5,
    /// TEA6
    Tea6,
    /// TEA7
    Tea7,
}

/// TDMA time: timeslot 1-4, frame 1-18, multiframe 1-60, hyperframe 0-0xFFFF
#[derive(Debug, Clone, Copy, PartialEq, Eq, Encode, Decode, Serialize, Deserialize)]
pub struct TdmaTime {
    /// Timeslot, 1-4
    pub t: u8,
    /// Frame, 1-18
    pub f: u8,
    /// Multiframe, 1-60
    pub m: u8,
    /// Hyperframe, 0-0xFFFF
    pub h: u16,
}
