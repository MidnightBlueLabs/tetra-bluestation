use std::panic;

use tetra_config::bluestation_bs::{SharedConfig, StackState};
use tetra_core::freqs::FreqInfo;
use tetra_core::tetra_entities::TetraEntity;
use tetra_core::{BitBuffer, SecurityClass, SsiType, TdmaTime, TetraAddress, unimplemented_log};
use tetra_crypto::components::aie;
use tetra_pdus::mle::fields::bs_service_details::BsServiceDetails;
use tetra_pdus::mle::pdus::d_mle_sync::DMleSync;
use tetra_pdus::mle::pdus::d_mle_sysinfo::DMleSysinfo;
use tetra_pdus::umac::enums::mac_pdu_type::MacPduType;
use tetra_pdus::umac::enums::sysinfo_opt_field_flag::SysinfoOptFieldFlag;
use tetra_pdus::umac::fields::channel_allocation::ChanAllocElement;
use tetra_pdus::umac::fields::sysinfo_default_def_for_access_code_a::SysinfoDefaultDefForAccessCodeA;
use tetra_pdus::umac::fields::sysinfo_ext_services::SysinfoExtendedServices;
use tetra_pdus::umac::pdus::mac_access::MacAccess;
use tetra_pdus::umac::pdus::mac_data::MacData;
use tetra_pdus::umac::pdus::mac_end_hu::MacEndHu;
use tetra_pdus::umac::pdus::mac_end_ul::MacEndUl;
use tetra_pdus::umac::pdus::mac_frag_ul::MacFragUl;
use tetra_pdus::umac::pdus::mac_resource::MacResource;
use tetra_pdus::umac::pdus::mac_sync::MacSync;
use tetra_pdus::umac::pdus::mac_sysinfo::MacSysinfo;
use tetra_pdus::umac::pdus::mac_u_blck::MacUBlck;
use tetra_pdus::umac::pdus::mac_u_signal::MacUSignal;
use tetra_saps::PhyBlockNum;
use tetra_saps::lcmc::enums::alloc_type::ChanAllocType;
use tetra_saps::lcmc::enums::ul_dl_assignment::UlDlAssignment;
use tetra_saps::lcmc::fields::chan_alloc_req::CmceChanAllocReq;
use tetra_saps::tma::{TmaReport, TmaReportInd, TmaUnitdataInd};
use tetra_saps::tmv::TmvConfigureReq;
use tetra_saps::tmv::enums::logical_chans::LogicalChannel;
use tetra_saps::{EndpointId, Sap, SapMsg, SapMsgInner, Todo};

use crate::umac::subcomp::aie::{UmacAieHelper, ul_kss_offset};
use crate::umac::subcomp::bs_sched::{BsChannelScheduler, PrecomputedUmacPdus, SCH_HD_CAP, TCH_S_CAP};
use crate::umac::subcomp::fillbits;
use crate::{MessagePrio, MessageQueue, TetraEntityTrait};
use tetra_pdus::umac::enums::reservation_requirement::ReservationRequirement;

use super::subcomp::bs_defrag::UmacBsDefrag;

/// The UMAC entity of the base station.
///
/// Uplink: parses the MAC PDUs of each received signalling block (MAC-ACCESS, MAC-END-HU,
/// MAC-DATA, MAC-FRAG, MAC-END, MAC-U-SIGNAL), decrypts them, reassembles fragmented TM-SDUs and
/// passes the TM-SDUs to LLC. It acknowledges random access, and answers capacity requests with
/// slot grants. Uplink speech is decrypted and passed to Brew if configured. It is also looped
/// back to the downlink of the call, unless that downlink carries speech from the network.
///
/// Downlink: the [`BsChannelScheduler`] queues the TM-SDUs from LLC, and in
/// [`tick_start`](TetraEntityTrait::tick_start) builds the next timeslot for LMAC: SYNC and
/// SYSINFO broadcast, grants and acknowledgements, signalling, or speech on a traffic channel.
/// Signalling for an MS on a traffic channel may steal its first half slot (STCH).
pub struct UmacBs {
    self_component: TetraEntity,
    config: SharedConfig,
    state: StackState,

    /// Maintains previous setting for system wide services
    /// We'll update cached sysinfo messages if it changes
    old_sws_setting: bool,

    dltime: TdmaTime,

    /// Subcomponents
    defrag: UmacBsDefrag,

    /// Convenience component implementing crypto functions
    aie: Option<UmacAieHelper>,

    /// Pending STCH MAC-DATA spanning block1+block2 (length_ind=0b111110), keyed by timeslot.
    pending_stch: Option<PendingStch>,
    // event_label_store: EventLabelStore,
    /// Contains UL/DL scheduling logic
    pub channel_scheduler: BsChannelScheduler,
    // ulrx_scheduler: UlScheduler,
}

struct PendingStch {
    addr: TetraAddress,
    scrambling_code: u32,
    encrypted: bool,
    fill_bits: bool,
    sdu_part: BitBuffer,
}

impl UmacBs {
    pub fn new(config: SharedConfig, state: StackState) -> Self {
        let cck_id = state.with_crypto_state(|cs| cs.cck_current().map(|cck| cck.cck_id));
        let precomps = Self::generate_precomps(&config, false, cck_id);
        let aie = UmacAieHelper::new(config.clone(), state.clone());
        Self {
            self_component: TetraEntity::Umac,
            config: config.clone(),
            state: state.clone(),
            old_sws_setting: false,
            dltime: TdmaTime::default(),
            defrag: UmacBsDefrag::new(),
            aie: Some(aie),
            pending_stch: None,
            channel_scheduler: BsChannelScheduler::new(config, state, precomps),
        }
    }

