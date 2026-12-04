//! Admission of uplink layer 3 PDUs, applied by the BS MLE before routing a PDU to MM, CMCE or
//! SNDCP. This is the single gate between the air interface and the layer 3 entities.
//!
//! An MS may only register, authenticate and detach before it is registered on the cell. Every
//! other PDU needs a registration, whether or not the authentication centre required the MS to
//! authenticate. An MS with an air interface encryption context encrypts all its signalling with
//! its DCK (TS 100 392-7 clause 6.5.0), except for registration, which may fall back to clear
//! (TS 100 392-7 annex D.4.3), and signalling related to a clear call, which it sends in clear on
//! the assigned channel of that call (TS 100 392-7 clause 6.7.1.3). The SwMI need not answer PDUs
//! whose encryption state differs from the negotiated one (TS 100 392-7 clause 6.7.1.4).
//!
//! All matches below are exhaustive, so a new PDU type or address type must be classified here
//! before the stack compiles.

use core::fmt;

use tetra_core::{BitBuffer, SsiType};
use tetra_pdus::cmce::enums::cmce_pdu_type_ul::CmcePduTypeUl;
use tetra_pdus::mle::enums::mle_protocol_discriminator::MleProtocolDiscriminator;
use tetra_pdus::mm::enums::mm_pdu_type_ul::MmPduTypeUl;

/// Uplink PDU as far as admission needs to know it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UlPdu {
    Mm(MmPduTypeUl),
    Cmce(CmcePduTypeUl),
    Sndcp,
    Mle,
    TetraManagementEntity,
}

impl UlPdu {
    /// Identify the PDU from its protocol discriminator and the PDU type at the start of `sdu`,
    /// which is positioned just after the discriminator. None if the PDU type is invalid.
    pub fn peek(discriminator: MleProtocolDiscriminator, sdu: &BitBuffer) -> Option<Self> {
        match discriminator {
            MleProtocolDiscriminator::Mm => MmPduTypeUl::try_from(sdu.peek_bits(4)?).ok().map(UlPdu::Mm),
            MleProtocolDiscriminator::Cmce => CmcePduTypeUl::try_from(sdu.peek_bits(5)?).ok().map(UlPdu::Cmce),
            MleProtocolDiscriminator::Sndcp => Some(UlPdu::Sndcp),
            MleProtocolDiscriminator::Mle => Some(UlPdu::Mle),
            MleProtocolDiscriminator::TetraManagementEntity => Some(UlPdu::TetraManagementEntity),
        }
    }
}

/// What the cell knows about the sender of a PDU.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SenderState {
    Unregistered,
    /// Registered, operating in clear.
    Registered,
    /// Registered with an air interface encryption context.
    RegisteredAie,
}

/// How a PDU arrived.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Arrival {
    /// Received with air interface encryption.
    pub encrypted: bool,
    /// Received on the assigned channel of a clear call in which the sender takes part.
    pub on_clear_call: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Deny {
    /// The sender is not registered on the cell.
    Unregistered,
    /// Clear PDU from an MS that negotiated air interface encryption.
    ClearFromEncryptingMs,
    /// Encrypted PDU from an MS that operates in clear.
    EncryptedFromClearMs,
    /// The PDU type may not be sent with this address type.
    AddressType,
    /// The PDU type is not supported by this BS.
    Unsupported,
}

impl fmt::Display for Deny {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Deny::Unregistered => "sender is not registered",
            Deny::ClearFromEncryptingMs => "sent in clear by an MS that negotiated air interface encryption",
            Deny::EncryptedFromClearMs => "sent encrypted by an MS without air interface encryption context",
            Deny::AddressType => "not allowed with this address type",
            Deny::Unsupported => "PDU type not supported",
        })
    }
}

enum Policy {
    /// Registration and authentication: from any sender, clear or encrypted.
    Registration,
    /// From any sender, encrypted if the sender has an encryption context.
    AnySender,
    /// From registered senders, encrypted if the sender has an encryption context.
    Registered,
    /// As `Registered`, but also in clear on the channel of a clear call the sender takes part in,
    /// as signalling related to that call.
    CallSignalling,
    Unsupported,
}

