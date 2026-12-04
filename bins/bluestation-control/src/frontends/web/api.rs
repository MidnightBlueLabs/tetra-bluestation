//! JSON API handlers. Every handler here sits behind `require_auth`.
//!
//! The browser can request only the closed set of [`WebAction`]s, each with typed and
//! range-checked parameters. The API never accepts a Netcom request, request type, handle or
//! raw payload; only the core turns a validated action into a Netcom request.

use axum::Json;
use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;

use crate::core::action::{Action, Origin};
use crate::core::error::ControlError;
use crate::core::store::{HistoryMark, HistoryQuery, NodeFilter};
use crate::frontends::web::AppState;
use crate::frontends::web::auth::AuthenticatedUser;

/// Longest node key accepted in a path or filter.
const MAX_KEY_LEN: usize = 128;

pub const DEFAULT_HISTORY_LIMIT: usize = 100;
pub const MAX_HISTORY_LIMIT: usize = 1000;
const MAX_HISTORY_OFFSET: usize = 10_000_000;
/// Most nodes or types in one history filter.
const MAX_FILTER_ITEMS: usize = 1000;
const MAX_NAME_LEN: usize = 64;

/// What the dashboard can ask a node to do.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum WebAction {
    ControlLst { enter_lst: bool },
}

impl WebAction {
    pub fn into_action(self) -> Result<Action, String> {
        Ok(match self {
            WebAction::ControlLst { enter_lst } => Action::ControlLst { enter_lst },
        })
    }
}

fn error(status: StatusCode, message: impl std::fmt::Display) -> Response {
    (status, Json(serde_json::json!({ "error": message.to_string() }))).into_response()
}

fn control_error(e: &ControlError) -> Response {
    let status = match e {
        ControlError::UnknownNode(_) => StatusCode::NOT_FOUND,
        ControlError::NotConnected(_) | ControlError::NotIdentified(_) => StatusCode::CONFLICT,
        ControlError::NotAllowed(_) => StatusCode::FORBIDDEN,
        ControlError::Busy | ControlError::StoreUnavailable(_) => StatusCode::SERVICE_UNAVAILABLE,
        ControlError::Timeout => StatusCode::GATEWAY_TIMEOUT,
        ControlError::Disconnected => StatusCode::BAD_GATEWAY,
    };
    error(status, e)
}

/// All nodes and their connection state.
pub async fn get_overview(State(state): State<AppState>, _user: AuthenticatedUser) -> Response {
    Json(state.core.overview()).into_response()
}

/// Every ongoing call in the network, joined across base stations.
pub async fn get_calls(State(state): State<AppState>, _user: AuthenticatedUser) -> Response {
    Json(state.core.calls()).into_response()
}

/// Everything known about one node, with the freshness of each part.
pub async fn get_node(State(state): State<AppState>, _user: AuthenticatedUser, Path(key): Path<String>) -> Response {
    if key.len() > MAX_KEY_LEN {
        return error(StatusCode::NOT_FOUND, "unknown node");
    }
    match state.core.node(&key) {
        Some(detail) => Json(detail).into_response(),
        None => error(StatusCode::NOT_FOUND, "unknown node"),
    }
}

pub async fn post_action(
    State(state): State<AppState>,
    user: AuthenticatedUser,
    Path(key): Path<String>,
    body: Result<Json<WebAction>, JsonRejection>,
) -> Response {
    if key.len() > MAX_KEY_LEN || !state.core.has_node(&key) {
        return error(StatusCode::NOT_FOUND, "unknown node");
    }
    let origin = Origin::Web {
        username: user.username().to_string(),
    };
    let action = match body.map_err(|e| e.body_text()).and_then(|Json(a)| a.into_action()) {
        Ok(action) => action,
        Err(reason) => {
            state.core.record_refused(&key, &origin, &reason);
            return error(StatusCode::BAD_REQUEST, reason);
        }
    };
    let core = state.core.clone();
    let outcome = tokio::task::spawn_blocking(move || core.execute(&key, action, origin)).await;
    match outcome {
        Ok(Ok(outcome)) => Json(serde_json::json!({
            "cmd_id": outcome.cmd_id,
            "status": outcome.status,
            "response": outcome.response,
        }))
        .into_response(),
        Ok(Err(e)) => control_error(&e),
        Err(_) => error(StatusCode::INTERNAL_SERVER_ERROR, "action failed"),
    }
}

