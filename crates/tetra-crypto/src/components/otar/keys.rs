//! Sealed keys as transferred over the air by OTAR.

// #[derive(Debug)]
// pub struct Kso {
//     key: [u8; 12],
// }

// #[derive(Debug)]
// pub struct Gsko {
//     key: [u8; 12],
// }

/// Sealed common cipher key (SCCK): a CCK encrypted under an MS's DCK with TA31
/// (TS 100 392-7 clause 4.2.3.3). See [`seal_cck`](super::cck::seal_cck).
#[derive(Debug)]
pub struct Scck {
    /// The 120-bit sealed key, including the redundancy TA32 checks on unsealing
    pub sealed: [u8; 15],
}