fn policy(pdu: UlPdu) -> Policy {
    match pdu {
        UlPdu::Mm(pdu_type) => match pdu_type {
            MmPduTypeUl::ULocationUpdateDemand | MmPduTypeUl::UAuthentication => Policy::Registration,
            // Also ends a registration in progress
            MmPduTypeUl::UItsiDetach => Policy::AnySender,
            MmPduTypeUl::UMmStatus
            | MmPduTypeUl::UCkChangeResult
            | MmPduTypeUl::UOtar
            | MmPduTypeUl::UInformationProvide
            | MmPduTypeUl::UAttachDetachGroupIdentity
            | MmPduTypeUl::UAttachDetachGroupIdentityAcknowledgement
            | MmPduTypeUl::UDisableStatus
            | MmPduTypeUl::MmPduFunctionNotSupported => Policy::Registered,
            // Only used in migration, which is not supported
            MmPduTypeUl::UTeiProvide => Policy::Unsupported,
        },
        UlPdu::Cmce(pdu_type) => match pdu_type {
            // Sent by a party of a call that has its channel assigned
            CmcePduTypeUl::UTxDemand
            | CmcePduTypeUl::UTxCeased
            | CmcePduTypeUl::UDisconnect
            | CmcePduTypeUl::URelease
            | CmcePduTypeUl::UInfo => Policy::CallSignalling,
            // Set-up and restoration precede the channel assignment of the call they concern. The
            // called party answers on the control channel, as there is no early assignment.
            CmcePduTypeUl::USetup
            | CmcePduTypeUl::UAlert
            | CmcePduTypeUl::UConnect
            | CmcePduTypeUl::UCallRestore
            | CmcePduTypeUl::UStatus
            | CmcePduTypeUl::USdsData
            | CmcePduTypeUl::UFacility
            | CmcePduTypeUl::CmceFunctionNotSupported => Policy::Registered,
        },
        UlPdu::Sndcp => Policy::Registered,
        UlPdu::Mle | UlPdu::TetraManagementEntity => Policy::Unsupported,
    }
}

