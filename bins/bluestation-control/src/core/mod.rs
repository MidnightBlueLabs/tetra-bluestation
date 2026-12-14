//! Interface-agnostic core of the control service: accepts node sessions, maintains the state
//! of every node, logs history to the [`store`], and offers frontends one facade,
//! [`ControlCore`], to read views, execute actions and follow events.
//!
//! Frontends depend only on [`ControlCore`] and the `action`, `event` and `view` types.

pub mod action;
pub mod calls;
pub mod error;
pub mod event;
pub mod identity;
pub mod link;
pub mod provisioning;
pub mod registry;
pub mod session;
pub mod state;
pub mod store;
pub mod topology;
pub mod view;

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use crossbeam_channel::RecvTimeoutError;
use tetra_netcom::client::format_duration;
use tetra_netcom::protocols::netcom::node::{NodeCapabilities, NodeType};
use tetra_netcom::protocols::netcom::request::NetcomRequestType;
use tetra_netcom::protocols::netcom::response::NetcomResponse;
use tetra_netcom::protocols::netcom::telemetry::{TelemetryEvent, TelemetryEventType};
use tracing::{debug, info, warn};

use action::{Action, ActionOutcome, Origin, response_status};
use error::ControlError;
use event::{AuthEventKind, CommandStatus, ControlEvent, EventBus, EventKind, Subscription};
use identity::{NodeKey, NodeOrigin, SessionId, anonymous_key};
use link::LinkRx;
use registry::{ActiveSession, Network, NodeHistory, NodeRecord, SessionPhase};
use state::provisioning::{MirrorUpdate, ProvisioningFetch};
use state::{AspectKind, KindState, NodeState, Snapshot};
use store::{CommandRecord, Store, WriteOp};
use view::{NetworkOverview, NodeDetail};

/// Wall-clock time in milliseconds since the Unix epoch.
pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// Default time an action waits for the node's response.
pub const ACTION_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone)]
pub struct CoreSettings {
    /// Accept undeclared nodes without credentials (development only)
    pub allow_anonymous: bool,
    /// Store `SystemState` telemetry in the database
    pub log_system_state: bool,
    pub action_timeout: Duration,
}

/// A node the clients file declares.
#[derive(Debug, Clone)]
pub struct DeclaredNode {
    pub key: NodeKey,
    pub label: String,
    pub node_type: NodeType,
}

/// Identifies one accepted session to the core.
#[derive(Debug, Clone)]
pub struct SessionHandle {
    pub key: NodeKey,
    pub id: SessionId,
}

/// What a session must send once its node is identified.
#[derive(Debug, Default, PartialEq)]
pub struct BootstrapPlan {
    pub subscribe: Vec<TelemetryEventType>,
    pub snapshots: Vec<AspectKind>,
    /// Subscriber service: retrieve its subscriber provisioning
    pub provisioning: Option<ProvisioningFetch>,
    /// Subscriber service: list its CCKs
    pub list_ccks: bool,
}

struct Inner {
    settings: CoreSettings,
    network: RwLock<Network>,
    bus: EventBus,
    store: Arc<dyn Store>,
}

/// Cheap to clone; all clones share the same state.
#[derive(Clone)]
pub struct ControlCore {
    inner: Arc<Inner>,
}

/// One state mutation: allocates event sequence numbers, persists and publishes, all while the
/// state lock is held.
struct Tx<'a> {
    net: &'a mut Network,
    inner: &'a Inner,
    now: u64,
}

