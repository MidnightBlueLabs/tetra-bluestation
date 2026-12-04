//! Per-connection behaviour: answer queries from the register, log the rest.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Instant;

use tetra_netcom::ConnectionHandler;
use tetra_netcom::client::format_duration;
use tetra_netcom::client::inbound::InboundSessions;
use tetra_netcom::protocols::netcom::NetcomAuthorization;
use tetra_netcom::protocols::netcom::codec::NetcomMessage;
use tetra_netcom::protocols::netcom::node::NodeType;
use tetra_netcom::protocols::netcom::request::NetcomRequestType;
use tetra_netcom::protocols::netcom::response::NetcomResponse;
use tetra_netcom::protocols::netcom::telemetry::EndpointKind;
use tetra_netcom::ws_server::SessionEnd;
use tracing::{debug, info, warn};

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
}

impl AuthHandler {
    pub fn new(register: Arc<Register>, grants: Arc<Grants>, peer: String, inbound: InboundSessions) -> Self {
        let authorizations = match &*grants {
            Grants::PerClient(_) => HashSet::new(),
            Grants::Anonymous(authorizations) => authorizations.clone(),
        };
        Self {
            register,
            grants,
            peer,
            authorizations,
            who: "anonymous peer".to_string(),
            connected_at: None,
            inbound,
        }
    }
}

/// What a request was answered with, without the records themselves.
fn outcome(answer: &NetcomResponse) -> String {
    match answer {
        NetcomResponse::GroupStore { groups, .. } => format!("{} group(s)", groups.len()),
        NetcomResponse::Ccks { ccks, .. } => format!("{} CCK(s)", ccks.len()),
        NetcomResponse::Subscribers { subscribers, .. } => format!("{} subscriber(s)", subscribers.len()),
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use tetra_netcom::common::error::NetErrorType;
    use tetra_netcom::protocols::netcom::request::NetcomRequest;
    use tetra_netcom::protocols::netcom::response::NetcomResponse;

    use crate::config::Database;

    fn group_store_answer(grants: &Arc<Grants>, username: Option<&str>) -> NetcomResponse {
        let register = Arc::new(Register::new(Database::default(), Vec::new(), Vec::new(), false, false));
        let mut handler = AuthHandler::new(register, grants.clone(), "peer".into(), InboundSessions::disabled());
        handler.on_connected("peer", username);
        let mut out = Vec::new();
        handler.on_message(NetcomMessage::Request(NetcomRequest::GetGroupStore { handle: 1 }), &mut out);
        let [NetcomMessage::Response(response)] = <[_; 1]>::try_from(out).unwrap() else {
            panic!("expected a response");
        };
        response
    }

    #[test]
    fn test_each_client_gets_its_own_authorizations() {
        let grant = |authorization| ClientGrant {
            node_type: NodeType::BaseStation,
            authorizations: HashSet::from([authorization]),
        };
        let grants = Arc::new(Grants::PerClient(HashMap::from([
            ("bs01".to_string(), grant(NetcomAuthorization::GroupStoreQuery)),
            ("bs02".to_string(), grant(NetcomAuthorization::MsAuthQuery)),
        ])));
        let refused = |r: &NetcomResponse| {
            matches!(
                r,
                NetcomResponse::Error {
                    error: NetErrorType::Unauthorized,
                    ..
                }
            )
        };
        assert!(!refused(&group_store_answer(&grants, Some("bs01"))));
        assert!(refused(&group_store_answer(&grants, Some("bs02"))));

        let anonymous = Arc::new(Grants::Anonymous(HashSet::from([NetcomAuthorization::GroupStoreQuery])));
        assert!(!refused(&group_store_answer(&anonymous, None)));
    }
}
