//! Stands in for MLE and the radios beyond it, which a virtual cell does not have. CMCE signalling
//! towards the air interface ends here. An individual call to one of the virtual subscribers is
//! answered as the called radio would (ETSI EN 300 392-2 clause 14.5.1.1); everything else is
//! discarded.
//!
//! With on/off hook signalling the radio alerts at once (U-ALERT) and the user picks up after the
//! configured delay (U-CONNECT). With direct set-up signalling no user is involved, so the radio
//! connects at once. Like a real radio, it only knows what it hears: a D-RELEASE or D-DISCONNECT
//! for a call that is still ringing hangs it up.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use tetra_core::tetra_entities::TetraEntity;
use tetra_core::{BitBuffer, SsiType, TetraAddress};
use tetra_entities::{MessageQueue, TetraEntityTrait};
use tetra_pdus::cmce::enums::cmce_pdu_type_dl::CmcePduTypeDl;
use tetra_pdus::cmce::pdus::{d_disconnect::DDisconnect, d_release::DRelease, d_setup::DSetup, u_alert::UAlert, u_connect::UConnect};
use tetra_saps::control::enums::communication_type::CommunicationType;
use tetra_saps::lcmc::{LcmcMleUnitdataInd, LcmcMleUnitdataReq};
use tetra_saps::{Sap, SapMsg, SapMsgInner};

use crate::{TIMESLOT_DEN, TIMESLOT_NUM_NS};

/// An individual call ringing at a virtual radio
struct Ringing {
    issi: u32,
    duplex: bool,
    /// Tick at which the user picks up
    pickup_at: u64,
}

pub struct VirtualRadios {
    subscribers: HashSet<u32>,
    pickup_ticks: u64,
    ticks: u64,
    /// Calls ringing, by call identifier
    ringing: HashMap<u16, Ringing>,
}

impl VirtualRadios {
    pub fn new(subscribers: impl IntoIterator<Item = u32>, pickup_delay: Duration) -> Self {
        let ticks = (pickup_delay.as_nanos() * TIMESLOT_DEN as u128).div_ceil(TIMESLOT_NUM_NS as u128);
        Self {
            subscribers: subscribers.into_iter().collect(),
            pickup_ticks: ticks as u64,
            ticks: 0,
            ringing: HashMap::new(),
        }
    }

    fn rx_d_setup(&mut self, queue: &mut MessageQueue, address: TetraAddress, sdu: &mut BitBuffer) {
        let pdu = match DSetup::from_bitbuf(sdu) {
            Ok(pdu) => pdu,
            Err(e) => {
                tracing::warn!("virtual radios: failed parsing D-SETUP: {:?}", e);
                return;
            }
        };
        let individual = pdu.basic_service_information.communication_type == CommunicationType::P2p;
        if !individual || address.ssi_type != SsiType::Issi || !self.subscribers.contains(&address.ssi) {
            return;
        }
        let call_id = pdu.call_identifier;
        let issi = address.ssi;
        let duplex = pdu.simplex_duplex_selection;
        tracing::info!(
            "virtual radio {}: individual call call_id={} from {:?} ({}, {})",
            issi,
            call_id,
            pdu.calling_party_address_ssi,
            if pdu.hook_method_selection {
                "on/off hook"
            } else {
                "direct set-up"
            },
            if duplex { "duplex" } else { "simplex" },
        );

        if !pdu.hook_method_selection {
            self.ringing.remove(&call_id);
            return Self::answer(queue, issi, call_id, false, duplex);
        }

        // The radio accepts the requested service as offered; the old hook field is now
        // Reserved and shall be 1 (ETSI EN 300 392-2 clause 14.7.2.1, note 1).
        let alert = UAlert {
            call_identifier: call_id,
            reserved: true,
            simplex_duplex_selection: duplex,
            basic_service_information: None,
            facility: None,
            proprietary: None,
        };
        let mut sdu = BitBuffer::new_autoexpand(20);
        alert.to_bitbuf(&mut sdu).expect("Failed to serialize UAlert");
        queue.push_back(Self::indication(issi, sdu));

        if self.pickup_ticks == 0 {
            self.ringing.remove(&call_id);
            return Self::answer(queue, issi, call_id, true, duplex);
        }
        self.ringing.insert(
            call_id,
            Ringing {
                issi,
                duplex,
                pickup_at: self.ticks + self.pickup_ticks,
            },
        );
    }

