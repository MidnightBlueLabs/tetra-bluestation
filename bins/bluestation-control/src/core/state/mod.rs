//! What the control service knows about one node, and where each part of it came from.
//!
//! Every collection here is bounded by the node's own state (registered MSes, active calls,
//! configured endpoints) or by a fixed capacity; history lives in the database only.

mod call_map;
mod connectivity_map;
mod ms_map;
pub mod provisioning;

use std::collections::VecDeque;

use serde::Serialize;
use tetra_netcom::protocols::netcom::node::{NodeCapabilities, NodeType};
use tetra_netcom::protocols::netcom::request::NetcomRequestType;
use tetra_netcom::protocols::netcom::response::NetcomResponse;
use tetra_netcom::protocols::netcom::telemetry::{EndpointStatus, InboundSession, SystemState, TelemetryEvent, TelemetryEventType};

pub use call_map::CallMap;
pub use connectivity_map::ConnectivityMap;
pub use ms_map::MsMap;
pub use provisioning::SubscriberServiceState;

use crate::core::identity::SessionId;

/// Most `SystemState` samples kept in memory per node (one hour at the default 5 s interval).
pub const SYSTEM_HISTORY_MAX: usize = 720;
/// Time span the in-memory `SystemState` history aims to cover.
const SYSTEM_HISTORY_SPAN_MS: u64 = 3_600_000;
/// A `SystemState` older than this many reporting intervals counts as stale.
pub const SYSTEM_STALE_INTERVALS: u64 = 3;

/// Independently tracked part of a node's state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AspectKind {
    Capabilities,
    System,
    Mses,
    Calls,
    Connectivity,
}

impl AspectKind {
    /// Telemetry that keeps this aspect up to date after its snapshot.
    pub fn telemetry(self) -> Option<TelemetryEventType> {
        match self {
            AspectKind::Capabilities => None,
            AspectKind::System => Some(TelemetryEventType::SystemState),
            AspectKind::Mses => Some(TelemetryEventType::MsState),
            AspectKind::Calls => Some(TelemetryEventType::CallState),
            AspectKind::Connectivity => Some(TelemetryEventType::Connectivity),
        }
    }

    /// Request that retrieves a full snapshot of this aspect, if there is one.
    pub fn snapshot_request(self) -> Option<NetcomRequestType> {
        match self {
            AspectKind::Capabilities => Some(NetcomRequestType::GetCapabilities),
            AspectKind::System => None,
            AspectKind::Mses => Some(NetcomRequestType::GetMsStates),
            AspectKind::Calls => Some(NetcomRequestType::GetCallStates),
            AspectKind::Connectivity => Some(NetcomRequestType::GetConnectivity),
        }
    }

    /// Aspects fetched as snapshots when a node comes online, after its capabilities.
    pub const BOOTSTRAP_SNAPSHOTS: [AspectKind; 3] = [AspectKind::Mses, AspectKind::Calls, AspectKind::Connectivity];

    /// The aspect a telemetry event updates. None for custom telemetry, which only goes into
    /// the event history, and for the subscriber provisioning, which the core mirrors itself.
    pub fn of_telemetry(event: &TelemetryEvent) -> Option<AspectKind> {
        Some(match event {
            TelemetryEvent::MsRegistration { .. }
            | TelemetryEvent::MsDeregistration { .. }
            | TelemetryEvent::MsGroupAttach { .. }
            | TelemetryEvent::MsGroupDetach { .. } => AspectKind::Mses,
            TelemetryEvent::SystemState(_) => AspectKind::System,
            TelemetryEvent::CallStarted { .. } | TelemetryEvent::CallUpdated { .. } | TelemetryEvent::CallEnded { .. } => AspectKind::Calls,
            TelemetryEvent::EndpointStateChanged { .. } | TelemetryEvent::InboundSessionChanged { .. } => AspectKind::Connectivity,
            TelemetryEvent::Custom { .. } | TelemetryEvent::SubscriberProvisioning { .. } => return None,
        })
    }
}

