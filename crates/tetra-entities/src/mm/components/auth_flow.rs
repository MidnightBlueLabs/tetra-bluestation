//! Registration and authentication of an MS (ETSI EN 300 392-2 clause 16.4,
//! ETSI TS 100 392-7 clause 4).
//!
//! The base station holds no authentication keys. It asks the authentication
//! centre (AuC) about each registering ISSI, which answers with one of:
//!
//! - accept without authentication;
//! - KS, KS' and RS: the BS challenges the MS itself;
//! - Secure (RS, RAND1): the BS relays the challenge and has the AuC verify
//!   the MS's answer in a second query, so no key material leaves the AuC.
//!
//! Every registering ISSI gets an `AuthFlow` holding the state below. Once
//! accepted the subscriber is added to the shared subscriber store and the flow
//! is dropped. Failed flows are also dropped immediately; late PDUs and AuC
//! answers are ignored because no matching flow remains.
//!
//! ```text
//! INIT (U-LOCATION UPDATE DEMAND; abandons any flow already running for the ISSI)
//! - reject an embedded MS authentication challenge, then continue registration
//! -> REJECT with preferred ciphering parameters if the requested cipher is unsupported
//! -> WAIT_FOR_LOCATION_ACCEPT_ACK if no AuC configured
//! -> WAIT_FOR_AUC: AuthAuthorizeSsi query sent
//!
//! WAIT_FOR_AUC
//! -> WAIT_FOR_LOCATION_ACCEPT_ACK if AuC sent direct accept
//! -> AUC_REJECTED if AuC refused the ISSI
//! -> AUC_FAILURE if AuC answered with an error
//! -> AUC_TIMEOUT if AuC did not respond within T351
//!    (for unavailable or timeout: WAIT_FOR_LOCATION_ACCEPT_ACK instead for a class 1
//!    registration of an MS the subscriber provisioning admits and that has no key)
//! -> WAIT_FOR_U_AUTH_RESPONSE (AUTH_PHASE1) if AuC sent KS/KS'/RS or Secure
//!    - send D-AUTHENTICATION DEMAND (RAND1, RS), start T354
//!
//! WAIT_FOR_U_AUTH_RESPONSE
//! -> MS_REJECTED_AUTH on U-AUTHENTICATION REJECT
//! -> MS_TIMEOUT if T354 expires
//! -> (local challenge) MS_FAILED_AUTH if RES1 incorrect
//!    - send D-AUTHENTICATION RESULT (R1 = false)
//! -> (local challenge) WAIT_FOR_RESULT_ACK if RES1 correct and MS did not send RAND2
//!    - send D-AUTHENTICATION RESULT (R1 = true)
//! -> (local challenge) WAIT_FOR_MS_ACCEPT if RES1 correct and MS sent RAND2
//!    - send D-AUTHENTICATION RESULT (R1 = true, RES2), restart T354
//! -> (secure challenge) WAIT_FOR_AUC_SEC2
//!    - send AuthVerifyMsResponse (ISSI, RS, RAND1, RES1, RAND2) to the AuC
//!
//! WAIT_FOR_AUC_SEC2
//! -> MS_FAILED_AUTH if AuC states RES1 incorrect
//!    - send D-AUTHENTICATION RESULT (R1 = false)
//! -> WAIT_FOR_RESULT_ACK / WAIT_FOR_MS_ACCEPT as for a local challenge, using AuC's RES2 and DCK
//! -> AUC_FAILURE if AuC answered with an error or incomplete data
//! -> AUC_TIMEOUT if AuC fails to respond before T354 expires
//!
//! WAIT_FOR_MS_ACCEPT
//! -> WAIT_FOR_LOCATION_ACCEPT_ACK on U-AUTHENTICATION RESULT (R2 = true), if D-AUTHENTICATION RESULT
//!    was acknowledged. The accept carries our acknowledgement of the U-AUTHENTICATION RESULT.
//! -> WAIT_FOR_RESULT_ACK otherwise
//! -> MS_REJECTED_AUTH on U-AUTHENTICATION RESULT (R2 = false)
//! -> MS_TIMEOUT if T354 expires
//!
//! WAIT_FOR_RESULT_ACK
//! -> WAIT_FOR_LOCATION_ACCEPT_ACK once layer 2 acknowledges D-AUTHENTICATION RESULT
//!    - switch an existing AIE context to the new DCK (TS 100 392-7 clause 4.5.5.1)
//! -> MS_TIMEOUT if T354 expires
//!
//! WAIT_FOR_LOCATION_ACCEPT_ACK
//! - hand D-LOCATION UPDATE ACCEPT and its transmit reporter to MM; the CCK is sealed with the new DCK
//! - once transmitted, switch an existing AIE context to the new DCK
//! -> ACCEPT once layer 2 acknowledges D-LOCATION UPDATE ACCEPT
//! -> LOCATION_ACCEPT_TIMEOUT if delivery times out
//!
//! ACCEPT (final, flow dropped)
//! - register MS into the subscriber store, with negotiated cipher and DCK if authenticated
//! - notify MM to apply registration details and announce registration
//!
//! AUC_REJECTED, AUC_FAILURE, AUC_TIMEOUT, MS_TIMEOUT, MS_FAILED_AUTH, MS_REJECTED_AUTH, LOCATION_ACCEPT_TIMEOUT
//! (final, flow dropped)
//! - hand D-LOCATION UPDATE REJECT to MM
//! - only AUC_REJECTED ends an existing registration; otherwise the registration and keys from before
//!   the attempt remain (TS 100 392-7 clause 4.4.2.0)
//! ```

use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tetra_config::bluestation_bs::StackState;
use tetra_core::{BitBuffer, SecurityClass, unimplemented_log};
use tetra_crypto::components::aie::{self, AieAlg, keys::Dck};
use tetra_crypto::components::auth;
use tetra_crypto::components::auth::TIMER_T354_SECONDS;
use tetra_crypto::components::auth::keys::{Ks, Ksp};
use tetra_crypto::enums::authentication_reject_reason::AuthenticationRejectReason;
use tetra_crypto::enums::authentication_subtype::AuthenticationSubtype;
use tetra_crypto::pdus::{
    DAuthenticationDemand, DAuthenticationReject, DAuthenticationResult, UAuthenticationDemand, UAuthenticationReject,
    UAuthenticationResponse, UAuthenticationResult,
};
use tetra_crypto::random;
use tetra_netcom::common::error::NetErrorType;
use tetra_netcom::protocols::netcom::{request::NetcomRequest, response::NetcomResponse, subscriber_service::AuthData};
use tetra_pdus::mm::enums::reject_cause::RejectCause;
use tetra_pdus::mm::fields::ciphering_parameters::CipheringParameters;
use tetra_pdus::mm::pdus::d_location_update_accept::DLocationUpdateAccept;
use tetra_pdus::mm::pdus::d_location_update_reject::DLocationUpdateReject;
use tetra_pdus::mm::pdus::u_location_update_demand::ULocationUpdateDemand;
use tetra_saps::TxReporter;

use crate::mm::components::queries::{MmQueries, QueryOwner};

/// The MS gives up on a registration answer after T351 (EN 300 392-2
/// clause 16.11.1.1), so waiting longer than that for the AuC is pointless.
const AUC_RESPONSE_TIME: Duration = Duration::from_secs(10);

/// Authentication protocol timer (TS 100 392-7 annex C.1).
const T354: Duration = Duration::from_secs(TIMER_T354_SECONDS as u64);

/// Maximum wait for delivery of D-LOCATION UPDATE ACCEPT, including LLC retries.
const LOCATION_ACCEPT_ACK_TIMEOUT: Duration = Duration::from_secs(10);

/// Bound on concurrently pending flows.
const MAX_FLOWS: usize = 512;

/// D-AUTHENTICATION PDU to send to the MS.
#[derive(Debug)]
pub enum DAuthentication {
    Demand(DAuthenticationDemand),
    Reject(DAuthenticationReject),
    Result(DAuthenticationResult),
}

impl DAuthentication {
    pub fn to_bitbuf(&self, buf: &mut BitBuffer) -> Result<(), tetra_core::pdu_parse_error::PduParseErr> {
        match self {
            DAuthentication::Demand(pdu) => pdu.to_bitbuf(buf),
            DAuthentication::Reject(pdu) => pdu.to_bitbuf(buf),
            DAuthentication::Result(pdu) => pdu.to_bitbuf(buf),
        }
    }
}

impl fmt::Display for DAuthentication {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DAuthentication::Demand(pdu) => pdu.fmt(f),
            DAuthentication::Reject(pdu) => pdu.fmt(f),
            DAuthentication::Result(pdu) => pdu.fmt(f),
        }
    }
}

/// An accept to send while the existing air-interface encryption context stays active.
pub struct PendingRegistration {
    pub issi: u32,
    pub prim_handle: u32,
    pub demand: Arc<ULocationUpdateDemand>,
    pub pdu: DLocationUpdateAccept,
    /// Pending DCK, usable for sealing the CCK but not yet for air-interface encryption.
    pub dck: Option<Dck>,
    pub tx_reporter: TxReporter,
}

/// A registration whose accept has been acknowledged. The subscriber and its
/// negotiated encryption context are now in the store; MM applies registration details.
pub struct AcceptedRegistration {
    pub issi: u32,
    pub prim_handle: u32,
    pub demand: Arc<ULocationUpdateDemand>,
    pub newly_registered: bool,
    pub dck: Option<Dck>,
}

/// A registration that concluded with rejection. MM sends `pdu`.
pub struct RejectedRegistration {
    pub issi: u32,
    pub prim_handle: u32,
    pub pdu: DLocationUpdateReject,
    /// The AuC refused the ISSI, so a registration the ISSI still holds ends as well. After any
    /// other failure the registration and keys in place before the attempt remain
    /// (TS 100 392-7 clause 4.4.2.0).
    pub deregister: bool,
}

/// What MM has to do as the result of an event.
pub enum AuthFlowAction {
    SendDAuthentication {
        issi: u32,
        prim_handle: u32,
        pdu: DAuthentication,
        tx_reporter: Option<TxReporter>,
    },
    SendLocationAccept(Box<PendingRegistration>),
    Accept(Box<AcceptedRegistration>),
    Reject(RejectedRegistration),
}

