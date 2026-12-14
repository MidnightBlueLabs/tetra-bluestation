//! Answers the requests of the peers: authentication as the authentication centre (AuC), and
//! the subscriber provisioning and CCKs from [`Provisioning`].

use std::collections::HashSet;
use std::sync::Arc;

use tetra_crypto::components::auth;
use tetra_crypto::random;
use tetra_netcom::client::runtime::RequestHandler;
use tetra_netcom::common::error::NetErrorType;
use tetra_netcom::protocols::netcom::NetcomAuthorization;
use tetra_netcom::protocols::netcom::custom::CustomHandlers;
use tetra_netcom::protocols::netcom::node::{NodeProfile, NodeType};
use tetra_netcom::protocols::netcom::request::{NetcomRequest, NetcomRequestType};
use tetra_netcom::protocols::netcom::response::NetcomResponse;
use tetra_netcom::protocols::netcom::subscriber_service::AuthData;
use tetra_netcom::protocols::netcom::telemetry::TelemetryEventType;

use crate::provisioning::Provisioning;

/// Requests about the provisioning, which the service also answers on its own netcom
/// endpoints, such as a control service
const PROVISIONING_REQUESTS: [NetcomRequestType; 4] = [
    NetcomRequestType::GetSubscriberProvisioning,
    NetcomRequestType::EditSubscriberProvisioning,
    NetcomRequestType::ListCcks,
    NetcomRequestType::GenerateCck,
];

pub struct Register {
    provisioning: Arc<Provisioning>,
    never_send_keys: bool,
    custom: CustomHandlers,
}

impl Register {
    pub fn new(provisioning: Arc<Provisioning>, never_send_keys: bool) -> Self {
        Self {
            provisioning,
            never_send_keys,
            custom: CustomHandlers::new(),
        }
    }

    /// Answer custom requests with `custom`, and offer them to peers authorized for them.
    pub fn with_custom_handlers(mut self, custom: CustomHandlers) -> Self {
        self.custom = custom;
        self
    }

    pub fn provisioning(&self) -> &Arc<Provisioning> {
        &self.provisioning
    }

