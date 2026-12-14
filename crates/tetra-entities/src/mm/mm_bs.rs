use std::time::{Duration, Instant};

use crate::netcom::entity::NetcomEntityLink;
use crate::{MessageQueue, TetraEntityTrait, net_brew};
use tetra_config::bluestation_bs::{SharedConfig, StackState};
use tetra_core::tetra_entities::TetraEntity;
use tetra_core::{BitBuffer, SecurityClass, TetraAddress, assert_warn, unimplemented_log};
use tetra_crypto::components::aie::keys::Dck;
use tetra_crypto::components::auth::funcs::class3_build_authentication_downlink;
use tetra_netcom::protocols::netcom::subscriber_provisioning::{SubscriberProvisioning, UpdateOutcome};
use tetra_netcom::protocols::netcom::telemetry::TelemetryEvent;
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
///   see [`auth_flow`](super::components::auth_flow). Without a subscriber service, it accepts
///   every registration. An accepted MS is added to the shared subscriber store. U-ITSI DETACH
///   removes it.
/// - **Group attachment.** U-ATTACH/DETACH GROUP IDENTITY, and the groups of a registration,
///   attach the requested groups the subscriber provisioning allows the MS, and detach the
///   requested ones.
/// - **Energy saving mode.** It answers a requested mode change with StayAlive.
///
/// It reports registrations and group changes to CMCE, and to Brew for the addresses Brew routes.
/// It keeps the subscriber provisioning, retrieved before the stack started, up to date with the
/// changes the subscriber service pushes, and retrieves it again when it missed one. Over
/// Netcom, it answers `GetMsStates` and sends `MsState` telemetry.
pub struct MmBs {
    config: SharedConfig,
    state: StackState,
    control: Option<MmQueries>,
    clients: MmClientMgr,
    auth: AuthFlows,
    /// A subscriber service is configured: it is the authentication centre and pushes the
    /// provisioning updates
    uses_subscriber_service: bool,
    /// When to (re)request the provisioning, after a missed update; None if not needed or in flight
    resync_due: Option<Instant>,
}

/// Delay before retrying to retrieve the provisioning after a failed attempt
const RESYNC_RETRY_INTERVAL: Duration = Duration::from_secs(5);

/// Group identity detachment downlink reasons (EN 300 392-2 table 16.52)
const DETACHMENT_UNKNOWN_GROUP: u8 = 0b00;
const DETACHMENT_PERMANENT: u8 = 0b11;

/// Response to the group attachments/detachments an MS requested
#[derive(Default)]
struct GroupResponse {
    /// Accepted requests, to apply and to list in the acknowledgement
    accepted: Vec<GroupIdentityDownlink>,
    /// Rejected requests, explicitly rejected in the acknowledgement
    rejected: Vec<GroupIdentityDownlink>,
}

impl GroupResponse {
    fn any_rejected(&self) -> bool {
        !self.rejected.is_empty()
    }

    /// Group identity downlink element of the acknowledgement. Every rejected group must be
    /// listed (EN 300 392-2 annex G.1, rule 7), and the element is left out when empty.
    fn into_downlink(self) -> Option<Vec<GroupIdentityDownlink>> {
        let mut groups = self.accepted;
        groups.extend(self.rejected);
        (!groups.is_empty()).then_some(groups)
    }
}

impl MmBs {
    pub fn new(config: SharedConfig, state: StackState, control: Option<NetcomEntityLink>) -> Self {
        let uses_subscriber_service = control.is_some() && config.config().uses_subscriber_service();
        tracing::info!(
            "MM subscriber authorization: {}",
            if uses_subscriber_service {
                "authentication centre of the subscriber service"
            } else {
                "accept all (no subscriber service)"
            }
        );

        let clients = MmClientMgr::new(state.clone(), control.as_ref().map(|c| c.telemetry_sink()));
        let auth = AuthFlows::new(state.clone(), config.config().security.aie_enabled_algs.clone());
        Self {
            config,
            state,
            control: control.map(MmQueries::new),
            clients,
            auth,
            uses_subscriber_service,
            resync_due: None,
        }
    }