impl Tx<'_> {
    fn emit(&mut self, node: Option<&str>, session: Option<SessionId>, kind: EventKind) {
        self.net.seq += 1;
        let seq = self.net.seq;
        if let Some(p) = kind.persisted() {
            self.inner.store.submit(WriteOp::Event {
                seq,
                ts_ms: self.now,
                key: node.map(str::to_string),
                session_id: session,
                category: p.category,
                kind: p.kind,
                payload: p.payload,
            });
        }
        if let (
            EventKind::Telemetry {
                event: TelemetryEvent::SystemState(sample),
            },
            Some(key),
            Some(session_id),
        ) = (&kind, node, session)
            && self.inner.settings.log_system_state
        {
            self.inner.store.submit(WriteOp::SystemSample {
                key: key.to_string(),
                session_id,
                sample: sample.clone(),
            });
        }
        self.inner.bus.publish(Arc::new(ControlEvent {
            seq,
            ts_ms: self.now,
            node: node.map(str::to_string),
            kind,
        }));
    }

    fn store(&self, op: WriteOp) {
        self.inner.store.submit(op);
    }

    /// Remember the links whose two ends currently match, so they can still be drawn when one
    /// end goes away. Only declared nodes are remembered.
    fn learn_links(&mut self) {
        let (_, learned) = topology::compute(self.net, self.now);
        for l in learned {
            let declared = |key: &str| self.net.nodes.get(key).is_some_and(|n| n.origin == NodeOrigin::Declared);
            if !declared(&l.key.source) || !declared(&l.target) {
                continue;
            }
            let remembered = topology::Remembered {
                username: l.username.clone(),
                target: l.target.clone(),
                matched_ms: self.now,
            };
            if self.net.links.learn(l.key.clone(), remembered) {
                self.inner.store.submit(WriteOp::LinkMatched(store::StoredLink {
                    source: l.key.source,
                    kind: l.key.kind,
                    address: l.key.address,
                    username: l.username,
                    target: l.target,
                    matched_ms: self.now,
                }));
            }
        }
    }

    /// The node of a session, if that session is still the node's current one.
    fn current(&mut self, h: &SessionHandle) -> Option<&mut NodeRecord> {
        self.net.nodes.get_mut(&h.key).filter(|n| n.is_current(h.id))
    }
}

impl ControlCore {
    /// Build the core from the declared nodes and what the store remembers.
    pub fn new(settings: CoreSettings, declared: &[DeclaredNode], store: Arc<dyn Store>) -> Result<Self, String> {
        let stored = store.load_nodes()?;
        let seq = store.last_seq()?;
        let mut links = topology::LinkMemory::default();
        for l in store.load_links(topology::LINK_MEMORY_MAX)? {
            links.learn(
                topology::LinkKey {
                    source: l.source,
                    kind: l.kind,
                    address: l.address,
                },
                topology::Remembered {
                    username: l.username,
                    target: l.target,
                    matched_ms: l.matched_ms,
                },
            );
        }

        let mut nodes = BTreeMap::new();
        for d in declared {
            let record = NodeRecord::new(d.key.clone(), d.label.clone(), NodeOrigin::Declared, Some(d.node_type));
            nodes.insert(d.key.clone(), record);
        }
        for s in stored {
            let record = nodes
                .entry(s.key.clone())
                .or_insert_with(|| NodeRecord::new(s.key.clone(), s.label.clone(), NodeOrigin::Retired, s.declared_type));
            record.history = NodeHistory {
                first_seen_ms: s.first_seen_ms,
                last_seen_ms: s.last_seen_ms,
                last_boot_id: s.last_boot_id,
                last_version: s.last_version,
            };
        }
        store.submit(WriteOp::CloseDanglingSessions { ts_ms: now_ms() });
        store.submit(WriteOp::SyncDeclared {
            nodes: declared.iter().map(|d| (d.key.clone(), d.node_type, d.label.clone())).collect(),
        });

        Ok(Self {
            inner: Arc::new(Inner {
                settings,
                network: RwLock::new(Network { seq, nodes, links }),
                bus: EventBus::default(),
                store,
            }),
        })
    }

    fn mutate<R>(&self, f: impl FnOnce(&mut Tx) -> R) -> R {
        let mut net = self.inner.network.write().unwrap();
        let mut tx = Tx {
            net: &mut net,
            inner: &self.inner,
            now: now_ms(),
        };
        f(&mut tx)
    }