/// How the BS challenges the MS.
enum Challenge {
    /// The BS holds KS/KS' and checks the MS itself.
    WithAuthKey { ks: Ks, ksp: Ksp, rand1: [u8; 10] },
    /// The AuC checks the MS; the BS only relays.
    Secure { rs: [u8; 10], rand1: [u8; 10] },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthFailure {
    AucRejected,
    AucFailure,
    AucTimeout,
    MsTimeout,
    LocationAcceptTimeout,
    MsFailedAuth,
    MsRejectedAuth,
}

impl AuthFailure {
    /// ETSI EN 300 392-2 table 16.81. Only an MS that failed to prove its
    /// identity gets a system rejection; AuC trouble is a cell rejection.
    fn reject_cause(self) -> RejectCause {
        match self {
            AuthFailure::AucRejected => RejectCause::ItsiAtsiUnknown,
            AuthFailure::LocationAcceptTimeout => RejectCause::NetworkFailure,
            AuthFailure::AucFailure | AuthFailure::AucTimeout => RejectCause::NetworkFailure,
            AuthFailure::MsTimeout | AuthFailure::MsFailedAuth | AuthFailure::MsRejectedAuth => RejectCause::AuthenticationFailure,
        }
    }
}

enum AuthFlowState {
    /// Being set up, or transitioning; never stored in the flow table.
    Init,
    WaitForAuc {
        auc_handle: u32,
        deadline: Instant,
    },
    /// AUTH_PHASE1: D-AUTHENTICATION DEMAND sent.
    WaitForUAuthResponse {
        challenge: Challenge,
        deadline: Instant,
    },
    WaitForAucSec2 {
        auc_handle: u32,
        /// The MS sent RAND2 and expects RES2.
        mutual: bool,
        deadline: Instant,
    },
    /// D-AUTHENTICATION RESULT with RES2 sent.
    WaitForMsAccept {
        dck: [u8; 10],
        receipt: TxReporter,
        deadline: Instant,
    },
    /// Authentication succeeded; wait for result delivery before sending the location accept.
    WaitForResultAck {
        dck: [u8; 10],
        receipt: TxReporter,
        deadline: Instant,
    },
    /// Wait for D-LOCATION UPDATE ACCEPT delivery. An MS without AIE context gets its DCK on acknowledgement.
    WaitForLocationAcceptAck {
        dck: Option<Dck>,
        receipt: TxReporter,
        deadline: Instant,
    },
}

impl AuthFlowState {
    fn name(&self) -> &'static str {
        match self {
            AuthFlowState::Init => "INIT",
            AuthFlowState::WaitForAuc { .. } => "WAIT_FOR_AUC",
            AuthFlowState::WaitForUAuthResponse { .. } => "WAIT_FOR_U_AUTH_RESPONSE",
            AuthFlowState::WaitForAucSec2 { .. } => "WAIT_FOR_AUC_SEC2",
            AuthFlowState::WaitForMsAccept { .. } => "WAIT_FOR_MS_ACCEPT",
            AuthFlowState::WaitForResultAck { .. } => "WAIT_FOR_RESULT_ACK",
            AuthFlowState::WaitForLocationAcceptAck { .. } => "WAIT_FOR_LOCATION_ACCEPT_ACK",
        }
    }

    fn auc_handle(&self) -> Option<u32> {
        match self {
            AuthFlowState::WaitForAuc { auc_handle, .. } | AuthFlowState::WaitForAucSec2 { auc_handle, .. } => Some(*auc_handle),
            _ => None,
        }
    }
}

/// An unauthenticated MS going through registration.
struct AuthFlow {
    /// Handle of the most recent primitive received from the MS.
    prim_handle: u32,
    demand: Arc<ULocationUpdateDemand>,
    /// Validated requested cipher, committed to the subscriber store on acceptance.
    cipher: Option<AieAlg>,
    /// Registering for class 3 in a class 3 cell, which needs a DCK.
    requires_dck: bool,
    state: AuthFlowState,
}

pub struct AuthFlows {
    state: StackState,
    /// Ciphers a class 3 MS may register with: the approved `security.aie_enabled_algs`
    aie_algs: Vec<AieAlg>,
    flows: HashMap<u32, AuthFlow>,
}

impl AuthFlows {
    pub fn new(state: StackState, aie_algs: Vec<AieAlg>) -> Self {
        Self {
            state,
            aie_algs,
            flows: HashMap::new(),
        }
    }

    // -----------------------------------------------------------------------
    // Events from the MS
    // -----------------------------------------------------------------------

    /// A registration of the ISSI is in progress.
    pub fn has_flow(&self, issi: u32) -> bool {
        self.flows.contains_key(&issi)
    }

    /// Abandon any flow so late AuC replies, authentication PDUs and ACKs cannot complete it.
    pub fn on_u_itsi_detach(&mut self, issi: u32) {
        if let Some(flow) = self.flows.remove(&issi) {
            tracing::debug!("ISSI {}: detach abandons auth flow in {}", issi, flow.state.name());
        }
    }

    pub fn on_u_location_update_demand(
        &mut self,
        issi: u32,
        prim_handle: u32,
        demand: ULocationUpdateDemand,
        queries: Option<&mut MmQueries>,
    ) -> Vec<AuthFlowAction> {
        let mut actions = Vec::new();
        if demand.authentication_uplink.as_ref().is_some_and(|au| au.rand2.is_some()) {
            // TS 100 392-7 A.1.2 also permits this reply to an embedded RAND2.
            // Reject the authentication request independently of registration.
            actions.push(Self::reject_ms_authentication(issi, prim_handle));
        }

        // Guard: acceptable in any state. A new registration abandons the
        // pending one (TS 100 392-7 figure 4.19).
        if let Some(old) = self.flows.remove(&issi) {
            tracing::debug!("ISSI {}: new registration abandons auth flow in {}", issi, old.state.name());
        } else if self.flows.len() >= MAX_FLOWS {
            tracing::warn!("ISSI {}: too many registrations in progress, rejecting", issi);
            actions.push(AuthFlowAction::Reject(RejectedRegistration {
                issi,
                prim_handle,
                pdu: build_reject(&demand, RejectCause::Congestion),
                deregister: false,
            }));
            return actions;
        }

        let cell_class = self.state.with_crypto_state(|cs| cs.get_security_class());
        let cipher = match negotiate_cipher(&demand, cell_class, &self.aie_algs) {
            Ok(cipher) => cipher,
            Err(pdu) => {
                actions.push(AuthFlowAction::Reject(RejectedRegistration {
                    issi,
                    prim_handle,
                    pdu,
                    deregister: false,
                }));
                return actions;
            }
        };
        let requires_dck = cell_class == SecurityClass::Class3 && proposed_security_class(&demand) == SecurityClass::Class3;

        let mut flow = AuthFlow {
            prim_handle,
            demand: Arc::new(demand),
            cipher,
            requires_dck,
            state: AuthFlowState::Init,
        };

        let Some(queries) = queries else {
            tracing::debug!("ISSI {}: no AuC configured, accepting without authentication", issi);
            actions.push(self.send_location_accept(issi, flow, None));
            return actions;
        };

        let auc_handle = queries.send(QueryOwner::Auth, |handle| NetcomRequest::AuthAuthorizeMs { handle, issi });
        tracing::debug!("ISSI {}: asking AuC (handle {})", issi, auc_handle);
        flow.state = AuthFlowState::WaitForAuc {
            auc_handle,
            deadline: Instant::now() + AUC_RESPONSE_TIME,
        };
        self.flows.insert(issi, flow);
        actions
    }

    /// Dispatch a U-AUTHENTICATION PDU on its sub-type.
    pub fn rx_u_authentication(
        &mut self,
        issi: u32,
        prim_handle: u32,
        sdu: &mut BitBuffer,
        queries: Option<&mut MmQueries>,
    ) -> Vec<AuthFlowAction> {
        // PDU type (4 bits) followed by the authentication sub-type (2 bits)
        let Some(subtype) = sdu.peek_bits(6).and_then(|bits| AuthenticationSubtype::try_from(bits & 0b11).ok()) else {
            tracing::warn!("truncated U-AUTHENTICATION from ISSI {}: {}", issi, sdu.dump_bin());
            return Vec::new();
        };

        let parsed = match subtype {
            AuthenticationSubtype::Response => UAuthenticationResponse::from_bitbuf(sdu).map(|pdu| {
                tracing::debug!("<- {}", pdu);
                self.on_u_authentication_response(issi, prim_handle, pdu, queries)
            }),
            AuthenticationSubtype::Result => UAuthenticationResult::from_bitbuf(sdu).map(|pdu| {
                tracing::debug!("<- {}", pdu);
                self.on_u_authentication_result(issi, prim_handle, pdu)
            }),
            AuthenticationSubtype::Reject => UAuthenticationReject::from_bitbuf(sdu).map(|pdu| {
                tracing::debug!("<- {}", pdu);
                self.on_u_authentication_reject(issi, prim_handle, pdu)
            }),
            AuthenticationSubtype::Demand => UAuthenticationDemand::from_bitbuf(sdu).map(|pdu| {
                tracing::debug!("<- {}", pdu);
                vec![Self::reject_ms_authentication(issi, prim_handle)]
            }),
        };
        parsed.unwrap_or_else(|e| {
            tracing::warn!(
                "failed parsing U-AUTHENTICATION {} from ISSI {}: {:?} {}",
                subtype,
                issi,
                e,
                sdu.dump_bin()
            );
            Vec::new()
        })
    }

    fn on_u_authentication_response(
        &mut self,
        issi: u32,
        prim_handle: u32,
        pdu: UAuthenticationResponse,
        queries: Option<&mut MmQueries>,
    ) -> Vec<AuthFlowAction> {
        let Some(mut flow) = self.take_flow(issi, "U-AUTHENTICATION RESPONSE", |s| {
            matches!(s, AuthFlowState::WaitForUAuthResponse { .. })
        }) else {
            return Vec::new();
        };
        flow.prim_handle = prim_handle;
        let AuthFlowState::WaitForUAuthResponse { challenge, deadline } = std::mem::replace(&mut flow.state, AuthFlowState::Init) else {
            unreachable!()
        };

        match challenge {
            Challenge::WithAuthKey { ks, ksp, rand1 } => {
                let (res1_expected, dck1) = auth::funcs::compute_res1(&ks, &rand1);
                if pdu.res1 != res1_expected {
                    tracing::warn!("ISSI {}: incorrect RES1", issi);
                    let result = self.send_result(issi, &flow, false, None, None);
                    return vec![result, self.conclude_failed(issi, flow, AuthFailure::MsFailedAuth)];
                }
                match pdu.rand2 {
                    Some(rand2) => {
                        let (res2, dck2) = auth::funcs::compute_res2(&ksp, &rand2);
                        vec![self.send_success_result(
                            issi,
                            flow,
                            Some(res2),
                            auth::funcs::combine_dck(&dck1, &dck2),
                            Instant::now() + T354,
                        )]
                    }
                    // Unilateral authentication: DCK2 = 0 (TS 100 392-7 clause 4.2.1.2)
                    None => vec![self.send_success_result(issi, flow, None, auth::funcs::combine_dck(&dck1, &[0; 10]), deadline)],
                }
            }
            Challenge::Secure { rs, rand1 } => {
                // We will never receive the authentication key. A second round trip is needed to comp
                let Some(queries) = queries else {
                    tracing::error!("ISSI {}: secure-mode authentication without an AuC link", issi);
                    return vec![self.conclude_failed(issi, flow, AuthFailure::AucFailure)];
                };
                let auc_handle = queries.send(QueryOwner::Auth, |handle| NetcomRequest::AuthVerifyMsResponse {
                    handle,
                    issi,
                    rs,
                    rand1,
                    res1: pdu.res1,
                    rand2: pdu.rand2,
                });
                tracing::debug!("ISSI {}: asking AuC to verify RES1 (handle {})", issi, auc_handle);
                // T354 keeps running from the D-AUTHENTICATION DEMAND
                flow.state = AuthFlowState::WaitForAucSec2 {
                    auc_handle,
                    mutual: pdu.rand2.is_some(),
                    deadline,
                };
                self.flows.insert(issi, flow);
                Vec::new()
            }
        }
    }

