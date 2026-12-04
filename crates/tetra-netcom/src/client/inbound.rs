//! Peers connected to a node's own servers (e.g. base stations on a network core's Brew
//! server), reported to the node's netcom endpoints in `GetConnectivity` answers and as
//! `InboundSessionChanged` telemetry.
//!
//! Holds one entry per live connection, removed when the connection ends.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use crate::protocols::netcom::telemetry::{EndpointKind, InboundSession, TelemetryEvent, TelemetryEventType};

use crate::client::system_state::unix_time_ms;
use crate::client::telemetry::TelemetrySink;

struct Inner {
    sessions: Mutex<BTreeMap<String, InboundSession>>,
    telemetry: TelemetrySink,
}

/// Cheap to clone. A disabled instance (for a node without netcom endpoints) ignores everything.
#[derive(Clone)]
pub struct InboundSessions {
    inner: Option<Arc<Inner>>,
}

impl InboundSessions {
    pub(crate) fn new(telemetry: TelemetrySink) -> Self {
        Self {
            inner: Some(Arc::new(Inner {
                sessions: Mutex::new(BTreeMap::new()),
                telemetry,
            })),
        }
    }

    pub fn disabled() -> Self {
        Self { inner: None }
    }

    /// A peer connected from `peer` ("ip:port"), authenticated as `username` if any.
    pub fn connected(&self, kind: EndpointKind, username: Option<&str>, peer: &str) {
        let Some(inner) = &self.inner else {
            return;
        };
        let session = InboundSession {
            kind,
            username: username.map(str::to_string),
            peer: peer.to_string(),
            since_unix_ms: unix_time_ms(),
        };
        inner.sessions.lock().unwrap().insert(peer.to_string(), session.clone());
        Self::report(inner, session, true);
    }

    pub fn disconnected(&self, peer: &str) {
        let Some(inner) = &self.inner else {
            return;
        };
        let removed = inner.sessions.lock().unwrap().remove(peer);
        if let Some(session) = removed {
            Self::report(inner, session, false);
        }
    }

    pub fn snapshot(&self) -> Vec<InboundSession> {
        self.inner
            .as_ref()
            .map(|inner| inner.sessions.lock().unwrap().values().cloned().collect())
            .unwrap_or_default()
    }

    fn report(inner: &Inner, session: InboundSession, connected: bool) {
        if inner.telemetry.event_has_subscribers(TelemetryEventType::Connectivity) {
            inner.telemetry.send(TelemetryEvent::InboundSessionChanged { session, connected });
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering;

    use super::*;
    use crate::client::telemetry::telemetry_channel;

    #[test]
    fn sessions_are_tracked_and_reported() {
        let (sink, source) = telemetry_channel();
        let sessions = InboundSessions::new(sink);
        sessions.connected(EndpointKind::Brew, Some("1000001"), "10.0.0.1:5000");
        assert!(source.try_recv().is_none(), "nobody subscribed");

        let slot = source.registry().register();
        slot.store(TelemetryEventType::Connectivity.bit(), Ordering::Relaxed);
        source.registry().republish();
        sessions.connected(EndpointKind::Brew, None, "10.0.0.2:5000");
        assert!(matches!(
            source.try_recv(),
            Some(TelemetryEvent::InboundSessionChanged { connected: true, .. })
        ));
        assert_eq!(sessions.snapshot().len(), 2);

        sessions.disconnected("10.0.0.1:5000");
        sessions.disconnected("10.0.0.1:5000");
        assert!(matches!(
            source.try_recv(),
            Some(TelemetryEvent::InboundSessionChanged { connected: false, session }) if session.username.as_deref() == Some("1000001")
        ));
        assert!(source.try_recv().is_none(), "a second disconnect reports nothing");
        assert_eq!(sessions.snapshot().len(), 1);
    }

    #[test]
    fn disabled_sessions_ignore_everything() {
        let sessions = InboundSessions::disabled();
        sessions.connected(EndpointKind::Netcom, None, "p");
        assert!(sessions.snapshot().is_empty());
    }
}
