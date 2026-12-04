use crate::mle::components::admission::{self, Arrival, Deny, SenderState, UlPdu};
use crate::mle::components::broadcast::MleBroadcast;
use crate::{MessageQueue, TetraEntityTrait};
use tetra_config::bluestation_bs::{SharedConfig, StackState};
use tetra_core::tetra_entities::TetraEntity;
use tetra_core::{BitBuffer, SsiType, TetraAddress, unimplemented_log};
use tetra_saps::lcmc::LcmcMleUnitdataInd;
use tetra_saps::lmm::{LmmMleUnitdataInd, LmmMleUnregisteredInd};
use tetra_saps::ltpd::LtpdMleUnitdataInd;
use tetra_saps::tla::{TlaTlDataReqBl, TlaTlUnitdataReqBl};
use tetra_saps::{EndpointId, Layer2Service, LinkId, Sap, SapMsg, SapMsgInner};

use tetra_pdus::mle::enums::mle_protocol_discriminator::MleProtocolDiscriminator;

/// The MLE entity of the base station.
///
/// Uplink: reads the protocol discriminator of each TL-SDU from LLC and passes the PDU through
/// the [`admission`] gate. An admitted PDU goes to MM, CMCE or SNDCP; MLE PDUs and TETRA
/// management entity PDUs are not implemented. If the sender is refused for not being
/// registered, MM is told, to ask the MS to register.
///
/// Downlink: prepends the protocol discriminator to the PDUs of MM and CMCE, and passes them to
/// LLC for acknowledged or unacknowledged transfer. If the cell has a timezone configured, it
/// sends a D-NWRK-BROADCAST with the network time once per hyperframe.
pub struct MleBs {
    config: SharedConfig,
    state: StackState,
    broadcast: MleBroadcast,
}

/// Multiframe at which D-NWRK-BROADCAST is sent within each hyperframe, 1-60
/// We don't want to use the first frame per se to avoid congestion with other hyperframe-triggered events.
const MLE_BROADCAST_MULTIFRAME: u8 = 20;
/// Frame at which D-NWRK-BROADCAST is sent within the broadcast multiframe.
const MLE_BROADCAST_FRAME: u8 = 1;

impl MleBs {
    pub fn new(config: SharedConfig, state: StackState) -> Self {
        let broadcast = MleBroadcast::new(config.clone());
        Self { config, state, broadcast }
    }

    fn rx_tla_prim(&mut self, queue: &mut MessageQueue, message: SapMsg) {
        tracing::trace!("rx_tla_prim");
        // Clause 18.3.5.3.1 b): the SDU of both a TL-UNITDATA and a TL-DATA indication is routed by
        // its MLE PDU header to the destination SAP as an MLE-UNITDATA indication. The acknowledged
        // vs. unacknowledged distinction is handled in the LLC; MLE-UNITDATA indication has no
        // parameter for it.
        let (tl_sdu, main_address, endpoint_id, link_id, aie_encryption) = match message.msg {
            SapMsgInner::TlaTlDataIndBl(prim) => (prim.tl_sdu, prim.main_address, prim.endpoint_id, prim.link_id, prim.aie_encryption),
            SapMsgInner::TlaTlUnitdataIndBl(prim) => (prim.tl_sdu, prim.main_address, prim.endpoint_id, prim.link_id, prim.aie_encryption),
            _ => unreachable!(),
        };
        let Some(sdu) = tl_sdu else {
            tracing::debug!("rx_tla_prim: no tl_sdu");
            return;
        };
        self.rx_tla_ind_bl(queue, sdu, main_address, endpoint_id, link_id, aie_encryption);
    }