/// Origin of an aspect's data: when it was last set, and by which session.
#[derive(Debug, Clone, Default)]
pub struct AspectMeta {
    pub as_of_ms: Option<u64>,
    /// Session whose snapshot (or first sample) established the current data
    pub session: Option<SessionId>,
}

impl AspectMeta {
    fn established(&mut self, session: SessionId, now_ms: u64) {
        self.as_of_ms = Some(now_ms);
        self.session = Some(session);
    }

    /// Telemetry only refreshes data a snapshot of the same session established.
    fn updated(&mut self, session: SessionId, now_ms: u64) {
        if self.session == Some(session) {
            self.as_of_ms = Some(now_ms);
        }
    }
}

/// Recent `SystemState` samples, bounded by [`SYSTEM_HISTORY_MAX`].
#[derive(Debug, Default)]
pub struct SystemHistory {
    samples: VecDeque<SystemState>,
}

impl SystemHistory {
    fn push(&mut self, sample: SystemState) {
        let interval = sample.interval_ms.max(1);
        let capacity = ((SYSTEM_HISTORY_SPAN_MS / interval) as usize).clamp(1, SYSTEM_HISTORY_MAX);
        self.samples.push_back(sample);
        while self.samples.len() > capacity {
            self.samples.pop_front();
        }
    }

    pub fn latest(&self) -> Option<&SystemState> {
        self.samples.back()
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.samples.len()
    }
}

#[derive(Debug, Default)]
pub struct BaseStationState {
    pub mses: MsMap,
    pub mses_meta: AspectMeta,
    pub calls: CallMap,
    pub calls_meta: AspectMeta,
}

/// State specific to the node's type, chosen by the type it reports in `GetCapabilities`.
#[derive(Debug, Default)]
pub enum KindState {
    #[default]
    Unknown,
    BaseStation(Box<BaseStationState>),
    SubscriberService(Box<SubscriberServiceState>),
    NetworkCore,
}

impl KindState {
    fn for_type(node_type: NodeType) -> Self {
        match node_type {
            NodeType::BaseStation => KindState::BaseStation(Box::default()),
            NodeType::SubscriberService => KindState::SubscriberService(Box::default()),
            NodeType::NetworkCore => KindState::NetworkCore,
            NodeType::Control => KindState::Unknown,
        }
    }

    fn matches(&self, node_type: NodeType) -> bool {
        matches!(
            (self, node_type),
            (KindState::BaseStation(_), NodeType::BaseStation)
                | (KindState::SubscriberService(_), NodeType::SubscriberService)
                | (KindState::NetworkCore, NodeType::NetworkCore)
        )
    }
}

/// A full snapshot of one aspect, as answered by the node.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "aspect", content = "data", rename_all = "snake_case")]
pub enum Snapshot {
    Capabilities(NodeCapabilities),
    Mses(Vec<tetra_netcom::protocols::netcom::telemetry::MsInfo>),
    Calls(Vec<tetra_netcom::protocols::netcom::telemetry::CallInfo>),
    Connectivity {
        brew: Option<EndpointStatus>,
        netcom: Vec<EndpointStatus>,
        inbound: Vec<InboundSession>,
    },
}

impl Snapshot {
    /// The snapshot carried by a response, if it carries one.
    pub fn from_response(resp: &NetcomResponse) -> Option<Snapshot> {
        match resp {
            NetcomResponse::Capabilities { capabilities, .. } => Some(Snapshot::Capabilities(capabilities.clone())),
            NetcomResponse::MsStates { mses, .. } => Some(Snapshot::Mses(mses.clone())),
            NetcomResponse::CallStates { calls, .. } => Some(Snapshot::Calls(calls.clone())),
            NetcomResponse::Connectivity { brew, netcom, inbound, .. } => Some(Snapshot::Connectivity {
                brew: brew.clone(),
                netcom: netcom.clone(),
                inbound: inbound.clone(),
            }),
            _ => None,
        }
    }

    pub fn aspect(&self) -> AspectKind {
        match self {
            Snapshot::Capabilities(_) => AspectKind::Capabilities,
            Snapshot::Mses(_) => AspectKind::Mses,
            Snapshot::Calls(_) => AspectKind::Calls,
            Snapshot::Connectivity { .. } => AspectKind::Connectivity,
        }
    }
}

