use std::collections::HashMap;

use tetra_config::bluestation_bs::{CircuitState, CircuitStreamDest, CircuitStreamSrc, StackState, TetraCircuit, TimeslotOwner};
use tetra_core::{AieAlg, TdmaTime, TetraAddress};
use tetra_netcom::protocols::netcom::convert::ToWire;
use tetra_netcom::protocols::netcom::telemetry::{CallInfo, CallKind, CallPhase, TelemetryEvent, TelemetryEventType};
use tetra_pdus::cmce::CallId;
use tetra_pdus::cmce::pdus::d_setup::DSetup;
use tetra_saps::TxReporter;
use tetra_saps::control::enums::communication_type::CommunicationType;

use crate::netcom::telemetry::{TelemetrySink, unix_time_ms};

/// Absolute circuit lifetime safety net, beyond the 5-minute call timeout T5m. Live calls
/// are normally torn down much earlier by the hangtime and release logic.
const CIRCUIT_EXPIRY_TIMESLOTS: i32 = 6 * 60 * 18 * 4; // 6 minutes
/// Group call hangtime: 5 multiframes ≈ 5 s of free floor before the call is released.
const HANGTIME_TIMESLOTS: u32 = 5 * 18 * 4;
/// ETSI 14.6: T303 calling set-up timer 60 s. In timeslots (~14 ms each).
const SETUP_TIMEOUT_TIMESLOTS: u32 = 4235; // ~60 s
/// ETSI 14.6: call length timer T310. In timeslots (~14 ms each).
const ACTIVE_TIMEOUT_TIMESLOTS: u32 = 21176; // ~300 s
/// Uplink silence after which a talker counts as stuck or gone.
/// 3 multiframes ~ 3 s, above T.213 (1 s) to tolerate DTX and brief RF fading.
const UL_INACTIVITY_TIMESLOTS: u32 = 3 * 18 * 4;

/// Work the circuit manager wants CMCE to carry out on this tick.
pub enum CircuitMgrCmd {
    /// Send (or repeat) the cached D-SETUP of a group call. Call id, usage marker, timeslot.
    SendDSetup(CallId, u8, u8),
    /// Circuit exceeded its absolute lifetime.
    SendClose(CallId),
    /// Group call spent its hangtime without a new talker and should be released.
    HangtimeExpired(CallId),
    /// The D-RELEASE PDUs of a releasing circuit were transmitted; tear the circuit down.
    FinalizeRelease(CallId),
    /// Individual call passed its setup/no-answer or call-length timeout.
    IndividualTimeout(CallId),
    /// The talker went silent mid-transmission; cease its transmission.
    UlInactive(CallId),
}

/// The D-SETUP of a group call, kept so it can be repeated for late entry and turned into a
/// D-RELEASE at teardown. The transmission accounting that throttles re-sends lives on the
/// circuit itself (`SetupRetransmissions`).
pub struct CachedSetup {
    pub pdu: DSetup,
    pub dest_addr: TetraAddress,
}

/// Everything needed to open, change and close a circuit. The timeslots, call id and usage
/// markers are assigned by the manager.
pub struct CircuitRequest {
    pub caller: u32,
    pub callee: u32,
    pub comm_type: CommunicationType,
    /// State the circuit starts in. A group call is through-connected at once, an individual
    /// call waits for the called party to answer.
    pub state: CircuitState,
    /// Duplex was negotiated on air.
    pub is_duplex: bool,
    /// Allocate a second local traffic channel so both parties can transmit at once. Only for
    /// a local duplex call: an over-Brew duplex call has the backend on the far side.
    pub second_channel: bool,
    /// The far party is reached over Brew instead of on air.
    pub over_brew: bool,
    pub hook_on_off: bool,
    pub is_local_origin: bool,
    pub is_mobile_terminated: bool,
    pub origin_brew_uuid: Option<uuid::Uuid>,
    /// ISSI that starts out holding the floor, if any.
    pub floor: Option<u32>,
    /// Air interface encryption algorithm of the call, None for a call in clear.
    pub aie: Option<AieAlg>,
    /// The call is end-to-end encrypted, as signalled in its basic service information.
    pub etee: bool,
}

