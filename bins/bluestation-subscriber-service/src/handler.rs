//! Per-connection behaviour: answer queries from the register, keep the peer's telemetry
//! subscriptions and push it the provisioning updates it subscribed to.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Instant;

use tetra_netcom::ConnectionHandler;
use tetra_netcom::client::format_duration;
use tetra_netcom::client::inbound::InboundSessions;
use tetra_netcom::common::error::NetErrorType;
use tetra_netcom::protocols::netcom::NetcomAuthorization;
use tetra_netcom::protocols::netcom::codec::NetcomMessage;
use tetra_netcom::protocols::netcom::node::NodeType;
use tetra_netcom::protocols::netcom::request::{NetcomRequest, NetcomRequestType};
use tetra_netcom::protocols::netcom::response::NetcomResponse;
use tetra_netcom::protocols::netcom::telemetry::{EndpointKind, TelemetryEvent, TelemetryEventType};
use tetra_netcom::ws_server::SessionEnd;
use tracing::{debug, info, warn};

use crate::provisioning::Updates;
use crate::register::Register;

/// A client from the authorized clients file.
pub struct ClientGrant {
    pub node_type: NodeType,
    pub authorizations: HashSet<NetcomAuthorization>,
}

/// What connecting peers may do.
pub enum Grants {
    /// Per username, from the authorized clients file
    PerClient(HashMap<String, ClientGrant>),
    /// The same for every peer, which connects without credentials (development only)
    Anonymous(HashSet<NetcomAuthorization>),
}

pub struct AuthHandler {
    register: Arc<Register>,
    grants: Arc<Grants>,
    peer: String,
    /// What this peer may do
    authorizations: HashSet<NetcomAuthorization>,
    /// Who the peer is in log lines: `bs01 (BaseStation)`, or `anonymous peer`
    who: String,
    /// When the session came up, once it has
    connected_at: Option<Instant>,
    /// Where this connection is reported to the service's netcom endpoints
    inbound: InboundSessions,
    /// The peer subscribed to the provisioning updates
    follows_provisioning: bool,
    updates: Updates,
}

impl AuthHandler {
    pub fn new(register: Arc<Register>, grants: Arc<Grants>, peer: String, inbound: InboundSessions) -> Self {
        let authorizations = match &*grants {
            Grants::PerClient(_) => HashSet::new(),
            Grants::Anonymous(authorizations) => authorizations.clone(),
        };
        let updates = register.provisioning().updates();
        Self {
            register,
            grants,
            peer,
            authorizations,
            who: "anonymous peer".to_string(),
            connected_at: None,
            inbound,
            follows_provisioning: false,
            updates,
        }
    }

    /// Answer a telemetry (un)subscription. The only telemetry is the provisioning updates; right
    /// after subscribing to them, the peer is told the current version.
    fn subscription(&mut self, request: &NetcomRequest) -> (NetcomResponse, Option<TelemetryEvent>) {
        let handle = request.get_handle();
        let error = |error| (NetcomResponse::Error { handle, error }, None);
        let ok = NetcomResponse::Ok { handle };
        match request {
            NetcomRequest::TelemetrySubscribe { kinds, .. } => {
                if let Some(kind) = kinds.iter().find(|k| **k != TelemetryEventType::SubscriberProvisioning) {
                    return error(NetErrorType::InvalidArgument(format!(
                        "telemetry {kind:?} is not supported by this node"
                    )));
                }
                if kinds.is_empty() || self.follows_provisioning {
                    return (ok, None);
                }
                if !self
                    .authorizations
                    .contains(&TelemetryEventType::SubscriberProvisioning.authorization())
                {
                    return error(NetErrorType::Unauthorized);
                }
                self.follows_provisioning = true;
                (ok, Some(self.register.provisioning().announcement()))
            }
            NetcomRequest::TelemetryUnsubscribe { kinds, .. } => {
                if kinds.contains(&TelemetryEventType::SubscriberProvisioning) {
                    self.follows_provisioning = false;
                }
                (ok, None)
            }
            _ => {
                self.follows_provisioning = false;
                (ok, None)
            }
        }
    }
}

