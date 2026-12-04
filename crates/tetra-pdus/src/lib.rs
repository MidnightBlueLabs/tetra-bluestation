//! TETRA protocol data units (PDUs) and their bit-level codecs, after ETSI EN 300 392-2.
//!
//! # Layout
//!
//! One module per protocol layer. Clause numbers refer to EN 300 392-2 unless stated otherwise.
//!
//! | Module | Contents |
//! | --- | --- |
//! | [`phy`] | [`RxTxDev`](phy::traits::rxtx_dev::RxTxDev), the slot-level radio device interface, and re-exported burst types |
//! | [`umac`] | MAC PDUs and elements (clauses 21.4 and 21.5) |
//! | [`llc`] | LLC basic link PDUs (clause 21.2), LLC timers and constants (annex A) |
//! | [`mle`] | MLE PDUs (clause 18) |
//! | [`mm`] | MM PDUs (clause 16), with security elements from EN 300 392-7 |
//! | [`cmce`] | CMCE call control and SDS PDUs (clause 14) |
//!
//! Each layer splits into `pdus` (one file per PDU), `fields` (composite information elements) and
//! `enums` (coded field values). [`umac::structs`] holds the access field and [`llc::consts`] the
//! LLC timers and constants.
//!
//! # Conventions
//!
//! - PDUs and elements decode with `from_bitbuf(&mut BitBuffer) -> Result<Self, PduParseErr>` and
//!   encode with `to_bitbuf(&self, &mut BitBuffer)`, which returns `Result<(), PduParseErr>` or,
//!   where encoding has no checks, `()`. See [`BitBuffer`](tetra_core::BitBuffer).
//! - Decoding starts at the PDU type and checks it. The MLE protocol discriminator in front of
//!   MLE, MM and CMCE PDUs is not part of these structs.
//! - UMAC and LLC structs hold only the PDU header: `from_bitbuf` leaves the buffer at the start
//!   of the SDU, and `to_bitbuf` writes only the header.
//! - Coded values convert with `TryFrom<u64>` and back with `into_raw()`.
//! - Type 2, 3 and 4 elements (annex E) are `Option`s, with their o-, p- and m-bits handled by
//!   [`tetra_core::typed_pdu_fields`]. Elements without a decoder yet are kept raw as
//!   [`Type3FieldGeneric`](tetra_core::typed_pdu_fields::Type3FieldGeneric) or
//!   [`Type4FieldGeneric`](tetra_core::typed_pdu_fields::Type4FieldGeneric).
//!
//! # Field documentation
//!
//! A PDU or element struct names its spec clause. Each field gives its element type (`Type1` to
//! `Type4`, `Conditional`), its width (`8 bit`) and whether it is `optional`, followed by remarks
//! from the spec table. `See note` refers to the notes below that table, which are copied as
//! `// note` comments above the struct.
//!
//! Bits that exist on the air interface but are implied by the struct, such as presence flags,
//! address type selectors and reserved bits, are kept as commented-out fields with a `//`
//! comment, so the struct still shows the full PDU layout:
//!
//! ```ignore
//! // 2
//! // pub addr_type: u8,
//! /// 24 bit, optional, if addr_type in [0,2,3]
//! pub addr: Option<TetraAddress>,
//! ```
//!
//! # Errors
//!
//! Errors are [`PduParseErr`](tetra_core::PduParseErr) values. Decoding returns:
//!
//! - `InvalidPduType` (`InvalidValue` in [`llc`]) for a different PDU,
//! - `BufferEnded` when the input is too short,
//! - `InvalidValue` for reserved or unsupported values,
//! - `InvalidTrailingMbitValue` when elements follow that the PDU does not define.
//!
//! Encoding returns `FieldNotPresent` or `Inconsistency` when the struct breaks the PDU's presence
//! rules. Some code paths still panic (`assert!`, `unimplemented!()`) instead.
//!
//! # Example
//!
//! ```
//! use tetra_core::BitBuffer;
//! use tetra_pdus::cmce::pdus::d_connect::DConnect;
//!
//! let mut rx = BitBuffer::from_bitstr("000100000000000010001110000000");
//! let pdu = DConnect::from_bitbuf(&mut rx).unwrap();
//! assert_eq!(pdu.call_identifier, 4);
//!
//! let mut tx = BitBuffer::new_autoexpand(64);
//! pdu.to_bitbuf(&mut tx).unwrap();
//! ```

#![allow(dead_code)]
pub mod cmce;
pub mod llc;
pub mod mle;
pub mod mm;
pub mod phy;
pub mod umac;
