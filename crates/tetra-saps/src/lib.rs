//! Service primitives exchanged between the entities of the BlueStation TETRA stack.
//!
//! EN 300 392-2 describes every protocol layer as a service provider that offers its services
//! to the layer above through a *service access point* (SAP). A service is expressed as a set of
//! *primitives*, each with a list of parameters. This crate defines those primitives as Rust
//! types, a few custom messages the stack needs on top of them, and the [`SapMsg`] envelope that
//! carries any of them from one entity to another. It contains no protocol behaviour: the
//! entities in `tetra-entities` send and receive these messages, and the over-the-air encodings
//! live in `tetra-pdus`.
//!
//! In the standard, SAPs and primitives describe a protocol model. They are internal boundaries
//! that are not testable and do not imply any implementation (clauses 17.1, 19.2.0 and 20.1).
//! The types here follow the names and parameters of the standard where that is useful, and
//! deviate where the stack needs something else (see [Conventions](#conventions)).
//!
//! Clause numbers in this crate refer to ETSI EN 300 392-2 V3.8.1 unless stated otherwise.
//!
//! # Layers and SAPs
//!
//! The main signalling path through the stack, after figure 19.1, with the stack entities
//! (`TetraEntity` in `tetra-core`) in place of the layers:
//!
//! ```text
//!        MM              CMCE             SNDCP
//!        |               |                |
//!     LMM-SAP         LCMC-SAP         LTPD-SAP
//!        |               |                |
//!   ---------------------- MLE -------------------------
//!        |               |                |
//!     TLA-SAP        TLB-SAP          TLC-SAP
//!        |               |                |
//!   ----- LLC -----      |                |
//!        |               |                |
//!     TMA-SAP        TMB-SAP          TMC-SAP
//!        |               |                |
//!   ------------------ UMAC (upper MAC) -------- TMD-SAP -- U-plane (Brew)
//!                        |
//!                     TMV-SAP
//!                        |
//!   ------------------ LMAC (lower MAC) ---------
//!                        |
//!                      TP-SAP
//!                        |
//!   ------------------ PHY ----------------------
//! ```
//!
//! The LLC has no functions under the TLB-SAP and TLC-SAP: their primitives map directly onto the
//! TMB-SAP and TMC-SAP primitives (clauses 20.3.5.3.0 and 20.3.5.4.0). The stack therefore merges
//! each pair into one SAP, TLMB-SAP and TLMC-SAP.
//!
//! | SAP | Service user / service provider | Module | Clauses |
//! | --- | --- | --- | --- |
//! | LMM-SAP | MM / MLE | [`lmm`] | 17.3.1, 17.3.2 |
//! | LCMC-SAP | CMCE / MLE | [`lcmc`] | 17.3.3, 17.3.4 |
//! | LTPD-SAP | SNDCP / MLE | [`ltpd`] | 17.3.5, 17.3.6 |
//! | TLA-SAP | MLE / LLC | [`tla`] | 20.3.1, 20.3.5.1 |
//! | TLB-SAP and TMB-SAP (TLMB) | MLE / MAC | [`tlmb`] | 20.3.2, 20.3.5.3, 20.4.2 |
//! | TLC-SAP and TMC-SAP (TLMC) | MLE and LLC / MAC | [`tlmc`] | 20.3.3, 20.3.5.4, 20.4.3 |
//! | TLE-SAP | MAC / LLC | [`tle`] | 20.3.3a, 20.3.5.5 |
//! | TMA-SAP | LLC / upper MAC | [`tma`] | 20.4.1 |
//! | TMD-SAP | U-plane application / upper MAC | [`tmd`] | 20.4.4 |
//! | TMV-SAP | upper MAC / lower MAC | [`tmv`] | 23.2.1 |
//! | TP-SAP | lower MAC / physical layer | [`tp`] | 19.2.1 |
//! | TPC-SAP | layer management / physical layer | [`tpc`] | figure 19.1 |
//! | TNMM-SAP | user application / MM | [`tnmm`] | 15.3 |
//! | Control (custom) | CMCE, MM and Brew | [`control`] | - |
//!
//! The TLE-SAP is the exception in which a lower layer is the service user: the LLC offers a
//! layer 2 signalling service to the MAC (clause 20.2.3a).
//!
//! # Primitive types
//!
//! Clause 20.2.3 defines four primitive types, which the type names end in:
//!
//! - **request** (`Req`): a higher layer requests a service from the lower layer;
//! - **indication** (`Ind`): the service provider notifies the higher layer of an activity, often
//!   the result of a request at the peer entity;
//! - **response** (`Resp`): the higher layer acknowledges an indication;
//! - **confirm** (`Conf`, in a few names `Confirm`): the provider confirms that a requested
//!   activity has completed.
//!
//! A primitive therefore travels down the stack as a request or response and up the stack as an
//! indication or confirm, except at the TLE-SAP.
//!
//! # Routing
//!
//! Entities never call each other. An entity puts a [`SapMsg`] on the router's message queue, and
//! the router hands it to the `rx_prim` method of the entity named in [`SapMsg::dest`]. The
//! receiving entity dispatches on [`SapMsg::sap`] and then on the primitive in [`SapMsg::msg`].
//!
//! [`SapMsgInner`] lists every primitive that can be sent; the module documentation calls these
//! primitives *routed*. The SAP modules also define primitives of the standard that have no
//! variant there. They document the rest of the service and keep its parameters at hand, but no
//! entity can exchange them yet. Each module lists which of its primitives are routed.
//!
//! # Conventions
//!
//! - **Names**: a type is named after its SAP, the generic primitive name and the primitive type,
//!   so MLE-UNITDATA request at the LCMC-SAP is [`lcmc::LcmcMleUnitdataReq`]. At the TLA-SAP the
//!   suffix `Bl` or `Al` marks the basic link or advanced link variant of a primitive, as in
//!   [`tla::TlaTlDataReqBl`]. Unrouted TLA-SAP primitives drop the `Tla` prefix.
//! - **Placeholders**: [`Todo`] (an `i32`) stands in for parameters the stack does not model yet.
//!   Their value has no meaning.
//! - **Addresses**: [`tetra_core::TetraAddress`] carries the SSI together with its type, so the
//!   standard's separate "address type" parameter is left out (some types keep it as a
//!   commented-out field).
//! - **Endpoints and handles**: an [`EndpointId`] stands for the timeslot that the MAC uses. Endpoint
//!   identifiers, [`MleHandle`]s and the handles to the request of layer 2 are not fully
//!   implemented, and the stack does not maintain them yet. On data received by the BS, the
//!   endpoint identifier is the timeslot number, 1 to 4.
//! - **Commented-out fields** are parameters of the standard that the type does not carry yet.
//! - **Custom fields**, marked as such, are not in the standard. The main ones are a channel
//!   allocation request ([`lcmc::fields::chan_alloc_req::CmceChanAllocReq`]) and a transmit
//!   receipt ([`TxReporter`]) that travel down with a PDU, and an air interface encryption flag
//!   on received data.
//!
//! # Adding a primitive
//!
//! 1. Define the type in the module of its SAP, named as above, deriving `Debug` and `Clone`.
//!    Document it with its clause and the description from the standard, and mark custom fields.
//! 2. Add a variant of the same name to [`SapMsgInner`].
//! 3. Handle it in the `rx_prim` of the receiving entity in `tetra-entities`.

#![allow(dead_code)]
#![warn(missing_docs)]

pub mod common;
pub mod control;
pub mod tmd;

pub mod lcmc;
pub mod lmm;
pub mod ltpd;
pub mod tla;
pub mod tle;
pub mod tlmb;
pub mod tlmc;
pub mod tma;
pub mod tmv;
pub mod tp;
pub mod tpc;

pub mod tnmm;

pub use common::phy_types::*;
pub use common::sap::{Sap, Todo};
pub use common::sap_fields::*;
pub use common::sapmsg::{SapMsg, SapMsgInner};
pub use common::tx_receipt::{TxLifetime, TxReporter, TxState};