// Read/write interface for modifying circuits, only to be used by CMCE.
pub struct CircuitMgr {
    state: StackState,
    next_call_id: u16,
    next_usage_id: u8,
    dltime: TdmaTime,
    /// Cached D-SETUP PDUs for late-entry re-sends, keyed by call id.
    cached_setups: HashMap<CallId, CachedSetup>,
    /// Pending D-RELEASE receipts; their completion starts the channel-close guard.
    release_reporters: HashMap<CallId, Vec<TxReporter>>,
    /// Wall-clock start time of each circuit, in ms since the Unix epoch, for telemetry.
    started_unix_ms: HashMap<CallId, u64>,
    telemetry: Option<TelemetrySink>,
}

impl CircuitMgr {
    pub fn new(state: StackState, telemetry: Option<TelemetrySink>) -> Self {
        Self {
            state,
            next_call_id: 4,
            next_usage_id: 4,
            dltime: TdmaTime::default(),
            cached_setups: HashMap::new(),
            release_reporters: HashMap::new(),
            started_unix_ms: HashMap::new(),
            telemetry,
        }
    }

    fn call_info(&self, circuit: &TetraCircuit) -> CallInfo {
        let phase = match circuit.state {
            CircuitState::Alerting { .. } => CallPhase::Alerting {
                has_alerted: circuit.has_alerted,
            },
            CircuitState::Tx { .. } => CallPhase::Tx,
            CircuitState::TxCeased { .. } => CallPhase::Hangtime,
            CircuitState::Releasing { .. } => CallPhase::Releasing,
        };
        CallInfo {
            call_id: circuit.call_id,
            kind: if circuit.is_group_call() {
                CallKind::Group
            } else {
                CallKind::Individual
            },
            phase,
            caller: circuit.caller,
            callee: circuit.callee,
            floor: circuit.floor,
            local_origin: circuit.is_local_origin,
            mobile_terminated: circuit.is_mobile_terminated,
            duplex: circuit.is_duplex,
            hook_on_off: circuit.hook_on_off,
            dl_slots: circuit.dl_slots().into_iter().flatten().collect(),
            ul_slots: circuit.ul_slots().into_iter().flatten().collect(),
            aie: circuit.aie.to_wire(),
            e2ee: circuit.is_etee_encrypted,
            started_unix_ms: self.started_unix_ms.get(&circuit.call_id).copied().unwrap_or(0),
        }
    }

    /// State of every circuit, for a full call state snapshot.
    pub fn call_infos(&self) -> Vec<CallInfo> {
        let circuits: Vec<TetraCircuit> = self.state.with_circuits(|c| c.get_circuits().values().cloned().collect());
        let mut infos: Vec<CallInfo> = circuits.iter().map(|c| self.call_info(c)).collect();
        infos.sort_by_key(|i| i.call_id);
        infos
    }

    /// Telemetry sink, if any remote subscribes to call state events.
    fn call_telemetry(&self) -> Option<&TelemetrySink> {
        self.telemetry
            .as_ref()
            .filter(|sink| sink.event_has_subscribers(TelemetryEventType::CallState))
    }

    /// Current `CallInfo` of a call, only computed when someone subscribes to call state
    /// events. Take it before a change and pass it to `emit_call_updated` afterwards.
    fn observe_call(&self, call_id: CallId) -> Option<CallInfo> {
        self.call_telemetry()?;
        let circuit = self.state.with_circuits(|c| c.get_circuit_by_callid(call_id).cloned())?;
        Some(self.call_info(&circuit))
    }

    /// Emits `CallUpdated` if the call's `CallInfo` differs from `before`.
    fn emit_call_updated(&self, call_id: CallId, before: Option<CallInfo>) {
        let Some(before) = before else {
            return;
        };
        let Some(after) = self.observe_call(call_id) else {
            return;
        };
        if after != before
            && let Some(sink) = self.call_telemetry()
        {
            sink.send(TelemetryEvent::CallUpdated { call: after });
        }
    }

