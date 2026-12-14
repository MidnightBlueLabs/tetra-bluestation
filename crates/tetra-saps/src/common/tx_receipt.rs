//! Transmit receipts, which report the fate of a PDU back to the entity that sent it.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

/// Lifetime shared by transmissions that become invalid together, such as a call's D-INFOs.
#[derive(Debug, Clone, Default)]
pub struct TxLifetime(Arc<AtomicBool>);

impl TxLifetime {
    /// Permanently invalidate this lifetime, including requests already buffered in lower layers.
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Release);
    }

    fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}

/// The states a transmit receipt can be in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TxState {
    /// Message is queued but not yet sent over the air.
    Pending = 0,
    /// MAC layer had to discard this message
    Discarded = 1,
    /// MAC layer has sent the PDU over the air.
    Transmitted = 2,
    /// Message was transmitted but acknowledgement never came
    Lost = 3,
    /// The remote side has acknowledged receipt.
    Acknowledged = 4,
}

impl TxState {
    fn from_raw(v: u8) -> Self {
        match v {
            0 => Self::Pending,
            1 => Self::Discarded,
            2 => Self::Transmitted,
            3 => Self::Lost,
            _ => Self::Acknowledged,
        }
    }
}

#[derive(Debug)]
struct TxStatus {
    state: AtomicU8,
    transmitted: AtomicBool,
    cancelled: AtomicBool,
}

/// A transmit receipt kept by the originator (e.g. CMCE) to query whether the
/// message was sent and/or acknowledged.
///
/// The originator keeps one clone and puts another in the primitive that carries the PDU down
/// through LLC and MAC. All clones share one state. These layers call the `mark_*` methods to
/// drive the state transitions, which the originator observes through the getters.
/// A scoped receipt also shares its originator's lifetime: cancellation stops lower-layer
/// delivery and retransmission, and resetting the receipt never revives that lifetime.
/// Transmission history survives an attempt reset, so a queued or discarded retry does
/// not prevent acknowledgement of an earlier transmitted copy of the same PDU.
///
/// State machine:
///
/// ```text
/// Pending -> Transmitted | Discarded
///   Transmitted: MAC has sent the PDU over the air.
///   Discarded:   This MAC attempt was discarded.
///
/// expects_ack == true:
///   Transmitted -> Acknowledged | Lost
///     Acknowledged: LLC received ACK from remote. Final state.
///     Lost:         LLC timed out waiting for ACK. Final state.
///   Discarded -> Acknowledged | Lost
///     Only while the LLC is still retransmitting: a retransmission may be discarded
///     after an earlier attempt already reached the peer.
///   Pending -> Acknowledged
///     An earlier attempt was transmitted and its acknowledgement arrived while a retry waited.
///
/// expects_ack == false:
///   Transmitted is the final state.
/// ```
#[derive(Debug, Clone)]
pub struct TxReporter {
    expects_ack: bool,
    status: Arc<TxStatus>,
    lifetime: Option<TxLifetime>,
    // t_tx: Option<TdmaTime>,
    // t_ack: Option<TdmaTime>
}

impl TxReporter {
    /// Creates a clonable TxReporter for acknowledged service. All clones share the same internal state.
    pub fn new() -> Self {
        Self {
            expects_ack: true,
            status: Arc::new(TxStatus {
                state: AtomicU8::new(TxState::Pending as u8),
                transmitted: AtomicBool::new(false),
                cancelled: AtomicBool::new(false),
            }),
            lifetime: None,
        }
    }

    /// An acknowledged receipt bound to its originator's lifetime.
    pub fn new_scoped(lifetime: &TxLifetime) -> Self {
        let mut reporter = Self::new();
        reporter.lifetime = Some(lifetime.clone());
        reporter
    }

    /// Cancellation is independent of the last transmission state and cannot be undone by retrying.
    pub fn is_cancelled(&self) -> bool {
        self.status.cancelled.load(Ordering::Acquire) || self.lifetime.as_ref().is_some_and(TxLifetime::is_cancelled)
    }

    /// Cancel queued copies of this PDU without cancelling other PDUs in the same lifetime.
    pub fn cancel(&self) {
        self.status.cancelled.store(true, Ordering::Release);
    }

    /// Whether any attempt of this PDU was transmitted, including before the last reset.
    pub fn has_been_transmitted(&self) -> bool {
        self.status.transmitted.load(Ordering::Acquire)
    }

    /// Creates a clonable TxReporter for unacknowledged service. All clones share the same internal state.
    pub fn new_unacked() -> Self {
        let mut ret = Self::new();
        ret.expects_ack = false;
        ret
    }

    /// Returns the current state.
    pub fn get_state(&self) -> TxState {
        TxState::from_raw(self.status.state.load(Ordering::Relaxed))
    }

    /// True if the PDU was discarded by the Umac due to congestion
    pub fn is_discarded(&self) -> bool {
        self.status.state.load(Ordering::Relaxed) == TxState::Discarded as u8
    }

    /// True once the PDU has been sent over the air (or further).
    pub fn is_transmitted(&self) -> bool {
        self.status.state.load(Ordering::Relaxed) >= TxState::Transmitted as u8
    }

    /// True once the remote side has acknowledged receipt.
    pub fn is_acknowledged(&self) -> bool {
        self.status.state.load(Ordering::Relaxed) >= TxState::Acknowledged as u8
    }

    /// Returns true if this is the final state for this message.
    pub fn is_in_final_state(&self) -> bool {
        if self.is_cancelled() {
            return true;
        }
        match self.get_state() {
            TxState::Pending => false,
            TxState::Discarded => true,
            TxState::Transmitted => !self.expects_ack,
            TxState::Lost => true,
            TxState::Acknowledged => true,
        }
    }