#[derive(Debug, Default)]
pub struct NodeState {
    pub capabilities: Option<NodeCapabilities>,
    pub capabilities_meta: AspectMeta,
    pub system: SystemHistory,
    pub system_meta: AspectMeta,
    /// The node's own outbound endpoints; reported by every node type
    pub connectivity: ConnectivityMap,
    pub connectivity_meta: AspectMeta,
    pub kind: KindState,
}

impl NodeState {
    /// Apply a snapshot. Returns false if it does not fit the node's type and was ignored.
    pub fn apply_snapshot(&mut self, snapshot: &Snapshot, session: SessionId, now_ms: u64) -> bool {
        match snapshot {
            Snapshot::Capabilities(caps) => {
                if !self.kind.matches(caps.node_type) {
                    self.kind = KindState::for_type(caps.node_type);
                }
                self.capabilities = Some(caps.clone());
                self.capabilities_meta.established(session, now_ms);
                true
            }
            Snapshot::Connectivity { brew, netcom, inbound } => {
                self.connectivity.replace(brew.as_ref(), netcom, inbound);
                self.connectivity_meta.established(session, now_ms);
                true
            }
            other => {
                let KindState::BaseStation(bs) = &mut self.kind else {
                    return false;
                };
                match other {
                    Snapshot::Mses(mses) => {
                        bs.mses.replace(mses);
                        bs.mses_meta.established(session, now_ms);
                    }
                    Snapshot::Calls(calls) => {
                        bs.calls.replace(calls);
                        bs.calls_meta.established(session, now_ms);
                    }
                    Snapshot::Capabilities(_) | Snapshot::Connectivity { .. } => unreachable!(),
                }
                true
            }
        }
    }

    /// Apply a telemetry event. Returns false if it does not fit the node's type and was ignored.
    /// Custom telemetry fits every node and changes no state.
    pub fn apply_telemetry(&mut self, event: &TelemetryEvent, session: SessionId, now_ms: u64) -> bool {
        if let TelemetryEvent::SystemState(sample) = event {
            self.system.push(sample.clone());
            // Each sample is complete, so it establishes the aspect on its own.
            self.system_meta.established(session, now_ms);
            return true;
        }
        let Some(aspect) = AspectKind::of_telemetry(event) else {
            return true;
        };
        if aspect == AspectKind::Connectivity {
            self.connectivity.apply(event);
            self.connectivity_meta.updated(session, now_ms);
            return true;
        }
        let KindState::BaseStation(bs) = &mut self.kind else {
            return false;
        };
        match aspect {
            AspectKind::Mses => {
                bs.mses.apply(event);
                bs.mses_meta.updated(session, now_ms);
            }
            AspectKind::Calls => {
                bs.calls.apply(event);
                bs.calls_meta.updated(session, now_ms);
            }
            AspectKind::Capabilities | AspectKind::System | AspectKind::Connectivity => unreachable!(),
        }
        true
    }

    pub fn subscriber_service(&self) -> Option<&SubscriberServiceState> {
        match &self.kind {
            KindState::SubscriberService(s) => Some(s),
            _ => None,
        }
    }

    pub fn subscriber_service_mut(&mut self) -> Option<&mut SubscriberServiceState> {
        match &mut self.kind {
            KindState::SubscriberService(s) => Some(s),
            _ => None,
        }
    }