    /// The call is cleared, possibly before the user picked up.
    fn hang_up(&mut self, address: TetraAddress, call_id: u16) {
        if let Some(call) = self.ringing.remove(&call_id) {
            tracing::info!("virtual radio {}: call_id={} cleared while ringing", call.issi, call_id);
        } else if address.ssi_type == SsiType::Issi && self.subscribers.contains(&address.ssi) {
            tracing::info!("virtual radio {}: released call_id={}", address.ssi, call_id);
        }
    }

    fn answer(queue: &mut MessageQueue, issi: u32, call_id: u16, hook: bool, duplex: bool) {
        tracing::info!("virtual radio {}: answering call_id={}", issi, call_id);
        let connect = UConnect {
            call_identifier: call_id,
            hook_method_selection: hook,
            simplex_duplex_selection: duplex,
            basic_service_information: None,
            facility: None,
            proprietary: None,
        };
        let mut sdu = BitBuffer::new_autoexpand(20);
        connect.to_bitbuf(&mut sdu).expect("Failed to serialize UConnect");
        queue.push_back(Self::indication(issi, sdu));
    }

    /// A PDU from a virtual radio, as MLE hands it up to CMCE
    fn indication(issi: u32, mut sdu: BitBuffer) -> SapMsg {
        sdu.seek(0);
        SapMsg {
            sap: Sap::LcmcSap,
            src: TetraEntity::Mle,
            dest: TetraEntity::Cmce,
            msg: SapMsgInner::LcmcMleUnitdataInd(LcmcMleUnitdataInd {
                aie_encryption: false,
                sdu,
                handle: 0,
                endpoint_id: 0,
                link_id: 0,
                received_tetra_address: TetraAddress::new(issi, SsiType::Issi),
                chan_change_resp_req: false,
                chan_change_handle: None,
            }),
        }
    }

    fn rx_cmce_pdu(&mut self, queue: &mut MessageQueue, mut req: LcmcMleUnitdataReq) {
        
        // Simulate transmission and/or reception confirmation even when the virtual radios do not act on the PDU.
        if let Some(reporter) = &req.tx_reporter {
            match req.layer2service {
                tetra_saps::Layer2Service::Acknowledged => reporter.mark_acknowledged(),
                tetra_saps::Layer2Service::Unacknowledged => reporter.mark_transmitted(),
                // Not sure what to do about this one, but it should not really matter
                tetra_saps::Layer2Service::Todo => reporter.mark_transmitted(),
            }
        }
        let Some(bits) = req.sdu.peek_bits(5) else {
            return;
        };
        let Ok(pdu_type) = CmcePduTypeDl::try_from(bits) else {
            return;
        };
        match pdu_type {
            CmcePduTypeDl::DSetup => self.rx_d_setup(queue, req.main_address, &mut req.sdu),
            CmcePduTypeDl::DRelease => {
                if let Ok(pdu) = DRelease::from_bitbuf(&mut req.sdu) {
                    self.hang_up(req.main_address, pdu.call_identifier);
                }
            }
            CmcePduTypeDl::DDisconnect => {
                if let Ok(pdu) = DDisconnect::from_bitbuf(&mut req.sdu) {
                    self.hang_up(req.main_address, pdu.call_identifier);
                }
            }
            _ => tracing::trace!("virtual radios: ignoring {}", pdu_type),
        }
    }
}

impl TetraEntityTrait for VirtualRadios {
    fn entity(&self) -> TetraEntity {
        TetraEntity::Mle
    }

    fn tick_start(&mut self, queue: &mut MessageQueue) {
        self.ticks += 1;
        let now = self.ticks;
        let due: Vec<u16> = self
            .ringing
            .iter()
            .filter(|(_, call)| call.pickup_at <= now)
            .map(|(call_id, _)| *call_id)
            .collect();
        for call_id in due {
            let call = self.ringing.remove(&call_id).expect("just found");
            Self::answer(queue, call.issi, call_id, true, call.duplex);
        }
    }

    fn rx_prim(&mut self, queue: &mut MessageQueue, message: SapMsg) {
        match message.msg {
            SapMsgInner::LcmcMleUnitdataReq(req) => self.rx_cmce_pdu(queue, req),
            _ => tracing::trace!("no air interface, discarding {:?} -> {:?}", message.src, message.dest),
        }
    }
}

