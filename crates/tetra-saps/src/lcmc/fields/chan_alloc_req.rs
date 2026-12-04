//! Channel allocation requests from the CMCE to the MAC.

use crate::Todo;
use crate::lcmc::enums::{alloc_type::ChanAllocType, ul_dl_assignment::UlDlAssignment};

/// Custom: a channel allocation that the CMCE asks the MAC to send together with a PDU, as the
/// channel allocation element of the MAC-RESOURCE PDU (clause 21.5.2).
///
/// When the PDU is sent by stealing from a traffic channel, the MAC only uses it to choose the
/// timeslot to steal from.
#[derive(Debug, Clone)]
pub struct CmceChanAllocReq {
    /// Set for new allocation, None for QuitAndGo
    ///
    /// The usage marker that the MAC puts in the MAC-RESOURCE PDU.
    pub usage: Option<u8>,
    /// Carrier frequency; by default, uses self
    pub carrier: Option<Todo>,
    /// Bitmap of slots to use.
    ///
    /// Index 0 is timeslot 1.
    pub timeslots: [bool; 4],
    /// Alloc type.
    /// Additional: new allocation.
    /// Replace: update existing allocation, or create if it does not exist.
    /// QuitAndGo: remove existing allocation.
    pub alloc_type: ChanAllocType,
    /// Up/downlink assigned.
    pub ul_dl_assigned: UlDlAssignment,
}
