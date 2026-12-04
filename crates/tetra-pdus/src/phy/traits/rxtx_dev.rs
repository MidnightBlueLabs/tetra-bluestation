use std::sync::atomic::{AtomicBool, Ordering};
use tetra_core::TdmaTime;
use tetra_saps::TrainingSequence;

/// Errors from an [`RxTxDev`].
#[derive(Debug, PartialEq, Clone)]
pub enum RxTxDevError {
    RxEndOfData,
    /// A device read, write or clock query failed, or RX or TX is disabled.
    RxReadError,
    /// The driver reported a fatal stream error, with its code and message.
    RxStreamError {
        code: i32,
        message: String,
    },
    /// The device supplied no samples within the no-progress timeout.
    RxNoProgress,
    /// The `running` flag passed to [`RxTxDev::rxtx_timeslot_interruptible`] was cleared.
    Cancelled,
}

/// One received burst, one bit per byte.
#[derive(Debug, Default)]
pub struct RxBurstBits<'a> {
    /// Detected training sequence, `NotFound` if no burst was detected
    pub train_type: TrainingSequence,
    /// Burst bits
    pub bits: &'a [u8],
}

/// Bursts received in one timeslot, borrowed from the device until the next call.
#[derive(Debug, Default)]
pub struct RxSlotBits<'a> {
    /// Number of slot received
    pub time: TdmaTime,
    /// Burst received in full slot
    pub slot: RxBurstBits<'a>,
    /// Burst received in subslot 1
    pub subslot1: RxBurstBits<'a>,
    /// Burst received in subslot 2
    pub subslot2: RxBurstBits<'a>,
}

/// A timeslot to transmit, one bit per byte.
#[derive(Debug, Default)]
pub struct TxSlotBits<'a> {
    /// Number of slot to transmit
    pub time: TdmaTime,
    /// Burst to transmit in full slot
    pub slot: Option<&'a [u8]>,
    // /// Burst to transmit in subslot 1
    // pub subslot1: Option<&'a [u8]>,
    // /// Burst to transmit in subslot 2
    // pub subslot2: Option<&'a [u8]>,
}

/// Trait for RX/TX devices that work with full slots.
pub trait RxTxDev {
    /// Transmits `tx_slot` and returns the slots received meanwhile. Blocks until the
    /// device has processed one timeslot, which paces the stack. What each returned entry
    /// stands for depends on the device and its mode.
    fn rxtx_timeslot(&mut self, tx_slot: &[TxSlotBits]) -> Result<Vec<Option<RxSlotBits<'_>>>, RxTxDevError>;

    /// Blocking devices should also check this flag inside their receive loops.
    fn rxtx_timeslot_interruptible(
        &mut self,
        tx_slot: &[TxSlotBits],
        running: Option<&AtomicBool>,
    ) -> Result<Vec<Option<RxSlotBits<'_>>>, RxTxDevError> {
        if running.is_some_and(|flag| !flag.load(Ordering::Relaxed)) {
            return Err(RxTxDevError::Cancelled);
        }
        self.rxtx_timeslot(tx_slot)
    }
}
