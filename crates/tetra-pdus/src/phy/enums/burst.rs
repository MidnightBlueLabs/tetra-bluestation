//! Re-export PHY types from tetra-saps for backward compatibility
//!
//! These types are defined in tetra-saps because they're used across multiple
//! layers (PHY, LMAC, UMAC) and in SAP primitives.

pub use tetra_saps::{BurstType, PhyBlockNum, PhyBlockType, TrainingSequence};
