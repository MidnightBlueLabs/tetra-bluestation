mod common;

use common::ComponentTest;
use tetra_config::bluestation_bs::StackMode;
use tetra_core::tetra_entities::TetraEntity;
use tetra_core::{BitBuffer, SsiType, TdmaTime, TetraAddress, debug};
use tetra_entities::umac::subcomp::bs_frag::BsFragger;
use tetra_pdus::{
    llc::{
        consts::timers::T251_SENDER_RETRY_TIMER,
        pdus::{bl_ack::BlAck, bl_data::BlData},
    },
    umac::pdus::mac_resource::MacResource,
};
use tetra_saps::tla::TlaTlDataReqBl;
use tetra_saps::tma::{TmaUnitdataInd, TmaUnitdataReq};
use tetra_saps::{Sap, SapMsg, SapMsgInner, TxLifetime, TxReporter, TxState};

const PEER: TetraAddress = TetraAddress {
    ssi: 1234,
    ssi_type: SsiType::Issi,
};

fn acknowledged_request(test: &mut ComponentTest, receipt: TxReporter) -> TmaUnitdataReq {
    test.submit_message(SapMsg {
        sap: Sap::TlaSap,
        src: TetraEntity::Mle,
        dest: TetraEntity::Llc,
        msg: SapMsgInner::TlaTlDataReqBl(TlaTlDataReqBl {
            main_address: PEER,
            link_id: 0,
            endpoint_id: 0,
            tl_sdu: BitBuffer::from_bitstr("010001010000000000000010"),
            stealing_permission: false,
            subscriber_class: 0,
            fcs_flag: false,
            air_interface_encryption: None,
            stealing_repeats_flag: None,
            data_class_info: None,
            req_handle: 0,
            graceful_degradation: None,
            chan_alloc: None,
            tx_reporter: Some(receipt),
        }),
    });
    test.run_stack(Some(1));
    take_submission(test)
}

fn take_submission(test: &mut ComponentTest) -> TmaUnitdataReq {
    let messages = test.dump_sinks();
    assert_eq!(messages.len(), 1);
    let SapMsgInner::TmaUnitdataReq(request) = messages.into_iter().next().unwrap().msg else {
        panic!("expected LLC submission to MAC");
    };
    request
}

fn receive_ack(test: &mut ComponentTest, nr: u8) {
    let mut pdu = BitBuffer::new_autoexpand(8);
    BlAck { has_fcs: false, nr }.to_bitbuf(&mut pdu);
    pdu.seek(0);
    test.submit_message(SapMsg {
        sap: Sap::TmaSap,
        src: TetraEntity::Umac,
        dest: TetraEntity::Llc,
        msg: SapMsgInner::TmaUnitdataInd(TmaUnitdataInd {
            pdu: Some(pdu),
            main_address: PEER,
            scrambling_code: 0,
            endpoint_id: 1,
            new_endpoint_id: None,
            css_endpoint_id: None,
            aie_encryption: false,
            chan_change_response_req: false,
            chan_change_handle: None,
            chan_info: None,
        }),
    });
    test.deliver_all_messages();
}

#[test]
fn late_ack_accepts_an_earlier_transmission_and_cancels_the_queued_retry() {
    let mut test = ComponentTest::new(StackMode::Bs, None);
    test.populate_entities(vec![TetraEntity::Llc], vec![TetraEntity::Umac, TetraEntity::Mle]);
    let lifetime = TxLifetime::default();
    let receipt = TxReporter::new_scoped(&lifetime);
    let mut first = acknowledged_request(&mut test, receipt.clone());
    let ns = BlData::from_bitbuf(&mut first.pdu).unwrap().ns;
    first.tx_reporter.unwrap().mark_transmitted();

    test.run_stack(Some(T251_SENDER_RETRY_TIMER as usize + 1));
    let retry = take_submission(&mut test);
    assert_eq!(receipt.get_state(), TxState::Pending);
    let mut queued = BsFragger::new(
        MacResource {
            addr: Some(PEER),
            ..Default::default()
        },
        retry.pdu,
        retry.tx_reporter,
    );

    receive_ack(&mut test, ns ^ 1);
    assert_eq!(receipt.get_state(), TxState::Pending);
    assert!(!queued.is_cancelled());
    receive_ack(&mut test, ns);
    assert_eq!(receipt.get_state(), TxState::Acknowledged);
    assert!(queued.is_cancelled());
    let mut block = BitBuffer::new(268);
    assert!(queued.get_next_chunk(&mut block, test.state.get_dl_time(), &None));
    assert_eq!(block.get_len_written(), 0, "acknowledged retry must not go on air");
    assert_eq!(receipt.get_state(), TxState::Acknowledged);

    let next_receipt = TxReporter::new_scoped(&lifetime);
    assert!(!next_receipt.is_cancelled(), "ACK must not cancel the whole call");
    let mut next = acknowledged_request(&mut test, next_receipt.clone());
    let next_ns = BlData::from_bitbuf(&mut next.pdu).unwrap().ns;
    assert_eq!(next_ns, ns ^ 1);
    next.tx_reporter.unwrap().mark_transmitted();
    receive_ack(&mut test, next_ns);
    assert_eq!(next_receipt.get_state(), TxState::Acknowledged);
}

