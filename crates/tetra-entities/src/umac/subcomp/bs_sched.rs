use std::collections::VecDeque;

use tetra_config::bluestation_bs::{MacSlot, NUM_TIMESLOTS, SharedConfig, StackState};
use tetra_core::{BitBuffer, TdmaTime, TetraAddress, unimplemented_log};
use tetra_crypto::components::aie;
use tetra_pdus::cmce::CallId;
use tetra_saps::PhyBlockNum;
use tetra_saps::TxReporter;
use tetra_saps::tmv::{TmvUnitdataReq, TmvUnitdataReqSlot, enums::logical_chans::LogicalChannel};
use tetra_saps::{PhysicalChannel, Todo};

use crate::umac::subcomp::aie::{KSS_OFFSET_HALF_SLOT_2, TCH_S_FRAME_BITS, UmacAieHelper};
use crate::{lmac::components::scrambler, umac::subcomp::bs_frag::BsFragger};
use tetra_pdus::umac::enums::access_code::AccessCode;
use tetra_pdus::umac::structs::access_field::AccessField;
use tetra_pdus::umac::structs::base_frame_length::BaseFrameLength;
use tetra_pdus::{
    mle::pdus::{d_mle_sync::DMleSync, d_mle_sysinfo::DMleSysinfo},
    umac::{
        enums::{
            access_assign_dl_usage::AccessAssignDlUsage, access_assign_ul_usage::AccessAssignUlUsage,
            basic_slotgrant_cap_alloc::BasicSlotgrantCapAlloc, basic_slotgrant_granting_delay::BasicSlotgrantGrantingDelay,
            reservation_requirement::ReservationRequirement,
        },
        fields::basic_slotgrant::BasicSlotgrant,
        pdus::{
            access_assign::AccessAssign, access_assign_fr18::AccessAssignFr18, mac_resource::MacResource, mac_sync::MacSync,
            mac_sysinfo::MacSysinfo,
        },
    },
};

/// We submit this many TX timeslots ahead of the current time
pub const MACSCHED_TX_AHEAD: usize = 1;

// We schedule up to this many frames ahead
pub const MACSCHED_NUM_FRAMES: usize = 18;

/// Largest granting delay expressible in a basic slot grant (0b1101, EN 300 392-2 table 21.96)
const MAX_GRANTING_DELAY: usize = 13;

const NULL_PDU_LEN_BITS: usize = 16;

pub const SCH_HD_CAP: usize = 124;
pub const SCH_F_CAP: usize = 268;
pub const TCH_S_CAP: usize = 274;

// The default access frame marker used in access fields
const DEFAULT_ACCESS_FRAME_MARKER: BaseFrameLength = BaseFrameLength::Subslots2;

#[derive(Debug)]
pub struct PrecomputedUmacPdus {
    pub mac_sysinfo1: MacSysinfo,
    pub mac_sysinfo2: MacSysinfo,
    pub mle_sysinfo: DMleSysinfo,
    pub mac_sync: MacSync,
    pub mle_sync: DMleSync,
}

#[derive(Debug)]
pub struct TimeslotSchedule {
    /// Absolute UL time prevents a future frame-18 reservation aliasing an older ring entry.
    pub time: Option<TdmaTime>,
    pub ul1: Option<u32>,
    pub ul2: Option<u32>,
    // pub dl: Option<TmvUnitdataReq>,
}

// #[derive(Debug)]
pub struct BsChannelScheduler {
    config: SharedConfig,
    state: StackState,
    aie: Option<UmacAieHelper>,

    pub cur_dltime: TdmaTime,
    scrambling_code: u32,
    precomps: PrecomputedUmacPdus,
    /// Collect dltx traffic here that can't be sent this slot.
    /// Swapped back into the dltx_queues method at the end of the tick.
    dltx_next_slot_queue: Vec<DlSchedElem>,
    /// Four queues for scheduled downlink traffic, one per timeslot
    dltx_queues: [Vec<DlSchedElem>; 4],
    ulsched: [[TimeslotSchedule; MACSCHED_NUM_FRAMES]; 4],

    /// Downlink speech blocks queued for transmission, per timeslot
    tx_data: [VecDeque<Vec<u8>>; 4],

    /// Previous tick's slot occupant (call id) per timeslot, so per-slot MAC state is wiped
    /// exactly once when the circuit on a slot opens, closes or is replaced.
    slot_owner: [Option<CallId>; 4],

    /// Previous tick's derived hangtime per timeslot, so the leave-hangtime cleanup runs
    /// exactly once on the transition. The hangtime itself lives in the shared circuit
    /// state and is read through `MacSlot::in_hangtime`.
    was_hangtime: [bool; 4],

    /// Per-timeslot set of SSIs whose RandomAccessAck was dropped by dl_drop_all_except_stolen.
    /// The next STCH built for a matching SSI should carry random_access_flag=true to properly
    /// acknowledge the random access per ETSI 21.4.3.1.
    pending_ra_acks: [Vec<u32>; 4],
}

#[derive(Debug)]
pub enum DlSchedElem {
    /// A SYSINFO or neighboring cells info block. The integer determines which of the precomputed blocks to use (SYSINFO1, SYSINFO2, NEIGHBORING_CELLS
    Broadcast(Todo),

    /// A received MAC-ACCESS PDU still has to be acknowledged
    RandomAccessAck(TetraAddress),

    /// A slotgrant response, which has to be transmitted with high priority or the delay numbers will be off
    /// ssi and BasicSlotgrant are provided.
    Grant(TetraAddress, BasicSlotgrant),

    /// A MAC-RESOURCE PDU. May be split into fragments upon processing, in which case a FragBuf will be inserted after processing the resource.
    Resource(MacResource, BitBuffer, Option<TxReporter>),

    /// A FragBuf containing remaining non-transmitted information after a MAC-RESOURCE start has been transmitted
    FragBuf(BsFragger),

    /// Call-owned signalling: short PDUs use STCH, long messages use frame-18 SACCH.
    Stealing {
        call_id: CallId,
        releasing: bool,
        sacch: bool,
        fragments: BsFragger,
    },
}

const EMPTY_SCHED_ELEM: TimeslotSchedule = TimeslotSchedule {
    time: None,
    ul1: None,
    ul2: None,
    // dl: None,
};
const EMPTY_SCHED_CHANNEL: [TimeslotSchedule; MACSCHED_NUM_FRAMES] = [EMPTY_SCHED_ELEM; MACSCHED_NUM_FRAMES];
const EMPTY_SCHED: [[TimeslotSchedule; MACSCHED_NUM_FRAMES]; 4] = [EMPTY_SCHED_CHANNEL; 4];

impl BsChannelScheduler {
    pub fn new(config: SharedConfig, state: StackState, precomps: PrecomputedUmacPdus) -> Self {
        let scrambling_code =
            scrambler::tetra_scramb_get_init(config.config().net.mcc, config.config().net.mnc, config.config().cell.colour_code);
        let aie = Some(UmacAieHelper::new(config.clone(), state.clone()));
        BsChannelScheduler {
            config,
            state,
            aie,
            cur_dltime: TdmaTime { t: 0, f: 0, m: 0, h: 0 }, // Intentionally invalid, updated in tick function
            scrambling_code,
            precomps,
            dltx_next_slot_queue: Vec::new(),
            dltx_queues: [Vec::new(), Vec::new(), Vec::new(), Vec::new()],
            ulsched: EMPTY_SCHED,
            tx_data: [VecDeque::new(), VecDeque::new(), VecDeque::new(), VecDeque::new()],
            slot_owner: [None; 4],
            was_hangtime: [false, false, false, false],
            pending_ra_acks: [Vec::new(), Vec::new(), Vec::new(), Vec::new()],
        }
    }

    /// The timeslot is in call hangtime: keep the circuit allocated but stop sending
    /// traffic-plane TCH blocks. Instead, transmit signalling-plane idle (Null PDUs) and
    /// signal UL usage as AssignedOnly so MS can request the floor. Derived from the shared
    /// circuit state.
    pub fn is_hangtime(&self, ts: u8) -> bool {
        if !(1..=4).contains(&ts) {
            tracing::warn!("BsChannelScheduler::is_hangtime: invalid ts {}", ts);
            return false;
        }
        self.mac_slot(ts).is_some_and(|s| s.in_hangtime)
    }

    fn is_hangtime_effective(&self, ts: u8) -> bool {
        if !self.is_hangtime(ts) {
            return false;
        }
        // If a stealing block is still queued for this slot, keep traffic mode
        // so it can be delivered via FACCH.
        !self.has_pending_stealing(ts)
    }