    /// Reserves a traffic timeslot from the cell-wide allocator, which Brew also draws from.
    fn take_timeslot(&self) -> Option<u8> {
        self.state.with_circuits(|c| c.allocator.allocate_any(TimeslotOwner::Cmce))
    }

    /// Returns a traffic timeslot to the cell-wide allocator.
    pub fn release_timeslot(&self, ts: u8) {
        self.state.with_circuits(|c| {
            if let Err(err) = c.allocator.release(TimeslotOwner::Cmce, ts) {
                tracing::warn!("CircuitMgr: failed to release timeslot ts={} err={:?}", ts, err);
            }
        })
    }

    /// Returns a clone of a circuit
    pub fn get_circuit_by_callid(&self, call_id: CallId) -> Option<TetraCircuit> {
        self.state.with_circuits(|x| x.get_circuit_by_callid(call_id).cloned())
    }

    /// Snapshot of a live circuit by call id. A circuit in `Releasing` is not live, so a call
    /// already being torn down can never be re-keyed, reused or answered.
    pub fn live_circuit(&self, call_id: CallId) -> Option<TetraCircuit> {
        self.state.with_circuits(|x| x.live_circuit(call_id).cloned())
    }

    /// Snapshot of the first live circuit matching the predicate.
    pub fn find_live_circuit<F>(&self, pred: F) -> Option<TetraCircuit>
    where
        F: Fn(&TetraCircuit) -> bool,
    {
        self.state.with_circuits(|x| x.find_live_circuit(pred).cloned())
    }

    /// True if any live circuit matches the predicate.
    pub fn any_live_circuit<F>(&self, pred: F) -> bool
    where
        F: Fn(&TetraCircuit) -> bool,
    {
        self.state.with_circuits(|x| x.any_live_circuit(pred))
    }

    /// Snapshot of a live individual (point-to-point) call.
    pub fn live_individual_circuit(&self, call_id: CallId) -> Option<TetraCircuit> {
        self.state.with_circuits(|x| x.live_individual_circuit(call_id).cloned())
    }

    /// Snapshot of a live group call.
    pub fn live_group_circuit(&self, call_id: CallId) -> Option<TetraCircuit> {
        self.state.with_circuits(|x| x.live_group_circuit(call_id).cloned())
    }

    /// Returns a clone of the first circuit matching the predicate.
    pub fn find_circuit<F>(&self, pred: F) -> Option<TetraCircuit>
    where
        F: Fn(&TetraCircuit) -> bool,
    {
        self.state.with_circuits(|x| x.find_circuit(pred).cloned())
    }

    /// True if any circuit matches the predicate.
    pub fn any_circuit<F>(&self, pred: F) -> bool
    where
        F: Fn(&TetraCircuit) -> bool,
    {
        self.state.with_circuits(|x| x.any_circuit(pred))
    }

    /// Returns clones of every circuit matching the predicate.
    pub fn find_circuits<F>(&self, pred: F) -> Vec<TetraCircuit>
    where
        F: Fn(&TetraCircuit) -> bool,
    {
        self.state
            .with_circuits(|x| x.get_circuits().values().filter(|c| pred(c)).cloned().collect())
    }

    /// Mutates a circuit in place. Returns false if the call id is unknown.
    pub fn update_circuit<F>(&self, call_id: CallId, f: F) -> bool
    where
        F: FnOnce(&mut TetraCircuit),
    {
        let before = self.observe_call(call_id);
        let updated = self.state.with_circuits(|c| c.update_circuit_with(call_id, f));
        if !updated {
            tracing::warn!("CircuitMgr: update for unknown call_id {}", call_id);
        }
        self.emit_call_updated(call_id, before);
        updated
    }