    /// The PDU from `issi` arrived on the assigned channel of a clear call in which `issi` takes
    /// part, so it may be signalling related to that call, which the MS sends in clear
    /// (TS 100 392-7 clause 6.7.1.3). A party is a calling or called MS of an individual call,
    /// or the caller, floor holder or an attached member of a group call.
    fn on_clear_call_of(&self, issi: u32, endpoint_id: EndpointId) -> bool {
        let Some(ts) = u8::try_from(endpoint_id).ok().filter(|ts| (1..=4).contains(ts)) else {
            return false;
        };
        let party = self.state.with_circuits(|c| {
            let slot = c.mac_slot(ts)?;
            if slot.aie.is_some() {
                return None;
            }
            let circuit = c.get_circuit_by_callid(slot.call_id)?;
            if circuit.is_group_call() {
                let direct = issi == circuit.caller || circuit.floor == Some(issi);
                Some((direct, Some(circuit.callee)))
            } else {
                Some((issi == circuit.caller || issi == circuit.callee, None))
            }
        });
        match party {
            Some((true, _)) => true,
            Some((false, Some(gssi))) => self
                .state
                .with_subscribers(|s| s.get_attached_groups(issi).is_some_and(|groups| groups.contains(&gssi))),
            Some((false, None)) | None => false,
        }
    }

    /// What the cell knows about the sender of an uplink PDU.
    fn sender_state(&self, address: &TetraAddress) -> SenderState {
        if address.ssi_type != SsiType::Issi {
            return SenderState::Unregistered;
        }
        self.state.with_subscribers(|s| match s.get_subscriber(address.ssi) {
            None => SenderState::Unregistered,
            Some(subscriber) if subscriber.aie_context().is_some() => SenderState::RegisteredAie,
            Some(_) => SenderState::Registered,
        })
    }

    fn rx_tla_ind_bl(
        &mut self,
        queue: &mut MessageQueue,
        mut sdu: BitBuffer,
        main_address: TetraAddress,
        endpoint_id: EndpointId,
        link_id: LinkId,
        aie_encryption: bool,
    ) {
        // Read protocol discriminator
        assert!(sdu.get_pos() == 0); // We should be at the start of the MAC PDU
        let Some(bits) = sdu.read_bits(3) else {
            tracing::warn!("insufficient bits: {}", sdu.dump_bin());
            return;
        };
        let Ok(discriminator) = MleProtocolDiscriminator::try_from(bits) else {
            tracing::warn!("invalid pdu type: {} in {}", bits, sdu.dump_bin());
            return;
        };

        // Every PDU passes admission before it reaches a layer 3 entity
        let Some(pdu) = UlPdu::peek(discriminator, &sdu) else {
            tracing::warn!(
                "MLE gate: dropped {:?} PDU with invalid PDU type from {} {}: {}",
                discriminator,
                main_address.ssi_type,
                main_address.ssi,
                sdu.dump_bin()
            );
            return;
        };
        let sender = self.sender_state(&main_address);
        let arrival = Arrival {
            encrypted: aie_encryption,
            on_clear_call: self.on_clear_call_of(main_address.ssi, endpoint_id),
        };
        if let Err(deny) = admission::admit(main_address.ssi_type, sender, arrival, pdu) {
            tracing::warn!(
                "MLE gate: dropped {:?} from {} {} on ts {}: {} (sender {:?}, encrypted {}, on clear call {})",
                pdu,
                main_address.ssi_type,
                main_address.ssi,
                endpoint_id,
                deny,
                sender,
                arrival.encrypted,
                arrival.on_clear_call
            );
            if deny == Deny::Unregistered {
                // We're requesting the MM to send this client a D-LOCATION UPDATE COMMAND
                // to have gating for subscription state in a single location.
                queue.push_back(SapMsg {
                    sap: Sap::LmmSap,
                    src: TetraEntity::Mle,
                    dest: TetraEntity::Mm,
                    msg: SapMsgInner::LmmMleUnregisteredInd(LmmMleUnregisteredInd {
                        handle: 0,
                        address: main_address,
                    }),
                });
            }
            return;
        }

        // The message (and sender registration state) is acceptable and we can forward it

        // Dispatch to appropriate component
        match discriminator {
            MleProtocolDiscriminator::Mm => {
                let prim = LmmMleUnitdataInd {
                    sdu,
                    handle: 0,
                    received_address: main_address,
                    aie_encryption,
                };
                let msg = SapMsg {
                    sap: Sap::LmmSap,
                    src: TetraEntity::Mle,
                    dest: TetraEntity::Mm,
                    msg: SapMsgInner::LmmMleUnitdataInd(prim),
                };
                queue.push_back(msg);
            }
            MleProtocolDiscriminator::Cmce => {
                let prim = LcmcMleUnitdataInd {
                    sdu,
                    handle: 0,
                    received_tetra_address: main_address,
                    endpoint_id,
                    link_id,
                    chan_change_resp_req: false, // TODO FIXME
                    chan_change_handle: None,    // TODO FIXME
                    aie_encryption,
                };
                let msg = SapMsg {
                    sap: Sap::LcmcSap,
                    src: TetraEntity::Mle,
                    dest: TetraEntity::Cmce,
                    msg: SapMsgInner::LcmcMleUnitdataInd(prim),
                };
                queue.push_back(msg);
            }
            MleProtocolDiscriminator::Sndcp => {
                let prim = LtpdMleUnitdataInd {
                    sdu,
                    endpoint_id,
                    link_id,
                    received_tetra_address: main_address,
                    chan_change_resp_req: false, // TODO FIXME
                    chan_change_handle: None,    // TODO FIXME
                    aie_encryption,
                };
                let msg = SapMsg {
                    sap: Sap::TlpdSap,
                    src: TetraEntity::Mle,
                    dest: TetraEntity::Sndcp,
                    msg: SapMsgInner::LtpdMleUnitdataInd(prim),
                };
                queue.push_back(msg);
            }

            MleProtocolDiscriminator::Mle | MleProtocolDiscriminator::TetraManagementEntity => {
                unimplemented_log!("{:?}", discriminator);
            }
        }
    }

