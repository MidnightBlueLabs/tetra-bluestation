//! Configuration and runtime state of the BlueStation stack, with their closely associated
//! methods.
//!
//! Used by `tetra-entities` and the binaries that assemble a stack (`bluestation-bs`,
//! `bluestation-bs-virtual`, `bluestation-mon`); `infra_helper` uses it to write AIE approvals.
//!
//! Everything lives in [`bluestation_bs`], which re-exports the contents of its submodules:
//!
//! - Configuration, fixed at startup: [`StackConfig`](bluestation::StackConfig), read from TOML
//!   by [`parsing`](bluestation::parsing) and shared read-only as
//!   [`SharedConfig`](bluestation::SharedConfig).
//! - Runtime state, changed while the stack runs: [`StackState`](bluestation::StackState),
//!   shared by the entities on the stack thread.

pub mod bluestation_bs;