    fn has_pending_stealing(&self, ts: u8) -> bool {
        let slot = ts as usize - 1;
        self.dltx_queues
            .get(slot)
            .map(|q| {
                q.iter()
                    .any(|e| matches!(e, DlSchedElem::Stealing { sacch: false, fragments, .. } if !fragments.is_cancelled()))
            })
            .unwrap_or(false)
    }

    fn generate_hangtime_idle_schf(&self) -> BitBuffer {
        // Full-slot SCH/F carrying a Null PDU (idle).
        let mut buf = BitBuffer::new(SCH_F_CAP);
        let pdu = MacResource::null_pdu();
        pdu.to_bitbuf(&mut buf).unwrap();
        buf
    }

    /// Update the System Wide Services flag in the broadcast SYSINFO.
    pub fn set_system_wide_services_state(&mut self, enabled: bool) {
        if self.precomps.mle_sysinfo.bs_service_details.system_wide_services != enabled {
            self.precomps.mle_sysinfo.bs_service_details.system_wide_services = enabled;
            // Should already be signalled at SwMI interface level
            tracing::debug!(
                "BsChannelScheduler: system_wide_services {}",
                if enabled { "ENABLED" } else { "DISABLED" }
            );
        }
    }

    /// Fully wipe the schedule
    pub fn purge_schedule(&mut self) {
        self.dltx_queues = [Vec::new(), Vec::new(), Vec::new(), Vec::new()];
        self.ulsched = EMPTY_SCHED;
    }

    /// Sets the current downlink time to the given TdmaTime
    /// Wipes the schedule, as it can no longer be guaranteed to be valid
    pub fn set_dl_time(&mut self, new_ts: TdmaTime) {
        self.cur_dltime = new_ts;
        self.purge_schedule();
    }

    pub fn ul_ts_to_sched_index(&self, ts: &TdmaTime) -> usize {
        let to_index = (ts.f as usize - 1) + ((ts.m as usize - 1) * 18) + (ts.h as usize * 18 * 60);
        to_index % MACSCHED_NUM_FRAMES
    }

    ///////// UPLINK GRANT PROCESSING /////////

    /// Finds a grant opportunity for uplink transmission
    /// If num_slots is 1, is_halfslot may specifiy whether only a half slot is needed
    /// Returns (opportunities_to_skip, Vec<timestamps_of_granted_slots>)
    /// Returns None if no suitable opportunity is found in the schedule
    pub fn ul_find_grant_opportunity(&self, t: u8, num_slots: usize, is_halfslot: bool) -> Option<(usize, Vec<TdmaTime>)> {
        if self.mac_slot(t).is_some_and(|slot| !slot.in_hangtime) {
            if num_slots != 1 {
                return None;
            }
            let mut grant_time = self.cur_dltime.add_timeslots(MACSCHED_TX_AHEAD as i32).forward_to_timeslot(t);
            if grant_time.f == 18 {
                grant_time = grant_time.add_timeslots(4);
            }
            let candidate = grant_time.add_timeslots(i32::from(18 - grant_time.f) * 4);
            if candidate.is_mandatory_clch() {
                return None;
            }
            let reservation = &self.ulsched[t as usize - 1][self.ul_ts_to_sched_index(&candidate)];
            let expired = reservation.time.is_none_or(|time| time.diff(self.cur_dltime.add_timeslots(-2)) < 0);
            let free = expired
                || (reservation.ul1.is_none() && reservation.ul2.is_none())
                || (reservation.time == Some(candidate) && is_halfslot && (reservation.ul1.is_none() || reservation.ul2.is_none()));
            return free.then_some((14, vec![candidate]));
        }
        // The granting delay counts from the DL slot carrying the grant (EN 300 392-2 clause 23.5.2.2.2).
        // No signalling is sent on DL frame 18, so the grant is then sent in the following frame.
        let mut first_opportunity = self.cur_dltime.forward_to_timeslot(t);
        if first_opportunity.f == 18 {
            first_opportunity = first_opportunity.add_timeslots(4);
        }
        let mut grant_timeslots: Vec<TdmaTime> = Vec::with_capacity(num_slots);

        assert!(!is_halfslot || num_slots == 1, "is_halfslot set for num_slots > 1");

        for dist in 0..MACSCHED_NUM_FRAMES - 1 {
            // let candidate_t = self.cur_ts.add_timeslots(dist as i32 * 4);
            // Base off of internal perception of time, convert to UL time
            // Below may crash someday, but I'd want to investigate that situation
            let candidate_t = first_opportunity.add_timeslots(dist as i32 * 4);
            assert!(
                candidate_t.t == first_opportunity.t,
                "ul_find_grant_opportunity: candidate_t.ts {} does not match requested ts {}. Please report this to developer. ",
                candidate_t.t,
                first_opportunity.t
            );

            tracing::debug!(
                "ul_find_grant_opportunity: considering candidate ul_ts {}, have {:?}",
                candidate_t,
                grant_timeslots
            );

            if candidate_t.is_mandatory_clch() {
                // Not an opportunity; skip. The MS jumps over it within a multi-slot grant,
                // but counts it as a delay opportunity.
                continue;
            }

            let index = self.ul_ts_to_sched_index(&candidate_t);
            let elem = &self.ulsched[t as usize - 1][index];
            // tracing::debug!("ul_find_grant_opportunity: sched[{}] ts {}: {:?}", index, candidate_t, elem);
            if elem.time.is_none_or(|time| time.diff(self.cur_dltime.add_timeslots(-2)) < 0)
                || (elem.ul1.is_none() && elem.ul2.is_none())
                || (elem.time == Some(candidate_t) && is_halfslot && (elem.ul1.is_none() || elem.ul2.is_none()))
            {
                // Free UL slot, add this timeslot to result vec
                grant_timeslots.push(candidate_t);
            } else {
                // Something is here, clear our grant timeslots
                grant_timeslots.clear();
            }

            // Check if done
            if grant_timeslots.len() == num_slots {
                // Delay in opportunities on this channel, including any frame 18 slots
                let delay = (grant_timeslots[0].diff(first_opportunity) / 4) as usize;
                if delay > MAX_GRANTING_DELAY {
                    // Not expressible as a granting delay
                    return None;
                }
                return Some((delay, grant_timeslots));
            }
        }

        // If we get here, we did not find a suitable grant opportunity
        None
    }

    /// Reserves all slots designated in a grant option
    /// If only one halfslot is needed, returns 1 or 2 designating which slot was reserved
    pub fn ul_reserve_grant(&mut self, ssi: u32, grant_timestamps: Vec<TdmaTime>, is_halfslot: bool) -> u8 {
        assert!(!grant_timestamps.is_empty());
        assert!(!is_halfslot || grant_timestamps.len() == 1);
        // let ts = grant_timestamps[0].t as usize;
        for ts in grant_timestamps {
            let index = self.ul_ts_to_sched_index(&ts);

            let elem: &mut TimeslotSchedule = &mut self.ulsched[ts.t as usize - 1][index];
            if elem.time != Some(ts) {
                elem.ul1 = None;
                elem.ul2 = None;
            }
            elem.time = Some(ts);
            if is_halfslot {
                if elem.ul1.is_none() {
                    elem.ul1 = Some(ssi);
                    return 1;
                } else {
                    assert!(elem.ul2.is_none(), "ul_reserve_grant: ul2 already set for ts {:?}, ssi {}", ts, ssi);
                    elem.ul2 = Some(ssi);
                    return 2;
                }
            } else {
                assert!(elem.ul1.is_none(), "ul_reserve_grant: ul1 already set for ts {:?}, ssi {}", ts, ssi);
                assert!(elem.ul2.is_none(), "ul_reserve_grant: ul2 already set for ts {:?}, ssi {}", ts, ssi);
                elem.ul1 = Some(ssi);
                elem.ul2 = Some(ssi);
            }
        }

        // Full slots reserved
        0
    }

