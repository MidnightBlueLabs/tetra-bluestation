//! Authentication computations of the TAA1 set (TS 100 392-7 clauses 4.1 and 4.2.1).
//!
//! The functions follow the chain of figure B.1. Each party computes the same values, the MS
//! from its key K, the SwMI from the session keys provided by the authentication centre:
//!
//! | Function | Algorithm | Inputs | Outputs |
//! | --- | --- | --- | --- |
//! | [`derive_session_keys`] | TA11, TA21 | K, RS | KS, KS' |
//! | [`compute_res1`] | TA12 | KS, RAND1 | (X)RES1, DCK1 |
//! | [`compute_res2`] | TA22 | KS', RAND2 | (X)RES2, DCK2 |
//! | [`combine_dck`] | TB4 | DCK1, DCK2 | DCK |
//!
//! The challenged party sends RES, and the challenger compares it with its own result XRES.
//! For a one-way authentication, pass zero for the missing DCK part to [`combine_dck`]
//! (clause 4.2.1.2).

use tetra_pdus::mm::{
    fields::{
        authentication_downlink::AuthenticationDownlink, cck_information::CckInformation,
        cck_location_area_information::CckLocationAreaInformation, ck_provision_information::CkProvisionInformation,
    },
    pdus::u_location_update_demand::ULocationUpdateDemand,
};

use crate::components::{
    aie::keys::{Cck, Dck},
    auth::keys::{Ks, Ksp},
    otar::cck::seal_cck,
};

/// Derive the session keys KS (TA11) and KS' (TA21) from K and RS.
pub fn derive_session_keys(k: &[u8; 16], rs: &[u8; 10]) -> (Ks, Ksp) {
    let ks = Ks {
        key: tetra_crypto_prims::taa1::ta11(k, rs),
    };
    let ksp = Ksp {
        key: tetra_crypto_prims::taa1::ta21(k, rs),
    };
    (ks, ksp)
}

/// Expected RES1 and the resulting DCK1 for a challenge RAND1 (TA12).
pub fn compute_res1(ks: &Ks, rand1: &[u8; 10]) -> (u32, [u8; 10]) {
    tetra_crypto_prims::taa1::ta12(&ks.key, rand1)
}

/// RES2 answering the MS's challenge RAND2, and the resulting DCK2 (TA22).
pub fn compute_res2(ksp: &Ksp, rand2: &[u8; 10]) -> (u32, [u8; 10]) {
    tetra_crypto_prims::taa1::ta22(&ksp.key, rand2)
}

/// DCK after mutual authentication (TB4).
///
/// For a one-way authentication, the missing part is zero: DCK2 = 0 when only the MS was
/// authenticated, DCK1 = 0 when only the infrastructure was (TS 100 392-7 clause 4.2.1.2).
pub fn combine_dck(dck1: &[u8; 10], dck2: &[u8; 10]) -> [u8; 10] {
    tetra_crypto_prims::taa1::tb4(dck1, dck2)
}

/// Builds the "Authentication downlink" element for the D-LOCATION UPDATE ACCEPT that answers
/// a class 3 registration.
///
/// Returns `None` if the U-LOCATION UPDATE DEMAND has no "Authentication uplink" element.
/// Otherwise the element always reports a successful authentication (R1 = TRUE) and requests
/// no TEI. If the MS set the CK request flag, it also carries the current CCK, sealed under the
/// MS's DCK with TA31 ([`seal_cck`]) and valid in all location areas. The caller must only call
/// this once the MS has been authenticated.
pub fn class3_build_authentication_downlink(demand: &ULocationUpdateDemand, cck: &Cck, dck: &Dck) -> Option<AuthenticationDownlink> {
    if let Some(au) = &demand.authentication_uplink {
        // Set base fields
        let mut ad_field = AuthenticationDownlink {
            result1: true, // Guaranteed authorized
            tei_request_flag: false,
            ck_provision_information: None, // Possibly added later
        };

        if au.ck_request_flag {
            // We need to send this MS the network key. This can be sent in an AuthenticationDownlink or SecurityDownlink element
            // For simplicity, we stick with AuthenticationDownlink here since we send it anyway
            let current_scck = seal_cck(cck, dck);
            let ck_provision_information = CkProvisionInformation {
                sck_information: None,
                cck_information: Some(CckInformation {
                    cck_id: cck.cck_id,
                    current_scck: Some(current_scck.sealed),
                    cck_location_area_information: CckLocationAreaInformation {
                        field_type: 0, // All location areas
                        location_area_list: None,
                        location_area_bitmask: None,
                        location_area_selector: None,
                        location_area_range: None,
                    },
                    future_scck: None,
                }),
            };
            ad_field.ck_provision_information = Some(ck_provision_information);
        };
        Some(ad_field)
    } else {
        None
    }
}