    // --- Frontend API -----------------------------------------------------------------------

    pub fn subscribe(&self) -> Subscription {
        self.inner.bus.subscribe()
    }

    pub fn overview(&self) -> NetworkOverview {
        let net = self.inner.network.read().unwrap();
        let now = now_ms();
        let mirrored = provisioning::mirrored_version(&net);
        NetworkOverview {
            seq: net.seq,
            nodes: net.nodes.values().map(|n| view::summary(n, now, mirrored)).collect(),
            topology: topology::compute(&net, now).0,
            store: self.inner.store.health(),
        }
    }

    /// Every ongoing call in the network, joined across the base stations that report it.
    pub fn calls(&self) -> calls::CallOverview {
        let net = self.inner.network.read().unwrap();
        calls::CallOverview {
            seq: net.seq,
            calls: calls::compute(&net, now_ms()),
        }
    }

    pub fn node(&self, key: &str) -> Option<NodeDetail> {
        let net = self.inner.network.read().unwrap();
        let mirrored = provisioning::mirrored_version(&net);
        net.nodes.get(key).map(|n| view::detail(n, net.seq, now_ms(), mirrored))
    }

    /// The subscriber provisioning mirrored from the authoritative subscriber service, its CCK
    /// identifiers, and how far each base station applied it.
    pub fn provisioning(&self) -> provisioning::ProvisioningView {
        let net = self.inner.network.read().unwrap();
        provisioning::view(&net, now_ms())
    }

    /// Execute a provisioning action at the one subscriber service the provisioning is managed
    /// at; see [`execute`](Self::execute). Refused if no single such service is connected.
    pub fn execute_provisioning(&self, action: Action, origin: Origin) -> Result<ActionOutcome, ControlError> {
        let target = {
            let net = self.inner.network.read().unwrap();
            provisioning::authority(&net)
                .map(|n| n.key.clone())
                .map_err(|e| (provisioning::refusal_keys(&net), e))
        };
        match target {
            Ok(key) => self.execute(&key, action, origin),
            Err((keys, e)) => {
                for key in keys {
                    self.reject(&key, &origin, Some(&action), &e.to_string());
                }
                Err(e)
            }
        }
    }

    /// Log a provisioning action a frontend refused before it became an [`Action`].
    pub fn record_refused_provisioning(&self, origin: &Origin, reason: &str) {
        let keys = provisioning::refusal_keys(&self.inner.network.read().unwrap());
        for key in keys {
            self.reject(&key, origin, None, reason);
        }
    }

    /// A page of the stored event and command history. Reads the database; call it off async
    /// executors.
    pub fn history(&self, query: &store::HistoryQuery) -> Result<store::HistoryPage, String> {
        self.inner.store.history(query)
    }

    /// The nodes and event types in the stored history.
    pub fn history_facets(&self) -> Result<store::HistoryFacets, String> {
        self.inner.store.history_facets()
    }

    pub fn has_node(&self, key: &str) -> bool {
        self.inner.network.read().unwrap().nodes.contains_key(key)
    }

