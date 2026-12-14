mod common;

use tetra_config::bluestation_bs::StackMode;
use tetra_core::tetra_entities::TetraEntity;
use tetra_core::{BitBuffer, SsiType, TdmaTime, TetraAddress, debug};
use tetra_pdus::mm::enums::location_update_type::LocationUpdateType;
use tetra_pdus::mm::enums::mm_pdu_type_dl::MmPduTypeDl;
use tetra_pdus::mm::fields::ciphering_parameters::CipheringParameters;
use tetra_pdus::mm::pdus::d_location_update_accept::DLocationUpdateAccept;
use tetra_pdus::mm::pdus::d_mm_status::DMmStatus;
use tetra_pdus::mm::pdus::u_location_update_demand::ULocationUpdateDemand;
use tetra_saps::control::subscriber::MmSubscriberEvent;
use tetra_saps::lmm::{LmmMleUnitdataInd, LmmMleUnregisteredInd};
use tetra_saps::{Sap, SapMsg, SapMsgInner};

use crate::common::ComponentTest;

#[test]
fn test_u_mm_status_energy_saving() {
    // Motorola requesting power management (ChangeOfEnergySavingModeRequest)
    debug::setup_logging_verbose();
    let test_vec1 = "00110000010010";
    let dltime_vec1 = TdmaTime::default().add_timeslots(2); // Downlink time: 0/1/1/3
    // let ultime_vec1 = dltime_vec1.add_timeslots(-2); // Uplink time: 0/1/1/1
    let test_prim1 = LmmMleUnitdataInd {
        aie_encryption: false,
        sdu: BitBuffer::from_bitstr(test_vec1),
        handle: 0,
        received_address: TetraAddress {
            ssi_type: SsiType::Issi,
            ssi: 2040814,
        },
    };
    let test_sapmsg1 = SapMsg {
        sap: Sap::LmmSap,
        src: TetraEntity::Mle,
        dest: TetraEntity::Mm,
        msg: SapMsgInner::LmmMleUnitdataInd(test_prim1),
    };

    // Setup testing stack
    let mut test = ComponentTest::new(StackMode::Bs, Some(dltime_vec1));
    let components = vec![TetraEntity::Mm];
    let sinks: Vec<TetraEntity> = vec![TetraEntity::Mle];
    test.populate_entities(components, sinks);

    // Submit and process message
    test.submit_message(test_sapmsg1);
    test.run_stack(Some(1));
    let sink_msgs = test.dump_sinks();

    // Energy saving mode requests now get a D-MM-STATUS ChangeOfEnergySavingModeResponse
    assert_eq!(sink_msgs.len(), 1);

    // Parse the response and verify it's a D-MM-STATUS
    let SapMsgInner::LmmMleUnitdataReq(ref resp_prim) = sink_msgs[0].msg else {
        panic!("Expected LmmMleUnitdataReq");
    };
    let mut resp_sdu = BitBuffer::from_bitstr(&resp_prim.sdu.to_bitstr());
    let resp_pdu = DMmStatus::from_bitbuf(&mut resp_sdu).expect("Failed parsing D-MM-STATUS response");
    assert_eq!(
        resp_pdu.status_downlink,
        tetra_pdus::mm::enums::status_downlink::StatusDownlink::ChangeOfEnergySavingModeResponse
    );
    assert!(resp_pdu.energy_saving_information.is_some());
}

fn location_update_demand(
    issi: u32,
    location_update_type: LocationUpdateType,
    ciphering_parameters: Option<CipheringParameters>,
) -> SapMsg {
    let pdu = ULocationUpdateDemand {
        location_update_type,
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
    };
    let mut sdu = BitBuffer::new_autoexpand(32);
    pdu.to_bitbuf(&mut sdu).unwrap();
    sdu.seek(0);
    SapMsg {
        sap: Sap::LmmSap,
        src: TetraEntity::Mle,
        dest: TetraEntity::Mm,
        msg: SapMsgInner::LmmMleUnitdataInd(LmmMleUnitdataInd {
            aie_encryption: false,
            sdu,
            handle: 0,
            received_address: TetraAddress {
                ssi_type: SsiType::Issi,
                ssi: issi,
            },
        }),
    }
}