/// What a request was answered with, without the records themselves.
fn outcome(answer: &NetcomResponse) -> String {
    match answer {
        NetcomResponse::SubscriberProvisioning { snapshot: Some(s), .. } => format!(
            "revision {}: {} talkgroup profile(s), {} MS profile(s), {} MS(es)",
            s.version.revision,
            s.tg_profiles.len(),
            s.ms_profiles.len(),
            s.mses.len()
        ),
        NetcomResponse::SubscriberProvisioning { snapshot: None, .. } => "unchanged".to_string(),
        NetcomResponse::SubscriberProvisioningEdited { version, .. } => format!("revision {}", version.revision),
        NetcomResponse::Ccks { ccks, .. } => format!("{} CCK(s)", ccks.len()),
        NetcomResponse::CckList { ccks, .. } => format!("{} CCK(s)", ccks.len()),
        NetcomResponse::AuthAuthorizeMs { is_authorized, .. } => if *is_authorized { "authorized" } else { "not authorized" }.to_string(),
        NetcomResponse::AuthVerifyMsResponse { ms_authenticated, .. } => if *ms_authenticated {
            "authenticated"
        } else {
            "authentication failed"
        }
        .to_string(),
        NetcomResponse::Capabilities { capabilities, .. } => {
            format!("{} request type(s) allowed", capabilities.allowed_requests.len())
        }
        NetcomResponse::Error { error, .. } => format!("refused: {}", error.description()),
        NetcomResponse::CustomResponse { kind, raw_data, .. } => format!("{kind}, {} byte(s)", raw_data.len()),
        other => format!("{other:?}"),
    }
}

impl ConnectionHandler for AuthHandler {
    fn on_connected(&mut self, _peer: &str, identity: Option<&str>) {
        if let Some(identity) = identity {
            self.who = identity.to_string();
            if let Grants::PerClient(clients) = &*self.grants
                && let Some(client) = clients.get(identity)
            {
                self.authorizations = client.authorizations.clone();
                self.who = format!("{identity} ({:?})", client.node_type);
            }
        }
        info!("[{}] {} connected", self.peer, self.who);
        self.connected_at = Some(Instant::now());
        self.inbound.connected(EndpointKind::Netcom, identity, &self.peer);
    }

    fn on_disconnected(&mut self, end: &SessionEnd) {
        let Some(at) = self.connected_at.take() else {
            return;
        };
        let up = format_duration(at.elapsed());
        if end.is_failure() {
            warn!("[{}] {} disconnected after {up}: {end}", self.peer, self.who);
        } else {
            info!("[{}] {} disconnected after {up}: {end}", self.peer, self.who);
        }
        self.inbound.disconnected(&self.peer);
    }

    fn on_message(&mut self, msg: NetcomMessage, out: &mut Vec<NetcomMessage>) {
        match msg {
            NetcomMessage::Request(
                query @ (NetcomRequest::TelemetrySubscribe { .. }
                | NetcomRequest::TelemetryUnsubscribe { .. }
                | NetcomRequest::TelemetryUnsubscribeAll { .. }),
            ) => {
                let (answer, announcement) = self.subscription(&query);
                info!("[{}] {}: {:?} -> {}", self.peer, self.who, query, outcome(&answer));
                out.push(NetcomMessage::Response(answer));
                out.extend(announcement.map(NetcomMessage::Telemetry));
            }
            NetcomMessage::Request(query) => {
                let answer = self.register.answer(&query, &self.authorizations);
                // Capability checks come with every connection; the queries are what matters.
                if query.get_type() == NetcomRequestType::GetCapabilities {
                    debug!("[{}] {}: {:?} -> {}", self.peer, self.who, query, outcome(&answer));
                } else {
                    info!("[{}] {}: {:?} -> {}", self.peer, self.who, query, outcome(&answer));
                }
                debug!("[{}] answer: {:?}", self.peer, answer);
                out.push(NetcomMessage::Response(answer));
            }
            // Other message types are not supported by this component
            other => debug!("[{}] ignoring unsolicited {:?}", self.peer, other),
        }
    }