    /// Moves a circuit to a new state, which restarts its time-in-state counter.
    pub fn set_state(&self, call_id: CallId, state: CircuitState) {
        self.update_circuit(call_id, |c| {
            c.state = state;
        });
    }

    /// Starts the teardown of a circuit. The channel and the mode it was in (traffic or
    /// hangtime signalling) are kept until the D-RELEASE PDUs tracked by `reporters` are
    /// transmitted, since UMAC sends only one stolen half slot per frame on a timeslot.
    pub fn begin_release(&mut self, call_id: CallId, reporters: Vec<TxReporter>) {
        self.update_circuit(call_id, |c| {
            c.hangtime_at_release = c.in_hangtime();
            c.state = CircuitState::Releasing { age: 0 };
        });
        self.release_reporters.insert(call_id, reporters);
    }

    /// Sets the floor holder of a circuit. A grant restarts the uplink inactivity timer.
    pub fn set_floor(&self, call_id: CallId, floor: Option<u32>) {
        let before = self.observe_call(call_id);
        let updated = self.state.with_circuits(|c| c.set_circuit_floor(call_id, floor));
        if !updated {
            tracing::warn!("CircuitMgr: set_floor for unknown call_id {}", call_id);
        }
        self.emit_call_updated(call_id, before);
    }

    /// Records a D-SETUP handed to the MAC, so the retransmission schedule waits for its
    /// receipt before the next send.
    pub fn record_setup_send(&self, call_id: CallId, receipt: TxReporter) {
        self.state.with_circuits(|c| c.record_dsetup_send(call_id, receipt));
    }

    /// Caches the D-SETUP of a group call for late-entry re-sends and teardown.
    /// Can also be used to update pre-existing cached D-SETUP
    pub fn cache_setup(&mut self, call_id: CallId, pdu: DSetup, dest_addr: TetraAddress) {
        self.cached_setups.insert(call_id, CachedSetup { pdu, dest_addr });
    }

    pub fn get_setup(&self, call_id: CallId) -> Option<&CachedSetup> {
        self.cached_setups.get(&call_id)
    }

    pub fn get_setup_mut(&mut self, call_id: CallId) -> Option<&mut CachedSetup> {
        self.cached_setups.get_mut(&call_id)
    }

    pub fn take_setup(&mut self, call_id: CallId) -> Option<CachedSetup> {
        self.cached_setups.remove(&call_id)
    }

    fn get_next_call_id(&mut self) -> CallId {
        let call_id = self.next_call_id;
        self.next_call_id += 1;
        if self.next_call_id > 0x3FF {
            self.next_call_id = 1; // Wrap around, skip reserved zero value
        }
        call_id
    }

    /// Gets the next available usage ID. Checks that the usage ID is not already in use by another circuit.
    /// Wraps around at 63, skipping reserved values 0-3.
    pub fn get_next_usage_id(&mut self) -> u8 {
        let mut candidate = self.next_usage_id;
        let first_candidate = candidate;

        let current_usage_ids: Vec<u8> = self.state.with_circuits(|c| {
            let mut usage_ids = Vec::new();
            // for ts in 0..NUM_TIMESLOTS {
            for circuit in c.get_circuits().values() {
                usage_ids.push(circuit.usage_id);
            }
            usage_ids
        });

        loop {
            if !current_usage_ids.contains(&candidate) {
                self.next_usage_id = candidate + 1;
                if self.next_usage_id > 63 {
                    self.next_usage_id = 4;
                }
                return candidate;
            }

            // This usage id is still in use. Try next one.
            candidate += 1;
            if candidate > 63 {
                candidate = 4; // Wrap around, skip reserved values
            }

            // Check if exhausted. This should never happen.
            assert_ne!(candidate, first_candidate, "no free usage id");
        }
    }

