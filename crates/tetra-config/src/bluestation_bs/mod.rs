//! Configuration and runtime state of a BlueStation stack. The contents of the submodules are
//! re-exported here.
//!
//! # Configuration
//!
//! [`parsing`] reads a TOML config into a [`StackConfig`]. Each section has a module with a
//! `*Dto` type in the TOML input shape and the `Cfg*` type it is converted into for the stack:
//!
//! - `[phy_io]` and `[phy_io.soapysdr]`: [`sec_phy`], [`sec_phy_soapy`]
//! - `[net_info]`: [`sec_net`]
//! - `[cell_info]`: [`sec_cell`]
//! - `[security]`, including the AIE approval: [`sec_security`]
//! - `[brew]`: [`sec_brew`]
//! - `[[netcom]]`: [`sec_netcom`]
//!
//! [`config`] holds [`StackConfig`] with the checks that span sections, and [`SharedConfig`].
//!
//! # Runtime state
//!
//! [`state`] holds [`StackState`] and its components.

pub mod parsing;
pub use parsing::*;

pub mod config;
pub use config::*;

pub mod sec_phy;
pub use sec_phy::*;

pub mod sec_net;
pub use sec_net::*;

pub mod sec_cell;
pub use sec_cell::*;

pub mod sec_phy_soapy;
pub use sec_phy_soapy::*;

pub mod sec_brew;
pub use sec_brew::*;

pub mod sec_netcom;
pub use sec_netcom::*;

pub mod sec_security;
pub use sec_security::*;

pub mod state;
pub use state::*;