    /// Tries to find a way to satisfy a granting request, and reserves the slots in the schedule.
    /// If successful, returns a BasicSlotgrant with the granting delay and capacity allocation.
    pub fn ul_process_cap_req(&mut self, timeslot: u8, addr: TetraAddress, res_req: &ReservationRequirement) -> Option<BasicSlotgrant> {
        let is_halfslot = res_req == &ReservationRequirement::Req1Subslot;
        let traffic = self.mac_slot(timeslot).is_some_and(|slot| !slot.in_hangtime);
        // A traffic channel has only SACCH for reserved UL access (23.5.2.2.4 note 2).
        // Grant one opportunity; an unfinished SACCH reassembly gets another later.
        if traffic
            && self.dltx_queues[timeslot as usize - 1]
                .iter()
                .any(|item| matches!(item, DlSchedElem::Grant(..)))
        {
            return None;
        }
        let requested_cap = if is_halfslot || traffic { 1 } else { res_req.to_req_slotcount() };

        // Find a suitable grant opportunity
        let grant_op = self.ul_find_grant_opportunity(timeslot, requested_cap, is_halfslot);

        tracing::debug!(
            "ul_process_cap_req: addr {}, res_req {:?}, requested_cap {}, is_halfslot {}, grant_op: {:?}",
            addr,
            res_req,
            requested_cap,
            is_halfslot,
            grant_op
        );

        // If found, reserve the slots and return a BasicSlotgrant
        if let Some((skips, grant_timestamps)) = grant_op {
            // Reserve the target granting opportunity. Get subslot (only relevant for halfslot reservation)
            let subslot = self.ul_reserve_grant(addr.ssi, grant_timestamps, is_halfslot);

            // tracing::info!("After grant:")
            // self.dump_ul_schedule_full(false);

            // Build BasicSlotgrant response element
            let cap_alloc = if res_req == &ReservationRequirement::Req1Subslot {
                match subslot {
                    1 => BasicSlotgrantCapAlloc::FirstSubslotGranted,
                    2 => BasicSlotgrantCapAlloc::SecondSubslotGranted,
                    _ => unreachable!("ul_process_cap_req: subslot must be 1 or 2, got {}", subslot),
                }
            } else {
                BasicSlotgrantCapAlloc::from_req_slotcount(requested_cap)
            };
            let grant_delay = if traffic {
                BasicSlotgrantGrantingDelay::AllocStartsAtOpportunityInFr18
            } else if skips == 0 {
                BasicSlotgrantGrantingDelay::CapAllocAtNextOpportunity
            } else {
                BasicSlotgrantGrantingDelay::DelayNOpportunities(skips as u8)
            };
            Some(BasicSlotgrant {
                capacity_allocation: cap_alloc,
                granting_delay: grant_delay,
            })
        } else {
            tracing::warn!(
                "ul_process_cap_req: no suitable grant opportunity found for addr {}, res_req {:?}",
                addr,
                res_req
            );
            None
        }
    }

    pub fn ul_has_pending_grant(&self, timeslot: u8, ssi: u32) -> bool {
        let now = self.cur_dltime.add_timeslots(-2);
        self.ulsched[timeslot as usize - 1]
            .iter()
            .any(|entry| entry.time.is_some_and(|time| time.diff(now) >= 0) && (entry.ul1 == Some(ssi) || entry.ul2 == Some(ssi)))
    }

    /// Returns schedule info for the given uplink timeslot and full-or-subslot
    /// If Both is requested, schedule is assumed to have matching allocation for two subslots
    /// If not, a warning is issued and None is returned.
    pub fn ul_get_slot_owner(&self, ts: TdmaTime, slot: PhyBlockNum) -> Option<u32> {
        let sched = &self.ulsched[ts.t as usize - 1][self.ul_ts_to_sched_index(&ts)];
        if sched.time != Some(ts) {
            return None;
        }
        match slot {
            PhyBlockNum::Block1 => sched.ul1,
            PhyBlockNum::Block2 => sched.ul2,
            PhyBlockNum::Both => {
                if sched.ul1 != sched.ul2 {
                    tracing::warn!("ul_get_slot_owner: requested Both but ul1 {:?} != ul2 {:?}", sched.ul1, sched.ul2);
                    return None;
                }
                sched.ul1
            }
            _ => unreachable!(),
        }
    }

    // Releases a granted UL reservation. ETSI 23.4.3.1.2 permits discarding a continuation
    // only on decode failure or on a new MAC-ACCESS PDU superseding it. Call this on those
    // two events, not on a timer, so the reservation stays valid for exactly as long as
    // ETSI requires the BS to keep attempting reception.
    pub fn ul_release_slot(&mut self, ts: TdmaTime, slot: PhyBlockNum) {
        let sched = &mut self.ulsched[ts.t as usize - 1][self.ul_ts_to_sched_index(&ts)];
        if sched.time != Some(ts) {
            return;
        }
        match slot {
            PhyBlockNum::Block1 => sched.ul1 = None,
            PhyBlockNum::Block2 => sched.ul2 = None,
            PhyBlockNum::Both => {
                sched.ul1 = None;
                sched.ul2 = None;
            }
            _ => unreachable!(),
        }
    }

    fn ul_get_usage(&self, ts: TdmaTime) -> AccessAssignUlUsage {
        let ul_sched = &self.ulsched[ts.t as usize - 1][self.ul_ts_to_sched_index(&ts)];
        if ul_sched.time != Some(ts) {
            return AccessAssignUlUsage::CommonOnly;
        }
        match (ul_sched.ul1, ul_sched.ul2) {
            (Some(_), Some(_)) => AccessAssignUlUsage::AssignedOnly,
            (Some(_), None) => AccessAssignUlUsage::CommonAndAssigned,
            (None, None) => AccessAssignUlUsage::CommonOnly,
            _ => unreachable!("ul2 can't be set with ul1 None"),
        }
    }

    ////////// DOWNLINK SCHEDULING /////////

    /// Registers that we should transmit a MAC-RESOURCE or similar with a grant, somewhere this tick
    pub fn dl_enqueue_grant(&mut self, ts: u8, addr: TetraAddress, grant: BasicSlotgrant) {
        tracing::debug!("dl_enqueue_grant: ts {} enqueueing PDU {:?} for addr {}", ts, grant, addr);
        let elem = DlSchedElem::Grant(addr, grant);
        self.dltx_queues[ts as usize - 1].push(elem);
    }

    pub fn dl_enqueue_random_access_ack(&mut self, ts: u8, addr: TetraAddress) {
        tracing::debug!(
            "dl_enqueue_random_access_ack: ts {} enqueueing random access acknowledgementfor addr {}",
            ts,
            addr
        );
        let queue = &mut self.dltx_queues[ts as usize - 1];
        if !queue
            .iter()
            .any(|item| matches!(item, DlSchedElem::RandomAccessAck(pending) if pending.ssi == addr.ssi))
        {
            queue.push(DlSchedElem::RandomAccessAck(addr));
        }
    }

    pub fn dl_enqueue_tma(&mut self, pdu: MacResource, sdu: BitBuffer, tx_reporter: Option<TxReporter>) {
        // Get all timeslots on which a relevant MS is listening
        // let timeslots: [u8; NUM_TIMESLOTS] = self.identify_timeslots_for_ssi(pdu.addr);
        tracing::warn!("identify_timeslots_for_ssi not implemented yet, defaulting to ts1");
        let timeslots: [u8; NUM_TIMESLOTS] = [1, 0, 0, 0];

        // Queue the message for all timeslots on which we should transmit this message.
        // The loop basically prevents cloning the last element.
        for i in 0..NUM_TIMESLOTS {
            let ts = timeslots[i];
            let next_ts = if i < NUM_TIMESLOTS - 1 { timeslots[i + 1] } else { 0 };
            assert!(ts > 0);

            tracing::debug!(
                "dl_enqueue_tma: ts {} enqueueing {} PDU {:?} SDU {}",
                if tx_reporter.is_some() { "reported" } else { "" },
                ts,
                pdu,
                sdu.dump_bin(),
            );

            if next_ts > 0 {
                // There is another ts for which we need to transmit this message.
                // Clone the message now and push it to the current ts.
                let elem = DlSchedElem::Resource(pdu.clone(), sdu.clone(), tx_reporter.clone());
                self.dltx_queues[ts as usize - 1].push(elem);
            } else {
                // This is the last ts on which we need to transmit this message
                let elem = DlSchedElem::Resource(pdu, sdu, tx_reporter);
                self.dltx_queues[ts as usize - 1].push(elem);
                break;
            }
        }
    }

    /// Consumes and returns true if a pending random access ack exists for the given SSI on
    /// this timeslot. Used when building STCH blocks so the MAC-RESOURCE can carry
    /// random_access_flag=true per ETSI 21.4.3.1.
    pub fn take_pending_ra_ack(&mut self, ts: u8, ssi: u32) -> bool {
        let pending = &mut self.pending_ra_acks[ts as usize - 1];
        if let Some(pos) = pending.iter().position(|&s| s == ssi) {
            pending.remove(pos);
            return true;
        }
        let queue = &mut self.dltx_queues[ts as usize - 1];
        if let Some(pos) = queue
            .iter()
            .position(|item| matches!(item, DlSchedElem::RandomAccessAck(addr) if addr.ssi == ssi))
        {
            queue.remove(pos);
            return true;
        }
        false
    }

