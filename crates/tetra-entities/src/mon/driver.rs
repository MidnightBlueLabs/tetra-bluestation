//! Monitor driver: pulls demodulated slots from a source, dispatches each slot to the decode stack
//! for its direction, and optionally writes the decoded Type-1 blocks to a Wireshark pcap.
//!
//! Unlike the base-station [`crate::MessageRouter::run_stack`], the monitor is not self-clocked: it
//! has no transmit and recovers timing from the demodulated downlink. It therefore pumps each
//! router event-driven, one received slot at a time.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::SystemTime;

use as_any::Downcast;
use tetra_core::tetra_entities::TetraEntity;

use crate::MessageRouter;

use super::dissect;
use super::pcap::PcapWriter;
use super::sink::MonSink;
use super::slot::{MonDirection, MonSlot};
use super::source::MonRxSource;
use super::type1::Type1Record;

/// Drives monitor decoding from a slot source into per-direction decode stacks.
pub struct MonitorDriver {
    source: Box<dyn MonRxSource>,
    pcap: Option<PcapWriter>,
    /// Downlink decode stack (MS-style), if downlink decoding is enabled.
    dl_router: Option<MessageRouter>,
    /// Uplink decode stack (BS-style), if uplink decoding is enabled.
    ul_router: Option<MessageRouter>,
    scrambling_code: u32,
}

impl MonitorDriver {
    pub fn new(source: Box<dyn MonRxSource>, scrambling_code: u32) -> Self {
        Self {
            source,
            pcap: None,
            dl_router: None,
            ul_router: None,
            scrambling_code,
        }
    }

    /// Writes every decoded block to `pcap`. Requires a [`MonSink`] in place of the upper MAC of
    /// each decode stack; blocks are only recorded for directions that are decoded.
    pub fn with_pcap(mut self, pcap: PcapWriter) -> Self {
        self.pcap = Some(pcap);
        self
    }

    pub fn with_dl_router(mut self, router: MessageRouter) -> Self {
        self.dl_router = Some(router);
        self
    }

    pub fn with_ul_router(mut self, router: MessageRouter) -> Self {
        self.ul_router = Some(router);
        self
    }

    /// Access to the downlink decode stack, for inspection in tests and tooling.
    pub fn dl_router_mut(&mut self) -> Option<&mut MessageRouter> {
        self.dl_router.as_mut()
    }

    /// Access to the uplink decode stack, for inspection in tests and tooling.
    pub fn ul_router_mut(&mut self) -> Option<&mut MessageRouter> {
        self.ul_router.as_mut()
    }

    /// Runs until the source is exhausted or `running` is cleared. Reports source and pcap
    /// errors to the caller so a failed recording cannot look like a successful session.
    pub fn run(&mut self, running: Option<Arc<AtomicBool>>) -> std::io::Result<()> {
        let result = loop {
            if let Some(flag) = &running {
                if !flag.load(Ordering::Relaxed) {
                    tracing::info!("MonitorDriver: stop requested");
                    break Ok(());
                }
            }

            let batch = match self.source.next_batch_interruptible(running.as_deref()) {
                Ok(Some(batch)) => batch,
                Ok(None) => {
                    tracing::info!("MonitorDriver: end of input");
                    break Ok(());
                }
                Err(e)
                    if e.kind() == std::io::ErrorKind::Interrupted
                        && running.as_ref().is_some_and(|flag| !flag.load(Ordering::Relaxed)) =>
                {
                    tracing::info!("MonitorDriver: stop requested");
                    break Ok(());
                }
                Err(e) => {
                    break Err(e);
                }
            };

            if let Err(e) = self.process_batch(&batch) {
                break Err(e);
            }
        };

        if let Some(pcap) = &mut self.pcap {
            pcap.flush()?;
        }
        result
    }

    fn process_batch(&mut self, batch: &[MonSlot]) -> std::io::Result<()> {
        let received_at = SystemTime::now();
        let mut wrote = false;
        for slot in batch {
            if !slot.has_burst() {
                continue;
            }

            // The stack's custom log formatter prints event fields, not span context.
            tracing::info!(ts = %slot.time, direction = ?slot.direction, carrier = slot.carrier, "received monitor slot");

            let router = match slot.direction {
                MonDirection::Downlink => {
                    let Some(router) = &mut self.dl_router else { continue };
                    dissect::dispatch_dl_slot(router, slot, self.scrambling_code);
                    router
                }
                MonDirection::Uplink => {
                    let Some(router) = &mut self.ul_router else { continue };
                    dissect::dispatch_ul_slot(router, slot);
                    router
                }
            };

            // Drain even without a pcap so the sink does not accumulate blocks.
            let decoded = take_sink_decoded(router);
            if let Some(pcap) = &mut self.pcap {
                for prim in decoded {
                    let record = Type1Record::from_tmv_ind(slot.direction, slot.time, prim);
                    pcap.write_datagram(&record.encode_tbsw(), received_at)?;
                    wrote = true;
                }
            }
        }
        // Flush per timeslot so the file stays usable while monitoring and after an abort.
        if wrote {
            if let Some(pcap) = &mut self.pcap {
                pcap.flush()?;
            }
        }
        Ok(())
    }
}

fn take_sink_decoded(router: &mut MessageRouter) -> Vec<tetra_saps::tmv::TmvUnitdataInd> {
    router
        .get_entity(TetraEntity::Umac)
        .and_then(|entity| entity.downcast_mut::<MonSink>())
        .map(MonSink::take_decoded)
        .unwrap_or_default()
}
