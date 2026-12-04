//! Circuit mode control entity (EN 300 392-2 clauses 11 to 14): call control, SDS and status
//! messages.
//!
//! [`CmceBs`](cmce_bs::CmceBs) and [`CmceMs`](cmce_ms::CmceMs) route each received CMCE PDU to a
//! sub-entity in [`subentities`] by its PDU type. The MS sub-entities implement no procedures.

pub mod components;
pub mod subentities;

pub mod cmce_bs;
pub mod cmce_ms;