    fn on_u_authentication_result(&mut self, issi: u32, prim_handle: u32, pdu: UAuthenticationResult) -> Vec<AuthFlowAction> {
        let Some(mut flow) = self.take_flow(issi, "U-AUTHENTICATION RESULT", |s| {
            matches!(s, AuthFlowState::WaitForMsAccept { .. })
        }) else {
            return Vec::new();
        };
        flow.prim_handle = prim_handle;
        let AuthFlowState::WaitForMsAccept { dck, receipt, deadline } = std::mem::replace(&mut flow.state, AuthFlowState::Init) else {
            unreachable!()
        };

        if pdu.res1.is_some() {
            unimplemented_log!("U-AUTHENTICATION RESULT with mutual authentication flag set (ISSI {})", issi);
            return vec![self.conclude_failed(issi, flow, AuthFailure::MsRejectedAuth)];
        }
        if !pdu.result2 {
            tracing::warn!("ISSI {}: MS rejected our RES2", issi);
            return vec![self.conclude_failed(issi, flow, AuthFailure::MsRejectedAuth)];
        }
        tracing::info!("ISSI {}: mutually authenticated", issi);
        if receipt.is_acknowledged() {
            // Answering right away lets the LLC carry the acknowledgement of this result in the accept
            // (BL-ADATA). The MS switches DCK on receipt of that acknowledgement, so the accept is still
            // sent under the old DCK; ours follows once the accept has been transmitted.
            return vec![self.send_location_accept(issi, flow, Some(dck))];
        }
        flow.state = AuthFlowState::WaitForResultAck { dck, receipt, deadline };
        self.flows.insert(issi, flow);
        Vec::new()
    }

    fn on_u_authentication_reject(&mut self, issi: u32, prim_handle: u32, pdu: UAuthenticationReject) -> Vec<AuthFlowAction> {
        let Some(mut flow) = self.take_flow(issi, "U-AUTHENTICATION REJECT", |s| {
            matches!(s, AuthFlowState::WaitForUAuthResponse { .. })
        }) else {
            return Vec::new();
        };
        flow.prim_handle = prim_handle;

        tracing::warn!("ISSI {}: MS rejected authentication ({})", issi, pdu.authentication_reject_reason);
        vec![self.conclude_failed(issi, flow, AuthFailure::MsRejectedAuth)]
    }

    // -----------------------------------------------------------------------
    // Events from the AuC
    // -----------------------------------------------------------------------

    /// Handle an answer from the AuC.
    pub fn on_auc_response(&mut self, response: NetcomResponse) -> Vec<AuthFlowAction> {
        match response {
            NetcomResponse::AuthAuthorizeMs {
                handle,
                is_authorized,
                auth_data,
            } => self.on_auc_authorize_ssi(handle, is_authorized, auth_data),
            NetcomResponse::AuthVerifyMsResponse {
                handle,
                ms_authenticated,
                res2,
                dck,
            } => self.on_auc_verify_ms_response(handle, ms_authenticated, res2, dck),
            NetcomResponse::Error { handle, error } => self.on_auc_error(handle, error),
            other => self.on_auc_unexpected_response(other),
        }
    }

    fn on_auc_authorize_ssi(&mut self, auc_handle: u32, is_authorized: bool, auth_data: Option<AuthData>) -> Vec<AuthFlowAction> {
        let Some((issi, mut flow)) = self.take_flow_awaiting_auc(auc_handle, "AuC AuthAuthorizeSsi", |s| {
            matches!(s, AuthFlowState::WaitForAuc { .. })
        }) else {
            return Vec::new();
        };

        if !is_authorized {
            tracing::info!("ISSI {}: AuC refused registration", issi);
            return vec![self.conclude_failed(issi, flow, AuthFailure::AucRejected)];
        }

        let (challenge, rs) = match auth_data {
            None => {
                tracing::debug!("ISSI {}: AuC accepted without authentication", issi);
                return vec![self.send_location_accept(issi, flow, None)];
            }
            Some(AuthData::KsKspRsTuple { ks, ksp, rs }) => (
                Challenge::WithAuthKey {
                    ks: Ks { key: ks },
                    ksp: Ksp { key: ksp },
                    rand1: random::gen_cs_rand80(),
                },
                rs,
            ),
            Some(AuthData::Secure { rs, rand1 }) => (Challenge::Secure { rs, rand1 }, rs),
        };

        let rand1 = match &challenge {
            Challenge::WithAuthKey { rand1, .. } | Challenge::Secure { rand1, .. } => *rand1,
        };
        let pdu = DAuthentication::Demand(DAuthenticationDemand {
            rand1,
            rs,
            proprietary: None,
        });
        flow.state = AuthFlowState::WaitForUAuthResponse {
            challenge,
            deadline: Instant::now() + T354,
        };
        let action = AuthFlowAction::SendDAuthentication {
            issi,
            prim_handle: flow.prim_handle,
            pdu,
            tx_reporter: None,
        };
        self.flows.insert(issi, flow);
        vec![action]
    }

    fn on_auc_verify_ms_response(
        &mut self,
        auc_handle: u32,
        ms_authenticated: bool,
        res2: Option<u32>,
        dck: Option<[u8; 10]>,
    ) -> Vec<AuthFlowAction> {
        let Some((issi, mut flow)) = self.take_flow_awaiting_auc(auc_handle, "AuC AuthVerifyMsResponse", |s| {
            matches!(s, AuthFlowState::WaitForAucSec2 { .. })
        }) else {
            return Vec::new();
        };
        let AuthFlowState::WaitForAucSec2 { mutual, deadline, .. } = std::mem::replace(&mut flow.state, AuthFlowState::Init) else {
            unreachable!()
        };

        if !ms_authenticated {
            tracing::warn!("ISSI {}: AuC reports incorrect RES1", issi);
            let result = self.send_result(issi, &flow, false, None, None);
            return vec![result, self.conclude_failed(issi, flow, AuthFailure::MsFailedAuth)];
        }
        match (dck, mutual, res2) {
            (Some(dck), true, Some(res2)) => vec![self.send_success_result(issi, flow, Some(res2), dck, Instant::now() + T354)],
            (Some(dck), false, _) => vec![self.send_success_result(issi, flow, None, dck, deadline)],
            _ => {
                tracing::error!("ISSI {}: AuC verification lacks DCK or requested RES2", issi);
                vec![self.conclude_failed(issi, flow, AuthFailure::AucFailure)]
            }
        }
    }

    fn on_auc_error(&mut self, auc_handle: u32, error: NetErrorType) -> Vec<AuthFlowAction> {
        let Some((issi, flow)) = self.take_flow_awaiting_auc(auc_handle, "AuC error", |s| {
            matches!(s, AuthFlowState::WaitForAuc { .. } | AuthFlowState::WaitForAucSec2 { .. })
        }) else {
            return Vec::new();
        };

        let failure = if matches!(error, NetErrorType::Timeout) {
            AuthFailure::AucTimeout
        } else {
            AuthFailure::AucFailure
        };
        tracing::warn!("ISSI {}: AuC query failed: {}", issi, error.description());
        if matches!(error, NetErrorType::Unavailable(_) | NetErrorType::Timeout) && self.can_accept_without_auc(issi, &flow) {
            return vec![self.send_location_accept(issi, flow, None)];
        }
        vec![self.conclude_failed(issi, flow, failure)]
    }

    /// With the AuC out of reach, the subscriber provisioning decides on a registration that
    /// needs no authentication: an MS it admits and that has no key K.
    fn can_accept_without_auc(&self, issi: u32, flow: &AuthFlow) -> bool {
        // TS 100 392-7 table 4.1 requires authentication for class 3. Never
        // bypass a challenge already issued to the MS or an explicit refusal.
        !flow.requires_dck
            && matches!(flow.state, AuthFlowState::WaitForAuc { .. })
            && self
                .state
                .with_subscriber_provisioning(|p| p.may_register(issi) && !p.has_key(issi))
    }

    fn on_auc_unexpected_response(&mut self, response: NetcomResponse) -> Vec<AuthFlowAction> {
        // Guard: no flow waits for this response type; leave flows untouched.
        tracing::warn!("unexpected AuC response: {:?}", response);
        Vec::new()
    }

    // -----------------------------------------------------------------------
    // Timers
    // -----------------------------------------------------------------------

    /// Complete delivered results and expire timed-out flows.
    pub fn on_timer_tick(&mut self, now: Instant) -> Vec<AuthFlowAction> {
        let mut actions = Vec::new();
        let issis: Vec<u32> = self.flows.keys().copied().collect();
        for issi in issis {
            if let AuthFlowState::WaitForLocationAcceptAck { dck, receipt, .. } = &self.flows[&issi].state {
                if let Some(dck) = dck.as_ref().filter(|_| receipt.is_transmitted()) {
                    // Mutual authentication: the accept carried our acknowledgement of the last result
                    self.switch_aie_context(issi, &self.flows[&issi], dck);
                }
                if receipt.is_acknowledged() {
                    let dck = dck.clone();
                    let flow = self.flows.remove(&issi).expect("present");
                    actions.push(self.conclude_accepted(issi, flow, dck));
                    continue;
                }
            }
            if let AuthFlowState::WaitForResultAck { dck, receipt, .. } = &self.flows[&issi].state {
                if receipt.is_acknowledged() {
                    let dck = *dck;
                    let flow = self.flows.remove(&issi).expect("present");
                    // The acknowledged result was the last result PDU, the MS has switched DCK
                    self.switch_aie_context(issi, &flow, &Dck { issi, key: dck });
                    actions.push(self.send_location_accept(issi, flow, Some(dck)));
                    continue;
                }
            }
            // Guard: per state, only the deadline that state runs
            let timeout = match &self.flows[&issi].state {
                AuthFlowState::WaitForAuc { deadline, .. } | AuthFlowState::WaitForAucSec2 { deadline, .. } => {
                    (now >= *deadline).then_some(AuthFailure::AucTimeout)
                }
                AuthFlowState::WaitForUAuthResponse { deadline, .. }
                | AuthFlowState::WaitForMsAccept { deadline, .. }
                | AuthFlowState::WaitForResultAck { deadline, .. } => (now >= *deadline).then_some(AuthFailure::MsTimeout),
                AuthFlowState::WaitForLocationAcceptAck { deadline, .. } => {
                    (now >= *deadline).then_some(AuthFailure::LocationAcceptTimeout)
                }
                AuthFlowState::Init => None,
            };
            if let Some(failure) = timeout {
                let flow = self.flows.remove(&issi).expect("present");
                tracing::warn!("ISSI {}: {:?} in {}", issi, failure, flow.state.name());
                if self.can_accept_without_auc(issi, &flow) {
                    actions.push(self.send_location_accept(issi, flow, None));
                } else {
                    actions.push(self.conclude_failed(issi, flow, failure));
                }
            }
        }
        actions
    }

    // -----------------------------------------------------------------------
    // Helpers
    // -----------------------------------------------------------------------

    /// Take the flow for `issi` out of the table if its state is acceptable
    /// for `event`; otherwise leave it in place and log.
    fn take_flow(&mut self, issi: u32, event: &str, acceptable: impl Fn(&AuthFlowState) -> bool) -> Option<AuthFlow> {
        match self.flows.get(&issi) {
            None => {
                tracing::warn!("{} from ISSI {} without an auth flow, ignoring", event, issi);
                None
            }
            Some(flow) if !acceptable(&flow.state) => {
                tracing::warn!("{} from ISSI {} in {}, ignoring", event, issi, flow.state.name());
                None
            }
            Some(_) => self.flows.remove(&issi),
        }
    }

