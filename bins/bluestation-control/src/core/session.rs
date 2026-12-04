//! One node connection: the [`ConnectionHandler`] the netcom server runs per accepted session.
//!
//! On connect it asks for the node's capabilities; once identified, it subscribes to every
//! telemetry kind the node allows and fetches the snapshots that seed the node's state, then
//! marks the node live. Afterwards it relays core requests to the node and feeds responses and
//! telemetry back into the core.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use tetra_netcom::ConnectionHandler;
use tetra_netcom::common::error::NetErrorType;
use tetra_netcom::protocols::netcom::codec::NetcomMessage;
use tetra_netcom::protocols::netcom::node::{NodeProfile, NodeType};
use tetra_netcom::protocols::netcom::request::{NetcomRequest, NetcomRequestType};
use tetra_netcom::protocols::netcom::response::NetcomResponse;
use tetra_netcom::protocols::netcom::telemetry::TelemetryEventType;
use tetra_netcom::ws_server::SessionEnd;
use tracing::{debug, warn};

use crate::core::link::{LinkRx, next_handle};
use crate::core::state::AspectKind;
use crate::core::{ControlCore, SessionHandle};

enum BootstrapStep {
    Subscribe(Vec<TelemetryEventType>),
    Snapshot,
}

pub struct NodeSession {
    core: ControlCore,
    session: Option<(SessionHandle, LinkRx)>,
    close: Arc<AtomicBool>,
    close_reason: Option<String>,
    capabilities_handle: Option<u32>,
    capabilities_sent: bool,
    /// Outstanding bootstrap requests; bounded by the number of bootstrap steps
    bootstrap: HashMap<u32, BootstrapStep>,
    live: bool,
}

impl NodeSession {
    pub fn new(core: ControlCore) -> Self {
        Self {
            core,
            session: None,
            close: Arc::new(AtomicBool::new(false)),
            close_reason: None,
            capabilities_handle: None,
            capabilities_sent: false,
            bootstrap: HashMap::new(),
            live: false,
        }
    }

    fn refuse(&mut self, reason: String) {
        self.close_reason = Some(reason);
        self.close.store(true, Ordering::Relaxed);
    }

    fn on_capabilities(&mut self, handle: &SessionHandle, resp: NetcomResponse, out: &mut Vec<NetcomMessage>) {
        let caps = match resp {
            NetcomResponse::Capabilities { capabilities, .. } => capabilities,
            NetcomResponse::Error { error, .. } => {
                self.core.alert(handle, format!("capabilities unavailable: {error:?}"));
                return self.refuse("capabilities unavailable".to_string());
            }
            other => {
                self.core.alert(handle, format!("unexpected answer to GetCapabilities: {other:?}"));
                return self.refuse("capabilities unavailable".to_string());
            }
        };
        let plan = match self.core.identified(handle, caps) {
            Ok(plan) => plan,
            Err(reason) => return self.refuse(reason),
        };
        if !plan.subscribe.is_empty() {
            let h = next_handle();
            self.bootstrap.insert(h, BootstrapStep::Subscribe(plan.subscribe.clone()));
            out.push(NetcomMessage::Request(NetcomRequest::TelemetrySubscribe {
                handle: h,
                kinds: plan.subscribe,
            }));
        }
        for aspect in plan.snapshots {
            let h = next_handle();
            let request = match aspect {
                AspectKind::Mses => NetcomRequest::GetMsStates { handle: h },
                AspectKind::Calls => NetcomRequest::GetCallStates { handle: h },
                AspectKind::Connectivity => NetcomRequest::GetConnectivity { handle: h },
                AspectKind::Capabilities | AspectKind::System => continue,
            };
            self.bootstrap.insert(h, BootstrapStep::Snapshot);
            out.push(NetcomMessage::Request(request));
        }
        self.check_live(handle);
    }

    fn check_live(&mut self, handle: &SessionHandle) {
        if !self.live && self.bootstrap.is_empty() {
            self.live = true;
            self.core.mark_live(handle);
        }
    }
}

