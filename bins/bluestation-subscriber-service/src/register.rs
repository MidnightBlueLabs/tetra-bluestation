//! The subscriber database and the query answering built on top of it.

use std::collections::{HashMap, HashSet};

use tetra_crypto::components::auth;
use tetra_crypto::random;
use tetra_netcom::common::error::NetErrorType;
use tetra_netcom::protocols::netcom::NetcomAuthorization;
use tetra_netcom::protocols::netcom::custom::CustomHandlers;
use tetra_netcom::protocols::netcom::node::{NodeProfile, NodeType};
use tetra_netcom::protocols::netcom::request::{NetcomRequest, NetcomRequestType};
use tetra_netcom::protocols::netcom::response::NetcomResponse;
use tetra_netcom::protocols::netcom::subscriber_service::{
    AuthData, AuthRecord, CckRecord, GroupRecord, SubscriberRecord as WireSubscriberRecord, SubscriberRecordExt,
};

use crate::config::{Database, SubscriberRecord};

pub struct Register {
    allow_unknown: bool,
    never_send_keys: bool,
    records: HashMap<u32, SubscriberRecord>,
    groups: Vec<GroupRecord>,
    ccks: Vec<CckRecord>,
    custom: CustomHandlers,
}

impl Register {
    pub fn new(db: Database, groups: Vec<GroupRecord>, ccks: Vec<CckRecord>, allow_unknown: bool, never_send_keys: bool) -> Self {
        Self {
            allow_unknown,
            never_send_keys,
            records: db.records.into_iter().map(|r| (r.ssi, r)).collect(),
            groups,
            ccks,
            custom: CustomHandlers::new(),
        }
    }

    /// Answer custom requests with `custom`, and offer them to peers authorized for them.
    pub fn with_custom_handlers(mut self, custom: CustomHandlers) -> Self {
        self.custom = custom;
        self
    }

    pub fn num_groups(&self) -> usize {
        self.groups.len()
    }

    pub fn num_ccks(&self) -> usize {
        self.ccks.len()
    }

    pub fn len(&self) -> usize {
        self.records.len()
    }

    /// Unknown and disabled SSIs are never authorized.
    pub fn is_authorized(&self, ssi: u32) -> bool {
        self.records.get(&ssi).is_some_and(|r| r.enabled)
    }

    /// Unknown and disabled SSIs are never authorized.
    pub fn is_disabled(&self, ssi: u32) -> bool {
        self.records.get(&ssi).is_some_and(|r| !r.enabled)
    }

    /// Any SSI in the registry, enabled or disabled
    #[allow(dead_code)]
    pub fn is_known(&self, ssi: u32) -> bool {
        self.records.get(&ssi).is_some()
    }

    /// Only handed out for subscribers that are actually authorized.
    pub fn auth_data(&self, ssi: u32) -> Option<AuthData> {
        let record = self.records.get(&ssi).filter(|r| r.enabled)?;
        let k = record.key_k?;
        let rs = random::gen_cs_rand80();
        if self.never_send_keys {
            let rand1 = random::gen_cs_rand80();
            Some(AuthData::Secure { rs, rand1 })
        } else {
            let (ks, ksp) = auth::funcs::derive_session_keys(&k, &rs);
            Some(AuthData::KsKspRsTuple {
                ks: ks.key,
                ksp: ksp.key,
                rs,
            })
        }
    }

    pub fn verify_auth(
        &self,
        ssi: u32,
        rs: [u8; 10],
        rand1: [u8; 10],
        res1: u32,
        rand2: Option<[u8; 10]>,
    ) -> (bool, Option<u32>, Option<[u8; 10]>) {
        // Check user registered, enabled and has key K
        let Some(record) = self.records.get(&ssi).filter(|r| r.enabled) else {
            return (false, None, None);
        };
        let Some(k) = record.key_k else {
            return (false, None, None);
        };

        // Compute expected reponse
        let (ks, ksp) = auth::funcs::derive_session_keys(&k, &rs);
        let (res1_expected, dck1) = auth::funcs::compute_res1(&ks, &rand1);

        if res1_expected == res1 {
            // Client auth OK
            if let Some(rand2) = rand2 {
                // Mutual auth requested
                let (res2, dck2) = auth::funcs::compute_res2(&ksp, &rand2);
                let dck = auth::funcs::combine_dck(&dck1, &dck2);
                (true, Some(res2), Some(dck))
            } else {
                // Single auth. TB4 implements a XOR or DCK1 and DCK2, so we can just use dck1 immediately
                (true, None, Some(dck1))
            }
        } else {
            // Client auth failed
            (false, None, None)
        }
    }