    /// Only handed out for subscribers that may register and have a key K.
    pub fn auth_data(&self, ssi: u32) -> Option<AuthData> {
        let k = self.provisioning.key(ssi)?;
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
        // The subscriber may register and has a key K
        let Some(k) = self.provisioning.key(ssi) else {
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

    /// Answer `query` from a peer granted `authorizations`. Telemetry subscriptions are
    /// session state, answered by the connection handler.
    pub fn answer(&self, query: &NetcomRequest, authorizations: &HashSet<NetcomAuthorization>) -> NetcomResponse {
        if let Some(required) = query.authorization()
            && !authorizations.contains(&required)
        {
            return NetcomResponse::Error {
                handle: query.get_handle(),
                error: NetErrorType::Unauthorized,
            };
        }

        let handle = query.get_handle();
        match query {
            NetcomRequest::GetCapabilities { .. } => NetcomResponse::Capabilities {
                handle,
                capabilities: server_profile(&self.custom).capabilities_for(authorizations),
            },
            NetcomRequest::AuthAuthorizeMs { issi, .. } => NetcomResponse::AuthAuthorizeMs {
                handle,
                is_authorized: self.provisioning.may_register(*issi),
                auth_data: self.auth_data(*issi),
            },
            NetcomRequest::AuthVerifyMsResponse {
                issi,
                rs,
                rand1,
                res1,
                rand2,
                ..
            } => {
                let (ms_authenticated, res2, dck) = self.verify_auth(*issi, *rs, *rand1, *res1, *rand2);
                NetcomResponse::AuthVerifyMsResponse {
                    handle,
                    ms_authenticated,
                    res2,
                    dck,
                }
            }
            NetcomRequest::GetSubscriberProvisioning { known, .. } => NetcomResponse::SubscriberProvisioning {
                handle,
                snapshot: self.provisioning.snapshot(*known, authorizations),
                aie_algs: self.provisioning.aie_algs(),
            },
            NetcomRequest::EditSubscriberProvisioning { edit, .. } => match self.provisioning.edit(edit.clone()) {
                Ok(version) => NetcomResponse::SubscriberProvisioningEdited { handle, version },
                Err(error) => NetcomResponse::Error { handle, error },
            },
            NetcomRequest::GetCcks { .. } => NetcomResponse::Ccks {
                handle,
                ccks: self.provisioning.ccks(),
            },
            NetcomRequest::ListCcks { .. } => NetcomResponse::CckList {
                handle,
                ccks: self.provisioning.cck_list(),
            },
            NetcomRequest::GenerateCck { .. } => match self.provisioning.generate_cck() {
                Ok(ccks) => NetcomResponse::CckList { handle, ccks },
                Err(error) => NetcomResponse::Error { handle, error },
            },
            NetcomRequest::CustomRequest { .. } if !self.custom.is_empty() => self.custom.answer(query).expect("a custom request"),
            other => NetcomResponse::Error {
                handle,
                error: NetErrorType::InvalidCommand(format!("{:?} is not supported by this node", other.get_type())),
            },
        }
    }
}

/// Answers the provisioning requests on the service's own netcom endpoints
pub struct NetcomRequests(pub Arc<Register>);

impl RequestHandler for NetcomRequests {
    fn supported_requests(&self) -> Vec<NetcomRequestType> {
        PROVISIONING_REQUESTS.to_vec()
    }

    fn supported_telemetry(&self) -> Vec<TelemetryEventType> {
        vec![TelemetryEventType::SubscriberProvisioning]
    }

    fn answer(&self, request: &NetcomRequest, authorizations: &HashSet<NetcomAuthorization>) -> Option<NetcomResponse> {
        PROVISIONING_REQUESTS
            .contains(&request.get_type())
            .then(|| self.0.answer(request, authorizations))
    }
}

/// What the subscriber service answers on the connections base stations make to it, with the
/// given custom handlers.
pub fn server_profile(custom: &CustomHandlers) -> NodeProfile {
    let mut profile = NodeProfile {
        node_type: NodeType::SubscriberService,
        supported_requests: vec![
            NetcomRequestType::GetCapabilities,
            NetcomRequestType::TelemetrySubscribe,
            NetcomRequestType::TelemetryUnsubscribe,
            NetcomRequestType::TelemetryUnsubscribeAll,
            NetcomRequestType::AuthAuthorizeMs,
            NetcomRequestType::AuthVerifyMsResponse,
            NetcomRequestType::GetCcks,
        ],
        supported_telemetry: vec![TelemetryEventType::SubscriberProvisioning],
    };
    profile.supported_requests.extend(PROVISIONING_REQUESTS);
    if !custom.is_empty() {
        profile.supported_requests.push(NetcomRequestType::CustomRequest);
    }
    profile
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::config::Bootstrap;
    use crate::db::tests::TempDb;
    use tetra_core::ssiset::SsiSet;
    use tetra_netcom::protocols::netcom::subscriber_provisioning::SubscriberProvisioningEdit;

    /// A register on a fresh database, with the database's temporary directory
    pub(crate) fn register_with(bootstrap: Bootstrap) -> (Register, TempDb) {
        register_with_algs(bootstrap, &[])
    }

    /// As [`register_with`], with talkgroups allowed to require `aie_algs`
    pub(crate) fn register_with_algs(bootstrap: Bootstrap, aie_algs: &[tetra_core::AieAlg]) -> (Register, TempDb) {
        let tmp = TempDb::new();
        let provisioning = Provisioning::open(tmp.path(), &bootstrap, aie_algs).unwrap();
        (Register::new(Arc::new(provisioning), false), tmp)
    }

    fn grant(authorizations: &[NetcomAuthorization]) -> HashSet<NetcomAuthorization> {
        authorizations.iter().copied().collect()
    }

    fn all() -> HashSet<NetcomAuthorization> {
        grant(&[
            NetcomAuthorization::MsAuthQuery,
            NetcomAuthorization::SubscriberProvisioningQuery,
            NetcomAuthorization::SubscriberProvisioningManage,
            NetcomAuthorization::CckQuery,
        ])
    }

    fn edit(reg: &Register, edit: SubscriberProvisioningEdit) -> NetcomResponse {
        reg.answer(&NetcomRequest::EditSubscriberProvisioning { handle: 1, edit }, &all())
    }

    fn put_ms(issi: u32, enabled: bool) -> SubscriberProvisioningEdit {
        SubscriberProvisioningEdit::PutMs {
            issi,
            label: None,
            tei: Some(0xABC),
            enabled,
            profiles: vec![1],
            aie_alg: None,
            key: None,
        }
    }

    fn authorized(reg: &Register, issi: u32) -> bool {
        match reg.answer(&NetcomRequest::AuthAuthorizeMs { handle: 1, issi }, &all()) {
            NetcomResponse::AuthAuthorizeMs { is_authorized, .. } => is_authorized,
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn test_admission_follows_the_provisioning() {
        let (reg, _tmp) = register_with(Bootstrap::default());
        let profile = SubscriberProvisioningEdit::PutMsProfile {
            id: None,
            label: "All".into(),
            groups: vec![(0, tetra_core::ssiset::MAX_SSI)],
        };
        assert!(matches!(edit(&reg, profile), NetcomResponse::SubscriberProvisioningEdited { .. }));
        edit(&reg, put_ms(1, true));
        edit(&reg, put_ms(2, false));
        assert!(authorized(&reg, 1));
        assert!(!authorized(&reg, 2), "disabled");
        assert!(!authorized(&reg, 3), "unknown, refused");

        let (open, _tmp) = register_with(Bootstrap {
            unknown_ms_groups: Some(SsiSet::all()),
            default_tg_profile: None,
        });
        assert!(authorized(&open, 3), "unknown, admitted by the bootstrap policy");
    }

    #[test]
    fn test_key_is_write_only_and_only_used_for_admitted_mses() {
        let (reg, _tmp) = register_with(Bootstrap {
            unknown_ms_groups: Some(SsiSet::all()),
            default_tg_profile: None,
        });
        assert!(matches!(
            edit(
                &reg,
                SubscriberProvisioningEdit::SetMsKey {
                    issi: 1,
                    key: Some([1; 16])
                }
            ),
            NetcomResponse::Error {
                error: NetErrorType::InvalidArgument(_),
                ..
            }
        ));
        // Added with its key in one edit
        let with_key = SubscriberProvisioningEdit::PutMs {
            issi: 1,
            label: None,
            tei: Some(0xABC),
            enabled: true,
            profiles: vec![1],
            aie_alg: None,
            key: Some([1; 16]),
        };
        let before = reg.provisioning.version().revision;
        edit(&reg, with_key);
        assert_eq!(reg.provisioning.version().revision, before + 1);
        assert!(reg.auth_data(1).is_some());
        let snapshot = reg.provisioning.snapshot(None, &all()).unwrap();
        assert!(snapshot.mses[0].has_key);

        // Editing the MS keeps its key; disabling it stops its use
        edit(&reg, put_ms(1, false));
        assert!(reg.provisioning.snapshot(None, &all()).unwrap().mses[0].has_key);
        assert!(reg.auth_data(1).is_none());
        edit(&reg, put_ms(1, true));
        edit(&reg, SubscriberProvisioningEdit::SetMsKey { issi: 1, key: None });
        assert!(reg.auth_data(1).is_none());
        assert!(!reg.provisioning.snapshot(None, &all()).unwrap().mses[0].has_key);
    }

    #[test]
    fn test_snapshot_hides_teis_without_manage_and_is_left_out_when_known() {
        let (reg, _tmp) = register_with(Bootstrap {
            unknown_ms_groups: Some(SsiSet::all()),
            default_tg_profile: None,
        });
        edit(&reg, put_ms(1, true));
        let query = grant(&[NetcomAuthorization::SubscriberProvisioningQuery]);
        let get = |known| NetcomRequest::GetSubscriberProvisioning { handle: 2, known };
        let NetcomResponse::SubscriberProvisioning {
            snapshot: Some(snapshot), ..
        } = reg.answer(&get(None), &query)
        else {
            panic!("expected a snapshot");
        };
        assert_eq!(snapshot.mses[0].tei, None);
        assert_eq!(reg.provisioning.snapshot(None, &all()).unwrap().mses[0].tei, Some(0xABC));
        assert!(matches!(
            reg.answer(&get(Some(snapshot.version)), &query),
            NetcomResponse::SubscriberProvisioning { snapshot: None, .. }
        ));
        assert!(matches!(
            reg.answer(
                &NetcomRequest::EditSubscriberProvisioning {
                    handle: 3,
                    edit: put_ms(2, true)
                },
                &query
            ),
            NetcomResponse::Error {
                error: NetErrorType::Unauthorized,
                ..
            }
        ));
    }

    #[test]
    fn test_ccks_and_generation() {
        let (reg, _tmp) = register_with(Bootstrap::default());
        let NetcomResponse::Ccks { ccks, .. } = reg.answer(&NetcomRequest::GetCcks { handle: 1 }, &all()) else {
            panic!("expected CCKs");
        };
        assert_eq!(ccks.len(), 1, "one CCK generated with the database");
        let NetcomResponse::CckList { ccks: list, .. } = reg.answer(&NetcomRequest::GenerateCck { handle: 2 }, &all()) else {
            panic!("expected the CCK list");
        };
        assert_eq!(list.len(), 2);
        assert_eq!(list[1].cck_id, ccks[0].cck_id.wrapping_add(1));
        assert!(matches!(
            reg.answer(
                &NetcomRequest::GetCcks { handle: 3 },
                &grant(&[NetcomAuthorization::SubscriberProvisioningManage])
            ),
            NetcomResponse::Error {
                error: NetErrorType::Unauthorized,
                ..
            }
        ));
    }

    #[test]
    fn test_capabilities_and_unsupported_requests() {
        let (reg, _tmp) = register_with(Bootstrap::default());
        let granted = grant(&[NetcomAuthorization::MsAuthQuery, NetcomAuthorization::SubscriberProvisioningQuery]);
        let NetcomResponse::Capabilities { capabilities, .. } = reg.answer(&NetcomRequest::GetCapabilities { handle: 7 }, &granted) else {
            panic!("expected capabilities");
        };
        assert_eq!(capabilities.node_type, NodeType::SubscriberService);
        assert!(
            capabilities
                .allowed_requests
                .contains(&NetcomRequestType::GetSubscriberProvisioning)
        );
        assert!(
            !capabilities
                .allowed_requests
                .contains(&NetcomRequestType::EditSubscriberProvisioning)
        );
        assert!(!capabilities.allowed_requests.contains(&NetcomRequestType::GetCcks));
        assert_eq!(capabilities.allowed_telemetry, vec![TelemetryEventType::SubscriberProvisioning]);
        assert!(matches!(
            reg.answer(
                &NetcomRequest::GetCallStates { handle: 8 },
                &grant(&[NetcomAuthorization::Telemetry])
            ),
            NetcomResponse::Error {
                error: NetErrorType::InvalidCommand(_),
                ..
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
        let granted = grant(&[NetcomAuthorization::CustomRequest]);
        let refused = |reg: &Register, granted, handle| match reg.answer(&custom(handle), granted) {
            NetcomResponse::Error { error, .. } => Some(error),
            _ => None,
        };

        let (plain, _tmp) = register_with(Bootstrap::default());
        assert!(matches!(refused(&plain, &granted, 1), Some(NetErrorType::InvalidCommand(_))));

        let mut handlers = CustomHandlers::new();
        handlers.register_raw("test.echo/1", |raw_data| Ok(raw_data.to_uppercase()));
        let reg = Register::new(plain.provisioning.clone(), false).with_custom_handlers(handlers);
        assert_eq!(refused(&reg, &all(), 2), Some(NetErrorType::Unauthorized));
        assert_eq!(reg.answer(&custom(3), &granted).as_custom(), Some(("test.echo/1", "HI")));
        let NetcomResponse::Capabilities { capabilities, .. } = reg.answer(&NetcomRequest::GetCapabilities { handle: 4 }, &granted) else {
            panic!("expected capabilities");
        };
        assert!(capabilities.allowed_requests.contains(&NetcomRequestType::CustomRequest));
    }

    #[test]
    fn test_encryption_needs_an_enabled_algorithm() {
        use tetra_netcom::protocols::netcom::subscriber_provisioning::{DefaultTgProfile, TgEncryption, TgProfile};
        use tetra_netcom::protocols::netcom::tetra::AieAlg as WireAieAlg;
        let tg = |alg: Option<WireAieAlg>, etee| {
            SubscriberProvisioningEdit::PutTgProfile(TgProfile {
                gssi: 91,
                label: "Ops".into(),
                encryption: alg.map(|alg| TgEncryption { alg, gck_n: None }),
                etee,
                enabled: true,
            })
        };
        let default = |alg: Option<WireAieAlg>, etee| SubscriberProvisioningEdit::SetDefaultTgProfile {
            profile: Some(DefaultTgProfile {
                label: "Default".into(),
                encryption: alg.map(|alg| TgEncryption { alg, gck_n: None }),
                etee,
            }),
        };
        let ms = |aie_alg: Option<WireAieAlg>| SubscriberProvisioningEdit::PutMs {
            issi: 1,
            label: None,
            tei: None,
            enabled: true,
            profiles: vec![1],
            aie_alg,
            key: None,
        };
        let accepted = |reg: &Register, e| matches!(edit(reg, e), NetcomResponse::SubscriberProvisioningEdited { .. });
        let with_ms_profile = |reg: &Register| {
            let profile = SubscriberProvisioningEdit::PutMsProfile {
                id: None,
                label: "All".into(),
                groups: vec![(0, tetra_core::ssiset::MAX_SSI)],
            };
            assert!(accepted(reg, profile));
        };

        let (disabled, _tmp) = register_with(Bootstrap::default());
        let NetcomResponse::SubscriberProvisioning { aie_algs, .. } =
            disabled.answer(&NetcomRequest::GetSubscriberProvisioning { handle: 1, known: None }, &all())
        else {
            panic!("expected the provisioning");
        };
        assert!(aie_algs.is_empty());
        with_ms_profile(&disabled);
        assert!(accepted(&disabled, tg(None, false)));
        assert!(accepted(&disabled, default(None, false)));
        assert!(accepted(&disabled, ms(None)));
        for refused in [
            tg(Some(WireAieAlg::Tea1), false),
            tg(None, true),
            default(Some(WireAieAlg::Tea1), false),
            default(None, true),
            ms(Some(WireAieAlg::Tea1)),
        ] {
            assert!(!accepted(&disabled, refused), "encryption disabled");
        }

        let (enabled, _tmp) = register_with_algs(Bootstrap::default(), &[tetra_core::AieAlg::Tea1]);
        assert!(accepted(&enabled, tg(Some(WireAieAlg::Tea1), true)));
        assert!(accepted(&enabled, default(None, true)));
        assert!(!accepted(&enabled, tg(Some(WireAieAlg::Tea2), false)), "TEA2 not enabled");
        with_ms_profile(&enabled);
        assert!(accepted(&enabled, ms(Some(WireAieAlg::Tea1))));
        assert!(!accepted(&enabled, ms(Some(WireAieAlg::Tea2))), "TEA2 not enabled");
        let stored = enabled.provisioning.snapshot(None, &all()).unwrap().mses[0].aie_alg;
        assert_eq!(stored, Some(WireAieAlg::Tea1));
    }
}