    /// Precomputes SYNC, SYSINFO messages (and subfield variants) for faster TX msg building
    /// Precomputed PDUs are passed to scheduler
    /// Needs to be re-invoked if any network parameter changes. `cck_id` is the current CCK of a
    /// class 3 cell.
    pub fn generate_precomps(config: &SharedConfig, system_wide_services: bool, cck_id: Option<u16>) -> PrecomputedUmacPdus {
        // TODO FIXME make more/all parameters configurable
        let c = config.config();
        let ext_services = SysinfoExtendedServices {
            auth_required: false,
            class1_supported: true,
            class2_supported: c.security.security_class == SecurityClass::Class2,
            class3_supported: c.security.security_class == SecurityClass::Class3,

            sck_n: None,
            dck_retrieval_during_cell_select: Some(false),
            dck_retrieval_during_cell_reselect: Some(false),
            linked_gck_crypto_periods: Some(false),
            short_gck_vn: Some(0),

            sdstl_addressing_method: 2,
            gck_supported: false,
            section: 0,
            section_data: 0,
        };

        let def_access = SysinfoDefaultDefForAccessCodeA {
            imm: 8,
            wt: 5,
            nu: 5,
            fl_factor: false,
            ts_ptr: 0,
            min_pdu_prio: 0,
        };

        let sysinfo1 = MacSysinfo {
            main_carrier: c.cell.main_carrier,
            freq_band: c.cell.freq_band,
            freq_offset_index: FreqInfo::freq_offset_hz_to_id(c.cell.freq_offset_hz).unwrap(),
            duplex_spacing: c.cell.duplex_spacing_id,
            reverse_operation: c.cell.reverse_operation,
            num_of_csch: 0, // Common secondary control channels
            ms_txpwr_max_cell: c.cell.ms_txpwr_max_cell,
            rxlev_access_min: 3, // -110 dBm (permissive, suitable for single-cell)
            access_parameter: 7, // -39 dBm (MS open-loop power control setpoint)
            radio_dl_timeout: 3, // 432 timeslots (~6s radio link timeout)
            cck_id: None,
            hyperframe_number: Some(0), // Updated dynamically in scheduler
            option_field: SysinfoOptFieldFlag::DefaultDefForAccCodeA,
            ts_common_frames: None,
            default_access_code: Some(def_access),
            ext_services: None,
        };

        // If enabled, add cck_id to the second sysinfo msg. It will be updated dynamically.
        let (cck_id, hf) = (Some(cck_id.unwrap_or(0)), None);

        let sysinfo2 = MacSysinfo {
            main_carrier: sysinfo1.main_carrier,
            freq_band: sysinfo1.freq_band,
            freq_offset_index: sysinfo1.freq_offset_index,
            duplex_spacing: sysinfo1.duplex_spacing,
            reverse_operation: sysinfo1.reverse_operation,
            num_of_csch: sysinfo1.num_of_csch,
            ms_txpwr_max_cell: sysinfo1.ms_txpwr_max_cell,
            rxlev_access_min: sysinfo1.rxlev_access_min,
            access_parameter: sysinfo1.access_parameter,
            radio_dl_timeout: sysinfo1.radio_dl_timeout,
            cck_id,
            hyperframe_number: hf,
            option_field: SysinfoOptFieldFlag::ExtServicesBroadcast,
            ts_common_frames: None,
            default_access_code: None,
            ext_services: Some(ext_services),
        };

        let mle_sysinfo_pdu = DMleSysinfo {
            location_area: c.cell.location_area,
            subscriber_class: c.cell.subscriber_class,
            bs_service_details: BsServiceDetails {
                registration: true,
                deregistration: true,
                priority_cell: c.cell.priority_cell,
                no_minimum_mode: c.cell.no_minimum_mode,
                migration: c.cell.migration,
                system_wide_services,
                voice_service: c.cell.voice_service,
                circuit_mode_data_service: c.cell.circuit_mode_data_service,
                sndcp_service: c.cell.sndcp_service,
                aie_service: c.security.security_class != SecurityClass::Class1,
                advanced_link: c.cell.advanced_link,
            },
        };

        let mac_sync_pdu = MacSync {
            system_code: c.cell.system_code,
            colour_code: c.cell.colour_code,
            time: TdmaTime::default(), // replaced dynamically in scheduler
            sharing_mode: c.cell.sharing_mode,
            ts_reserved_frames: c.cell.ts_reserved_frames,
            u_plane_dtx: c.cell.u_plane_dtx,
            frame_18_ext: c.cell.frame_18_ext,
        };

        let mle_sync_pdu = DMleSync {
            mcc: c.net.mcc,
            mnc: c.net.mnc,
            neighbor_cell_broadcast: 2, // Broadcast supported, but enquiry not supported
            cell_load_ca: 0,            // TODO implement dynamic setting. 0 = info unavailable
            late_entry_supported: c.cell.late_entry_supported,
        };

        PrecomputedUmacPdus {
            mac_sysinfo1: sysinfo1,
            mac_sysinfo2: sysinfo2,
            mle_sysinfo: mle_sysinfo_pdu,
            mac_sync: mac_sync_pdu,
            mle_sync: mle_sync_pdu,
        }
    }

    /// Retrieve currently set value of system-wide services. If SwMI is active, this governs connection state
    /// Otherwise, value from config is used.
    fn get_system_wide_services_state(&self) -> bool {
        self.state.with_global_state(|g| g.network_connected)
    }

    /// Each tick, check if sws changed
    fn refresh_system_wide_services(&mut self) {
        let current_sws_setting = self.get_system_wide_services_state();
        if self.old_sws_setting != current_sws_setting {
            self.channel_scheduler.set_system_wide_services_state(current_sws_setting);
            // Should already be signalled at SwMI interface level
            tracing::debug!(
                "UmacBs: system_wide_services {}",
                if current_sws_setting { "ENABLED" } else { "DISABLED" }
            );
            self.old_sws_setting = current_sws_setting;
        }
    }

    fn cmce_to_mac_chanalloc(chan_alloc: &CmceChanAllocReq, carrier_num: u16) -> ChanAllocElement {
        // We grant clch permission for Replace and Additional allocations on the uplink
        let clch_permission = (chan_alloc.alloc_type == ChanAllocType::Replace || chan_alloc.alloc_type == ChanAllocType::Additional)
            && (chan_alloc.ul_dl_assigned == UlDlAssignment::Ul || chan_alloc.ul_dl_assigned == UlDlAssignment::Both);
        ChanAllocElement {
            alloc_type: chan_alloc.alloc_type,
            ts_assigned: chan_alloc.timeslots,
            ul_dl_assigned: chan_alloc.ul_dl_assigned,
            clch_permission,
            cell_change_flag: false,
            carrier_num,
            ext: None,
            // All three patterns cover short STCH replies and every frame18,
            // including signalling to a party currently transmitting traffic.
            mon_pattern: 3,
            frame18_mon_pattern: None,
        }
    }

    /// Convenience function to send a TMA-REPORT.ind
    fn send_tma_report_ind(queue: &mut MessageQueue, handle: Todo, report: TmaReport) {
        let tma_report_ind = TmaReportInd {
            req_handle: handle,
            report,
        };
        let msg = SapMsg {
            sap: Sap::TmaSap,
            src: TetraEntity::Umac,
            dest: TetraEntity::Llc,
            msg: SapMsgInner::TmaReportInd(tma_report_ind),
        };
        queue.push_back(msg);
    }

    fn rx_tmv_prim(&mut self, queue: &mut MessageQueue, message: SapMsg) {
        tracing::trace!("rx_tmv_prim");
        match message.msg {
            SapMsgInner::TmvUnitdataInd(_) => {
                self.rx_tmv_unitdata_ind(queue, message);
            }
            _ => {
                panic!();
            }
        }
    }

    pub fn rx_tmv_unitdata_ind(&mut self, queue: &mut MessageQueue, mut message: SapMsg) {
        let SapMsgInner::TmvUnitdataInd(prim) = &mut message.msg else {
            panic!()
        };
        tracing::trace!("rx_tmv_unitdata_ind: {:?}", prim.logical_channel);

        match prim.logical_channel {
            LogicalChannel::SchF => {
                // Full slot signalling
                assert!(
                    prim.block_num == PhyBlockNum::Both,
                    "{:?} can't have block_num {:?}",
                    prim.logical_channel,
                    prim.block_num
                );
                self.rx_tmv_sch(queue, message);
            }
            LogicalChannel::Stch | LogicalChannel::SchHu => {
                // Half slot signalling
                assert!(
                    matches!(prim.block_num, PhyBlockNum::Block1 | PhyBlockNum::Block2),
                    "{:?} can't have block_num {:?}",
                    prim.logical_channel,
                    prim.block_num
                );
                self.rx_tmv_sch(queue, message);
            }
            _ => unreachable!("invalid channel: {:?}", prim.logical_channel),
        }
    }