    /// STCH cannot fragment across slots (23.4.2.1.7). Use SACCH for anything larger
    /// than one half-slot, keeping the complete TM-SDU and its LLC acknowledgement intact.
    pub fn dl_enqueue_stealing(&mut self, ts: u8, pdu: MacResource, mut sdu: BitBuffer, tx_reporter: Option<TxReporter>) {
        tracing::info!(
            "dl_enqueue_stealing: ts {} enqueueing STCH {:?} ({} SDU bits)",
            ts,
            pdu,
            sdu.get_len()
        );
        let Some((owner, releasing)) = self
            .state
            .with_circuits(|circuits| circuits.get_circuit_by_dl_ts(ts).map(|call| (call.call_id, call.is_releasing())))
        else {
            tracing::warn!("discarding STCH signalling on unassigned ts {ts}");
            if let Some(reporter) = tx_reporter {
                reporter.mark_discarded();
            }
            return;
        };
        if releasing {
            // A long D-INFO must not hold up the call's D-RELEASE.
            self.dltx_queues[ts as usize - 1]
                .retain(|item| !matches!(item, DlSchedElem::Stealing { call_id, releasing: false, .. } if *call_id == owner));
        }
        let sacch = pdu.compute_header_len() + sdu.get_len() > SCH_HD_CAP;
        sdu.seek(0);
        self.dltx_queues[ts as usize - 1].push(DlSchedElem::Stealing {
            call_id: owner,
            releasing,
            sacch,
            fragments: BsFragger::new_assigned(pdu, sdu, tx_reporter),
        });
    }

    fn dl_build_assigned_block(&mut self, t: TdmaTime, sacch: bool, capacity: usize, kss_offset: usize) -> Option<BitBuffer> {
        let q = &mut self.dltx_queues[t.t as usize - 1];
        q.retain(|item| !matches!(item, DlSchedElem::Stealing { fragments, .. } if fragments.is_cancelled()));
        let index = q
            .iter()
            .position(|item| matches!(item, DlSchedElem::Stealing { sacch: channel, .. } if *channel == sacch))?;
        let DlSchedElem::Stealing {
            call_id,
            releasing,
            mut fragments,
            ..
        } = q.remove(index)
        else {
            unreachable!()
        };
        if sacch && fragments.should_wait_for_full_slot(capacity, SCH_F_CAP) {
            self.dltx_queues[t.t as usize - 1].insert(
                index,
                DlSchedElem::Stealing {
                    call_id,
                    releasing,
                    sacch,
                    fragments,
                },
            );
            return None;
        }
        let mut block = BitBuffer::new(capacity);
        let complete = fragments.get_next_chunk_at(&mut block, t, &self.aie, kss_offset);
        assert!(sacch || complete, "STCH must not fragment across slots");
        if !complete {
            self.dltx_queues[t.t as usize - 1].insert(
                index,
                DlSchedElem::Stealing {
                    call_id,
                    releasing,
                    sacch,
                    fragments,
                },
            );
        }

        // Complete the remaining half-slot capacity with a Null PDU followed by
        // a '1' and zeros (ETSI 23.4.2.2), instead of leaving raw zeros.
        if block.get_len_remaining() >= NULL_PDU_LEN_BITS {
            let mut null_pdu = MacResource::null_pdu();
            let _ = null_pdu.update_len_and_fill_ind(0);
            let _ = null_pdu.to_bitbuf(&mut block);
        }
        if block.get_len_remaining() > 0 {
            block.write_bit(1);
            // Rest of the buffer is already zeroed.
        }
        Some(block)
    }

    fn dl_enqueue_tma_frag_next_frame(&mut self, fragger: BsFragger) {
        tracing::debug!("dl_enqueue_tma_frag_next_frame: enqueueing {:?}", fragger);
        let elem = DlSchedElem::FragBuf(fragger);
        self.dltx_next_slot_queue.push(elem);
    }

    pub fn dl_schedule_tmb(&mut self, _traffic: BitBuffer, _ts: &TdmaTime) {
        unimplemented!("Broadcast scheduling not implemented yet");
    }

    // pub fn dl_schedule_tmd(&mut self, _traffic: BitBuffer, _ts: &TdmaTime) {
    //     unimplemented!("Traffic scheduling not implemented yet");
    // }

    pub fn dl_schedule_tmd(&mut self, ts: u8, block: Vec<u8>) {
        if !self.circuit_is_active(ts) {
            tracing::warn!("dl_schedule_tmd: no circuit on ts {}", ts);
            return;
        }
        self.tx_data[ts as usize - 1].push_back(block);
    }

    /// The circuit occupying this timeslot, as the MAC sees it.
    pub fn mac_slot(&self, ts: u8) -> Option<MacSlot> {
        if !(1..=4).contains(&ts) {
            return None;
        }
        self.state.with_circuits(|c| c.mac_slot(ts))
    }

    /// A circuit occupies this timeslot. Uplink and downlink are always allocated together,
    /// so this holds for both directions.
    pub fn circuit_is_active(&self, ts: u8) -> bool {
        self.mac_slot(ts).is_some()
    }

    /// Timeslot whose downlink carries what this timeslot's uplink receives, for a cross-routed
    /// duplex call.
    pub fn ul_peer_ts(&self, ts: u8) -> Option<u8> {
        self.mac_slot(ts).and_then(|s| s.peer_ts)
    }

    /// True when the downlink speech of the circuit on this timeslot comes from the network,
    /// so uplink speech must not be looped back onto it.
    pub fn dl_is_from_network(&self, ts: u8) -> bool {
        self.mac_slot(ts).is_some_and(|s| s.dl_from_network)
    }

    /// Drops any downlink speech still queued for a timeslot whose circuit is gone.
    fn clear_tx_data(&mut self, ts: u8) {
        let queue = &mut self.tx_data[ts as usize - 1];
        if !queue.is_empty() {
            tracing::debug!("clear_tx_data: dropping {} queued speech blocks on ts {}", queue.len(), ts);
            queue.clear();
        }
    }

    /// Takes a block or None value.
    /// If block is present and some signalling channel, and space is available,
    /// adds a trailing Null PDU.
    /// If blk is None, returns None.
    /// Otherwise, returns blk unchanged (eg. for SYNC, broadcast, etc).
    pub fn try_add_null_pdus(&mut self, blk: Option<TmvUnitdataReq>) -> Option<TmvUnitdataReq> {
        // A null pdu in a slot:
        // 0000000000010000100000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000
        // Oddly, the fill_bits ind is set to 0, while a fill bit is indeed present to fill the slot.
        // We replicate that behavior here.
        if let Some(mut b) = blk {
            // STCH: MAC-U-SIGNAL occupies entire half-slot (3-bit header + 121-bit TM-SDU).
            // No additional MAC PDUs may be concatenated; receiver passes all bits after header to LLC.
            // Adding a null PDU would corrupt TM-SDU (misinterpreted as optional CMCE element flags).
            if b.logical_channel == LogicalChannel::SchHd || b.logical_channel == LogicalChannel::SchF {
                if b.mac_block.get_len_remaining() >= NULL_PDU_LEN_BITS {
                    tracing::trace!("try_add_null_pdus: closing blk with Null PDU");

                    // We have room for a Null PDU
                    let mut null_pdu = MacResource::null_pdu();
                    null_pdu.length_ind = 2; // Null PDU is 16 bits
                    let _ = null_pdu.update_len_and_fill_ind(0);
                    null_pdu.to_bitbuf(&mut b.mac_block).unwrap(); // Just a null pdu

                // TODO FIXME: it's possibly the best idea to still add fill bits trailing this null pdu.
                // Check real-world captures.
                } else {
                    tracing::debug!(
                        "try_add_null_pdus: not enough space for Null PDU in block, got {} bits remaining",
                        b.mac_block.get_len_remaining()
                    );
                }
            }

            Some(b)
        } else {
            None
        }
    }

    /// Returns a mutable reference to the first scheduled resource for the given timeslot and address
    pub fn dl_get_scheduled_resource_for_ssi(&mut self, ts: TdmaTime, addr: &TetraAddress) -> Option<&mut DlSchedElem> {
        let queue = &mut self.dltx_queues[ts.t as usize - 1];

        for index in 0..queue.len() {
            let elem = &mut queue[index];
            if let DlSchedElem::Resource(pdu, _sdu, _repeat) = elem {
                if let Some(pdu_ssi) = pdu.addr {
                    if pdu_ssi.ssi == addr.ssi {
                        // Found a resource for this address
                        return queue.get_mut(index);
                    }
                }
            }
        }
        // No resource for this address was found
        None
    }

    /// Make a minimal resource to contain a grant or a random access acknowledgement
    pub fn dl_make_minimal_resource(addr: &TetraAddress, grant: Option<BasicSlotgrant>, random_access_ack: bool) -> MacResource {
        let mut pdu = MacResource {
            fill_bits: false, // updated later
            pos_of_grant: 0,
            encryption_mode: 0,
            random_access_flag: random_access_ack,
            length_ind: 0, // updated later
            addr: Some(*addr),
            event_label: None,
            usage_marker: None,
            power_control_element: None,
            slot_granting_element: grant,
            chan_alloc_element: None,
        };
        pdu.update_len_and_fill_ind(0);
        pdu
    }