impl ConnectionHandler for NodeSession {
    fn on_connected(&mut self, peer: &str, identity: Option<&str>) {
        match self.core.open_session(identity, peer) {
            Ok((handle, link_rx, close)) => {
                self.close = close;
                self.session = Some((handle, link_rx));
            }
            Err(reason) => {
                warn!("[{peer}] refused: {reason}");
                self.refuse(reason);
            }
        }
    }

    fn poll(&mut self, out: &mut Vec<NetcomMessage>) {
        let Some((_, link_rx)) = &self.session else {
            return;
        };
        if !self.capabilities_sent {
            self.capabilities_sent = true;
            let handle = next_handle();
            self.capabilities_handle = Some(handle);
            out.push(NetcomMessage::Request(NetcomRequest::GetCapabilities { handle }));
        }
        let mut requests = Vec::new();
        link_rx.drain(&mut requests);
        out.extend(requests.into_iter().map(NetcomMessage::Request));
    }

    fn on_message(&mut self, msg: NetcomMessage, out: &mut Vec<NetcomMessage>) {
        let Some((handle, _)) = &self.session else {
            return;
        };
        let handle = handle.clone();
        match msg {
            NetcomMessage::Response(resp) => {
                let h = resp.get_handle();
                if self.capabilities_handle == Some(h) {
                    self.capabilities_handle = None;
                    return self.on_capabilities(&handle, resp, out);
                }
                if let Some(step) = self.bootstrap.remove(&h) {
                    match (step, &resp) {
                        (BootstrapStep::Subscribe(kinds), NetcomResponse::Ok { .. }) => self.core.subscribed(&handle, &kinds),
                        (BootstrapStep::Subscribe(_), other) => {
                            self.core.alert(&handle, format!("telemetry subscription refused: {other:?}"))
                        }
                        (BootstrapStep::Snapshot, NetcomResponse::Error { error, .. }) => {
                            self.core.alert(&handle, format!("snapshot refused: {error:?}"))
                        }
                        (BootstrapStep::Snapshot, _) => self.core.on_response(&handle, &resp),
                    }
                    return self.check_live(&handle);
                }
                self.core.on_response(&handle, &resp);
                let fulfilled = self.session.as_ref().is_some_and(|(_, link_rx)| link_rx.fulfill(resp));
                if !fulfilled {
                    debug!("[{}] response to handle {h} arrived after its waiter gave up", handle.key);
                }
            }
            NetcomMessage::Request(NetcomRequest::GetCapabilities { handle: h }) => {
                // The control service grants its peers no authorizations.
                let capabilities = control_profile().capabilities_for(&HashSet::new());
                out.push(NetcomMessage::Response(NetcomResponse::Capabilities { handle: h, capabilities }));
            }
            NetcomMessage::Request(req) => {
                warn!("[{}] refused request {:?}", handle.key, req.get_type());
                // The peer is owed exactly one answer per request.
                out.push(NetcomMessage::Response(NetcomResponse::Error {
                    handle: req.get_handle(),
                    error: NetErrorType::InvalidCommand(format!("{:?} is not supported by this node", req.get_type())),
                }));
            }
            NetcomMessage::Telemetry(event) => self.core.on_telemetry(&handle, event),
        }
    }

    fn should_close(&mut self) -> bool {
        self.close.load(Ordering::Relaxed)
    }

    fn on_disconnected(&mut self, end: &SessionEnd) {
        if let Some((handle, link_rx)) = self.session.take() {
            link_rx.close();
            let (reason, failure) = match self.close_reason.take() {
                Some(refused) => (refused, false),
                None => (end.to_string(), end.is_failure()),
            };
            self.core.close_session(&handle, &reason, failure);
        }
    }
}