    /// Receive signalling (SCH, or STCH / BNCH)
    pub fn rx_tmv_sch(&mut self, queue: &mut MessageQueue, mut message: SapMsg) {
        tracing::trace!("rx_tmv_sch");

        // Iterate until no more messages left in mac block
        loop {
            // Extract info from inner block
            let SapMsgInner::TmvUnitdataInd(prim) = &message.msg else {
                panic!()
            };
            let Some(bits) = prim.pdu.peek_bits(3) else {
                tracing::warn!("insufficient bits: {}", prim.pdu.dump_bin());
                return;
            };
            let orig_start = prim.pdu.get_raw_start();
            let lchan = prim.logical_channel;

            // Clause 21.4.1; handling differs between SCH_HU and others
            match lchan {
                LogicalChannel::SchF | LogicalChannel::Stch => {
                    // First two bits are MAC PDU type
                    let Ok(pdu_type) = MacPduType::try_from(bits >> 1) else {
                        tracing::warn!("invalid pdu type: {}", bits >> 1);
                        return;
                    };

                    match pdu_type {
                        MacPduType::MacResourceMacData => {
                            self.rx_mac_data(queue, &mut message);
                        }
                        MacPduType::MacFragMacEnd => {
                            // Also need third bit; designates mac-frag versus mac-end
                            if bits & 1 == 0 {
                                self.rx_mac_frag_ul(queue, &mut message);
                            } else {
                                self.rx_mac_end_ul(queue, &mut message);
                            }
                        }
                        MacPduType::SuppMacUSignal => {
                            // STCH determines which subtype is relevant
                            if lchan == LogicalChannel::Stch {
                                self.rx_ul_mac_u_signal(queue, &mut message);
                            } else {
                                // Supplementary MAC PDU type
                                if bits & 1 == 0 {
                                    self.rx_ul_mac_u_blck(queue, &mut message);
                                } else {
                                    tracing::warn!("unexpected supplementary PDU type")
                                }
                            }
                        }
                        _ => {
                            tracing::warn!("unknown pdu type: {}", pdu_type);
                        }
                    }
                }
                LogicalChannel::SchHu => {
                    // Need only 1 bit for a single subtype distinction
                    let pdu_type = (bits >> 2) & 1;
                    match pdu_type {
                        0 => self.rx_mac_access(queue, &mut message),
                        1 => self.rx_mac_end_hu(queue, &mut message),
                        _ => unreachable!(),
                    }
                }

                _ => {
                    tracing::warn!("unknown logical channel: {:?}", lchan);
                }
            }

            // Check if end of message reached by re-borrowing inner
            // If start was not updated, we also consider it end of message
            // If 16 or more bits remain (len of null pdu), we continue parsing
            if let SapMsgInner::TmvUnitdataInd(prim) = &message.msg {
                if prim.pdu.get_raw_start() != orig_start && prim.pdu.get_len() >= 16 {
                    tracing::trace!("orig {} now {}", orig_start, prim.pdu.get_raw_start());
                    tracing::trace!(
                        "rx_tmv_unitdata_ind_sch: Remaining {} bits: {:?}",
                        prim.pdu.get_len_remaining(),
                        prim.pdu.dump_bin_full(true)
                    );
                } else {
                    tracing::trace!("rx_tmv_unitdata_ind_sch: End of message reached");
                    break;
                }
            }
        }
    }

    fn rx_mac_data(&mut self, queue: &mut MessageQueue, message: &mut SapMsg) {
        tracing::trace!("rx_mac_data");
        let SapMsgInner::TmvUnitdataInd(prim) = &mut message.msg else {
            panic!()
        };
        assert!(prim.pdu.get_pos() == 0); // We should be at the start of the MAC PDU

        let pdu = match MacData::from_bitbuf(&mut prim.pdu) {
            Ok(pdu) => {
                tracing::debug!("<- {:?}", pdu);
                pdu
            }
            Err(e) => {
                tracing::warn!("Failed parsing MacData: {:?} {}", e, prim.pdu.dump_bin());
                return;
            }
        };

        // Get addr, either from pdu addr field or by resolving the event label
        if pdu.event_label.is_some() {
            unimplemented_log!("event labels not implemented");
            return;
        }

        let (mut pdu_len_bits, is_frag_start, second_half_stolen, is_null_pdu) = {
            if let Some(len_ind) = pdu.length_ind {
                // We have a length ind, either clear length or a fragmentation start
                match len_ind {
                    0b000000 => {
                        // Null PDU
                        (if pdu.event_label.is_some() { 23 } else { 37 }, false, false, true)
                    }
                    0b000010..=0b111000 => (len_ind as usize * 8, false, false, false),
                    0b111110 => {
                        // Second half stolen. Should be in STCH
                        (prim.pdu.get_len(), false, true, false)
                    }
                    0b111111 => {
                        // Start of fragmentation
                        (prim.pdu.get_len(), true, false, false)
                    }
                    _ => {
                        // 0b000001 and 0b111001..=0b111100 are reserved, 0b111101 is only defined on QAM
                        // channels (table 21.46). The PDU length is unknown, so neither this PDU nor any
                        // associated PDU behind it can be recovered: discard the rest of the MAC block.
                        tracing::warn!("rx_mac_data: discarding PDU with unsupported length_ind {:#08b}", len_ind);
                        return;
                    }
                }
            } else {
                // We have a capacity request
                tracing::trace!(
                    "rx_mac_data: cap_req {}",
                    if pdu.frag_flag.unwrap() { "with frag_start" } else { "" }
                );
                (prim.pdu.get_len(), pdu.frag_flag.unwrap(), false, false)
            }
        };

        if second_half_stolen {
            tracing::debug!("rx_mac_data: STCH 2nd half stolen");
            self.signal_lmac_second_half_stolen(queue);
        }

        // Truncate len if past end (okay with standard)
        if pdu_len_bits > prim.pdu.get_len() {
            tracing::warn!("truncating MAC-DATA len from {} to {}", pdu_len_bits, prim.pdu.get_len());
            pdu_len_bits = prim.pdu.get_len() as usize;
        }

        // Strip fill bits. Maintain original end to allow for later parsing of a second mac block
        tracing::trace!("rx_mac_data: {}", prim.pdu.dump_bin_full(true));
        let num_fill_bits = {
            if pdu.fill_bits {
                fillbits::removal::get_num_fill_bits(&prim.pdu, pdu_len_bits, is_null_pdu)
            } else {
                0
            }
        };
        pdu_len_bits -= num_fill_bits;
        let orig_end = prim.pdu.get_raw_end();
        prim.pdu.set_raw_end(prim.pdu.get_raw_start() + pdu_len_bits);
        let sdu_bits = prim.pdu.get_len_remaining();
        tracing::trace!(
            "rx_mac_data: pdu: {} sdu: {} fb: {}: {}",
            pdu_len_bits,
            sdu_bits,
            num_fill_bits,
            prim.pdu.dump_bin_full(true)
        );

        if is_null_pdu {
            // TODO not sure if there is scenarios in which we want to pass a null pdu to the LLC
            // tracing::warn!("rx_mac_data: Null PDU not passed to LLC");
            return;
        }

        // Decrypt if needed, resolving the ESI to the ISSI
        let msg_dltime = self.dltime.add_timeslots(-2); // Msg on uplink was sent two timeslots ago. 
        let Some(mut addr) = pdu.addr else {
            tracing::warn!("rx_mac_data: no address");
            return;
        };
        if pdu.encrypted {
            let Some(aie) = &self.aie else {
                tracing::error!("received encrypted traffic but encryption support disabled");
                return;
            };
            let kss_offset = ul_kss_offset(prim.logical_channel, prim.block_num);
            if aie.decrypt_ul(&mut addr, &mut prim.pdu, msg_dltime, kss_offset).is_none() {
                tracing::warn!("rx_mac_data: could not decrypt PDU from esi {}, discarding", addr.ssi);
                return;
            };
        }

        // Handle reservation if present
        if let Some(res_req) = &pdu.reservation_req {
            let grant = self.channel_scheduler.ul_process_cap_req(msg_dltime.t, addr, res_req);
            if let Some(grant) = grant {
                // Schedule grant
                self.channel_scheduler.dl_enqueue_grant(msg_dltime.t, addr, grant);
            } else {
                tracing::warn!("rx_mac_data: No grant for reservation request {:?}", res_req);
            }
        };

        tracing::debug!("rx_mac_data: {}", prim.pdu.dump_bin_full(true));
        if is_frag_start {
            // Fragmentation start, add to defragmenter
            self.defrag.insert_first(&mut prim.pdu, msg_dltime, addr, pdu.encrypted);
        } else {
            // Pass directly to LLC
            let sdu = {
                if prim.pdu.get_len_remaining() == 0 {
                    None // No more data in this block
                } else {
                    // TODO FIXME should not copy here but take ownership
                    // Copy inner part, without MAC header or fill bits
                    Some(BitBuffer::from_bitbuffer_pos(&prim.pdu))
                }
            };

            if sdu.is_some() {
                // We have an SDU for the LLC, deliver it.
                let m = SapMsg {
                    sap: Sap::TmaSap,
                    src: TetraEntity::Umac,
                    dest: TetraEntity::Llc,

                    msg: SapMsgInner::TmaUnitdataInd(TmaUnitdataInd {
                        pdu: sdu,
                        main_address: addr,
                        scrambling_code: prim.scrambling_code,
                        endpoint_id: msg_dltime.t as EndpointId,
                        new_endpoint_id: None, // TODO FIXME
                        css_endpoint_id: None, // TODO FIXME
                        aie_encryption: pdu.encrypted,
                        chan_change_response_req: false,
                        chan_change_handle: None,
                        chan_info: None,
                    }),
                };
                queue.push_back(m);
            } else {
                // Either this is a null pdu or we are at the end of the block
                // For now, we don't deliver this. However, important data may need to be signalled upwards
                tracing::debug!("rx_mac_data: empty PDU not passed to LLC");
            }
        }

        // Since this is not a null pdu, more MAC PDUs may follow
        // This allows parent function to continue parsing
        prim.pdu.set_raw_end(orig_end);
        prim.pdu.set_raw_pos(prim.pdu.get_raw_start() + pdu_len_bits + num_fill_bits);
        prim.pdu.set_raw_start(prim.pdu.get_raw_pos());
    }

