//! Mobility management (EN 300 392-2 clause 16) and authentication (TS 100 392-7 clause 4).
//!
//! [`MmBs`](mm_bs::MmBs) registers and authenticates the MSes of the cell and keeps their group
//! attachments. [`MmMs`](mm_ms::MmMs) is a stub that logs the PDUs it receives.

pub mod components;
pub mod mm_bs;
pub mod mm_ms;