    /// Takes and removes all grants and random access acknowledgements from the given timeslot's queue, returning them as a vec.
    pub fn dl_take_all_grants_and_acks(&mut self, timeslot: u8) -> Vec<DlSchedElem> {
        let queue = &mut self.dltx_queues[timeslot as usize - 1];
        let mut taken = Vec::new();

        let mut i = 0;
        while i < queue.len() {
            if matches!(queue[i], DlSchedElem::Grant(_, _) | DlSchedElem::RandomAccessAck(_)) {
                let elem = queue.remove(i);
                taken.push(elem);
            } else {
                i += 1;
            }
        }
        taken
    }

    /// Removes all elements from the schedule, except stolen blocks. This function is used
    /// when leaving hangtime to clear out any stale grants, resources, etc that can only be processed in signaling mode,
    /// while keeping stealing blocks that may still need to be transmitted via FACCH.
    /// Discarded elements are reported as such via tx_reporter if available. Returns true if elements were discarded.
    pub fn dl_drop_all_except_stolen(&mut self, timeslot: u8) -> bool {
        let queue = &mut self.dltx_queues[timeslot as usize - 1];
        let mut i = 0;
        let mut item_was_discarded = false;
        while i < queue.len() {
            if matches!(queue[i], DlSchedElem::Stealing { .. }) {
                i += 1;
            } else {
                // Found a to-be-discarded element.
                // Remove, log, and call tx_reporter::mark_discarded() if applicable
                let elem = queue.remove(i);
                item_was_discarded = true;
                tracing::debug!("dl_drop_all_except_stolen: discarding scheduled {:?} on ts {}", elem, timeslot);

                match elem {
                    DlSchedElem::Resource(_, _, tx_reporter) => {
                        // Report as discarded manually
                        if let Some(tx_reporter) = tx_reporter {
                            tx_reporter.mark_discarded();
                        }
                    }

                    DlSchedElem::FragBuf(_) => {
                        // Fragger self-marks any unsent fragments as discarded when dropped, so we don't need to do anything here.
                    }

                    DlSchedElem::RandomAccessAck(addr) => {
                        // Save the SSI so the next STCH for this address can carry
                        // random_access_flag=true (ETSI 21.4.3.1)
                        self.pending_ra_acks[timeslot as usize - 1].push(addr.ssi);
                    }

                    DlSchedElem::Grant(..) | DlSchedElem::Broadcast(_) => {
                        // Silently dropped as internal or not equipped with a tx_reporter
                    }
                    _ => unreachable!(),
                }
            }
        }

        item_was_discarded
    }

    pub fn dl_integrate_sched_elems_for_timeslot(&mut self, ts: TdmaTime) {
        // Remove all grants and acks from queue and collect them into a vec
        let grants_and_acks = self.dl_take_all_grants_and_acks(ts.t);

        // Process grants and acks
        for elem in grants_and_acks {
            // Try to find existing resource for this address
            let addr = match &elem {
                DlSchedElem::Grant(addr, _) => addr,
                DlSchedElem::RandomAccessAck(addr) => addr,
                _ => panic!(),
            };
            let mac_resource = self.dl_get_scheduled_resource_for_ssi(ts, addr);
            match mac_resource {
                Some(DlSchedElem::Resource(pdu, _sdu, _repeat)) => {
                    // Integrate grant into the resource
                    match &elem {
                        DlSchedElem::Grant(_, grant) => {
                            tracing::debug!(
                                "dl_integrate_sched_elems_for_timeslot: Integrating grant {:?} into resource for addr {}",
                                grant,
                                addr
                            );
                            pdu.slot_granting_element = Some(grant.clone());
                        }
                        DlSchedElem::RandomAccessAck(_) => {
                            tracing::debug!(
                                "dl_integrate_sched_elems_for_timeslot: Integrating ack into resource for addr {}",
                                addr
                            );
                            pdu.random_access_flag = true;
                        }
                        _ => panic!(),
                    }
                }
                None => {
                    // No resource for this address was found, create a new one

                    let pdu = match &elem {
                        DlSchedElem::Grant(_, grant) => {
                            tracing::debug!(
                                "dl_integrate_sched_elems_for_timeslot: Creating new resource for addr {} with grant {:?}",
                                addr,
                                grant
                            );
                            Self::dl_make_minimal_resource(addr, Some(grant.clone()), false)
                        }
                        DlSchedElem::RandomAccessAck(_) => {
                            tracing::debug!(
                                "dl_integrate_sched_elems_for_timeslot: Creating new resource for addr {} with ack",
                                addr
                            );
                            Self::dl_make_minimal_resource(addr, None, true)
                        }
                        _ => panic!(),
                    };

                    // Push new resource into the queue. These do not need a tx_reporter
                    let dlsched_res = DlSchedElem::Resource(pdu, BitBuffer::new(0), None);
                    self.dltx_queues[ts.t as usize - 1].push(dlsched_res);
                }
                _ => panic!(),
            }
        }
    }

    fn dl_build_block_from_signalling_schedule(&mut self, ts: TdmaTime) -> Option<BitBuffer> {
        let mut buf_opt = None;

        while !self.dltx_queues[ts.t as usize - 1].is_empty() {
            let opt = self.dl_take_prioritized_sched_item(ts);

            match opt {
                Some(sched_elem) => {
                    match sched_elem {
                        DlSchedElem::Broadcast(_) => {
                            unimplemented_log!("finalize_ts_for_tick: Broadcast scheduling not implemented");
                        }

                        DlSchedElem::Resource(pdu, sdu, tx_reporter) => {
                            // Allocate bitbuf if not already done
                            let mut buf = buf_opt.unwrap_or_else(|| BitBuffer::new(SCH_F_CAP));

                            // Create fragger, either to send the whole PDU or to start fragmentation
                            let mut fragger = BsFragger::new(pdu, sdu, tx_reporter);
                            if !fragger.get_next_chunk(&mut buf, ts, &self.aie) {
                                // Fragmentation was started and we have more chunks to send
                                // Enqueue fragger with remaining data for retrieval next frame
                                self.dl_enqueue_tma_frag_next_frame(fragger);
                            }
                            buf_opt = Some(buf);
                        }

                        DlSchedElem::FragBuf(mut fragger) => {
                            // Allocate bitbuf if not already done
                            let mut buf = buf_opt.unwrap_or_else(|| BitBuffer::new(SCH_F_CAP));
                            if !fragger.get_next_chunk(&mut buf, ts, &self.aie) {
                                // Fragmentation was continued and we still have more chunks to send
                                // Re-enqueue fragger with remaining data for retrieval next frame
                                self.dl_enqueue_tma_frag_next_frame(fragger);
                            }
                            buf_opt = Some(buf);
                        }

                        DlSchedElem::Stealing { .. } => {
                            // Stealing items should only appear on traffic timeslots; discard if found here
                            tracing::warn!(
                                "dl_build_block_from_signalling_schedule: Stealing item found on non-traffic ts {}, discarding",
                                ts.t
                            );
                        }

                        _ => panic!("finalize_ts_for_tick: Unexpected DlSchedElem type: {:?}", sched_elem),
                    }
                }
                None => {
                    // No more items to process, we can finalize this timeslot
                    break;
                }
            }
        }

        // If any signalling could not be sent this slot, it should be in the next slot queue
        // Swap next slot queue into current slot queue, to schedule it for next frame
        if !self.dltx_next_slot_queue.is_empty() {
            let a = &mut self.dltx_queues[ts.t as usize - 1];
            let b = &mut self.dltx_next_slot_queue;
            assert!(a.is_empty(), "queue should be empty");
            std::mem::swap(a, b);
        }

        buf_opt
    }

