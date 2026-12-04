use std::time::{Duration, Instant};

use crate::netcom::datastores;
use crate::netcom::entity::NetcomEntityLink;
use crate::{MessageQueue, TetraEntityTrait, net_brew};
use tetra_config::bluestation_bs::{SharedConfig, StackState};
use tetra_core::tetra_entities::TetraEntity;
use tetra_core::{BitBuffer, SecurityClass, TdmaTime, TetraAddress, assert_warn, unimplemented_log};
use tetra_crypto::components::aie::keys::Dck;
use tetra_crypto::components::auth::funcs::class3_build_authentication_downlink;
use tetra_netcom::common::error::NetErrorType;
use tetra_netcom::protocols::netcom::NetcomServiceUsage;
use tetra_netcom::protocols::netcom::{request::NetcomRequest, response::NetcomResponse};
use tetra_pdus::mm::fields::authentication_downlink::AuthenticationDownlink;
use tetra_saps::control::subscriber::MmSubscriberEvent;
use tetra_saps::lmm::{LmmMleUnitdataReq, LmmMleUnregisteredInd};
use tetra_saps::{Layer2Service, Sap, SapMsg, SapMsgInner, TxReporter};

use crate::mm::components::auth_flow::{
    AcceptedRegistration, AuthFlowAction, AuthFlows, PendingRegistration, build_reject, proposed_security_class,
};
use crate::mm::components::client_state::MmClientMgr;
use crate::mm::components::not_supported::make_ul_mm_pdu_function_not_supported;
use crate::mm::components::queries::{MmQueries, QueryOwner};
use tetra_pdus::mm::enums::energy_saving_mode::EnergySavingMode;
use tetra_pdus::mm::enums::location_update_type::LocationUpdateType;
use tetra_pdus::mm::enums::mm_pdu_type_ul::MmPduTypeUl;
use tetra_pdus::mm::enums::reject_cause::RejectCause;
use tetra_pdus::mm::enums::status_downlink::StatusDownlink;
use tetra_pdus::mm::enums::status_uplink::StatusUplink;
use tetra_pdus::mm::fields::energy_saving_information::EnergySavingInformation;
use tetra_pdus::mm::fields::group_identity_attachment::GroupIdentityAttachment;
use tetra_pdus::mm::fields::group_identity_downlink::GroupIdentityDownlink;
use tetra_pdus::mm::fields::group_identity_location_accept::GroupIdentityLocationAccept;
use tetra_pdus::mm::fields::group_identity_uplink::GroupIdentityUplink;
use tetra_pdus::mm::pdus::d_attach_detach_group_identity_acknowledgement::DAttachDetachGroupIdentityAcknowledgement;
use tetra_pdus::mm::pdus::d_location_update_command::DLocationUpdateCommand;
use tetra_pdus::mm::pdus::d_location_update_reject::DLocationUpdateReject;
use tetra_pdus::mm::pdus::d_mm_status::DMmStatus;
use tetra_pdus::mm::pdus::u_attach_detach_group_identity::UAttachDetachGroupIdentity;
use tetra_pdus::mm::pdus::u_itsi_detach::UItsiDetach;
use tetra_pdus::mm::pdus::u_location_update_demand::ULocationUpdateDemand;
use tetra_pdus::mm::pdus::u_mm_status::UMmStatus;

/// The MM entity of the base station.
///
/// - **Registration.** On U-LOCATION UPDATE DEMAND, it asks the authentication centre in the
///   subscriber service whether to accept the MS, and authenticates it as the answer requires;
///   see [`auth_flow`](super::components::auth_flow). Without a Netcom link, it accepts every
///   registration. An accepted MS is added to the shared subscriber store. U-ITSI DETACH removes
///   it.
/// - **Group attachment.** U-ATTACH/DETACH GROUP IDENTITY attaches and detaches the requested
///   groups.
/// - **Energy saving mode.** It answers a requested mode change with StayAlive.
///
/// It reports registrations and group changes to CMCE, and to Brew for the addresses Brew routes.
/// At startup it retrieves those of the group store, the CCKs and the subscriber store that were
/// not retrieved before the stack started, from the Netcom endpoints configured to serve them. It
/// retries as long as no endpoint answers. Over Netcom, it answers `GetMsStates` and sends
/// `MsState` telemetry.
pub struct MmBs {
    config: SharedConfig,
    state: StackState,
    control: Option<MmQueries>,
    clients: MmClientMgr,
    auth: AuthFlows,
    /// When to (re)request the group store; None if not needed or already requested
    group_store_due: Option<Instant>,
    /// When to (re)request the CCKs; None if not needed or already requested
    ccks_due: Option<Instant>,
    /// When to (re)request the subscriber store; None if not needed or already requested
    subscriber_store_due: Option<Instant>,
}

/// Delay before retrying a boot retrieval that failed because no endpoint could answer
const RETRIEVAL_RETRY_INTERVAL: Duration = Duration::from_secs(5);

/// Time to retrieve `what` at boot: if not `retrieved` already, and a netcom endpoint serves it for `usage`
fn boot_retrieval(config: &SharedConfig, has_control: bool, usage: NetcomServiceUsage, what: &str, retrieved: bool) -> Option<Instant> {
    if retrieved {
        tracing::info!("MM {}: retrieved at startup", what);
        return None;
    }
    let served = has_control && datastores::is_served(config, usage);
    if served {
        tracing::info!("MM {}: retrieving from subscriber service", what);
    } else {
        tracing::info!("MM {}: not retrieved (no [[netcom]] endpoint with usage {:?})", what, usage);
    }
    served.then(Instant::now)
}

/// Time to retry a failed boot retrieval of `what`, None if `error` is permanent
fn retrieval_retry(now: Instant, what: &str, error: NetErrorType) -> Option<Instant> {
    match error {
        NetErrorType::Unavailable(_) | NetErrorType::Timeout => {
            tracing::debug!(
                "{} retrieval failed: {}, retrying in {:?}",
                what,
                error.description(),
                RETRIEVAL_RETRY_INTERVAL
            );
            Some(now + RETRIEVAL_RETRY_INTERVAL)
        }
        error => {
            tracing::warn!("{} retrieval failed: {}", what, error.description());
            None
        }
    }
}