    /// Validate an action against the node's capabilities, log it, send it, and wait for the
    /// response. Blocks for up to the action timeout. Every attempt is logged, including
    /// refused ones; if the log cannot be written, the action is refused (fail closed).
    pub fn execute(&self, key: &str, action: Action, origin: Origin) -> Result<ActionOutcome, ControlError> {
        let requested_ms = now_ms();
        let cmd_id = uuid::Uuid::new_v4().to_string();
        let record = |session_id, request_type: String, status, error| CommandRecord {
            cmd_id: cmd_id.clone(),
            requested_ms,
            origin: origin.name(),
            operator: origin.operator().map(str::to_string),
            node_key: key.to_string(),
            session_id,
            action: serde_json::to_string(&action).unwrap_or_default(),
            request_type,
            status,
            error,
        };

        let request_type = action.request_type();
        let checked = (|| {
            let net = self.inner.network.read().unwrap();
            let node = net.nodes.get(key).ok_or_else(|| ControlError::UnknownNode(key.to_string()))?;
            let active = node.active.as_ref().ok_or_else(|| ControlError::NotConnected(key.to_string()))?;
            let caps = node
                .state
                .capabilities
                .as_ref()
                .filter(|_| active.phase != SessionPhase::Connecting)
                .ok_or_else(|| ControlError::NotIdentified(key.to_string()))?;
            if !caps.allowed_requests.contains(&request_type) {
                return Err(ControlError::NotAllowed(request_type));
            }
            if action.is_provisioning() {
                let authority = provisioning::authority(&net)?;
                if authority.key != key {
                    return Err(ControlError::NoProvisioningAuthority(format!(
                        "the subscriber provisioning is managed at '{}', not '{key}'",
                        authority.key
                    )));
                }
            }
            Ok((active.link.clone(), active.id))
        })();
        let (link, session_id) = match checked {
            Ok(ok) => ok,
            Err(e) => {
                self.inner.store.submit(WriteOp::Command(record(
                    None,
                    format!("{request_type:?}"),
                    CommandStatus::Rejected,
                    Some(e.to_string()),
                )));
                return Err(e);
            }
        };

        self.inner
            .store
            .begin_command(record(Some(session_id), format!("{request_type:?}"), CommandStatus::Pending, None))
            .map_err(ControlError::StoreUnavailable)?;

        let sent = link.request(|handle| action.to_request(handle));
        let (handle, outcome) = match sent {
            Ok((handle, rx)) => match rx.recv_timeout(self.inner.settings.action_timeout) {
                Ok(resp) => (Some(handle), Ok(resp)),
                Err(RecvTimeoutError::Timeout) => {
                    link.cancel(handle);
                    (Some(handle), Err(ControlError::Timeout))
                }
                Err(RecvTimeoutError::Disconnected) => (Some(handle), Err(ControlError::Disconnected)),
            },
            Err(e) => (None, Err(e)),
        };

        let (status, result, error) = match &outcome {
            Ok(resp) => (response_status(resp), serde_json::to_string(resp).ok(), None),
            Err(ControlError::Timeout) => (CommandStatus::Timeout, None, Some(ControlError::Timeout.to_string())),
            Err(ControlError::Disconnected) => (CommandStatus::Disconnected, None, Some(ControlError::Disconnected.to_string())),
            Err(e) => (CommandStatus::Failed, None, Some(e.to_string())),
        };
        self.mutate(|tx| {
            tx.store(WriteOp::CommandCompleted {
                cmd_id: cmd_id.clone(),
                ts_ms: tx.now,
                status,
                handle,
                result,
                error: error.clone(),
            });
            tx.emit(
                Some(key),
                Some(session_id),
                EventKind::ActionCompleted {
                    cmd_id: cmd_id.clone(),
                    action: action.name().to_string(),
                    status,
                    detail: error,
                },
            );
        });

        outcome.map(|response| ActionOutcome { cmd_id, status, response })
    }

    /// Log a command request a frontend refused before it became an [`Action`], e.g. one
    /// with malformed parameters.
    pub fn record_refused(&self, key: &str, origin: &Origin, reason: &str) {
        self.reject(key, origin, None, reason);
    }

    fn reject(&self, key: &str, origin: &Origin, action: Option<&Action>, reason: &str) {
        self.inner.store.submit(WriteOp::Command(CommandRecord {
            cmd_id: uuid::Uuid::new_v4().to_string(),
            requested_ms: now_ms(),
            origin: origin.name(),
            operator: origin.operator().map(str::to_string),
            node_key: key.to_string(),
            session_id: None,
            action: action.map_or_else(|| "null".to_string(), |a| serde_json::to_string(a).unwrap_or_default()),
            request_type: action.map(|a| format!("{:?}", a.request_type())).unwrap_or_default(),
            status: CommandStatus::Rejected,
            error: Some(reason.to_string()),
        }));
    }

