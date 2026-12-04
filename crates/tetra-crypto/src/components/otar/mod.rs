//! Over the air rekeying (OTAR, TS 100 392-7 clauses 4.2 and 4.5).
//!
//! Only CCK sealing ([`cck`]) is implemented. The OTAR PDUs themselves are in
//! [`crate::pdus`]. Distribution of SCK, GCK and GSKO, and the OTAR protocols, are not
//! implemented. The base station's MM does not handle OTAR PDUs yet. It provides the CCK only
//! during registration, with
//! [`class3_build_authentication_downlink`](crate::components::auth::funcs::class3_build_authentication_downlink).

pub mod cck;
pub mod keys;

/// T371, delay timer for group addressed delivery of SCK/SCKX and GCK/GCKX. An MS picks a
/// random value between 1 second and the "max response timer value" set by the SwMI (1 to
/// 65 535 seconds) (TS 100 392-7 annex C.2).
pub const TIMER_T371_SECONDS: u32 = 60;
/// T372, key forwarding timer: 5 seconds (TS 100 392-7 annex C.3).
pub const TIMER_T372_SECONDS: u32 = 5;