    fn rx_mac_access(&mut self, queue: &mut MessageQueue, message: &mut SapMsg) {
        tracing::trace!("rx_mac_access");
        let SapMsgInner::TmvUnitdataInd(prim) = &mut message.msg else {
            panic!()
        };
        assert!(prim.pdu.get_pos() == 0); // We should be at the start of the MAC PDU

        let pdu = match MacAccess::from_bitbuf(&mut prim.pdu) {
            Ok(pdu) => {
                tracing::debug!("<- {:?}", pdu);
                pdu
            }
            Err(e) => {
                tracing::warn!("Failed parsing MacAccess: {:?} {}", e, prim.pdu.dump_bin());
                return;
            }
        };

        // Resolve event label (if supplied)
        if let Some(_label) = pdu.event_label {
            tracing::warn!("event labels not implemented");
            return;
        }

        // Compute len and extract flags
        let mut pdu_len_bits;
        if let Some(length_ind) = pdu.length_ind {
            if length_ind == 0 {
                // Null PDU
                if pdu.event_label.is_some() {
                    // Short event label present
                    pdu_len_bits = 22; // 22 bits for event label
                } else {
                    // SSI
                    pdu_len_bits = 36;
                }
            } else {
                // Full length ind
                pdu_len_bits = length_ind as usize * 8;
            }
        } else {
            // No length ind, we have capacity request. Fill slot.
            pdu_len_bits = prim.pdu.get_len();
        }
        if pdu_len_bits > prim.pdu.get_len() {
            tracing::warn!("truncating MAC-ACCESS len from {} to {}", pdu_len_bits, prim.pdu.get_len());
            pdu_len_bits = prim.pdu.get_len();
        }

        // Strip fill bits. Maintain original end to allow for later parsing of a second mac block
        // tracing::trace!("rx_mac_access: {}", prim.pdu.dump_bin_full(true));
        let num_fill_bits = if pdu.fill_bits {
            fillbits::removal::get_num_fill_bits(&prim.pdu, pdu_len_bits, pdu.is_null_pdu())
        } else {
            0
        };
        pdu_len_bits -= num_fill_bits;
        let orig_end = prim.pdu.get_raw_end();
        prim.pdu.set_raw_end(prim.pdu.get_raw_start() + pdu_len_bits);
        let sdu_len = prim.pdu.get_len_remaining();
        tracing::trace!(
            "rx_mac_access: pdu: {} sdu: {} fb: {}: {}",
            pdu_len_bits,
            sdu_len,
            num_fill_bits,
            prim.pdu.dump_bin_full(true)
        );

        if pdu.is_null_pdu() {
            // tracing::warn!("rx_mac_access: Null PDU not passed to LLC");
            return;
        }

        // Decrypt if needed, resolving the ESI to the ISSI
        let msg_dltime = self.dltime.add_timeslots(-2); // Msg on uplink was sent two timeslots ago.
        let Some(mut addr) = pdu.addr else {
            tracing::warn!("rx_mac_access: no address");
            return;
        };
        if pdu.encrypted {
            let Some(aie) = &self.aie else {
                tracing::error!("received encrypted traffic but encryption support disabled");
                return;
            };
            if aie.decrypt_ul(&mut addr, &mut prim.pdu, msg_dltime, 0).is_none() {
                tracing::warn!("rx_mac_access: could not decrypt PDU from esi {}, discarding", addr.ssi);
                return;
            };
        }

        // A fresh MAC-ACCESS landed on a slot we still had reserved for someone else's
        // continuation. ETSI 23.4.3.1.2 treats this as a supersession, not a timeout, so
        // release the stale reservation and continue processing this as a new access.
        if self.channel_scheduler.ul_get_slot_owner(msg_dltime, prim.block_num).is_some() {
            self.channel_scheduler.ul_release_slot(msg_dltime, prim.block_num);
        }

        // MAC-ACCESS is random access, including frame 18 on an active traffic
        // channel. Even an access carrying only BL-ACK requires MAC acknowledgement.
        self.channel_scheduler.dl_enqueue_random_access_ack(msg_dltime.t, addr);

        // Handle reservation if present
        if let Some(res_req) = &pdu.reservation_req {
            let grant = self.channel_scheduler.ul_process_cap_req(msg_dltime.t, addr, res_req);
            if let Some(grant) = grant {
                // Schedule grant
                self.channel_scheduler.dl_enqueue_grant(msg_dltime.t, addr, grant);
            } else {
                tracing::warn!("rx_mac_access: No grant for reservation request {:?}", res_req);
            }
        };

        // tracing::debug!("rx_mac_access: {}", prim.pdu.dump_bin_full(true));
        if pdu.is_frag_start() {
            // Fragmentation start, add to defragmenter
            self.defrag.insert_first(&mut prim.pdu, msg_dltime, addr, pdu.encrypted);
        } else {
            // Pass directly to LLC
            if prim.pdu.get_len_remaining() == 0 {
                // Either this is a null pdu or we are at the end of the block
                // For now, we don't deliver this. However, important data may need to be signalled upwards
                tracing::debug!("rx_mac_access: empty PDU not passed to LLC");
                return;
            };

            // Pass directly to LLC
            let sdu = {
                if prim.pdu.get_len_remaining() == 0 {
                    None // No more data in this block
                } else {
                    // TODO FIXME check if there is a reasonable way to avoid copying here by taking ownership
                    Some(BitBuffer::from_bitbuffer_pos(&prim.pdu))
                }
            };

            if sdu.is_some() {
                // We have an SDU for the LLC, deliver it.
                let m = SapMsg {
                    sap: Sap::TmaSap,
                    src: TetraEntity::Umac,
                    dest: TetraEntity::Llc,
                    msg: SapMsgInner::TmaUnitdataInd(TmaUnitdataInd {
                        pdu: sdu,
                        main_address: addr,
                        scrambling_code: prim.scrambling_code,
                        endpoint_id: msg_dltime.t as EndpointId,
                        new_endpoint_id: None, // TODO FIXME
                        css_endpoint_id: None, // TODO FIXME
                        aie_encryption: pdu.encrypted,
                        chan_change_response_req: false,
                        chan_change_handle: None,
                        chan_info: None,
                    }),
                };
                queue.push_back(m);
            } else {
                // Either this is a null pdu or we are at the end of the block
                // For now, we don't deliver this. However, important data may need to be signalled upwards
                tracing::debug!("rx_mac_data: empty PDU not passed to LLC");
            }
        }

        // Since this is not a null pdu, more MAC PDUs may follow
        // This allows parent function to continue parsing
        prim.pdu.set_raw_end(orig_end);
        prim.pdu.set_raw_pos(prim.pdu.get_raw_start() + pdu_len_bits + num_fill_bits);
        prim.pdu.set_raw_start(prim.pdu.get_raw_pos());
    }