    /// Record a dashboard authentication event.
    pub fn record_auth(&self, event: AuthEventKind, username: Option<&str>, remote: &str) {
        self.mutate(|tx| {
            tx.emit(
                None,
                None,
                EventKind::Auth {
                    event,
                    username: username.map(str::to_string),
                    remote: remote.to_string(),
                },
            )
        });
    }

    /// Close the open sessions in the log and commit everything pending to the database.
    pub fn shutdown(&self) {
        self.mutate(|tx| {
            let now = tx.now;
            for node in tx.net.nodes.values_mut() {
                let Some(active) = node.active.take() else {
                    continue;
                };
                active.close.store(true, Ordering::Relaxed);
                tx.inner.store.submit(WriteOp::SessionClosed {
                    session_id: active.id,
                    ts_ms: now,
                    reason: "control service stopped".to_string(),
                });
                if node.origin != NodeOrigin::Anonymous {
                    tx.inner.store.submit(WriteOp::NodeSeen {
                        key: node.key.clone(),
                        ts_ms: now,
                    });
                }
            }
        });
        self.inner.store.close();
    }

    // --- Session API (used by `session::NodeSession`) -------------------------------------

    /// Admit a new connection. A declared node that is already connected keeps only the newest
    /// connection: the older session is told to close.
    pub(crate) fn open_session(&self, identity: Option<&str>, peer: &str) -> Result<(SessionHandle, LinkRx, Arc<AtomicBool>), String> {
        let anonymous = self.inner.settings.allow_anonymous;
        self.mutate(|tx| {
            let key = match identity {
                Some(id) => match tx.net.nodes.get(id) {
                    Some(n) if n.origin == NodeOrigin::Declared => id.to_string(),
                    _ => {
                        let reason = format!("'{id}' is not a declared node");
                        tx.emit(
                            None,
                            None,
                            EventKind::NodeRejected {
                                peer: peer.to_string(),
                                reason: reason.clone(),
                            },
                        );
                        return Err(reason);
                    }
                },
                None if anonymous => {
                    let key = anonymous_key(peer);
                    tx.net
                        .nodes
                        .entry(key.clone())
                        .or_insert_with(|| NodeRecord::new(key.clone(), key.clone(), NodeOrigin::Anonymous, None));
                    key
                }
                None => {
                    let reason = "anonymous nodes are not accepted".to_string();
                    tx.emit(
                        None,
                        None,
                        EventKind::NodeRejected {
                            peer: peer.to_string(),
                            reason: reason.clone(),
                        },
                    );
                    return Err(reason);
                }
            };

            let now = tx.now;
            let id = SessionId::new();
            let (link, link_rx) = link::link();
            let close = Arc::new(AtomicBool::new(false));
            let node = tx.net.nodes.get_mut(&key).expect("inserted or checked above");
            let superseded = node.active.take();
            node.active = Some(ActiveSession {
                id,
                peer: peer.to_string(),
                connected_ms: now,
                link,
                phase: SessionPhase::Connecting,
                subscribed: Default::default(),
                close: close.clone(),
            });
            node.seen_this_run = true;

            if let Some(old) = superseded {
                old.close.store(true, Ordering::Relaxed);
                let reason = "superseded by a new connection".to_string();
                tx.store(WriteOp::SessionClosed {
                    session_id: old.id,
                    ts_ms: now,
                    reason: reason.clone(),
                });
                tx.emit(Some(&key), Some(old.id), EventKind::NodeDisconnected { reason });
            }
            tx.store(WriteOp::SessionOpened {
                session_id: id,
                key: key.clone(),
                peer: peer.to_string(),
                ts_ms: now,
            });
            tx.emit(
                Some(&key),
                Some(id),
                EventKind::NodeConnected {
                    session_id: id,
                    peer: peer.to_string(),
                },
            );
            debug!("[{key}] session opened from {peer}");
            Ok((SessionHandle { key, id }, link_rx, close))
        })
    }

