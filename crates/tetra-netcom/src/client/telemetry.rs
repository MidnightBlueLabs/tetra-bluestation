//! Telemetry from a node's producers to its connected Netcom peers.
//!
//! Producers push [`TelemetryEvent`]s into a [`TelemetrySink`]; the owner of the matching
//! [`TelemetrySource`] fans them out to the transport workers, and each worker sends a peer only
//! the kinds that peer subscribed to. The workers publish their subscriptions into the shared
//! [`SubscriptionRegistry`], so a producer can check without locking whether any peer wants a
//! kind before building the event, e.g. with [`send_telemetry_if_needed!`](crate::send_telemetry_if_needed).

// ---------------------------------------------------------------------------
// SubscriptionRegistry — shared subscriber bitmap
// ---------------------------------------------------------------------------

use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use crate::protocols::netcom::telemetry::{TelemetryEvent, TelemetryEventType};
use crossbeam_channel::{Receiver, RecvTimeoutError, Sender, unbounded};

/// Shared subscription bitmap spanning all `TransportWorker`s feeding a single
/// telemetry stream.
///
/// Each worker owns a per-worker [`AtomicU64`] slot (obtained via
/// [`SubscriptionRegistry::register`]) into which it publishes its current
/// subscription bitmap. The aggregated union across all slots is kept in a
/// separate `AtomicU64` so producers can query it with a single relaxed load.
///
/// Writers (workers) acquire the `slots` mutex briefly to recompute the union
/// whenever their slot changes. Readers (entities emitting telemetry) never
/// touch the mutex.
pub struct SubscriptionRegistry {
    slots: Mutex<Vec<Arc<AtomicU64>>>,
    union: AtomicU64,
}

impl SubscriptionRegistry {
    pub fn new() -> Self {
        Self {
            slots: Mutex::new(Vec::new()),
            union: AtomicU64::new(0),
        }
    }

    /// Register a new per-worker slot. The worker stores its own subscription
    /// bits into the returned `AtomicU64` and calls [`Self::republish`]
    /// afterwards to refresh the aggregated union.
    pub fn register(&self) -> Arc<AtomicU64> {
        let slot = Arc::new(AtomicU64::new(0));
        let mut guard = self.slots.lock().expect("SubscriptionRegistry slots poisoned");
        guard.push(Arc::clone(&slot));
        slot
    }

    /// Recompute and publish the aggregated union of all per-worker slots.
    /// Call after a worker has updated its slot.
    pub fn republish(&self) {
        let guard = self.slots.lock().expect("SubscriptionRegistry slots poisoned");
        let union = guard.iter().fold(0u64, |acc, s| acc | s.load(Ordering::Relaxed));
        self.union.store(union, Ordering::Relaxed);
    }

    /// Lock-free check: is anyone subscribed to the given event kind?
    #[inline]
    pub fn has_subscribers(&self, kind: TelemetryEventType) -> bool {
        (self.union.load(Ordering::Relaxed) & kind.bit()) != 0
    }
}

impl Default for SubscriptionRegistry {
    fn default() -> Self {
        Self::new()
    }
}

// ---------------------------------------------------------------------------
// TelemetrySink / TelemetrySource channel
// ---------------------------------------------------------------------------

/// Cloneable push-only handle, given to every telemetry producer
/// so subcomponents can emit telemetry without owning the whole endpoint.
#[derive(Clone)]
pub struct TelemetrySink {
    tx: Sender<TelemetryEvent>,
    registry: Arc<SubscriptionRegistry>,
}

impl TelemetrySink {
    #[inline]
    pub fn send(&self, event: TelemetryEvent) {
        let _ = self.tx.send(event);
    }

    /// Cheap lock-free check: does any connected control endpoint currently
    /// subscribe to the given event kind? Use together with
    /// [`send_telemetry_if_needed!`](crate::send_telemetry_if_needed) to avoid building events that would be
    /// dropped by every worker's filter.
    #[inline]
    pub fn event_has_subscribers(&self, kind: TelemetryEventType) -> bool {
        self.registry.has_subscribers(kind)
    }

    pub fn from_parts(tx: Sender<TelemetryEvent>, registry: Arc<SubscriptionRegistry>) -> Self {
        Self { tx, registry }
    }

    pub fn sender(&self) -> &Sender<TelemetryEvent> {
        &self.tx
    }

    pub fn registry(&self) -> &Arc<SubscriptionRegistry> {
        &self.registry
    }
}

/// Receive side of the aggregate telemetry channel, owned by whoever fans the events
/// out to the transport workers.
pub struct TelemetrySource {
    rx: Receiver<TelemetryEvent>,
    registry: Arc<SubscriptionRegistry>,
}

pub enum RecvEvent {
    Event(TelemetryEvent),
    Timeout,
    Closed,
}

impl TelemetrySource {
    pub fn recv(&self) -> Option<TelemetryEvent> {
        self.rx.recv().ok()
    }

    pub fn recv_timeout(&self, timeout: Duration) -> RecvEvent {
        match self.rx.recv_timeout(timeout) {
            Ok(event) => RecvEvent::Event(event),
            Err(RecvTimeoutError::Timeout) => RecvEvent::Timeout,
            Err(RecvTimeoutError::Disconnected) => RecvEvent::Closed,
        }
    }

    pub fn try_recv(&self) -> Option<TelemetryEvent> {
        self.rx.try_recv().ok()
    }