    pub fn meta(&self, aspect: AspectKind) -> Option<&AspectMeta> {
        match (aspect, &self.kind) {
            (AspectKind::Capabilities, _) => Some(&self.capabilities_meta),
            (AspectKind::System, _) => Some(&self.system_meta),
            (AspectKind::Connectivity, _) => Some(&self.connectivity_meta),
            (AspectKind::Mses, KindState::BaseStation(bs)) => Some(&bs.mses_meta),
            (AspectKind::Calls, KindState::BaseStation(bs)) => Some(&bs.calls_meta),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(interval_ms: u64, ts: u64) -> SystemState {
        SystemState {
            ts_unix_ms: ts,
            tdma_time: None,
            interval_ms,
            uptime_s: 0,
            proc_cpu_pct: 0.0,
            sys_cpu_pct: 0.0,
            load_avg: [0.0; 3],
            proc_rss_bytes: 0,
            mem_total_bytes: 0,
            mem_available_bytes: 0,
            subscriber_provisioning: None,
        }
    }

    #[test]
    fn system_history_is_bounded() {
        let mut history = SystemHistory::default();
        for ts in 0..(SYSTEM_HISTORY_MAX as u64 + 50) {
            history.push(sample(5000, ts));
        }
        assert_eq!(history.len(), SYSTEM_HISTORY_MAX);
        assert_eq!(history.latest().unwrap().ts_unix_ms, SYSTEM_HISTORY_MAX as u64 + 49);

        // A slow reporter keeps fewer samples, still covering about an hour.
        let mut slow = SystemHistory::default();
        for ts in 0..100 {
            slow.push(sample(60_000, ts));
        }
        assert_eq!(slow.len(), 60);

        // A bogus zero interval cannot make the buffer unbounded.
        let mut zero = SystemHistory::default();
        for ts in 0..(SYSTEM_HISTORY_MAX as u64 + 1) {
            zero.push(sample(0, ts));
        }
        assert_eq!(zero.len(), SYSTEM_HISTORY_MAX);
    }

    #[test]
    fn telemetry_only_refreshes_data_of_the_same_session() {
        let s1 = SessionId::new();
        let s2 = SessionId::new();
        let mut state = NodeState::default();
        let caps = NodeCapabilities {
            node_type: NodeType::BaseStation,
            version: "1".into(),
            boot_id: 1,
            allowed_requests: vec![],
            allowed_telemetry: vec![],
        };
        assert!(state.apply_snapshot(&Snapshot::Capabilities(caps), s1, 10));
        assert!(state.apply_snapshot(&Snapshot::Mses(vec![]), s1, 20));
        assert!(state.apply_telemetry(&TelemetryEvent::MsDeregistration { issi: 1 }, s1, 30));
        assert_eq!(state.meta(AspectKind::Mses).unwrap().as_of_ms, Some(30));
        state.apply_telemetry(&TelemetryEvent::MsDeregistration { issi: 1 }, s2, 40);
        assert_eq!(state.meta(AspectKind::Mses).unwrap().as_of_ms, Some(30));
    }

    #[test]
    fn base_station_data_is_ignored_for_other_node_types() {
        let mut state = NodeState::default();
        assert!(!state.apply_snapshot(&Snapshot::Calls(vec![]), SessionId::new(), 1));
        assert!(!state.apply_telemetry(&TelemetryEvent::MsDeregistration { issi: 1 }, SessionId::new(), 1));
        assert!(state.apply_telemetry(&TelemetryEvent::SystemState(sample(5000, 1)), SessionId::new(), 1));
    }

    #[test]
    fn connectivity_is_tracked_for_every_node_type() {
        use tetra_netcom::protocols::netcom::telemetry::EndpointState;
        let session = SessionId::new();
        let endpoint = |state| EndpointStatus {
            kind: tetra_netcom::protocols::netcom::telemetry::EndpointKind::Netcom,
            address: "h:1".into(),
            username: None,
            tls: false,
            usage: vec![],
            authorizations: vec![],
            state,
            since_unix_ms: 0,
            is_requester: false,
        };
        let mut state = NodeState {
            kind: KindState::NetworkCore,
            ..Default::default()
        };
        assert!(state.apply_snapshot(
            &Snapshot::Connectivity {
                brew: None,
                netcom: vec![endpoint(EndpointState::Connected)],
                inbound: vec![],
            },
            session,
            1
        ));
        assert!(state.apply_telemetry(
            &TelemetryEvent::EndpointStateChanged {
                endpoint: endpoint(EndpointState::Disconnected)
            },
            session,
            2
        ));
        assert_eq!(state.connectivity.endpoints()[0].state, EndpointState::Disconnected);
        assert_eq!(state.meta(AspectKind::Connectivity).unwrap().as_of_ms, Some(2));
    }
}
