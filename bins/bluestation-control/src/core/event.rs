//! Ordered stream of everything that happens in the network, fanned out to frontends.
//!
//! Every mutation of core state gets the next `seq` and is published while the state lock is
//! held, so the event order matches the state order. Subscribers get a bounded channel each; a
//! subscriber that falls behind receives [`BusItem::Resync`] instead of the events it missed,
//! and must re-read the state. Nothing is buffered beyond the per-subscriber capacity.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use crossbeam_channel::{Receiver, RecvTimeoutError, Sender, TrySendError, bounded};
use serde::Serialize;
use tetra_netcom::protocols::netcom::node::NodeCapabilities;
use tetra_netcom::protocols::netcom::subscriber_provisioning::SubscriberProvisioningVersion;
use tetra_netcom::protocols::netcom::telemetry::TelemetryEvent;

use crate::core::identity::{NodeKey, SessionId};
use crate::core::state::Snapshot;

/// Events a subscriber may fall behind by before it is resynchronised.
pub const SUBSCRIBER_CAPACITY: usize = 1024;

#[derive(Debug, Clone, Serialize)]
pub struct ControlEvent {
    pub seq: u64,
    pub ts_ms: u64,
    pub node: Option<NodeKey>,
    #[serde(flatten)]
    pub kind: EventKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CommandStatus {
    Pending,
    Ok,
    Failed,
    Timeout,
    Disconnected,
    Rejected,
}

impl CommandStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            CommandStatus::Pending => "pending",
            CommandStatus::Ok => "ok",
            CommandStatus::Failed => "failed",
            CommandStatus::Timeout => "timeout",
            CommandStatus::Disconnected => "disconnected",
            CommandStatus::Rejected => "rejected",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthEventKind {
    LoginOk,
    LoginFailed,
    LoginThrottled,
    Logout,
    SessionExpired,
}

impl AuthEventKind {
    fn as_str(self) -> &'static str {
        match self {
            AuthEventKind::LoginOk => "login_ok",
            AuthEventKind::LoginFailed => "login_failed",
            AuthEventKind::LoginThrottled => "login_throttled",
            AuthEventKind::Logout => "logout",
            AuthEventKind::SessionExpired => "session_expired",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", content = "data", rename_all = "snake_case")]
pub enum EventKind {
    NodeConnected {
        session_id: SessionId,
        peer: String,
    },
    NodeIdentified {
        capabilities: NodeCapabilities,
    },
    /// Subscriptions and bootstrap snapshots are complete
    NodeLive,
    NodeDisconnected {
        reason: String,
    },
    /// The node reports a different boot id than when it was last seen
    NodeRestarted {
        previous_boot_id: u64,
        boot_id: u64,
    },
    /// A connection was refused or closed by the core
    NodeRejected {
        peer: String,
        reason: String,
    },
    Telemetry {
        event: TelemetryEvent,
    },
    Snapshot {
        snapshot: Snapshot,
    },
    /// The provisioning mirrored from this subscriber service was fetched or dropped. Changes
    /// it follows arrive as `SubscriberProvisioning` telemetry.
    ProvisioningChanged {
        #[serde(serialize_with = "crate::core::provisioning::serialize_version")]
        version: Option<SubscriberProvisioningVersion>,
    },
    /// The CCK list of this subscriber service changed
    CcksChanged {
        count: usize,
    },
    /// This base station reports another applied subscriber provisioning version
    ProvisioningApplied {
        #[serde(serialize_with = "crate::core::provisioning::serialize_version")]
        version: Option<SubscriberProvisioningVersion>,
    },
    ActionCompleted {
        cmd_id: String,
        action: String,
        status: CommandStatus,
        detail: Option<String>,
    },
    Alert {
        message: String,
    },
    Auth {
        event: AuthEventKind,
        username: Option<String>,
        remote: String,
    },
}

/// How an event is stored in the `events` table.
pub struct Persisted {
    pub category: &'static str,
    pub kind: &'static str,
    pub payload: String,
}

impl EventKind {
    /// Storage form of the event, or None if it is not stored as an event row.
    /// `SystemState` telemetry goes to its own table, and command outcomes to `commands`.
    /// Provisioning notifications only tell frontends to re-read the provisioning.
    pub fn persisted(&self) -> Option<Persisted> {
        let (category, kind, payload) = match self {
            EventKind::NodeConnected { .. } => ("lifecycle", "connected", json(self)),
            EventKind::NodeIdentified { capabilities } => ("lifecycle", "identified", json(capabilities)),
            EventKind::NodeLive => ("lifecycle", "live", "null".to_string()),
            EventKind::NodeDisconnected { .. } => ("lifecycle", "disconnected", json(self)),
            EventKind::NodeRestarted { .. } => ("lifecycle", "restarted", json(self)),
            EventKind::NodeRejected { .. } => ("alert", "rejected", json(self)),
            EventKind::Telemetry { event } => match event {
                TelemetryEvent::SystemState(_) => return None,
                other => ("telemetry", telemetry_kind(other), json(other)),
            },
            EventKind::Snapshot { snapshot } => ("snapshot", snapshot_kind(snapshot), json(snapshot)),
            EventKind::ActionCompleted { .. }
            | EventKind::ProvisioningChanged { .. }
            | EventKind::CcksChanged { .. }
            | EventKind::ProvisioningApplied { .. } => return None,
            EventKind::Alert { .. } => ("alert", "alert", json(self)),
            EventKind::Auth { event, .. } => ("auth", event.as_str(), json(self)),
        };
        Some(Persisted { category, kind, payload })
    }

    /// Short category name, used by frontends to filter events.
    pub fn category(&self) -> &'static str {
        match self {
            EventKind::NodeConnected { .. }
            | EventKind::NodeIdentified { .. }
            | EventKind::NodeLive
            | EventKind::NodeDisconnected { .. }
            | EventKind::NodeRestarted { .. } => "lifecycle",
            EventKind::Telemetry {
                event: TelemetryEvent::SystemState(_),
            } => "system",
            EventKind::Telemetry { .. } => "telemetry",
            EventKind::Snapshot { .. } => "snapshot",
            EventKind::ProvisioningChanged { .. } | EventKind::CcksChanged { .. } | EventKind::ProvisioningApplied { .. } => "provisioning",
            EventKind::ActionCompleted { .. } => "actions",
            EventKind::NodeRejected { .. } | EventKind::Alert { .. } => "alerts",
            EventKind::Auth { .. } => "auth",
        }
    }
}

fn json<T: Serialize + ?Sized>(value: &T) -> String {
    serde_json::to_string(value).unwrap_or_else(|e| format!("{{\"serialize_error\":\"{e}\"}}"))
}

pub fn telemetry_kind(event: &TelemetryEvent) -> &'static str {
    match event {
        TelemetryEvent::MsRegistration { .. } => "ms_registration",
        TelemetryEvent::MsDeregistration { .. } => "ms_deregistration",
        TelemetryEvent::MsGroupAttach { .. } => "ms_group_attach",
        TelemetryEvent::MsGroupDetach { .. } => "ms_group_detach",
        TelemetryEvent::SystemState(_) => "system_state",
        TelemetryEvent::CallStarted { .. } => "call_started",
        TelemetryEvent::CallUpdated { .. } => "call_updated",
        TelemetryEvent::CallEnded { .. } => "call_ended",
        TelemetryEvent::EndpointStateChanged { .. } => "endpoint_state_changed",
        TelemetryEvent::InboundSessionChanged { .. } => "inbound_session_changed",
        TelemetryEvent::Custom { .. } => "custom",
        TelemetryEvent::SubscriberProvisioning { .. } => "subscriber_provisioning",
    }
}

fn snapshot_kind(snapshot: &Snapshot) -> &'static str {
    match snapshot {
        Snapshot::Capabilities(_) => "capabilities",
        Snapshot::Mses(_) => "mses",
        Snapshot::Calls(_) => "calls",
        Snapshot::Connectivity { .. } => "connectivity",
    }
}

