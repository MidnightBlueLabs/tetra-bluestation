//! The data stores held by the subscriber service: groups, CCKs and subscribers.
//!
//! At startup, [`fetch_datastores`] retrieves every store a `[[netcom]]` endpoint is configured to
//! serve, before the realtime part of the stack is built, so that the entities start out with the
//! stores in [`StackState`]. Whatever is not retrieved within the time limit is left to MM, which
//! retries at runtime.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use crossbeam_channel::RecvTimeoutError;
use tetra_config::bluestation_bs::{FullSubscriberDb, GroupStore, SharedConfig, StackState};
use tetra_core::TdmaTime;
use tetra_netcom::common::error::NetErrorType;
use tetra_netcom::protocols::netcom::NetcomServiceUsage;
use tetra_netcom::protocols::netcom::request::NetcomRequest;
use tetra_netcom::protocols::netcom::response::NetcomResponse;
use tetra_netcom::protocols::netcom::subscriber_service::{CckRecord, GroupRecord, SubscriberRecord};

use crate::netcom::entity::NetcomEntityLink;

/// Delay before resending a query that failed because no endpoint was connected (yet)
const RETRY_INTERVAL: Duration = Duration::from_millis(250);

/// Startup queries use handles from the top of the handle space, so that answers arriving after
/// the fetch gave up can't be mistaken for answers to MM's own queries, which count up from 1.
const FIRST_HANDLE: u32 = 0xFFFF_0000;

/// A netcom endpoint is configured to serve `usage`
pub fn is_served(config: &SharedConfig, usage: NetcomServiceUsage) -> bool {
    config.config().netcom.iter().any(|n| n.usage.contains(&usage))
}

pub fn store_groups(state: &StackState, groups: Vec<GroupRecord>) {
    tracing::info!("retrieved group store with {} group(s)", groups.len());
    set_groups(state, groups);
}

/// Takes the current and next CCK at time `now`
pub fn store_ccks(state: &StackState, ccks: Vec<CckRecord>, now: TdmaTime) {
    tracing::info!("retrieved {} CCK(s)", ccks.len());
    set_ccks(state, ccks, now);
}

pub fn store_subscribers(state: &StackState, subscribers: Vec<SubscriberRecord>) {
    tracing::info!("retrieved subscriber store with {} subscriber(s)", subscribers.len());
    set_subscribers(state, subscribers);
}

fn set_groups(state: &StackState, groups: Vec<GroupRecord>) {
    for group in &groups {
        tracing::debug!("  {:?}", group);
    }
    state.set_groups(GroupStore::from_records(groups));
}

fn set_ccks(state: &StackState, ccks: Vec<CckRecord>, now: TdmaTime) {
    for cck in &ccks {
        tracing::debug!("  {:?}", cck);
    }
    state.with_crypto_state(|cs| cs.set_retrieved_ccks(&ccks, now));
}

fn set_subscribers(state: &StackState, subscribers: Vec<SubscriberRecord>) {
    for subscriber in &subscribers {
        tracing::debug!("  {:?}", subscriber);
    }
    let count = subscribers.len();
    let db = FullSubscriberDb::from_records(subscribers);
    if db.len() != count {
        tracing::warn!("ignored {} subscriber(s) with invalid group ranges", count - db.len());
    }
    state.set_full_subscriber_db(db);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Store {
    Groups,
    Ccks,
    Subscribers,
}

impl Store {
    const ALL: [Store; 3] = [Store::Groups, Store::Ccks, Store::Subscribers];

    fn usage(self) -> NetcomServiceUsage {
        match self {
            Store::Groups => NetcomServiceUsage::GroupStoreQuery,
            Store::Ccks => NetcomServiceUsage::CckQuery,
            Store::Subscribers => NetcomServiceUsage::SubscriberStoreQuery,
        }
    }

    fn query(self, handle: u32) -> NetcomRequest {
        match self {
            Store::Groups => NetcomRequest::GetGroupStore { handle },
            Store::Ccks => NetcomRequest::GetCcks { handle },
            Store::Subscribers => NetcomRequest::GetSubscribers { handle },
        }
    }

    fn name(self) -> &'static str {
        match self {
            Store::Groups => "group store",
            Store::Ccks => "CCKs",
            Store::Subscribers => "subscriber store",
        }
    }
}

/// Data stores retrieved at startup; None if not retrieved
#[derive(Debug, Default)]
pub struct Datastores {
    pub groups: Option<Vec<GroupRecord>>,
    pub ccks: Option<Vec<CckRecord>>,
    pub subscribers: Option<Vec<SubscriberRecord>>,
}

impl Datastores {
    /// Takes the store from the answer to its query. Hands back the answer if it is the wrong one.
    fn take(&mut self, store: Store, response: NetcomResponse) -> Result<(), NetcomResponse> {
        match (store, response) {
            (Store::Groups, NetcomResponse::GroupStore { groups, .. }) => self.groups = Some(groups),
            (Store::Ccks, NetcomResponse::Ccks { ccks, .. }) => self.ccks = Some(ccks),
            (Store::Subscribers, NetcomResponse::Subscribers { subscribers, .. }) => self.subscribers = Some(subscribers),
            (_, response) => return Err(response),
        }
        Ok(())
    }