fn accepts(msgs: &[SapMsg]) -> Vec<DLocationUpdateAccept> {
    msgs.iter()
        .filter_map(|m| match &m.msg {
            SapMsgInner::LmmMleUnitdataReq(prim) => {
                let mut sdu = BitBuffer::from_bitstr(&prim.sdu.to_bitstr());
                DLocationUpdateAccept::from_bitbuf(&mut sdu).ok()
            }
            _ => None,
        })
        .collect()
}

fn accept_reporter(msgs: &[SapMsg]) -> tetra_saps::TxReporter {
    msgs.iter()
        .find_map(|m| {
            let SapMsgInner::LmmMleUnitdataReq(prim) = &m.msg else {
                return None;
            };
            let mut sdu = BitBuffer::from_bitstr(&prim.sdu.to_bitstr());
            DLocationUpdateAccept::from_bitbuf(&mut sdu).ok()?;
            Some(prim.tx_reporter.clone().expect("location accept must have a reporter"))
        })
        .expect("location accept sent")
}

fn acknowledge_accept(msgs: &[SapMsg]) {
    let reporter = accept_reporter(msgs);
    reporter.mark_transmitted();
    reporter.mark_acknowledged();
}

fn registers(msgs: &[SapMsg]) -> usize {
    msgs.iter()
        .filter(|m| matches!(m.msg, SapMsgInner::MmSubscriberEvent(MmSubscriberEvent::Register { .. })))
        .count()
}

#[test]
fn test_ms_initiated_authentication_sends_reject() {
    use tetra_crypto::enums::authentication_reject_reason::AuthenticationRejectReason;
    use tetra_crypto::pdus::{DAuthenticationReject, UAuthenticationDemand};
    use tetra_pdus::mm::fields::authentication_uplink::AuthenticationUplink;

    const ISSI: u32 = 2040814;
    for embedded in [false, true] {
        let mut test = ComponentTest::new(StackMode::Bs, None);
        test.populate_entities(vec![TetraEntity::Mm], vec![TetraEntity::Mle, TetraEntity::Cmce]);
        let mut message = location_update_demand(ISSI, LocationUpdateType::ItsiAttach, None);
        let SapMsgInner::LmmMleUnitdataInd(prim) = &mut message.msg else {
            unreachable!()
        };
        let mut sdu = BitBuffer::new_autoexpand(128);
        if embedded {
            let mut pdu = ULocationUpdateDemand::from_bitbuf(&mut prim.sdu).unwrap();
            pdu.authentication_uplink = Some(AuthenticationUplink {
                ck_request_flag: false,
                rand2: Some([0xAB; 10]),
            });
            pdu.to_bitbuf(&mut sdu).unwrap();
        } else {
            UAuthenticationDemand {
                rand2: [0xAB; 10],
                proprietary: None,
            }
            .to_bitbuf(&mut sdu)
            .unwrap();
        }
        sdu.seek(0);
        prim.sdu = sdu;
        prim.handle = 7;
        test.submit_message(message);
        test.run_stack(Some(1));
        let msgs = test.dump_sinks();
        let replies: Vec<_> = msgs
            .iter()
            .filter_map(|msg| match &msg.msg {
                SapMsgInner::LmmMleUnitdataReq(prim) => Some(prim),
                _ => None,
            })
            .collect();
        assert_eq!(replies.len(), if embedded { 2 } else { 1 });
        assert_eq!(replies[0].address.ssi, ISSI);
        assert_eq!(replies[0].address.ssi_type, SsiType::Issi);
        assert_eq!(replies[0].handle, 7);
        assert_eq!(replies[0].layer2service, tetra_saps::Layer2Service::Acknowledged);
        let mut sdu = BitBuffer::from_bitstr(&replies[0].sdu.to_bitstr());
        let reject = DAuthenticationReject::from_bitbuf(&mut sdu).unwrap();
        assert_eq!(reject.authentication_reject_reason, AuthenticationRejectReason::AuthNotSupported);
        assert_eq!(sdu.get_len_remaining(), 0);
        assert_eq!(accepts(&msgs).len(), usize::from(embedded));
        assert!(!test.state.with_subscribers(|s| s.is_registered(ISSI)));
        if embedded {
            acknowledge_accept(&msgs);
            test.run_stack(Some(1));
            assert!(test.state.with_subscribers(|s| s.is_registered(ISSI)));
        }
    }
}