#[derive(Debug, Clone)]
pub enum BusItem {
    Event(Arc<ControlEvent>),
    /// Events were dropped for this subscriber; re-read the state before continuing.
    Resync,
}

struct Subscriber {
    tx: Sender<BusItem>,
    lagged: bool,
}

#[derive(Default)]
pub struct EventBus {
    subscribers: Mutex<Vec<Subscriber>>,
}

pub struct Subscription {
    rx: Receiver<BusItem>,
}

impl Subscription {
    pub fn recv_timeout(&self, timeout: Duration) -> Result<BusItem, RecvTimeoutError> {
        self.rx.recv_timeout(timeout)
    }

    #[cfg(test)]
    pub fn try_recv(&self) -> Option<BusItem> {
        self.rx.try_recv().ok()
    }
}

impl EventBus {
    pub fn subscribe(&self) -> Subscription {
        self.subscribe_with_capacity(SUBSCRIBER_CAPACITY)
    }

    pub fn subscribe_with_capacity(&self, capacity: usize) -> Subscription {
        let (tx, rx) = bounded(capacity.max(1));
        self.subscribers.lock().unwrap().push(Subscriber { tx, lagged: false });
        Subscription { rx }
    }

    /// Never blocks. Subscribers whose receiver is gone are dropped.
    pub fn publish(&self, event: Arc<ControlEvent>) {
        self.subscribers.lock().unwrap().retain_mut(|sub| {
            if sub.lagged {
                match sub.tx.try_send(BusItem::Resync) {
                    Ok(()) => sub.lagged = false,
                    Err(TrySendError::Full(_)) => return true,
                    Err(TrySendError::Disconnected(_)) => return false,
                }
            }
            match sub.tx.try_send(BusItem::Event(event.clone())) {
                Ok(()) => true,
                Err(TrySendError::Full(_)) => {
                    sub.lagged = true;
                    true
                }
                Err(TrySendError::Disconnected(_)) => false,
            }
        });
    }

