//! What a base station retrieves from its subscriber service before its radio starts: the
//! subscriber provisioning and, in security class 3, the CCKs.
//!
//! With a `[[netcom]]` endpoint of usage `SubscriberService`, the stack is only built once
//! [`fetch_datastores`] retrieved them, so that the entities start out with them in
//! [`StackState`]. It retries for as long as it takes. MM then keeps the provisioning up to date.
//! Without such an endpoint, the stack starts with an open provisioning: every radio may
//! register and use every group, all in clear.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crossbeam_channel::RecvTimeoutError;
use tetra_config::bluestation_bs::{SharedConfig, StackState};
use tetra_core::SecurityClass;
use tetra_netcom::common::error::NetErrorType;
use tetra_netcom::protocols::netcom::request::NetcomRequest;
use tetra_netcom::protocols::netcom::response::NetcomResponse;
use tetra_netcom::protocols::netcom::subscriber_provisioning::SubscriberProvisioning;
use tetra_netcom::protocols::netcom::subscriber_service::CckRecord;

use crate::netcom::entity::NetcomEntityLink;

/// Delay before resending a query that failed
const RETRY_INTERVAL: Duration = Duration::from_secs(1);

/// Interval of the log line telling what the base station still waits for
const PROGRESS_INTERVAL: Duration = Duration::from_secs(30);

/// Startup queries use handles from the top of the handle space, so that late answers can't be
/// mistaken for answers to MM's own queries, which count up from 1.
const FIRST_HANDLE: u32 = 0xFFFF_0000;

/// Data retrieved at startup
pub struct Datastores {
    pub provisioning: SubscriberProvisioning,
    /// The CCKs, oldest first; only retrieved in security class 3
    pub ccks: Option<Vec<CckRecord>>,
}