    /// Opens a circuit and reserves its traffic timeslot(s). Returns the call id, or None when
    /// no timeslot is free, in which case nothing has been reserved.
    ///
    /// Stream routing follows the media path. A group call and a local simplex call share one
    /// slot. A local duplex call uses two, cross-routed so each party's uplink feeds the other
    /// party's downlink: the calling party sits on the first slot (ul1/dl2) and the called party
    /// on the second (dl1/ul2). An over-Brew call has one local slot with the backend attached
    /// to its downlink.
    pub fn allocate_circuit(&mut self, req: CircuitRequest) -> Option<CallId> {
        // First slot carries the local calling party (or the called MS on a terminated call).
        let ts1 = self.take_timeslot()?;
        let ts2 = if req.second_channel {
            match self.take_timeslot() {
                Some(ts) => Some(ts),
                None => {
                    // Roll back so a failed duplex setup leaks nothing.
                    self.release_timeslot(ts1);
                    return None;
                }
            }
        } else {
            None
        };

        let ul1_source = CircuitStreamSrc::Local(Some(ts1));
        let dl1_source = if req.over_brew {
            CircuitStreamDest::LocalAndRemote(Some(ts1), req.origin_brew_uuid)
        } else {
            CircuitStreamDest::Local(Some(ts2.unwrap_or(ts1)))
        };
        let (ul2_source, dl2_source) = match ts2 {
            Some(ts2) => (Some(CircuitStreamSrc::Local(Some(ts2))), Some(CircuitStreamDest::Local(Some(ts1)))),
            None => (None, None),
        };

        let call_id = self.get_next_call_id();
        let usage_id = self.get_next_usage_id();
        let usage2_id = if ts2.is_some() { Some(self.get_next_usage_id()) } else { None };

        let circuit = TetraCircuit {
            state: req.state,
            setup_retrans: Default::default(),
            has_alerted: false,
            hangtime_at_release: false,
            call_id,
            usage_id,
            usage2_id,
            ul1_source,
            dl1_source,
            ul2_source,
            dl2_source,
            is_duplex: req.is_duplex,
            hook_on_off: req.hook_on_off,
            comm_type: req.comm_type,
            floor: req.floor,
            caller: req.caller,
            callee: req.callee,
            is_local_origin: req.is_local_origin,
            is_mobile_terminated: req.is_mobile_terminated,
            brew_origin_uuid: req.origin_brew_uuid,
            is_etee_encrypted: req.etee,
            aie: req.aie,
            t_start: self.dltime,
        };

        // Sanity check on duplex local/remote relation between the two channels
        if circuit.has_second_channel() {
            assert!(
                circuit.ul1_source.is_local() == circuit.dl2_source.unwrap().has_local()
                    && circuit.ul2_source.unwrap().is_remote() == circuit.dl1_source.has_remote(),
                "duplex diagonal relations between source and dest for two channels do not hold"
            );
        };

        self.state.with_circuits(|c| c.put_circuit(circuit));
        self.started_unix_ms.insert(call_id, unix_time_ms());
        if let Some(call) = self.observe_call(call_id)
            && let Some(sink) = self.call_telemetry()
        {
            sink.send(TelemetryEvent::CallStarted { call });
        }
        Some(call_id)
    }

    /// Collapses a duplex call onto the calling party's slot, as ETSI 14.5.1.1.1 allows when the
    /// called MS cannot do duplex. Returns the freed second timeslot, which the caller still has
    /// to close towards UMAC. Returns None if there was no second channel.
    pub fn downgrade_duplex_to_simplex(&mut self, call_id: CallId) -> Option<u8> {
        let before = self.observe_call(call_id);
        let freed = self.state.with_circuits(|c| {
            let mut circuit = c.take_circuit(call_id).expect("call_id not found");
            if !circuit.has_second_channel() {
                c.put_circuit(circuit);
                return None;
            }
            let caller_ts = circuit.ul1_source.get_ts().expect("duplex circuit has a caller slot");
            let freed_ts = circuit.dl1_source.get_ts().expect("duplex circuit has a called slot");
            circuit.dl1_source = CircuitStreamDest::Local(Some(caller_ts));
            circuit.dl2_source = None;
            circuit.ul2_source = None;
            circuit.usage2_id = None;
            circuit.is_duplex = false;
            c.put_circuit(circuit);
            Some(freed_ts)
        });
        self.emit_call_updated(call_id, before);
        freed
    }

