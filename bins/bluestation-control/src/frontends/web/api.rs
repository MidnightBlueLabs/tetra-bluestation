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
use tetra_core::ssiset::{MAX_SSI, SsiSet};
use tetra_netcom::protocols::netcom::subscriber_provisioning::{DefaultTgProfile, SubscriberProvisioningEdit, TgEncryption, TgProfile};
use tetra_netcom::protocols::netcom::tetra::AieAlg;

use crate::core::action::{Action, ActionOutcome, Origin};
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

/// Longest label of a talkgroup profile, MS profile or MS, in characters.
const MAX_LABEL_LEN: usize = 64;
/// Most GSSIs and ranges in one MS profile.
const MAX_GROUP_ITEMS: usize = 1024;
/// Most MS profiles of one MS.
const MAX_MS_PROFILES: usize = 64;
/// TEIs are 60 bits.
const MAX_TEI: u64 = (1 << 60) - 1;

/// What the dashboard can ask a node, or the subscriber service the provisioning is managed
/// at, to do. Variants without parameters are empty structs, so unknown fields are refused.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum WebAction {
    ControlLst {
        enter_lst: bool,
    },
    PutTgProfile {
        gssi: u32,
        label: String,
        alg: Option<WebAlg>,
        /// Calls must be end-to-end encrypted
        #[serde(default)]
        etee: bool,
        /// The group may be used
        #[serde(default = "enabled_by_default")]
        enabled: bool,
    },
    DeleteTgProfile {
        gssi: u32,
    },
    /// Without `id` a new MS profile is created
    PutMsProfile {
        id: Option<u32>,
        label: String,
        groups: WebGroups,
    },
    DeleteMsProfile {
        id: u32,
    },
    PutMs {
        issi: u32,
        label: Option<String>,
        /// Decimal, or hexadecimal with `0x`
        tei: Option<String>,
        enabled: bool,
        profiles: Vec<u32>,
        /// Air interface encryption algorithm the MS supports; omitted or null: clear only
        #[serde(default)]
        alg: Option<WebAlg>,
        /// Authentication key K to set; omitted or null keeps the current one
        #[serde(default)]
        key: Option<WebKey>,
    },
    DeleteMs {
        issi: u32,
    },
    SetMsKey {
        issi: u32,
        key: WebKey,
    },
    WipeMsKey {
        issi: u32,
    },
    SetUnknownMsProfile {
        id: u32,
    },
    ClearUnknownMsProfile {},
    SetDefaultTgProfile {
        label: String,
        alg: Option<WebAlg>,
        /// Calls must be end-to-end encrypted
        #[serde(default)]
        etee: bool,
    },
    ClearDefaultTgProfile {},
    GenerateCck {},
}

/// Air interface encryption algorithms a talkgroup or MS can be set to.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WebAlg {
    Tea1,
    Tea2,
    Tea3,
}

/// The groups of an MS profile: `"all"`, or a list of GSSIs and `[start, end]` ranges.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(untagged)]
pub enum WebGroups {
    Keyword(String),
    List(Vec<WebGroupItem>),
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(untagged)]
pub enum WebGroupItem {
    Gssi(u32),
    Range(u32, u32),
}

/// An authentication key K as 32 hexadecimal digits. Never shown in logs.
#[derive(Clone, PartialEq, Deserialize)]
#[serde(transparent)]
pub struct WebKey(String);

impl std::fmt::Debug for WebKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("WebKey(..)")
    }
}

impl WebKey {
    fn parse(&self) -> Result<[u8; 16], String> {
        let digits = self.0.trim();
        let mut key = [0u8; 16];
        if digits.len() != 32 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("the key must be 32 hexadecimal digits".to_string());
        }
        for (i, byte) in key.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&digits[2 * i..2 * i + 2], 16).map_err(|_| "the key must be 32 hexadecimal digits".to_string())?;
        }
        Ok(key)
    }
}

impl WebAlg {
    fn aie_alg(alg: Option<WebAlg>) -> Option<AieAlg> {
        Some(match alg? {
            WebAlg::Tea1 => AieAlg::Tea1,
            WebAlg::Tea2 => AieAlg::Tea2,
            WebAlg::Tea3 => AieAlg::Tea3,
        })
    }

    fn encryption(alg: Option<WebAlg>) -> Option<TgEncryption> {
        Some(TgEncryption {
            alg: Self::aie_alg(alg)?,
            gck_n: None,
        })
    }
}

fn enabled_by_default() -> bool {
    true
}