impl Datastores {
    /// Puts the retrieved data into `state`; the newest CCK becomes the current one.
    pub fn store_in(self, state: &StackState) {
        state.with_subscriber_provisioning_mut(|s| s.replace(self.provisioning));
        if let Some(ccks) = self.ccks {
            state.with_crypto_state(|cs| cs.set_retrieved_ccks(&ccks));
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Store {
    Provisioning,
    Ccks,
}

impl Store {
    fn query(self, handle: u32) -> NetcomRequest {
        match self {
            Store::Provisioning => NetcomRequest::GetSubscriberProvisioning { handle, known: None },
            Store::Ccks => NetcomRequest::GetCcks { handle },
        }
    }

    fn name(self) -> &'static str {
        match self {
            Store::Provisioning => "subscriber provisioning",
            Store::Ccks => "CCKs",
        }
    }
}

/// Retrieval state of one store
#[derive(Debug)]
enum Wanted {
    /// To be requested at this time
    Due(Instant),
    /// Requested under this handle
    InFlight(u32),
}

/// Retrieves the subscriber provisioning and, in class 3, the CCKs from the subscriber service,
/// retrying until it has them. None if the base station is not configured with a subscriber
/// service, or if `is_running` was cleared while waiting. Blocks, so call it before the
/// realtime stack is started.
pub fn fetch_datastores(config: &SharedConfig, link: &NetcomEntityLink, is_running: &AtomicBool) -> Option<Datastores> {
    if !config.config().uses_subscriber_service() {
        return None;
    }
    fetch(link, is_running, config.config().security.security_class == SecurityClass::Class3)
}

/// Retrieves the provisioning, and the CCKs if `class3`, until it has them or `is_running` is cleared
fn fetch(link: &NetcomEntityLink, is_running: &AtomicBool, class3: bool) -> Option<Datastores> {
    let start = Instant::now();
    let mut wanted: Vec<(Store, Wanted)> = vec![(Store::Provisioning, Wanted::Due(start))];
    if class3 {
        wanted.push((Store::Ccks, Wanted::Due(start)));
    }
    tracing::info!(
        "retrieving the {} from the subscriber service; the radio starts once they are retrieved",
        wanted.iter().map(|(s, _)| s.name()).collect::<Vec<_>>().join(" and ")
    );

    let mut provisioning = None;
    let mut ccks = None;
    let mut next_handle = FIRST_HANDLE;
    let mut last_error: Option<String> = None;
    let mut next_progress = start + PROGRESS_INTERVAL;
    while !wanted.is_empty() {
        if !is_running.load(Ordering::SeqCst) {
            tracing::info!("stopped while waiting for the subscriber service");
            return None;
        }
        let now = Instant::now();
        for (store, state) in wanted.iter_mut() {
            if matches!(state, Wanted::Due(due) if now >= *due) {
                link.put_query(store.query(next_handle));
                *state = Wanted::InFlight(next_handle);
                next_handle = next_handle.wrapping_add(1);
            }
        }
        if now >= next_progress {
            next_progress = now + PROGRESS_INTERVAL;
            tracing::warn!(
                "still waiting for the subscriber service after {:.0}s{}",
                start.elapsed().as_secs_f64(),
                last_error.as_deref().map(|e| format!(": {e}")).unwrap_or_default()
            );
        }

        // Wake up for the next retry, the next progress line, or at least every second to
        // notice a stop
        let wake = wanted
            .iter()
            .filter_map(|(_, s)| match s {
                Wanted::Due(due) => Some(*due),
                Wanted::InFlight(_) => None,
            })
            .fold(next_progress.min(now + RETRY_INTERVAL), Instant::min);
        let response = match link.recv_query_response_timeout(wake.saturating_duration_since(now)) {
            Ok(response) => response,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => return None,
        };
        let handle = response.get_handle();
        let Some(index) = wanted.iter().position(|(_, s)| matches!(s, Wanted::InFlight(h) if *h == handle)) else {
            tracing::debug!("dropping answer to an earlier query: {:?}", response);
            continue;
        };
        let store = wanted[index].0;
        let failure = match (store, response) {
            (
                Store::Provisioning,
                NetcomResponse::SubscriberProvisioning {
                    snapshot: Some(snapshot), ..
                },
            ) => match SubscriberProvisioning::from_snapshot(snapshot) {
                Ok(p) => {
                    provisioning = Some(p);
                    None
                }
                Err(e) => Some(format!("invalid subscriber provisioning: {e}")),
            },
            (Store::Ccks, NetcomResponse::Ccks { ccks: retrieved, .. }) if retrieved.is_empty() => {
                Some("the subscriber service has no CCK".to_string())
            }
            (Store::Ccks, NetcomResponse::Ccks { ccks: retrieved, .. }) => {
                ccks = Some(retrieved);
                None
            }
            (_, NetcomResponse::Error { error, .. }) => Some(describe(store, &error)),
            (_, other) => Some(format!("unexpected answer {other:?}")),
        };
        match failure {
            None => {
                wanted.remove(index);
            }
            Some(why) => {
                let why = format!("{}: {why}", store.name());
                // Each distinct failure is logged once; the progress line repeats the last one.
                if last_error.as_ref() != Some(&why) {
                    tracing::warn!("retrieving the {}, retrying", why);
                }
                last_error = Some(why);
                wanted[index].1 = Wanted::Due(Instant::now() + RETRY_INTERVAL);
            }
        }
    }

    let provisioning = provisioning.expect("retrieved");
    tracing::info!(
        "retrieved the subscriber provisioning (revision {}: {} talkgroup profile(s), {} MS profile(s), {} MS(es)){} in {:.1}s",
        provisioning.version().revision,
        provisioning.tg_profiles().count(),
        provisioning.ms_profiles().count(),
        provisioning.mses().count(),
        ccks.as_ref()
            .map(|c: &Vec<CckRecord>| format!(" and {} CCK(s)", c.len()))
            .unwrap_or_default(),
        start.elapsed().as_secs_f64()
    );
    Some(Datastores { provisioning, ccks })
}

fn describe(store: Store, error: &NetErrorType) -> String {
    match (store, error) {
        (_, NetErrorType::Unauthorized) => format!(
            "refused, the subscriber service must grant this base station {}",
            match store {
                Store::Provisioning => "SubscriberProvisioningQuery",
                Store::Ccks => "CckQuery",
            }
        ),
        (_, error) => error.description(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::thread;

    use tetra_config::bluestation_bs::from_toml_str;
    use tetra_core::tetra_entities::TetraEntity;
    use tetra_netcom::protocols::netcom::subscriber_provisioning::SubscriberProvisioningVersion;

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
"#;

    const SUBSCRIBER_SERVICE: &str = "[[netcom]]\nhost = \"127.0.0.1\"\nport = 9003\nusage = [\"SubscriberService\"]\n";

    fn config(extra: &str) -> Cfg {
        Cfg::Config(SharedConfig::from_parts(from_toml_str(&format!("{CONFIG}{extra}")).unwrap()))
    }

    /// A base station config, or a class 3 one with a subscriber service, which a test can't
    /// build without an approval of air interface encryption
    enum Cfg {
        Config(SharedConfig),
        Class3,
    }

    fn class3_config() -> Cfg {
        Cfg::Class3
    }

    /// Fetches with a fake broker that answers each query with `answer`, or not at all if it
    /// returns None, until `is_running` is cleared
    fn fetch(
        config: Cfg,
        is_running: Arc<AtomicBool>,
        mut answer: impl FnMut(&NetcomRequest) -> Option<NetcomResponse> + Send + 'static,
    ) -> (Option<Datastores>, Vec<NetcomRequest>) {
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
        let stores = match config {
            Cfg::Config(config) => fetch_datastores(&config, &link, &is_running),
            Cfg::Class3 => super::fetch(&link, &is_running, true),
        };
        drop(link);
        drop(links);
        (stores, broker.join().unwrap())
    }

    fn running() -> Arc<AtomicBool> {
        Arc::new(AtomicBool::new(true))
    }

    fn answer_all(query: &NetcomRequest) -> Option<NetcomResponse> {
        let handle = query.get_handle();
        Some(match query {
            NetcomRequest::GetSubscriberProvisioning { .. } => NetcomResponse::SubscriberProvisioning {
                handle,
                snapshot: Some(
                    SubscriberProvisioning::new(SubscriberProvisioningVersion {
                        generation: 1,
                        revision: 4,
                    })
                    .to_snapshot(),
                ),
                aie_algs: Vec::new(),
            },
            NetcomRequest::GetCcks { .. } => NetcomResponse::Ccks {
                handle,
                ccks: vec![CckRecord { cck_id: 7, key: [7; 10] }, CckRecord { cck_id: 8, key: [8; 10] }],
            },
            _ => panic!("unexpected query {:?}", query),
        })
    }

    #[test]
    fn test_nothing_is_retrieved_without_a_subscriber_service() {
        let (stores, queries) = fetch(config(""), running(), answer_all);
        assert!(stores.is_none() && queries.is_empty());
    }

    #[test]
    fn test_class3_retrieves_provisioning_and_ccks() {
        let (stores, queries) = fetch(class3_config(), running(), answer_all);
        assert_eq!(queries.len(), 2);
        assert!(queries.iter().all(|q| q.get_handle() >= FIRST_HANDLE));

        let state = StackState::new();
        stores.unwrap().store_in(&state);
        assert_eq!(state.with_subscriber_provisioning(|s| s.version().map(|v| v.revision)), Some(4));
        assert!(state.with_crypto_state(|cs| cs.cck_get_current().is_err()), "class 1 state");
        state.with_crypto_state(|cs| cs.class_switch(SecurityClass::Class3).unwrap());
        assert_eq!(state.with_crypto_state(|cs| cs.cck_get_current().unwrap().cck_id), 8, "newest CCK");
    }

    #[test]
    fn test_class1_retrieves_no_ccks() {
        let (stores, queries) = fetch(config(SUBSCRIBER_SERVICE), running(), answer_all);
        assert_eq!(queries.len(), 1);
        assert!(stores.unwrap().ccks.is_none());
    }

    #[test]
    fn test_failures_are_retried_until_answered() {
        let mut attempts = 0;
        let (stores, queries) = fetch(config(SUBSCRIBER_SERVICE), running(), move |query| {
            attempts += 1;
            let error = match attempts {
                1 => NetErrorType::Unavailable("not connected".into()),
                2 => NetErrorType::Unauthorized,
                _ => return answer_all(query),
            };
            Some(NetcomResponse::Error {
                handle: query.get_handle(),
                error,
            })
        });
        assert_eq!(queries.len(), 3);
        assert!(stores.is_some());
    }

    #[test]
    fn test_stopping_ends_the_wait() {
        let is_running = running();
        let stop = is_running.clone();
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(200));
            stop.store(false, Ordering::SeqCst);
        });
        let start = Instant::now();
        let (stores, queries) = fetch(config(SUBSCRIBER_SERVICE), is_running, |_| None);
        assert!(stores.is_none());
        assert_eq!(queries.len(), 1, "an unanswered query is not resent");
        assert!(start.elapsed() < Duration::from_secs(3));
    }
}