    /// Build traffic block for active circuit. Returns (tch_block, optional_stch_block):
    /// - tch_block: speech/silence (274 bits)
    /// - stch_block: STCH signaling (124 bits) for FACCH stealing (EN 300 392-2, clause 23.5)
    /// Also reports transmission, if a TxReporter was attached to the DlSchedElem::Stealing element
    fn dl_build_traffic_block(&mut self, ts: TdmaTime) -> (BitBuffer, Option<BitBuffer>) {
        // Get speech data or silence
        let tch_buf = if let Some(block) = self.tx_data[ts.t as usize - 1].pop_front() {
            let mut buf = BitBuffer::from_vec(block);
            // Raw ACELP speech (274 bits for TCH/S).
            // Clamp to TCH_S_CAP as Vec may be larger (e.g. 280 bits).
            buf.set_raw_end(buf.get_raw_start() + TCH_S_CAP);
            buf
        } else {
            // No voice data queued — send silence frame (all zeros).
            // This is normal during hangtime or between voice bursts.
            BitBuffer::new(TCH_S_CAP)
        };

        // A MAC-ACCESS may carry only a BL-ACK: there need not be a CMCE response
        // into which its random-access acknowledgement could be piggybacked.
        let replies = self.dl_take_all_grants_and_acks(ts.t);
        let pending = std::mem::take(&mut self.pending_ra_acks[ts.t as usize - 1]);
        for reply in replies.into_iter().chain(
            pending
                .into_iter()
                .map(|ssi| DlSchedElem::RandomAccessAck(TetraAddress::new(ssi, tetra_core::SsiType::Issi))),
        ) {
            let is_grant = matches!(reply, DlSchedElem::Grant(..));
            let pdu = match reply {
                DlSchedElem::RandomAccessAck(addr) => Self::dl_make_minimal_resource(&addr, None, true),
                DlSchedElem::Grant(addr, grant) => Self::dl_make_minimal_resource(&addr, Some(grant), false),
                _ => unreachable!(),
            };
            self.dl_enqueue_stealing(ts.t, pdu, BitBuffer::new(0), None);
            if is_grant {
                // The encoded granting delay is relative to this transmitted slot.
                let queue = &mut self.dltx_queues[ts.t as usize - 1];
                let grant = queue.pop().expect("assigned grant was enqueued");
                queue.insert(0, grant);
            }
        }
        let stch_opt = self.dl_build_assigned_block(ts, false, SCH_HD_CAP, 0);

        // Warn about other queued signaling that can't be sent via stealing yet
        if stch_opt.is_none()
            && self.dltx_queues[ts.t as usize - 1]
                .iter()
                .any(|item| !matches!(item, DlSchedElem::Stealing { sacch: true, .. }))
        {
            tracing::warn!("dl_build_traffic_block: queued signaling on ts {} but no stealing item", ts.t);
        }

        let mut tch_buf = tch_buf;
        self.encrypt_dl_traffic(&mut tch_buf, ts, stch_opt.is_some());
        (tch_buf, stch_opt)
    }

    /// Encrypts downlink TCH/S of an encrypted channel in place, for transmission at `ts`
    /// (TS 100 392-7 table 6.4). A full slot is encrypted with KSS(0) onwards. When the first half
    /// slot is stolen, speech frame A is discarded (EN 300 392-2 clause 8.3.1.3.6) and frame B
    /// is encrypted with KSS(216) onwards; frame A is blanked so that it can't leak in clear.
    fn encrypt_dl_traffic(&self, tch_buf: &mut BitBuffer, ts: TdmaTime, first_half_stolen: bool) {
        let Some(slot) = self.mac_slot(ts.t).filter(|s| s.aie.is_some()) else {
            return;
        };
        let Some((eck, alg)) = self.aie.as_ref().and_then(|aie| aie.traffic_key_dl(&slot)) else {
            // Speech can't be protected: transmit silence rather than speech in clear
            tracing::debug!("encrypt_dl_traffic: no keys for encrypted ts {}, sending silence", ts.t);
            *tch_buf = BitBuffer::new(TCH_S_CAP);
            return;
        };

        tch_buf.seek(0);
        if first_half_stolen {
            tch_buf.write_zeroes(TCH_S_FRAME_BITS);
            aie::crypt::crypt_kss(tch_buf, TCH_S_FRAME_BITS, alg, &eck, ts, false, KSS_OFFSET_HALF_SLOT_2);
        } else {
            aie::crypt::crypt(tch_buf, TCH_S_CAP, alg, &eck, ts, false);
        }
        tch_buf.seek(0);
    }

    /// Return first queued grant.
    /// If none; return first in-progress fragmented message.
    /// If none; return first to-be-transmitted resource.
    /// If none, return None.
    pub fn dl_take_prioritized_sched_item(&mut self, ts: TdmaTime) -> Option<DlSchedElem> {
        if ts.f == 18 {
            // No resources on frame 18
            return None;
        }

        // Map 1-based ts to 0-based index, bail on 0 or out of range.
        let slot = ts.t as usize - 1;
        let q = self.dltx_queues.get_mut(slot).unwrap();

        // Return grants first
        if let Some(i) = q.iter().position(|e| matches!(e, DlSchedElem::Grant(_, _))) {
            return Some(q.remove(i));
        }

        // Return FragBufs next
        if let Some(i) = q.iter().position(|e| matches!(e, DlSchedElem::FragBuf(_))) {
            return Some(q.remove(i));
        }

        // Return Resources last
        if let Some(i) = q.iter().position(|e| matches!(e, DlSchedElem::Resource(_, _, _))) {
            return Some(q.remove(i));
        }

        None
    }

    pub fn tick_start(&mut self, ts: TdmaTime) {
        // Increment current time
        self.cur_dltime = self.cur_dltime.add_timeslots(1);
        assert!(
            ts == self.cur_dltime,
            "BsChannelScheduler tick_start: ts mismatch, expected {}, got {}",
            self.cur_dltime,
            ts
        );

        // Per-slot bookkeeping against the shared circuit state, before this tick's slot is
        // finalized.
        for slot in 1..=4u8 {
            let idx = slot as usize - 1;
            let mac_slot = self.mac_slot(slot);

            // Occupant change (circuit opened, closed or replaced): drop speech still queued
            // for the previous occupant.
            let owner = mac_slot.map(|s| s.call_id);
            if owner != self.slot_owner[idx] {
                tracing::debug!(
                    "BsChannelScheduler: circuit change on ts {} ({:?} -> {:?})",
                    slot,
                    self.slot_owner[idx],
                    owner
                );
                self.clear_tx_data(slot);
                self.dltx_queues[idx].retain(|item| {
                    if let DlSchedElem::Stealing { call_id, .. } = item {
                        if Some(*call_id) != owner {
                            tracing::warn!(
                                "Discarding stale assigned signalling for call_id={} on ts {} (owner={:?})",
                                call_id,
                                slot,
                                owner
                            );
                            return false;
                        }
                    }
                    true
                });
                self.slot_owner[idx] = owner;
            }

            // On leaving hangtime, drain stale signaling items that can only be consumed in
            // signaling mode. Keep Stealing items — they carry D-TX GRANTED/CEASED that still
            // need FACCH delivery.
            let hangtime = mac_slot.is_some_and(|s| s.in_hangtime);
            if self.was_hangtime[idx] != hangtime {
                tracing::info!(
                    "BsChannelScheduler: hangtime {} for ts {}",
                    if hangtime { "ENABLED" } else { "DISABLED" },
                    slot,
                );
                if !hangtime {
                    self.dl_drop_all_except_stolen(slot);
                }
            }
            self.was_hangtime[idx] = hangtime;
        }
    }

