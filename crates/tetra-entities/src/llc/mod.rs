//! Logical link control (EN 300 392-2 clause 22).
//!
//! [`Llc`](llc_bs_ms::Llc) serves both the BS and the MS stack. It implements the basic link
//! only.

pub mod components;
pub mod llc_bs_ms;
