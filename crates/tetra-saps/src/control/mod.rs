//! Custom definitions for stack control
//!
//! Messages on the custom [`Sap::Control`](crate::Sap::Control) SAP, which is not part of the
//! standard. They connect the CMCE, MM and the network bridge (Brew) of the base station:
//!
//! - [`call_signal`]: call signalling between CMCE and Brew;
//! - [`subscriber`]: subscriber registration and group affiliation events from MM;
//! - [`sds`]: short data service (SDS) messages between CMCE and Brew;
//! - [`enums`]: information elements shared with these messages and with the LCMC-SAP.
//!
//! All of them are routed, through [`SapMsgInner::BrewCallEvent`](crate::SapMsgInner::BrewCallEvent),
//! [`SapMsgInner::CmceCallEvent`](crate::SapMsgInner::CmceCallEvent),
//! [`SapMsgInner::MmSubscriberEvent`](crate::SapMsgInner::MmSubscriberEvent) and
//! [`SapMsgInner::CmceSdsData`](crate::SapMsgInner::CmceSdsData).

pub mod call_signal;
pub mod enums;
pub mod sds;
pub mod subscriber;