#[cfg(test)]
mod tests {
    use tetra_pdus::cmce::enums::cmce_pdu_type_ul::CmcePduTypeUl;
    use tetra_pdus::cmce::enums::{call_timeout::CallTimeout, disconnect_cause::DisconnectCause, transmission_grant::TransmissionGrant};
    use tetra_pdus::cmce::fields::basic_service_information::BasicServiceInformation;
    use tetra_saps::control::enums::circuit_mode_type::CircuitModeType;

    use super::*;

    const RADIO: u32 = 1000101;

    fn request(sdu: BitBuffer, ssi: u32, ssi_type: SsiType) -> SapMsg {
        let mut sdu = sdu;
        sdu.seek(0);
        SapMsg {
            sap: Sap::LcmcSap,
            src: TetraEntity::Cmce,
            dest: TetraEntity::Mle,
            msg: SapMsgInner::LcmcMleUnitdataReq(LcmcMleUnitdataReq {
                sdu,
                handle: 0,
                endpoint_id: 0,
                link_id: 0,
                layer2service: tetra_saps::Layer2Service::Unacknowledged,
                pdu_prio: 0,
                layer2_qos: 0,
                stealing_permission: false,
                stealing_repeats_flag: false,
                chan_alloc: None,
                main_address: TetraAddress::new(ssi, ssi_type),
                tx_reporter: None,
            }),
        }
    }

    fn d_setup(call_id: u16, comm: CommunicationType, hook: bool, duplex: bool, ssi: u32, ssi_type: SsiType) -> SapMsg {
        let pdu = DSetup {
            call_identifier: call_id,
            call_time_out: CallTimeout::T5m,
            hook_method_selection: hook,
            simplex_duplex_selection: duplex,
            basic_service_information: BasicServiceInformation {
                circuit_mode_type: CircuitModeType::TchS,
                etee_encryption_flag: false,
                communication_type: comm,
                slots_per_frame: None,
                speech_service: Some(0),
            },
            transmission_grant: TransmissionGrant::GrantedToOtherUser,
            no_transmission_request_permission: false,
            call_priority: 0,
            notification_indicator: None,
            temporary_address: None,
            calling_party_address_ssi: Some(2000001),
            calling_party_extension: None,
            external_subscriber_number: None,
            facility: None,
            dm_ms_address: None,
            proprietary: None,
        };
        let mut sdu = BitBuffer::new_autoexpand(80);
        pdu.to_bitbuf(&mut sdu).unwrap();
        request(sdu, ssi, ssi_type)
    }

    fn individual(call_id: u16, hook: bool, duplex: bool) -> SapMsg {
        d_setup(call_id, CommunicationType::P2p, hook, duplex, RADIO, SsiType::Issi)
    }

    fn d_release(call_id: u16) -> SapMsg {
        let pdu = DRelease {
            call_identifier: call_id,
            disconnect_cause: DisconnectCause::UserRequestedDisconnection,
            notification_indicator: None,
            facility: None,
            proprietary: None,
        };
        let mut sdu = BitBuffer::new_autoexpand(20);
        pdu.to_bitbuf(&mut sdu).unwrap();
        request(sdu, RADIO, SsiType::Issi)
    }

    #[derive(Debug, PartialEq)]
    enum Sent {
        Alert { call_id: u16, duplex: bool },
        Connect { call_id: u16, hook: bool, duplex: bool },
    }

    /// The PDUs the radios sent to CMCE, checking they come from the radio
    fn sent(queue: &mut MessageQueue) -> Vec<Sent> {
        let mut out = Vec::new();
        while let Some(msg) = queue.pop_front() {
            assert_eq!((msg.src, msg.dest), (TetraEntity::Mle, TetraEntity::Cmce));
            let SapMsgInner::LcmcMleUnitdataInd(mut ind) = msg.msg else {
                panic!("{:?}", msg.msg)
            };
            let address = ind.received_tetra_address;
            assert_eq!((address.ssi, address.ssi_type), (RADIO, SsiType::Issi));
            match CmcePduTypeUl::try_from(ind.sdu.peek_bits(5).unwrap()).unwrap() {
                CmcePduTypeUl::UAlert => {
                    let pdu = UAlert::from_bitbuf(&mut ind.sdu).unwrap();
                    assert!(pdu.reserved);
                    out.push(Sent::Alert {
                        call_id: pdu.call_identifier,
                        duplex: pdu.simplex_duplex_selection,
                    });
                }
                CmcePduTypeUl::UConnect => {
                    let pdu = UConnect::from_bitbuf(&mut ind.sdu).unwrap();
                    out.push(Sent::Connect {
                        call_id: pdu.call_identifier,
                        hook: pdu.hook_method_selection,
                        duplex: pdu.simplex_duplex_selection,
                    });
                }
                other => panic!("unexpected {other}"),
            }
        }
        out
    }

