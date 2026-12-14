use tetra_config::bluestation_bs::{MacSlot, SharedConfig, StackState};
use tetra_core::{BitBuffer, SsiType, TdmaTime, TetraAddress};
use tetra_crypto::components::aie::{self, AieAlg};
use tetra_pdus::umac::fields::channel_allocation::ChanAllocElement;
use tetra_pdus::umac::pdus::mac_resource::MacResource;
use tetra_saps::PhyBlockNum;
use tetra_saps::tmv::enums::logical_chans::LogicalChannel;

/// Number of bits of speech in a TCH/S half slot: one of the two speech frames of a full slot.
pub const TCH_S_FRAME_BITS: usize = 137;

/// Key stream position at which the second half slot of a timeslot is encrypted
/// (TS 100 392-7 table 6.4): STCH+STCH and STCH+TCH/S use KSS(216) onwards for block 2.
pub const KSS_OFFSET_HALF_SLOT_2: usize = 216;

/// Key stream position at which an uplink block is encrypted (TS 100 392-7 table 6.4). Only a
/// stolen second half slot starts further on; SCH/HU uses the same allocation in either half slot.
pub fn ul_kss_offset(lchan: LogicalChannel, block_num: PhyBlockNum) -> usize {
    if lchan == LogicalChannel::Stch && block_num == PhyBlockNum::Block2 {
        KSS_OFFSET_HALF_SLOT_2
    } else {
        0
    }
}

/// Convenience struct maintaining global config and state, implementing all
/// UMAC-relevant crypto features. Keys are never cached, but retrieved from
/// the global state upon every use, as they may change at any time.
pub struct UmacAieHelper {
    config: SharedConfig,
    state: StackState,
}

impl UmacAieHelper {
    pub fn new(config: SharedConfig, state: StackState) -> Self {
        Self { config, state }
    }

    /// Returns (key, cck_id) of the current CCK. Only available in class 3.
    fn get_cck(&self) -> Option<([u8; 10], u16)> {
        self.state.with_crypto_state(|cs| cs.cck_current().map(|cck| (cck.key, cck.cck_id)))
    }

    /// Returns the ECK and algorithm for traffic to or from an individual subscriber, derived
    /// through TB5 from its DCK, or for traffic to a group, derived from the CCK and used with
    /// the algorithm configured for the group (TS 100 392-7 clauses 4.2.7 and 6.5.0).
    /// None if the PDU is to be sent or received in clear.
    pub fn get_eck(&self, addr: &TetraAddress) -> Option<([u8; 10], AieAlg)> {
        let (ck, alg) = match addr.ssi_type {
            SsiType::Issi | SsiType::Ssi => self.state.with_subscribers(|s| {
                let (dck, cipher) = s.get_subscriber(addr.ssi)?.aie_context()?;
                Some((dck.key, cipher))
            })?,
            SsiType::Gssi => {
                let alg = self
                    .state
                    .with_subscriber_provisioning(|p| p.group_encryption(addr.ssi))
                    .map(|e| e.alg)
                    .filter(|alg| aie::is_compiled(*alg))?;
                (self.get_cck()?.0, alg)
            }
            _ => return None,
        };
        Some((self.derive_eck(&ck), alg))
    }

    /// Derives the ECK from a cipher key with TB5 (TS 100 392-7 clause 4.2.7).
    fn derive_eck(&self, ck: &[u8; 10]) -> [u8; 10] {
        let config = self.config.config();
        aie::crypt::tb5(ck, config.cell.main_carrier, config.cell.colour_code, config.cell.location_area)
    }

    /// Returns the ECK and algorithm protecting the downlink traffic of the call on a timeslot,
    /// or None if the channel is in clear or keys are unavailable. Only group calls are encrypted,
    /// and group addressed traffic is protected with the CCK (TS 100 392-7 clause 6.5.0), used
    /// with the algorithm the call was set up with.
    pub fn traffic_key_dl(&self, slot: &MacSlot) -> Option<([u8; 10], AieAlg)> {
        let alg = slot.aie?;
        let (cck, _) = self.get_cck()?;
        Some((self.derive_eck(&cck), alg))
    }