    /// As [`Self::take_flow`], for the flow awaiting the AuC answer `auc_handle`.
    fn take_flow_awaiting_auc(
        &mut self,
        auc_handle: u32,
        event: &str,
        acceptable: impl Fn(&AuthFlowState) -> bool,
    ) -> Option<(u32, AuthFlow)> {
        let Some(issi) = self
            .flows
            .iter()
            .find(|(_, flow)| flow.state.auc_handle() == Some(auc_handle))
            .map(|(issi, _)| *issi)
        else {
            tracing::debug!("{} for unknown handle {} (late or superseded), ignoring", event, auc_handle);
            return None;
        };
        self.take_flow(issi, event, acceptable).map(|flow| (issi, flow))
    }

    fn reject_ms_authentication(issi: u32, prim_handle: u32) -> AuthFlowAction {
        tracing::debug!("ISSI {}: rejecting unsupported MS-initiated authentication", issi);
        AuthFlowAction::SendDAuthentication {
            issi,
            prim_handle,
            pdu: DAuthentication::Reject(DAuthenticationReject {
                authentication_reject_reason: AuthenticationRejectReason::AuthNotSupported,
            }),
            tx_reporter: None,
        }
    }

    fn send_result(&self, issi: u32, flow: &AuthFlow, result1: bool, res2: Option<u32>, tx_reporter: Option<TxReporter>) -> AuthFlowAction {
        AuthFlowAction::SendDAuthentication {
            issi,
            prim_handle: flow.prim_handle,
            pdu: DAuthentication::Result(DAuthenticationResult {
                result1,
                res2,
                proprietary: None,
            }),
            tx_reporter,
        }
    }

    /// Wait for result delivery (TS 100 392-7 clause 4.5.5.1) and, if mutual, R2.
    fn send_success_result(
        &mut self,
        issi: u32,
        mut flow: AuthFlow,
        res2: Option<u32>,
        dck: [u8; 10],
        deadline: Instant,
    ) -> AuthFlowAction {
        let receipt = TxReporter::new();
        let reporter = receipt.clone();
        let action = self.send_result(issi, &flow, true, res2, Some(reporter));
        flow.state = if res2.is_some() {
            AuthFlowState::WaitForMsAccept { dck, receipt, deadline }
        } else {
            AuthFlowState::WaitForResultAck { dck, receipt, deadline }
        };
        self.flows.insert(issi, flow);
        action
    }

    fn send_location_accept(&mut self, issi: u32, mut flow: AuthFlow, dck: Option<[u8; 10]>) -> AuthFlowAction {
        if flow.requires_dck && dck.is_none() {
            tracing::error!("ISSI {}: class 3 registration accepted without authentication, aborting", issi);
            return self.conclude_failed(issi, flow, AuthFailure::AucFailure);
        }

        let dck = dck.map(|key| Dck { issi, key });
        let receipt = TxReporter::new();
        let action = AuthFlowAction::SendLocationAccept(Box::new(PendingRegistration {
            issi,
            prim_handle: flow.prim_handle,
            pdu: build_accept(issi, &flow.demand),
            demand: flow.demand.clone(),
            dck: dck.clone(),
            tx_reporter: receipt.clone(),
        }));
        flow.state = AuthFlowState::WaitForLocationAcceptAck {
            dck,
            receipt,
            deadline: Instant::now() + LOCATION_ACCEPT_ACK_TIMEOUT,
        };
        self.flows.insert(issi, flow);
        action
    }

    /// Commit the registration and new encryption context only after accept delivery.
    fn conclude_accepted(&mut self, issi: u32, flow: AuthFlow, dck: Option<Dck>) -> AuthFlowAction {
        let newly_registered = self.state.with_subscribers(|s| s.register(issi, dck.clone(), flow.cipher));
        tracing::info!("ISSI {}: registered (authenticated: {})", issi, dck.is_some());

        AuthFlowAction::Accept(Box::new(AcceptedRegistration {
            issi,
            prim_handle: flow.prim_handle,
            demand: flow.demand,
            newly_registered,
            dck,
        }))
    }

    /// Reject the registration and drop the flow immediately.
    fn conclude_failed(&mut self, issi: u32, flow: AuthFlow, failure: AuthFailure) -> AuthFlowAction {
        AuthFlowAction::Reject(RejectedRegistration {
            issi,
            prim_handle: flow.prim_handle,
            pdu: build_reject(&flow.demand, failure.reject_cause()),
            deregister: failure == AuthFailure::AucRejected,
        })
    }

    /// Switch an existing encryption context to the new DCK and cipher. MS and SwMI switch on
    /// acknowledgement of the last authentication result (TS 100 392-7 clause 4.5.5.1). An MS without
    /// encryption context gets its DCK when the accept is acknowledged.
    fn switch_aie_context(&self, issi: u32, flow: &AuthFlow, dck: &Dck) {
        if self.state.with_subscribers(|s| s.replace_aie_context(issi, dck, flow.cipher)) {
            tracing::info!("ISSI {}: switched to new DCK", issi);
        }
    }
}

/// Security class the MS registers for. In a mixed class 3 and class 1 cell
/// the MS registers at the highest class it supports, and class 1 sends no
/// ciphering parameters (TS 100 392-7 clause 6.6.2.1).
pub fn proposed_security_class(demand: &ULocationUpdateDemand) -> SecurityClass {
    match &demand.ciphering_parameters {
        None => SecurityClass::Class1,
        Some(cp) if cp.sck_number.is_some() => SecurityClass::Class2,
        Some(_) => SecurityClass::Class3,
    }
}

/// Cipher suggested to an MS whose proposal is rejected: the first enabled one of TEA2, TEA3
/// and TEA1.
fn suggested_cipher(aie_algs: &[AieAlg]) -> AieAlg {
    [AieAlg::Tea2, AieAlg::Tea3, AieAlg::Tea1]
        .into_iter()
        .find(|alg| aie_algs.contains(alg))
        .unwrap_or(AieAlg::Tea2)
}

/// Validate class and KSG before authentication (TS 100 392-7 clauses 6.6.2.1 and 6.7.4).
fn negotiate_cipher(
    demand: &ULocationUpdateDemand,
    cell_class: SecurityClass,
    aie_algs: &[AieAlg],
) -> Result<Option<AieAlg>, DLocationUpdateReject> {
    let Some(cp) = &demand.ciphering_parameters else {
        return Ok(None);
    };

    let cause = match cell_class {
        SecurityClass::Class1 => RejectCause::NoCipherKsg,
        SecurityClass::Class2 => {
            unimplemented!()
        }
        // An SCK number requests class 2 operation, which this BS does not support.
        SecurityClass::Class3 if cp.sck_number.is_some() => RejectCause::RequestedCipherKeyTypeNotAvailable,
        SecurityClass::Class3 => match AieAlg::from_pdu_ksg_number(cp.ksg_number) {
            Ok(cipher) if aie_algs.contains(&cipher) && aie::is_compiled(cipher) => {
                return Ok(Some(cipher));
            }
            _ => RejectCause::IdentifiedCipherKsgNotSupported,
        },
    };

    let mut reject = build_reject(demand, cause);
    if cell_class == SecurityClass::Class3 {
        reject.cipher_control = true;
        reject.ciphering_parameters = Some(CipheringParameters {
            ksg_number: suggested_cipher(aie_algs).to_pdu_ksg_number(),
            sck_number: None,
            // Uplink capability flags must be zero on downlink (table A.46).
            tm_sck_otar: Some(false),
            dm_sck_otar: Some(false),
            gck_otar: Some(false),
            security_information_protocol_support: Some(false),
            sck_otar_for_setb: Some(false),
        });
    }
    Err(reject)
}

fn build_accept(issi: u32, demand: &ULocationUpdateDemand) -> DLocationUpdateAccept {
    DLocationUpdateAccept {
        location_update_accept_type: demand.location_update_type,
        ssi: Some(issi as u64),
        address_extension: None,
        subscriber_class: None,
        energy_saving_information: None,
        scch_information_and_distribution_on_18th_frame: None,
        new_registered_area: None,
        security_downlink: None,
        group_identity_location_accept: None,
        default_group_attachment_lifetime: None,
        authentication_downlink: None,
        group_identity_security_related_information: None,
        cell_type_control: None,
        proprietary: None,
    }
}

