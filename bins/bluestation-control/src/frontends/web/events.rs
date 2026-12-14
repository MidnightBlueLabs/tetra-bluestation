//! Live event stream for the dashboard (`GET /api/v1/events`, WebSocket).
//!
//! The browser subscribes to topics with
//! `{"subscribe": ["overview", "calls", "history", "provisioning", "node:<key>"]}`; the
//! server acknowledges with `{"type":"subscribed"}`, then forwards matching core events as
//! `{"type":"event","event":{..}}`, or `{"type":"resync"}` if events were dropped. The browser
//! treats events as change notifications and re-reads the views it shows, so the state logic
//! exists only on the server.
//!
//! The upgrade passes the same authentication and same-origin checks as every other route.
//! The session is re-checked while the stream is open; logout or expiry closes it.

use std::collections::HashSet;
use std::time::Duration;

use axum::extract::State;
use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade, close_code};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use crossbeam_channel::RecvTimeoutError;
use serde::Deserialize;

use crate::core::event::{BusItem, ControlEvent, EventKind};
use tetra_netcom::protocols::netcom::telemetry::TelemetryEvent;

use crate::core::state::AspectKind;
use crate::frontends::web::AppState;
use crate::frontends::web::auth::{AuthenticatedUser, StreamSlot};

/// Largest message the browser may send.
const MAX_CLIENT_MESSAGE: usize = 4096;
const MAX_TOPICS: usize = 16;
const MAX_KEY_LEN: usize = 128;
/// Events buffered between the bus and a slow socket before the stream resynchronises.
const FORWARD_CAPACITY: usize = 256;
const SESSION_CHECK_INTERVAL: Duration = Duration::from_secs(5);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ClientMessage {
    subscribe: Vec<String>,
}

#[derive(Default, Debug, PartialEq)]
struct Topics {
    overview: bool,
    calls: bool,
    history: bool,
    provisioning: bool,
    nodes: HashSet<String>,
}

impl Topics {
    fn parse(topics: &[String]) -> Result<Self, String> {
        if topics.len() > MAX_TOPICS {
            return Err("too many topics".to_string());
        }
        let mut parsed = Topics::default();
        for topic in topics {
            match topic.as_str() {
                "overview" => parsed.overview = true,
                "calls" => parsed.calls = true,
                "history" => parsed.history = true,
                "provisioning" => parsed.provisioning = true,
                other => match other.strip_prefix("node:") {
                    Some(key) if !key.is_empty() && key.len() <= MAX_KEY_LEN => {
                        parsed.nodes.insert(key.to_string());
                    }
                    _ => return Err(format!("unknown topic '{}'", other.chars().take(32).collect::<String>())),
                },
            }
        }
        Ok(parsed)
    }

    /// The overview follows node lifecycle, alerts, and what changes the network graph
    /// (connectivity and registered MSes); the calls follow node lifecycle and what the call
    /// overview is built from (calls and registered MSes); the history follows everything that
    /// adds to or changes the stored history except `SystemState` samples; the provisioning
    /// follows node lifecycle and the subscriber provisioning, its CCKs and the versions base
    /// stations applied, which the overview follows too; a node topic gets all of that node's
    /// events. Dashboard sign-ins are never streamed.
    fn matches(&self, ev: &ControlEvent) -> bool {
        let category = ev.kind.category();
        if category == "auth" {
            return false;
        }
        if self.history && !matches!(category, "system" | "provisioning") {
            return true;
        }
        let provisioning = category == "provisioning"
            || matches!(
                ev.kind,
                EventKind::Telemetry {
                    event: TelemetryEvent::SubscriberProvisioning { .. }
                }
            );
        let aspect = match &ev.kind {
            EventKind::Telemetry { event } => AspectKind::of_telemetry(event),
            EventKind::Snapshot { snapshot } => Some(snapshot.aspect()),
            _ => None,
        };
        let for_overview = matches!(category, "lifecycle" | "alerts")
            || provisioning
            || matches!(aspect, Some(AspectKind::Connectivity | AspectKind::Mses));
        let for_calls = category == "lifecycle" || matches!(aspect, Some(AspectKind::Calls | AspectKind::Mses));
        let for_provisioning = category == "lifecycle" || provisioning;
        (self.overview && for_overview)
            || (self.calls && for_calls)
            || (self.provisioning && for_provisioning)
            || ev.node.as_ref().is_some_and(|key| self.nodes.contains(key))
    }
}

pub async fn events(State(state): State<AppState>, user: AuthenticatedUser, ws: WebSocketUpgrade) -> Response {
    let Some(slot) = state.auth.streams.acquire(&user) else {
        return (StatusCode::TOO_MANY_REQUESTS, "too many event streams").into_response();
    };
    ws.max_message_size(MAX_CLIENT_MESSAGE)
        .max_frame_size(MAX_CLIENT_MESSAGE)
        .on_upgrade(move |socket| serve(socket, state, user, slot))
}

fn text(json: serde_json::Value) -> Message {
    Message::Text(json.to_string().into())
}

async fn close(mut socket: WebSocket, code: u16, reason: &str) {
    let _ = socket
        .send(Message::Close(Some(CloseFrame {
            code,
            reason: reason.into(),
        })))
        .await;
}

