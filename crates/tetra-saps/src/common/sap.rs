//! SAP identifiers and the placeholder parameter type.

/// Placeholder type for primitive parameters that the stack does not model yet. Its value has
/// no meaning.
// Placeholder type
pub type Todo = i32;

/// The SAP a [`SapMsg`](crate::SapMsg) is exchanged on. Receiving entities dispatch on it before
/// looking at the primitive.
// SAPs as defined in the standard
#[derive(Debug, Copy, Clone, PartialEq)]
pub enum Sap {
    /// TP-SAP between the lower MAC and the physical layer (clause 19.2.1).
    TpSap,
    /// TPC-SAP to the layer management of the physical layer (figure 19.1).
    TpcSap,

    /// LMAC/UMAC
    TmvSap,

    /// UMAC/LLC
    TmaSap,

    // TmbSap, // UMAC/ TLB-SAP, broadcast, merged with TLB-SAP in TLMB-SAP
    // TmcSap, // UMAC/ TLC-SAP, mgmt, merged with TLC-SAP in TLMC-SAP

    /// TMD-SAP for circuit mode traffic between the upper MAC and the U-plane (clause 20.4.4).
    TmdSap, // Uplane

    /// LLC/MLE
    TlaSap,
    /// LLC/MLE broadcast, merged TMB-SAP and TLB-SAP
    TlmbSap,
    /// LLC/MLE mgmt, merged TMC-SAP and TLC-SAP
    TlmcSap,

    /// MLE/MM
    LmmSap,
    /// MLE/CMCE
    LcmcSap,

    /// MS CMCE -> User
    ///
    /// TNCC-SAP: call control services of the CMCE (clause 11).
    TnccSap,
    /// MS CMCE -> User
    ///
    /// TNSS-SAP: supplementary services of the CMCE (clause 12).
    TnssSap,
    /// MS CMCE -> User
    ///
    /// TNSDS-SAP: short data services of the CMCE (clause 13).
    TnsdsSap,

    /// MLE/SNDCP
    ///
    /// The LTPD-SAP of the standard (clauses 17.3.5 and 17.3.6).
    TlpdSap,

    /// MM -> User
    ///
    /// TNMM-SAP (clause 15.3).
    TnmmSap,

    /// Custom SAP for inter-entity control messages
    Control,
}