    /// The node reported its capabilities. Refuses a node whose type differs from its
    /// declaration; otherwise returns what to subscribe to and which snapshots to fetch.
    pub(crate) fn identified(&self, h: &SessionHandle, caps: NodeCapabilities) -> Result<BootstrapPlan, String> {
        self.mutate(|tx| {
            let now = tx.now;
            let node = tx.current(h).ok_or_else(|| "session superseded".to_string())?;
            let peer = node.active.as_ref().map(|a| a.peer.clone()).unwrap_or_default();
            let expected = node.declared_type.filter(|_| node.origin != NodeOrigin::Anonymous);
            let refusal = match expected {
                Some(declared) if declared != caps.node_type => {
                    Some(format!("reports node type {:?}, but is declared as {declared:?}", caps.node_type))
                }
                _ if caps.node_type == NodeType::Control => Some("a control node cannot report to a control service".to_string()),
                _ => None,
            };
            if let Some(reason) = refusal {
                warn!("[{}] refused: {reason}", h.key);
                tx.emit(
                    Some(&h.key),
                    Some(h.id),
                    EventKind::NodeRejected {
                        peer,
                        reason: reason.clone(),
                    },
                );
                return Err(reason);
            }

            let allows = |r: NetcomRequestType| caps.allowed_requests.contains(&r);
            let node = tx.current(h).expect("checked above");
            let previous_boot_id = node.history.last_boot_id;
            if previous_boot_id.is_some_and(|prev| prev != caps.boot_id) {
                node.state = NodeState::default();
            }
            node.state.apply_snapshot(&Snapshot::Capabilities(caps.clone()), h.id, now);
            // The provisioning and CCKs are fetched anew in every session.
            let (provisioning, list_ccks) = match node.state.subscriber_service_mut() {
                Some(service) => {
                    *service = Default::default();
                    let fetch = allows(NetcomRequestType::GetSubscriberProvisioning)
                        .then(|| service.provisioning.start_fetch())
                        .flatten();
                    (fetch, allows(NetcomRequestType::ListCcks))
                }
                None => (None, false),
            };
            node.history.first_seen_ms.get_or_insert(now);
            node.history.last_seen_ms = Some(now);
            node.history.last_boot_id = Some(caps.boot_id);
            node.history.last_version = Some(caps.version.clone());
            let anonymous = node.origin == NodeOrigin::Anonymous;
            if let Some(active) = node.active.as_mut() {
                active.phase = SessionPhase::Syncing;
            }

            let restarted = previous_boot_id.is_some_and(|prev| prev != caps.boot_id);
            info!(
                "[{}] connected from {peer}: {:?} {}{}",
                h.key,
                caps.node_type,
                caps.version,
                if restarted { ", restarted since last seen" } else { "" }
            );
            if let Some(prev) = previous_boot_id.filter(|prev| *prev != caps.boot_id) {
                tx.emit(
                    Some(&h.key),
                    Some(h.id),
                    EventKind::NodeRestarted {
                        previous_boot_id: prev,
                        boot_id: caps.boot_id,
                    },
                );
            }
            if !anonymous {
                tx.store(WriteOp::NodeIdentified {
                    key: h.key.clone(),
                    ts_ms: now,
                    boot_id: caps.boot_id,
                    version: caps.version.clone(),
                    capabilities: serde_json::to_string(&caps).unwrap_or_default(),
                });
            }
            tx.store(WriteOp::SessionIdentified {
                session_id: h.id,
                ts_ms: now,
                boot_id: caps.boot_id,
                version: caps.version.clone(),
            });

            let plan = BootstrapPlan {
                subscribe: if allows(NetcomRequestType::TelemetrySubscribe) {
                    caps.allowed_telemetry.clone()
                } else {
                    Vec::new()
                },
                snapshots: AspectKind::BOOTSTRAP_SNAPSHOTS
                    .into_iter()
                    .filter(|a| a.snapshot_request().is_some_and(allows))
                    .collect(),
                provisioning,
                list_ccks,
            };
            tx.emit(Some(&h.key), Some(h.id), EventKind::NodeIdentified { capabilities: caps });
            Ok(plan)
        })
    }