async fn serve(mut socket: WebSocket, state: AppState, user: AuthenticatedUser, _slot: StreamSlot) {
    // The core's bus is synchronous; one thread per stream (bounded by the stream slots)
    // forwards it into the async world, and ends when the socket side goes away.
    let subscription = state.core.subscribe();
    let (tx, mut rx) = tokio::sync::mpsc::channel::<BusItem>(FORWARD_CAPACITY);
    std::thread::Builder::new()
        .name("web-events".into())
        .spawn(move || {
            loop {
                match subscription.recv_timeout(Duration::from_millis(500)) {
                    Ok(item) => {
                        if tx.blocking_send(item).is_err() {
                            return;
                        }
                    }
                    Err(RecvTimeoutError::Timeout) if tx.is_closed() => return,
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            }
        })
        .expect("spawn event forwarder");

    let mut topics = Topics::default();
    let mut session_check = tokio::time::interval(SESSION_CHECK_INTERVAL);
    loop {
        tokio::select! {
            item = rx.recv() => {
                let message = match item {
                    Some(BusItem::Event(ev)) if topics.matches(&ev) => text(serde_json::json!({ "type": "event", "event": &*ev })),
                    Some(BusItem::Event(_)) => continue,
                    Some(BusItem::Resync) => text(serde_json::json!({ "type": "resync" })),
                    None => break,
                };
                if socket.send(message).await.is_err() {
                    break;
                }
            }
            msg = socket.recv() => {
                let Some(Ok(msg)) = msg else { break };
                if !state.auth.sessions.is_valid(&user) {
                    return close(socket, close_code::POLICY, "session ended").await;
                }
                match msg {
                    Message::Text(body) => {
                        let parsed = serde_json::from_str::<ClientMessage>(body.as_str())
                            .map_err(|_| "malformed message".to_string())
                            .and_then(|m| Topics::parse(&m.subscribe));
                        match parsed {
                            Ok(new_topics) => {
                                topics = new_topics;
                                if socket.send(text(serde_json::json!({ "type": "subscribed" }))).await.is_err() {
                                    break;
                                }
                            }
                            Err(reason) => return close(socket, close_code::POLICY, &reason).await,
                        }
                    }
                    Message::Binary(_) => return close(socket, close_code::UNSUPPORTED, "text only").await,
                    Message::Close(_) => break,
                    Message::Ping(_) | Message::Pong(_) => {}
                }
            }
            _ = session_check.tick() => {
                if !state.auth.sessions.is_valid(&user) {
                    return close(socket, close_code::POLICY, "session ended").await;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(node: Option<&str>, kind: EventKind) -> ControlEvent {
        ControlEvent {
            seq: 1,
            ts_ms: 0,
            node: node.map(str::to_string),
            kind,
        }
    }

    #[test]
    fn topics_are_validated() {
        let parse = |t: &[&str]| Topics::parse(&t.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(
            parse(&["overview", "node:bs1"]).unwrap(),
            Topics {
                overview: true,
                calls: false,
                history: false,
                provisioning: false,
                nodes: HashSet::from(["bs1".to_string()]),
            }
        );
        assert!(parse(&["node:"]).is_err());
        assert!(parse(&["everything"]).is_err());
        assert!(parse(&[&format!("node:{}", "x".repeat(MAX_KEY_LEN + 1))]).is_err());
        assert!(parse(&["overview"; MAX_TOPICS + 1]).is_err());
    }

    #[test]
    fn topics_select_events() {
        let topics = Topics::parse(&["node:bs1".to_string()]).unwrap();
        let telemetry = EventKind::Alert { message: "x".into() };
        assert!(topics.matches(&event(Some("bs1"), telemetry.clone())));
        assert!(!topics.matches(&event(Some("bs2"), telemetry.clone())));

        let overview = Topics::parse(&["overview".to_string()]).unwrap();
        assert!(overview.matches(&event(Some("bs2"), EventKind::NodeLive)));
        use tetra_netcom::protocols::netcom::telemetry::TelemetryEvent;
        let telemetry = |event| EventKind::Telemetry { event };
        assert!(overview.matches(&event(Some("bs2"), telemetry(TelemetryEvent::MsDeregistration { issi: 1 }))));
        let call_ended = TelemetryEvent::CallEnded {
            call_id: 1,
            duration_ms: 1,
        };
        assert!(!overview.matches(&event(Some("bs2"), telemetry(call_ended.clone()))));
        let calls = Topics::parse(&["calls".to_string()]).unwrap();
        assert!(calls.matches(&event(Some("bs2"), telemetry(call_ended))));
        assert!(calls.matches(&event(
            Some("bs2"),
            telemetry(TelemetryEvent::MsGroupDetach { issi: 1, gssis: vec![2] })
        )));
        assert!(calls.matches(&event(Some("bs2"), EventKind::NodeDisconnected { reason: "x".into() })));
        assert!(!calls.matches(&event(Some("bs2"), EventKind::Alert { message: "x".into() })));
        let auth = EventKind::Auth {
            event: crate::core::event::AuthEventKind::LoginOk,
            username: None,
            remote: "x".into(),
        };
        assert!(!overview.matches(&event(None, auth.clone())), "login events are not streamed");

        let provisioning = Topics::parse(&["provisioning".to_string()]).unwrap();
        let applied = EventKind::ProvisioningApplied { version: None };
        assert!(provisioning.matches(&event(Some("bs2"), applied.clone())));
        assert!(
            overview.matches(&event(Some("bs2"), applied.clone())),
            "the overview shows sync badges"
        );
        assert!(!provisioning.matches(&event(Some("bs2"), EventKind::Alert { message: "x".into() })));

        let history = Topics::parse(&["history".to_string()]).unwrap();
        assert!(!history.matches(&event(Some("bs2"), applied)), "not stored");
        assert!(history.matches(&event(Some("bs2"), telemetry(TelemetryEvent::MsDeregistration { issi: 1 }))));
        assert!(!history.matches(&event(None, auth)), "not even to the history");
    }
}
