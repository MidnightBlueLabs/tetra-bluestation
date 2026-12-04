//! Connectivity of one node, kept up to date from connectivity telemetry and fully replaced by
//! every connectivity snapshot: the endpoints the node connects to (keyed by kind and address),
//! and the peers connected to the node's own servers (keyed by peer address).

use std::collections::BTreeMap;

use tetra_netcom::protocols::netcom::telemetry::{EndpointKind, EndpointStatus, InboundSession, TelemetryEvent};

#[derive(Debug, Default)]
pub struct ConnectivityMap {
    endpoints: BTreeMap<(EndpointKind, String), EndpointStatus>,
    inbound: BTreeMap<String, InboundSession>,
}

fn key(endpoint: &EndpointStatus) -> (EndpointKind, String) {
    (endpoint.kind, endpoint.address.clone())
}

impl ConnectivityMap {
    /// Apply a connectivity telemetry event. Other events are ignored.
    pub fn apply(&mut self, event: &TelemetryEvent) {
        match event {
            TelemetryEvent::EndpointStateChanged { endpoint } => {
                // A snapshot marks the requester; keep that marker across later updates.
                let is_requester = self.endpoints.get(&key(endpoint)).is_some_and(|e| e.is_requester);
                self.endpoints.insert(
                    key(endpoint),
                    EndpointStatus {
                        is_requester,
                        ..endpoint.clone()
                    },
                );
            }
            TelemetryEvent::InboundSessionChanged { session, connected } => {
                if *connected {
                    self.inbound.insert(session.peer.clone(), session.clone());
                } else {
                    self.inbound.remove(&session.peer);
                }
            }
            _ => {}
        }
    }

    /// Replace the whole map with an authoritative snapshot from the node.
    pub fn replace(&mut self, brew: Option<&EndpointStatus>, netcom: &[EndpointStatus], inbound: &[InboundSession]) {
        self.endpoints = brew.into_iter().chain(netcom).map(|e| (key(e), e.clone())).collect();
        self.inbound = inbound.iter().map(|s| (s.peer.clone(), s.clone())).collect();
    }

    pub fn endpoints(&self) -> Vec<EndpointStatus> {
        self.endpoints.values().cloned().collect()
    }

    pub fn endpoints_iter(&self) -> impl Iterator<Item = &EndpointStatus> {
        self.endpoints.values()
    }

    pub fn inbound(&self) -> Vec<InboundSession> {
        self.inbound.values().cloned().collect()
    }

    pub fn inbound_iter(&self) -> impl Iterator<Item = &InboundSession> {
        self.inbound.values()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tetra_netcom::protocols::netcom::telemetry::EndpointState;

    fn ep(kind: EndpointKind, address: &str, state: EndpointState, is_requester: bool) -> EndpointStatus {
        EndpointStatus {
            kind,
            address: address.to_string(),
            username: Some("bs1".to_string()),
            tls: false,
            usage: Vec::new(),
            authorizations: Vec::new(),
            state,
            since_unix_ms: 0,
            is_requester,
        }
    }

    fn session(peer: &str) -> InboundSession {
        InboundSession {
            kind: EndpointKind::Brew,
            username: Some("1000001".to_string()),
            peer: peer.to_string(),
            since_unix_ms: 0,
        }
    }

    #[test]
    fn snapshot_then_events() {
        use EndpointKind::{Brew, Netcom};
        let mut map = ConnectivityMap::default();
        let brew = ep(Brew, "core:443", EndpointState::Connected, false);
        map.replace(
            Some(&brew),
            &[
                ep(Netcom, "auc:9003", EndpointState::Connected, false),
                ep(Netcom, "ctrl:9002", EndpointState::Connected, true),
            ],
            &[session("10.0.0.1:1")],
        );

        map.apply(&TelemetryEvent::EndpointStateChanged {
            endpoint: ep(Netcom, "auc:9003", EndpointState::Disconnected, false),
        });
        map.apply(&TelemetryEvent::EndpointStateChanged {
            endpoint: ep(Brew, "core:443", EndpointState::Suspended, false),
        });
        map.apply(&TelemetryEvent::EndpointStateChanged {
            endpoint: ep(Netcom, "ctrl:9002", EndpointState::Connected, false),
        });

        assert_eq!(
            map.endpoints(),
            vec![
                ep(Brew, "core:443", EndpointState::Suspended, false),
                ep(Netcom, "auc:9003", EndpointState::Disconnected, false),
                ep(Netcom, "ctrl:9002", EndpointState::Connected, true),
            ]
        );

        map.apply(&TelemetryEvent::InboundSessionChanged {
            session: session("10.0.0.2:1"),
            connected: true,
        });
        map.apply(&TelemetryEvent::InboundSessionChanged {
            session: session("10.0.0.1:1"),
            connected: false,
        });
        assert_eq!(map.inbound(), vec![session("10.0.0.2:1")]);
    }
}