    fn poll(&mut self, out: &mut Vec<NetcomMessage>) {
        while let Some(update) = self.updates.next(self.register.provisioning()) {
            if self.follows_provisioning {
                out.push(NetcomMessage::Telemetry(update.for_peer(&self.authorizations)));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tetra_core::ssiset::SsiSet;
    use tetra_netcom::protocols::netcom::subscriber_provisioning::SubscriberProvisioningEdit;

    use crate::config::Bootstrap;
    use crate::register::tests::register_with;

    fn handler(register: &Arc<Register>, grants: &Arc<Grants>, username: Option<&str>) -> AuthHandler {
        let mut handler = AuthHandler::new(register.clone(), grants.clone(), "peer".into(), InboundSessions::disabled());
        handler.on_connected("peer", username);
        handler
    }

    fn request(handler: &mut AuthHandler, request: NetcomRequest) -> Vec<NetcomMessage> {
        let mut out = Vec::new();
        handler.on_message(NetcomMessage::Request(request), &mut out);
        out
    }

    fn refused(out: &[NetcomMessage]) -> bool {
        matches!(
            out,
            [NetcomMessage::Response(NetcomResponse::Error {
                error: NetErrorType::Unauthorized,
                ..
            })]
        )
    }

    #[test]
    fn test_each_client_gets_its_own_authorizations() {
        let (register, _tmp) = register_with(Bootstrap::default());
        let register = Arc::new(register);
        let grant = |authorization| ClientGrant {
            node_type: NodeType::BaseStation,
            authorizations: HashSet::from([authorization]),
        };
        let grants = Arc::new(Grants::PerClient(HashMap::from([
            ("bs01".to_string(), grant(NetcomAuthorization::CckQuery)),
            ("bs02".to_string(), grant(NetcomAuthorization::MsAuthQuery)),
        ])));
        let get_ccks = || NetcomRequest::GetCcks { handle: 1 };
        assert!(!refused(&request(&mut handler(&register, &grants, Some("bs01")), get_ccks())));
        assert!(refused(&request(&mut handler(&register, &grants, Some("bs02")), get_ccks())));

        let anonymous = Arc::new(Grants::Anonymous(HashSet::from([NetcomAuthorization::CckQuery])));
        assert!(!refused(&request(&mut handler(&register, &anonymous, None), get_ccks())));
    }

    #[test]
    fn test_subscribed_peers_get_the_version_then_the_changes() {
        let (register, _tmp) = register_with(Bootstrap {
            unknown_ms_groups: Some(SsiSet::all()),
            default_tg_profile: None,
        });
        let register = Arc::new(register);
        let grants = Arc::new(Grants::Anonymous(HashSet::from([NetcomAuthorization::SubscriberProvisioningQuery])));
        let mut follower = handler(&register, &grants, None);
        let mut bystander = handler(&register, &grants, None);
        let subscribe = NetcomRequest::TelemetrySubscribe {
            handle: 1,
            kinds: vec![TelemetryEventType::SubscriberProvisioning],
        };
        match request(&mut follower, subscribe).as_slice() {
            [
                NetcomMessage::Response(NetcomResponse::Ok { handle: 1 }),
                NetcomMessage::Telemetry(TelemetryEvent::SubscriberProvisioning { version, change: None }),
            ] => assert_eq!(*version, register.provisioning().version()),
            other => panic!("unexpected {other:?}"),
        }

        let edit = SubscriberProvisioningEdit::PutMs {
            issi: 5,
            label: None,
            tei: Some(1),
            enabled: true,
            profiles: vec![1],
            aie_alg: None,
            key: None,
        };
        register.provisioning().edit(edit).unwrap();
        let mut out = Vec::new();
        follower.poll(&mut out);
        match out.as_slice() {
            [NetcomMessage::Telemetry(TelemetryEvent::SubscriberProvisioning { change: Some(change), .. })] => {
                assert!(
                    matches!(change, tetra_netcom::protocols::netcom::subscriber_provisioning::SubscriberProvisioningChange::PutMs(ms) if ms.tei.is_none()),
                    "TEI hidden"
                );
            }
            other => panic!("unexpected {other:?}"),
        }
        bystander.poll(&mut out);
        assert_eq!(out.len(), 1, "not subscribed: nothing pushed");

        let unauthorized = Arc::new(Grants::Anonymous(HashSet::from([NetcomAuthorization::MsAuthQuery])));
        let subscribe = NetcomRequest::TelemetrySubscribe {
            handle: 2,
            kinds: vec![TelemetryEventType::SubscriberProvisioning],
        };
        assert!(refused(&request(&mut handler(&register, &unauthorized, None), subscribe)));
    }
}