    fn rx_mac_frag_ul(&mut self, _queue: &mut MessageQueue, message: &mut SapMsg) {
        tracing::trace!("rx_mac_frag_ul");
        let SapMsgInner::TmvUnitdataInd(prim) = &mut message.msg else {
            panic!()
        };
        assert!(prim.pdu.get_pos() == 0); // We should be at the start of the MAC PDU

        // Parse header and optional ChanAlloc
        let pdu = match MacFragUl::from_bitbuf(&mut prim.pdu) {
            Ok(pdu) => {
                tracing::debug!("<- {:?}", pdu);
                pdu
            }
            Err(e) => {
                tracing::warn!("Failed parsing MacFragUl: {:?} {}", e, prim.pdu.dump_bin());
                return;
            }
        };

        // Strip fill bits. This message is known to fill the slot.
        let mut pdu_len_bits = prim.pdu.get_len();
        let num_fill_bits = {
            if pdu.fill_bits {
                fillbits::removal::get_num_fill_bits(&prim.pdu, pdu_len_bits, false)
            } else {
                0
            }
        };
        pdu_len_bits -= num_fill_bits;
        prim.pdu.set_raw_end(prim.pdu.get_raw_start() + pdu_len_bits);
        tracing::debug!("rx_mac_frag_ul: pdu_len_bits: {} fill_bits: {}", pdu_len_bits, num_fill_bits);

        // Get slot owner from schedule
        let msg_dltime = self.dltime.add_timeslots(-2); // Msg on uplink was sent two timeslots ago. 
        let Some(slot_owner) = self.channel_scheduler.ul_get_slot_owner(msg_dltime, prim.block_num) else {
            tracing::warn!("rx_mac_frag_ul: Received MAC-FRAG-UL for unassigned block {:?}", prim.block_num);
            self.channel_scheduler.dump_ul_schedule_full(true);
            return;
        };
        // Release now rather than waiting on the abandonment backstop.
        self.channel_scheduler.ul_release_slot(msg_dltime, prim.block_num);

        // Insert into defragmenter, decrypting if needed
        self.defrag.insert_next(&mut prim.pdu, slot_owner, msg_dltime, &self.aie);
    }

    fn rx_mac_end_ul(&mut self, queue: &mut MessageQueue, message: &mut SapMsg) {
        tracing::trace!("rx_mac_end_ul");
        let SapMsgInner::TmvUnitdataInd(prim) = &mut message.msg else {
            panic!()
        };
        assert!(prim.pdu.get_pos() == 0); // We should be at the start of the MAC PDU

        // Parse header and optional ChanAlloc
        let pdu = match MacEndUl::from_bitbuf(&mut prim.pdu) {
            Ok(pdu) => {
                tracing::debug!("<- {:?}", pdu);
                pdu
            }
            Err(e) => {
                tracing::warn!("Failed parsing MacEndUl: {:?} {}", e, prim.pdu.dump_bin());
                return;
            }
        };

        // Will have either length_ind or reservation_req, never none or both
        let mut pdu_len_bits = if let Some(length_ind) = pdu.length_ind {
            length_ind as usize * 8
        } else {
            // No length ind, we have capacity request. Fill slot.
            prim.pdu.get_len()
        };
        if pdu_len_bits > prim.pdu.get_len() {
            tracing::warn!("truncating MAC-END-UL len from {} to {}", pdu_len_bits, prim.pdu.get_len());
            pdu_len_bits = prim.pdu.get_len();
        }

        // Strip fill bits if any
        let num_fill_bits = {
            if pdu.fill_bits {
                fillbits::removal::get_num_fill_bits(&prim.pdu, pdu_len_bits, false)
            } else {
                0
            }
        };
        pdu_len_bits -= num_fill_bits;
        let orig_end = prim.pdu.get_raw_end();
        prim.pdu.set_raw_end(prim.pdu.get_raw_start() + pdu_len_bits);
        tracing::trace!(
            "rx_mac_end_ul: pdu: {} sdu: {} fb: {}: {}",
            pdu_len_bits,
            prim.pdu.get_len_remaining(),
            num_fill_bits,
            prim.pdu.dump_bin_full(true)
        );

        // Get slot owner from schedule
        let msg_dltime = self.dltime.add_timeslots(-2); // Msg on uplink was sent two timeslots ago. 
        let Some(slot_owner) = self.channel_scheduler.ul_get_slot_owner(msg_dltime, prim.block_num) else {
            tracing::warn!("rx_mac_end_ul: Received MAC-END-UL for unassigned block {:?}", prim.block_num);
            self.channel_scheduler.dump_ul_schedule_full(true);
            return;
        };
        // Release now rather than waiting on the abandonment backstop.
        self.channel_scheduler.ul_release_slot(msg_dltime, prim.block_num);

        // Insert last fragment, decrypting if needed, and retrieve finalized block
        let defragbuf = self.defrag.insert_last(&mut prim.pdu, slot_owner, msg_dltime, &self.aie);
        let Some(defragbuf) = defragbuf else {
            tracing::warn!("rx_mac_end_ul: could not obtain defragged buf");
            return;
        };

        // Handle reservation if present
        if let Some(res_req) = &pdu.reservation_req {
            let grant = self.channel_scheduler.ul_process_cap_req(msg_dltime.t, defragbuf.addr, res_req);
            if let Some(grant) = grant {
                // Schedule grant
                self.channel_scheduler.dl_enqueue_grant(msg_dltime.t, defragbuf.addr, grant);
            } else {
                tracing::warn!("rx_mac_end_ul: No grant for reservation request {:?}", res_req);
            }
        };

        // Pass completed block to LLC
        tracing::debug!("rx_mac_end_ul: sdu: {:?}", defragbuf.buffer.dump_bin());

        let m = SapMsg {
            sap: Sap::TmaSap,
            src: TetraEntity::Umac,
            dest: TetraEntity::Llc,
            msg: SapMsgInner::TmaUnitdataInd(TmaUnitdataInd {
                pdu: Some(defragbuf.buffer),
                main_address: defragbuf.addr,
                scrambling_code: prim.scrambling_code,
                endpoint_id: msg_dltime.t as EndpointId,
                new_endpoint_id: None, // TODO FIXME
                css_endpoint_id: None, // TODO FIXME
                aie_encryption: defragbuf.encrypted,
                chan_change_response_req: false,
                chan_change_handle: None,
                chan_info: None,
            }),
        };
        queue.push_back(m);

        // Since this is not a null pdu, more MAC PDUs may follow
        // This allows parent function to continue parsing
        prim.pdu.set_raw_end(orig_end);
        prim.pdu.set_raw_pos(prim.pdu.get_raw_start() + pdu_len_bits + num_fill_bits);
        prim.pdu.set_raw_start(prim.pdu.get_raw_pos());
    }