impl MmBs {
    pub fn new(config: SharedConfig, state: StackState, control: Option<NetcomEntityLink>) -> Self {
        // Without a control link there is no authentication centre to ask, so
        // every registration is accepted.
        tracing::info!(
            "MM subscriber authorization: {}",
            if control.is_some() {
                "authentication centre"
            } else {
                "accept all (no control link)"
            }
        );

        let clients = MmClientMgr::new(state.clone(), control.as_ref().map(|c| c.telemetry_sink()));
        let auth = AuthFlows::new(
            state.clone(),
            config.config().security.aie_enabled_algs.clone(),
            config.config().cell.allow_subscriber_service_unavailable,
        );
        let has_control = control.is_some();
        let groups_retrieved = state.with_groups(|g| g.is_some());
        let ccks_retrieved = state.with_crypto_state(|cs| cs.ccks_retrieved());
        let subscribers_retrieved = state.with_full_subscriber_db(|db| db.is_some());
        let group_store_due = boot_retrieval(
            &config,
            has_control,
            NetcomServiceUsage::GroupStoreQuery,
            "group store",
            groups_retrieved,
        );
        let ccks_due = boot_retrieval(&config, has_control, NetcomServiceUsage::CckQuery, "CCKs", ccks_retrieved);
        let subscriber_store_due = boot_retrieval(
            &config,
            has_control,
            NetcomServiceUsage::SubscriberStoreQuery,
            "subscriber store",
            subscribers_retrieved,
        );
        Self {
            config,
            state,
            control: control.map(MmQueries::new),
            clients,
            auth,
            group_store_due,
            ccks_due,
            subscriber_store_due,
        }
    }

    /// Requests the group store, CCKs and subscriber store when due. The netcom broker answers with an error while no
    /// endpoint is connected, which may be the case at boot, so they are retried until answered.
    fn poll_retrievals(&mut self, now: Instant) {
        let Some(queries) = &mut self.control else {
            return;
        };
        if self.group_store_due.is_some_and(|due| now >= due) {
            tracing::debug!("requesting group store");
            queries.send(QueryOwner::GroupStore, |handle| NetcomRequest::GetGroupStore { handle });
            self.group_store_due = None;
        }
        if self.ccks_due.is_some_and(|due| now >= due) {
            tracing::debug!("requesting CCKs");
            queries.send(QueryOwner::Ccks, |handle| NetcomRequest::GetCcks { handle });
            self.ccks_due = None;
        }
        if self.subscriber_store_due.is_some_and(|due| now >= due) {
            tracing::debug!("requesting subscriber store");
            queries.send(QueryOwner::SubscriberStore, |handle| NetcomRequest::GetSubscribers { handle });
            self.subscriber_store_due = None;
        }
    }

    fn on_group_store_response(&mut self, now: Instant, response: NetcomResponse) {
        match response {
            NetcomResponse::GroupStore { groups, .. } => datastores::store_groups(&self.state, groups),
            NetcomResponse::Error { error, .. } => self.group_store_due = retrieval_retry(now, "group store", error),
            other => tracing::warn!("unexpected group store response {:?}", other),
        }
    }

    fn on_ccks_response(&mut self, now: Instant, ts: TdmaTime, response: NetcomResponse) {
        match response {
            NetcomResponse::Ccks { ccks, .. } => datastores::store_ccks(&self.state, ccks, ts),
            NetcomResponse::Error { error, .. } => self.ccks_due = retrieval_retry(now, "CCKs", error),
            other => tracing::warn!("unexpected CCKs response {:?}", other),
        }
    }

    fn on_subscriber_store_response(&mut self, now: Instant, response: NetcomResponse) {
        match response {
            NetcomResponse::Subscribers { subscribers, .. } => datastores::store_subscribers(&self.state, subscribers),
            NetcomResponse::Error { error, .. } => self.subscriber_store_due = retrieval_retry(now, "subscriber store", error),
            other => tracing::warn!("unexpected subscriber store response {:?}", other),
        }
    }

    fn emit_subscriber_event(&self, queue: &mut MessageQueue, event: MmSubscriberEvent) {
        tracing::trace!("emitting subscriber event {:?}", event);

        // Brew only hears about what it can route. Register/Deregister go out even when the
        // subscriber holds no groups; the Brew worker decides between REGISTER and REREGISTER
        // from its own state. Group events only go out for brew-routable groups.
        if net_brew::is_active(&self.config) {
            let routable_groups = |groups: &[u32]| {
                groups
                    .iter()
                    .filter(|gssi| net_brew::is_brew_gssi_routable(&self.config, **gssi))
                    .copied()
                    .collect::<Vec<u32>>()
            };
            let brew_event = match &event {
                MmSubscriberEvent::Register { issi } | MmSubscriberEvent::Deregister { issi } => {
                    net_brew::is_brew_issi_routable(&self.config, *issi).then(|| event.clone())
                }
                MmSubscriberEvent::Affiliate { issi, groups } => {
                    let groups = routable_groups(groups);
                    (!groups.is_empty()).then_some(MmSubscriberEvent::Affiliate { issi: *issi, groups })
                }
                MmSubscriberEvent::Deaffiliate { issi, groups } => {
                    let groups = routable_groups(groups);
                    (!groups.is_empty()).then_some(MmSubscriberEvent::Deaffiliate { issi: *issi, groups })
                }
            };
            if let Some(brew_event) = brew_event {
                queue.push_back(SapMsg {
                    sap: Sap::Control,
                    src: TetraEntity::Mm,
                    dest: TetraEntity::Brew,
                    msg: SapMsgInner::MmSubscriberEvent(brew_event),
                });
            }
        }

        // CMCE sees every subscriber on the cell, unfiltered.
        queue.push_back(SapMsg {
            sap: Sap::Control,
            src: TetraEntity::Mm,
            dest: TetraEntity::Cmce,
            msg: SapMsgInner::MmSubscriberEvent(event),
        });
    }

    fn rx_u_itsi_detach(&mut self, queue: &mut MessageQueue, mut message: SapMsg) {
        tracing::trace!("rx_u_itsi_detach");
        let SapMsgInner::LmmMleUnitdataInd(prim) = &mut message.msg else {
            panic!()
        };

        let pdu = match UItsiDetach::from_bitbuf(&mut prim.sdu) {
            Ok(pdu) => {
                tracing::debug!("<- {:?}", pdu);
                pdu
            }
            Err(e) => {
                tracing::warn!("Failed parsing UItsiDetach: {:?} {}", e, prim.sdu.dump_bin());
                return;
            }
        };

        // Check if we can satisfy this request, print unsupported stuff
        if !Self::feature_check_u_itsi_detach(&pdu) {
            tracing::error!("Unsupported critical features in UItsiDetach");
            return;
        }

        let ssi = prim.received_address.ssi;
        self.auth.on_u_itsi_detach(ssi);
        if !self.drop_subscriber(queue, ssi) {
            tracing::warn!("Received UItsiDetach for unknown client with SSI: {}", ssi);
        }
    }