    /// Puts whatever was retrieved into `state`, taking the current and next CCK at time `now`.
    /// [`fetch_datastores`] already reported what it retrieved.
    pub fn store_in(self, state: &StackState, now: TdmaTime) {
        if let Some(groups) = self.groups {
            set_groups(state, groups);
        }
        if let Some(ccks) = self.ccks {
            set_ccks(state, ccks, now);
        }
        if let Some(subscribers) = self.subscribers {
            set_subscribers(state, subscribers);
        }
    }

    /// What was retrieved, e.g. `12 group(s), 3 CCK(s)`
    fn summary(&self) -> String {
        let mut parts = Vec::new();
        if let Some(groups) = &self.groups {
            parts.push(format!("{} group(s)", groups.len()));
        }
        if let Some(ccks) = &self.ccks {
            parts.push(format!("{} CCK(s)", ccks.len()));
        }
        if let Some(subscribers) = &self.subscribers {
            parts.push(format!("{} subscriber(s)", subscribers.len()));
        }
        if parts.is_empty() {
            "nothing".to_string()
        } else {
            parts.join(", ")
        }
    }
}

/// Retrieves every data store a netcom endpoint is configured to serve, waiting at most
/// `max_time`. Queries that fail because no endpoint is connected yet are retried; other errors
/// give up on that store. Blocks, so call it before the realtime stack is started.
pub fn fetch_datastores(config: &SharedConfig, link: &NetcomEntityLink, max_time: Duration) -> Datastores {
    let start = Instant::now();
    let deadline = start + max_time;
    let mut retrieved = Datastores::default();

    // Stores still to retrieve, with when to (re)send the query; None while it is in flight
    let mut wanted: HashMap<Store, Option<Instant>> = Store::ALL
        .into_iter()
        .filter(|s| is_served(config, s.usage()))
        .map(|s| (s, Some(start)))
        .collect();
    if wanted.is_empty() {
        return retrieved;
    }
    tracing::debug!("retrieving data stores from subscriber service (max {:?})", max_time);
    // Stores given up on, with why
    let mut failed: Vec<(Store, String)> = Vec::new();

    let mut in_flight: HashMap<u32, Store> = HashMap::new();
    let mut next_handle = FIRST_HANDLE;
    loop {
        let now = Instant::now();
        for (store, due) in wanted.iter_mut() {
            if due.is_some_and(|due| now >= due) {
                link.put_query(store.query(next_handle));
                in_flight.insert(next_handle, *store);
                next_handle = next_handle.wrapping_add(1);
                *due = None;
            }
        }
        if wanted.is_empty() || now >= deadline {
            break;
        }

        let wake = wanted.values().flatten().copied().fold(deadline, Instant::min);
        let response = match link.recv_query_response_timeout(wake.saturating_duration_since(now)) {
            Ok(response) => response,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => break,
        };
        let Some(store) = in_flight.remove(&response.get_handle()) else {
            tracing::warn!("dropping answer to unknown query: {:?}", response);
            continue;
        };
        match response {
            NetcomResponse::Error {
                error: error @ (NetErrorType::Unavailable(_) | NetErrorType::Timeout),
                ..
            } => {
                tracing::debug!("{} retrieval failed: {}, retrying", store.name(), error.description());
                wanted.insert(store, Some(Instant::now() + RETRY_INTERVAL));
            }
            NetcomResponse::Error { error, .. } => {
                failed.push((store, error.description()));
                wanted.remove(&store);
            }
            response => {
                if let Err(response) = retrieved.take(store, response) {
                    tracing::warn!("unexpected {} response {:?}", store.name(), response);
                }
                wanted.remove(&store);
            }
        }
    }

    let elapsed = format!("{:.1}s", start.elapsed().as_secs_f64());
    failed.extend(
        wanted
            .into_keys()
            .map(|store| (store, "no answer in time, MM retries later".to_string())),
    );
    if failed.is_empty() {
        tracing::info!("data stores retrieved in {}: {}", elapsed, retrieved.summary());
    } else {
        let failed: Vec<String> = failed.iter().map(|(store, why)| format!("{} ({})", store.name(), why)).collect();
        tracing::warn!(
            "data stores retrieved in {}: {}; not retrieved: {}",
            elapsed,
            retrieved.summary(),
            failed.join(", ")
        );
    }
    retrieved
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;

    use tetra_config::bluestation_bs::from_toml_str;
    use tetra_core::tetra_entities::TetraEntity;

    use crate::netcom::helpers;

    const CONFIG: &str = r#"
config_version = "0.7"
stack_mode = "Bs"
[phy_io]
backend = "None"
[net_info]
mcc = 204
mnc = 1337
[cell_info]
main_carrier = 1521
freq_band = 4
freq_offset = 0
duplex_spacing = 4
reverse_operation = false
location_area = 2
[[netcom]]
host = "127.0.0.1"
port = 9003
"#;

    fn config(usage: &str) -> SharedConfig {
        SharedConfig::from_parts(from_toml_str(&format!("{CONFIG}usage = [{usage}]\n")).unwrap())
    }

    /// Fetches with a fake broker that answers each query with `answer`, or not at all if it returns None
    fn fetch(
        usage: &str,
        max_time: Duration,
        mut answer: impl FnMut(&NetcomRequest) -> Option<NetcomResponse> + Send + 'static,
    ) -> (Datastores, Vec<NetcomRequest>) {
        let mut links = helpers::build_all_links();
        let link = links.endpoints.remove(&TetraEntity::Mm).unwrap();
        let query_rx = links.query_receivers.remove(&TetraEntity::Mm).unwrap();
        let resp_tx = links.query_resp_senders.remove(&TetraEntity::Mm).unwrap();
        let broker = thread::spawn(move || {
            let mut queries = Vec::new();
            while let Ok(query) = query_rx.recv() {
                if let Some(response) = answer(&query) {
                    resp_tx.send(response).unwrap();
                }
                queries.push(query);
            }
            queries
        });
        let stores = fetch_datastores(&config(usage), &link, max_time);
        drop(link);
        drop(links);
        (stores, broker.join().unwrap())
    }

    fn answer_all(query: &NetcomRequest) -> Option<NetcomResponse> {
        let handle = query.get_handle();
        Some(match query {
            NetcomRequest::GetGroupStore { .. } => NetcomResponse::GroupStore {
                handle,
                groups: vec![GroupRecord {
                    gssi: 91,
                    label: "TG91".into(),
                    aie_alg: None,
                }],
            },
            NetcomRequest::GetCcks { .. } => NetcomResponse::Ccks {
                handle,
                ccks: vec![CckRecord {
                    cck_id: 7,
                    key: [7; 10],
                    valid_from: None,
                }],
            },
            NetcomRequest::GetSubscribers { .. } => NetcomResponse::Subscribers {
                handle,
                subscribers: vec![SubscriberRecord {
                    issi: 1000001,
                    groups: vec![(91, 91)],
                }],
            },
            _ => panic!("unexpected query {:?}", query),
        })
    }

    #[test]
    fn test_all_configured_stores_retrieved_and_stored() {
        let usage = "\"GroupStoreQuery\", \"CckQuery\", \"SubscriberStoreQuery\"";
        let (stores, queries) = fetch(usage, Duration::from_secs(5), answer_all);
        assert_eq!(queries.len(), 3);
        assert!(queries.iter().all(|q| q.get_handle() >= FIRST_HANDLE));

        let state = StackState::new();
        stores.store_in(&state, TdmaTime::default());
        assert!(state.with_groups(|g| g.unwrap().get(91).is_some()));
        assert!(state.with_crypto_state(|cs| cs.ccks_retrieved()));
        assert!(state.with_full_subscriber_db(|db| db.unwrap().get_groups(1000001).unwrap().contains(91)));
    }

    #[test]
    fn test_only_served_stores_are_requested() {
        let (stores, queries) = fetch("\"SubscriberStoreQuery\"", Duration::from_secs(5), answer_all);
        assert_eq!(queries.len(), 1);
        assert!(stores.groups.is_none() && stores.ccks.is_none() && stores.subscribers.is_some());

        let (stores, queries) = fetch("\"MsAuthQuery\"", Duration::from_secs(5), answer_all);
        assert!(queries.is_empty());
        assert!(stores.groups.is_none() && stores.ccks.is_none() && stores.subscribers.is_none());
    }

    #[test]
    fn test_retried_while_unavailable() {
        let mut attempts = 0;
        let (stores, queries) = fetch("\"GroupStoreQuery\"", Duration::from_secs(5), move |query| {
            attempts += 1;
            if attempts < 3 {
                let error = NetErrorType::Unavailable("not connected".into());
                Some(NetcomResponse::Error {
                    handle: query.get_handle(),
                    error,
                })
            } else {
                answer_all(query)
            }
        });
        assert_eq!(queries.len(), 3);
        assert!(stores.groups.is_some());
    }

    #[test]
    fn test_permanent_error_gives_up_on_that_store() {
        let start = Instant::now();
        let (stores, queries) = fetch("\"GroupStoreQuery\", \"CckQuery\"", Duration::from_secs(5), |query| match query {
            NetcomRequest::GetCcks { handle } => Some(NetcomResponse::Error {
                handle: *handle,
                error: NetErrorType::Unauthorized,
            }),
            _ => answer_all(query),
        });
        assert!(
            start.elapsed() < Duration::from_secs(1),
            "no waiting for a store that can't be retrieved"
        );
        assert_eq!(queries.len(), 2);
        assert!(stores.groups.is_some() && stores.ccks.is_none());
    }

    #[test]
    fn test_gives_up_after_max_time() {
        let start = Instant::now();
        let (stores, queries) = fetch("\"CckQuery\"", Duration::from_millis(200), |_| None);
        assert!(start.elapsed() >= Duration::from_millis(200));
        assert!(start.elapsed() < Duration::from_secs(1));
        assert_eq!(queries.len(), 1);
        assert!(stores.ccks.is_none());
    }
}