    fn rx_tlmc_prim(&mut self, _queue: &mut MessageQueue, _message: SapMsg) {
        tracing::trace!("rx_tlmc_prim");
        unimplemented_log!("rx_tlmc_prim");
    }

    fn rx_lmm_mle_unitdata_req(&mut self, queue: &mut MessageQueue, mut message: SapMsg) {
        tracing::trace!("rx_lmm_mle_unitdata_req");
        let SapMsgInner::LmmMleUnitdataReq(prim) = &mut message.msg else {
            panic!()
        };

        let mle_prot_discriminator = MleProtocolDiscriminator::Mm;
        let sdu_len = prim.sdu.get_len();
        let mut pdu = BitBuffer::new(3 + sdu_len);
        pdu.write_bits(mle_prot_discriminator.into_raw(), 3);
        pdu.copy_bits(&mut prim.sdu, sdu_len);
        pdu.seek(0);

        assert!(prim.layer2service != Layer2Service::Unacknowledged, "not implemented");

        // let (addr, link, endpoint) = self.router.use_handle(prim.handle, message.dltime);
        // assert_eq!(addr.ssi, prim.address.ssi);
        let sapmsg = SapMsg {
            sap: Sap::TlaSap,
            src: TetraEntity::Mle,
            dest: TetraEntity::Llc,
            msg: SapMsgInner::TlaTlDataReqBl(TlaTlDataReqBl {
                main_address: prim.address,
                link_id: 0,
                endpoint_id: 0,
                tl_sdu: pdu,
                stealing_permission: false,
                subscriber_class: 0, // TODO fixme
                fcs_flag: false,
                air_interface_encryption: None,
                stealing_repeats_flag: None,
                data_class_info: None,
                req_handle: 0, // TODO FIXME; should we pass the same handle here?
                graceful_degradation: None,
                chan_alloc: None,
                tx_reporter: prim.tx_reporter.take(),
            }),
        };
        queue.push_back(sapmsg);
    }

    fn rx_lmm_prim(&mut self, queue: &mut MessageQueue, message: SapMsg) {
        tracing::trace!("rx_lmm_prim");
        match &message.msg {
            SapMsgInner::LmmMleUnitdataReq(_prim) => {
                self.rx_lmm_mle_unitdata_req(queue, message);
            }
            _ => unreachable!(),
        }
    }

    fn rx_tlpd_prim(&mut self, _queue: &mut MessageQueue, _message: SapMsg) {
        tracing::trace!("rx_tlpd_prim");
        unimplemented_log!("rx_tlpd_prim");
    }