fn ssi(value: u32, what: &str) -> Result<u32, String> {
    if value > MAX_SSI {
        return Err(format!("{what} must be at most {MAX_SSI}"));
    }
    Ok(value)
}

fn label(value: String, what: &str) -> Result<String, String> {
    let value = value.trim().to_string();
    if value.is_empty() {
        return Err(format!("{what} must not be empty"));
    }
    if value.chars().count() > MAX_LABEL_LEN || value.chars().any(char::is_control) {
        return Err(format!("{what} must be at most {MAX_LABEL_LEN} printable characters"));
    }
    Ok(value)
}

fn optional_label(value: Option<String>, what: &str) -> Result<Option<String>, String> {
    match value {
        Some(v) if !v.trim().is_empty() => label(v, what).map(Some),
        _ => Ok(None),
    }
}

fn tei(value: Option<String>) -> Result<Option<u64>, String> {
    let Some(value) = value.map(|v| v.trim().to_string()).filter(|v| !v.is_empty()) else {
        return Ok(None);
    };
    let number = match value.strip_prefix("0x").or_else(|| value.strip_prefix("0X")) {
        Some(hex) => u64::from_str_radix(hex, 16),
        None => value.parse(),
    };
    match number {
        Ok(tei) if tei <= MAX_TEI => Ok(Some(tei)),
        _ => Err("the TEI must be a 60-bit number, decimal or 0x hexadecimal".to_string()),
    }
}

impl WebGroups {
    fn ranges(self) -> Result<Vec<(u32, u32)>, String> {
        let items = match self {
            WebGroups::Keyword(k) if k == "all" => return Ok(SsiSet::all().ranges().to_vec()),
            WebGroups::Keyword(_) => return Err("groups must be \"all\" or a list of GSSIs and [start, end] ranges".to_string()),
            WebGroups::List(items) => items,
        };
        if items.len() > MAX_GROUP_ITEMS {
            return Err(format!("at most {MAX_GROUP_ITEMS} GSSIs and ranges"));
        }
        let ranges: Vec<(u32, u32)> = items
            .into_iter()
            .map(|item| match item {
                WebGroupItem::Gssi(g) => (g, g),
                WebGroupItem::Range(start, end) => (start, end),
            })
            .collect();
        SsiSet::try_from_ranges(ranges)
            .map(|set| set.ranges().to_vec())
            .map_err(|e| format!("{e}: GSSIs are 0 to {MAX_SSI}, ranges [start, end] with start <= end"))
    }
}

impl WebAction {
    pub fn into_action(self) -> Result<Action, String> {
        let edit = |edit| -> Result<Action, String> { Ok(Action::EditSubscriberProvisioning { edit }) };
        match self {
            WebAction::ControlLst { enter_lst } => Ok(Action::ControlLst { enter_lst }),
            WebAction::PutTgProfile {
                gssi,
                label: l,
                alg,
                etee,
                enabled,
            } => edit(SubscriberProvisioningEdit::PutTgProfile(TgProfile {
                gssi: ssi(gssi, "the GSSI")?,
                label: label(l, "the label")?,
                encryption: WebAlg::encryption(alg),
                etee,
                enabled,
            })),
            WebAction::DeleteTgProfile { gssi } => edit(SubscriberProvisioningEdit::DeleteTgProfile {
                gssi: ssi(gssi, "the GSSI")?,
            }),
            WebAction::PutMsProfile { id, label: l, groups } => edit(SubscriberProvisioningEdit::PutMsProfile {
                id,
                label: label(l, "the label")?,
                groups: groups.ranges()?,
            }),
            WebAction::DeleteMsProfile { id } => edit(SubscriberProvisioningEdit::DeleteMsProfile { id }),
            WebAction::PutMs {
                issi,
                label: l,
                tei: t,
                enabled,
                mut profiles,
                alg,
                key,
            } => {
                profiles.sort_unstable();
                profiles.dedup();
                if profiles.is_empty() || profiles.len() > MAX_MS_PROFILES {
                    return Err(format!("an MS needs 1 to {MAX_MS_PROFILES} MS profiles"));
                }
                edit(SubscriberProvisioningEdit::PutMs {
                    issi: ssi(issi, "the ISSI")?,
                    label: optional_label(l, "the label")?,
                    tei: tei(t)?,
                    enabled,
                    profiles,
                    aie_alg: WebAlg::aie_alg(alg),
                    key: key.map(|k| k.parse()).transpose()?,
                })
            }
            WebAction::DeleteMs { issi } => edit(SubscriberProvisioningEdit::DeleteMs {
                issi: ssi(issi, "the ISSI")?,
            }),
            WebAction::SetMsKey { issi, key } => edit(SubscriberProvisioningEdit::SetMsKey {
                issi: ssi(issi, "the ISSI")?,
                key: Some(key.parse()?),
            }),
            WebAction::WipeMsKey { issi } => edit(SubscriberProvisioningEdit::SetMsKey {
                issi: ssi(issi, "the ISSI")?,
                key: None,
            }),
            WebAction::SetUnknownMsProfile { id } => edit(SubscriberProvisioningEdit::SetUnknownMsProfile { id: Some(id) }),
            WebAction::ClearUnknownMsProfile {} => edit(SubscriberProvisioningEdit::SetUnknownMsProfile { id: None }),
            WebAction::SetDefaultTgProfile { label: l, alg, etee } => edit(SubscriberProvisioningEdit::SetDefaultTgProfile {
                profile: Some(DefaultTgProfile {
                    label: label(l, "the label")?,
                    encryption: WebAlg::encryption(alg),
                    etee,
                }),
            }),
            WebAction::ClearDefaultTgProfile {} => edit(SubscriberProvisioningEdit::SetDefaultTgProfile { profile: None }),
            WebAction::GenerateCck {} => Ok(Action::GenerateCck),
        }
    }
}

