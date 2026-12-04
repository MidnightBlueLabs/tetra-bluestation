//! Enable and disable of an MS's equipment and/or subscription (TS 100 392-7 clause 5).
//!
//! Not implemented. This module only holds timer T355, as a starting point. The D-DISABLE,
//! D-ENABLE and U-DISABLE STATUS PDUs are in [`crate::pdus`], but neither this crate nor the
//! base station runs the enable/disable protocol.

/// T355, disable control timer. The standard requires at least 30 seconds (TS 100 392-7
/// annex C.4).
pub const TIMER_T355_SECONDS: u32 = 60;
