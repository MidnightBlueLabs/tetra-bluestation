//! Authentication keys of the TAA1 algorithm set (TS 100 392-7 clauses 4.1.2 to 4.1.4).

/// TAA1 authentication key K, shared by the MS and its authentication centre only.
#[derive(Debug)]
pub struct K {
    /// The 128-bit key data
    pub key: [u8; 16],
}

/// Session authentication key KS, derived from K and the random seed RS with TA11. Used with
/// TA12 to authenticate the MS (RAND1, RES1, DCK1).
#[derive(Debug, Clone, PartialEq)]
pub struct Ks {
    /// The 128-bit key data
    pub key: [u8; 16],
}

/// Session authentication key KS', derived from K and the random seed RS with TA21. Used with
/// TA22 to authenticate the infrastructure (RAND2, RES2, DCK2).
#[derive(Debug, Clone, PartialEq)]
pub struct Ksp {
    /// The 128-bit key data
    pub key: [u8; 16],
}
