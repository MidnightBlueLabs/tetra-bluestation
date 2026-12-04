//! Connectivity table of a node's outbound netcom endpoints: the status of each endpoint,
//! its transitions as reported in `EndpointStateChanged` telemetry, and the `GetConnectivity`
//! snapshot as seen by the asking endpoint. Shared by the base station's netcom broker and the
//! [`NetcomClient`](crate::client::runtime::NetcomClient) of the services.

use std::collections::HashSet;

use crate::protocols::netcom::node::NodeCapabilities;
use crate::protocols::netcom::telemetry::{EndpointKind, EndpointState, EndpointStatus};
use crate::protocols::netcom::{NetcomAuthorization, NetcomServiceUsage};

use crate::client::system_state::unix_time_ms;

/// Status of an endpoint that has not connected yet.
pub fn initial_status(
    kind: EndpointKind,
    address: String,
    username: Option<String>,
    tls: bool,
    usage: &HashSet<NetcomServiceUsage>,
    authorizations: &HashSet<NetcomAuthorization>,
) -> EndpointStatus {
    EndpointStatus {
        kind,
        address,
        username,
        tls,
        usage: usage.iter().copied().collect(),
        authorizations: authorizations.iter().copied().collect(),
        state: EndpointState::Disconnected,
        since_unix_ms: unix_time_ms(),
        is_requester: false,
    }
}

/// How log lines name an outbound endpoint: `netcom host:port` or `brew host:port`.
pub fn endpoint_label(kind: EndpointKind, address: &str) -> String {
    match kind {
        EndpointKind::Netcom => format!("netcom {address}"),
        EndpointKind::Brew => format!("brew {address}"),
    }
}

/// The one line reporting a connected endpoint: what the peer is, as far as it said, and how
/// this node connects to and uses it.
pub fn connected_line(status: &EndpointStatus, peer: Result<&NodeCapabilities, &str>) -> String {
    let mut how = vec![if status.tls { "wss" } else { "ws" }.to_string()];
    how.push(match &status.username {
        Some(user) => format!("as {user}"),
        None => "anonymous".to_string(),
    });
    if !status.usage.is_empty() {
        let mut usage: Vec<String> = status.usage.iter().map(|u| format!("{u:?}")).collect();
        usage.sort();
        how.push(format!("used for {}", usage.join(", ")));
    }
    let label = endpoint_label(status.kind, &status.address);
    match peer {
        Ok(caps) => format!("{label}: connected to {:?} {} ({})", caps.node_type, caps.version, how.join(", ")),
        Err(why) => format!("{label}: connected ({}), peer unidentified: {why}", how.join(", ")),
    }
}

/// Record a connection change. Returns the status to report, or None if nothing changed.
pub fn transition(status: &mut EndpointStatus, state: EndpointState) -> Option<EndpointStatus> {
    if status.state == state {
        return None;
    }
    status.state = state;
    status.since_unix_ms = unix_time_ms();
    Some(status.clone())
}

/// The endpoints as reported to the endpoint at index `requester`, which is marked as such.
pub fn snapshot<'a>(statuses: impl IntoIterator<Item = &'a EndpointStatus>, requester: usize) -> Vec<EndpointStatus> {
    statuses
        .into_iter()
        .enumerate()
        .map(|(id, status)| EndpointStatus {
            is_requester: id == requester,
            ..status.clone()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transitions_are_reported_once_and_snapshots_mark_the_requester() {
        let none = HashSet::new;
        let mut a = initial_status(
            EndpointKind::Netcom,
            "h:1".into(),
            Some("u".into()),
            false,
            &none(),
            &HashSet::new(),
        );
        let b = initial_status(EndpointKind::Netcom, "h:2".into(), None, true, &none(), &HashSet::new());
        assert_eq!(a.state, EndpointState::Disconnected);
        assert!(transition(&mut a, EndpointState::Disconnected).is_none());
        assert_eq!(
            transition(&mut a, EndpointState::Connected).map(|s| s.state),
            Some(EndpointState::Connected)
        );
        assert!(transition(&mut a, EndpointState::Connected).is_none());

        let snap = snapshot([&a, &b], 1);
        assert_eq!(
            snap.iter().map(|s| (s.address.as_str(), s.is_requester)).collect::<Vec<_>>(),
            vec![("h:1", false), ("h:2", true)]
        );
    }
}