    /// Every provisioned subscriber, ordered by SSI.
    #[allow(dead_code)]
    pub fn records(&self) -> Vec<AuthRecord> {
        let mut records: Vec<AuthRecord> = self
            .records
            .values()
            .map(|r| AuthRecord {
                issi: r.ssi,
                authorized: r.enabled,
            })
            .collect();
        records.sort_unstable_by_key(|r| r.issi);
        records
    }

    /// Every enabled subscriber, ordered by SSI. Disabled subscribers are left out;
    /// TEI and K are never included.
    pub fn subscribers(&self) -> Vec<WireSubscriberRecord> {
        let mut subscribers: Vec<WireSubscriberRecord> = self
            .records
            .values()
            .filter(|r| r.enabled)
            .map(|r| WireSubscriberRecord::new(r.ssi, &r.groups))
            .collect();
        subscribers.sort_unstable_by_key(|r| r.issi);
        subscribers
    }

    /// Answer `query` from a peer granted `authorizations`.
    pub fn answer(&self, query: &NetcomRequest, authorizations: &HashSet<NetcomAuthorization>) -> NetcomResponse {
        if let Some(required) = query.authorization()
            && !authorizations.contains(&required)
        {
            return NetcomResponse::Error {
                handle: query.get_handle(),
                error: NetErrorType::Unauthorized,
            };
        }

        match query {
            NetcomRequest::GetCapabilities { handle } => NetcomResponse::Capabilities {
                handle: *handle,
                capabilities: server_profile(&self.custom).capabilities_for(authorizations),
            },
            // NetcomRequest::AuthGetDatabase { handle } => NetcomResponse::AuthGetDatabaseResponse {
            //     handle: *handle,
            //     records: self.records(),
            // },
            NetcomRequest::AuthAuthorizeMs { handle, issi } => NetcomResponse::AuthAuthorizeMs {
                handle: *handle,
                is_authorized: self.is_authorized(*issi) || (self.allow_unknown && !self.is_disabled(*issi)),
                auth_data: self.auth_data(*issi),
            },
            NetcomRequest::AuthVerifyMsResponse {
                handle,
                issi,
                rs,
                rand1,
                res1,
                rand2,
            } => {
                let (ms_authenticated, res2, dck) = self.verify_auth(*issi, *rs, *rand1, *res1, *rand2);
                NetcomResponse::AuthVerifyMsResponse {
                    handle: *handle,
                    ms_authenticated,
                    res2,
                    dck,
                }
            }
            NetcomRequest::GetGroupStore { handle } => NetcomResponse::GroupStore {
                handle: *handle,
                groups: self.groups.clone(),
            },
            NetcomRequest::GetCcks { handle } => NetcomResponse::Ccks {
                handle: *handle,
                ccks: self.ccks.clone(),
            },
            NetcomRequest::GetSubscribers { handle } => NetcomResponse::Subscribers {
                handle: *handle,
                subscribers: self.subscribers(),
            },
            NetcomRequest::CustomRequest { .. } if !self.custom.is_empty() => self.custom.answer(query).expect("a custom request"),
            other => NetcomResponse::Error {
                handle: other.get_handle(),
                error: NetErrorType::InvalidCommand(format!("{:?} is not supported by this node", other.get_type())),
            },
        }
    }
}

/// What the subscriber service answers on the connections base stations make to it, with the
/// given custom handlers.
pub fn server_profile(custom: &CustomHandlers) -> NodeProfile {
    let mut profile = NodeProfile {
        node_type: NodeType::SubscriberService,
        supported_requests: vec![
            NetcomRequestType::GetCapabilities,
            NetcomRequestType::AuthAuthorizeMs,
            NetcomRequestType::AuthVerifyMsResponse,
            NetcomRequestType::GetGroupStore,
            NetcomRequestType::GetCcks,
            NetcomRequestType::GetSubscribers,
        ],
        supported_telemetry: Vec::new(),
    };
    if !custom.is_empty() {
        profile.supported_requests.push(NetcomRequestType::CustomRequest);
    }
    profile
}

#[cfg(test)]
mod tests {
    use super::*;
    use tetra_core::ssiset::SsiSet;
    use tetra_netcom::protocols::netcom::convert::ToWire;

    fn register(enabled: &[u32], disabled: &[u32]) -> Register {
        let record = |ssi: u32, enabled: bool| SubscriberRecord {
            ssi,
            tei: None,
            enabled,
            key_k: None,
            groups: SsiSet::all(),
        };
        let records = enabled
            .iter()
            .map(|&ssi| record(ssi, true))
            .chain(disabled.iter().map(|&ssi| record(ssi, false)))
            .collect();
        Register::new(Database { records }, Vec::new(), Vec::new(), false, false)
    }