    /// Prepares a scheduled FUTURE timeslot for transfer to lmac and transmission
    /// Generates BBK block
    /// If the timeslot is not full, generates SYNC SB1/SB2 blocks.
    /// Increments cur_ts by one timeslot.
    /// Caller should check timestamp of returned DlTxElem to prevent desync
    pub fn finalize_ts_for_tick(&mut self) -> TmvUnitdataReqSlot {
        // We finalize a FUTURE slot: cur_ts plus some number of timeslots
        let ts = self.cur_dltime.add_timeslots(MACSCHED_TX_AHEAD as i32);
        self.precomps.mac_sync.time = ts;

        self.precomps.mac_sysinfo1.hyperframe_number = if self.precomps.mac_sysinfo1.hyperframe_number.is_some() {
            Some(ts.h)
        } else {
            None
        };
        self.precomps.mac_sysinfo2.hyperframe_number = if self.precomps.mac_sysinfo2.hyperframe_number.is_some() {
            Some(ts.h)
        } else {
            None
        };

        let circuit_active = ts.f != 18 && self.circuit_is_active(ts.t);

        // During hangtime we stop sending traffic frames and switch to signalling mode.
        // Keep traffic mode while FACCH/stealing is still queued for delivery.
        let hang_effective = if (2..=4).contains(&ts.t) {
            self.is_hangtime_effective(ts.t)
        } else {
            false
        };

        // Uplink and downlink of a circuit are allocated together, so they switch as one.
        let is_traffic = circuit_active && !hang_effective;

        // Build the block for this timeslot with anything scheduled (traffic or signalling)
        // For traffic timeslots, also check for FACCH/stealing (STCH half-slot)
        let ul_phy = if is_traffic { PhysicalChannel::Tp } else { PhysicalChannel::Cp };

        let mut elem = if is_traffic {
            let (tch_buf, stch_opt) = self.dl_build_traffic_block(ts);

            if let Some(stch_buf) = stch_opt {
                // FACCH/Stealing: 1st half = STCH signaling, 2nd half = TCH speech.
                // NDB uses NormalTrainSeq2 for independent half-slot demodulation (EN 300 392-2, clause 23.5).
                tracing::info!(
                    "finalize_ts_for_tick: FACCH stealing on ts {} (stch={} bits, tch={} bits)",
                    ts.t,
                    stch_buf.get_len(),
                    tch_buf.get_len()
                );
                TmvUnitdataReqSlot {
                    ts,
                    blk1: Some(TmvUnitdataReq {
                        logical_channel: LogicalChannel::Stch,
                        mac_block: stch_buf,
                        scrambling_code: self.scrambling_code,
                    }),
                    blk2: Some(TmvUnitdataReq {
                        logical_channel: LogicalChannel::TchS,
                        mac_block: tch_buf,
                        scrambling_code: self.scrambling_code,
                    }),
                    bbk: None,
                    ul_phy_chan: ul_phy,
                }
            } else {
                // Normal traffic: full-slot TCH
                TmvUnitdataReqSlot {
                    ts,
                    blk1: Some(TmvUnitdataReq {
                        logical_channel: LogicalChannel::TchS,
                        mac_block: tch_buf,
                        scrambling_code: self.scrambling_code,
                    }),
                    blk2: None,
                    bbk: None,
                    ul_phy_chan: ul_phy,
                }
            }
        } else {
            // Signalling mode (either no circuit, or hangtime on an allocated timeslot)
            // Integrate all grants and random access acks into resources (either existing or new)
            if ts.f != 18 || !self.circuit_is_active(ts.t) {
                self.dl_integrate_sched_elems_for_timeslot(ts);
            }

            // Fill our signalling block with scheduled items (if any)
            let buf = self.dl_build_block_from_signalling_schedule(ts);
            if let Some(buf) = buf {
                TmvUnitdataReqSlot {
                    ts,
                    blk1: Some(TmvUnitdataReq {
                        logical_channel: LogicalChannel::SchF,
                        mac_block: buf,
                        scrambling_code: self.scrambling_code,
                    }),
                    blk2: None,
                    bbk: None,
                    ul_phy_chan: ul_phy,
                }
            } else {
                // If this is an allocated traffic slot in hangtime, keep it alive with an idle SCH/F (Null PDU).
                // Otherwise, fall back to default SYNC/SYSINFO.
                if hang_effective && circuit_active {
                    TmvUnitdataReqSlot {
                        ts,
                        blk1: Some(TmvUnitdataReq {
                            logical_channel: LogicalChannel::SchF,
                            mac_block: self.generate_hangtime_idle_schf(),
                            scrambling_code: self.scrambling_code,
                        }),
                        blk2: None,
                        bbk: None,
                        ul_phy_chan: ul_phy,
                    }
                } else {
                    // Put default SYNC/SYSINFO frame
                    TmvUnitdataReqSlot {
                        ts,
                        blk1: None,
                        blk2: None,
                        bbk: None,
                        ul_phy_chan: ul_phy,
                    }
                }
            }
        };

        // SACCH fragmentation is legal across frame 18s, unlike STCH (23.4.2.1.5).
        // Retain mandatory BSCH/BNCH, and use the correct half-block KSS allocation.
        if ts.f == 18 && self.circuit_is_active(ts.t) {
            let half_slot = ts.is_mandatory_bsch() || ts.is_mandatory_bnch();
            let capacity = if half_slot { SCH_HD_CAP } else { SCH_F_CAP };
            let offset = if ts.is_mandatory_bsch() { KSS_OFFSET_HALF_SLOT_2 } else { 0 };
            if let Some(block) = self.dl_build_assigned_block(ts, true, capacity, offset) {
                let signalling = TmvUnitdataReq {
                    logical_channel: if half_slot { LogicalChannel::SchHd } else { LogicalChannel::SchF },
                    mac_block: block,
                    scrambling_code: self.scrambling_code,
                };
                if ts.is_mandatory_bsch() {
                    elem.blk1 = Some(self.generate_default_blks(ts));
                    elem.blk2 = Some(signalling);
                } else {
                    elem.blk1 = Some(signalling);
                }
            }
        }

        // Construct the BBK block to reflect UL/DL usage
        assert!(elem.bbk.is_none(), "BBK block already set");
        elem.bbk = Some(self.generate_bbk_block(ts));

        // tracing::trace!("finalize_ts_for_tick: have {}{}{}",
        //     if elem.bbk.is_some() { "bbk " } else { "" },
        //     if elem.blk1.is_some() { "blk1 " } else { "" },
        //     if elem.blk2.is_some() { "blk2 " } else { "" });

        // Populate blk1 if empty: BSCH on frame 18, SCH/HD on other frames
        if elem.blk1.is_none() {
            elem.blk1 = Some(self.generate_default_blks(ts));
        };

        // Check if second block may still be populated (blk1 is half-slot and blk2 is None)
        let blk1_lchan = elem.blk1.as_ref().unwrap().logical_channel;

        if blk1_lchan == LogicalChannel::Stch {
            // FACCH/Stealing: blk1 = STCH signaling, blk2 = TCH speech (already set above)
            assert!(elem.blk2.is_some(), "STCH blk1 must have blk2 (TCH half-slot)");
        } else if elem.blk2.is_none() && (blk1_lchan == LogicalChannel::Bsch || blk1_lchan == LogicalChannel::SchHd) {
            // Populate blk2 with SYSINFO if blk1 is half-slot (not STCH)
            // Check blk1 is indeed short (124 for half-slot or 60 for SYNC)
            assert!(elem.blk1.as_ref().unwrap().mac_block.get_len() <= 124);

            let mut buf = BitBuffer::new(124);

            // Write MAC-SYSINFO (alternating sysinfo1/sysinfo2), followed by MLE-SYSINFO
            if ts.t % 2 == 1 {
                self.precomps.mac_sysinfo1.to_bitbuf(&mut buf);
            } else {
                self.precomps.mac_sysinfo2.to_bitbuf(&mut buf);
            }
            self.precomps.mle_sysinfo.to_bitbuf(&mut buf);

            elem.blk2 = Some(TmvUnitdataReq {
                logical_channel: LogicalChannel::Bnch,
                mac_block: buf,
                scrambling_code: self.scrambling_code,
            })
        } else if elem.blk2.is_none() {
            // Full-slot block (TCH or SCH/F): just verify it fills both half slots
            assert!(
                elem.blk1.as_ref().unwrap().mac_block.get_len() >= 268,
                "blk1 should be full-slot but is too short"
            );
        }

        assert!(elem.bbk.is_some(), "BBK block is not set, this should not happen");
        assert!(elem.blk1.is_some(), "blk1 block is not set, this should not happen");

        // If signalling channels are here, and there is spare room, we need to close them with a Null pdu
        elem.blk1 = self.try_add_null_pdus(elem.blk1);
        elem.blk2 = self.try_add_null_pdus(elem.blk2);

        // Move all BitBuffer positions to the start of the window
        elem.bbk.as_mut().unwrap().mac_block.seek(0);
        elem.blk1.as_mut().unwrap().mac_block.seek(0);
        if let Some(blk2) = elem.blk2.as_mut() {
            blk2.mac_block.seek(0);
        }

        // tracing::warn!("start finalize");
        // self.dump_ul_schedule_full(true);

        // tracing::warn!("end finalize");
        // self.dump_ul_schedule_full(true);

        // We now have our bbk, blk1 and (optional) blk2
        elem
    }