#[test]
fn ack_is_rejected_if_every_attempt_was_unsent_or_discarded() {
    let mut test = ComponentTest::new(StackMode::Bs, None);
    test.populate_entities(vec![TetraEntity::Llc], vec![TetraEntity::Umac, TetraEntity::Mle]);
    let receipt = TxReporter::new();
    let mut first = acknowledged_request(&mut test, receipt.clone());
    let ns = BlData::from_bitbuf(&mut first.pdu).unwrap().ns;
    receive_ack(&mut test, ns);
    assert_eq!(receipt.get_state(), TxState::Pending);

    first.tx_reporter.unwrap().mark_discarded();
    test.run_stack(Some(1));
    receive_ack(&mut test, ns);
    assert_eq!(receipt.get_state(), TxState::Discarded);

    test.run_stack(Some(T251_SENDER_RETRY_TIMER as usize));
    let retry = take_submission(&mut test);
    receive_ack(&mut test, ns);
    assert_eq!(receipt.get_state(), TxState::Pending);
    assert!(!retry.tx_reporter.unwrap().is_cancelled());
}

#[test]
fn call_cancellation_wins_over_a_late_ack_for_a_queued_retry() {
    let mut test = ComponentTest::new(StackMode::Bs, None);
    test.populate_entities(vec![TetraEntity::Llc], vec![TetraEntity::Umac, TetraEntity::Mle]);
    let lifetime = TxLifetime::default();
    let receipt = TxReporter::new_scoped(&lifetime);
    let mut first = acknowledged_request(&mut test, receipt.clone());
    let ns = BlData::from_bitbuf(&mut first.pdu).unwrap().ns;
    first.tx_reporter.unwrap().mark_transmitted();
    test.run_stack(Some(T251_SENDER_RETRY_TIMER as usize + 1));
    let retry = take_submission(&mut test);
    let mut queued = BsFragger::new(
        MacResource {
            addr: Some(PEER),
            ..Default::default()
        },
        retry.pdu,
        retry.tx_reporter,
    );
    lifetime.cancel();
    receive_ack(&mut test, ns);
    assert_ne!(receipt.get_state(), TxState::Acknowledged);
    let mut block = BitBuffer::new(268);
    assert!(queued.get_next_chunk(&mut block, test.state.get_dl_time(), &None));
    assert_eq!(block.get_len_written(), 0);
    receipt.reset();
    assert!(receipt.is_cancelled());
}

#[test]
fn test_udata_with_broken_mm_payload() {
    // INCOMPLETE VECTOR replace with something more meaningful
    debug::setup_logging_verbose();

    // FIXME make proper vec here that can be passed onwards
    let test_vec = "00011001011100111000000011111100001000010000000000000000"; // INCOMPLETE
    let dltime_vec = TdmaTime::default().add_timeslots(2); // Downlink time: 0/1/1/3
    let test_prim = TmaUnitdataInd {
        pdu: Some(BitBuffer::from_bitstr(test_vec)),
        main_address: TetraAddress {
            ssi: 2065022,
            ssi_type: SsiType::Issi,
        },
        scrambling_code: 864282631,
        endpoint_id: 0,
        new_endpoint_id: None,
        css_endpoint_id: None,
        aie_encryption: false,
        chan_change_response_req: false,
        chan_change_handle: None,
        chan_info: None,
    };
    let test_sapmsg = SapMsg {
        sap: Sap::TmaSap,
        src: TetraEntity::Umac,
        dest: TetraEntity::Llc,
        msg: SapMsgInner::TmaUnitdataInd(test_prim),
    };

    // Setup testing stack
    let mut test = ComponentTest::new(StackMode::Bs, Some(dltime_vec));
    let components = vec![TetraEntity::Llc, TetraEntity::Mle, TetraEntity::Mm];
    let sinks: Vec<TetraEntity> = vec![TetraEntity::Umac];
    test.populate_entities(components, sinks);

    // Submit and process message
    test.submit_message(test_sapmsg);
    test.run_stack(Some(1));
    let sink_msgs = test.dump_sinks();

    // Evaluate results
    assert_eq!(sink_msgs.len(), 1);
    tracing::warn!("Validation of result not implemented");
}