/// What the control service answers on the connections nodes make to it.
fn control_profile() -> NodeProfile {
    NodeProfile {
        node_type: NodeType::Control,
        supported_requests: vec![NetcomRequestType::GetCapabilities],
        supported_telemetry: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use tetra_netcom::protocols::netcom::node::NodeCapabilities;
    use tetra_netcom::protocols::netcom::telemetry::{SystemState, TelemetryEvent};

    use super::*;
    use crate::core::action::{Action, Origin};
    use crate::core::error::ControlError;
    use crate::core::event::{BusItem, CommandStatus, EventKind};
    use crate::core::registry::{Freshness, NodeStatus, SessionPhase};
    use crate::core::store::testing::RecordingStore;
    use crate::core::store::{StoredNode, WriteOp};
    use crate::core::testing::{core_with, declared, settings};
    use crate::core::view::KindView;

    fn web_origin() -> Origin {
        Origin::Web { username: "alice".into() }
    }

    fn bs_caps(boot_id: u64) -> NodeCapabilities {
        NodeCapabilities {
            node_type: NodeType::BaseStation,
            version: "0.6.1".into(),
            boot_id,
            allowed_requests: vec![
                NetcomRequestType::GetCapabilities,
                NetcomRequestType::TelemetrySubscribe,
                NetcomRequestType::GetMsStates,
                NetcomRequestType::GetCallStates,
                NetcomRequestType::GetConnectivity,
                NetcomRequestType::ControlLst,
            ],
            allowed_telemetry: vec![TelemetryEventType::MsState, TelemetryEventType::SystemState],
        }
    }

    fn system_state() -> TelemetryEvent {
        TelemetryEvent::SystemState(SystemState {
            ts_unix_ms: 0,
            tdma_time: None,
            interval_ms: 5000,
            uptime_s: 1,
            proc_cpu_pct: 0.0,
            sys_cpu_pct: 0.0,
            load_avg: [0.0; 3],
            proc_rss_bytes: 0,
            mem_total_bytes: 0,
            mem_available_bytes: 0,
        })
    }

    /// Drives a session the way the netcom server would.
    struct Peer {
        session: NodeSession,
    }

    impl Peer {
        fn connect(core: &ControlCore, identity: Option<&str>) -> Self {
            let mut session = NodeSession::new(core.clone());
            session.on_connected("10.0.0.1:5000", identity);
            Self { session }
        }

        fn poll(&mut self) -> Vec<NetcomMessage> {
            let mut out = Vec::new();
            self.session.poll(&mut out);
            out
        }

        fn send(&mut self, msg: NetcomMessage) -> Vec<NetcomMessage> {
            let mut out = Vec::new();
            self.session.on_message(msg, &mut out);
            out
        }

        /// Answer GetCapabilities and every bootstrap request successfully.
        fn bootstrap(&mut self, caps: NodeCapabilities) {
            let Some(NetcomMessage::Request(NetcomRequest::GetCapabilities { handle })) = self.poll().pop() else {
                panic!("expected GetCapabilities");
            };
            let requests = self.send(NetcomMessage::Response(NetcomResponse::Capabilities {
                handle,
                capabilities: caps,
            }));
            for req in requests {
                let NetcomMessage::Request(req) = req else { panic!() };
                let handle = req.get_handle();
                let resp = match req {
                    NetcomRequest::TelemetrySubscribe { .. } => NetcomResponse::Ok { handle },
                    NetcomRequest::GetMsStates { .. } => NetcomResponse::MsStates { handle, mses: vec![] },
                    NetcomRequest::GetCallStates { .. } => NetcomResponse::CallStates { handle, calls: vec![] },
                    NetcomRequest::GetConnectivity { .. } => NetcomResponse::Connectivity {
                        handle,
                        brew: None,
                        netcom: vec![],
                        inbound: vec![],
                    },
                    other => panic!("unexpected bootstrap request {other:?}"),
                };
                assert!(self.send(NetcomMessage::Response(resp)).is_empty());
            }
        }
    }

    fn status(core: &ControlCore, key: &str) -> NodeStatus {
        core.node(key).unwrap().summary.status
    }

    #[test]
    fn declared_node_is_bootstrapped_to_live() {
        let store = Arc::new(RecordingStore::default());
        let core = core_with(store.clone(), &[declared("bs1", NodeType::BaseStation)]);
        assert_eq!(status(&core, "bs1"), NodeStatus::Unknown);

        let mut peer = Peer::connect(&core, Some("bs1"));
        assert_eq!(
            status(&core, "bs1"),
            NodeStatus::Online {
                phase: SessionPhase::Connecting
            }
        );
        peer.bootstrap(bs_caps(1));
        assert_eq!(status(&core, "bs1"), NodeStatus::Online { phase: SessionPhase::Live });

        peer.send(NetcomMessage::Telemetry(system_state()));
        let detail = core.node("bs1").unwrap();
        assert_eq!(detail.capabilities.freshness, Freshness::Live);
        assert_eq!(detail.system.freshness, Freshness::Live);
        let KindView::BaseStation { mses, calls, .. } = detail.kind else {
            panic!()
        };
        assert_eq!(mses.freshness, Freshness::Live);
        // Calls were fetched, but CallState telemetry is not allowed, so they cannot stay current.
        assert_eq!(calls.freshness, Freshness::Stale);

        let ops = store.ops.lock().unwrap();
        assert!(ops.iter().any(|op| matches!(op, WriteOp::SystemSample { .. })));
        assert!(ops.iter().any(|op| matches!(op, WriteOp::Event { category: "snapshot", .. })));
    }

    #[test]
    fn shutdown_closes_open_sessions() {
        let store = Arc::new(RecordingStore::default());
        let core = core_with(store.clone(), &[declared("bs1", NodeType::BaseStation)]);
        let mut peer = Peer::connect(&core, Some("bs1"));
        core.shutdown();
        assert!(peer.session.should_close());
        let ops = store.ops.lock().unwrap();
        assert!(
            matches!(ops.first(), Some(WriteOp::CloseDanglingSessions { .. })),
            "crash leftovers closed at startup"
        );
        assert!(
            ops.iter()
                .any(|op| matches!(op, WriteOp::SessionClosed { reason, .. } if reason == "control service stopped"))
        );
    }

    #[test]
    fn services_report_connectivity_too() {
        let core = core_with(Arc::default(), &[declared("sub", NodeType::SubscriberService)]);
        let mut caps = tetra_netcom::client::runtime::service_profile(NodeType::SubscriberService).capabilities_for(
            &[tetra_netcom::protocols::netcom::NetcomAuthorization::Telemetry]
                .into_iter()
                .collect(),
        );
        caps.boot_id = 1;
        let mut peer = Peer::connect(&core, Some("sub"));
        peer.bootstrap(caps);
        let detail = core.node("sub").unwrap();
        assert_eq!(detail.summary.status, NodeStatus::Online { phase: SessionPhase::Live });
        assert_eq!(detail.connectivity.freshness, Freshness::Live);
        assert!(matches!(detail.kind, KindView::SubscriberService));
    }

    #[test]
    fn links_between_nodes_are_matched_remembered_and_kept() {
        use tetra_netcom::protocols::netcom::telemetry::{EndpointKind, EndpointState, EndpointStatus, InboundSession};

        let store = Arc::new(RecordingStore::default());
        let core = core_with(
            store.clone(),
            &[declared("bs1", NodeType::BaseStation), declared("core", NodeType::NetworkCore)],
        );
        let connectivity = |netcom, inbound| {
            NetcomMessage::Response(NetcomResponse::Connectivity {
                handle: 999_999,
                brew: None,
                netcom,
                inbound,
            })
        };
        let mut bs = Peer::connect(&core, Some("bs1"));
        bs.bootstrap(bs_caps(1));
        let mut caps = bs_caps(2);
        caps.node_type = NodeType::NetworkCore;
        let mut nc = Peer::connect(&core, Some("core"));
        nc.bootstrap(caps);

        let brew = |state| EndpointStatus {
            kind: EndpointKind::Brew,
            address: "core.lan:443".into(),
            username: Some("1000001".into()),
            tls: true,
            usage: vec![],
            authorizations: vec![],
            state,
            since_unix_ms: 0,
            is_requester: false,
        };
        bs.send(connectivity(vec![brew(EndpointState::Connected)], vec![]));
        nc.send(connectivity(
            vec![],
            vec![InboundSession {
                kind: EndpointKind::Brew,
                username: Some("1000001".into()),
                peer: "10.0.0.1:5000".into(),
                since_unix_ms: 0,
            }],
        ));

        let bs_to_core = |core: &ControlCore| {
            core.overview()
                .topology
                .links
                .into_iter()
                .find(|l| l.from == "node:bs1" && l.to == "node:core")
        };
        let link = bs_to_core(&core).expect("matched by username");
        assert!(!link.remembered);
        let stored = store
            .ops
            .lock()
            .unwrap()
            .iter()
            .filter(|op| matches!(op, WriteOp::LinkMatched(l) if l.source == "bs1" && l.target == "core"))
            .count();
        assert_eq!(stored, 1, "stored once, not on every update");

        // The core loses the session: the link is still drawn to it, now from memory.
        nc.send(connectivity(vec![], vec![]));
        bs.send(connectivity(vec![brew(EndpointState::Disconnected)], vec![]));
        let link = bs_to_core(&core).expect("remembered");
        assert!(link.remembered);
        assert_eq!(link.state, crate::core::topology::LinkState::Disconnected);

        let summary = core.overview().nodes.into_iter().find(|n| n.key == "bs1").unwrap();
        assert_eq!(summary.ms_count.map(|c| c.data), Some(0));
    }

    #[test]
    fn disconnect_keeps_state_as_stale() {
        let core = core_with(Arc::default(), &[declared("bs1", NodeType::BaseStation)]);
        let mut peer = Peer::connect(&core, Some("bs1"));
        peer.bootstrap(bs_caps(1));
        peer.session.on_disconnected(&SessionEnd::ClosedByPeer);

        assert_eq!(status(&core, "bs1"), NodeStatus::Stale);
        let detail = core.node("bs1").unwrap();
        assert_eq!(detail.capabilities.freshness, Freshness::Stale);
        assert!(detail.capabilities.data.is_some(), "last known data is kept");
    }

    #[test]
    fn node_reporting_another_type_is_refused() {
        let core = core_with(Arc::default(), &[declared("bs1", NodeType::BaseStation)]);
        let events = core.subscribe();
        let mut peer = Peer::connect(&core, Some("bs1"));
        let Some(NetcomMessage::Request(NetcomRequest::GetCapabilities { handle })) = peer.poll().pop() else {
            panic!()
        };
        let mut caps = bs_caps(1);
        caps.node_type = NodeType::NetworkCore;
        let sent = peer.send(NetcomMessage::Response(NetcomResponse::Capabilities {
            handle,
            capabilities: caps,
        }));
        assert!(sent.is_empty(), "no bootstrap for a refused node");
        assert!(peer.session.should_close());

        let rejected = std::iter::from_fn(|| events.try_recv())
            .any(|item| matches!(item, BusItem::Event(e) if matches!(e.kind, EventKind::NodeRejected { .. })));
        assert!(rejected);
        assert!(core.node("bs1").unwrap().capabilities.data.is_none());
    }

    #[test]
    fn undeclared_and_anonymous_nodes_are_refused_by_default() {
        let core = core_with(Arc::default(), &[declared("bs1", NodeType::BaseStation)]);
        let mut stranger = Peer::connect(&core, Some("bs2"));
        assert!(stranger.session.should_close());
        assert!(stranger.poll().is_empty());
        let mut anonymous = Peer::connect(&core, None);
        assert!(anonymous.session.should_close() && core.overview().nodes.len() == 1);
    }

    #[test]
    fn anonymous_nodes_are_forgotten_on_disconnect() {
        let mut settings = settings();
        settings.allow_anonymous = true;
        let core = ControlCore::new(settings, &[], Arc::new(RecordingStore::default())).unwrap();
        let mut peer = Peer::connect(&core, None);
        peer.bootstrap(bs_caps(1));
        assert_eq!(core.overview().nodes.len(), 1);
        peer.session.on_disconnected(&SessionEnd::ClosedByPeer);
        assert!(core.overview().nodes.is_empty());
    }

    #[test]
    fn newer_connection_supersedes_the_older_one() {
        let core = core_with(Arc::default(), &[declared("bs1", NodeType::BaseStation)]);
        let mut first = Peer::connect(&core, Some("bs1"));
        first.bootstrap(bs_caps(1));
        let mut second = Peer::connect(&core, Some("bs1"));
        assert!(first.session.should_close());
        second.bootstrap(bs_caps(1));

        // Late traffic and the disconnect of the old session must not touch the new one.
        first.send(NetcomMessage::Telemetry(system_state()));
        first.session.on_disconnected(&SessionEnd::ClosedByPeer);
        assert_eq!(status(&core, "bs1"), NodeStatus::Online { phase: SessionPhase::Live });
        assert!(core.node("bs1").unwrap().system.data.is_none());
    }

    #[test]
    fn restart_since_last_seen_is_reported() {
        let store = Arc::new(RecordingStore {
            nodes: vec![StoredNode {
                key: "bs1".into(),
                declared_type: Some(NodeType::BaseStation),
                label: "old label".into(),
                first_seen_ms: Some(1),
                last_seen_ms: Some(2),
                last_boot_id: Some(7),
                last_version: Some("0.5".into()),
            }],
            last_seq: 100,
            ..Default::default()
        });
        let core = core_with(store, &[declared("bs1", NodeType::BaseStation)]);
        assert_eq!(core.node("bs1").unwrap().summary.last_seen_ms, Some(2), "history from earlier runs");
        assert_eq!(core.node("bs1").unwrap().summary.label, "label-bs1", "the clients file wins");
        let events = core.subscribe();
        Peer::connect(&core, Some("bs1")).bootstrap(bs_caps(8));

        let seqs: Vec<(u64, bool)> = std::iter::from_fn(|| events.try_recv())
            .filter_map(|item| match item {
                BusItem::Event(e) => Some((
                    e.seq,
                    matches!(
                        e.kind,
                        EventKind::NodeRestarted {
                            previous_boot_id: 7,
                            boot_id: 8
                        }
                    ),
                )),
                BusItem::Resync => None,
            })
            .collect();
        assert!(seqs.iter().any(|(_, restarted)| *restarted));
        assert_eq!(seqs.first().map(|(s, _)| *s), Some(101), "seq continues from the store");
        assert!(seqs.windows(2).all(|w| w[1].0 == w[0].0 + 1), "events are gap-free and ordered");
    }

    #[test]
    fn retired_nodes_are_kept_read_only() {
        let store = Arc::new(RecordingStore {
            nodes: vec![StoredNode {
                key: "old".into(),
                declared_type: Some(NodeType::BaseStation),
                label: "Old site".into(),
                first_seen_ms: None,
                last_seen_ms: None,
                last_boot_id: None,
                last_version: None,
            }],
            ..Default::default()
        });
        let core = core_with(store, &[]);
        assert_eq!(core.node("old").unwrap().summary.origin, crate::core::identity::NodeOrigin::Retired);
        assert!(Peer::connect(&core, Some("old")).session.should_close());
    }

    #[test]
    fn system_state_is_not_stored_when_disabled() {
        let store = Arc::new(RecordingStore::default());
        let mut settings = settings();
        settings.log_system_state = false;
        let core = ControlCore::new(settings, &[declared("bs1", NodeType::BaseStation)], store.clone()).unwrap();
        let mut peer = Peer::connect(&core, Some("bs1"));
        peer.bootstrap(bs_caps(1));
        peer.send(NetcomMessage::Telemetry(system_state()));
        assert!(core.node("bs1").unwrap().system.data.is_some(), "still shown live");
        assert!(
            !store
                .ops
                .lock()
                .unwrap()
                .iter()
                .any(|op| matches!(op, WriteOp::SystemSample { .. }))
        );
    }

    #[test]
    fn actions_are_checked_logged_sent_and_completed() {
        let store = Arc::new(RecordingStore::default());
        let core = core_with(
            store.clone(),
            &[declared("bs1", NodeType::BaseStation), declared("bs2", NodeType::BaseStation)],
        );
        let enter_lst = Action::ControlLst { enter_lst: true };

        assert_eq!(
            core.execute("bs1", enter_lst.clone(), web_origin()).unwrap_err(),
            ControlError::NotConnected("bs1".into())
        );
        let mut peer = Peer::connect(&core, Some("bs1"));
        peer.bootstrap(bs_caps(1));
        let mut restricted = Peer::connect(&core, Some("bs2"));
        let mut caps = bs_caps(2);
        caps.allowed_requests.retain(|r| *r != NetcomRequestType::ControlLst);
        restricted.bootstrap(caps);
        assert_eq!(
            core.execute("bs2", enter_lst.clone(), web_origin()).unwrap_err(),
            ControlError::NotAllowed(NetcomRequestType::ControlLst)
        );
        let rejected = store
            .ops
            .lock()
            .unwrap()
            .iter()
            .filter(|op| matches!(op, WriteOp::Command(r) if r.status == CommandStatus::Rejected))
            .count();
        assert_eq!(rejected, 2, "refused actions are logged too");

        let worker_core = core.clone();
        let worker = std::thread::spawn(move || worker_core.execute("bs1", enter_lst, web_origin()));
        let request = loop {
            if let Some(NetcomMessage::Request(req)) = peer.poll().pop() {
                break req;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        };
        assert!(matches!(request, NetcomRequest::ControlLst { enter_lst: true, .. }));
        {
            let commands = store.commands.lock().unwrap();
            assert_eq!(commands.len(), 1, "logged before it was sent");
            assert_eq!(commands[0].operator.as_deref(), Some("alice"));
        }
        peer.send(NetcomMessage::Response(NetcomResponse::Ok {
            handle: request.get_handle(),
        }));
        let outcome = worker.join().unwrap().unwrap();
        assert_eq!(outcome.status, CommandStatus::Ok);
        assert!(store.ops.lock().unwrap().iter().any(|op| matches!(
            op,
            WriteOp::CommandCompleted {
                status: CommandStatus::Ok,
                ..
            }
        )));
    }

    #[test]
    fn actions_fail_closed_without_a_command_log() {
        let store = Arc::new(RecordingStore::default());
        let core = core_with(store.clone(), &[declared("bs1", NodeType::BaseStation)]);
        let mut peer = Peer::connect(&core, Some("bs1"));
        peer.bootstrap(bs_caps(1));
        store.refuse_commands.store(true, std::sync::atomic::Ordering::Relaxed);
        assert!(matches!(
            core.execute("bs1", Action::ControlLst { enter_lst: true }, web_origin()),
            Err(ControlError::StoreUnavailable(_))
        ));
        assert!(peer.poll().is_empty(), "nothing went on the wire");
    }

    #[test]
    fn unanswered_action_times_out_and_releases_its_slot() {
        let core = core_with(Arc::default(), &[declared("bs1", NodeType::BaseStation)]);
        let mut peer = Peer::connect(&core, Some("bs1"));
        peer.bootstrap(bs_caps(1));
        assert_eq!(
            core.execute("bs1", Action::ControlLst { enter_lst: false }, web_origin())
                .unwrap_err(),
            ControlError::Timeout
        );
        let Some(NetcomMessage::Request(req)) = peer.poll().pop() else {
            panic!()
        };
        // The late answer is dropped without effect.
        assert!(
            peer.send(NetcomMessage::Response(NetcomResponse::Ok { handle: req.get_handle() }))
                .is_empty()
        );
    }

    #[test]
    fn node_requests_other_than_capabilities_are_refused() {
        let core = core_with(Arc::default(), &[declared("bs1", NodeType::BaseStation)]);
        let mut peer = Peer::connect(&core, Some("bs1"));
        match peer
            .send(NetcomMessage::Request(NetcomRequest::GetCapabilities { handle: 3 }))
            .pop()
        {
            Some(NetcomMessage::Response(NetcomResponse::Capabilities { handle: 3, capabilities })) => {
                assert_eq!(capabilities.node_type, NodeType::Control);
                assert_eq!(capabilities.allowed_requests, vec![NetcomRequestType::GetCapabilities]);
            }
            other => panic!("unexpected {other:?}"),
        }
        assert!(matches!(
            peer.send(NetcomMessage::Request(NetcomRequest::GetMsStates { handle: 4 })).pop(),
            Some(NetcomMessage::Response(NetcomResponse::Error { handle: 4, .. }))
        ));
    }
}