pub fn build_reject(demand: &ULocationUpdateDemand, cause: RejectCause) -> DLocationUpdateReject {
    DLocationUpdateReject {
        location_update_type: demand.location_update_type,
        reject_cause: cause,
        cipher_control: false,
        ciphering_parameters: None,
        // Echo back MNI if present, required for case b) per ETSI 16.4.1.1
        address_extension: demand.address_extension,
        cell_type_control: None,
        proprietary: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crossbeam_channel::Receiver;
    use tetra_core::tetra_entities::TetraEntity;
    use tetra_crypto::components::aie::keys::Cck;
    use tetra_crypto_prims::taa1;
    use tetra_pdus::mm::enums::location_update_type::LocationUpdateType;
    use tetra_pdus::mm::fields::authentication_uplink::AuthenticationUplink;

    use crate::netcom::helpers;

    const ISSI: u32 = 4242;
    const KEY_K: [u8; 16] = [0x11; 16];

    struct Harness {
        flows: AuthFlows,
        state: StackState,
        queries: MmQueries,
        query_rx: Receiver<NetcomRequest>,
    }

    impl Harness {
        fn new() -> Self {
            let mut links = helpers::build_all_links();
            let state = StackState::new();
            Self {
                flows: AuthFlows::new(state.clone(), aie::COMPILED_ALGS.to_vec()),
                state,
                queries: MmQueries::new(links.endpoints.remove(&TetraEntity::Mm).unwrap()),
                query_rx: links.query_receivers.remove(&TetraEntity::Mm).unwrap(),
            }
        }

        /// Provisions the subscriber service's data: ISSI enabled or not, with a key or not
        fn provision(&self, enabled: bool, has_key: bool) {
            use tetra_netcom::protocols::netcom::subscriber_provisioning::{
                Ms, MsProfile, SubscriberProvisioning, SubscriberProvisioningChange, SubscriberProvisioningVersion,
            };
            let mut p = SubscriberProvisioning::new(SubscriberProvisioningVersion {
                generation: 1,
                revision: 0,
            });
            let profile = MsProfile {
                id: 1,
                label: "All".into(),
                groups: vec![(0, tetra_core::ssiset::MAX_SSI)],
            };
            p.apply(SubscriberProvisioningChange::PutMsProfile(profile)).unwrap();
            let ms = Ms {
                issi: ISSI,
                label: None,
                tei: None,
                enabled,
                has_key,
                profiles: vec![1],
                aie_alg: None,
            };
            p.apply(SubscriberProvisioningChange::PutMs(ms)).unwrap();
            self.state.with_subscriber_provisioning_mut(|s| s.replace(p));
        }

        fn class3_cell() -> Self {
            let h = Self::new();
            h.state.with_crypto_state(|cs| {
                cs.cck_set_current(Cck {
                    cck_id: 1,
                    key: [0x22; 10],
                });
                cs.class_switch(SecurityClass::Class3).unwrap();
            });
            h
        }

        /// Send a U-LOCATION UPDATE DEMAND and return the AuC query handle.
        fn demand(&mut self, demand: ULocationUpdateDemand) -> u32 {
            let actions = self.flows.on_u_location_update_demand(ISSI, 1, demand, Some(&mut self.queries));
            assert!(actions.is_empty(), "must wait for the AuC");
            let NetcomRequest::AuthAuthorizeMs { handle, issi } = self.query_rx.try_recv().expect("query sent") else {
                panic!("expected AuthAuthorizeSsi");
            };
            assert_eq!(issi, ISSI);
            handle
        }

        fn auc_answers(&mut self, response: NetcomResponse) -> Vec<AuthFlowAction> {
            self.flows.on_auc_response(response)
        }

        fn auc_authorizes(&mut self, auth_data: Option<AuthData>) -> Vec<AuthFlowAction> {
            let handle = self.demand(demand(None));
            self.auc_answers(NetcomResponse::AuthAuthorizeMs {
                handle,
                is_authorized: true,
                auth_data,
            })
        }

        /// Run up to the challenge with session keys, returning the MS's view of it.
        fn challenged(&mut self) -> Ms {
            self.challenged_for(demand(None))
        }

        fn challenged_for(&mut self, demand: ULocationUpdateDemand) -> Ms {
            let rs = [0x33; 10];
            let (ks, ksp) = (taa1::ta11(&KEY_K, &rs), taa1::ta21(&KEY_K, &rs));
            let handle = self.demand(demand);
            let actions = self.auc_answers(NetcomResponse::AuthAuthorizeMs {
                handle,
                is_authorized: true,
                auth_data: Some(AuthData::KsKspRsTuple { ks, ksp, rs }),
            });
            Ms::receive_demand(actions)
        }

        fn registered(&self) -> bool {
            self.state.with_subscribers(|s| s.is_registered(ISSI))
        }

        fn state_name(&self) -> &'static str {
            self.flows.flows[&ISSI].state.name()
        }
    }

    /// Stands in for the MS, deriving KS/KS' from K and the RS it was sent.
    struct Ms {
        ks: [u8; 16],
        ksp: [u8; 16],
        rand1: [u8; 10],
        rs: [u8; 10],
    }

    impl Ms {
        fn receive_demand(actions: Vec<AuthFlowAction>) -> Self {
            let [
                AuthFlowAction::SendDAuthentication {
                    issi,
                    pdu: DAuthentication::Demand(demand),
                    ..
                },
            ] = <[_; 1]>::try_from(actions).ok().expect("one action")
            else {
                panic!("expected a D-AUTHENTICATION DEMAND");
            };
            assert_eq!(issi, ISSI);
            Ms {
                ks: taa1::ta11(&KEY_K, &demand.rs),
                ksp: taa1::ta21(&KEY_K, &demand.rs),
                rand1: demand.rand1,
                rs: demand.rs,
            }
        }

        fn res1(&self) -> (u32, [u8; 10]) {
            taa1::ta12(&self.ks, &self.rand1)
        }
    }

    fn demand(ciphering_parameters: Option<CipheringParameters>) -> ULocationUpdateDemand {
        ULocationUpdateDemand {
            location_update_type: LocationUpdateType::ItsiAttach,
            request_to_append_la: false,
            ciphering_parameters,
            class_of_ms: None,
            energy_saving_mode: None,
            la_information: None,
            ssi: None,
            address_extension: None,
            group_identity_location_demand: None,
            group_report_response: None,
            authentication_uplink: None,
            extended_capabilities: None,
            proprietary: None,
        }
    }

    fn class3_params() -> CipheringParameters {
        CipheringParameters {
            ksg_number: 1,
            sck_number: None,
            tm_sck_otar: Some(false),
            dm_sck_otar: Some(false),
            gck_otar: Some(false),
            security_information_protocol_support: Some(false),
            sck_otar_for_setb: Some(false),
        }
    }

    fn response(res1: u32, rand2: Option<[u8; 10]>) -> UAuthenticationResponse {
        UAuthenticationResponse {
            res1,
            rand2,
            proprietary: None,
        }
    }

    fn result(result2: bool) -> UAuthenticationResult {
        UAuthenticationResult {
            result2,
            res1: None,
            proprietary: None,
        }
    }

    fn expect_result(action: &AuthFlowAction) -> &DAuthenticationResult {
        match action {
            AuthFlowAction::SendDAuthentication {
                pdu: DAuthentication::Result(result),
                ..
            } => result,
            _ => panic!("expected a D-AUTHENTICATION RESULT"),
        }
    }

    fn expect_accept(action: &AuthFlowAction) -> &AcceptedRegistration {
        match action {
            AuthFlowAction::Accept(accepted) => accepted,
            _ => panic!("expected an accept"),
        }
    }

    fn complete_accept(h: &mut Harness, action: &AuthFlowAction) -> Box<AcceptedRegistration> {
        let AuthFlowAction::SendLocationAccept(pending) = action else {
            panic!("expected D-LOCATION UPDATE ACCEPT");
        };
        assert_eq!(h.state_name(), "WAIT_FOR_LOCATION_ACCEPT_ACK");
        assert!(h.flows.on_timer_tick(Instant::now()).is_empty());
        pending.tx_reporter.mark_transmitted();
        assert!(
            h.flows.on_timer_tick(Instant::now()).is_empty(),
            "transmission alone must not complete registration"
        );
        pending.tx_reporter.mark_acknowledged();
        let mut actions = h.flows.on_timer_tick(Instant::now());
        assert_eq!(actions.len(), 1);
        expect_accept(&actions[0]);
        let AuthFlowAction::Accept(accepted) = actions.remove(0) else {
            unreachable!()
        };
        assert!(h.flows.flows.is_empty());
        accepted
    }

    fn finish_authentication(h: &mut Harness) -> Box<AcceptedRegistration> {
        let actions = h.flows.on_timer_tick(Instant::now());
        assert_eq!(actions.len(), 1);
        complete_accept(h, &actions[0])
    }

    fn result_reporter(action: &AuthFlowAction) -> &TxReporter {
        match action {
            AuthFlowAction::SendDAuthentication {
                tx_reporter: Some(reporter),
                ..
            } => reporter,
            _ => panic!("expected a tracked authentication result"),
        }
    }

    fn acknowledge(action: &AuthFlowAction) {
        let reporter = result_reporter(action);
        reporter.mark_transmitted();
        reporter.mark_acknowledged();
    }

    fn expect_reject(action: &AuthFlowAction, cause: RejectCause) {
        match action {
            AuthFlowAction::Reject(rejected) => assert_eq!(rejected.pdu.reject_cause, cause),
            _ => panic!("expected a reject"),
        }
    }

    fn ends_registration(action: &AuthFlowAction) -> bool {
        match action {
            AuthFlowAction::Reject(rejected) => rejected.deregister,
            _ => panic!("expected a reject"),
        }
    }

    fn expect_auth_reject(action: &AuthFlowAction, expected_handle: u32) {
        let AuthFlowAction::SendDAuthentication {
            issi,
            prim_handle,
            pdu: DAuthentication::Reject(pdu),
            tx_reporter,
        } = action
        else {
            panic!("expected a D-AUTHENTICATION REJECT");
        };
        assert_eq!(*issi, ISSI);
        assert_eq!(*prim_handle, expected_handle);
        assert_eq!(pdu.authentication_reject_reason, AuthenticationRejectReason::AuthNotSupported);
        assert!(tx_reporter.is_none());
    }

    #[test]
    fn test_ms_authentication_demand_is_rejected_without_changing_pending_flow() {
        let mut h = Harness::new();
        let ms = h.challenged();
        let mut sdu = BitBuffer::new_autoexpand(87);
        UAuthenticationDemand {
            rand2: [0xAB; 10],
            proprietary: None,
        }
        .to_bitbuf(&mut sdu)
        .unwrap();
        sdu.seek(0);

        let actions = h.flows.rx_u_authentication(ISSI, 7, &mut sdu, Some(&mut h.queries));
        assert_eq!(actions.len(), 1);
        expect_auth_reject(&actions[0], 7);
        assert_eq!(h.state_name(), "WAIT_FOR_U_AUTH_RESPONSE");
        assert!(h.query_rx.try_recv().is_err());

        // The original SwMI challenge can still be completed, including mutual authentication.
        let actions = h
            .flows
            .on_u_authentication_response(ISSI, 8, response(ms.res1().0, Some([0xCD; 10])), Some(&mut h.queries));
        assert!(expect_result(&actions[0]).res2.is_some());
        acknowledge(&actions[0]);
        let actions = h.flows.on_u_authentication_result(ISSI, 9, result(true));
        complete_accept(&mut h, &actions[0]);
    }

    #[test]
    fn test_truncated_ms_authentication_demand_is_ignored() {
        let mut h = Harness::new();
        let mut sdu = BitBuffer::new_autoexpand(87);
        UAuthenticationDemand {
            rand2: [0xAB; 10],
            proprietary: None,
        }
        .to_bitbuf(&mut sdu)
        .unwrap();
        let bits = sdu.to_bitstr();
        for len in 0..bits.len() {
            let mut truncated = BitBuffer::from_bitstr(&bits[..len]);
            assert!(h.flows.rx_u_authentication(ISSI, 1, &mut truncated, None).is_empty());
        }
        assert!(h.flows.flows.is_empty());
    }

    #[test]
    fn test_embedded_challenge_is_rejected_while_registration_awaits_auc() {
        let mut h = Harness::new();
        let mut request = demand(None);
        request.authentication_uplink = Some(AuthenticationUplink {
            ck_request_flag: false,
            rand2: Some([0xAB; 10]),
        });
        let actions = h.flows.on_u_location_update_demand(ISSI, 7, request, Some(&mut h.queries));
        assert_eq!(actions.len(), 1);
        expect_auth_reject(&actions[0], 7);
        assert_eq!(h.state_name(), "WAIT_FOR_AUC");
        assert!(!h.registered());

        let handle = h.query_rx.try_recv().unwrap().get_handle();
        let actions = h.auc_answers(NetcomResponse::AuthAuthorizeMs {
            handle,
            is_authorized: true,
            auth_data: None,
        });
        complete_accept(&mut h, &actions[0]);
        assert!(h.registered());
    }

    #[test]
    fn test_embedded_challenge_is_rejected_even_when_cipher_negotiation_fails() {
        let mut h = Harness::class3_cell();
        let mut cp = class3_params();
        cp.ksg_number = 4; // TEA5 is not supported.
        let mut request = demand(Some(cp));
        request.authentication_uplink = Some(AuthenticationUplink {
            ck_request_flag: true,
            rand2: Some([0xAB; 10]),
        });
        let actions = h.flows.on_u_location_update_demand(ISSI, 7, request, Some(&mut h.queries));
        assert_eq!(actions.len(), 2);
        expect_auth_reject(&actions[0], 7);
        expect_reject(&actions[1], RejectCause::IdentifiedCipherKsgNotSupported);
        assert!(h.query_rx.try_recv().is_err());
        assert!(h.flows.flows.is_empty());
    }

    #[test]
    fn test_ck_request_without_challenge_does_not_reject_authentication() {
        tetra_crypto::require_aie!(Tea2);
        let mut h = Harness::class3_cell();
        let mut request = demand(Some(class3_params()));
        request.authentication_uplink = Some(AuthenticationUplink {
            ck_request_flag: true,
            rand2: None,
        });
        h.demand(request);
        assert_eq!(h.state_name(), "WAIT_FOR_AUC");
    }

    #[test]
    fn test_no_auc_waits_for_location_accept_ack() {
        let mut h = Harness::new();
        let actions = h.flows.on_u_location_update_demand(ISSI, 1, demand(None), None);
        let accepted = complete_accept(&mut h, &actions[0]);
        assert!(accepted.newly_registered);
        assert!(accepted.dck.is_none());
        assert!(h.registered());
        assert!(h.flows.flows.is_empty(), "accepted flows are dropped");
    }

    #[test]
    fn test_auc_direct_accept() {
        let mut h = Harness::new();
        let handle = h.demand(demand(None));
        assert!(!h.registered(), "not registered while waiting for the AuC");
        let actions = h.auc_answers(NetcomResponse::AuthAuthorizeMs {
            handle,
            is_authorized: true,
            auth_data: None,
        });
        complete_accept(&mut h, &actions[0]);
        assert!(h.registered());
    }

    #[test]
    fn test_auc_refusal_rejects() {
        let mut h = Harness::new();
        let handle = h.demand(demand(None));
        let actions = h.auc_answers(NetcomResponse::AuthAuthorizeMs {
            handle,
            is_authorized: false,
            auth_data: None,
        });
        expect_reject(&actions[0], RejectCause::ItsiAtsiUnknown);
        assert!(ends_registration(&actions[0]), "a refused ISSI loses an existing registration");
        assert!(!h.registered());
    }

    #[test]
    fn test_auc_error_is_a_network_failure() {
        let mut h = Harness::new();
        h.provision(true, true);
        let handle = h.demand(demand(None));
        let actions = h.auc_answers(NetcomResponse::Error {
            handle,
            error: NetErrorType::Unavailable("no AuC".into()),
        });
        expect_reject(&actions[0], RejectCause::NetworkFailure);
    }

    #[test]
    fn test_unreachable_auc_leaves_the_decision_to_the_provisioning() {
        for error in [NetErrorType::Unavailable("offline".into()), NetErrorType::Timeout] {
            let mut h = Harness::new();
            h.provision(true, false);
            let handle = h.demand(demand(None));
            let actions = h.auc_answers(NetcomResponse::Error { handle, error });
            assert!(!h.registered());
            let accepted = complete_accept(&mut h, &actions[0]);
            assert!(accepted.dck.is_none());
            assert!(h.registered());
            assert!(
                h.auc_answers(NetcomResponse::AuthAuthorizeMs {
                    handle,
                    is_authorized: false,
                    auth_data: None
                })
                .is_empty()
            );
        }

        let mut h = Harness::new();
        h.provision(true, false);
        h.demand(demand(None));
        let actions = h.flows.on_timer_tick(Instant::now() + AUC_RESPONSE_TIME);
        complete_accept(&mut h, &actions[0]);
        assert!(h.registered());

        // Not without the AuC: an MS that must authenticate, or one the provisioning refuses
        for (enabled, has_key) in [(true, true), (false, false)] {
            let mut h = Harness::new();
            h.provision(enabled, has_key);
            let handle = h.demand(demand(None));
            let actions = h.auc_answers(NetcomResponse::Error {
                handle,
                error: NetErrorType::Timeout,
            });
            expect_reject(&actions[0], RejectCause::NetworkFailure);
        }
    }

    #[test]
    fn test_unreachable_auc_does_not_bypass_refusal_or_invalid_query() {
        for error in [
            NetErrorType::Unauthorized,
            NetErrorType::InvalidCommand("bad".into()),
            NetErrorType::InvalidArgument("bad".into()),
        ] {
            let mut h = Harness::new();
            let handle = h.demand(demand(None));
            let actions = h.auc_answers(NetcomResponse::Error { handle, error });
            expect_reject(&actions[0], RejectCause::NetworkFailure);
        }
        let mut h = Harness::new();
        let handle = h.demand(demand(None));
        let actions = h.auc_answers(NetcomResponse::AuthAuthorizeMs {
            handle,
            is_authorized: false,
            auth_data: None,
        });
        expect_reject(&actions[0], RejectCause::ItsiAtsiUnknown);
    }

    #[test]
    fn test_unreachable_auc_does_not_bypass_class3() {
        tetra_crypto::require_aie!(Tea2);
        let mut h = Harness::class3_cell();
        let handle = h.demand(demand(Some(class3_params())));
        let actions = h.auc_answers(NetcomResponse::Error {
            handle,
            error: NetErrorType::Unavailable("offline".into()),
        });
        expect_reject(&actions[0], RejectCause::NetworkFailure);
    }

    #[test]
    fn test_unreachable_auc_does_not_bypass_started_authentication() {
        let mut h = Harness::new();
        h.challenged();
        let actions = h.flows.on_timer_tick(Instant::now() + Duration::from_secs(60));
        expect_reject(&actions[0], RejectCause::AuthenticationFailure);
        assert!(!h.registered());

        for error in [Some(NetErrorType::Unavailable("offline".into())), Some(NetErrorType::Timeout), None] {
            let mut h = Harness::new();
            h.auc_authorizes(Some(AuthData::Secure {
                rs: [1; 10],
                rand1: [2; 10],
            }));
            h.flows
                .on_u_authentication_response(ISSI, 2, response(0, None), Some(&mut h.queries));
            let handle = h.query_rx.try_recv().unwrap().get_handle();
            let actions = match error {
                Some(error) => h.auc_answers(NetcomResponse::Error { handle, error }),
                None => h.flows.on_timer_tick(Instant::now() + T354),
            };
            expect_reject(&actions[0], RejectCause::NetworkFailure);
            assert!(!h.registered());
        }
    }

    #[test]
    fn test_auc_timeout_drops_flow_immediately() {
        let mut h = Harness::new();
        h.provision(true, true);
        h.demand(demand(None));
        let now = Instant::now();
        assert!(h.flows.on_timer_tick(now).is_empty());

        let actions = h.flows.on_timer_tick(now + AUC_RESPONSE_TIME);
        expect_reject(&actions[0], RejectCause::NetworkFailure);
        assert!(h.flows.flows.is_empty(), "failed flows are dropped immediately");
    }

    #[test]
    fn test_late_and_stray_auc_answers_are_ignored() {
        let mut h = Harness::new();
        let handle = h.demand(demand(None));
        h.flows.on_timer_tick(Instant::now() + AUC_RESPONSE_TIME);

        let late = NetcomResponse::AuthAuthorizeMs {
            handle,
            is_authorized: true,
            auth_data: None,
        };
        assert!(h.auc_answers(late).is_empty());
        let stray = NetcomResponse::AuthAuthorizeMs {
            handle: 999,
            is_authorized: true,
            auth_data: None,
        };
        assert!(h.auc_answers(stray).is_empty());
        assert!(!h.registered());
    }

    #[test]
    fn test_unilateral_authentication() {
        let mut h = Harness::new();
        let ms = h.challenged();
        let (res1, dck1) = ms.res1();

        let actions = h
            .flows
            .on_u_authentication_response(ISSI, 2, response(res1, None), Some(&mut h.queries));
        let r = expect_result(&actions[0]);
        assert!(r.result1);
        assert!(r.res2.is_none());
        assert_eq!(actions.len(), 1);
        assert_eq!(h.state_name(), "WAIT_FOR_RESULT_ACK");
        assert!(!h.registered());
        assert!(h.flows.on_timer_tick(Instant::now()).is_empty());

        let reporter = result_reporter(&actions[0]);
        reporter.mark_transmitted();
        assert!(
            h.flows.on_timer_tick(Instant::now()).is_empty(),
            "transmission alone is insufficient"
        );
        assert!(!h.registered());
        reporter.mark_acknowledged();
        let actions = h.flows.on_timer_tick(Instant::now());
        assert!(!h.registered(), "the authentication ACK must not activate the DCK");
        let accepted = complete_accept(&mut h, &actions[0]);
        assert_eq!(accepted.prim_handle, 2);
        // TS 100 392-7 clause 4.2.1.2: TB4 with DCK2 = 0
        assert_eq!(accepted.dck.as_ref().unwrap().key, taa1::tb4(&dck1, &[0; 10]));
        assert_eq!(
            h.state.with_subscribers(|s| s.get_subscriber(ISSI).unwrap().get_dck().unwrap().key),
            taa1::tb4(&dck1, &[0; 10])
        );
        assert!(h.flows.flows.is_empty());
        assert!(h.flows.on_timer_tick(Instant::now()).is_empty(), "accept only once");
    }

    #[test]
    fn test_wrong_res1_fails_authentication() {
        let mut h = Harness::new();
        let ms = h.challenged();

        let actions = h
            .flows
            .on_u_authentication_response(ISSI, 2, response(ms.res1().0 ^ 1, None), Some(&mut h.queries));
        assert!(!expect_result(&actions[0]).result1);
        expect_reject(&actions[1], RejectCause::AuthenticationFailure);
        // TS 100 392-7 clause 4.4.2.0: revert to the state from before the authentication
        assert!(
            !ends_registration(&actions[1]),
            "an existing registration survives failed authentication"
        );
        assert!(!h.registered());
    }

    #[test]
    fn test_mutual_authentication() {
        let mut h = Harness::new();
        let ms = h.challenged();
        let (res1, dck1) = ms.res1();
        let rand2 = [0x5A; 10];

        let actions = h
            .flows
            .on_u_authentication_response(ISSI, 2, response(res1, Some(rand2)), Some(&mut h.queries));
        assert_eq!(actions.len(), 1, "no verdict before the MS has answered");
        let r = expect_result(&actions[0]);
        let (res2, dck2) = taa1::ta22(&ms.ksp, &rand2);
        assert_eq!(r.res2, Some(res2));
        assert_eq!(h.state_name(), "WAIT_FOR_MS_ACCEPT");
        acknowledge(&actions[0]);
        assert!(
            h.flows.on_timer_tick(Instant::now()).is_empty(),
            "ACK alone cannot complete mutual authentication"
        );
        assert!(!h.registered());

        let actions = h.flows.on_u_authentication_result(ISSI, 3, result(true));
        assert_eq!(actions.len(), 1, "accept right away, carrying the acknowledgement of the result");
        assert!(!h.registered());
        let accepted = complete_accept(&mut h, &actions[0]);
        assert_eq!(accepted.dck.as_ref().unwrap().key, taa1::tb4(&dck1, &dck2));
    }

    #[test]
    fn test_ms_rejecting_res2_fails_authentication() {
        let mut h = Harness::new();
        let ms = h.challenged();
        h.flows
            .on_u_authentication_response(ISSI, 2, response(ms.res1().0, Some([1; 10])), Some(&mut h.queries));

        let actions = h.flows.on_u_authentication_result(ISSI, 3, result(false));
        expect_reject(&actions[0], RejectCause::AuthenticationFailure);
    }

    #[test]
    fn test_ms_reject_fails_authentication() {
        let mut h = Harness::new();
        h.challenged();
        let reject = UAuthenticationReject {
            authentication_reject_reason: AuthenticationRejectReason::AuthNotSupported,
        };
        let actions = h.flows.on_u_authentication_reject(ISSI, 2, reject);
        expect_reject(&actions[0], RejectCause::AuthenticationFailure);
    }

    #[test]
    fn test_pdus_in_the_wrong_state_are_ignored() {
        let mut h = Harness::new();
        assert!(
            h.flows
                .on_u_authentication_response(ISSI, 2, response(0, None), Some(&mut h.queries))
                .is_empty()
        );

        h.challenged();
        assert!(h.flows.on_u_authentication_result(ISSI, 2, result(true)).is_empty());
        assert_eq!(h.state_name(), "WAIT_FOR_U_AUTH_RESPONSE");
    }

    #[test]
    fn test_unanswered_challenge_expires() {
        let mut h = Harness::new();
        h.challenged();
        let actions = h.flows.on_timer_tick(Instant::now() + T354);
        expect_reject(&actions[0], RejectCause::AuthenticationFailure);
    }

    #[test]
    fn test_session_keys_from_auc() {
        let mut h = Harness::new();
        let rs = [0x33; 10];
        let (ks, ksp) = (taa1::ta11(&KEY_K, &rs), taa1::ta21(&KEY_K, &rs));
        let actions = h.auc_authorizes(Some(AuthData::KsKspRsTuple { ks, ksp, rs }));
        let ms = Ms::receive_demand(actions);
        assert_eq!(ms.rs, rs);

        let actions = h
            .flows
            .on_u_authentication_response(ISSI, 2, response(ms.res1().0, None), Some(&mut h.queries));
        acknowledge(&actions[0]);
        finish_authentication(&mut h);
    }

    #[test]
    fn test_secure_mode_round_trip() {
        let mut h = Harness::new();
        let (rs, rand1) = ([0x44; 10], [0x55; 10]);
        let ms = Ms::receive_demand(h.auc_authorizes(Some(AuthData::Secure { rs, rand1 })));
        assert_eq!((ms.rs, ms.rand1), (rs, rand1), "the AuC's challenge is relayed");

        let rand2 = [0x66; 10];
        let res1 = ms.res1().0;
        assert!(
            h.flows
                .on_u_authentication_response(ISSI, 2, response(res1, Some(rand2)), Some(&mut h.queries))
                .is_empty()
        );
        let NetcomRequest::AuthVerifyMsResponse {
            handle,
            issi,
            rs: q_rs,
            rand1: q_rand1,
            res1: q_res1,
            rand2: q_rand2,
        } = h.query_rx.try_recv().expect("verification query sent")
        else {
            panic!("expected AuthVerifyMsResponse");
        };
        assert_eq!((issi, q_rs, q_rand1, q_res1, q_rand2), (ISSI, rs, rand1, res1, Some(rand2)));
        assert_eq!(h.state_name(), "WAIT_FOR_AUC_SEC2");

        let actions = h.auc_answers(NetcomResponse::AuthVerifyMsResponse {
            handle,
            ms_authenticated: true,
            res2: Some(77),
            dck: Some([0x88; 10]),
        });
        assert_eq!(expect_result(&actions[0]).res2, Some(77));

        assert!(h.flows.on_u_authentication_result(ISSI, 3, result(true)).is_empty());
        assert!(h.flows.on_timer_tick(Instant::now()).is_empty(), "R2 alone cannot replace the ACK");
        assert!(!h.registered());
        acknowledge(&actions[0]);
        let actions = h.flows.on_timer_tick(Instant::now());
        assert_eq!(complete_accept(&mut h, &actions[0]).dck.as_ref().unwrap().key, [0x88; 10]);
    }

    #[test]
    fn test_secure_unilateral_waits_for_result_ack() {
        let mut h = Harness::new();
        h.auc_authorizes(Some(AuthData::Secure {
            rs: [1; 10],
            rand1: [2; 10],
        }));
        h.flows
            .on_u_authentication_response(ISSI, 2, response(0, None), Some(&mut h.queries));
        let handle = h.query_rx.try_recv().unwrap().get_handle();
        let actions = h.auc_answers(NetcomResponse::AuthVerifyMsResponse {
            handle,
            ms_authenticated: true,
            res2: None,
            dck: Some([0x88; 10]),
        });
        assert_eq!(actions.len(), 1);
        assert_eq!(h.state_name(), "WAIT_FOR_RESULT_ACK");
        assert!(!h.registered());
        assert!(h.flows.on_timer_tick(Instant::now()).is_empty());
        acknowledge(&actions[0]);
        let actions = h.flows.on_timer_tick(Instant::now());
        assert_eq!(complete_accept(&mut h, &actions[0]).dck.as_ref().unwrap().key, [0x88; 10]);
    }

    #[test]
    fn test_unacknowledged_result_expires() {
        use tetra_saps::TxState;

        for delivery in [TxState::Pending, TxState::Transmitted, TxState::Lost, TxState::Discarded] {
            let mut h = Harness::new();
            let ms = h.challenged();
            let actions = h
                .flows
                .on_u_authentication_response(ISSI, 2, response(ms.res1().0, None), Some(&mut h.queries));
            let reporter = result_reporter(&actions[0]);
            match delivery {
                TxState::Pending => {}
                TxState::Transmitted => reporter.mark_transmitted(),
                TxState::Lost => {
                    reporter.mark_transmitted();
                    reporter.mark_lost();
                }
                TxState::Discarded => reporter.mark_discarded(),
                TxState::Acknowledged => unreachable!(),
            }
            assert!(h.flows.on_timer_tick(Instant::now()).is_empty());
            let expired = h.flows.on_timer_tick(Instant::now() + T354);
            expect_reject(&expired[0], RejectCause::AuthenticationFailure);
            assert!(!h.registered());
            if delivery == TxState::Transmitted {
                reporter.mark_acknowledged();
                assert!(
                    h.flows.on_timer_tick(Instant::now()).is_empty(),
                    "late ACK must not resurrect a failed flow"
                );
                assert!(!h.registered());
            }
        }
    }

    /// Authenticate a class 3 MS up to sending the location accept, without activating its key.
    fn pending_location_accept(h: &mut Harness) -> Box<PendingRegistration> {
        let ms = h.challenged_for(demand(Some(class3_params())));
        let actions = h
            .flows
            .on_u_authentication_response(ISSI, 2, response(ms.res1().0, None), Some(&mut h.queries));
        acknowledge(&actions[0]);
        let action = h.flows.on_timer_tick(Instant::now()).remove(0);
        let AuthFlowAction::SendLocationAccept(pending) = action else {
            panic!("expected location accept")
        };
        assert!(pending.dck.is_some());
        assert!(!h.registered());
        pending
    }

    #[test]
    fn test_unacknowledged_location_accept_discards_pending_key() {
        tetra_crypto::require_aie!(Tea2);
        use tetra_saps::TxState;

        for delivery in [TxState::Pending, TxState::Transmitted, TxState::Lost, TxState::Discarded] {
            let mut h = Harness::class3_cell();
            let pending = pending_location_accept(&mut h);
            let reporter = &pending.tx_reporter;
            match delivery {
                TxState::Pending => {}
                TxState::Transmitted => reporter.mark_transmitted(),
                TxState::Lost => {
                    reporter.mark_transmitted();
                    reporter.mark_lost();
                }
                TxState::Discarded => reporter.mark_discarded(),
                TxState::Acknowledged => unreachable!(),
            }
            assert!(h.flows.on_timer_tick(Instant::now()).is_empty());
            assert!(!h.registered());
            let expired = h.flows.on_timer_tick(Instant::now() + LOCATION_ACCEPT_ACK_TIMEOUT);
            expect_reject(&expired[0], RejectCause::NetworkFailure);
            assert!(h.flows.flows.is_empty());
            assert!(!h.registered());
            if delivery == TxState::Transmitted {
                reporter.mark_acknowledged();
                assert!(h.flows.on_timer_tick(Instant::now()).is_empty());
                assert!(!h.registered(), "a late ACK must not install the expired key");
            }
        }
    }

    #[test]
    fn test_abandoned_location_accept_ignores_late_ack() {
        tetra_crypto::require_aie!(Tea2);
        for detach in [false, true] {
            let mut h = Harness::class3_cell();
            let pending = pending_location_accept(&mut h);
            pending.tx_reporter.mark_transmitted();
            if detach {
                h.flows.on_u_itsi_detach(ISSI);
            } else {
                h.demand(demand(Some(class3_params())));
            }
            pending.tx_reporter.mark_acknowledged();
            assert!(h.flows.on_timer_tick(Instant::now()).is_empty());
            assert!(!h.registered(), "a stale accept ACK must not install its key");
            if detach {
                assert!(h.flows.flows.is_empty());
            } else {
                assert_eq!(h.state_name(), "WAIT_FOR_AUC");
            }
        }
    }

    #[test]
    fn test_secure_mode_incorrect_res1() {
        let mut h = Harness::new();
        h.auc_authorizes(Some(AuthData::Secure {
            rs: [1; 10],
            rand1: [2; 10],
        }));
        h.flows
            .on_u_authentication_response(ISSI, 2, response(0, None), Some(&mut h.queries));
        let handle = h.query_rx.try_recv().unwrap().get_handle();

        let actions = h.auc_answers(NetcomResponse::AuthVerifyMsResponse {
            handle,
            ms_authenticated: false,
            res2: None,
            dck: None,
        });
        assert!(!expect_result(&actions[0]).result1);
        expect_reject(&actions[1], RejectCause::AuthenticationFailure);
    }

    #[test]
    fn test_class3_cell_accepts_class1_ms_without_authentication() {
        let mut h = Harness::class3_cell();
        let actions = h.auc_authorizes(None);
        complete_accept(&mut h, &actions[0]);
        assert_eq!(h.state.with_subscribers(|s| s.get_subscriber(ISSI).unwrap().get_cipher()), None);
    }

    #[test]
    fn test_supported_ciphers_are_stored_after_ack() {
        tetra_crypto::require_aie!(Tea1, Tea2, Tea3);
        for (ksg_number, cipher) in [(0, AieAlg::Tea1), (1, AieAlg::Tea2), (2, AieAlg::Tea3)] {
            let mut h = Harness::class3_cell();
            let mut cp = class3_params();
            cp.ksg_number = ksg_number;
            let ms = h.challenged_for(demand(Some(cp)));
            assert_eq!(h.flows.flows[&ISSI].cipher, Some(cipher));
            let actions = h
                .flows
                .on_u_authentication_response(ISSI, 2, response(ms.res1().0, None), Some(&mut h.queries));
            assert!(h.flows.on_timer_tick(Instant::now()).is_empty());
            assert!(!h.registered());
            acknowledge(&actions[0]);
            finish_authentication(&mut h);
            assert_eq!(
                h.state.with_subscribers(|s| s.get_subscriber(ISSI).unwrap().get_cipher()),
                Some(cipher)
            );
        }
    }

    #[test]
    fn test_unsupported_ksg_rejected_before_authentication_with_preferred_parameters() {
        for ksg_number in 3..=15 {
            let mut h = Harness::class3_cell();
            let mut cp = class3_params();
            cp.ksg_number = ksg_number;
            cp.tm_sck_otar = Some(true);
            cp.dm_sck_otar = Some(true);
            cp.gck_otar = Some(true);
            cp.security_information_protocol_support = Some(true);
            cp.sck_otar_for_setb = Some(true);
            let mut request = demand(Some(cp));
            request.address_extension = Some(0x123456);
            let actions = h.flows.on_u_location_update_demand(ISSI, 1, request, Some(&mut h.queries));
            expect_reject(&actions[0], RejectCause::IdentifiedCipherKsgNotSupported);
            assert!(h.query_rx.try_recv().is_err(), "must negotiate before contacting the AuC");
            assert!(!h.registered());

            let AuthFlowAction::Reject(rejected) = &actions[0] else {
                unreachable!()
            };
            let mut buf = BitBuffer::new_autoexpand(64);
            rejected.pdu.to_bitbuf(&mut buf).unwrap();
            buf.seek(0);
            let pdu = DLocationUpdateReject::from_bitbuf(&mut buf).unwrap();
            assert_eq!(pdu.reject_cause, RejectCause::IdentifiedCipherKsgNotSupported);
            assert!(pdu.cipher_control);
            assert_eq!(pdu.address_extension, Some(0x123456));
            let cp = pdu.ciphering_parameters.unwrap();
            assert_eq!(cp.ksg_number, 1, "propose TEA2");
            assert!(cp.sck_number.is_none(), "propose class 3");
            assert_eq!(cp.tm_sck_otar, Some(false));
            assert_eq!(cp.dm_sck_otar, Some(false));
            assert_eq!(cp.gck_otar, Some(false));
            assert_eq!(cp.security_information_protocol_support, Some(false));
            assert_eq!(cp.sck_otar_for_setb, Some(false));
        }
    }

    #[test]
    fn test_restricted_cipher_negotiation() {
        tetra_crypto::require_aie!(Tea1, Tea2, Tea3);
        for allowed in [AieAlg::Tea1, AieAlg::Tea2, AieAlg::Tea3] {
            for ksg_number in 0..=15 {
                let mut h = Harness::class3_cell();
                h.flows = AuthFlows::new(h.state.clone(), vec![allowed]);
                let mut cp = class3_params();
                cp.ksg_number = ksg_number;
                if ksg_number == allowed.to_pdu_ksg_number() {
                    let ms = h.challenged_for(demand(Some(cp)));
                    let actions = h
                        .flows
                        .on_u_authentication_response(ISSI, 2, response(ms.res1().0, None), Some(&mut h.queries));
                    acknowledge(&actions[0]);
                    finish_authentication(&mut h);
                    assert_eq!(
                        h.state.with_subscribers(|s| s.get_subscriber(ISSI).unwrap().get_cipher()),
                        Some(allowed)
                    );
                } else {
                    let actions = h.flows.on_u_location_update_demand(ISSI, 1, demand(Some(cp)), Some(&mut h.queries));
                    assert_eq!(actions.len(), 1);
                    expect_reject(&actions[0], RejectCause::IdentifiedCipherKsgNotSupported);
                    assert!(h.query_rx.try_recv().is_err(), "must reject before contacting the AuC");
                    assert!(!h.registered());

                    let AuthFlowAction::Reject(rejected) = &actions[0] else {
                        unreachable!()
                    };
                    let mut buf = BitBuffer::new_autoexpand(64);
                    rejected.pdu.to_bitbuf(&mut buf).unwrap();
                    buf.seek(0);
                    let pdu = DLocationUpdateReject::from_bitbuf(&mut buf).unwrap();
                    assert!(pdu.cipher_control);
                    let cp = pdu.ciphering_parameters.unwrap();
                    assert_eq!(cp.ksg_number, allowed.to_pdu_ksg_number());
                    assert!(cp.sck_number.is_none(), "propose class 3");
                }
            }
        }
    }

    #[test]
    fn test_only_enabled_ciphers_negotiated() {
        tetra_crypto::require_aie!(Tea1, Tea2, Tea3);
        let enabled = [AieAlg::Tea1, AieAlg::Tea3];
        for alg in [AieAlg::Tea1, AieAlg::Tea2, AieAlg::Tea3] {
            let mut h = Harness::class3_cell();
            h.flows = AuthFlows::new(h.state.clone(), enabled.to_vec());
            let mut cp = class3_params();
            cp.ksg_number = alg.to_pdu_ksg_number();
            if enabled.contains(&alg) {
                h.challenged_for(demand(Some(cp)));
                assert_eq!(h.flows.flows[&ISSI].cipher, Some(alg));
                continue;
            }
            let actions = h.flows.on_u_location_update_demand(ISSI, 1, demand(Some(cp)), Some(&mut h.queries));
            expect_reject(&actions[0], RejectCause::IdentifiedCipherKsgNotSupported);
            let AuthFlowAction::Reject(rejected) = &actions[0] else {
                unreachable!()
            };
            let suggested = rejected.pdu.ciphering_parameters.as_ref().unwrap().ksg_number;
            assert_eq!(suggested, AieAlg::Tea3.to_pdu_ksg_number(), "suggest TEA3 without TEA2");
        }
    }

    #[test]
    fn test_incompatible_security_classes_rejected() {
        let mut h = Harness::new();
        let actions = h
            .flows
            .on_u_location_update_demand(ISSI, 1, demand(Some(class3_params())), Some(&mut h.queries));
        expect_reject(&actions[0], RejectCause::NoCipherKsg);
        let AuthFlowAction::Reject(rejected) = &actions[0] else {
            unreachable!()
        };
        assert!(!rejected.pdu.cipher_control);
        assert!(rejected.pdu.ciphering_parameters.is_none());
        assert!(h.query_rx.try_recv().is_err());

        let mut h = Harness::class3_cell();
        let cp = CipheringParameters {
            ksg_number: 1,
            sck_number: Some(7),
            tm_sck_otar: None,
            dm_sck_otar: None,
            gck_otar: None,
            security_information_protocol_support: None,
            sck_otar_for_setb: None,
        };
        let actions = h.flows.on_u_location_update_demand(ISSI, 1, demand(Some(cp)), Some(&mut h.queries));
        expect_reject(&actions[0], RejectCause::RequestedCipherKeyTypeNotAvailable);
        let AuthFlowAction::Reject(rejected) = &actions[0] else {
            unreachable!()
        };
        assert!(rejected.pdu.cipher_control);
        assert!(rejected.pdu.ciphering_parameters.as_ref().unwrap().sck_number.is_none());
        assert!(h.query_rx.try_recv().is_err());
    }

    #[test]
    fn test_class3_ms_accepted_without_authentication_is_aborted() {
        tetra_crypto::require_aie!(Tea2);
        let mut h = Harness::class3_cell();
        let handle = h.demand(demand(Some(class3_params())));
        let actions = h.auc_answers(NetcomResponse::AuthAuthorizeMs {
            handle,
            is_authorized: true,
            auth_data: None,
        });
        expect_reject(&actions[0], RejectCause::NetworkFailure);
        assert!(!h.registered());
    }

    #[test]
    fn test_registration_stays_live_until_reauthentication_concludes() {
        tetra_crypto::require_aie!(Tea2, Tea3);
        let mut h = Harness::class3_cell();
        let old_key = [0xA5; 10];
        h.state.with_subscribers(|s| {
            s.register(ISSI, Some(Dck { issi: ISSI, key: old_key }), Some(AieAlg::Tea2));
            s.group_attach(ISSI, 100);
        });

        let mut cp = class3_params();
        cp.ksg_number = 2;
        let ms = h.challenged_for(demand(Some(cp)));
        assert!(h.registered(), "existing registration stays live meanwhile");

        let actions = h
            .flows
            .on_u_authentication_response(ISSI, 2, response(ms.res1().0, None), Some(&mut h.queries));
        assert!(h.flows.on_timer_tick(Instant::now()).is_empty());
        assert_eq!(
            h.state.with_subscribers(|s| s.get_subscriber(ISSI).unwrap().get_dck().unwrap().key),
            old_key
        );
        assert_eq!(
            h.state.with_subscribers(|s| s.get_subscriber(ISSI).unwrap().get_cipher()),
            Some(AieAlg::Tea2)
        );
        // The acknowledged D-AUTHENTICATION RESULT is the last result PDU: both sides switch now, so the
        // accept is sent under the new DCK (TS 100 392-7 clause 4.5.5.1)
        acknowledge(&actions[0]);
        let actions = h.flows.on_timer_tick(Instant::now());
        assert_eq!(
            h.state.with_subscribers(|s| s.get_subscriber(ISSI).unwrap().get_dck().unwrap().key),
            ms.res1().1
        );
        assert_eq!(
            h.state.with_subscribers(|s| s.get_subscriber(ISSI).unwrap().get_cipher()),
            Some(AieAlg::Tea3)
        );
        let accepted = complete_accept(&mut h, &actions[0]);
        assert!(!accepted.newly_registered);
        assert_eq!(
            h.state.with_subscribers(|s| s.get_subscriber(ISSI).unwrap().get_dck().unwrap().key),
            ms.res1().1
        );
        assert_eq!(
            h.state.with_subscribers(|s| s.get_subscriber(ISSI).unwrap().get_cipher()),
            Some(AieAlg::Tea3)
        );
        assert_eq!(h.state.with_subscribers(|s| s.get_attached_groups(ISSI)), Some([100].into()));

        // A later class 1 registration must clear the previously negotiated cipher.
        let actions = h.flows.on_u_location_update_demand(ISSI, 4, demand(None), None);
        complete_accept(&mut h, &actions[0]);
        assert_eq!(h.state.with_subscribers(|s| s.get_subscriber(ISSI).unwrap().get_cipher()), None);
    }

    #[test]
    fn test_mutual_reauthentication_switches_dck_after_accept_transmission() {
        tetra_crypto::require_aie!(Tea3);
        // Reproduces a re-registration of an encrypted MS: it switches DCK on receipt of our acknowledgement
        // of its U-AUTHENTICATION RESULT, which the accept carries (TS 100 392-7 clause 4.5.5.1)
        let mut h = Harness::class3_cell();
        let old_key = [0xA5; 10];
        h.state
            .with_subscribers(|s| s.register(ISSI, Some(Dck { issi: ISSI, key: old_key }), Some(AieAlg::Tea3)));
        let dck = |h: &Harness| h.state.with_subscribers(|s| s.get_subscriber(ISSI).unwrap().get_dck().unwrap().key);

        let ms = h.challenged_for(demand(Some(class3_params())));
        let (res1, dck1) = ms.res1();
        let rand2 = [0x5A; 10];
        let actions = h
            .flows
            .on_u_authentication_response(ISSI, 2, response(res1, Some(rand2)), Some(&mut h.queries));
        acknowledge(&actions[0]);
        assert!(h.flows.on_timer_tick(Instant::now()).is_empty());
        assert_eq!(dck(&h), old_key, "old DCK retained throughout the authentication");

        let actions = h.flows.on_u_authentication_result(ISSI, 3, result(true));
        let AuthFlowAction::SendLocationAccept(pending) = &actions[0] else {
            panic!("expected location accept")
        };
        assert!(h.flows.on_timer_tick(Instant::now()).is_empty());
        assert_eq!(dck(&h), old_key, "accept carrying the acknowledgement is sent under the old DCK");

        pending.tx_reporter.mark_transmitted();
        assert!(h.flows.on_timer_tick(Instant::now()).is_empty());
        let new_key = taa1::tb4(&dck1, &taa1::ta22(&ms.ksp, &rand2).1);
        assert_eq!(dck(&h), new_key, "MS acknowledges the accept under the new DCK");

        pending.tx_reporter.mark_acknowledged();
        let actions = h.flows.on_timer_tick(Instant::now());
        assert!(!expect_accept(&actions[0]).newly_registered);
        assert_eq!(dck(&h), new_key);
    }

    #[test]
    fn test_detach_ignores_late_result_ack() {
        let mut h = Harness::new();
        let ms = h.challenged();
        let actions = h
            .flows
            .on_u_authentication_response(ISSI, 2, response(ms.res1().0, None), Some(&mut h.queries));
        assert_eq!(h.state_name(), "WAIT_FOR_RESULT_ACK");

        h.flows.on_u_itsi_detach(ISSI);
        acknowledge(&actions[0]);
        assert!(h.flows.on_timer_tick(Instant::now() + T354).is_empty());
        assert!(!h.registered());
        assert!(h.flows.flows.is_empty());
    }

    #[test]
    fn test_new_demand_abandons_pending_flow() {
        let mut h = Harness::new();
        let old_handle = h.demand(demand(None));
        let new_handle = h.demand(demand(None));
        assert_ne!(old_handle, new_handle);

        let late = NetcomResponse::AuthAuthorizeMs {
            handle: old_handle,
            is_authorized: true,
            auth_data: None,
        };
        assert!(h.auc_answers(late).is_empty());
        assert_eq!(h.state_name(), "WAIT_FOR_AUC");
    }
}
