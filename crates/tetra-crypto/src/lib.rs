//! TETRA security support for BlueStation: authentication, key management, air interface
//! encryption (AIE) and the security PDUs of ETSI TS 100 392-7 V4.1.1 (2022-10).
//!
//! This crate adds the TETRA-specific layer on top of the raw algorithms: key types, key
//! derivation, the keystream initial value (IV), keystream selection and bit buffer handling.
//! The algorithms themselves come from the `tetra-crypto-prims` crate, a git dependency. It
//! provides the TAA1 authentication and key management set and the TEA1, TEA2 and TEA3
//! keystream generators. It does not implement TEA4, TEA set B (TEA5 to TEA7) or the TAA2 set,
//! so this crate covers only authentication with key K (TAA1) and air interface encryption
//! with TEA set A.
//!
//! # Modules
//!
//! | Module | Contents |
//! | --- | --- |
//! | [`components::auth`] | Authentication keys K, KS and KS', challenge/response and DCK derivation (TA11, TA12, TA21, TA22, TB4), timer T354. |
//! | [`components::aie`] | Cipher keys (SCK, CCK, DCK), ECK derivation (TB5), keystream generation and en/decryption of MAC PDUs, identity encryption (TA61). |
//! | [`components::otar`] | Over the air rekeying: sealing and unsealing of the CCK (TA31, TA32), OTAR timers. |
//! | [`components::enable_disable`] | Enable/disable (clause 5): not implemented, only timer T355. |
//! | [`pdus`] | Parsing and building of the authentication, OTAR, key management and enable/disable PDUs (annex A). |
//! | [`enums`] | Coded values of the information elements used by those PDUs (annex A.8). |
//! | [`random`] | Cryptographically secure random challenges and seeds. |
//!
//! # Security classes
//!
//! TS 100 392-7 clause 4.0 defines three security classes. A cell supports class 1, class 2,
//! class 2 with class 1, class 3, or class 3 with class 1:
//!
//! | Class | Authentication | Air interface encryption | Keys |
//! | --- | --- | --- | --- |
//! | 1 | Optional | None | - |
//! | 2 | Optional | Mandatory | Static cipher keys (SCK) |
//! | 3 | Mandatory | Mandatory | Derived (DCK), common (CCK) and group (GCK) cipher keys |
//!
//! The BlueStation base station supports classes 1 and 3. The SCK type and the SCK-based
//! identity encryption functions exist here, but the stack does not use them.
//!
//! # Authentication and the derived cipher key
//!
//! Authentication uses a challenge and response based on a secret authentication key K
//! (128 bits). Only the authentication centre (AuC) and the MS hold K. The AuC derives session
//! keys from K and a random seed RS, and an authenticating entity such as the base station
//! uses those session keys. K therefore never leaves the AuC (clauses 4.1.1 to 4.1.4):
//!
//! ```text
//!            K, RS ──TA11──► KS                    K, RS ──TA21──► KS'
//!     KS, RAND1 ──TA12──► (X)RES1, DCK1     KS', RAND2 ──TA22──► (X)RES2, DCK2
//!                          DCK1, DCK2 ──TB4──► DCK
//! ```
//!
//! - The SwMI authenticates the MS with challenge RAND1. The MS answers RES1, which the SwMI
//!   compares with its expected response XRES1. The result is R1.
//! - With mutual authentication, the MS also authenticates the SwMI with challenge RAND2.
//!   The response is RES2 and the result R2.
//! - Both parties combine the DCK1 and DCK2 by-products with TB4 into the DCK. In a one-way
//!   authentication the missing part is zero: DCK2 = 0 when only the MS was authenticated,
//!   DCK1 = 0 when only the SwMI was (clause 4.2.1.2).
//!
//! [`components::auth::funcs`] implements this chain. In BlueStation the subscriber service acts
//! as AuC, and the base station's MM runs the protocol with the MS.
//!
//! # Air interface encryption with TEA set A
//!
//! A keystream generator (KSG) produces a key stream segment (KSS) from two inputs: an initial
//! value (IV) and an encryption cipher key (ECK). The KSS is XORed with the plaintext, not
//! counting the MAC header and fill bits (clauses 6.3 and 6.4):
//!
//! ```text
//!   CK, CN, LA-id, CC ──TB5──► ECK ┐
//!   slot/frame/multiframe/hyperframe, direction ──► IV ┴──KSG (TEA1..3)──► KSS ──XOR──► ciphertext
//! ```
//!
//! - **Cipher key (CK).** In class 3 the CK is the receiving MS's DCK for individually
//!   addressed traffic, or the CCK (or an MGCK) for group addressed traffic. In class 2 it is
//!   an SCK (clause 4.2.7).
//! - **ECK.** [`tb5`](components::aie::crypt::tb5) binds the CK to the carrier number (CN), the
//!   location area (LA-id) and the colour code (CC). This prevents keystream reuse across
//!   carriers and cells (clause 6.3.2.2).
//! - **IV.** The 29-bit IV is built from the TDMA time and the direction of transmission
//!   (clause 6.3.2.1):
//!   - IV(0..1): timeslot - 1
//!   - IV(2..6): frame number
//!   - IV(7..12): multiframe number
//!   - IV(13..27): 15 least significant bits of the hyperframe number
//!   - IV(28): 0 for downlink, 1 for uplink
//! - **KSS allocation.** A new KSS is generated for every timeslot and key. Table 6.4 assigns
//!   each logical channel a fixed range of KSS bits. For example, a half slot in the second
//!   half of a slot starts at KSS(216).
//!   [`crypt_kss`](components::aie::crypt::crypt_kss) takes that start offset.
//! - **Encrypted short identity (ESI).** In encrypted PDUs the SSI in the MAC header is
//!   replaced by its ESI. The ESI is computed with TA61 under the CCK (class 3) or the SCK
//!   (class 2) (clause 4.2.6). See
//!   [`identity_encrypt`](components::aie::crypt::identity_encrypt).
//!
//! # Key distribution
//!
//! The SwMI distributes the CCK to an MS sealed under that MS's DCK. TA31 produces the sealed
//! CCK (SCCK) and TA32 unseals it. TA32 also checks redundancy that TA31 added, and sets the
//! manipulation flag (MF) if the check fails, in which case the key is discarded
//! (clause 4.2.3.3). The CCK can travel in the "Authentication downlink" element of
//! D-LOCATION UPDATE ACCEPT ([`class3_build_authentication_downlink`]) or in the OTAR PDUs.
//! See [`components::otar`].
//!
//! # Air interface encryption algorithms and approval
//!
//! The TEA algorithms are only available on a restricted basis (clause 6.3.1). One Cargo
//! feature per algorithm compiles it in:
//!
//! | Feature | Effect |
//! | --- | --- |
//! | `aie-tea1` | Compiles in TEA1. |
//! | `aie-tea2` | Compiles in TEA2. |
//! | `aie-tea3` | Compiles in TEA3. |
//! | `aie-all` | All of the above. |
//!
//! None is enabled by default in this crate.
//! [`COMPILED_ALGS`](components::aie::COMPILED_ALGS) lists the algorithms in the current build.
//! Compiling an algorithm in does not enable it. A base station uses only the algorithms its
//! configuration enables, and the configuration requires an explicit approval
//! (`[security] aie_approval` in `tetra-config`). Asking for an algorithm that is not compiled
//! in panics; see [`crypt`](components::aie::crypt::crypt).
//!
//! TEA1 is deliberately weakened to about 32 bits of effective key strength, regardless of its
//! 80-bit key. The `tetra-crypto-prims` implementations favour readability over performance
//! and side-channel resistance.
//!
//! # Handling key material
//!
//! Key types are plain byte arrays that implement `Debug`, so they print their key bytes. Keep
//! them out of logs.
//!
//! # Example
//!
//! A mutual authentication, computed once on each side:
//!
//! ```
//! use tetra_crypto::components::auth::{funcs, keys::K};
//! use tetra_crypto::random::gen_cs_rand80;
//!
//! let k = K { key: [0x42; 16] };
//! let (rs, rand1, rand2) = (gen_cs_rand80(), gen_cs_rand80(), gen_cs_rand80());
//!
//! // AuC: session keys from K and RS. The SwMI: expected response and DCK1.
//! let (ks, ksp) = funcs::derive_session_keys(&k.key, &rs);
//! let (xres1, dck1_swmi) = funcs::compute_res1(&ks, &rand1);
//! let (res2, dck2_swmi) = funcs::compute_res2(&ksp, &rand2);
//!
//! // MS: same computation from its own copy of K and the received RS.
//! let (ks_ms, ksp_ms) = funcs::derive_session_keys(&k.key, &rs);
//! let (res1, dck1_ms) = funcs::compute_res1(&ks_ms, &rand1);
//! let (xres2, dck2_ms) = funcs::compute_res2(&ksp_ms, &rand2);
//!
//! assert_eq!(res1, xres1); // R1 = TRUE
//! assert_eq!(res2, xres2); // R2 = TRUE
//! assert_eq!(funcs::combine_dck(&dck1_swmi, &dck2_swmi), funcs::combine_dck(&dck1_ms, &dck2_ms));
//! ```
//!
//! Encryption is its own inverse, so applying [`crypt`](components::aie::crypt::crypt) twice
//! with the same key, time and direction restores the plaintext:
//!
//! ```
//! use tetra_core::{BitBuffer, TdmaTime};
//! use tetra_crypto::components::aie::{self, AieAlg, crypt};
//!
//! if aie::is_compiled(AieAlg::Tea2) {
//!     let eck = crypt::tb5(&[0x5a; 10], 1000, 1, 2); // CK, CN, CC, LA-id
//!     let t = TdmaTime { h: 3, m: 7, f: 5, t: 2 };
//!     let plain = "1100101011110000";
//!
//!     let mut buf = BitBuffer::from_bitstr(plain);
//!     crypt::crypt(&mut buf, plain.len(), AieAlg::Tea2, &eck, t, false);
//!     buf.seek(0);
//!     crypt::crypt(&mut buf, plain.len(), AieAlg::Tea2, &eck, t, false);
//!     assert_eq!(buf.to_bitstr(), plain);
//! }
//! ```
//!
//! # Development
//!
//! - Build and test with the algorithms compiled in:
//!   `cargo test -p tetra-crypto --features aie-all`. Tests that need a particular algorithm
//!   start with [`require_aie!`], which skips them when the algorithm is not compiled in.
//! - Check the documentation: `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --lib -p tetra-crypto`.
//!   In doc comments, write bracketed spec names such as `\[RAND1\]` with escaped brackets, or
//!   rustdoc reads them as links.
//! - Add new security PDUs to [`pdus`] and their coded elements to [`enums`], citing the annex A
//!   clause of TS 100 392-7. Procedure state belongs in the MM entity in `tetra-entities`, not
//!   here.
//! - Add new algorithms to `tetra-crypto-prims`, and only wrap them here.
//!
//! [`class3_build_authentication_downlink`]: components::auth::funcs::class3_build_authentication_downlink

pub mod components;
pub mod enums;
pub mod pdus;
pub mod random;