    fn ticks(radios: &mut VirtualRadios, queue: &mut MessageQueue, n: u64) {
        for _ in 0..n {
            radios.tick_start(queue);
        }
    }

    #[test]
    fn test_without_delay_the_radio_alerts_and_answers_at_once() {
        let mut radios = VirtualRadios::new([RADIO], Duration::ZERO);
        let mut queue = MessageQueue::new();
        radios.rx_prim(&mut queue, individual(5, true, true));
        assert_eq!(
            sent(&mut queue),
            vec![
                Sent::Alert { call_id: 5, duplex: true },
                Sent::Connect {
                    call_id: 5,
                    hook: true,
                    duplex: true
                }
            ]
        );
        ticks(&mut radios, &mut queue, 100);
        assert!(sent(&mut queue).is_empty());
    }

    #[test]
    fn test_pickup_waits_for_the_delay() {
        // One second is 6000/85 = 70.6 timeslots, so the user picks up on the 71st tick
        let mut radios = VirtualRadios::new([RADIO], Duration::from_secs(1));
        let mut queue = MessageQueue::new();
        radios.rx_prim(&mut queue, individual(7, true, false));
        assert_eq!(sent(&mut queue), vec![Sent::Alert { call_id: 7, duplex: false }]);
        ticks(&mut radios, &mut queue, 70);
        assert!(sent(&mut queue).is_empty());
        ticks(&mut radios, &mut queue, 1);
        assert_eq!(
            sent(&mut queue),
            vec![Sent::Connect {
                call_id: 7,
                hook: true,
                duplex: false
            }]
        );
    }

    #[test]
    fn test_direct_set_up_is_answered_without_delay() {
        let mut radios = VirtualRadios::new([RADIO], Duration::from_secs(5));
        let mut queue = MessageQueue::new();
        radios.rx_prim(&mut queue, individual(9, false, true));
        assert_eq!(
            sent(&mut queue),
            vec![Sent::Connect {
                call_id: 9,
                hook: false,
                duplex: true
            }]
        );
    }

    #[test]
    fn test_release_while_ringing_hangs_up() {
        let mut radios = VirtualRadios::new([RADIO], Duration::from_secs(1));
        let mut queue = MessageQueue::new();
        radios.rx_prim(&mut queue, individual(3, true, true));
        sent(&mut queue);
        radios.rx_prim(&mut queue, d_release(3));
        ticks(&mut radios, &mut queue, 200);
        assert!(sent(&mut queue).is_empty());
    }

    #[test]
    fn test_downlink_receipts_are_transmitted() {
        let mut radios = VirtualRadios::new([RADIO], Duration::ZERO);
        let mut queue = MessageQueue::new();
        for mut msg in [d_setup(1, CommunicationType::P2mp, false, false, 91, SsiType::Gssi), d_release(1)] {
            let reporter = tetra_saps::TxReporter::new_unacked();
            let SapMsgInner::LcmcMleUnitdataReq(req) = &mut msg.msg else {
                panic!("expected unitdata request");
            };
            req.tx_reporter = Some(reporter.clone());
            radios.rx_prim(&mut queue, msg);
            assert!(reporter.is_transmitted());
            assert!(reporter.is_in_final_state());
        }
    }

    #[test]
    fn test_group_calls_and_other_radios_are_not_answered() {
        let mut radios = VirtualRadios::new([RADIO], Duration::ZERO);
        let mut queue = MessageQueue::new();
        radios.rx_prim(&mut queue, d_setup(1, CommunicationType::P2mp, false, false, 91, SsiType::Gssi));
        radios.rx_prim(&mut queue, d_setup(2, CommunicationType::P2p, true, true, 1000999, SsiType::Issi));
        radios.rx_prim(&mut queue, d_setup(3, CommunicationType::P2p, true, true, RADIO, SsiType::Gssi));
        assert!(queue.pop_front().is_none());
    }
}