    fn rx_u_location_update_demand(&mut self, queue: &mut MessageQueue, mut message: SapMsg) {
        tracing::trace!("rx_location_update_demand");
        let SapMsgInner::LmmMleUnitdataInd(prim) = &mut message.msg else {
            panic!()
        };

        let pdu = match ULocationUpdateDemand::from_bitbuf(&mut prim.sdu) {
            Ok(pdu) => {
                tracing::debug!("<- {:?}", pdu);
                pdu
            }
            Err(e) => {
                tracing::warn!("Failed parsing ULocationUpdateDemand: {:?} {}", e, prim.sdu.dump_bin());
                return;
            }
        };

        // Migration not supported: ETSI 16.4.1.1 case b) requires identity exchange via
        // D-LOCATION-UPDATE-PROCEEDING which we don't implement. Reject with cause
        // "Migration not supported" (12, Table 16.81) so the MS can act on it.
        if pdu.location_update_type == LocationUpdateType::MigratingLocationUpdating
            || pdu.location_update_type == LocationUpdateType::ServiceRestorationMigratingLocationUpdating
        {
            tracing::warn!(
                "Rejecting migration request from SSI {}: {}",
                prim.received_address.ssi,
                pdu.location_update_type
            );
            let reject = build_reject(&pdu, RejectCause::MigrationNotSupported);
            Self::send_d_location_update_reject(queue, prim.received_address.ssi, prim.handle, reject);
            return;
        }

        // Check if we can satisfy this request, print unsupported stuff
        if !Self::feature_check_u_location_update_demand(&pdu) {
            tracing::error!("Unsupported critical features in ULocationUpdateDemand");
            return;
        }

        let actions = self
            .auth
            .on_u_location_update_demand(prim.received_address.ssi, prim.handle, pdu, self.control.as_mut());
        self.process_auth_actions(queue, actions);
    }

    fn rx_u_authentication(&mut self, queue: &mut MessageQueue, mut message: SapMsg) {
        tracing::trace!("rx_u_authentication");
        let SapMsgInner::LmmMleUnitdataInd(prim) = &mut message.msg else {
            panic!()
        };
        let actions = self
            .auth
            .rx_u_authentication(prim.received_address.ssi, prim.handle, &mut prim.sdu, self.control.as_mut());
        self.process_auth_actions(queue, actions);
    }

    fn process_auth_actions(&mut self, queue: &mut MessageQueue, actions: Vec<AuthFlowAction>) {
        for action in actions {
            match action {
                AuthFlowAction::SendDAuthentication {
                    issi,
                    prim_handle,
                    pdu,
                    tx_reporter,
                } => {
                    let mut sdu = BitBuffer::new_autoexpand(32);
                    pdu.to_bitbuf(&mut sdu).unwrap(); // we want to know when this happens
                    sdu.seek(0);
                    tracing::debug!("-> {} sdu {}", pdu, sdu.dump_bin());
                    Self::send_sdu(queue, issi, prim_handle, sdu, tx_reporter);
                }
                AuthFlowAction::SendLocationAccept(pending) => self.send_location_accept(queue, *pending),
                AuthFlowAction::Accept(accepted) => self.finish_registration(queue, *accepted),
                AuthFlowAction::Reject(rejected) => {
                    Self::send_d_location_update_reject(queue, rejected.issi, rejected.prim_handle, rejected.pdu);
                    if rejected.deregister {
                        // Generally, a reject does not equal dropping the subscriber
                        self.drop_subscriber(queue, rejected.issi);
                    }
                }
            }
        }
    }

    /// Build the accept using the new DCK for CCK sealing. The auth flow switches an existing
    /// AIE context to the new DCK; an MS without one gets it once this message is acknowledged.
    fn send_location_accept(&mut self, queue: &mut MessageQueue, pending: PendingRegistration) {
        let PendingRegistration {
            issi,
            prim_handle,
            demand,
            mut pdu,
            dck,
            tx_reporter,
        } = pending;

        // Always override to StayAlive: the scheduler does not track per-MS monitoring
        // patterns. EN 300 392-2 clause 16.7.1 permits the BS to allocate a different mode.
        if let Some(esm) = demand.energy_saving_mode {
            if esm != EnergySavingMode::StayAlive {
                tracing::debug!("MS {} requested energy saving mode {:?}, overriding to StayAlive", issi, esm);
            }
            pdu.energy_saving_information = Some(EnergySavingInformation {
                energy_saving_mode: EnergySavingMode::StayAlive,
                frame_number: None,
                multiframe_number: None,
            });
        }
        if let Some(gild) = &demand.group_identity_location_demand {
            pdu.group_identity_location_accept = Some(GroupIdentityLocationAccept {
                group_identity_accept_reject: 0,
                group_identity_downlink: gild.group_identity_uplink.as_ref().map(|giu| Self::accept_groups(giu)),
            });
        }
        pdu.authentication_downlink = self.build_authentication_downlink(&demand, dck.as_ref());

        let mut sdu = BitBuffer::new_autoexpand(34);
        pdu.to_bitbuf(&mut sdu).unwrap();
        sdu.seek(0);
        tracing::debug!("-> {} sdu {}", pdu, sdu.dump_bin());
        Self::send_sdu(queue, issi, prim_handle, sdu, Some(tx_reporter));
    }

    /// Apply and announce registration once D-LOCATION UPDATE ACCEPT is acknowledged.
    fn finish_registration(&mut self, queue: &mut MessageQueue, accepted: AcceptedRegistration) {
        let AcceptedRegistration {
            issi,
            prim_handle: handle,
            demand,
            newly_registered,
            ..
        } = accepted;

        self.clients.announce_registration(issi);
        if newly_registered {
            self.emit_subscriber_event(queue, MmSubscriberEvent::Register { issi });
        } else if demand.location_update_type == LocationUpdateType::ItsiAttach {
            // Attachments with lifetime "attachment for next ITSI attach required" end here
            // (EN 300 392-2 table 16.48).
            self.detach_all_groups(queue, issi);
        }
        self.clients.set_energy_saving_mode(issi, EnergySavingMode::StayAlive);

        let has_groups = demand.group_identity_location_demand.is_some();
        if let Some(gild) = &demand.group_identity_location_demand {
            // Mode 1 replaces all attachments (EN 300 392-2 table 16.49).
            if gild.group_identity_attach_detach_mode == 1 {
                self.detach_all_groups(queue, issi);
            }
            if let Some(giu) = &gild.group_identity_uplink {
                self.try_attach_detach_groups(queue, issi, giu);
            }
        }
        if let Some(ref class) = demand.class_of_ms {
            tracing::info!("MS {} class_of_ms: {}", issi, class);
            let _ = self.clients.set_class_of_ms(issi, demand.class_of_ms.clone());
        }

        // Request a full group report from an unknown returning radio after acceptance.
        if newly_registered && demand.location_update_type != LocationUpdateType::ItsiAttach && !has_groups {
            tracing::info!("Sending D-LOCATION UPDATE COMMAND to returning MS {} to request group report", issi);
            Self::send_d_location_update_command(queue, issi, handle);
        }
    }