/// History filter from the query string:
/// `nodes=all|list` with `node=<key>`… and `no_node=1`; `types=all|list` with
/// `type=<category>:<kind>`…; `limit` (1 to 1000, default 100); `offset`; and `upto=<event
/// seq>.<command row>` to page through a frozen view. Unknown or repeated parameters are refused.
fn parse_history_query(pairs: &[(String, String)]) -> Result<HistoryQuery, String> {
    let mut nodes_mode = None;
    let mut types_mode = None;
    let mut keys = Vec::new();
    let mut without_node = false;
    let mut types = Vec::new();
    let mut limit = None;
    let mut offset = None;
    let mut upto = None;
    let once = |slot: &mut Option<String>, name: &str, value: &str| {
        if slot.replace(value.to_string()).is_some() {
            return Err(format!("'{name}' given more than once"));
        }
        Ok(())
    };
    let number = |name: &str, value: &str, max: usize| -> Result<usize, String> {
        value
            .parse::<usize>()
            .ok()
            .filter(|n| *n <= max)
            .ok_or_else(|| format!("'{name}' must be a number up to {max}"))
    };
    for (name, value) in pairs {
        match name.as_str() {
            "nodes" => once(&mut nodes_mode, name, value)?,
            "types" => once(&mut types_mode, name, value)?,
            "limit" => once(&mut limit, name, value)?,
            "offset" => once(&mut offset, name, value)?,
            "upto" => once(&mut upto, name, value)?,
            "node" => {
                if value.is_empty() || value.len() > MAX_KEY_LEN {
                    return Err("invalid node key".to_string());
                }
                keys.push(value.clone());
            }
            "no_node" if value == "1" => without_node = true,
            "type" => {
                let (category, kind) = value
                    .split_once(':')
                    .filter(|(c, k)| !c.is_empty() && !k.is_empty() && c.len() <= MAX_NAME_LEN && k.len() <= MAX_NAME_LEN)
                    .ok_or_else(|| "'type' must be <category>:<kind>".to_string())?;
                types.push((category.to_string(), kind.to_string()));
            }
            _ => return Err(format!("unknown parameter '{}'", name.chars().take(32).collect::<String>())),
        }
    }
    if keys.len() > MAX_FILTER_ITEMS || types.len() > MAX_FILTER_ITEMS {
        return Err(format!("at most {MAX_FILTER_ITEMS} nodes and types"));
    }
    let explicit = |mode: Option<String>, name: &str, has_items: bool| match mode.as_deref() {
        None | Some("all") if !has_items => Ok(false),
        Some("list") => Ok(true),
        _ => Err(format!("set '{name}=list' to filter by '{}'", name.trim_end_matches('s'))),
    };
    let nodes = explicit(nodes_mode, "nodes", !keys.is_empty() || without_node)?.then_some(NodeFilter { keys, without_node });
    let types = explicit(types_mode, "types", !types.is_empty())?.then_some(types);
    let limit = match limit {
        Some(v) => number("limit", &v, MAX_HISTORY_LIMIT).and_then(|n| {
            if n == 0 {
                Err("'limit' must be at least 1".to_string())
            } else {
                Ok(n)
            }
        })?,
        None => DEFAULT_HISTORY_LIMIT,
    };
    let offset = offset.map(|v| number("offset", &v, MAX_HISTORY_OFFSET)).transpose()?.unwrap_or(0);
    let upto = upto
        .map(|v| {
            v.split_once('.')
                .and_then(|(e, c)| {
                    Some(HistoryMark {
                        event_seq: e.parse().ok()?,
                        command_row: c.parse().ok()?,
                    })
                })
                .ok_or_else(|| "'upto' must be <event seq>.<command row>".to_string())
        })
        .transpose()?;
    Ok(HistoryQuery {
        nodes,
        types,
        limit,
        offset,
        upto,
    })
}

