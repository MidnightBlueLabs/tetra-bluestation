//! Coded values of security PDU information elements (TS 100 392-7 annex A.8).
//!
//! Each enum converts from the raw field value with `TryFrom<u64>`, failing on reserved
//! values, and back with `into_raw`.

pub mod authentication_reject_reason;
pub mod authentication_subtype;
pub mod otar_extension_dl;
pub mod otar_subtype_dl;
pub mod otar_subtype_ul;
pub mod provision_result;