fn error(status: StatusCode, message: impl std::fmt::Display) -> Response {
    (status, Json(serde_json::json!({ "error": message.to_string() }))).into_response()
}

fn control_error(e: &ControlError) -> Response {
    let status = match e {
        ControlError::UnknownNode(_) => StatusCode::NOT_FOUND,
        ControlError::NotConnected(_) | ControlError::NotIdentified(_) | ControlError::NoProvisioningAuthority(_) => StatusCode::CONFLICT,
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
    action_outcome(tokio::task::spawn_blocking(move || core.execute(&key, action, origin)).await)
}

fn action_outcome(outcome: Result<Result<ActionOutcome, ControlError>, tokio::task::JoinError>) -> Response {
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

/// The subscriber provisioning, its CCK identifiers and how far the base stations applied it.
pub async fn get_provisioning(State(state): State<AppState>, _user: AuthenticatedUser) -> Response {
    Json(state.core.provisioning()).into_response()
}

/// A provisioning action, executed at the one subscriber service the provisioning is managed at.
pub async fn post_provisioning_action(
    State(state): State<AppState>,
    user: AuthenticatedUser,
    body: Result<Json<WebAction>, JsonRejection>,
) -> Response {
    let origin = Origin::Web {
        username: user.username().to_string(),
    };
    // A parse error may quote the body, which can hold a key; only our own messages are logged.
    let action = match body {
        Ok(Json(action)) => action.into_action().and_then(|a| match a.is_provisioning() {
            true => Ok(a),
            false => Err("not a subscriber provisioning action".to_string()),
        }),
        Err(e) => {
            state
                .core
                .record_refused_provisioning(&origin, "malformed subscriber provisioning action");
            return error(StatusCode::BAD_REQUEST, e.body_text());
        }
    };
    let action = match action {
        Ok(action) => action,
        Err(reason) => {
            state.core.record_refused_provisioning(&origin, &reason);
            return error(StatusCode::BAD_REQUEST, reason);
        }
    };
    let core = state.core.clone();
    action_outcome(tokio::task::spawn_blocking(move || core.execute_provisioning(action, origin)).await)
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
        assert!(parse(r#"{"GetCcks":{"handle":1}}"#).is_err(), "no netcom requests");
    }

    #[test]
    fn provisioning_actions_are_validated() {
        use tetra_netcom::protocols::netcom::subscriber_provisioning::SubscriberProvisioningEdit as Edit;
        let action = |s: &str| {
            serde_json::from_str::<WebAction>(s)
                .map_err(|e| e.to_string())
                .and_then(WebAction::into_action)
        };
        let edit = |s: &str| match action(s) {
            Ok(Action::EditSubscriberProvisioning { edit }) => edit,
            other => panic!("{s}: {other:?}"),
        };
        assert_eq!(
            edit(r#"{"action":"put_tg_profile","gssi":91,"label":" Ops ","alg":"tea2","etee":true}"#),
            Edit::PutTgProfile(TgProfile {
                gssi: 91,
                label: "Ops".into(),
                encryption: Some(TgEncryption {
                    alg: AieAlg::Tea2,
                    gck_n: None
                }),
                etee: true,
                enabled: true,
            })
        );
        let groups = |json: &str| match edit(&format!(r#"{{"action":"put_ms_profile","label":"P","groups":{json}}}"#)) {
            Edit::PutMsProfile { id: None, groups, .. } => groups,
            other => panic!("{other:?}"),
        };
        assert_eq!(groups(r#""all""#), vec![(0, MAX_SSI)]);
        assert_eq!(groups("[5,[1,3],4,[9,9]]"), vec![(1, 5), (9, 9)], "merged and sorted");
        assert_eq!(groups("[]"), vec![]);
        assert_eq!(
            edit(r#"{"action":"put_ms","issi":1001,"label":"","tei":"0x10","enabled":true,"profiles":[2,1,2]}"#),
            Edit::PutMs {
                issi: 1001,
                label: None,
                tei: Some(16),
                enabled: true,
                profiles: vec![1, 2],
                aie_alg: None,
                key: None,
            }
        );
        assert!(matches!(
            edit(r#"{"action":"put_ms","issi":1001,"enabled":true,"profiles":[1],"alg":"tea2"}"#),
            Edit::PutMs {
                aie_alg: Some(AieAlg::Tea2),
                ..
            }
        ));
        let key = "00112233445566778899AaBbCcDdEeFf";
        let mut expected = [0u8; 16];
        for (i, b) in expected.iter_mut().enumerate() {
            *b = (i as u8) * 0x11;
        }
        assert_eq!(
            edit(&format!(r#"{{"action":"set_ms_key","issi":1001,"key":"{key}"}}"#)),
            Edit::SetMsKey {
                issi: 1001,
                key: Some(expected)
            }
        );
        assert_eq!(
            edit(r#"{"action":"wipe_ms_key","issi":1001}"#),
            Edit::SetMsKey { issi: 1001, key: None }
        );
        assert_eq!(
            edit(r#"{"action":"clear_unknown_ms_profile"}"#),
            Edit::SetUnknownMsProfile { id: None }
        );
        assert_eq!(
            edit(r#"{"action":"set_default_tg_profile","label":"Default"}"#),
            Edit::SetDefaultTgProfile {
                profile: Some(DefaultTgProfile {
                    label: "Default".into(),
                    encryption: None,
                    etee: false,
                })
            }
        );
        assert_eq!(action(r#"{"action":"generate_cck"}"#), Ok(Action::GenerateCck));

        for bad in [
            r#"{"action":"put_tg_profile","gssi":16777216,"label":"x"}"#,
            r#"{"action":"put_tg_profile","gssi":1,"label":"  "}"#,
            r#"{"action":"put_tg_profile","gssi":1,"label":"a
b"}"#,
            r#"{"action":"put_tg_profile","gssi":1,"label":"x","alg":"tea4"}"#,
            r#"{"action":"put_tg_profile","gssi":1,"label":"x","gck_n":1}"#,
            r#"{"action":"put_ms_profile","label":"P","groups":"some"}"#,
            r#"{"action":"put_ms_profile","label":"P","groups":[[5,1]]}"#,
            r#"{"action":"put_ms_profile","label":"P","groups":[16777216]}"#,
            r#"{"action":"put_ms","issi":1,"enabled":true,"profiles":[]}"#,
            r#"{"action":"put_ms","issi":1,"tei":"x","enabled":true,"profiles":[1]}"#,
            r#"{"action":"put_ms","issi":1,"tei":"0x1000000000000000","enabled":true,"profiles":[1]}"#,
            r#"{"action":"set_ms_key","issi":1}"#,
            r#"{"action":"generate_cck","cck_id":5}"#,
        ] {
            assert!(action(bad).is_err(), "{bad}");
        }
        assert_eq!(
            action(&format!(
                r#"{{"action":"put_tg_profile","gssi":1,"label":"{}"}}"#,
                "x".repeat(MAX_LABEL_LEN + 1)
            ))
            .map(|_| ()),
            Err(format!("the label must be at most {MAX_LABEL_LEN} printable characters"))
        );

        // Malformed keys are refused without repeating them, and parsed ones are never printed.
        for key in [
            "0011223344556677",
            "zz112233445566778899aabbccddeeff",
            "00112233445566778899aabbccddeeff00",
        ] {
            let error = action(&format!(r#"{{"action":"set_ms_key","issi":1,"key":"{key}"}}"#)).unwrap_err();
            assert!(!error.contains(key), "{error}");
        }
        let parsed: WebAction = serde_json::from_str(&format!(r#"{{"action":"set_ms_key","issi":1,"key":"{key}"}}"#)).unwrap();
        assert!(!format!("{parsed:?}").contains(key));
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
