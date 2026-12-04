//! Owned, demodulated monitor slots.
//!
//! The SDR produces borrowed [`RxSlotBits`] tied to the device. The monitor converts those into
//! owned [`MonSlot`]s immediately, so the rest of the pipeline (dissection and decoding) is
//! independent of the signal source.

use tetra_core::TdmaTime;
use tetra_pdus::phy::traits::rxtx_dev::{RxBurstBits, RxSlotBits};
use tetra_saps::TrainingSequence;

/// Which leg of the carrier a slot was demodulated from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MonDirection {
    /// Infrastructure to radio.
    Downlink,
    /// Radio to infrastructure.
    Uplink,
}

/// One demodulated burst: the training sequence found and the demodulated bits (one bit per byte,
/// still scrambled, exactly as [`RxBurstBits`]). An empty burst with [`TrainingSequence::NotFound`]
/// means nothing was demodulated in that position.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MonBurst {
    pub train_type: TrainingSequence,
    pub bits: Vec<u8>,
}

impl MonBurst {
    fn from_rx(burst: &RxBurstBits<'_>) -> Self {
        Self {
            train_type: burst.train_type,
            bits: burst.bits.to_vec(),
        }
    }

    /// True if a burst was actually demodulated here.
    pub fn is_present(&self) -> bool {
        self.train_type != TrainingSequence::NotFound
    }
}

/// A demodulated slot from one carrier leg at one point in time. Mirrors [`RxSlotBits`] but owns its
/// data, carrying the full slot and both subslots so that uplink subslot bursts are preserved.
#[derive(Debug, Clone, PartialEq)]
pub struct MonSlot {
    /// Index of the monitored carrier, for multi-carrier captures.
    pub carrier: u16,
    pub direction: MonDirection,
    /// Demodulator slot clock, relative to DL acquisition; uplink is already offset by -2.
    /// This is not yet the network frame numbering advertised in MAC-SYNC.
    pub time: TdmaTime,
    pub slot: MonBurst,
    pub subslot1: MonBurst,
    pub subslot2: MonBurst,
}

impl MonSlot {
    pub fn from_rx(carrier: u16, direction: MonDirection, rx: &RxSlotBits<'_>) -> Self {
        Self {
            carrier,
            direction,
            time: rx.time,
            slot: MonBurst::from_rx(&rx.slot),
            subslot1: MonBurst::from_rx(&rx.subslot1),
            subslot2: MonBurst::from_rx(&rx.subslot2),
        }
    }

    /// True if any of the three positions carries a demodulated burst.
    pub fn has_burst(&self) -> bool {
        self.slot.is_present() || self.subslot1.is_present() || self.subslot2.is_present()
    }
}