#[test]
fn test_registration_without_auc_and_reregistration() {
    const ISSI: u32 = 2040814;
    let mut test = ComponentTest::new(StackMode::Bs, None);
    test.populate_entities(vec![TetraEntity::Mm], vec![TetraEntity::Mle, TetraEntity::Cmce]);

    test.submit_message(location_update_demand(ISSI, LocationUpdateType::ItsiAttach, None));
    test.run_stack(Some(1));
    let msgs = test.dump_sinks();
    assert_eq!(accepts(&msgs).len(), 1);
    assert_eq!(registers(&msgs), 0);
    assert!(!test.state.with_subscribers(|s| s.is_registered(ISSI)));
    acknowledge_accept(&msgs);
    test.run_stack(Some(1));
    assert_eq!(registers(&test.dump_sinks()), 1);
    assert!(test.state.with_subscribers(|s| s.is_registered(ISSI)));

    // A registered MS updating its location gets accepted again, without a
    // second Register event
    test.submit_message(location_update_demand(ISSI, LocationUpdateType::PeriodicLocationUpdating, None));
    test.run_stack(Some(1));
    let msgs = test.dump_sinks();
    assert_eq!(accepts(&msgs).len(), 1);
    assert_eq!(registers(&msgs), 0);
    acknowledge_accept(&msgs);
    test.run_stack(Some(1));
    assert_eq!(registers(&test.dump_sinks()), 0);
    assert!(test.state.with_subscribers(|s| s.is_registered(ISSI)));
}

fn unregistered_ind(issi: u32) -> SapMsg {
    SapMsg {
        sap: Sap::LmmSap,
        src: TetraEntity::Mle,
        dest: TetraEntity::Mm,
        msg: SapMsgInner::LmmMleUnregisteredInd(LmmMleUnregisteredInd {
            handle: 0,
            address: TetraAddress::issi(issi),
        }),
    }
}

/// ISSI and group report flag of each D-LOCATION UPDATE COMMAND sent
fn location_update_commands(msgs: &[SapMsg]) -> Vec<(u32, bool)> {
    msgs.iter()
        .filter_map(|m| match &m.msg {
            SapMsgInner::LmmMleUnitdataReq(prim) => {
                let pdu_type = MmPduTypeDl::try_from(prim.sdu.peek_bits_startoffset(0, 4)?).ok()?;
                let group_report = prim.sdu.peek_bits_startoffset(4, 1)? == 1;
                (pdu_type == MmPduTypeDl::DLocationUpdateCommand).then_some((prim.address.ssi, group_report))
            }
            _ => None,
        })
        .collect()
}

#[test]
fn test_unregistered_ms_is_asked_to_register() {
    const ISSI: u32 = 2040814;
    let mut test = ComponentTest::new(StackMode::Bs, None);
    test.populate_entities(vec![TetraEntity::Mm], vec![TetraEntity::Mle, TetraEntity::Cmce]);

    test.submit_message(unregistered_ind(ISSI));
    test.run_stack(Some(1));
    let commands = location_update_commands(&test.dump_sinks());
    assert_eq!(commands, vec![(ISSI, true)]);

    // Not while the MS is registering
    test.submit_message(location_update_demand(ISSI, LocationUpdateType::ItsiAttach, None));
    test.run_stack(Some(1));
    assert_eq!(accepts(&test.dump_sinks()).len(), 1);
    test.submit_message(unregistered_ind(ISSI));
    test.run_stack(Some(1));
    assert!(location_update_commands(&test.dump_sinks()).is_empty());
}

/// `config` with a subscriber service, the authentication centre MM asks
fn with_subscriber_service(config: &tetra_config::bluestation_bs::SharedConfig) -> tetra_config::bluestation_bs::SharedConfig {
    use tetra_netcom::client::config::CfgNetcom;
    use tetra_netcom::protocols::netcom::NetcomServiceUsage;
    let mut cfg = (*config.config()).clone();
    cfg.netcom.push(CfgNetcom {
        host: "127.0.0.1".to_string(),
        port: 9003,
        use_tls: false,
        ca_cert: None,
        credentials: None,
        usage: [NetcomServiceUsage::SubscriberService].into(),
        authorizations: Default::default(),
    });
    tetra_config::bluestation_bs::SharedConfig::from_parts(cfg)
}