    fn rx_mac_end_hu(&mut self, queue: &mut MessageQueue, message: &mut SapMsg) {
        tracing::trace!("rx_mac_end_hu");
        let SapMsgInner::TmvUnitdataInd(prim) = &mut message.msg else {
            panic!()
        };
        assert!(prim.pdu.get_pos() == 0); // We should be at the start of the MAC PDU

        // Parse header and optional ChanAlloc
        let pdu = match MacEndHu::from_bitbuf(&mut prim.pdu) {
            Ok(pdu) => {
                tracing::debug!("<- {:?}", pdu);
                pdu
            }
            Err(e) => {
                tracing::warn!("Failed parsing MacEndHu: {:?} {}", e, prim.pdu.dump_bin());
                return;
            }
        };

        // Will have either length_ind or reservation_req, never none or both
        let mut pdu_len_bits = if let Some(length_ind) = pdu.length_ind {
            if length_ind == 0 {
                // Table 21.44: length indication 0 is reserved, discard PDU
                tracing::debug!("rx_mac_end_hu: discarding PDU with reserved length indication 0");
                return;
            }
            let len = length_ind as usize * 8;
            if len > prim.pdu.get_len() { prim.pdu.get_len() } else { len }
        } else {
            // No length ind, we have capacity request. Fill slot.
            prim.pdu.get_len()
        };
        if pdu_len_bits > prim.pdu.get_len() {
            tracing::warn!("truncating MAC-END-HU len from {} to {}", pdu_len_bits, prim.pdu.get_len());
            pdu_len_bits = prim.pdu.get_len();
        }

        // Strip fill bits if any
        let num_fill_bits = {
            if pdu.fill_bits {
                fillbits::removal::get_num_fill_bits(&prim.pdu, pdu_len_bits, false)
            } else {
                0
            }
        };
        pdu_len_bits -= num_fill_bits;
        let orig_end = prim.pdu.get_raw_end();
        prim.pdu.set_raw_end(prim.pdu.get_raw_start() + pdu_len_bits);

        // set to trace
        tracing::trace!(
            "rx_mac_end_hu: pdu: {} sdu: {} fb: {}: {}",
            pdu_len_bits,
            prim.pdu.get_len_remaining(),
            num_fill_bits,
            prim.pdu.dump_bin_full(true)
        );

        // Get slot owner from schedule
        let msg_dltime = self.dltime.add_timeslots(-2); // Msg on uplink was sent two timeslots ago. 
        let Some(slot_owner) = self.channel_scheduler.ul_get_slot_owner(msg_dltime, prim.block_num) else {
            tracing::warn!("rx_mac_end_hu: Received MAC-END-HU for unassigned block {:?}", prim.block_num);
            self.channel_scheduler.dump_ul_schedule_full(true);
            return;
        };
        self.channel_scheduler.ul_release_slot(msg_dltime, prim.block_num);
        // Release now rather than waiting on the abandonment backstop.

        // Insert last fragment, decrypting if needed, and retrieve finalized block
        let defragbuf = self.defrag.insert_last(&mut prim.pdu, slot_owner, msg_dltime, &self.aie);
        let Some(defragbuf) = defragbuf else {
            tracing::warn!("rx_mac_end_hu: could not obtain defragged buf");
            return;
        };

        // Handle reservation if present
        if let Some(res_req) = &pdu.reservation_req {
            let grant = self.channel_scheduler.ul_process_cap_req(msg_dltime.t, defragbuf.addr, res_req);
            if let Some(grant) = grant {
                // Schedule grant
                self.channel_scheduler.dl_enqueue_grant(msg_dltime.t, defragbuf.addr, grant);
            } else {
                tracing::warn!("rx_mac_end_hu: No grant for reservation request {:?}", res_req);
            }
        };

        // Pass completed block to LLC
        tracing::debug!("rx_mac_end_hu: sdu: {:?}", defragbuf.buffer.dump_bin());

        let m = SapMsg {
            sap: Sap::TmaSap,
            src: TetraEntity::Umac,
            dest: TetraEntity::Llc,
            msg: SapMsgInner::TmaUnitdataInd(TmaUnitdataInd {
                pdu: Some(defragbuf.buffer),
                main_address: defragbuf.addr,
                scrambling_code: prim.scrambling_code,
                endpoint_id: msg_dltime.t as EndpointId,
                new_endpoint_id: None, // TODO FIXME
                css_endpoint_id: None, // TODO FIXME
                aie_encryption: defragbuf.encrypted,
                chan_change_response_req: false,
                chan_change_handle: None,
                chan_info: None,
            }),
        };
        queue.push_back(m);

        // Since this is not a null pdu, more MAC PDUs may follow
        // This allows parent function to continue parsing
        // tracing::trace!("rx_mac_end_hu: orig_end {} raw_start {} num_fill_bits {} curr_pos {}", orig_end, prim.pdu.get_raw_start(), num_fill_bits, prim.pdu.get_raw_pos());
        prim.pdu.set_raw_end(orig_end);
        prim.pdu.set_raw_pos(prim.pdu.get_raw_start() + pdu_len_bits + num_fill_bits);
        prim.pdu.set_raw_start(prim.pdu.get_raw_pos());
    }

    /// UL MAC-U-SIGNAL on STCH: extract TM-SDU and forward to LLC → MLE → CMCE.
    /// This carries signaling like U-TX CEASED / U-TX DEMAND on the traffic channel.
    fn rx_ul_mac_u_signal(&self, queue: &mut MessageQueue, message: &mut SapMsg) {
        tracing::trace!("rx_ul_mac_u_signal");

        // Extract sdu and parse pdu
        let SapMsgInner::TmvUnitdataInd(prim) = &mut message.msg else {
            panic!()
        };

        let pdu = match MacUSignal::from_bitbuf(&mut prim.pdu) {
            Ok(pdu) => {
                tracing::debug!("<- {:?}", pdu);
                pdu
            }
            Err(e) => {
                tracing::warn!("Failed parsing MacUSignal: {:?} {}", e, prim.pdu.dump_bin());
                return;
            }
        };

        if pdu.second_half_stolen {
            tracing::warn!("rx_ul_mac_u_signal: second_half_stolen not implemented");
            return;
        }

        // The remaining bits after the MAC-U-SIGNAL header are the TM-SDU (LLC PDU)
        if prim.pdu.get_len_remaining() == 0 {
            tracing::trace!("rx_ul_mac_u_signal: empty TM-SDU");
            return;
        }

        // MAC-U-SIGNAL carries no address: the sender is the MS transmitting on the uplink of this
        // timeslot. Nor does it carry an encryption flag: on an encrypted channel the TM-SDU is
        // protected like the traffic, and on a clear channel sent in clear (TS 100 392-7 clause 6.7.1.3).
        let msg_dltime = self.dltime.add_timeslots(-2); // Msg on uplink was sent two timeslots ago.
        let Some(slot) = self.channel_scheduler.mac_slot(msg_dltime.t) else {
            tracing::warn!("rx_ul_mac_u_signal: no circuit on ts {}, discarding", msg_dltime.t);
            return;
        };
        let Some(sender) = slot.ul_sender else {
            tracing::warn!("rx_ul_mac_u_signal: no uplink sender on ts {}, discarding", msg_dltime.t);
            return;
        };
        let aie_encryption = slot.aie.is_some();
        if aie_encryption {
            let decrypted = self.aie.as_ref().and_then(|aie| {
                let kss_offset = ul_kss_offset(prim.logical_channel, prim.block_num);
                aie.decrypt_ul_frag(sender, &mut prim.pdu, msg_dltime, kss_offset)
            });
            if decrypted.is_none() {
                tracing::warn!(
                    "rx_ul_mac_u_signal: no keys for sender {} on encrypted ts {}, discarding",
                    sender,
                    msg_dltime.t
                );
                return;
            }
        }

        let sdu = BitBuffer::from_bitbuffer_pos(&prim.pdu);
        tracing::debug!("rx_ul_mac_u_signal: forwarding {} bit TM-SDU from {} to LLC", sdu.get_len(), sender);

        // Forward to LLC via TMA-SAP, same path as MAC-DATA.
        let m = SapMsg {
            sap: Sap::TmaSap,
            src: TetraEntity::Umac,
            dest: TetraEntity::Llc,
            msg: SapMsgInner::TmaUnitdataInd(TmaUnitdataInd {
                pdu: Some(sdu),
                main_address: TetraAddress::issi(sender),
                scrambling_code: prim.scrambling_code,
                endpoint_id: msg_dltime.t as EndpointId,
                new_endpoint_id: None,
                css_endpoint_id: None,
                aie_encryption,
                chan_change_response_req: false,
                chan_change_handle: None,
                chan_info: None,
            }),
        };
        queue.push_back(m);
    }

    /// TMA-SAP MAC-U-BLCK
    fn rx_ul_mac_u_blck(&self, _queue: &mut MessageQueue, message: &mut SapMsg) {
        tracing::trace!("rx_ul_mac_u_blck");

        // Extract sdu and parse pdu
        let SapMsgInner::TmvUnitdataInd(prim) = &mut message.msg else {
            panic!()
        };

        let _pdu = match MacUBlck::from_bitbuf(&mut prim.pdu) {
            Ok(pdu) => {
                tracing::debug!("<- {:?}", pdu);
                pdu
            }
            Err(e) => {
                tracing::warn!("Failed parsing MacUBlck: {:?} {}", e, prim.pdu.dump_bin());
                return;
            }
        };

        // Handle reservation if present
        // TODO implement slightly different handling since enum is not the same.
        unimplemented_log!("MAC-U-BLCK");
    }