    fn generate_bbk_block(&self, ts: TdmaTime) -> TmvUnitdataReq {
        // Uplink and downlink of a circuit are allocated together, so both carry the same marker.
        let traffic_usage = if ts.f == 18 { None } else { self.mac_slot(ts.t).map(|s| s.usage) };
        let (ul_traffic_usage, dl_traffic_usage) = (traffic_usage, traffic_usage);

        // Generate BBK block
        let mut aach_bb = BitBuffer::new(14);

        if ts.f != 18 {
            let aach = match ts.t {
                // MCCH (TS1)
                1 => {
                    // 23.3.1.1.2
                    // "During normal mode operation, it shall always be assumed that slot 1 on the
                    // downlink is for common control as part of the MCCH."
                    assert!(dl_traffic_usage.is_none(), "DL ts 1 can't be traffic");

                    // TODO FIXME: It *is* possible for UL TS1 to carry traffic.
                    //
                    // 23.3.4 Independent allocation of uplink and downlink
                    // "A BS may allocate uplink and downlink channels for different purposes. Some examples are listed below:"
                    // "[...] common control on downlink MCCH (slot 1); uplink slot 1 of main carrier allocated for a circuit mode call;"
                    //
                    // That said, it's not something that tetra-bluestation does right now, so this assert is still sensible.
                    assert!(ul_traffic_usage.is_none(), "UL TS 1 can't currently be traffic");

                    // Indicate any reserved slots in the uplink with base_frame_len=ReservedSubslot
                    AccessAssign::DownlinkCommonControlUplinkCommonOnly {
                        access_field_1: AccessField {
                            access_code: AccessCode::AccessCodeA,
                            base_frame_len: if self.ul_get_slot_owner(ts, PhyBlockNum::Block1).is_some() {
                                BaseFrameLength::ReservedSubslot
                            } else {
                                DEFAULT_ACCESS_FRAME_MARKER
                            },
                        },
                        access_field_2: AccessField {
                            access_code: AccessCode::AccessCodeA,
                            base_frame_len: if self.ul_get_slot_owner(ts, PhyBlockNum::Block2).is_some() {
                                BaseFrameLength::ReservedSubslot
                            } else {
                                DEFAULT_ACCESS_FRAME_MARKER
                            },
                        },
                    }
                }

                // Additional channels (TS2..TS4)
                2..=4 => {
                    if self.is_hangtime(ts.t) && (dl_traffic_usage.is_some() || ul_traffic_usage.is_some()) {
                        // Hangtime: immediately switch AACH to AssignedControl so radios
                        // detect the end of traffic in the same frame as D-TX CEASED.
                        // The timeslot may still be in traffic mode (for STCH delivery) but
                        // the AACH reflects the new channel state.
                        AccessAssign::DownlinkDefinedUplinkAssignedOnly {
                            downlink_usage_marker: AccessAssignDlUsage::AssignedControl,
                            access_field: AccessField {
                                access_code: AccessCode::AccessCodeA,
                                base_frame_len: DEFAULT_ACCESS_FRAME_MARKER,
                            },
                        }
                    } else {
                        // Normal operation: Traffic(usage) when a circuit is active, else Unallocated
                        AccessAssign::DownlinkDefinedUplinkDefined {
                            downlink_usage_marker: if let Some(usage) = dl_traffic_usage {
                                AccessAssignDlUsage::Traffic(usage)
                            } else {
                                AccessAssignDlUsage::Unallocated
                            },
                            uplink_usage_marker: if let Some(usage) = ul_traffic_usage {
                                AccessAssignUlUsage::Traffic(usage)
                            } else {
                                AccessAssignUlUsage::Unallocated
                            },
                        }
                    }
                }

                _ => panic!("finalize_ts_for_tick: invalid timeslot {}", ts.t),
            };

            aach.to_bitbuf(&mut aach_bb);
        } else {
            // Frame 18 is the Control Frame, which cannot contain traffic
            assert!(ul_traffic_usage.is_none() && dl_traffic_usage.is_none());

            let aach = AccessAssignFr18::UplinkCommonOnly {
                access_field_1: AccessField {
                    access_code: AccessCode::AccessCodeA,
                    base_frame_len: if self.ul_get_slot_owner(ts, PhyBlockNum::Block1).is_some() {
                        // Subslot is reserved in the uplink
                        BaseFrameLength::ReservedSubslot
                    } else if ts.is_mandatory_clch() {
                        // CLCH opportunity (which is always in SSN1, see EN 300 392 §9.5.1 Table 9.27)
                        BaseFrameLength::CLCHSubslot
                    } else {
                        DEFAULT_ACCESS_FRAME_MARKER
                    },
                },
                access_field_2: AccessField {
                    access_code: AccessCode::AccessCodeA,
                    base_frame_len: if self.ul_get_slot_owner(ts, PhyBlockNum::Block2).is_some() {
                        BaseFrameLength::ReservedSubslot
                    } else {
                        DEFAULT_ACCESS_FRAME_MARKER
                    },
                },
            };

            aach.to_bitbuf(&mut aach_bb);
        };

        TmvUnitdataReq {
            logical_channel: LogicalChannel::Aach,
            mac_block: aach_bb,
            scrambling_code: self.scrambling_code,
        }
    }

    fn generate_default_blks(&self, ts: TdmaTime) -> TmvUnitdataReq {
        match (ts.f, ts.t) {
            (1..=17, 1) => {
                // Two options: [Blk1: SCH/HD Null | Blk2: BNCH SYSINFO] or [Both: SCH/F Null]
                // Alternate every frame
                match ts.f % 2 {
                    0 => {
                        // Half-slot Null PDU on SCH/HD, SYSINFO gets added later as BNCH blk2
                        let mut buf1 = BitBuffer::new(SCH_HD_CAP);
                        let blk1 = MacResource::null_pdu();
                        blk1.to_bitbuf(&mut buf1).unwrap(); // Just a null pdu
                        TmvUnitdataReq {
                            logical_channel: LogicalChannel::SchHd,
                            mac_block: buf1,
                            scrambling_code: self.scrambling_code,
                        }
                    }
                    1 => {
                        // Full-slot Null PDU
                        let mut buf = BitBuffer::new(SCH_F_CAP);
                        let blk = MacResource::null_pdu();
                        blk.to_bitbuf(&mut buf).unwrap(); // Just a null pdu
                        TmvUnitdataReq {
                            logical_channel: LogicalChannel::SchF,
                            mac_block: buf,
                            scrambling_code: self.scrambling_code,
                        }
                    }
                    _ => panic!(), // never happens
                }
            }
            (1..=17, 2..=4) | (18, _) => {
                // SYNC + SYSINFO (added later)
                let mut buf = BitBuffer::new(60);
                self.precomps.mac_sync.to_bitbuf(&mut buf);
                self.precomps.mle_sync.to_bitbuf(&mut buf);
                TmvUnitdataReq {
                    logical_channel: LogicalChannel::Bsch,
                    mac_block: buf,
                    scrambling_code: scrambler::SCRAMB_INIT,
                }
            }
            _ => panic!(), // never happens
        }
    }

    pub fn dump_ul_schedule(&self, skip_empty: bool) {
        let ts = self.cur_dltime;
        tracing::info!("Dumping uplink schedule for {}:", ts);
        for dist in 0..MACSCHED_NUM_FRAMES - 1 {
            let ts = ts.add_timeslots(dist as i32 * 4);
            let index = self.ul_ts_to_sched_index(&ts);
            let elem = &self.ulsched[ts.t as usize - 1][index];
            if skip_empty && elem.ul1.is_none() && elem.ul2.is_none() {
                continue;
            }
            tracing::info!("  Schedule {}: {:?}", ts, elem);
        }
    }

    pub fn dump_ul_schedule_full(&self, skip_empty: bool) {
        tracing::info!("Dumping uplink schedule for {}:", self.cur_dltime);

        for dist in 0..MACSCHED_NUM_FRAMES - 1 {
            let ts = self.cur_dltime.add_timeslots(dist as i32 * 4);
            let index = self.ul_ts_to_sched_index(&ts);
            if skip_empty
                && self.ulsched[0][index].ul1.is_none()
                && self.ulsched[0][index].ul2.is_none()
                && self.ulsched[1][index].ul1.is_none()
                && self.ulsched[1][index].ul2.is_none()
                && self.ulsched[2][index].ul1.is_none()
                && self.ulsched[2][index].ul2.is_none()
                && self.ulsched[3][index].ul1.is_none()
                && self.ulsched[3][index].ul2.is_none()
            {
                continue;
            }
            tracing::info!(
                "  Schedule {}: ({} / {})  ({} / {})  ({} / {})  ({} / {})",
                ts,
                self.ulsched[0][index].ul1.map_or("-".to_string(), |v| v.to_string()),
                self.ulsched[0][index].ul2.map_or("-".to_string(), |v| v.to_string()),
                self.ulsched[1][index].ul1.map_or("-".to_string(), |v| v.to_string()),
                self.ulsched[1][index].ul2.map_or("-".to_string(), |v| v.to_string()),
                self.ulsched[2][index].ul1.map_or("-".to_string(), |v| v.to_string()),
                self.ulsched[2][index].ul2.map_or("-".to_string(), |v| v.to_string()),
                self.ulsched[3][index].ul1.map_or("-".to_string(), |v| v.to_string()),
                self.ulsched[3][index].ul2.map_or("-".to_string(), |v| v.to_string())
            );
        }
    }

    pub fn dump_dl_queue(&self) {
        tracing::info!("Dumping downlink queue:");
        for (index, elem) in self.dltx_queues.iter().enumerate() {
            for e in elem {
                tracing::trace!("  ts[{}] {:?}", index, e);
            }
        }
    }
}