    /// Applies the provisioning updates the subscriber service pushed, and retrieves the
    /// provisioning again when one does not follow on the version held.
    fn poll_provisioning(&mut self, now: Instant) {
        let Some(queries) = &mut self.control else {
            return;
        };
        while let Some(event) = queries.link().try_recv_remote_telemetry() {
            let TelemetryEvent::SubscriberProvisioning { version, change } = event else {
                continue;
            };
            let outcome = self.state.with_subscriber_provisioning_mut(|s| s.apply_update(version, change));
            match outcome {
                UpdateOutcome::Applied => tracing::info!("subscriber provisioning updated to revision {}", version.revision),
                UpdateOutcome::Known => {}
                UpdateOutcome::Resync => {
                    tracing::info!(
                        "subscriber provisioning: missed changes up to revision {}, retrieving it",
                        version.revision
                    );
                    self.resync_due.get_or_insert(now);
                }
            }
        }
        if self.resync_due.is_some_and(|due| now >= due) {
            self.resync_due = None;
            let known = self.state.with_subscriber_provisioning(|s| s.version());
            queries.send(QueryOwner::Provisioning, |handle| NetcomRequest::GetSubscriberProvisioning {
                handle,
                known,
            });
        }
    }

    fn on_provisioning_response(&mut self, now: Instant, response: NetcomResponse) {
        let failure = match response {
            NetcomResponse::SubscriberProvisioning { snapshot: None, .. } => None,
            NetcomResponse::SubscriberProvisioning {
                snapshot: Some(snapshot), ..
            } => match SubscriberProvisioning::from_snapshot(snapshot) {
                Ok(provisioning) => {
                    tracing::info!("subscriber provisioning retrieved at revision {}", provisioning.version().revision);
                    self.state.with_subscriber_provisioning_mut(|s| s.replace(provisioning));
                    None
                }
                Err(e) => Some(format!("invalid subscriber provisioning: {e}")),
            },
            NetcomResponse::Error { error, .. } => Some(error.description()),
            other => Some(format!("unexpected answer {other:?}")),
        };
        if let Some(why) = failure {
            tracing::warn!(
                "retrieving the subscriber provisioning failed: {why}; retrying in {:?}",
                RESYNC_RETRY_INTERVAL
            );
            self.resync_due = Some(now + RESYNC_RETRY_INTERVAL);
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

        let auc = self.control.as_mut().filter(|_| self.uses_subscriber_service);
        let actions = self
            .auth
            .on_u_location_update_demand(prim.received_address.ssi, prim.handle, pdu, auc);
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
            let response = gild
                .group_identity_uplink
                .as_ref()
                .map(|giu| self.accept_groups(issi, giu))
                .unwrap_or_default();
            pdu.group_identity_location_accept = Some(GroupIdentityLocationAccept {
                group_identity_accept_reject: response.any_rejected() as u8,
                group_identity_downlink: response.into_downlink(),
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

        // If group_identity_attach_detach_mode == true, we first detach all groups. MLE only passes
        // this PDU on from registered MSes.
        if pdu.group_identity_attach_detach_mode {
            self.detach_all_groups(queue, issi);
        } else {
            tracing::warn!("unimplemented attach/detach mode");
        }

        // Try to attach to requested groups, and retrieve list of accepted GroupIdentityDownlink elements
        // We can unwrap since we did compat check earlier
        let response = self.try_attach_detach_groups(queue, issi, &pdu.group_identity_uplink.unwrap());

        // Build reply PDU
        let pdu_response = DAttachDetachGroupIdentityAcknowledgement {
            group_identity_accept_reject: response.any_rejected() as u8,
            reserved: false, // TODO FIXME Guessed proper value of reserved field
            proprietary: None,
            group_identity_downlink: response.into_downlink(),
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

    /// Decide the group response without changing subscriber state before acceptance: detachments
    /// are accepted, attachments only to groups the subscriber provisioning allows the MS.
    fn accept_groups(&self, issi: u32, giu_vec: &[GroupIdentityUplink]) -> GroupResponse {
        let mut response = GroupResponse::default();
        for giu in giu_vec.iter() {
            let is_detach = giu.group_identity_detachment_uplink.is_some();

            if giu.gssi.is_none() || giu.vgssi.is_some() || giu.address_extension.is_some() {
                unimplemented_log!("Only support GroupIdentityUplink with address_type 0");
                // Such a group is never attached, so its detachment is implicitly accepted
                if !is_detach {
                    response.rejected.push(GroupIdentityDownlink {
                        group_identity_attachment: None,
                        group_identity_detachment_uplink: Some(DETACHMENT_UNKNOWN_GROUP),
                        gssi: giu.gssi,
                        address_extension: giu.address_extension,
                        vgssi: giu.vgssi,
                    });
                }
                continue;
            }

            let gssi = giu.gssi.unwrap(); // can't fail

            if is_detach {
                let gid = GroupIdentityDownlink {
                    group_identity_attachment: None,
                    group_identity_detachment_uplink: giu.group_identity_detachment_uplink,
                    gssi: Some(gssi),
                    address_extension: None,
                    vgssi: None,
                };
                response.accepted.push(gid);
            } else if !self.state.with_subscriber_provisioning(|p| p.may_attach(issi, gssi)) {
                tracing::info!("MS {} may not attach to group {}", issi, gssi);
                // An attachment is rejected by answering it with a detachment (annex G.1, rule 8b)
                let usable = self.state.with_subscriber_provisioning(|p| p.is_usable_group(gssi));
                response.rejected.push(GroupIdentityDownlink {
                    group_identity_attachment: None,
                    group_identity_detachment_uplink: Some(if usable { DETACHMENT_PERMANENT } else { DETACHMENT_UNKNOWN_GROUP }),
                    gssi: Some(gssi),
                    address_extension: None,
                    vgssi: None,
                });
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
                response.accepted.push(gid);
            }
        }

        response
    }

    fn try_attach_detach_groups(&mut self, queue: &mut MessageQueue, issi: u32, giu_vec: &Vec<GroupIdentityUplink>) -> GroupResponse {
        let response = self.accept_groups(issi, giu_vec);
        let mut aff_groups = Vec::new();
        let mut deaff_groups = Vec::new();
        for group in &response.accepted {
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

        response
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
        if pdu.request_to_append_la {
            unimplemented_log!("Unsupported request_to_append_la == true");
            supported = false;
        }
        // if pdu.cipher_control {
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
        if pdu.group_identity_report {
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
        // Expire pending flows before processing queued AuC replies.
        let now = Instant::now();
        let mut actions = self.auth.on_timer_tick(now);
        self.poll_provisioning(now);
        while let Some((owner, response)) = self.control.as_mut().and_then(|q| q.recv()) {
            match owner {
                QueryOwner::Auth => actions.extend(self.auth.on_auc_response(response)),
                QueryOwner::Provisioning => self.on_provisioning_response(now, response),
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
    use tetra_config::bluestation_bs::{SubscriberProvisioningStore, from_toml_str};
    use tetra_netcom::common::error::NetErrorType;
    use tetra_netcom::protocols::netcom::subscriber_provisioning::{
        Ms, MsProfile, SubscriberProvisioningChange, SubscriberProvisioningVersion, TgProfile,
    };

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
usage = ["SubscriberService"]
"#;

    const V: SubscriberProvisioningVersion = SubscriberProvisioningVersion {
        generation: 3,
        revision: 10,
    };

    struct Harness {
        mm: MmBs,
        query_rx: Receiver<NetcomRequest>,
        resp_tx: Sender<NetcomResponse>,
        telemetry_tx: Sender<TelemetryEvent>,
    }

    /// MM with a subscriber service, and the provisioning: TG 91 and 92, MS profile 1 with
    /// GSSIs 90..=91, MS 1001 with that profile
    fn setup() -> Harness {
        let mut p = SubscriberProvisioning::new(SubscriberProvisioningVersion { revision: 0, ..V });
        for gssi in [91, 92] {
            let tg = TgProfile {
                gssi,
                label: format!("TG{gssi}"),
                encryption: None,
                etee: false,
                enabled: true,
            };
            p.apply(SubscriberProvisioningChange::PutTgProfile(tg)).unwrap();
        }
        let profile = MsProfile {
            id: 1,
            label: "P".into(),
            groups: vec![(90, 91)],
        };
        p.apply(SubscriberProvisioningChange::PutMsProfile(profile)).unwrap();
        p.apply(SubscriberProvisioningChange::PutMs(ms(1001))).unwrap();
        for _ in 0..6 {
            p.apply(SubscriberProvisioningChange::SetUnknownMsProfile { id: None }).unwrap();
        }
        assert_eq!(p.version(), V);

        let state = StackState::new();
        state.with_subscriber_provisioning_mut(|s| *s = SubscriberProvisioningStore::managed(p));
        let config = SharedConfig::from_parts(from_toml_str(CONFIG).unwrap());
        let mut links = helpers::build_all_links();
        let query_rx = links.query_receivers.remove(&TetraEntity::Mm).unwrap();
        let resp_tx = links.query_resp_senders.remove(&TetraEntity::Mm).unwrap();
        let telemetry_tx = links.remote_telemetry_senders.remove(&TetraEntity::Mm).unwrap();
        let mm = MmBs::new(config, state, links.endpoints.remove(&TetraEntity::Mm));
        Harness {
            mm,
            query_rx,
            resp_tx,
            telemetry_tx,
        }
    }

    fn ms(issi: u32) -> Ms {
        Ms {
            issi,
            label: None,
            tei: None,
            enabled: true,
            has_key: false,
            profiles: vec![1],
            aie_alg: None,
        }
    }

    fn revision(revision: u64) -> SubscriberProvisioningVersion {
        SubscriberProvisioningVersion { revision, ..V }
    }

    fn tick(mm: &mut MmBs) {
        mm.tick_start(&mut MessageQueue::new());
    }

    fn push(h: &Harness, version: SubscriberProvisioningVersion, change: Option<SubscriberProvisioningChange>) {
        h.telemetry_tx
            .send(TelemetryEvent::SubscriberProvisioning { version, change })
            .unwrap();
    }

    fn held_revision(h: &Harness) -> u64 {
        h.mm.state.with_subscriber_provisioning(|s| s.version().unwrap().revision)
    }

    #[test]
    fn test_pushed_changes_are_applied_in_order() {
        let mut h = setup();
        push(&h, V, None);
        push(&h, revision(11), Some(SubscriberProvisioningChange::PutMs(ms(1002))));
        tick(&mut h.mm);
        assert_eq!(held_revision(&h), 11);
        assert!(h.mm.state.with_subscriber_provisioning(|s| s.may_register(1002)));
        assert!(h.query_rx.try_recv().is_err(), "nothing missed");
    }

    #[test]
    fn test_missed_change_triggers_retrieval() {
        let mut h = setup();
        push(&h, revision(12), Some(SubscriberProvisioningChange::PutMs(ms(1002))));
        tick(&mut h.mm);
        let query = h.query_rx.try_recv().expect("provisioning requested");
        let NetcomRequest::GetSubscriberProvisioning { handle, known } = query else {
            panic!("unexpected {query:?}");
        };
        assert_eq!(known, Some(V));
        tick(&mut h.mm);
        assert!(h.query_rx.try_recv().is_err(), "one request at a time");

        let mut p = h.mm.state.with_subscriber_provisioning(|s| s.provisioning().unwrap().clone());
        p.apply(SubscriberProvisioningChange::PutMs(ms(1002))).unwrap();
        p.apply(SubscriberProvisioningChange::PutMs(ms(1003))).unwrap();
        h.resp_tx
            .send(NetcomResponse::SubscriberProvisioning {
                handle,
                snapshot: Some(p.to_snapshot()),
                aie_algs: Vec::new(),
            })
            .unwrap();
        tick(&mut h.mm);
        assert_eq!(held_revision(&h), 12);
        assert!(h.mm.state.with_subscriber_provisioning(|s| s.may_register(1003)));
    }

    #[test]
    fn test_failed_retrieval_is_retried() {
        let mut h = setup();
        push(&h, revision(12), None);
        tick(&mut h.mm);
        let handle = h.query_rx.try_recv().expect("provisioning requested").get_handle();
        let error = NetErrorType::Unavailable("not connected".into());
        h.resp_tx.send(NetcomResponse::Error { handle, error }).unwrap();
        tick(&mut h.mm);
        assert!(h.query_rx.try_recv().is_err(), "wait before retrying");
        h.mm.poll_provisioning(Instant::now() + RESYNC_RETRY_INTERVAL);
        assert!(h.query_rx.try_recv().is_ok());
    }

    #[test]
    fn test_only_allowed_groups_are_attached() {
        let h = setup();
        let request = |gssi, detach: bool| GroupIdentityUplink {
            class_of_usage: (!detach).then_some(4),
            group_identity_detachment_uplink: detach.then_some(0),
            gssi: Some(gssi),
            address_extension: None,
            vgssi: None,
        };
        // 91 allowed; 92 has a talkgroup profile but is outside the MS profile; 90 is in it but
        // has no talkgroup profile; detaching is always accepted
        let response = h.mm.accept_groups(
            1001,
            &[request(91, false), request(92, false), request(90, false), request(92, true)],
        );
        let groups = |list: &[GroupIdentityDownlink]| -> Vec<_> {
            list.iter().map(|g| (g.gssi.unwrap(), g.group_identity_detachment_uplink)).collect()
        };
        assert_eq!(groups(&response.accepted), vec![(91, None), (92, Some(0))]);
        // Rejected attachments are listed as detachments with their reason (annex G.1, rules 7 and 8b)
        assert_eq!(
            groups(&response.rejected),
            vec![(92, Some(DETACHMENT_PERMANENT)), (90, Some(DETACHMENT_UNKNOWN_GROUP))]
        );
        assert_eq!(response.into_downlink().unwrap().len(), 4);

        assert!(!h.mm.accept_groups(1001, &[request(91, false)]).any_rejected());
        let response = h.mm.accept_groups(4242, &[request(91, false)]);
        assert!(response.accepted.is_empty(), "unknown MS");
        assert_eq!(groups(&response.rejected), vec![(91, Some(DETACHMENT_PERMANENT))]);
    }
}
