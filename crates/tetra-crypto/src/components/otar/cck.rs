//! Sealing of the common cipher key (CCK) for distribution to an MS (TS 100 392-7 clause
//! 4.2.3.3, figure 4.10).
//!
//! The SwMI seals the CCK under the DCK of the receiving MS with TA31. The CCK-id is an input,
//! so the CCK can only be recovered together with the correct CCK-id. The MS unseals it with
//! TA32, which also checks redundancy that TA31 added. A failed check sets the manipulation
//! flag (MF), and the recovered key is then discarded.

use crate::components::{
    aie::keys::{Cck, Dck},
    otar::keys::Scck,
};

/// Seals `cck` under `dck` with TA31. The resulting SCCK is carried in the "CCK information"
/// element of D-OTAR CCK PROVIDE or of the "Authentication downlink" element.
pub fn seal_cck(cck: &Cck, dck: &Dck) -> Scck {
    Scck {
        sealed: tetra_crypto_prims::taa1::ta31(&cck.key, cck.cck_id, &dck.key),
    }
}

/// Unseals an SCCK with TA32, the inverse of [`seal_cck`].
///
/// `cck_id` is the CCK-id that was received with the sealed key. Returns `None` if the
/// redundancy check fails (manipulation flag set). Either the SCCK was corrupted or
/// manipulated, or the CCK-id or DCK is wrong.
pub fn unseal_scck(scck: &Scck, cck_id: u16, dck: &Dck) -> Option<Cck> {
    match tetra_crypto_prims::taa1::ta32(&scck.sealed, cck_id, &dck.key) {
        Err(_) => None,
        Ok(cck_key) => Some(Cck { cck_id, key: cck_key }),
    }
}

// / The standard defines three ways to provision the CCK to the MS:
// / - Explicitly by the SwMI using the D-OTAR CCK PROVIDE PDU
// / - The D-OTAR NEWCELL PDU
// / - Or during the registration procedure using the MM type 3 element "Authentication downlink" contained in D-LOCATION UPDATE ACCEPT PDU.
// /
// / An MS may also request a CCK in one of three ways:
// / - Using the U-OTAR CCK DEMANDPDU
// / - Using the U-OTAR PREPARE PDU
// / - Requested during the registration procedure using the MM type 3 element "Authentication uplink" contained in U-LOCATION UPDATE DEMAND PDU.

// #[derive(Debug)]
// pub enum OtarCckBsState {

// }

// #[derive(Debug)]
// struct OtarCckBsFsm {

// }

// impl OtarCckBsFsm {
//     /// Initialize from a received U-OTAR CCK DEMAND. Also needs the correct CCK for the requested LA,
//     /// and the DCK associated with this MS.
//     pub fn init_from_u_otar_cck_demand_pdu(pdu: UOtarCckDemand, cck: &Cck, dck: &Dck) -> DOtarCckProvide {

//         let scck = tetra_crypto_prims::taa1::ta31(&cck.key, cck.cck_id, &dck.key);
//         let pdu = DOtarCckProvide {
//             cck_information: Some(CckInformation {
//                 cck_id: cck.cck_id,
//                 current_scck: Some(scck),
//                 cck_location_area_information: CckLocationAreaInformation {
//                     field_type: 0, // All LAs
//                     location_area_list: None,
//                     location_area_bitmask: None,
//                     location_area_selector: None,
//                     location_area_range: None,
//                 },
//                 future_scck: None
//             }),
//             proprietary: None
//         };
//         return pdu
//     }

// }

#[cfg(test)]
mod tests {
    use super::*;

    const CCK: Cck = Cck {
        cck_id: 0x1234,
        key: [0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xaa],
    };
    const DCK: Dck = Dck {
        issi: 1001,
        key: [0x5a; 10],
    };

    #[test]
    fn test_unseal_scck_recovers_sealed_cck() {
        let scck = seal_cck(&CCK, &DCK);
        let cck = unseal_scck(&scck, CCK.cck_id, &DCK).expect("redundancy check");
        assert_eq!(cck.cck_id, CCK.cck_id);
        assert_eq!(cck.key, CCK.key);
    }

    #[test]
    fn test_unseal_scck_rejects_wrong_inputs() {
        let scck = seal_cck(&CCK, &DCK);
        let other_dck = Dck {
            issi: 1001,
            key: [0xa5; 10],
        };
        assert!(unseal_scck(&scck, CCK.cck_id, &other_dck).is_none(), "wrong DCK");
        assert!(unseal_scck(&scck, CCK.cck_id ^ 1, &DCK).is_none(), "wrong CCK-id");

        let mut corrupted = Scck { sealed: scck.sealed };
        corrupted.sealed[7] ^= 0x01;
        assert!(unseal_scck(&corrupted, CCK.cck_id, &DCK).is_none(), "corrupted SCCK");
    }
}