#[test]
fn test_detach_cancels_pending_registration() {
    use tetra_entities::mm::mm_bs::MmBs;
    use tetra_entities::netcom::helpers;
    use tetra_entities::{MessageQueue, TetraEntityTrait};
    use tetra_netcom::protocols::netcom::response::NetcomResponse;
    use tetra_pdus::mm::pdus::u_itsi_detach::UItsiDetach;

    const ISSI: u32 = 2040814;
    for already_registered in [false, true] {
        let test = ComponentTest::new(StackMode::Bs, None);
        if already_registered {
            test.state.with_subscribers(|s| s.register(ISSI, None, None));
        }
        let mut links = helpers::build_all_links();
        let queries = links.query_receivers.remove(&TetraEntity::Mm).unwrap();
        let responses = links.query_resp_senders.remove(&TetraEntity::Mm).unwrap();
        let mut mm = MmBs::new(
            with_subscriber_service(&test.config),
            test.state.clone(),
            links.endpoints.remove(&TetraEntity::Mm),
        );
        let mut queue = MessageQueue::new();
        let drain = |queue: &mut MessageQueue| std::iter::from_fn(|| queue.pop_front()).collect::<Vec<_>>();

        mm.rx_prim(&mut queue, location_update_demand(ISSI, LocationUpdateType::ItsiAttach, None));
        let old_handle = queries.try_recv().unwrap().get_handle();
        assert!(drain(&mut queue).is_empty());

        let mut sdu = BitBuffer::new_autoexpand(32);
        UItsiDetach {
            address_extension: None,
            proprietary: None,
        }
        .to_bitbuf(&mut sdu)
        .unwrap();
        sdu.seek(0);
        mm.rx_prim(
            &mut queue,
            SapMsg {
                sap: Sap::LmmSap,
                src: TetraEntity::Mle,
                dest: TetraEntity::Mm,
                msg: SapMsgInner::LmmMleUnitdataInd(LmmMleUnitdataInd {
                    aie_encryption: false,
                    sdu,
                    handle: 1,
                    received_address: TetraAddress::issi(ISSI),
                }),
            },
        );
        assert!(!test.state.with_subscribers(|s| s.is_registered(ISSI)));
        drain(&mut queue);

        responses
            .send(NetcomResponse::AuthAuthorizeMs {
                handle: old_handle,
                is_authorized: true,
                auth_data: None,
            })
            .unwrap();
        mm.tick_start(&mut queue);
        assert!(
            !test.state.with_subscribers(|s| s.is_registered(ISSI)),
            "late AuC reply must not undo detach"
        );
        assert!(
            drain(&mut queue).is_empty(),
            "cancelled registration must not produce replies or events"
        );

        // Detach does not prevent a fresh registration with a new AuC query.
        mm.rx_prim(&mut queue, location_update_demand(ISSI, LocationUpdateType::ItsiAttach, None));
        let handle = queries.try_recv().unwrap().get_handle();
        assert_ne!(handle, old_handle);
        responses
            .send(NetcomResponse::AuthAuthorizeMs {
                handle,
                is_authorized: true,
                auth_data: None,
            })
            .unwrap();
        mm.tick_start(&mut queue);
        let msgs = drain(&mut queue);
        assert_eq!(accepts(&msgs).len(), 1);
        assert_eq!(registers(&msgs), 0);
        assert!(!test.state.with_subscribers(|s| s.is_registered(ISSI)));
        acknowledge_accept(&msgs);
        mm.tick_start(&mut queue);
        assert_eq!(registers(&drain(&mut queue)), 1);
        assert!(test.state.with_subscribers(|s| s.is_registered(ISSI)));
    }
}

#[test]
fn test_authenticated_registration_waits_for_layer2_ack() {
    tetra_crypto::require_aie!(Tea2);
    for mutual in [false, true] {
        authenticated_registration_waits_for_layer2_ack(mutual);
    }
}