    fn rx_ul_tma_unitdata_req(&mut self, _queue: &mut MessageQueue, message: SapMsg) {
        tracing::trace!("rx_ul_tma_unitdata_req");

        // Extract sdu
        let SapMsgInner::TmaUnitdataReq(prim) = message.msg else { panic!() };
        if prim.tx_reporter.as_ref().is_some_and(|receipt| receipt.is_cancelled()) {
            return;
        }
        let sdu = prim.pdu;
        let mut chan_alloc = prim.chan_alloc;

        // ── FACCH/Stealing path ──────────────────────────────────────────
        // stealing_permission → STCH on traffic channel for time-critical signaling
        // (D-TX CEASED, D-TX GRANTED) per EN 300 392-2, clause 23.5.
        // CRITICAL: DL STCH uses MAC-RESOURCE (124-bit half-slot), NOT MAC-U-SIGNAL (UL-only).
        if prim.stealing_permission {
            // Determine the target traffic timeslot for FACCH stealing.
            // If chan_alloc specifies a timeslot, use it; otherwise fall back to first active DL circuit.
            let traffic_ts = chan_alloc
                .as_ref()
                .and_then(|ca| ca.timeslots.iter().enumerate().find(|&(_, &set)| set).map(|(i, _)| (i + 1) as u8))
                .or_else(|| (2..=4u8).find(|&t| self.channel_scheduler.circuit_is_active(t)));

            // Build MAC-RESOURCE PDU for the STCH half-slot (SCH_HD_CAP type1 bits).
            // Same format as MCCH signaling, just in 124 bits instead of 268. The block itself
            // is built by the scheduler at transmission time.
            let usage_marker = chan_alloc.as_ref().and_then(|ca| ca.usage);
            let mut mac_pdu = MacResource {
                fill_bits: false,
                pos_of_grant: 0,
                encryption_mode: 0,
                random_access_flag: false, // Set below
                length_ind: 0,
                addr: Some(prim.main_address),
                event_label: None,
                usage_marker,
                power_control_element: None,
                slot_granting_element: None,
                chan_alloc_element: None,
            };
            let sdu_len = sdu.get_len();

            match traffic_ts {
                Some(ts) => {
                    // Per ETSI 21.4.3.1: "The random access flag shall be used for the BS to
                    // acknowledge a successful random access so as to prevent the MS sending
                    // further random access requests."
                    // Set it only for an outstanding request, not unsolicited D-INFO or other
                    // individually addressed call signalling.
                    let fits_stch = mac_pdu.compute_header_len() + sdu_len <= SCH_HD_CAP;
                    let has_pending_ra = fits_stch && self.channel_scheduler.take_pending_ra_ack(ts, prim.main_address.ssi);
                    mac_pdu.random_access_flag = has_pending_ra;

                    // Both BL-DATA and BL-UDATA are valid D-LLC-PDU types per the spec, so the
                    // LLC PDU is carried as is.
                    tracing::info!(
                        "rx_ul_tma_unitdata_req: FACCH stealing on ts {} (MAC-RESOURCE + {} SDU bits → {} STCH bits)",
                        ts,
                        sdu_len,
                        SCH_HD_CAP
                    );

                    self.channel_scheduler.dl_enqueue_stealing(ts, mac_pdu, sdu, prim.tx_reporter);

                    return;
                }
                None => {
                    tracing::warn!("rx_ul_tma_unitdata_req: stealing requested but no active DL circuit, falling back to MCCH");
                }
            }

            // On a stealing request, chan_alloc only designates the target timeslot. It must not
            // be sent as a channel allocation on the MCCH.
            chan_alloc = None;
        }

        // ── Normal signaling path (MCCH / SCH/F) ────────────────────────
        let (usage_marker, mac_chan_alloc) = if let Some(chan_alloc) = chan_alloc {
            (
                chan_alloc.usage,
                Some(Self::cmce_to_mac_chanalloc(&chan_alloc, self.config.config().cell.main_carrier)),
            )
        } else {
            (None, None)
        };

        // Build MAC-RESOURCE optimistically (as if it would always fit in one slot)
        // random_access_flag: true for SSI-addressed (responses to random access requests),
        // false for GSSI-addressed (unsolicited group signaling like D-SETUP).
        // A radio will reject a random-access-flagged message if it didn't initiate one.
        let is_random_access_response = prim.main_address.ssi_type != SsiType::Gssi;
        let mut pdu = MacResource {
            fill_bits: false, // Updated later
            pos_of_grant: 0,
            encryption_mode: 0,
            random_access_flag: is_random_access_response,
            length_ind: 0, // Updated later
            addr: Some(prim.main_address),
            event_label: None,
            usage_marker,
            power_control_element: None,
            slot_granting_element: None,
            chan_alloc_element: mac_chan_alloc,
        };
        pdu.update_len_and_fill_ind(sdu.get_len());

        // // Per ETSI EN 300 392-2 Clause 23.3.1.1.2: idle MSes monitor the MCCH (slot 1)
        // // for signaling. Without common SCCHs, all MSes listen on slot 1.
        // // All signaling on the normal path (non-FACCH) must go to the MCCH.
        // if message.dltime.t != 1 {
        //     tracing::warn!("rx_ul_tma_unitdata_req: signaling scheduled for non-MCCH {}", message.dltime.t);
        // }
        // self.channel_scheduler.dl_enqueue_tma(message.dltime.t, pdu, sdu, prim.tx_reporter);

        self.channel_scheduler.dl_enqueue_tma(pdu, sdu, prim.tx_reporter);

        // let enqueue_ts = 1;
        // self.channel_scheduler.dl_enqueue_tma(enqueue_ts, pdu, sdu, prim.tx_reporter);
    }

    fn rx_tma_prim(&mut self, queue: &mut MessageQueue, message: SapMsg) {
        tracing::trace!("rx_tma_prim");
        match message.msg {
            SapMsgInner::TmaUnitdataReq(_) => {
                self.rx_ul_tma_unitdata_req(queue, message);
            }
            _ => panic!(),
        }
    }

    fn rx_tlmb_prim(&mut self, _queue: &mut MessageQueue, _message: SapMsg) {
        tracing::trace!("rx_tlmb_prim");
        panic!()
    }

    fn rx_tmd_prim(&mut self, queue: &mut MessageQueue, message: SapMsg) {
        tracing::trace!("rx_tmd_prim");

        let src = message.src;
        match message.msg {
            // DL voice from Brew/upper layer → schedule for DL transmission
            SapMsgInner::TmdCircuitDataReq(prim) => {
                let ts = prim.ts;
                if self.channel_scheduler.circuit_is_active(ts) {
                    self.channel_scheduler.dl_schedule_tmd(ts, prim.data);
                } else {
                    tracing::warn!(
                        "rx_tmd_prim: dropping DL voice on inactive circuit ts={} src={:?} dltime={}",
                        ts,
                        src,
                        self.dltime
                    );
                }
            }
            // UL voice from LMAC → forward to Brew + optional loopback to DL
            SapMsgInner::TmdCircuitDataInd(prim) => {
                let ts = prim.ts;
                let mut data = prim.data;

                // Feed the stuck-talker timer of the circuit transmitting on this slot.
                self.state.with_circuits(|c| c.umac_update_ul_voice_timer(ts));

                // On an encrypted channel, decrypt with the keys of the transmitting MS. Ciphertext
                // must not reach the network or the loopback, so traffic without keys is dropped.
                if !self.decrypt_ul_traffic(ts, &mut data) {
                    return;
                }

                // Forward UL voice to Brew (User plane) if loaded
                if self.config.config().brew.is_some() {
                    if self.channel_scheduler.circuit_is_active(ts) {
                        let msg = SapMsg {
                            sap: Sap::TmdSap,
                            src: TetraEntity::Umac,
                            dest: TetraEntity::Brew,
                            msg: SapMsgInner::TmdCircuitDataInd(tetra_saps::tmd::TmdCircuitDataInd { ts, data: data.clone() }),
                        };
                        queue.push_back(msg);
                    } else {
                        tracing::trace!("rx_tmd_prim: no active UL circuit on ts={}, dropping UL voice to Brew", ts);
                    }
                }

                // Loopback to the downlink. For a duplex call the listener sits on the peer
                // timeslot, so route there. For simplex (no peer) it loops on the same slot.
                // A network (Brew) circuit renders audio fed from the backend, so suppress the
                // local loopback there or the caller would hear itself doubled with the echo.
                let dl_ts = self.channel_scheduler.ul_peer_ts(ts).unwrap_or(ts);
                let network_media = self.channel_scheduler.dl_is_from_network(dl_ts);
                if network_media {
                    tracing::trace!(
                        "rx_tmd_prim: network media on dl ts={}, suppressing local loopback from ts={}",
                        dl_ts,
                        ts
                    );
                } else if self.channel_scheduler.circuit_is_active(dl_ts) {
                    tracing::trace!("rx_tmd_prim: loopback UL voice ts={} -> dl ts={}", ts, dl_ts);
                    if let Some(packed) = pack_ul_acelp_bits(&data) {
                        self.channel_scheduler.dl_schedule_tmd(dl_ts, packed);
                    } else {
                        tracing::warn!(
                            "rx_tmd_prim: unsupported UL voice length {} on ts={}, skipping loopback",
                            data.len(),
                            ts
                        );
                    }
                } else {
                    tracing::trace!("rx_tmd_prim: no active DL circuit on ts={}, skipping loopback", dl_ts);
                }
            }
            _ => {
                tracing::warn!("rx_tmd_prim: unexpected message type");
            }
        }
    }