/// Decide whether a PDU from an MS may be passed to the layer 3 entities.
pub fn admit(ssi_type: SsiType, sender: SenderState, arrival: Arrival, pdu: UlPdu) -> Result<(), Deny> {
    match ssi_type {
        SsiType::Issi => {}
        // A migrating MS registers with its USSI; MM rejects migration
        SsiType::Ussi if pdu == UlPdu::Mm(MmPduTypeUl::ULocationUpdateDemand) => {}
        SsiType::Ussi | SsiType::Unknown | SsiType::Ssi | SsiType::Gssi | SsiType::Smi | SsiType::Esi | SsiType::EventLabel => {
            return Err(Deny::AddressType);
        }
    }

    let encryption_matches = |clear_call_signalling: bool| match (sender, arrival.encrypted) {
        (SenderState::RegisteredAie, true) | (SenderState::Unregistered | SenderState::Registered, false) => Ok(()),
        (SenderState::RegisteredAie, false) if clear_call_signalling && arrival.on_clear_call => Ok(()),
        (SenderState::RegisteredAie, false) => Err(Deny::ClearFromEncryptingMs),
        (SenderState::Unregistered | SenderState::Registered, true) => Err(Deny::EncryptedFromClearMs),
    };
    let registered = || {
        if sender == SenderState::Unregistered {
            Err(Deny::Unregistered)
        } else {
            Ok(())
        }
    };

    match policy(pdu) {
        Policy::Registration => Ok(()),
        Policy::AnySender => encryption_matches(false),
        Policy::Registered => registered().and_then(|_| encryption_matches(false)),
        Policy::CallSignalling => registered().and_then(|_| encryption_matches(true)),
        Policy::Unsupported => Err(Deny::Unsupported),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MM_UL: [MmPduTypeUl; 12] = [
        MmPduTypeUl::UAuthentication,
        MmPduTypeUl::UItsiDetach,
        MmPduTypeUl::ULocationUpdateDemand,
        MmPduTypeUl::UMmStatus,
        MmPduTypeUl::UCkChangeResult,
        MmPduTypeUl::UOtar,
        MmPduTypeUl::UInformationProvide,
        MmPduTypeUl::UAttachDetachGroupIdentity,
        MmPduTypeUl::UAttachDetachGroupIdentityAcknowledgement,
        MmPduTypeUl::UTeiProvide,
        MmPduTypeUl::UDisableStatus,
        MmPduTypeUl::MmPduFunctionNotSupported,
    ];
    const CMCE_UL: [CmcePduTypeUl; 13] = [
        CmcePduTypeUl::UAlert,
        CmcePduTypeUl::UConnect,
        CmcePduTypeUl::UDisconnect,
        CmcePduTypeUl::UInfo,
        CmcePduTypeUl::URelease,
        CmcePduTypeUl::USetup,
        CmcePduTypeUl::UStatus,
        CmcePduTypeUl::UTxCeased,
        CmcePduTypeUl::UTxDemand,
        CmcePduTypeUl::UCallRestore,
        CmcePduTypeUl::USdsData,
        CmcePduTypeUl::UFacility,
        CmcePduTypeUl::CmceFunctionNotSupported,
    ];
    const CLEAR: Arrival = Arrival {
        encrypted: false,
        on_clear_call: false,
    };
    const ENCRYPTED: Arrival = Arrival {
        encrypted: true,
        on_clear_call: false,
    };
    const CLEAR_ON_CLEAR_CALL: Arrival = Arrival {
        encrypted: false,
        on_clear_call: true,
    };

    fn all_pdus() -> Vec<UlPdu> {
        let mut pdus: Vec<UlPdu> = MM_UL.iter().map(|t| UlPdu::Mm(*t)).collect();
        pdus.extend(CMCE_UL.iter().map(|t| UlPdu::Cmce(*t)));
        pdus.extend([UlPdu::Sndcp, UlPdu::Mle, UlPdu::TetraManagementEntity]);
        pdus
    }

    fn admitted(sender: SenderState, arrival: Arrival) -> Vec<UlPdu> {
        all_pdus()
            .into_iter()
            .filter(|pdu| admit(SsiType::Issi, sender, arrival, *pdu).is_ok())
            .collect()
    }

    const REGISTRATION: [UlPdu; 3] = [
        UlPdu::Mm(MmPduTypeUl::UAuthentication),
        UlPdu::Mm(MmPduTypeUl::UItsiDetach),
        UlPdu::Mm(MmPduTypeUl::ULocationUpdateDemand),
    ];
    const UNSUPPORTED: [UlPdu; 3] = [UlPdu::Mm(MmPduTypeUl::UTeiProvide), UlPdu::Mle, UlPdu::TetraManagementEntity];

    #[test]
    fn test_unregistered_sender_may_only_register() {
        assert_eq!(admitted(SenderState::Unregistered, CLEAR), REGISTRATION);
        assert_eq!(
            admit(SsiType::Issi, SenderState::Unregistered, CLEAR, UlPdu::Cmce(CmcePduTypeUl::USetup)),
            Err(Deny::Unregistered)
        );
    }

    #[test]
    fn test_registered_clear_ms_sends_in_clear() {
        let supported: Vec<UlPdu> = all_pdus().into_iter().filter(|pdu| !UNSUPPORTED.contains(pdu)).collect();
        assert_eq!(admitted(SenderState::Registered, CLEAR), supported);
        assert_eq!(
            admitted(SenderState::Registered, ENCRYPTED),
            [
                UlPdu::Mm(MmPduTypeUl::UAuthentication),
                UlPdu::Mm(MmPduTypeUl::ULocationUpdateDemand)
            ]
        );
        assert_eq!(
            admit(
                SsiType::Issi,
                SenderState::Registered,
                ENCRYPTED,
                UlPdu::Cmce(CmcePduTypeUl::USdsData)
            ),
            Err(Deny::EncryptedFromClearMs)
        );
    }

    #[test]
    fn test_encrypting_ms_sends_encrypted() {
        let supported: Vec<UlPdu> = all_pdus().into_iter().filter(|pdu| !UNSUPPORTED.contains(pdu)).collect();
        assert_eq!(admitted(SenderState::RegisteredAie, ENCRYPTED), supported);

        // Registration may fall back to clear
        assert_eq!(
            admitted(SenderState::RegisteredAie, CLEAR),
            [
                UlPdu::Mm(MmPduTypeUl::UAuthentication),
                UlPdu::Mm(MmPduTypeUl::ULocationUpdateDemand)
            ]
        );
        assert_eq!(
            admit(
                SsiType::Issi,
                SenderState::RegisteredAie,
                CLEAR,
                UlPdu::Cmce(CmcePduTypeUl::UTxDemand)
            ),
            Err(Deny::ClearFromEncryptingMs)
        );

        // Signalling related to a clear call is sent in clear on its channel, nothing else is
        let mut call_signalling = vec![
            UlPdu::Mm(MmPduTypeUl::UAuthentication),
            UlPdu::Mm(MmPduTypeUl::ULocationUpdateDemand),
        ];
        call_signalling.extend(
            [
                CmcePduTypeUl::UDisconnect,
                CmcePduTypeUl::UInfo,
                CmcePduTypeUl::URelease,
                CmcePduTypeUl::UTxCeased,
                CmcePduTypeUl::UTxDemand,
            ]
            .map(UlPdu::Cmce),
        );
        assert_eq!(admitted(SenderState::RegisteredAie, CLEAR_ON_CLEAR_CALL), call_signalling);
    }

    #[test]
    fn test_unsupported_pdus_are_denied() {
        for pdu in UNSUPPORTED {
            assert_eq!(admit(SsiType::Issi, SenderState::Registered, CLEAR, pdu), Err(Deny::Unsupported));
        }
    }

    #[test]
    fn test_other_address_types() {
        let demand = UlPdu::Mm(MmPduTypeUl::ULocationUpdateDemand);
        assert_eq!(admit(SsiType::Ussi, SenderState::Unregistered, CLEAR, demand), Ok(()));
        for pdu in all_pdus().into_iter().filter(|pdu| *pdu != demand) {
            assert_eq!(admit(SsiType::Ussi, SenderState::Unregistered, CLEAR, pdu), Err(Deny::AddressType));
        }
        for ssi_type in [
            SsiType::Unknown,
            SsiType::Ssi,
            SsiType::Gssi,
            SsiType::Smi,
            SsiType::Esi,
            SsiType::EventLabel,
        ] {
            for pdu in all_pdus() {
                assert_eq!(admit(ssi_type, SenderState::Registered, CLEAR, pdu), Err(Deny::AddressType));
            }
        }
    }

    #[test]
    fn test_peek() {
        // U-SETUP (7) and U-ITSI DETACH (1), positioned after the protocol discriminator
        let cmce = BitBuffer::from_bitstr("00111");
        assert_eq!(
            UlPdu::peek(MleProtocolDiscriminator::Cmce, &cmce),
            Some(UlPdu::Cmce(CmcePduTypeUl::USetup))
        );
        let mm = BitBuffer::from_bitstr("0001");
        assert_eq!(
            UlPdu::peek(MleProtocolDiscriminator::Mm, &mm),
            Some(UlPdu::Mm(MmPduTypeUl::UItsiDetach))
        );
        // Truncated, and the unassigned MM PDU type 10
        assert_eq!(UlPdu::peek(MleProtocolDiscriminator::Mm, &BitBuffer::from_bitstr("00")), None);
        assert_eq!(UlPdu::peek(MleProtocolDiscriminator::Mm, &BitBuffer::from_bitstr("1010")), None);
    }
}