    pub fn receiver(&self) -> &Receiver<TelemetryEvent> {
        &self.rx
    }

    /// Shared subscription registry — hand one slot per transport worker to
    /// plumb lock-free subscriber checks from workers back to producers.
    pub fn registry(&self) -> Arc<SubscriptionRegistry> {
        Arc::clone(&self.registry)
    }
}

pub fn telemetry_channel() -> (TelemetrySink, TelemetrySource) {
    let (tx, rx) = unbounded();
    let registry = Arc::new(SubscriptionRegistry::new());
    (
        TelemetrySink {
            tx,
            registry: Arc::clone(&registry),
        },
        TelemetrySource { rx, registry },
    )
}

// ---------------------------------------------------------------------------
// send_telemetry_if_needed! — guarded emit macro
// ---------------------------------------------------------------------------

/// Emit a telemetry event only if an endpoint is subscribed to it. The
/// expression that builds the event is evaluated lazily, so expensive
/// constructors (e.g. allocating `Vec`s for group attach lists) are skipped
/// when no one is listening.
///
/// `$sink_opt` is an `Option<TelemetrySink>` (or `&Option<TelemetrySink>`);
/// when `None` the macro is a no-op. `$event_type` is the
/// [`TelemetryEventType`] to check subscribers for, and `$event` is the
/// lazy expression that constructs the [`TelemetryEvent`] to emit.
#[macro_export]
macro_rules! send_telemetry_if_needed {
    ($sink_opt:expr, $event_type:expr, $event:expr $(,)?) => {{
        if let ::core::option::Option::Some(__sink) = ($sink_opt).as_ref() {
            if __sink.event_has_subscribers($event_type) {
                __sink.send($event);
            }
        }
    }};
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {

    use super::*;

    #[test]
    fn test_kind_matches_variant() {
        assert_eq!(TelemetryEvent::MsDeregistration { issi: 1 }.get_type(), TelemetryEventType::MsState);
        assert_eq!(
            TelemetryEvent::MsGroupAttach { issi: 1, gssis: vec![] }.get_type(),
            TelemetryEventType::MsState
        );
        assert_eq!(
            TelemetryEvent::CallEnded {
                call_id: 1,
                duration_ms: 0
            }
            .get_type(),
            TelemetryEventType::CallState
        );
    }

    #[test]
    fn test_send_two_events() {
        let (sink, source) = telemetry_channel();
        sink.send(TelemetryEvent::MsDeregistration { issi: 12345 });

        let sink2 = sink.clone();
        sink2.send(TelemetryEvent::MsGroupAttach {
            issi: 12345,
            gssis: vec![1, 2, 3],
        });

        let a = source.try_recv().expect("should receive Deregistration");
        assert!(matches!(a, TelemetryEvent::MsDeregistration { issi: 12345 }));

        let b = source.try_recv().expect("should receive Attach");
        if let TelemetryEvent::MsGroupAttach { issi, gssis } = &b {
            assert_eq!(*issi, 12345);
            assert_eq!(*gssis, vec![1, 2, 3]);
        } else {
            panic!("expected Attach variant");
        }

        assert!(source.try_recv().is_none());
    }

    #[test]
    fn test_registry_union_and_republish() {
        let reg = SubscriptionRegistry::new();
        let slot1 = reg.register();
        let slot2 = reg.register();

        assert!(!reg.has_subscribers(TelemetryEventType::MsState));

        slot1.store(TelemetryEventType::MsState.bit(), Ordering::Relaxed);
        slot2.store(TelemetryEventType::CallState.bit(), Ordering::Relaxed);
        reg.republish();

        assert!(reg.has_subscribers(TelemetryEventType::MsState));
        assert!(reg.has_subscribers(TelemetryEventType::CallState));
        assert!(!reg.has_subscribers(TelemetryEventType::SystemState));

        // Slot 1 unsubscribes; MsState no longer has any subscriber.
        slot1.store(0, Ordering::Relaxed);
        reg.republish();
        assert!(!reg.has_subscribers(TelemetryEventType::MsState));
        assert!(reg.has_subscribers(TelemetryEventType::CallState));
    }

    #[test]
    fn test_send_telemetry_if_needed_skips_when_no_subscribers() {
        let (sink, source) = telemetry_channel();
        let sink_opt: Option<TelemetrySink> = Some(sink);

        let allocated = std::cell::Cell::new(false);
        send_telemetry_if_needed!(sink_opt, TelemetryEventType::MsState, {
            allocated.set(true);
            TelemetryEvent::MsDeregistration { issi: 1 }
        });

        assert!(!allocated.get(), "event expression must not run when no subscribers");
        assert!(source.try_recv().is_none());
    }

    #[test]
    fn test_send_telemetry_if_needed_emits_when_subscribed() {
        let (sink, source) = telemetry_channel();
        let slot = source.registry().register();
        slot.store(TelemetryEventType::MsState.bit(), Ordering::Relaxed);
        source.registry().republish();

        let sink_opt: Option<TelemetrySink> = Some(sink);
        send_telemetry_if_needed!(sink_opt, TelemetryEventType::MsState, TelemetryEvent::MsDeregistration { issi: 42 },);

        let got = source.try_recv().expect("event");
        assert!(matches!(got, TelemetryEvent::MsDeregistration { issi: 42 }));
    }
}
