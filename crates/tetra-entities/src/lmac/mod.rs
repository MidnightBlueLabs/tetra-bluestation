//! Lower MAC: channel coding of the logical channels (EN 300 392-2 clause 8).
//!
//! LMAC converts between the type 1 bits of a logical channel block, as UMAC sends and receives
//! them, and the type 5 bits PHY puts into a burst: CRC, convolutional or block code,
//! interleaving and scrambling. [`LmacBs`](lmac_bs::LmacBs) codes both directions of the base
//! station. [`LmacMs`](lmac_ms::LmacMs) only decodes the downlink.

pub mod components;
pub mod lmac_bs;
pub mod lmac_ms;