    /// Decrypts uplink traffic of an encrypted channel in place. The TM-SDU of a full slot TCH/S
    /// is encrypted with KSS(0) onwards (TS 100 392-7 table 6.4), for the uplink slot the block was
    /// received in. Returns false if the traffic can't be decrypted and must be discarded.
    fn decrypt_ul_traffic(&self, ts: u8, data: &mut [u8]) -> bool {
        let Some(slot) = self.channel_scheduler.mac_slot(ts).filter(|s| s.aie.is_some()) else {
            return true;
        };
        let ul_time = self.dltime.add_timeslots(-2); // Traffic on uplink was sent two timeslots ago.
        if ul_time.t != ts {
            tracing::warn!(
                "decrypt_ul_traffic: traffic for ts {} received at ul time {}, discarding",
                ts,
                ul_time
            );
            return false;
        }
        let Some((eck, alg)) = self.aie.as_ref().and_then(|aie| aie.traffic_key_ul(&slot)) else {
            tracing::debug!(
                "decrypt_ul_traffic: no keys for talker {:?} on encrypted ts {}, discarding",
                slot.talker,
                ts
            );
            return false;
        };
        let mut buf = BitBuffer::from_bitarr(data);
        aie::crypt::crypt(&mut buf, data.len(), alg, &eck, ul_time, true);
        buf.seek(0);
        buf.to_bitarr(data);
        true
    }

    fn signal_lmac_second_half_stolen(&mut self, queue: &mut MessageQueue) {
        // Signal LMAC that Block2 is also stolen (STCH, not TCH).
        // Must be Immediate priority so LMAC sees it before processing Block2.
        let m = SapMsg {
            sap: Sap::TmvSap,
            src: self.self_component,
            dest: TetraEntity::Lmac,
            msg: SapMsgInner::TmvConfigureReq(TmvConfigureReq {
                blk2_stolen: Some(true),
                ..Default::default()
            }),
        };
        queue.push_prio(m, MessagePrio::Immediate);
    }
}

impl TetraEntityTrait for UmacBs {
    fn entity(&self) -> TetraEntity {
        TetraEntity::Umac
    }

    fn set_config(&mut self, config: SharedConfig) {
        self.config = config;
    }

    fn rx_prim(&mut self, queue: &mut MessageQueue, message: SapMsg) {
        // tracing::debug!("rx_prim: {:?}", message);
        // tracing::debug!(ts=%message.dltime, "rx_prim: {:?}", message);

        match message.sap {
            Sap::TmvSap => {
                self.rx_tmv_prim(queue, message);
            }
            Sap::TmaSap => {
                self.rx_tma_prim(queue, message);
            }
            Sap::TmdSap => {
                self.rx_tmd_prim(queue, message);
            }
            Sap::TlmbSap => {
                self.rx_tlmb_prim(queue, message);
            }
            Sap::TlmcSap => {
                unimplemented!();
            }
            Sap::Control => {
                // Call control is state-driven; nothing signals UMAC over this SAP anymore.
                tracing::warn!("UmacBs: unexpected Control message: {:?}", message.msg);
            }
            _ => {
                panic!()
            }
        }
    }

    fn tick_start(&mut self, queue: &mut MessageQueue) {
        let ts = self.state.get_dl_time();
        self.dltime = ts;
        self.refresh_system_wide_services();

        // Fragments are timestamped with the uplink-equivalent time (dltime - 2)
        let scheduler = &self.channel_scheduler;
        self.defrag.age_buffers_on_channels(ts.add_timeslots(-2), |slot| {
            scheduler.circuit_is_active(slot) && !scheduler.is_hangtime(slot)
        });
        if ts.f == 1 && ts.t == 1 {
            // MAC-FRAG has no capacity request. Continue a partial SACCH message
            // one frame18 at a time, and retry after unavailable/CLCH opportunities.
            for slot in 2..=4u8 {
                if !self.channel_scheduler.circuit_is_active(slot) {
                    continue;
                }
                let waiting: Vec<_> = self.defrag.buffers[usize::from(slot - 1)]
                    .iter()
                    .filter_map(|(&ssi, buffer)| {
                        (buffer.state == crate::umac::subcomp::defrag::DefragBufferState::Active
                            && !self.channel_scheduler.ul_has_pending_grant(slot, ssi))
                        .then_some(buffer.addr)
                    })
                    .collect();
                for address in waiting {
                    if let Some(grant) = self
                        .channel_scheduler
                        .ul_process_cap_req(slot, address, &ReservationRequirement::Req1Slot)
                    {
                        self.channel_scheduler.dl_enqueue_grant(slot, address, grant);
                    }
                }
            }
        }

        if self.channel_scheduler.cur_dltime != ts && self.channel_scheduler.cur_dltime == (TdmaTime { t: 0, f: 0, m: 0, h: 0 }) {
            // Upon start of the system, we need to set the dl time for the channel scheduler
            self.channel_scheduler.set_dl_time(ts);
        } else {
            // When running, we adopt the new time and check for desync
            self.channel_scheduler.tick_start(ts);
        }

        // Collect/construct traffic that should be sent down to the LMAC
        // This is basically the _previous_ timeslot
        let elem = self.channel_scheduler.finalize_ts_for_tick();
        let s = SapMsg {
            sap: Sap::TmvSap,
            src: self.self_component,
            dest: TetraEntity::Lmac,
            msg: SapMsgInner::TmvUnitdataReq(elem),
        };
        tracing::trace!("UmacBs tick: Pushing finalized timeslot to LMAC: {:?}", s);
        queue.push_back(s);
    }
}

/// Pack UL ACELP voice bits (274 bits, one-bit-per-byte) into packed byte array for DL transmission.
/// Handles both already-packed (35 bytes) and unpacked (274 bytes) formats.
fn pack_ul_acelp_bits(bits: &[u8]) -> Option<Vec<u8>> {
    const PACKED_TCH_S_BYTES: usize = (TCH_S_CAP + 7) / 8;

    // Already packed format — pass through
    if bits.len() == PACKED_TCH_S_BYTES {
        return Some(bits.to_vec());
    }
    // Insufficient data
    if bits.len() < TCH_S_CAP {
        return None;
    }

    // Pack 274 one-bit-per-byte into 35 bytes (last byte has 2 padding bits)
    let mut out = Vec::with_capacity(PACKED_TCH_S_BYTES);
    for chunk_idx in 0..PACKED_TCH_S_BYTES {
        let mut byte = 0u8;
        for bit in 0..8 {
            let bit_idx = chunk_idx * 8 + bit;
            if bit_idx < TCH_S_CAP {
                byte |= (bits[bit_idx] & 1) << (7 - bit);
            }
        }
        out.push(byte);
    }
    Some(out)
}
