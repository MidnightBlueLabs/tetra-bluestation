//! TMV-SAP: between the upper MAC (UMAC) and the lower MAC (LMAC), clause 23.2.1.
//!
//! The TMV-SAP is a virtual SAP inside the MAC that lets the standard describe the MAC with
//! primitives and logical channels (clause 19.2.1). Choosing a [`LogicalChannel`] selects the
//! channel coding in the lower MAC (clause 8). The lower MAC transfers MAC blocks in physical
//! layer bursts, calculates the CRC, applies FEC, interleaving and scrambling, and reports
//! transfer exceptions to the upper MAC.
//!
//! The MAC block is the SDU of the upper MAC, as type-1 bits. Its size must equal the SDU size of
//! the logical channel used, so the upper MAC fills it up with Null PDUs and fill bits where
//! needed (clause 23.2.1).
//!
//! | Primitive | Type | Direction | Routed |
//! | --- | --- | --- | --- |
//! | TMV-UNITDATA request | [`TmvUnitdataReqSlot`], one per timeslot | UMAC to LMAC | yes |
//! | TMV-UNITDATA indication | [`TmvUnitdataInd`] | LMAC to UMAC | yes |
//! | TMV-CONFIGURE request | [`TmvConfigureReq`] | UMAC to LMAC | yes |
//! | TMV-CONFIGURE confirm | [`TmvConfigureConf`] | LMAC to UMAC | yes |
//!
//! The standard allows several TMV-UNITDATA request primitives for one slot (clause 23.2.1,
//! note 1). The stack instead sends one [`TmvUnitdataReqSlot`] with all blocks of the timeslot.

pub mod enums;

use crate::PhyBlockNum;
use crate::{PhysicalChannel, Todo};
use tetra_core::{BitBuffer, TdmaTime};

use crate::tmv::enums::logical_chans::LogicalChannel;

/// The TMV-UNITDATA request primitive shall be used to request the lower MAC to transmit a MAC block
#[derive(Debug, Clone)]
pub struct TmvUnitdataReq {
    /// The MAC block to transmit, as type-1 bits.
    pub mac_block: BitBuffer,
    /// Logical channel that selects the channel coding.
    pub logical_channel: LogicalChannel,
    /// Scrambling code to scramble the block with (clause 20.2.4.62).
    pub scrambling_code: u32,
}

/// TMV-UNITDATA request for a complete timeslot: the MAC blocks the LMAC encodes into one
/// downlink burst. Custom; the standard sends one primitive per MAC block.
#[derive(Debug, Clone)]
pub struct TmvUnitdataReqSlot {
    /// Timeslot at which this block is to be transmitted
    pub ts: TdmaTime,
    /// Uplink physical channel type of this timeslot. The LMAC uses it to choose the logical
    /// channel of the uplink blocks it receives on this timeslot.
    pub ul_phy_chan: PhysicalChannel,

    /// First MAC block in this timeslot. May be received from LLC
    /// If none was received, UMAC auto-generates a SYNC SB1 broadcast block
    /// Can either fill a subslot or a full slot, depending on logical channel
    pub blk1: Option<TmvUnitdataReq>,

    /// Second MAC block, if blk1 is half-slot. May be received from LLC
    /// If none was received, UMAC auto-generates a SYSINFO block
    /// Can only be present if blk1 is not a full slot
    pub blk2: Option<TmvUnitdataReq>,

    /// The BBK block. We might consider letting the LMAC generate this automatically.
    pub bbk: Option<TmvUnitdataReq>,
}

/// The TMV-UNITDATA indication primitive shall be used by the lower MAC to deliver a received MAC block;
#[derive(Debug, Clone)]
pub struct TmvUnitdataInd {
    /// The received MAC block, as type-1 bits.
    pub pdu: BitBuffer,

    /// While not in the spec, the Umac needs to know which block this is.
    /// For instance, in order to determine the owner of a UL halfslot containing a MAC-FRAG (which doesn't contain an SSI field)
    pub block_num: PhyBlockNum,

    /// Logical channel the block was decoded as.
    pub logical_channel: LogicalChannel,

    /// If a CRC is present on this message type, holds whether it matched the expected value
    pub crc_pass: Option<bool>,
    /// Scrambling code the block was descrambled with.
    pub scrambling_code: u32,
}

/// Clause 23.2.1
/// The TMV-CONFIGURE primitive shall be used to provide the lower MAC with information about the configuration
/// of the channel or about the format of a received slot.
///
/// Every field is optional; the LMAC changes only the settings that are present. The parameters
/// are listed in table 23.3.
#[derive(Debug, Clone, Default)]
pub struct TmvConfigureReq {
    // pub channel_info: Option<Todo>,
    /// Received from umac upon change of network information
    pub scrambling_code: Option<u32>,
    // Energy economy or part-time reception or napping information
    // pub energy_economy_info: Option<Todo>,
    /// Signalling or traffic mode: true when the channel is in traffic mode.
    pub is_traffic: Option<bool>,
    /// Used by Umac to signal Lmac that the second half of the slot is stolen
    pub blk2_stolen: Option<bool>,
    /// TCH type and interleaving depth.
    pub tch_type_and_interleaving_depth: Option<Todo>,
    // pub monitoring_pattern_info: Option<Todo>,
    /// NOTE time not usually passed down but convenient for detecting fr18 etc.
    pub time: Option<TdmaTime>,
}

/// TMV-CONFIGURE confirm (table 23.3).
#[derive(Debug, Clone)]
pub struct TmvConfigureConf {
    /// Information about the channel.
    pub channel_info: Todo,
}