    /// Returns the ECK and algorithm protecting the uplink traffic of the call on a timeslot, or
    /// None if the channel is in clear or keys are unavailable. All traffic from an MS is protected
    /// with its DCK (TS 100 392-7 clause 6.5.0), here the DCK of the MS holding the floor, used
    /// with the algorithm it negotiated.
    pub fn traffic_key_ul(&self, slot: &MacSlot) -> Option<([u8; 10], AieAlg)> {
        slot.aie?;
        self.get_eck(&TetraAddress {
            ssi: slot.talker?,
            ssi_type: SsiType::Issi,
        })
    }

    /// True if the call occupying the timeslot runs with air interface encryption.
    pub fn circuit_is_encrypted(&self, ts: u8) -> bool {
        (1..=4).contains(&ts) && self.state.with_circuits(|c| c.mac_slot(ts)).is_some_and(|s| s.aie.is_some())
    }

    pub fn resource_key_available(&self, addr: &TetraAddress) -> bool {
        self.get_cck().is_some() && self.get_eck(addr).is_some()
    }

    /// An assigned channel takes the encryption state of the PDU carrying its channel allocation
    /// (TS 100 392-7 clause 6.7.1.3). Such a PDU is thus encrypted if and only if the call on the
    /// allocated channel is.
    pub fn chan_alloc_is_encrypted(&self, chan_alloc: &ChanAllocElement) -> bool {
        (1..=4u8).any(|ts| chan_alloc.ts_assigned[ts as usize - 1] && self.circuit_is_encrypted(ts))
    }

    /// Writes the MAC-RESOURCE header followed by `sdu_bits` bits of `sdu` to `dest`.
    /// If `encrypt` is set and keys are available for the addressee, the PDU is encrypted: the
    /// encryption mode is set, the ESI is written instead of the SSI, and the channel allocation
    /// element (if any) and SDU are encrypted (TS 100 392-7 clause 6.7.1.2). `pdu.addr` retains the
    /// true SSI, so that subsequent fragments can retrieve the key. Returns true if encrypted.
    /// PDUs without SDU or channel allocation (e.g. random access acks, slot grants) have nothing to
    /// encrypt and are sent in clear. This also avoids a race with the MS installing new keys.
    pub fn write_mac_resource(
        &self,
        pdu: &mut MacResource,
        sdu: &mut BitBuffer,
        sdu_bits: usize,
        dest: &mut BitBuffer,
        t: TdmaTime,
        encrypt: bool,
    ) -> bool {
        self.write_mac_resource_at(pdu, sdu, sdu_bits, dest, t, encrypt, 0)
    }

    /// As `write_mac_resource`, using the KSS allocation of this logical half-block.
    pub fn write_mac_resource_at(
        &self,
        pdu: &mut MacResource,
        sdu: &mut BitBuffer,
        sdu_bits: usize,
        dest: &mut BitBuffer,
        t: TdmaTime,
        encrypt: bool,
        kss_offset: usize,
    ) -> bool {
        let chan_alloc_len = pdu.chan_alloc_element.as_ref().map_or(0, |ca| ca.compute_len());
        let keys = pdu.addr.filter(|_| encrypt && chan_alloc_len + sdu_bits > 0).and_then(|addr| {
            let (cck, cck_id) = self.get_cck()?;
            let (eck, alg) = self.get_eck(&addr)?;
            Some((aie::crypt::identity_encrypt(addr.ssi, &cck), cck_id, eck, alg))
        });

        let Some((esi, cck_id, eck, alg)) = keys else {
            pdu.encryption_mode = 0;
            if let Err(e) = pdu.to_bitbuf(dest) {
                tracing::error!("failed writing {:?}: {:?}", pdu, e);
            }
            dest.copy_bits(sdu, sdu_bits);
            return false;
        };

        // Write the header with the ESI in place of the SSI, then restore the true address
        let addr = pdu.addr;
        pdu.encryption_mode = 0b10 | (cck_id & 1) as u8;
        pdu.addr = Some(TetraAddress {
            ssi: esi,
            ssi_type: SsiType::Esi,
        });
        if let Err(e) = pdu.to_bitbuf(dest) {
            tracing::error!("failed writing {:?}: {:?}", pdu, e);
        }
        pdu.addr = addr;

        // Encrypt everything following the channel allocation flag
        dest.copy_bits(sdu, sdu_bits);
        dest.seek_rel(-((chan_alloc_len + sdu_bits) as isize));
        aie::crypt::crypt_kss(dest, chan_alloc_len + sdu_bits, alg, &eck, t, false, kss_offset);
        true
    }