    /// In class 3, a class 3 MS gets the CCK it requests sealed with its DCK
    /// (TS 100 392-7 clause 4.4.2.2).
    fn build_authentication_downlink(&self, demand: &ULocationUpdateDemand, dck: Option<&Dck>) -> Option<AuthenticationDownlink> {
        if proposed_security_class(demand) != SecurityClass::Class3 {
            return None;
        }
        let cck = self.state.with_crypto_state(|cs| cs.cck_get_current()).ok()?;
        // A class 3 registration in a class 3 cell is always authenticated
        class3_build_authentication_downlink(demand, &cck, dck?)
    }

    /// Deregister an MS and announce what it held.
    fn drop_subscriber(&mut self, queue: &mut MessageQueue, issi: u32) -> bool {
        let Some(client) = self.clients.deregister(issi) else {
            return false;
        };
        if !client.attached_groups.is_empty() {
            let groups: Vec<u32> = client.attached_groups.iter().copied().collect();
            self.emit_subscriber_event(queue, MmSubscriberEvent::Deaffiliate { issi, groups });
        }
        self.emit_subscriber_event(queue, MmSubscriberEvent::Deregister { issi });
        true
    }

    fn detach_all_groups(&mut self, queue: &mut MessageQueue, issi: u32) {
        let Some(groups) = self.clients.group_detach_all(issi) else {
            return;
        };
        if !groups.is_empty() {
            let groups: Vec<u32> = groups.iter().copied().collect();
            self.emit_subscriber_event(queue, MmSubscriberEvent::Deaffiliate { issi, groups });
        }
    }

    fn send_sdu(queue: &mut MessageQueue, issi: u32, handle: u32, sdu: BitBuffer, tx_reporter: Option<TxReporter>) {
        queue.push_back(SapMsg {
            sap: Sap::LmmSap,
            src: TetraEntity::Mm,
            dest: TetraEntity::Mle,
            msg: SapMsgInner::LmmMleUnitdataReq(LmmMleUnitdataReq {
                sdu,
                handle,
                address: TetraAddress::issi(issi),
                layer2service: Layer2Service::Acknowledged,
                stealing_permission: false,
                stealing_repeats_flag: false,
                aie_encryption: false,
                is_null_pdu: false,
                tx_reporter,
            }),
        });
    }

    fn rx_u_mm_status(&mut self, queue: &mut MessageQueue, mut message: SapMsg) {
        tracing::trace!("rx_u_mm_status");
        let SapMsgInner::LmmMleUnitdataInd(prim) = &mut message.msg else {
            panic!()
        };

        let pdu = match UMmStatus::from_bitbuf(&mut prim.sdu) {
            Ok(pdu) => {
                tracing::debug!("<- {:?}", pdu);
                pdu
            }
            Err(e) => {
                tracing::warn!("Failed parsing UMmStatus: {:?} {}", e, prim.sdu.dump_bin());
                return;
            }
        };

        let issi = prim.received_address.ssi;
        let handle = prim.handle;

        let mut handled = false;
        match pdu.status_uplink {
            StatusUplink::ChangeOfEnergySavingModeRequest => {
                // Parse energy saving mode from the sub-PDU payload
                let esm = if let Some(dep_info) = pdu.status_uplink_dependent_information {
                    // First 3 bits of the dependent information contain the energy saving mode
                    let dep_len = pdu.status_uplink_dependent_information_len.unwrap_or(0);
                    if dep_len >= 3 {
                        let mode_val = dep_info >> (dep_len - 3);
                        EnergySavingMode::try_from(mode_val).unwrap_or(EnergySavingMode::StayAlive)
                    } else {
                        EnergySavingMode::StayAlive
                    }
                } else {
                    EnergySavingMode::StayAlive
                };

                if esm != EnergySavingMode::StayAlive {
                    tracing::info!(
                        "MS {} requested energy saving mode change to {:?}, overriding to StayAlive",
                        issi,
                        esm
                    );
                } else {
                    tracing::info!("MS {} energy saving mode change request: StayAlive", issi);
                }

                // Store StayAlive (see clause 16.7.1 NOTE 1)
                // Respond with StayAlive
                let chosen_esm = EnergySavingMode::StayAlive;
                self.clients.set_energy_saving_mode(issi, chosen_esm);
                let esi = EnergySavingInformation {
                    energy_saving_mode: chosen_esm,
                    frame_number: None,
                    multiframe_number: None,
                };
                Self::send_d_mm_status_energy_saving(queue, issi, handle, esi);
                handled = true;
            }
            StatusUplink::ChangeOfEnergySavingModeResponse => {
                // MS confirming a BS-initiated change
                let esm = if let Some(dep_info) = pdu.status_uplink_dependent_information {
                    let dep_len = pdu.status_uplink_dependent_information_len.unwrap_or(0);
                    if dep_len >= 3 {
                        // TODO FIXME we basically accept a non-prompted modechange if a misbehaving MS sends this "response"
                        let mode_val = dep_info >> (dep_len - 3);
                        EnergySavingMode::try_from(mode_val).unwrap_or(EnergySavingMode::StayAlive)
                    } else {
                        EnergySavingMode::StayAlive
                    }
                } else {
                    EnergySavingMode::StayAlive
                };

                tracing::info!("MS {} energy saving mode change response: {:?}", issi, esm);
                let _ = self.clients.set_energy_saving_mode(issi, esm);
                handled = true;
            }
            StatusUplink::DualWatchModeRequest
            | StatusUplink::TerminatingDualWatchModeRequest
            | StatusUplink::ChangeOfDualWatchModeResponse
            | StatusUplink::StartOfDirectModeOperation
            | StatusUplink::MsFrequencyBandsInformation
            | StatusUplink::RequestToStartDmGatewayOperation
            | StatusUplink::RequestToContinuedmGatewayOperation
            | StatusUplink::RequestToStopDmGatewayOperation
            | StatusUplink::RequestToAddDmMsAddresses
            | StatusUplink::RequestToRemoveDmMsAddresses
            | StatusUplink::RequestToReplaceDmMsAddresses
            | StatusUplink::AcceptanceToRemovalOfDmMsAddresses
            | StatusUplink::AcceptanceToChangeRegistrationLabel
            | StatusUplink::AcceptanceToStopDmGatewayOperation => {
                unimplemented_log!("{:?}", pdu.status_uplink)
            }
            _ => {
                assert_warn!(false, "Unrecognized UMmStatus type {:?}", pdu.status_uplink);
            }
        }

        if !handled {
            // A fairly untested, best-effort way of sending a PDU not supported error back
            // Note that an MS is not required to really do anything with this message.
            let (sapmsg, debug_str) = make_ul_mm_pdu_function_not_supported(
                handle,
                MmPduTypeUl::UMmStatus,
                Some((6, pdu.status_uplink.into())),
                prim.received_address,
            );
            tracing::debug!("-> {}", debug_str);
            queue.push_back(sapmsg);
        }
    }