    pub(crate) fn subscribed(&self, h: &SessionHandle, kinds: &[TelemetryEventType]) {
        self.mutate(|tx| {
            if let Some(active) = tx.current(h).and_then(|n| n.active.as_mut()) {
                active.subscribed.extend(kinds);
            }
        });
    }

    pub(crate) fn mark_live(&self, h: &SessionHandle) {
        self.mutate(|tx| {
            let Some(active) = tx.current(h).and_then(|n| n.active.as_mut()) else {
                return;
            };
            active.phase = SessionPhase::Live;
            tx.emit(Some(&h.key), Some(h.id), EventKind::NodeLive);
        });
    }

    /// Apply the snapshot a response carries, if any.
    pub(crate) fn on_response(&self, h: &SessionHandle, resp: &NetcomResponse) {
        if let NetcomResponse::CckList { ccks, .. } = resp {
            return self.mutate(|tx| {
                let Some(service) = tx.current(h).and_then(|n| n.state.subscriber_service_mut()) else {
                    return warn!("[{}] ignored a CCK list from a node that is not a subscriber service", h.key);
                };
                service.set_ccks(ccks.clone());
                let count = ccks.len();
                tx.emit(Some(&h.key), Some(h.id), EventKind::CcksChanged { count });
            });
        }
        let Some(snapshot) = Snapshot::from_response(resp) else {
            return;
        };
        self.mutate(|tx| {
            let now = tx.now;
            let Some(node) = tx.current(h) else {
                return;
            };
            if node.state.apply_snapshot(&snapshot, h.id, now) {
                let connectivity = snapshot.aspect() == AspectKind::Connectivity;
                tx.emit(Some(&h.key), Some(h.id), EventKind::Snapshot { snapshot });
                if connectivity {
                    tx.learn_links();
                }
            } else {
                warn!(
                    "[{}] ignored {:?} snapshot that does not fit the node type",
                    h.key,
                    snapshot.aspect()
                );
            }
        });
    }

    /// The answer to a `GetSubscriberProvisioning` request of the session. Returns the fetch
    /// to send next, if the provisioning moved on meanwhile.
    pub(crate) fn on_provisioning(&self, h: &SessionHandle, resp: NetcomResponse) -> Option<ProvisioningFetch> {
        self.mutate(|tx| {
            let service = tx.current(h)?.state.subscriber_service_mut()?;
            let update = match resp {
                NetcomResponse::SubscriberProvisioning { snapshot, aie_algs, .. } => {
                    service.aie_algs = aie_algs;
                    service.provisioning.on_snapshot(snapshot)
                }
                NetcomResponse::Error { error, .. } => {
                    service.provisioning.on_fetch_failed();
                    MirrorUpdate {
                        error: Some(format!("subscriber provisioning refused: {error:?}")),
                        ..Default::default()
                    }
                }
                other => {
                    service.provisioning.on_fetch_failed();
                    MirrorUpdate {
                        error: Some(format!("unexpected answer to GetSubscriberProvisioning: {other:?}")),
                        ..Default::default()
                    }
                }
            };
            let version = service.provisioning.version();
            if let Some(message) = update.error {
                warn!("[{}] {message}", h.key);
                tx.emit(Some(&h.key), Some(h.id), EventKind::Alert { message });
            }
            if update.changed {
                debug!("[{}] subscriber provisioning retrieved: {version:?}", h.key);
                tx.emit(Some(&h.key), Some(h.id), EventKind::ProvisioningChanged { version });
            }
            update.fetch
        })
    }