    /// Tears a circuit down: drops it from the global view, frees its traffic timeslot(s) and
    /// discards any cached D-SETUP. Returns the removed circuit, or None if the call id is
    /// unknown.
    pub fn destroy_circuit(&mut self, call_id: CallId) -> Option<TetraCircuit> {
        self.cached_setups.remove(&call_id);
        self.release_reporters.remove(&call_id);
        let started_unix_ms = self.started_unix_ms.remove(&call_id);
        let circuit = self.state.with_circuits(|cs| cs.take_circuit(call_id));
        let Some(circuit) = circuit else {
            tracing::warn!("CircuitMgr: destroy for unknown call_id {}", call_id);
            return None;
        };
        if let Some(sink) = self.call_telemetry() {
            let duration_ms = started_unix_ms.map_or(0, |t| unix_time_ms().saturating_sub(t));
            sink.send(TelemetryEvent::CallEnded { call_id, duration_ms });
        }
        if !circuit.is_releasing() {
            tracing::warn!(
                "circuit for call_id {} in wrong state for destruction: {:?}",
                call_id,
                circuit.state
            );
        }
        self.release_timeslot(circuit.dl_ts());
        if let Some(peer_ts) = circuit.peer_ts() {
            self.release_timeslot(peer_ts);
        }
        Some(circuit)
    }