    #[cfg(test)]
    pub fn subscriber_count(&self) -> usize {
        self.subscribers.lock().unwrap().len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(seq: u64) -> Arc<ControlEvent> {
        Arc::new(ControlEvent {
            seq,
            ts_ms: 0,
            node: None,
            kind: EventKind::Alert { message: "x".into() },
        })
    }

    fn seq_of(item: Option<BusItem>) -> Option<u64> {
        match item {
            Some(BusItem::Event(e)) => Some(e.seq),
            _ => None,
        }
    }

    #[test]
    fn slow_subscriber_gets_resync_instead_of_unbounded_buffering() {
        let bus = EventBus::default();
        let sub = bus.subscribe_with_capacity(2);
        for seq in 1..=5 {
            bus.publish(event(seq));
        }
        assert_eq!(seq_of(sub.try_recv()), Some(1));
        assert_eq!(seq_of(sub.try_recv()), Some(2));
        assert!(sub.try_recv().is_none(), "events 3..5 were dropped, not queued");

        bus.publish(event(6));
        assert!(matches!(sub.try_recv(), Some(BusItem::Resync)));
        assert_eq!(seq_of(sub.try_recv()), Some(6));
    }

    #[test]
    fn dropped_subscribers_are_pruned() {
        let bus = EventBus::default();
        let sub = bus.subscribe();
        let _kept = bus.subscribe();
        drop(sub);
        bus.publish(event(1));
        assert_eq!(bus.subscriber_count(), 1);
    }

    #[test]
    fn system_state_and_action_outcomes_are_not_event_rows() {
        use tetra_netcom::protocols::netcom::telemetry::SystemState;
        let sample = SystemState {
            ts_unix_ms: 0,
            tdma_time: None,
            interval_ms: 5000,
            uptime_s: 0,
            proc_cpu_pct: 0.0,
            sys_cpu_pct: 0.0,
            load_avg: [0.0; 3],
            proc_rss_bytes: 0,
            mem_total_bytes: 0,
            mem_available_bytes: 0,
            subscriber_provisioning: None,
        };
        assert!(
            EventKind::Telemetry {
                event: TelemetryEvent::SystemState(sample)
            }
            .persisted()
            .is_none()
        );
        let p = EventKind::Telemetry {
            event: TelemetryEvent::MsDeregistration { issi: 5 },
        }
        .persisted()
        .unwrap();
        assert_eq!((p.category, p.kind), ("telemetry", "ms_deregistration"));
        assert!(p.payload.contains("MsDeregistration"));
    }
}