    fn rx_u_attach_detach_group_identity(&mut self, queue: &mut MessageQueue, mut message: SapMsg) {
        tracing::trace!("rx_u_attach_detach_group_identity");
        let SapMsgInner::LmmMleUnitdataInd(prim) = &mut message.msg else {
            panic!()
        };

        let issi = prim.received_address.ssi;

        let pdu = match UAttachDetachGroupIdentity::from_bitbuf(&mut prim.sdu) {
            Ok(pdu) => {
                tracing::debug!("<- {:?}", pdu);
                pdu
            }
            Err(e) => {
                tracing::warn!("Failed parsing UAttachDetachGroupIdentity: {:?} {}", e, prim.sdu.dump_bin());
                return;
            }
        };

        // Check if we can satisfy this request, print unsupported stuff
        if !Self::feature_check_u_attach_detach_group_identity(&pdu) {
            tracing::error!("Unsupported features in UAttachDetachGroupIdentity");
            return;
        }

        // If group_identity_attach_detach_mode == 1, we first detach all groups. MLE only passes
        // this PDU on from registered MSes.
        if pdu.group_identity_attach_detach_mode == true {
            self.detach_all_groups(queue, issi);
        } else {
            tracing::warn!("unimplemented attach/detach mode");
        }

        // Try to attach to requested groups, and retrieve list of accepted GroupIdentityDownlink elements
        // We can unwrap since we did compat check earlier
        let accepted_gid = self.try_attach_detach_groups(queue, issi, &pdu.group_identity_uplink.unwrap());

        // Build reply PDU
        let pdu_response = DAttachDetachGroupIdentityAcknowledgement {
            group_identity_accept_reject: 0, // Accept
            reserved: false,                 // TODO FIXME Guessed proper value of reserved field
            proprietary: None,
            group_identity_downlink: Some(accepted_gid),
            group_identity_security_related_information: None,
        };

        // Write to PDU
        let mut sdu = BitBuffer::new_autoexpand(32);
        pdu_response.to_bitbuf(&mut sdu).unwrap(); // We want to know when this happens
        sdu.seek(0);
        tracing::debug!("-> {:?} sdu {}", pdu_response, sdu.dump_bin());

        let msg = SapMsg {
            sap: Sap::LmmSap,
            src: TetraEntity::Mm,
            dest: TetraEntity::Mle,
            msg: SapMsgInner::LmmMleUnitdataReq(LmmMleUnitdataReq {
                sdu,
                handle: prim.handle,
                address: TetraAddress::issi(issi),
                layer2service: Layer2Service::Acknowledged,
                stealing_permission: false,
                stealing_repeats_flag: false,
                aie_encryption: false,
                is_null_pdu: false,
                tx_reporter: None,
            }),
        };
        queue.push_back(msg);
    }

    /// MLE dropped a PDU from an MS that is not registered, while the MS apparently considers
    /// itself registered, e.g. after the BS restarted. Ask it to register (EN 300 392-2
    /// clause 16.4.3), unless it already is registering.
    fn rx_lmm_mle_unregistered_ind(&mut self, queue: &mut MessageQueue, prim: LmmMleUnregisteredInd) {
        let issi = prim.address.ssi;
        if self.auth.has_flow(issi) {
            return;
        }
        tracing::info!("Sending D-LOCATION UPDATE COMMAND to unregistered MS {}", issi);
        Self::send_d_location_update_command(queue, issi, prim.handle);
    }

    fn rx_lmm_mle_unitdata_ind(&mut self, queue: &mut MessageQueue, mut message: SapMsg) {
        // unimplemented_log!("rx_lmm_mle_unitdata_ind for MM component");
        let SapMsgInner::LmmMleUnitdataInd(prim) = &mut message.msg else {
            panic!()
        };

        let Some(bits) = prim.sdu.peek_bits(4) else {
            tracing::warn!("insufficient bits: {}", prim.sdu.dump_bin());
            return;
        };

        let Ok(pdu_type) = MmPduTypeUl::try_from(bits) else {
            tracing::warn!("invalid pdu type: {} in {}", bits, prim.sdu.dump_bin());
            return;
        };

        match pdu_type {
            MmPduTypeUl::UAuthentication => self.rx_u_authentication(queue, message),
            MmPduTypeUl::UItsiDetach => self.rx_u_itsi_detach(queue, message),
            MmPduTypeUl::ULocationUpdateDemand => self.rx_u_location_update_demand(queue, message),
            MmPduTypeUl::UMmStatus => self.rx_u_mm_status(queue, message),
            MmPduTypeUl::UCkChangeResult => unimplemented_log!("UCkChangeResult"),
            MmPduTypeUl::UOtar => unimplemented_log!("UOtar"),
            MmPduTypeUl::UInformationProvide => unimplemented_log!("UInformationProvide"),
            MmPduTypeUl::UAttachDetachGroupIdentity => self.rx_u_attach_detach_group_identity(queue, message),
            MmPduTypeUl::UAttachDetachGroupIdentityAcknowledgement => unimplemented_log!("UAttachDetachGroupIdentityAcknowledgement"),
            MmPduTypeUl::UTeiProvide => unimplemented_log!("UTeiProvide"),
            MmPduTypeUl::UDisableStatus => unimplemented_log!("UDisableStatus"),
            MmPduTypeUl::MmPduFunctionNotSupported => unimplemented_log!("MmPduFunctionNotSupported"),
        };
    }