    fn grant(authorizations: Vec<NetcomAuthorization>) -> HashSet<NetcomAuthorization> {
        authorizations.into_iter().collect()
    }

    fn all_authorizations() -> Vec<NetcomAuthorization> {
        vec![
            NetcomAuthorization::MsAuthQuery,
            NetcomAuthorization::GroupStoreQuery,
            NetcomAuthorization::CckQuery,
            NetcomAuthorization::SubscriberStoreQuery,
        ]
    }

    #[test]
    fn test_subscribers_leave_out_disabled_and_secrets() {
        let mut reg = register(&[30, 10], &[20]);
        let record = reg.records.get_mut(&10).unwrap();
        record.tei = Some(0x1234);
        record.key_k = Some([1; 16]);
        record.groups = SsiSet::from_ranges([(100, 199), (500, 500)]);
        let granted = grant(all_authorizations());

        let NetcomResponse::Subscribers { handle, subscribers } = reg.answer(&NetcomRequest::GetSubscribers { handle: 5 }, &granted) else {
            panic!("expected subscribers");
        };
        assert_eq!(handle, 5);
        assert_eq!(
            subscribers,
            vec![
                WireSubscriberRecord {
                    issi: 10,
                    groups: vec![(100, 199), (500, 500)]
                },
                WireSubscriberRecord {
                    issi: 30,
                    groups: vec![(0, tetra_core::ssiset::MAX_SSI)]
                },
            ]
        );
        assert_eq!(subscribers[0].group_set().unwrap(), SsiSet::from_ranges([(100, 199), (500, 500)]));
    }

    #[test]
    fn test_subscribers_require_authorization() {
        let reg = Register::new(Database::default(), groups(), ccks(), false, false);
        let granted = grant(vec![NetcomAuthorization::GroupStoreQuery]);
        assert!(matches!(
            reg.answer(&NetcomRequest::GetSubscribers { handle: 5 }, &granted),
            NetcomResponse::Error {
                handle: 5,
                error: NetErrorType::Unauthorized
            }
        ));
    }

    fn ccks() -> Vec<CckRecord> {
        vec![CckRecord {
            cck_id: 1237,
            key: [7; 10],
            valid_from: None,
        }]
    }

    #[test]
    fn test_ccks_are_returned_only_when_authorized() {
        let reg = Register::new(Database::default(), groups(), ccks(), false, false);
        let granted = grant(all_authorizations());
        let NetcomResponse::Ccks { handle, ccks: answer } = reg.answer(&NetcomRequest::GetCcks { handle: 5 }, &granted) else {
            panic!("expected CCKs");
        };
        assert_eq!(handle, 5);
        assert_eq!(answer, ccks());

        let reg = Register::new(Database::default(), groups(), ccks(), false, false);
        let granted = grant(vec![NetcomAuthorization::GroupStoreQuery]);
        assert!(matches!(
            reg.answer(&NetcomRequest::GetCcks { handle: 5 }, &granted),
            NetcomResponse::Error {
                handle: 5,
                error: NetErrorType::Unauthorized
            }
        ));
    }

    fn groups() -> Vec<GroupRecord> {
        vec![
            GroupRecord {
                gssi: 870000,
                label: "Ops".into(),
                aie_alg: Some(tetra_core::AieAlg::Tea2.to_wire()),
            },
            GroupRecord {
                gssi: 870001,
                label: "Clear".into(),
                aie_alg: None,
            },
        ]
    }

    #[test]
    fn test_group_store_is_returned() {
        let reg = Register::new(Database::default(), groups(), ccks(), false, false);
        let granted = grant(all_authorizations());
        let NetcomResponse::GroupStore { handle, groups: answer } = reg.answer(&NetcomRequest::GetGroupStore { handle: 5 }, &granted)
        else {
            panic!("expected group store");
        };
        assert_eq!(handle, 5);
        assert_eq!(answer, groups());
    }

