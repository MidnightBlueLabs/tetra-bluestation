//! Mobile link entity (EN 300 392-2 clause 18).
//!
//! MLE adds and removes the protocol discriminator of layer 3 PDUs, routing received PDUs to MM,
//! CMCE or SNDCP. In the base station, [`MleBs`](mle_bs::MleBs) first passes every uplink PDU
//! through the [`admission`](components::admission) gate.

pub mod components;
pub mod mle_bs;
pub mod mle_ms;