    /// Resolves the ESI in `addr` to the ISSI and decrypts the remainder of `sdu`, using the key
    /// stream from KSS(`kss_offset`) onwards (see [`ul_kss_offset`]).
    /// Used for MAC-ACCESS and MAC-DATA. Returns None if the required keys are unavailable.
    pub fn decrypt_ul(&self, addr: &mut TetraAddress, sdu: &mut BitBuffer, t: TdmaTime, kss_offset: usize) -> Option<()> {
        // Only an SSI is sent as ESI; USSI and SMI are never encrypted this way (TS 100 392-7
        // clause 4.2.6). Without the true identity there is no key to decrypt with.
        if addr.ssi_type != SsiType::Esi {
            tracing::warn!("encrypted uplink PDU with {} address {}, discarding", addr.ssi_type, addr.ssi);
            return None;
        }
        let (cck, _) = self.get_cck()?;
        let issi = aie::crypt::identity_decrypt(addr.ssi, &cck);
        self.decrypt_ul_frag(issi, sdu, t, kss_offset)?;
        addr.ssi = issi;
        addr.ssi_type = SsiType::Issi;
        Some(())
    }

    /// Decrypts the remainder of `sdu` sent by a known ISSI, using the key stream from
    /// KSS(`kss_offset`) onwards. Leaves the buffer position unchanged.
    /// Used for MAC-FRAG, MAC-END, MAC-END-HU and MAC-U-SIGNAL. Returns None if the required keys
    /// are unavailable.
    pub fn decrypt_ul_frag(&self, issi: u32, sdu: &mut BitBuffer, t: TdmaTime, kss_offset: usize) -> Option<()> {
        let (eck, alg) = self.get_eck(&TetraAddress {
            ssi: issi,
            ssi_type: SsiType::Issi,
        })?;
        let len = sdu.get_len_remaining();
        aie::crypt::crypt_kss(sdu, len, alg, &eck, t, true, kss_offset);
        sdu.seek_rel(-(len as isize));
        Some(())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use tetra_config::bluestation_bs::from_toml_str;
    use tetra_core::SecurityClass;
    use tetra_crypto::components::aie::keys::{Cck, Dck};

    pub(crate) const ISSI: u32 = 1234;
    pub(crate) const CCK: [u8; 10] = [0x22; 10];
    const DCK: [u8; 10] = [0x33; 10];
    const T: TdmaTime = TdmaTime { h: 0, m: 1, f: 1, t: 1 };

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
"#;

    /// Helper for a class 3 cell with an odd CCK-id and ISSI registered with a DCK.
    /// Also returns the shared state, allowing tests to alter keys.
    pub(crate) fn class3_helper() -> (UmacAieHelper, StackState) {
        let config = SharedConfig::from_parts(from_toml_str(CONFIG).unwrap());
        let state = StackState::new();
        state.with_crypto_state(|cs| {
            cs.cck_set_current(Cck { cck_id: 1, key: CCK });
            cs.class_switch(SecurityClass::Class3).unwrap();
        });
        state.with_subscribers(|s| s.register(ISSI, Some(Dck { issi: ISSI, key: DCK }), Some(AieAlg::Tea2)));
        (UmacAieHelper::new(config, state.clone()), state)
    }

    pub(crate) fn issi_addr() -> TetraAddress {
        TetraAddress {
            ssi: ISSI,
            ssi_type: SsiType::Issi,
        }
    }

    pub(crate) const GSSI: u32 = 870000;
    pub(crate) const GROUP_ALG: AieAlg = AieAlg::Tea3;

    pub(crate) fn gssi_addr() -> TetraAddress {
        TetraAddress {
            ssi: GSSI,
            ssi_type: SsiType::Gssi,
        }
    }

    /// Configures GSSI as an encrypted group, an unencrypted group GSSI + 1, and GSSI + 3 with an
    /// algorithm that is not implemented.
    pub(crate) fn set_test_groups(state: &StackState) {
        use tetra_netcom::protocols::netcom::convert::ToWire;
        use tetra_netcom::protocols::netcom::subscriber_provisioning::{
            SubscriberProvisioning, SubscriberProvisioningChange, SubscriberProvisioningVersion, TgEncryption, TgProfile,
        };
        let mut p = SubscriberProvisioning::new(SubscriberProvisioningVersion {
            generation: 1,
            revision: 0,
        });
        for (gssi, alg) in [(GSSI, Some(GROUP_ALG)), (GSSI + 1, None), (GSSI + 3, Some(AieAlg::Tea4))] {
            let profile = TgProfile {
                gssi,
                label: String::new(),
                encryption: alg.map(|alg: AieAlg| TgEncryption {
                    alg: alg.to_wire(),
                    gck_n: None,
                }),
                etee: false,
                enabled: true,
            };
            p.apply(SubscriberProvisioningChange::PutTgProfile(profile)).unwrap();
        }
        state.with_subscriber_provisioning_mut(|s| s.replace(p));
    }

    /// Puts a group call to GSSI on a traffic timeslot, encrypted with `aie` if set.
    pub(crate) fn put_test_circuit(state: &StackState, ts: u8, aie: Option<AieAlg>) {
        use tetra_config::bluestation_bs::{CircuitState, CircuitStreamDest, CircuitStreamSrc, TetraCircuit};
        use tetra_saps::control::enums::communication_type::CommunicationType;
        let circuit = TetraCircuit {
            call_id: 1,
            state: CircuitState::new_tx(),
            setup_retrans: Default::default(),
            has_alerted: false,
            hangtime_at_release: false,
            dl1_source: CircuitStreamDest::Local(Some(ts)),
            ul1_source: CircuitStreamSrc::Local(Some(ts)),
            usage_id: 4,
            dl2_source: None,
            ul2_source: None,
            usage2_id: None,
            is_duplex: false,
            hook_on_off: false,
            comm_type: CommunicationType::P2mp,
            floor: Some(ISSI),
            caller: ISSI,
            callee: GSSI,
            is_local_origin: true,
            is_mobile_terminated: false,
            brew_origin_uuid: None,
            is_etee_encrypted: false,
            aie,
            t_start: TdmaTime::default(),
        };
        state.with_circuits(|c| c.put_circuit(circuit));
    }

    #[test]
    fn test_group_eck_from_cck() {
        tetra_crypto::require_aie!(Tea2);
        let (helper, state) = class3_helper();
        assert!(helper.get_eck(&gssi_addr()).is_none(), "No group store yet");
        set_test_groups(&state);

        let (eck, alg) = helper.get_eck(&gssi_addr()).unwrap();
        assert_eq!(alg, GROUP_ALG);
        let config = helper.config.config();
        let cell = &config.cell;
        assert_eq!(eck, aie::crypt::tb5(&CCK, cell.main_carrier, cell.colour_code, cell.location_area));
        let (dck_eck, _) = helper.get_eck(&issi_addr()).unwrap();
        assert_ne!(eck, dck_eck);

        let unencrypted = TetraAddress {
            ssi: GSSI + 1,
            ssi_type: SsiType::Gssi,
        };
        assert!(helper.get_eck(&unencrypted).is_none(), "Group without cipher is in clear");
        let unknown = TetraAddress {
            ssi: GSSI + 2,
            ssi_type: SsiType::Gssi,
        };
        assert!(helper.get_eck(&unknown).is_none(), "Unknown group is in clear");
        let unsupported = TetraAddress {
            ssi: GSSI + 3,
            ssi_type: SsiType::Gssi,
        };
        assert!(
            helper.get_eck(&unsupported).is_none(),
            "Group with unimplemented cipher is in clear"
        );

        state.with_crypto_state(|cs| cs.class_switch(SecurityClass::Class1).unwrap());
        assert!(helper.get_eck(&gssi_addr()).is_none(), "No CCK outside class 3");
    }

    #[test]
    fn test_group_resource_encrypted() {
        tetra_crypto::require_aie!(Tea2);
        let (helper, state) = class3_helper();
        set_test_groups(&state);
        let sdu_bits = "1100101011110000101011001110001101";
        let mut pdu = MacResource {
            addr: Some(gssi_addr()),
            ..Default::default()
        };
        pdu.update_len_and_fill_ind(sdu_bits.len());
        let mut dest = BitBuffer::new(268);
        let mut sdu = BitBuffer::from_bitstr(sdu_bits);
        assert!(helper.write_mac_resource(&mut pdu, &mut sdu, sdu_bits.len(), &mut dest, T, true));

        dest.seek(0);
        let parsed = MacResource::from_bitbuf(&mut dest).unwrap();
        assert_eq!(parsed.encryption_mode, 0b11);
        assert_eq!(parsed.addr.unwrap().ssi, aie::crypt::identity_encrypt(GSSI, &CCK), "GESI expected");
        let (eck, alg) = helper.get_eck(&gssi_addr()).unwrap();
        aie::crypt::crypt(&mut dest, sdu_bits.len(), alg, &eck, T, false);
        dest.seek_rel(-(sdu_bits.len() as isize));
        assert_eq!(
            dest.peek_bits(sdu_bits.len()),
            BitBuffer::from_bitstr(sdu_bits).peek_bits(sdu_bits.len())
        );
    }

    #[test]
    fn test_resource_not_encrypted_when_not_requested() {
        let (helper, _state) = class3_helper();
        let mut pdu = MacResource {
            addr: Some(issi_addr()),
            ..Default::default()
        };
        pdu.update_len_and_fill_ind(8);
        let mut dest = BitBuffer::new(268);
        assert!(!helper.write_mac_resource(&mut pdu, &mut BitBuffer::from_bitstr("10110011"), 8, &mut dest, T, false));

        dest.seek(0);
        let parsed = MacResource::from_bitbuf(&mut dest).unwrap();
        assert_eq!(parsed.encryption_mode, 0);
        assert_eq!(parsed.addr.unwrap().ssi, ISSI);
    }

    #[test]
    fn test_ul_kss_offset() {
        assert_eq!(ul_kss_offset(LogicalChannel::Stch, PhyBlockNum::Block1), 0);
        assert_eq!(ul_kss_offset(LogicalChannel::Stch, PhyBlockNum::Block2), 216);
        assert_eq!(
            ul_kss_offset(LogicalChannel::SchHu, PhyBlockNum::Block2),
            0,
            "SCH/HU uses KSS(0) in both halves"
        );
        assert_eq!(ul_kss_offset(LogicalChannel::SchF, PhyBlockNum::Both), 0);
    }

    #[test]
    fn test_traffic_keys() {
        let (helper, state) = class3_helper();
        put_test_circuit(&state, 2, None);
        let slot = |state: &StackState| state.with_circuits(|c| c.mac_slot(2)).unwrap();
        assert!(helper.traffic_key_dl(&slot(&state)).is_none(), "Clear call");
        assert!(helper.traffic_key_ul(&slot(&state)).is_none(), "Clear call");

        // Downlink is protected with the CCK and the algorithm of the call, uplink with the
        // talker's DCK and the algorithm it negotiated
        state.with_circuits(|c| c.update_circuit_with(1, |c| c.aie = Some(GROUP_ALG)));
        let (dl_eck, dl_alg) = helper.traffic_key_dl(&slot(&state)).unwrap();
        assert_eq!((dl_eck, dl_alg), (helper.derive_eck(&CCK), GROUP_ALG));
        assert_eq!(helper.traffic_key_ul(&slot(&state)), helper.get_eck(&issi_addr()));
        assert_eq!(helper.traffic_key_ul(&slot(&state)).unwrap().1, AieAlg::Tea2);

        // No talker, or a talker without keys, leaves the uplink undecipherable
        state.with_circuits(|c| c.update_circuit_with(1, |c| c.floor = None));
        assert!(helper.traffic_key_ul(&slot(&state)).is_none());
        state.with_circuits(|c| c.update_circuit_with(1, |c| c.floor = Some(ISSI + 1)));
        assert!(helper.traffic_key_ul(&slot(&state)).is_none());

        // Downlink requires the CCK, which is only in use in class 3
        state.with_crypto_state(|cs| cs.class_switch(SecurityClass::Class1).unwrap());
        assert!(helper.traffic_key_dl(&slot(&state)).is_none());
    }

    #[test]
    fn test_chan_alloc_follows_call_encryption() {
        let (helper, state) = class3_helper();
        let chan_alloc = test_chan_alloc();
        assert!(!helper.chan_alloc_is_encrypted(&chan_alloc), "No call on the channel");
        put_test_circuit(&state, 2, None);
        assert!(!helper.chan_alloc_is_encrypted(&chan_alloc), "Call in clear");
        state.with_circuits(|c| c.update_circuit_with(1, |c| c.aie = Some(GROUP_ALG)));
        assert!(helper.chan_alloc_is_encrypted(&chan_alloc), "Encrypted call");
        assert!(helper.circuit_is_encrypted(2));
        assert!(!helper.circuit_is_encrypted(3));
    }

    #[test]
    fn test_decrypt_ul() {
        tetra_crypto::require_aie!(Tea2);
        let (helper, _state) = class3_helper();
        let plain = "1100101011110000101011001110001101";
        let (eck, alg) = helper.get_eck(&issi_addr()).unwrap();

        // Encrypt as the MS would
        let mut sdu = BitBuffer::from_bitstr(plain);
        let len = sdu.get_len();
        aie::crypt::crypt(&mut sdu, len, alg, &eck, T, true);
        sdu.seek(0);
        assert_ne!(sdu.to_bitstr(), plain);
        let mut addr = TetraAddress {
            ssi: aie::crypt::identity_encrypt(ISSI, &CCK),
            ssi_type: SsiType::Esi,
        };

        helper.decrypt_ul(&mut addr, &mut sdu, T, 0).unwrap();
        assert_eq!(addr.ssi, ISSI);
        assert_eq!(addr.ssi_type, SsiType::Issi);
        assert_eq!(sdu.get_pos(), 0);
        assert_eq!(sdu.to_bitstr(), plain);
    }

    #[test]
    fn test_no_keys_outside_class3() {
        let (helper, state) = class3_helper();
        state.with_crypto_state(|cs| cs.class_switch(SecurityClass::Class1).unwrap());
        let mut addr = issi_addr();
        assert!(helper.decrypt_ul(&mut addr, &mut BitBuffer::from_bitstr("1010"), T, 0).is_none());
    }

    fn empty_resource() -> MacResource {
        MacResource {
            random_access_flag: true,
            length_ind: 6,
            addr: Some(issi_addr()),
            ..Default::default()
        }
    }

    #[test]
    fn test_empty_resource_sent_in_clear() {
        let (helper, _state) = class3_helper();
        let mut pdu = empty_resource();
        let mut dest = BitBuffer::new(268);
        helper.write_mac_resource(&mut pdu, &mut BitBuffer::new(0), 0, &mut dest, T, true);

        dest.seek(0);
        let parsed = MacResource::from_bitbuf(&mut dest).unwrap();
        assert_eq!(parsed.encryption_mode, 0);
        assert_eq!(parsed.addr.unwrap().ssi, ISSI);
    }

    /// Channel allocation of timeslot 2.
    pub(crate) fn test_chan_alloc() -> ChanAllocElement {
        use tetra_saps::lcmc::enums::{alloc_type::ChanAllocType, ul_dl_assignment::UlDlAssignment};
        ChanAllocElement {
            alloc_type: ChanAllocType::Replace,
            ts_assigned: [false, true, false, false],
            ul_dl_assigned: UlDlAssignment::Both,
            clch_permission: false,
            cell_change_flag: false,
            carrier_num: 0,
            ext: None,
            mon_pattern: 0,
            frame18_mon_pattern: Some(0),
        }
    }

    #[test]
    fn test_empty_resource_with_chan_alloc_encrypted() {
        tetra_crypto::require_aie!(Tea2);
        let (helper, _state) = class3_helper();
        let mut pdu = empty_resource();
        pdu.chan_alloc_element = Some(test_chan_alloc());
        pdu.length_ind = ((pdu.compute_header_len() + 7) / 8) as u8;
        let mut dest = BitBuffer::new(268);
        helper.write_mac_resource(&mut pdu, &mut BitBuffer::new(0), 0, &mut dest, T, true);

        // Header up to and including the channel allocation flag is clear
        dest.seek(0);
        let parsed = MacResource::from_bitbuf(&mut dest).unwrap();
        assert_eq!(parsed.encryption_mode, 0b11);
        assert_eq!(parsed.addr.unwrap().ssi, aie::crypt::identity_encrypt(ISSI, &CCK));
        assert!(parsed.chan_alloc_element.is_some());
        assert_eq!(pdu.addr.unwrap().ssi, ISSI, "Resource should retain the true ISSI");
    }
}