/// A page of the stored event and command history; see [`parse_history_query`].
pub async fn get_history(
    State(state): State<AppState>,
    _user: AuthenticatedUser,
    query: Result<Query<Vec<(String, String)>>, QueryRejection>,
) -> Response {
    let query = match query
        .map_err(|e| e.body_text())
        .and_then(|Query(pairs)| parse_history_query(&pairs))
    {
        Ok(query) => query,
        Err(reason) => return error(StatusCode::BAD_REQUEST, reason),
    };
    let core = state.core.clone();
    match tokio::task::spawn_blocking(move || core.history(&query)).await {
        Ok(Ok(page)) => Json(page).into_response(),
        Ok(Err(e)) => error(StatusCode::SERVICE_UNAVAILABLE, format!("history unavailable: {e}")),
        Err(_) => error(StatusCode::INTERNAL_SERVER_ERROR, "history unavailable"),
    }
}

/// The nodes and event types the history holds, to build its filters from.
pub async fn get_history_facets(State(state): State<AppState>, _user: AuthenticatedUser) -> Response {
    let core = state.core.clone();
    match tokio::task::spawn_blocking(move || core.history_facets()).await {
        Ok(Ok(facets)) => Json(facets).into_response(),
        Ok(Err(e)) => error(StatusCode::SERVICE_UNAVAILABLE, format!("history unavailable: {e}")),
        Err(_) => error(StatusCode::INTERNAL_SERVER_ERROR, "history unavailable"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn web_actions_are_a_closed_set() {
        let parse = |s: &str| serde_json::from_str::<WebAction>(s);
        assert_eq!(
            parse(r#"{"action":"control_lst","enter_lst":true}"#).unwrap(),
            WebAction::ControlLst { enter_lst: true }
        );
        assert!(
            parse(r#"{"action":"control_lst","enter_lst":true,"handle":1}"#).is_err(),
            "unknown field"
        );
        assert!(parse(r#"{"action":"control_lst","enter_lst":"yes"}"#).is_err(), "wrong type");
        assert!(parse(r#"{"action":"send_sds","payload":[1]}"#).is_err(), "not offered");
        assert!(parse(r#"{"GetSubscribers":{"handle":1}}"#).is_err(), "no netcom requests");
    }

    #[test]
    fn history_queries_are_validated() {
        let parse = |q: &str| {
            let pairs: Vec<(String, String)> = q
                .split('&')
                .filter(|p| !p.is_empty())
                .map(|p| {
                    let (k, v) = p.split_once('=').unwrap();
                    (k.to_string(), v.to_string())
                })
                .collect();
            parse_history_query(&pairs)
        };
        let all = parse("").unwrap();
        assert_eq!(
            (all.nodes, all.types, all.limit, all.offset, all.upto),
            (None, None, DEFAULT_HISTORY_LIMIT, 0, None)
        );

        let q = parse("nodes=list&node=bs1&node=bs2&no_node=1&types=list&type=lifecycle:connected&limit=5&offset=10&upto=7.3").unwrap();
        assert_eq!(
            q.nodes,
            Some(NodeFilter {
                keys: vec!["bs1".into(), "bs2".into()],
                without_node: true
            })
        );
        assert_eq!(q.types, Some(vec![("lifecycle".to_string(), "connected".to_string())]));
        assert_eq!((q.limit, q.offset), (5, 10));
        assert_eq!(
            q.upto,
            Some(HistoryMark {
                event_seq: 7,
                command_row: 3
            })
        );
        let none = parse("nodes=list&types=list").unwrap();
        assert_eq!(
            (none.nodes, none.types),
            (Some(NodeFilter::default()), Some(vec![])),
            "nothing selected"
        );

        for bad in [
            "limit=0",
            "limit=1001",
            "limit=x",
            "offset=-1",
            "limit=5&limit=6",
            "node=bs1",
            "nodes=all&node=bs1",
            "nodes=some",
            "types=list&type=lifecycle",
            "types=list&type=:x",
            "upto=7",
            "no_node=yes",
            "sql=1",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
        let long = format!("nodes=list&node={}", "x".repeat(MAX_KEY_LEN + 1));
        assert!(parse(&long).is_err());
    }
}