fn authenticated_registration_waits_for_layer2_ack(mutual: bool) {
    use tetra_core::SecurityClass;
    use tetra_crypto::components::aie::{
        AieAlg,
        keys::{Cck, Dck},
    };
    use tetra_crypto::components::otar::cck::seal_cck;
    use tetra_crypto::pdus::{DAuthenticationResult, UAuthenticationResponse, UAuthenticationResult};
    use tetra_entities::mm::mm_bs::MmBs;
    use tetra_entities::netcom::helpers;
    use tetra_entities::{MessageQueue, TetraEntityTrait};
    use tetra_netcom::protocols::netcom::{response::NetcomResponse, subscriber_service::AuthData};
    use tetra_pdus::mm::fields::{
        authentication_uplink::AuthenticationUplink, group_identity_location_demand::GroupIdentityLocationDemand,
        group_identity_uplink::GroupIdentityUplink,
    };

    const ISSI: u32 = 2040814;
    let test = ComponentTest::new(StackMode::Bs, None);
    test.state.with_crypto_state(|cs| {
        cs.cck_set_current(Cck {
            cck_id: 1,
            key: [0x22; 10],
        });
        cs.class_switch(SecurityClass::Class3).unwrap();
    });
    let mut links = helpers::build_all_links();
    let queries = links.query_receivers.remove(&TetraEntity::Mm).unwrap();
    let responses = links.query_resp_senders.remove(&TetraEntity::Mm).unwrap();
    let mut mm = MmBs::new(
        with_subscriber_service(&test.config),
        test.state.clone(),
        links.endpoints.remove(&TetraEntity::Mm),
    );
    let mut queue = MessageQueue::new();
    let drain = |queue: &mut MessageQueue| std::iter::from_fn(|| queue.pop_front()).collect::<Vec<_>>();

    let cp = CipheringParameters {
        ksg_number: 2, // TEA3
        sck_number: None,
        tm_sck_otar: Some(false),
        dm_sck_otar: Some(false),
        gck_otar: Some(false),
        security_information_protocol_support: Some(false),
        sck_otar_for_setb: Some(false),
    };
    let mut message = location_update_demand(ISSI, LocationUpdateType::ItsiAttach, Some(cp));
    let SapMsgInner::LmmMleUnitdataInd(prim) = &mut message.msg else {
        unreachable!()
    };
    let mut demand = ULocationUpdateDemand::from_bitbuf(&mut prim.sdu).unwrap();
    demand.authentication_uplink = Some(AuthenticationUplink {
        ck_request_flag: true,
        rand2: None,
    });
    demand.group_identity_location_demand = Some(GroupIdentityLocationDemand {
        group_identity_attach_detach_mode: 1,
        group_identity_uplink: Some(vec![GroupIdentityUplink {
            class_of_usage: Some(0),
            group_identity_detachment_uplink: None,
            gssi: Some(100),
            address_extension: None,
            vgssi: None,
        }]),
    });
    let mut sdu = BitBuffer::new_autoexpand(128);
    demand.to_bitbuf(&mut sdu).unwrap();
    sdu.seek(0);
    prim.sdu = sdu;
    mm.rx_prim(&mut queue, message);
    responses
        .send(NetcomResponse::AuthAuthorizeMs {
            handle: queries.try_recv().unwrap().get_handle(),
            is_authorized: true,
            auth_data: Some(AuthData::Secure {
                rs: [1; 10],
                rand1: [2; 10],
            }),
        })
        .unwrap();
    mm.tick_start(&mut queue);
    drain(&mut queue);

    let mut sdu = BitBuffer::new_autoexpand(64);
    UAuthenticationResponse {
        res1: 42,
        rand2: mutual.then_some([3; 10]),
        proprietary: None,
    }
    .to_bitbuf(&mut sdu)
    .unwrap();
    sdu.seek(0);
    mm.rx_prim(
        &mut queue,
        SapMsg {
            sap: Sap::LmmSap,
            src: TetraEntity::Mle,
            dest: TetraEntity::Mm,
            msg: SapMsgInner::LmmMleUnitdataInd(LmmMleUnitdataInd {
                aie_encryption: false,
                sdu,
                handle: 1,
                received_address: TetraAddress::issi(ISSI),
            }),
        },
    );
    responses
        .send(NetcomResponse::AuthVerifyMsResponse {
            handle: queries.try_recv().unwrap().get_handle(),
            ms_authenticated: true,
            res2: mutual.then_some(43),
            dck: Some([0x88; 10]),
        })
        .unwrap();
    mm.tick_start(&mut queue);
    let msgs = drain(&mut queue);
    assert_eq!(msgs.len(), 1, "only the authentication result is sent before its ACK");
    let SapMsgInner::LmmMleUnitdataReq(prim) = &msgs[0].msg else {
        panic!("expected MM downlink");
    };
    let mut sdu = BitBuffer::from_bitstr(&prim.sdu.to_bitstr());
    assert!(DAuthenticationResult::from_bitbuf(&mut sdu).unwrap().result1);
    let reporter = prim.tx_reporter.as_ref().expect("MM must forward the result reporter");
    reporter.mark_transmitted();
    mm.tick_start(&mut queue);
    assert!(drain(&mut queue).is_empty());
    assert!(!test.state.with_subscribers(|s| s.is_registered(ISSI)));

    reporter.mark_acknowledged();
    mm.tick_start(&mut queue);
    if mutual {
        assert!(drain(&mut queue).is_empty(), "the authentication result ACK cannot replace R2");
        let mut sdu = BitBuffer::new_autoexpand(32);
        UAuthenticationResult {
            result2: true,
            res1: None,
            proprietary: None,
        }
        .to_bitbuf(&mut sdu)
        .unwrap();
        sdu.seek(0);
        mm.rx_prim(
            &mut queue,
            SapMsg {
                sap: Sap::LmmSap,
                src: TetraEntity::Mle,
                dest: TetraEntity::Mm,
                msg: SapMsgInner::LmmMleUnitdataInd(LmmMleUnitdataInd {
                    aie_encryption: false,
                    sdu,
                    handle: 2,
                    received_address: TetraAddress::issi(ISSI),
                }),
            },
        );
        mm.tick_start(&mut queue);
    }
    let msgs = drain(&mut queue);
    let pdus = accepts(&msgs);
    assert_eq!(pdus.len(), 1);
    let provision = pdus[0]
        .authentication_downlink
        .as_ref()
        .unwrap()
        .ck_provision_information
        .as_ref()
        .unwrap();
    assert_eq!(
        provision.cck_information.as_ref().unwrap().current_scck,
        Some(
            seal_cck(
                &Cck {
                    cck_id: 1,
                    key: [0x22; 10]
                },
                &Dck {
                    issi: ISSI,
                    key: [0x88; 10]
                },
            )
            .sealed
        ),
        "the pending DCK must be available for CCK sealing"
    );
    assert_eq!(
        pdus[0]
            .group_identity_location_accept
            .as_ref()
            .unwrap()
            .group_identity_downlink
            .as_ref()
            .unwrap()[0]
            .gssi,
        Some(100)
    );
    assert_eq!(msgs.len(), 1, "registration and group events must wait for the accept ACK");
    assert_eq!(registers(&msgs), 0);
    assert!(
        !test.state.with_subscribers(|s| s.is_registered(ISSI)),
        "the DCK must stay pending until the location accept ACK"
    );
    let reporter = accept_reporter(&msgs);
    reporter.mark_transmitted();
    mm.tick_start(&mut queue);
    assert!(drain(&mut queue).is_empty());
    assert!(!test.state.with_subscribers(|s| s.is_registered(ISSI)));
    reporter.mark_acknowledged();
    mm.tick_start(&mut queue);
    let msgs = drain(&mut queue);
    assert_eq!(registers(&msgs), 1);
    assert!(msgs.iter().any(|msg| matches!(&msg.msg,
        SapMsgInner::MmSubscriberEvent(MmSubscriberEvent::Affiliate { issi: ISSI, groups }) if groups == &[100]
    )));
    assert_eq!(test.state.with_subscribers(|s| s.get_attached_groups(ISSI)), Some([100].into()));
    assert_eq!(
        test.state
            .with_subscribers(|s| s.get_subscriber(ISSI).unwrap().get_dck().unwrap().key),
        [0x88; 10]
    );
    assert_eq!(
        test.state.with_subscribers(|s| s.get_subscriber(ISSI).unwrap().get_cipher()),
        Some(AieAlg::Tea3)
    );
    mm.tick_start(&mut queue);
    assert!(drain(&mut queue).is_empty(), "registration is announced once");
}