    /// Per-tick housekeeping: advances the time-in-state counters, runs the call timers and
    /// schedules D-SETUP transmissions. The D-SETUP schedule and the lifetime safety net only
    /// act on the first timeslot of each frame, so they are counted in whole frames.
    pub fn tick_start(&mut self, dltime: TdmaTime) -> Option<Vec<CircuitMgrCmd>> {
        self.dltime = dltime;

        let mut tasks: Vec<CircuitMgrCmd> = Vec::new();

        self.state.with_circuits(|c| {
            // Advance every circuit's time-in-state counter.
            c.tick();

            // Group call hangtime expiry.
            for call_id in c.find_call_ids(|x| x.is_group_call() && x.is_tx_ceased() && x.state.get_age() > HANGTIME_TIMESLOTS) {
                tasks.push(CircuitMgrCmd::HangtimeExpired(call_id));
            }

            // Deferred teardown. A D-RELEASE is marked transmitted once its block is built for
            // the PHY, which no longer depends on the circuit, so the slot can close right away.
            // Every lower-layer drop path marks the receipt discarded, so none stays pending.
            for call_id in c.find_call_ids(|x| x.is_releasing()) {
                if self
                    .release_reporters
                    .get(&call_id)
                    .is_none_or(|r| r.iter().all(TxReporter::is_in_final_state))
                {
                    tasks.push(CircuitMgrCmd::FinalizeRelease(call_id));
                }
            }

            // Individual call setup/no-answer and call-length timeouts.
            for call_id in c.find_call_ids(|x| {
                if !x.is_individual_call() || x.is_releasing() {
                    return false;
                }
                let limit = if x.is_tx() {
                    ACTIVE_TIMEOUT_TIMESLOTS
                } else {
                    SETUP_TIMEOUT_TIMESLOTS
                };
                x.state.get_age() >= limit
            }) {
                tasks.push(CircuitMgrCmd::IndividualTimeout(call_id));
            }

            // Stuck-talker detection: local uplink voice expected but none arriving.
            for call_id in c.take_ul_inactive_calls(UL_INACTIVITY_TIMESLOTS) {
                tasks.push(CircuitMgrCmd::UlInactive(call_id));
            }
        });

        if dltime.t == 1 {
            // Safety net for circuits that outlived every call timer.
            let expired: Vec<CallId> = self.state.with_circuits(|c| {
                c.get_circuits()
                    .values()
                    .filter(|x| x.t_start.age(dltime) > CIRCUIT_EXPIRY_TIMESLOTS)
                    .map(|x| x.call_id)
                    .collect()
            });
            for call_id in &expired {
                tasks.push(CircuitMgrCmd::SendClose(*call_id));
            }

            // D-SETUP initial retransmissions and late-entry repeats for group calls.
            for (call_id, usage, ts) in self.state.with_circuits(|c| c.dsetup_sends_due(dltime)) {
                if expired.contains(&call_id) {
                    continue;
                }
                tracing::debug!("CircuitMgr: scheduling D-SETUP for call_id={}", call_id);
                tasks.push(CircuitMgrCmd::SendDSetup(call_id, usage, ts));
            }
        }

        if tasks.is_empty() { None } else { Some(tasks) }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering;

    use super::*;
    use crate::netcom::telemetry::{TelemetrySource, telemetry_channel};

    fn group_request() -> CircuitRequest {
        CircuitRequest {
            caller: 1001,
            callee: 9001,
            comm_type: CommunicationType::P2mp,
            state: CircuitState::new_tx(),
            is_duplex: false,
            second_channel: false,
            over_brew: false,
            hook_on_off: false,
            is_local_origin: true,
            is_mobile_terminated: false,
            origin_brew_uuid: None,
            floor: Some(1001),
            aie: None,
            etee: false,
        }
    }

    fn mgr_with_telemetry(subscribed: bool) -> (CircuitMgr, TelemetrySource) {
        let (sink, source) = telemetry_channel();
        if subscribed {
            let slot = source.registry().register();
            slot.store(TelemetryEventType::CallState.bit(), Ordering::Relaxed);
            source.registry().republish();
        }
        (CircuitMgr::new(StackState::new(), Some(sink)), source)
    }

    #[test]
    fn call_lifecycle_emits_call_state_events() {
        let (mut mgr, source) = mgr_with_telemetry(true);
        let call_id = mgr.allocate_circuit(group_request()).unwrap();
        let Some(TelemetryEvent::CallStarted { call }) = source.try_recv() else {
            panic!("expected CallStarted");
        };
        assert_eq!(call.call_id, call_id);
        assert_eq!(call.kind, CallKind::Group);
        assert_eq!(call.phase, CallPhase::Tx);
        assert_eq!(call.floor, Some(1001));
        assert_eq!(mgr.call_infos(), vec![call]);

        mgr.set_floor(call_id, None);
        mgr.set_state(call_id, CircuitState::TxCeased { age: 0 });
        let Some(TelemetryEvent::CallUpdated { call }) = source.try_recv() else {
            panic!("expected CallUpdated for floor");
        };
        assert_eq!(call.floor, None);
        let Some(TelemetryEvent::CallUpdated { call }) = source.try_recv() else {
            panic!("expected CallUpdated for state");
        };
        assert_eq!(call.phase, CallPhase::Hangtime);

        // Changes invisible in CallInfo are not reported.
        mgr.update_circuit(call_id, |c| c.ul1_source = CircuitStreamSrc::Remote(None));
        assert!(source.try_recv().is_none());

        mgr.begin_release(call_id, vec![]);
        assert!(matches!(
            source.try_recv(),
            Some(TelemetryEvent::CallUpdated { call }) if call.phase == CallPhase::Releasing
        ));
        mgr.destroy_circuit(call_id);
        assert!(matches!(source.try_recv(), Some(TelemetryEvent::CallEnded { call_id: id, .. }) if id == call_id));
        assert!(mgr.call_infos().is_empty());
    }

    #[test]
    fn no_call_events_without_subscribers() {
        let (mut mgr, source) = mgr_with_telemetry(false);
        let call_id = mgr.allocate_circuit(group_request()).unwrap();
        mgr.set_state(call_id, CircuitState::TxCeased { age: 0 });
        mgr.begin_release(call_id, vec![]);
        mgr.destroy_circuit(call_id);
        assert!(source.try_recv().is_none());
    }
}