    /// Returns the subscriber provisioning fetch the session must send, if the telemetry calls
    /// for one.
    pub(crate) fn on_telemetry(&self, h: &SessionHandle, event: TelemetryEvent) -> Option<ProvisioningFetch> {
        self.mutate(|tx| {
            let now = tx.now;
            let node = tx.current(h)?;
            if let TelemetryEvent::SubscriberProvisioning { version, change } = &event {
                let Some(service) = node.state.subscriber_service_mut() else {
                    warn!("[{}] ignored telemetry that does not fit the node type", h.key);
                    return None;
                };
                let fetch = service.provisioning.on_update(*version, change.clone()).fetch;
                tx.emit(Some(&h.key), Some(h.id), EventKind::Telemetry { event });
                return fetch;
            }
            let applied_before = node.state.system.latest().map(|s| s.subscriber_provisioning);
            if !node.state.apply_telemetry(&event, h.id, now) {
                warn!("[{}] ignored telemetry that does not fit the node type", h.key);
                return None;
            }
            let applied = match (&event, &node.state.kind) {
                (TelemetryEvent::SystemState(sample), KindState::BaseStation(_)) => {
                    Some(sample.subscriber_provisioning).filter(|v| applied_before != Some(*v))
                }
                _ => None,
            };
            let connectivity = AspectKind::of_telemetry(&event) == Some(AspectKind::Connectivity);
            tx.emit(Some(&h.key), Some(h.id), EventKind::Telemetry { event });
            if let Some(version) = applied {
                tx.emit(Some(&h.key), Some(h.id), EventKind::ProvisioningApplied { version });
            }
            if connectivity {
                tx.learn_links();
            }
            None
        })
    }

    pub(crate) fn alert(&self, h: &SessionHandle, message: String) {
        warn!("[{}] {message}", h.key);
        self.mutate(|tx| tx.emit(Some(&h.key), Some(h.id), EventKind::Alert { message }));
    }

    /// The session ended, as a `failure` of the connection or on either side's request. Its node
    /// keeps its last state, marked stale; an anonymous node is forgotten. A superseded session
    /// changes nothing.
    pub(crate) fn close_session(&self, h: &SessionHandle, reason: &str, failure: bool) {
        self.mutate(|tx| {
            let now = tx.now;
            let Some(node) = tx.current(h) else {
                return;
            };
            let up = node
                .active
                .take()
                .map(|a| Duration::from_millis(now.saturating_sub(a.connected_ms)));
            node.history.last_seen_ms = Some(now);
            if let Some(service) = node.state.subscriber_service_mut() {
                *service = Default::default();
            }
            let anonymous = node.origin == NodeOrigin::Anonymous;
            if anonymous {
                tx.net.nodes.remove(&h.key);
            } else {
                tx.store(WriteOp::NodeSeen {
                    key: h.key.clone(),
                    ts_ms: now,
                });
            }
            tx.store(WriteOp::SessionClosed {
                session_id: h.id,
                ts_ms: now,
                reason: reason.to_string(),
            });
            tx.emit(
                Some(&h.key),
                Some(h.id),
                EventKind::NodeDisconnected {
                    reason: reason.to_string(),
                },
            );
            let up = up.map_or("?".to_string(), format_duration);
            if failure {
                warn!("[{}] disconnected after {up}: {reason}", h.key);
            } else {
                info!("[{}] disconnected after {up}: {reason}", h.key);
            }
        });
    }
}

#[cfg(test)]
pub(crate) mod testing {
    use super::*;
    use crate::core::store::testing::RecordingStore;

    pub fn settings() -> CoreSettings {
        CoreSettings {
            allow_anonymous: false,
            log_system_state: true,
            action_timeout: Duration::from_millis(200),
        }
    }

    pub fn declared(key: &str, node_type: NodeType) -> DeclaredNode {
        DeclaredNode {
            key: key.to_string(),
            label: format!("label-{key}"),
            node_type,
        }
    }

    pub fn core_with(store: Arc<RecordingStore>, declared: &[DeclaredNode]) -> ControlCore {
        ControlCore::new(settings(), declared, store).unwrap()
    }
}