    #[test]
    fn test_queries_require_granted_authorization() {
        let reg = Register::new(Database::default(), groups(), ccks(), false, false);
        let granted = grant(vec![NetcomAuthorization::MsAuthQuery]);
        assert!(matches!(
            reg.answer(&NetcomRequest::GetGroupStore { handle: 5 }, &granted),
            NetcomResponse::Error {
                handle: 5,
                error: NetErrorType::Unauthorized
            }
        ));
        assert!(matches!(
            reg.answer(&NetcomRequest::AuthAuthorizeMs { handle: 6, issi: 1 }, &granted),
            NetcomResponse::AuthAuthorizeMs { handle: 6, .. }
        ));
        assert!(matches!(
            reg.answer(&NetcomRequest::GetCapabilities { handle: 7 }, &granted),
            NetcomResponse::Capabilities { handle: 7, capabilities }
                if capabilities.node_type == NodeType::SubscriberService
                    && capabilities.allowed_requests
                        == vec![
                            NetcomRequestType::GetCapabilities,
                            NetcomRequestType::AuthAuthorizeMs,
                            NetcomRequestType::AuthVerifyMsResponse
                        ]
        ));

        let reg = Register::new(Database::default(), groups(), ccks(), false, false);
        let granted = grant(vec![NetcomAuthorization::GroupStoreQuery]);
        assert!(matches!(
            reg.answer(&NetcomRequest::AuthAuthorizeMs { handle: 6, issi: 1 }, &granted),
            NetcomResponse::Error {
                handle: 6,
                error: NetErrorType::Unauthorized
            }
        ));
    }

    #[test]
    fn test_authorized_disabled_and_unknown() {
        let reg = register(&[1, 2], &[3]);
        assert!(reg.is_authorized(1));
        assert!(reg.is_authorized(2));
        assert!(!reg.is_authorized(3), "disabled");
        assert!(!reg.is_authorized(99), "unknown denied by default");
    }

    #[test]
    fn test_empty_register_denies_everything() {
        let reg = register(&[], &[]);
        assert!(!reg.is_authorized(1));
        assert!(reg.records().is_empty());
    }

    #[test]
    fn test_records_are_sorted_and_flagged() {
        let reg = register(&[30, 10], &[20]);
        assert_eq!(
            reg.records(),
            vec![
                AuthRecord {
                    issi: 10,
                    authorized: true
                },
                AuthRecord {
                    issi: 20,
                    authorized: false
                },
                AuthRecord {
                    issi: 30,
                    authorized: true
                },
            ]
        );
    }

    #[test]
    fn test_key_k_is_sent_only_to_authorized_subscribers() {
        let mut reg = register(&[1, 2], &[3]);
        for ssi in [1, 3] {
            reg.records.get_mut(&ssi).unwrap().key_k = Some([ssi as u8; 16]);
        }
        assert_eq!(reg.auth_data(2), None, "no key provisioned");
        assert_eq!(reg.auth_data(3), None, "disabled");
        assert_eq!(reg.auth_data(99), None, "unknown");
    }

    #[test]
    fn test_unsupported_query_is_answered_with_an_error() {
        let mut authorizations = all_authorizations();
        authorizations.push(NetcomAuthorization::Telemetry);
        let reg = Register::new(Database::default(), Vec::new(), Vec::new(), false, false);
        let granted = grant(authorizations);
        assert!(matches!(
            reg.answer(&NetcomRequest::GetCallStates { handle: 7 }, &granted),
            NetcomResponse::Error {
                handle: 7,
                error: NetErrorType::InvalidCommand(_)
            }
        ));
    }

    #[test]
    fn test_custom_requests_need_a_handler_and_the_authorization() {
        let custom = |handle| NetcomRequest::CustomRequest {
            handle,
            kind: "test.echo/1".into(),
            raw_data: "hi".into(),
        };
        let granted = grant(vec![NetcomAuthorization::CustomRequest]);
        let refused = |reg: &Register, granted, handle| match reg.answer(&custom(handle), granted) {
            NetcomResponse::Error { error, .. } => Some(error),
            _ => None,
        };

        let plain = Register::new(Database::default(), Vec::new(), Vec::new(), false, false);
        assert!(matches!(refused(&plain, &granted, 1), Some(NetErrorType::InvalidCommand(_))));

        let mut handlers = CustomHandlers::new();
        handlers.register_raw("test.echo/1", |raw_data| Ok(raw_data.to_uppercase()));
        let reg = Register::new(Database::default(), Vec::new(), Vec::new(), false, false).with_custom_handlers(handlers);
        assert_eq!(refused(&reg, &grant(all_authorizations()), 2), Some(NetErrorType::Unauthorized));
        assert_eq!(reg.answer(&custom(3), &granted).as_custom(), Some(("test.echo/1", "HI")));
        let NetcomResponse::Capabilities { capabilities, .. } = reg.answer(&NetcomRequest::GetCapabilities { handle: 4 }, &granted) else {
            panic!("expected capabilities");
        };
        assert!(capabilities.allowed_requests.contains(&NetcomRequestType::CustomRequest));
    }
}
