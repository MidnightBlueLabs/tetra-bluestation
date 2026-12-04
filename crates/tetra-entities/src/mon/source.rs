//! Sources of demodulated monitor slots.
//!
//! A [`MonRxSource`] yields batches of [`MonSlot`]s, one batch per timeslot. [`SdrMonSource`] pulls
//! live demodulated slots from the SDR.

use std::io;
use std::sync::atomic::{AtomicBool, Ordering};

use tetra_pdus::phy::traits::rxtx_dev::{RxTxDev, RxTxDevError, TxSlotBits};

use super::slot::{MonDirection, MonSlot};

/// A source of demodulated monitor slots.
pub trait MonRxSource {
    /// Returns the next batch of slots (one entry per carrier leg for one timeslot), or None when
    /// the source is exhausted. A live SDR source never returns None.
    fn next_batch(&mut self) -> io::Result<Option<Vec<MonSlot>>>;

    fn next_batch_interruptible(&mut self, running: Option<&AtomicBool>) -> io::Result<Option<Vec<MonSlot>>> {
        if running.is_some_and(|flag| !flag.load(Ordering::Relaxed)) {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "monitor stopped"));
        }
        self.next_batch()
    }
}

/// Pulls demodulated slots from an SDR device running in monitor mode.
///
/// Each `rxtx_timeslot` call returns, per monitored carrier, a downlink slot followed by its
/// uplink slot (matching `RxDsp::take_slot_bits`). Those borrowed slots are copied into owned
/// [`MonSlot`]s before the next call reuses the device buffers.
pub struct SdrMonSource<D: RxTxDev> {
    dev: D,
}

impl<D: RxTxDev> SdrMonSource<D> {
    pub fn new(dev: D) -> Self {
        Self { dev }
    }
}

impl<D: RxTxDev> MonRxSource for SdrMonSource<D> {
    fn next_batch(&mut self) -> io::Result<Option<Vec<MonSlot>>> {
        self.next_batch_interruptible(None)
    }

    fn next_batch_interruptible(&mut self, running: Option<&AtomicBool>) -> io::Result<Option<Vec<MonSlot>>> {
        // Monitor mode never transmits.
        let rx = self
            .dev
            .rxtx_timeslot_interruptible(&[] as &[TxSlotBits], running)
            .map_err(|e| match e {
                RxTxDevError::Cancelled => io::Error::new(io::ErrorKind::Interrupted, "monitor stopped"),
                RxTxDevError::RxNoProgress => io::Error::new(io::ErrorKind::TimedOut, "SDR supplied no samples for 5 seconds"),
                _ => io::Error::other(format!("SDR receive error: {e:?}")),
            })?;

        let mut batch = Vec::new();
        for (i, slot) in rx.iter().enumerate() {
            let Some(slot) = slot else { continue };
            // Interleaving is [dl, ul] per carrier.
            let carrier = (i / 2) as u16;
            let direction = if i % 2 == 0 { MonDirection::Downlink } else { MonDirection::Uplink };
            batch.push(MonSlot::from_rx(carrier, direction, slot));
        }
        Ok(Some(batch))
    }
}
