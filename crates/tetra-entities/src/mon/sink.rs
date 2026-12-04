//! Sink entity for the monitor decode stack.
//!
//! The decode LMAC forwards decoded blocks up towards the upper MAC. In the decode-only monitor
//! there is no upper MAC yet, so [`MonSink`] stands in its place: it absorbs those primitives
//! (keeping the message router from warning about a missing entity), logs the decoded logical
//! channels, and buffers the blocks so the [`super::MonitorDriver`] can write them to a pcap.

use tetra_core::tetra_entities::TetraEntity;
use tetra_saps::tmv::TmvUnitdataInd;
use tetra_saps::{SapMsg, SapMsgInner};

use crate::{MessageQueue, TetraEntityTrait};

/// Absorbs, logs and buffers decoded primitives arriving at a given entity (typically the upper MAC).
pub struct MonSink {
    component: TetraEntity,
    decoded: u64,
    pending: Vec<TmvUnitdataInd>,
}

impl MonSink {
    pub fn new(component: TetraEntity) -> Self {
        Self {
            component,
            decoded: 0,
            pending: Vec::new(),
        }
    }

    /// Number of decoded blocks seen so far.
    pub fn decoded_count(&self) -> u64 {
        self.decoded
    }

    /// Takes the blocks decoded since the previous call, in arrival order.
    pub fn take_decoded(&mut self) -> Vec<TmvUnitdataInd> {
        std::mem::take(&mut self.pending)
    }
}

impl TetraEntityTrait for MonSink {
    fn entity(&self) -> TetraEntity {
        self.component
    }

    fn rx_prim(&mut self, _queue: &mut MessageQueue, message: SapMsg) {
        if let SapMsgInner::TmvUnitdataInd(prim) = message.msg {
            self.decoded += 1;
            tracing::info!(
                "decoded {:?} block ({} bits{})",
                prim.logical_channel,
                prim.pdu.get_len(),
                match prim.crc_pass {
                    Some(true) => {
                        ", crc ok"
                    }
                    Some(false) => {
                        ", crc fail"
                    }
                    None => {
                        ""
                    }
                }
            );
            self.pending.push(prim);
        }
    }
}