    fn rx_lcmc_mle_unitdata_req(&mut self, queue: &mut MessageQueue, mut message: SapMsg) {
        tracing::trace!("rx_lcmc_mle_unitdata_req");
        let SapMsgInner::LcmcMleUnitdataReq(prim) = &mut message.msg else {
            panic!()
        };

        let mle_prot_discriminator = MleProtocolDiscriminator::Cmce;
        let sdu_len = prim.sdu.get_len();
        let mut pdu = BitBuffer::new(3 + sdu_len);
        pdu.write_bits(mle_prot_discriminator.into_raw(), 3);
        pdu.copy_bits(&mut prim.sdu, sdu_len);
        pdu.seek(0);

        // let (_addr, link, endpoint) = self.router.use_handle(prim.handle, message.dltime);
        // assert_eq!(link, prim.link_id);
        // assert_eq!(endpoint, prim.endpoint_id);
        // Take Channel Allocation Request if any
        let chan_alloc = prim.chan_alloc.take();

        let sapmsg = if prim.layer2service == Layer2Service::Unacknowledged {
            // Unacknowledged service, send a TlUnitdataReqBl
            SapMsg {
                sap: Sap::TlaSap,
                src: TetraEntity::Mle,
                dest: TetraEntity::Llc,
                msg: SapMsgInner::TlaTlUnitdataReqBl(TlaTlUnitdataReqBl {
                    main_address: prim.main_address,
                    link_id: prim.link_id,
                    endpoint_id: prim.endpoint_id,
                    tl_sdu: pdu,
                    stealing_permission: prim.stealing_permission,
                    subscriber_class: 0, // TODO fixme
                    fcs_flag: false,
                    air_interface_encryption: None,
                    packet_data_flag: false,
                    n_tlsdu_repeats: 0,
                    data_class_info: None,
                    req_handle: 0,

                    chan_alloc,
                    tx_reporter: prim.tx_reporter.take(),
                }),
            }
        } else {
            // Acknowledged service, send a TlDataReqBl
            SapMsg {
                sap: Sap::TlaSap,
                src: TetraEntity::Mle,
                dest: TetraEntity::Llc,
                msg: SapMsgInner::TlaTlDataReqBl(TlaTlDataReqBl {
                    main_address: prim.main_address,
                    link_id: prim.link_id,
                    endpoint_id: prim.endpoint_id,
                    tl_sdu: pdu,
                    stealing_permission: prim.stealing_permission,
                    subscriber_class: 0, // TODO fixme
                    fcs_flag: false,
                    air_interface_encryption: None,
                    stealing_repeats_flag: None,
                    data_class_info: None,
                    req_handle: 0, // TODO FIXME
                    graceful_degradation: None,
                    chan_alloc,
                    tx_reporter: prim.tx_reporter.take(),
                }),
            }
        };

        queue.push_back(sapmsg);
    }

    fn rx_lcmc_prim(&mut self, queue: &mut MessageQueue, message: SapMsg) {
        tracing::trace!("rx_lcmc_prim");
        match &message.msg {
            SapMsgInner::LcmcMleUnitdataReq(_) => {
                self.rx_lcmc_mle_unitdata_req(queue, message);
            }
            _ => panic!(),
        }
    }
}

impl TetraEntityTrait for MleBs {
    fn entity(&self) -> TetraEntity {
        TetraEntity::Mle
    }

    fn tick_start(&mut self, queue: &mut MessageQueue) {
        let ts = self.state.get_dl_time();
        // Broadcast D-NWRK-BROADCAST once per hyperframe if timezone is configured.
        // Use a constant multiframe/frame offset to avoid congestion with other
        // hyperframe-triggered events.
        if ts.m == MLE_BROADCAST_MULTIFRAME && ts.f == MLE_BROADCAST_FRAME && ts.t == 1 {
            self.broadcast.send_broadcast(queue);
        }
    }

    fn rx_prim(&mut self, queue: &mut MessageQueue, message: SapMsg) {
        tracing::debug!("rx_prim: {:?}", message);
        // tracing::debug!(ts=%message.dltime, "rx_prim: {:?}", message);

        match message.sap {
            Sap::TlaSap => {
                self.rx_tla_prim(queue, message);
            }
            Sap::TlmbSap => {
                panic!("MleBs can't accept broadcast messages");
            }
            Sap::TlmcSap => {
                self.rx_tlmc_prim(queue, message);
            }
            Sap::LmmSap => {
                self.rx_lmm_prim(queue, message);
            }
            Sap::TlpdSap => {
                self.rx_tlpd_prim(queue, message);
            }
            Sap::LcmcSap => {
                self.rx_lcmc_prim(queue, message);
            }
            _ => {
                panic!();
            }
        }
    }
}
