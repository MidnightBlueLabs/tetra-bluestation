//! TP-SAP: between the lower MAC (LMAC) and the physical layer (PHY).
//!
//! Clause 19.2.1 only says that the TP-SAP exchanges pre-formed subslots and blocks with a burst
//! type indication (see clause 9); the standard defines no primitives for it. The stack
//! exchanges the blocks of one burst as type-5 bits, that is, after channel coding and
//! scrambling (clause 8):
//!
//! - [`TpUnitdataInd`]: PHY to LMAC, one received block;
//! - [`TpUnitdataReqSlot`]: LMAC to PHY, the blocks of one downlink timeslot.
//!
//! Both are routed.

use crate::{BurstType, PhyBlockNum, PhyBlockType, TrainingSequence};
use tetra_core::BitBuffer;

/// A block received by the PHY, passed to the LMAC for decoding.
#[derive(Debug, Clone)]
pub struct TpUnitdataInd {
    /// Training sequence detected in the burst.
    pub train_type: TrainingSequence,
    /// Type of the received burst.
    pub burst_type: BurstType,
    /// Which block of the burst this is.
    pub block_type: PhyBlockType,
    /// Undefined for BBK. For all others: [ Block1 | Block2 | Both ]
    pub block_num: PhyBlockNum,
    /// Type-5 bits of the block.
    pub block: BitBuffer,
}

/// The blocks of one timeslot that the LMAC passes to the PHY for transmission.
#[derive(Debug, Clone)]
pub struct TpUnitdataReqSlot {
    /// Training sequence to put in the burst.
    pub train_type: TrainingSequence,
    /// Type of burst to build.
    pub burst_type: BurstType,
    /// Type-5 bits of the broadcast block (AACH).
    pub bbk: Option<BitBuffer>,
    /// Type-5 bits of the first block, or of the full slot.
    pub blk1: Option<BitBuffer>,
    /// Type-5 bits of the second block.
    pub blk2: Option<BitBuffer>,
}