    /// Decide the group response without changing subscriber state before acceptance.
    fn accept_groups(giu_vec: &[GroupIdentityUplink]) -> Vec<GroupIdentityDownlink> {
        let mut accepted_groups = Vec::new();
        for giu in giu_vec.iter() {
            if giu.gssi.is_none() || giu.vgssi.is_some() || giu.address_extension.is_some() {
                unimplemented_log!("Only support GroupIdentityUplink with address_type 0");
                continue;
            }

            let gssi = giu.gssi.unwrap(); // can't fail
            let is_detach = giu.group_identity_detachment_uplink.is_some();

            if is_detach {
                let gid = GroupIdentityDownlink {
                    group_identity_attachment: None,
                    group_identity_detachment_uplink: giu.group_identity_detachment_uplink,
                    gssi: Some(gssi),
                    address_extension: None,
                    vgssi: None,
                };
                accepted_groups.push(gid);
            } else {
                let gid = GroupIdentityDownlink {
                    group_identity_attachment: Some(GroupIdentityAttachment {
                        group_identity_attachment_lifetime: 1, // re-attach after ITSI attach (ETSI default per clause 16.4.2)
                        class_of_usage: giu.class_of_usage.unwrap_or(0),
                    }),
                    group_identity_detachment_uplink: None,
                    gssi: Some(gssi),
                    address_extension: None,
                    vgssi: None,
                };
                accepted_groups.push(gid);
            }
        }

        accepted_groups
    }

    fn try_attach_detach_groups(
        &mut self,
        queue: &mut MessageQueue,
        issi: u32,
        giu_vec: &Vec<GroupIdentityUplink>,
    ) -> Vec<GroupIdentityDownlink> {
        let accepted_groups = Self::accept_groups(giu_vec);
        let mut aff_groups = Vec::new();
        let mut deaff_groups = Vec::new();
        for group in &accepted_groups {
            let gssi = group.gssi.unwrap();
            if group.group_identity_detachment_uplink.is_some() {
                self.clients.group_detach(issi, gssi);
                deaff_groups.push(gssi);
            } else {
                self.clients.group_attach(issi, gssi);
                aff_groups.push(gssi);
            }
        }

        if !aff_groups.is_empty() {
            self.emit_subscriber_event(queue, MmSubscriberEvent::Affiliate { issi, groups: aff_groups });
        }
        if !deaff_groups.is_empty() {
            self.emit_subscriber_event(
                queue,
                MmSubscriberEvent::Deaffiliate {
                    issi,
                    groups: deaff_groups,
                },
            );
        }

        accepted_groups
    }

    /// Sends a D-LOCATION UPDATE COMMAND to force the radio to re-register
    /// with full group identity report
    fn send_d_location_update_command(queue: &mut MessageQueue, issi: u32, handle: u32) {
        let pdu = DLocationUpdateCommand {
            group_identity_report: true,
            cipher_control: false,
            ciphering_parameters: None,
            address_extension: None,
            cell_type_control: None,
            proprietary: None,
        };

        let mut sdu = BitBuffer::new_autoexpand(16);
        pdu.to_bitbuf(&mut sdu).unwrap();
        sdu.seek(0);
        tracing::debug!("-> DLocationUpdateCommand sdu {}", sdu.dump_bin());

        let msg = SapMsg {
            sap: Sap::LmmSap,
            src: TetraEntity::Mm,
            dest: TetraEntity::Mle,
            msg: SapMsgInner::LmmMleUnitdataReq(LmmMleUnitdataReq {
                sdu,
                handle,
                address: TetraAddress::issi(issi),
                layer2service: Layer2Service::Acknowledged,
                stealing_permission: false,
                stealing_repeats_flag: false,
                aie_encryption: false,
                is_null_pdu: false,
                tx_reporter: None,
            }),
        };
        queue.push_back(msg);
    }

    /// Sends a D-LOCATION UPDATE REJECT PDU (ETSI clause 16.9.2.9)
    fn send_d_location_update_reject(queue: &mut MessageQueue, issi: u32, handle: u32, pdu: DLocationUpdateReject) {
        let mut sdu = BitBuffer::new_autoexpand(16);
        pdu.to_bitbuf(&mut sdu).unwrap();
        sdu.seek(0);
        tracing::debug!("-> {} sdu {}", pdu, sdu.dump_bin());
        Self::send_sdu(queue, issi, handle, sdu, None);
    }

    /// Sends a D-MM-STATUS with ChangeOfEnergySavingModeResponse
    fn send_d_mm_status_energy_saving(queue: &mut MessageQueue, issi: u32, handle: u32, esi: EnergySavingInformation) {
        let pdu = DMmStatus {
            status_downlink: StatusDownlink::ChangeOfEnergySavingModeResponse,
            energy_saving_information: Some(esi),
        };

        let mut sdu = BitBuffer::new_autoexpand(32);
        pdu.to_bitbuf(&mut sdu).unwrap();
        sdu.seek(0);
        tracing::debug!("-> {} sdu {}", pdu, sdu.dump_bin());

        let msg = SapMsg {
            sap: Sap::LmmSap,
            src: TetraEntity::Mm,
            dest: TetraEntity::Mle,
            msg: SapMsgInner::LmmMleUnitdataReq(LmmMleUnitdataReq {
                sdu,
                handle,
                address: TetraAddress::issi(issi),
                layer2service: Layer2Service::Acknowledged,
                stealing_permission: false,
                stealing_repeats_flag: false,
                aie_encryption: false,
                is_null_pdu: false,
                tx_reporter: None,
            }),
        };
        queue.push_back(msg);
    }

    fn feature_check_u_itsi_detach(pdu: &UItsiDetach) -> bool {
        let supported = true;
        if pdu.address_extension.is_some() {
            unimplemented_log!("Unsupported address_extension present");
        };
        if pdu.proprietary.is_some() {
            unimplemented_log!("Unsupported proprietary present");
        };
        supported
    }

