//! [`GlobalState`]: the downlink TDMA time, and whether the cell offers system-wide services or
//! runs in local site trunking (LST).

use tetra_core::{SharedTdmaTime, TdmaTime};

#[derive(Debug, Default)]
pub struct GlobalState {
    /// Current downlink TDMA time, advanced by the router after each tick.
    pub dl_time: TdmaTime,
    /// Copy of `dl_time` readable outside the stack thread, kept in sync by `StackState::set_dl_time`.
    pub dl_time_mirror: Option<SharedTdmaTime>,
    /// Backhaul/network connection to SwMI (e.g., Brew/TetraPack). False -> fallback mode.
    pub network_connected: bool,
    /// Set to True if SwMI sent command to enter LST
    pub swmi_override_to_lst: bool,
}
