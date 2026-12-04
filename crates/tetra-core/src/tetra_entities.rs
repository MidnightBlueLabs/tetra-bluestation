//! [`TetraEntity`] identifies the protocol entities (layers) of the stack; SAP messages are
//! addressed with it.

use bitcode::{Decode, Encode};
use serde::{Deserialize, Serialize};

/// Entities as used in the standard
#[derive(PartialEq, Eq, Hash, Clone, Debug, Copy, Encode, Decode, Serialize, Deserialize)]
pub enum TetraEntity {
    /// Physical layer
    Phy,
    /// Lower MAC layer
    Lmac,
    /// Upper MAC layer
    Umac,
    /// Logical link control
    Llc,
    /// Mobile Link Entity
    Mle,
    /// Mobility Management
    Mm,
    /// Circuit Mode Control Entity
    Cmce,
    /// SubNetwork Dependent Convergence Protocol
    Sndcp,

    /// Brew protocol bridge (TetraPack/BrandMeister integration, or self-hosted network core)
    Brew,
}