    fn mark(&self, curr_state: TxState, new_state: TxState) {
        self.mark_from(&[curr_state], new_state);
    }

    fn mark_from(&self, allowed: &[TxState], new_state: TxState) {
        // tracing::info!("TxReporter: marking {:?} -> {:?}", allowed, new_state);
        for curr_state in allowed {
            if self
                .status
                .state
                .compare_exchange(*curr_state as u8, new_state as u8, Ordering::Relaxed, Ordering::Relaxed)
                .is_ok()
            {
                return;
            }
        }
        panic!(
            "TxReporter: invalid transition {:?} -> {:?} (actual state: {:?})",
            allowed,
            new_state,
            self.get_state()
        );
    }

    fn mark_unchecked(&self, new_state: TxState) {
        self.status.state.store(new_state as u8, Ordering::Relaxed);
    }

    /// Pending → Transmitted: MAC layer has sent the PDU over the air.
    pub fn mark_transmitted(&self) {
        self.mark(TxState::Pending, TxState::Transmitted);
        self.status.transmitted.store(true, Ordering::Release);
    }

    /// Pending → Discarded: MAC layer was too busy to transmit.
    pub fn mark_discarded(&self) {
        self.mark(TxState::Pending, TxState::Discarded);
    }

    /// Acknowledge a transmitted PDU, even while a later attempt is pending or discarded.
    pub fn mark_acknowledged(&self) {
        assert!(
            self.expects_ack,
            "TxReporter: cannot mark as acknowledged a message that does not expect an ACK"
        );
        assert!(
            self.has_been_transmitted(),
            "TxReporter: invalid transition to Acknowledged before any transmission"
        );
        self.mark_from(&[TxState::Pending, TxState::Transmitted, TxState::Discarded], TxState::Acknowledged);
    }

    /// Transmitted | Discarded → Lost: LLC did not receive an ACK within the expected time window.
    pub fn mark_lost(&self) {
        assert!(
            self.expects_ack,
            "TxReporter: cannot mark as lost a message that does not expect an ACK"
        );
        self.mark_from(&[TxState::Transmitted, TxState::Discarded], TxState::Lost);
    }

    /// Reset the attempt state for a retry of the same PDU, preserving history and cancellation.
    pub fn reset(&self) {
        self.mark_unchecked(TxState::Pending);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn earlier_transmission_can_be_acknowledged_after_pending_or_discarded_retry() {
        for discarded in [false, true] {
            let receipt = TxReporter::new();
            receipt.mark_transmitted();
            let retry = receipt.clone();
            retry.reset();
            if discarded {
                retry.mark_discarded();
            }
            receipt.mark_acknowledged();
            assert_eq!(retry.get_state(), TxState::Acknowledged);
        }
    }

    #[test]
    fn cancelling_one_message_preserves_the_call_and_survives_retry_reset() {
        let lifetime = TxLifetime::default();
        let receipt = TxReporter::new_scoped(&lifetime);
        let retry = receipt.clone();
        receipt.cancel();
        retry.reset();
        assert!(receipt.is_cancelled() && retry.is_cancelled());
        assert!(!TxReporter::new_scoped(&lifetime).is_cancelled());
    }

    #[test]
    #[should_panic(expected = "before any transmission")]
    fn discarded_only_attempt_cannot_be_acknowledged() {
        let receipt = TxReporter::new();
        receipt.mark_discarded();
        receipt.mark_acknowledged();
    }

    #[test]
    fn call_cancellation_survives_receipt_cloning_and_retry_reset() {
        let lifetime = TxLifetime::default();
        let receipt = TxReporter::new_scoped(&lifetime);
        let retry = receipt.clone();
        receipt.mark_transmitted();
        lifetime.cancel();
        retry.reset();
        assert!(receipt.is_cancelled() && retry.is_cancelled());
        assert!(receipt.is_in_final_state());
        assert!(!TxReporter::new_scoped(&TxLifetime::default()).is_cancelled());
        assert!(!TxReporter::new().is_cancelled());
    }

    #[test]
    fn receipt_observes_signal_transitions() {
        let receipt = TxReporter::new();
        let reporter = receipt.clone();
        assert_eq!(reporter.get_state(), TxState::Pending);
        reporter.mark_transmitted();
        assert_eq!(receipt.get_state(), TxState::Transmitted);
        reporter.mark_acknowledged();
        assert_eq!(receipt.get_state(), TxState::Acknowledged);
    }

    #[test]
    fn cloned_signal_shares_state() {
        let receipt = TxReporter::new();
        let reporter = receipt.clone();
        let reporter2 = reporter.clone();
        reporter2.mark_transmitted();
        assert_eq!(receipt.get_state(), TxState::Transmitted);
        assert_eq!(reporter.get_state(), TxState::Transmitted);
    }

    #[test]
    #[should_panic(expected = "invalid transition")]
    fn double_mark_transmitted_panics() {
        let receipt = TxReporter::new();
        let reporter = receipt.clone();
        reporter.mark_transmitted();
        reporter.mark_transmitted();
    }

    #[test]
    #[should_panic(expected = "cannot mark as acknowledged")]
    fn unacked_mark_acked_panics() {
        let receipt = TxReporter::new_unacked();
        let reporter = receipt.clone();
        reporter.mark_transmitted();
        reporter.mark_acknowledged();
    }

    #[test]
    #[should_panic(expected = "invalid transition")]
    fn mark_acknowledged_from_pending_panics() {
        let receipt = TxReporter::new();
        let reporter = receipt.clone();
        reporter.mark_acknowledged(); // must be Transmitted first
    }
}
