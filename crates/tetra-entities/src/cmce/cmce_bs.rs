use crate::netcom::entity::NetcomEntityLink;
use crate::{MessageQueue, TetraEntityTrait};
use tetra_config::bluestation_bs::{SharedConfig, StackState};
use tetra_core::tetra_entities::TetraEntity;
use tetra_core::unimplemented_log;
use tetra_netcom::protocols::netcom::{request::NetcomRequest, response::NetcomResponse};
use tetra_saps::{Sap, SapMsg, SapMsgInner};

use tetra_pdus::cmce::enums::cmce_pdu_type_ul::CmcePduTypeUl;

use super::subentities::cc_bs::CcBsSubentity;
use super::subentities::sds_bs::SdsBsSubentity;
use super::subentities::ss_bs::SsBsSubentity;

/// The CMCE entity of the base station. It routes each uplink CMCE PDU by its type to a
/// sub-entity:
///
/// - [`CcBsSubentity`]: call control. Group and individual calls, the latter simplex or duplex,
///   between MSes of the cell or with the network through Brew. Floor control, hangtime, and
///   D-SETUP repetition for late entry. It creates and releases the circuits in the shared state
///   through its [`CircuitMgr`](crate::cmce::components::circuit_mgr::CircuitMgr).
/// - [`SdsBsSubentity`]: SDS and status messages. It delivers SDS to an MS registered on the cell
///   or to a group with attached MSes on the cell, and status messages to a registered MS.
///   Otherwise it forwards them to Brew, if configured. SDS from Brew or from a Netcom `SendSds`
///   request is delivered only to an MS registered on the cell.
/// - [`SsBsSubentity`]: supplementary services. U-FACILITY is not implemented.
///
/// Over the Control SAP, call control gets the subscriber events of MM and the call events of
/// Brew. Over Netcom, CMCE answers `SendSds` and `GetCallStates`, and sends `CallState`
/// telemetry.
pub struct CmceBs {
    config: SharedConfig,
    control: Option<NetcomEntityLink>,

    cc: CcBsSubentity,
    sds: SdsBsSubentity,
    ss: SsBsSubentity,
}

impl CmceBs {
    pub fn new(config: SharedConfig, state: StackState, control: Option<NetcomEntityLink>) -> Self {
        let telemetry = control.as_ref().map(|c| c.telemetry_sink());
        Self {
            config: config.clone(),
            control,
            sds: SdsBsSubentity::new(config.clone(), state.clone()),
            cc: CcBsSubentity::new(config.clone(), state, telemetry),
            ss: SsBsSubentity::new(),
        }
    }

    pub fn rx_lcmc_mle_unitdata_ind(&mut self, _queue: &mut MessageQueue, mut message: SapMsg) {
        tracing::trace!("rx_lcmc_mle_unitdata_ind");

        // Handle the incoming unit data indication
        let SapMsgInner::LcmcMleUnitdataInd(prim) = &mut message.msg else {
            panic!();
        };
        let Some(bits) = prim.sdu.peek_bits(5) else {
            tracing::warn!("insufficient bits: {}", prim.sdu.dump_bin());
            return;
        };
        let Ok(pdu_type) = CmcePduTypeUl::try_from(bits) else {
            tracing::warn!("invalid pdu type: {} in {}", bits, prim.sdu.dump_bin());
            return;
        };

        match pdu_type {
            CmcePduTypeUl::UAlert
            | CmcePduTypeUl::UConnect
            | CmcePduTypeUl::UDisconnect
            | CmcePduTypeUl::UInfo
            | CmcePduTypeUl::URelease
            | CmcePduTypeUl::USetup
            | CmcePduTypeUl::UTxCeased
            | CmcePduTypeUl::UTxDemand
            | CmcePduTypeUl::UCallRestore => {
                self.cc.route_xx_deliver(_queue, message);
            }
            CmcePduTypeUl::UStatus => {
                self.sds.route_status_deliver(_queue, message);
            }
            CmcePduTypeUl::USdsData => {
                self.sds.route_rf_deliver(_queue, message);
            }
            CmcePduTypeUl::UFacility => {
                unimplemented_log!("{:?}", pdu_type);
                // self.ss.route_xx_deliver(_queue, message);
            }
            CmcePduTypeUl::CmceFunctionNotSupported => {
                unimplemented_log!("{:?}", pdu_type);
            }
        };
    }
}

impl TetraEntityTrait for CmceBs {
    fn entity(&self) -> TetraEntity {
        TetraEntity::Cmce
    }

    fn set_config(&mut self, config: SharedConfig) {
        self.config = config;
    }

    fn tick_start(&mut self, queue: &mut MessageQueue) {
        // Propagate tick to subentities
        self.cc.tick_start(queue);

        // Process incoming control commands, if control link is enabled
        if let Some(cep) = &self.control {
            while let Some(cmd) = cep.try_recv() {
                match cmd {
                    NetcomRequest::SendSds { handle, .. } => {
                        let success = self.sds.rx_sds_from_control(queue, cmd);
                        let response = NetcomResponse::SendSdsResponse { handle, success };
                        cep.put_response(response);
                    }
                    NetcomRequest::GetCallStates { handle } => {
                        let calls = self.cc.call_infos();
                        cep.put_response(NetcomResponse::CallStates { handle, calls });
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

        match message.sap {
            Sap::LcmcSap => match message.msg {
                SapMsgInner::LcmcMleUnitdataInd(_) => {
                    self.rx_lcmc_mle_unitdata_ind(queue, message);
                }
                _ => {
                    panic!("Unexpected message on LcmcSap: {:?}", message.msg);
                }
            },
            Sap::Control => match message.msg {
                SapMsgInner::BrewCallEvent(event) => {
                    self.cc.rx_brew_event(queue, event);
                }
                SapMsgInner::MmSubscriberEvent(event) => {
                    self.cc.rx_subscriber_event(queue, event);
                }
                SapMsgInner::CmceSdsData(_) => {
                    self.sds.rx_sds_from_brew(queue, message);
                }
                _ => {
                    panic!("Unexpected control message: {:?}", message.msg);
                }
            },
            _ => {
                panic!("Unexpected SAP: {:?}", message.sap);
            }
        }
    }
}