    fn feature_check_u_location_update_demand(pdu: &ULocationUpdateDemand) -> bool {
        let mut supported = true;
        if pdu.location_update_type == LocationUpdateType::MigratingLocationUpdating
            || pdu.location_update_type == LocationUpdateType::DisabledMsUpdating
        {
            unimplemented_log!("Unsupported {}", pdu.location_update_type);
            supported = false;
        }
        if pdu.request_to_append_la == true {
            unimplemented_log!("Unsupported request_to_append_la == true");
            supported = false;
        }
        // if pdu.cipher_control == true {
        //     unimplemented_log!("Unsupported cipher_control == true");
        //     supported = false;
        // }
        // if pdu.ciphering_parameters.is_some() {
        //     unimplemented_log!("Unsupported ciphering_parameters present");
        //     supported = false;
        // }
        if pdu.la_information.is_some() {
            unimplemented_log!("Unsupported la_information present");
        }
        if pdu.ssi.is_some() {
            unimplemented_log!("Unsupported ssi present");
        }
        if pdu.address_extension.is_some() {
            unimplemented_log!("Unsupported address_extension present");
        }
        // if pdu.authentication_uplink.is_some() {
        //     unimplemented_log!("Unsupported authentication_uplink present");
        // }
        if pdu.extended_capabilities.is_some() {
            unimplemented_log!("Unsupported extended_capabilities present");
        }
        if pdu.proprietary.is_some() {
            unimplemented_log!("Unsupported proprietary present");
        }

        supported
    }

    /// Check for unsupported features in U-ATTACH/DETACH GROUP IDENTITY
    /// Returns false if a critical feature is missing
    fn feature_check_u_attach_detach_group_identity(pdu: &UAttachDetachGroupIdentity) -> bool {
        let mut supported = true;
        if pdu.group_identity_report == true {
            unimplemented_log!("Unsupported group_identity_report == true");
        }
        if pdu.group_identity_uplink.is_none() {
            unimplemented_log!("Missing group_identity_uplink");
            supported = false;
        }
        if pdu.proprietary.is_some() {
            unimplemented_log!("Unsupported proprietary present");
        }

        supported
    }
}

impl TetraEntityTrait for MmBs {
    fn entity(&self) -> TetraEntity {
        TetraEntity::Mm
    }

    fn set_config(&mut self, config: SharedConfig) {
        self.config = config;
    }

    fn tick_start(&mut self, queue: &mut MessageQueue) {
        let ts = self.state.get_dl_time();
        // Expire pending flows before processing queued AuC replies.
        let now = Instant::now();
        let mut actions = self.auth.on_timer_tick(now);
        self.poll_retrievals(now);
        while let Some((owner, response)) = self.control.as_mut().and_then(|q| q.recv()) {
            match owner {
                QueryOwner::Auth => actions.extend(self.auth.on_auc_response(response)),
                QueryOwner::GroupStore => self.on_group_store_response(now, response),
                QueryOwner::Ccks => self.on_ccks_response(now, ts, response),
                QueryOwner::SubscriberStore => self.on_subscriber_store_response(now, response),
            }
        }
        self.process_auth_actions(queue, actions);

        if let Some(queries) = &self.control {
            while let Some(cmd) = queries.link().try_recv() {
                match cmd {
                    NetcomRequest::TelemetrySubscribe { .. }
                    | NetcomRequest::TelemetryUnsubscribe { .. }
                    | NetcomRequest::TelemetryUnsubscribeAll { .. } => {
                        tracing::warn!("Subscription command reached entity — should terminate at TransportWorker");
                    }
                    NetcomRequest::GetMsStates { handle } => {
                        let mses = self.clients.ms_infos();
                        queries.link().put_response(NetcomResponse::MsStates { handle, mses });
                    }
                    _ => {
                        panic!("Unsupported command {:?}", cmd);
                    }
                }
            }
        }
    }

