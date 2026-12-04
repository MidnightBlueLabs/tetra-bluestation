//! Security PDUs of TS 100 392-7 V4.1.1 annex A.
//!
//! These PDUs are MM PDUs (EN 300 392-2 clause 16). Each starts with the 4-bit MM PDU type.
//! Authentication and OTAR PDUs follow it with a sub-type:
//! [`AuthenticationSubtype`](crate::enums::authentication_subtype::AuthenticationSubtype),
//! [`OtarSubtypeDl`](crate::enums::otar_subtype_dl::OtarSubtypeDl) or
//! [`OtarSubtypeUl`](crate::enums::otar_subtype_ul::OtarSubtypeUl). Every PDU struct has
//! `from_bitbuf`, which parses the PDU and checks its type and sub-type, and `to_bitbuf`,
//! which writes it. Each also implements `Display`.
//!
//! | Annex | Purpose | PDUs |
//! | --- | --- | --- |
//! | A.1 | Authentication (clause 4.1) | [`DAuthenticationDemand`], [`DAuthenticationReject`], [`DAuthenticationResponse`], [`DAuthenticationResult`], [`UAuthenticationDemand`], [`UAuthenticationReject`], [`UAuthenticationResponse`], [`UAuthenticationResult`] |
//! | A.2 | OTAR of CCK, GCK, SCK and GSKO and their extended (X) variants (clause 4.5) | [`DOtarCckProvide`], [`DOtarCckxProvide`], [`UOtarCckDemand`], [`UOtarCckResult`], [`DOtarGckProvide`], [`DOtarGckxProvide`], [`UOtarGckDemand`], [`UOtarGckResult`], [`DOtarGckReject`], [`DOtarSckProvide`], [`DOtarSckxProvide`], [`UOtarSckDemand`], [`UOtarSckResult`], [`DOtarSckReject`], [`DOtarGskoProvide`], [`DOtarGskoxProvide`], [`UOtarGskoDemand`], [`UOtarGskoResult`], [`DOtarGskoReject`] |
//! | A.3 | Key association to groups | [`DOtarKeyAssociateDemand`], [`UOtarKeyAssociateStatus`] |
//! | A.4 | Key or security class change | [`DCkChangeDemand`], [`UCkChangeResult`] |
//! | A.4a | Deleting keys in the MS | [`DOtarKeyDeleteDemand`], [`UOtarKeyDeleteResult`] |
//! | A.4b | Key status enquiry | [`DOtarKeyStatusDemand`], [`UOtarKeyStatusResponse`] |
//! | A.5 | Other: TEI, cell change preparation, group OTAR address, MS information | [`UTeiProvide`], [`UOtarPrepare`], [`DOtarNewcell`], [`DOtarNewcellX`], [`DOtarCmgGtsiProvide`], [`UOtarCmgGtsiResult`], [`UInformationProvide`] |
//! | A.6 | Enable and disable (clause 5) | [`DDisable`], [`DEnable`], [`UDisableStatus`] |
//!
//! Not implemented: D-DM-SCK ACTIVATE DEMAND and U-DM-SCK ACTIVATE RESULT (A.4.3, A.4.4). The
//! security elements carried in other MM PDUs (A.7: "Authentication downlink",
//! "Authentication uplink", "Security downlink") are in `tetra_pdus::mm::fields`.
//!
//! The base station's MM uses the authentication PDUs. It does not handle the other PDUs.

mod d_authentication_demand;
pub use d_authentication_demand::*;
mod d_authentication_reject;
pub use d_authentication_reject::*;
mod d_authentication_response;
pub use d_authentication_response::*;
mod d_authentication_result;
pub use d_authentication_result::*;
mod d_ck_change_demand;
pub use d_ck_change_demand::*;
mod d_disable;
pub use d_disable::*;
mod d_enable;
pub use d_enable::*;
mod d_otar_cck_provide;
pub use d_otar_cck_provide::*;
mod d_otar_cckx_provide;
pub use d_otar_cckx_provide::*;
mod d_otar_cmg_gtsi_provide;
pub use d_otar_cmg_gtsi_provide::*;
mod d_otar_gck_provide;
pub use d_otar_gck_provide::*;
mod d_otar_gck_reject;
pub use d_otar_gck_reject::*;
mod d_otar_gckx_provide;
pub use d_otar_gckx_provide::*;
mod d_otar_gsko_provide;
pub use d_otar_gsko_provide::*;
mod d_otar_gsko_reject;
pub use d_otar_gsko_reject::*;
mod d_otar_gskox_provide;
pub use d_otar_gskox_provide::*;
mod d_otar_key_associate_demand;
pub use d_otar_key_associate_demand::*;
mod d_otar_key_delete_demand;
pub use d_otar_key_delete_demand::*;
mod d_otar_key_status_demand;
pub use d_otar_key_status_demand::*;
mod d_otar_newcell;
pub use d_otar_newcell::*;
mod d_otar_newcell_x;
pub use d_otar_newcell_x::*;
mod d_otar_sck_provide;
pub use d_otar_sck_provide::*;
mod d_otar_sck_reject;
pub use d_otar_sck_reject::*;
mod d_otar_sckx_provide;
pub use d_otar_sckx_provide::*;
mod u_authentication_demand;
pub use u_authentication_demand::*;
mod u_authentication_reject;
pub use u_authentication_reject::*;
mod u_authentication_response;
pub use u_authentication_response::*;
mod u_authentication_result;
pub use u_authentication_result::*;
mod u_ck_change_result;
pub use u_ck_change_result::*;
mod u_disable_status;
pub use u_disable_status::*;
mod u_information_provide;
pub use u_information_provide::*;
mod u_otar_cck_demand;
pub use u_otar_cck_demand::*;
mod u_otar_cck_result;
pub use u_otar_cck_result::*;
mod u_otar_cmg_gtsi_result;
pub use u_otar_cmg_gtsi_result::*;
mod u_otar_gck_demand;
pub use u_otar_gck_demand::*;
mod u_otar_gck_result;
pub use u_otar_gck_result::*;
mod u_otar_gsko_demand;
pub use u_otar_gsko_demand::*;
mod u_otar_gsko_result;
pub use u_otar_gsko_result::*;
mod u_otar_key_associate_status;
pub use u_otar_key_associate_status::*;
mod u_otar_key_delete_result;
pub use u_otar_key_delete_result::*;
mod u_otar_key_status_response;
pub use u_otar_key_status_response::*;
mod u_otar_prepare;
pub use u_otar_prepare::*;
mod u_otar_sck_demand;
pub use u_otar_sck_demand::*;
mod u_otar_sck_result;
pub use u_otar_sck_result::*;
mod u_tei_provide;
pub use u_tei_provide::*;