    fn rx_prim(&mut self, queue: &mut MessageQueue, message: SapMsg) {
        tracing::debug!("rx_prim: {:?}", message);
        // tracing::debug!(ts=%message.dltime, "rx_prim: {:?}", message);

        // There is only one SAP for MM
        assert!(message.sap == Sap::LmmSap);

        match message.msg {
            SapMsgInner::LmmMleUnitdataInd(_) => {
                self.rx_lmm_mle_unitdata_ind(queue, message);
            }
            SapMsgInner::LmmMleUnregisteredInd(prim) => {
                self.rx_lmm_mle_unregistered_ind(queue, prim);
            }
            _ => {
                panic!();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossbeam_channel::{Receiver, Sender};
    use tetra_config::bluestation_bs::from_toml_str;
    use tetra_core::AieAlg;
    use tetra_netcom::protocols::netcom::convert::ToWire;
    use tetra_netcom::protocols::netcom::subscriber_service::GroupRecord;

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

    /// MM with a netcom endpoint for the given usage, plus the broker side of its channels
    fn setup(usage: &str) -> (MmBs, Receiver<NetcomRequest>, Sender<NetcomResponse>) {
        setup_with_state(usage, StackState::new())
    }

    fn setup_with_state(usage: &str, state: StackState) -> (MmBs, Receiver<NetcomRequest>, Sender<NetcomResponse>) {
        let config = SharedConfig::from_parts(from_toml_str(&format!("{CONFIG}usage = [{usage}]\n")).unwrap());
        let mut links = helpers::build_all_links();
        let query_rx = links.query_receivers.remove(&TetraEntity::Mm).unwrap();
        let resp_tx = links.query_resp_senders.remove(&TetraEntity::Mm).unwrap();
        let mm = MmBs::new(config, state, links.endpoints.remove(&TetraEntity::Mm));
        (mm, query_rx, resp_tx)
    }

    fn expect_group_store_query(query_rx: &Receiver<NetcomRequest>) -> u32 {
        let query = query_rx.try_recv().expect("query sent");
        assert!(matches!(query, NetcomRequest::GetGroupStore { .. }));
        query.get_handle()
    }

    fn tick(mm: &mut MmBs) {
        mm.tick_start(&mut MessageQueue::new());
    }

    #[test]
    fn test_group_store_not_requested_without_endpoint() {
        let (mut mm, query_rx, _resp_tx) = setup("\"MsAuthQuery\"");
        tick(&mut mm);
        mm.poll_retrievals(Instant::now() + RETRIEVAL_RETRY_INTERVAL);
        assert!(query_rx.try_recv().is_err());
        assert!(mm.state.with_groups(|g| g.is_none()));
    }

    #[test]
    fn test_group_store_retried_until_retrieved() {
        let (mut mm, query_rx, resp_tx) = setup("\"GroupStoreQuery\"");
        assert!(mm.state.with_groups(|g| g.is_none()), "not retrieved yet");

        tick(&mut mm);
        let handle = expect_group_store_query(&query_rx);
        tick(&mut mm);
        assert!(query_rx.try_recv().is_err(), "one query at a time");

        // No endpoint connected yet at boot
        let error = NetErrorType::Unavailable("not connected".into());
        resp_tx.send(NetcomResponse::Error { handle, error }).unwrap();
        tick(&mut mm);
        tick(&mut mm);
        assert!(query_rx.try_recv().is_err(), "wait before retrying");
        mm.poll_retrievals(Instant::now() + RETRIEVAL_RETRY_INTERVAL);
        let handle = expect_group_store_query(&query_rx);

        let groups = vec![GroupRecord {
            gssi: 870000,
            label: "Ops".into(),
            aie_alg: Some(AieAlg::Tea2.to_wire()),
        }];
        resp_tx.send(NetcomResponse::GroupStore { handle, groups }).unwrap();
        tick(&mut mm);
        let group = mm.state.with_groups(|g| g.unwrap().get(870000).cloned());
        assert_eq!(
            group.map(|g| (g.label, g.aie_alg)),
            Some(("Ops".to_string(), Some(AieAlg::Tea2.to_wire())))
        );
        mm.poll_retrievals(Instant::now() + RETRIEVAL_RETRY_INTERVAL * 2);
        assert!(query_rx.try_recv().is_err());
    }

    #[test]
    fn test_ccks_retrieved_at_boot() {
        use tetra_netcom::protocols::netcom::subscriber_service::CckRecord;

        let (mut mm, query_rx, resp_tx) = setup("\"CckQuery\"");
        tick(&mut mm);
        let query = query_rx.try_recv().expect("query sent");
        assert!(matches!(query, NetcomRequest::GetCcks { .. }));
        assert!(query_rx.try_recv().is_err(), "group store not served by this endpoint");

        let error = NetErrorType::Timeout;
        resp_tx
            .send(NetcomResponse::Error {
                handle: query.get_handle(),
                error,
            })
            .unwrap();
        tick(&mut mm);
        mm.poll_retrievals(Instant::now() + RETRIEVAL_RETRY_INTERVAL);
        let query = query_rx.try_recv().expect("query retried");
        assert!(matches!(query, NetcomRequest::GetCcks { .. }));

        let ccks = vec![CckRecord {
            cck_id: 1237,
            key: [7; 10],
            valid_from: None,
        }];
        resp_tx
            .send(NetcomResponse::Ccks {
                handle: query.get_handle(),
                ccks,
            })
            .unwrap();
        tick(&mut mm);
        assert!(mm.state.with_crypto_state(|cs| cs.ccks_retrieved()));
        mm.poll_retrievals(Instant::now() + RETRIEVAL_RETRY_INTERVAL * 2);
        assert!(query_rx.try_recv().is_err(), "not requested again once retrieved");
    }

    #[test]
    fn test_subscriber_store_retrieved_at_boot() {
        use tetra_netcom::protocols::netcom::subscriber_service::SubscriberRecord;

        let (mut mm, query_rx, resp_tx) = setup("\"SubscriberStoreQuery\"");
        tick(&mut mm);
        let query = query_rx.try_recv().expect("query sent");
        assert!(matches!(query, NetcomRequest::GetSubscribers { .. }));
        assert!(query_rx.try_recv().is_err(), "nothing else served by this endpoint");

        let error = NetErrorType::Unavailable("not connected".into());
        resp_tx
            .send(NetcomResponse::Error {
                handle: query.get_handle(),
                error,
            })
            .unwrap();
        tick(&mut mm);
        assert!(query_rx.try_recv().is_err(), "wait before retrying");
        mm.poll_retrievals(Instant::now() + RETRIEVAL_RETRY_INTERVAL);
        let query = query_rx.try_recv().expect("query retried");
        assert!(matches!(query, NetcomRequest::GetSubscribers { .. }));

        let subscribers = vec![SubscriberRecord {
            issi: 1000001,
            groups: vec![(91, 91)],
        }];
        resp_tx
            .send(NetcomResponse::Subscribers {
                handle: query.get_handle(),
                subscribers,
            })
            .unwrap();
        tick(&mut mm);
        assert!(
            mm.state
                .with_full_subscriber_db(|db| db.unwrap().get_groups(1000001).unwrap().contains(91))
        );
        mm.poll_retrievals(Instant::now() + RETRIEVAL_RETRY_INTERVAL * 2);
        assert!(query_rx.try_recv().is_err(), "not requested again once retrieved");
    }

    #[test]
    fn test_stores_retrieved_at_startup_not_requested() {
        use tetra_config::bluestation_bs::{FullSubscriberDb, GroupStore};
        use tetra_netcom::protocols::netcom::subscriber_service::CckRecord;

        let state = StackState::new();
        state.set_groups(GroupStore::default());
        state.set_full_subscriber_db(FullSubscriberDb::default());
        let (mut mm, query_rx, _resp_tx) = setup_with_state("\"GroupStoreQuery\", \"CckQuery\", \"SubscriberStoreQuery\"", state.clone());
        tick(&mut mm);
        let query = query_rx.try_recv().expect("CCKs not retrieved yet");
        assert!(matches!(query, NetcomRequest::GetCcks { .. }));
        assert!(query_rx.try_recv().is_err());

        state.with_crypto_state(|cs| {
            cs.set_retrieved_ccks(
                &[CckRecord {
                    cck_id: 1,
                    key: [1; 10],
                    valid_from: None,
                }],
                TdmaTime::default(),
            )
        });
        let (mut mm, query_rx, _resp_tx) = setup_with_state("\"GroupStoreQuery\", \"CckQuery\", \"SubscriberStoreQuery\"", state);
        tick(&mut mm);
        mm.poll_retrievals(Instant::now() + RETRIEVAL_RETRY_INTERVAL);
        assert!(query_rx.try_recv().is_err());
    }

    #[test]
    fn test_group_store_not_retried_when_unauthorized() {
        let (mut mm, query_rx, resp_tx) = setup("\"GroupStoreQuery\"");
        tick(&mut mm);
        let handle = expect_group_store_query(&query_rx);
        resp_tx
            .send(NetcomResponse::Error {
                handle,
                error: NetErrorType::Unauthorized,
            })
            .unwrap();
        tick(&mut mm);
        mm.poll_retrievals(Instant::now() + RETRIEVAL_RETRY_INTERVAL);
        assert!(query_rx.try_recv().is_err());
        assert!(mm.state.with_groups(|g| g.is_none()));
    }
}
