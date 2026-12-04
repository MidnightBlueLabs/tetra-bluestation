//! Air interface encryption (AIE) with a keystream generator from TEA set A (TS 100 392-7
//! clause 6).
//!
//! - [`keys`]: the 80-bit cipher keys SCK, CCK and DCK.
//! - [`crypt`]: ECK derivation (TB5), keystream generation and en/decryption of MAC PDU bits,
//!   and encrypted short identities (TA61).
//!
//! TEA set B (TEA5 to TEA7), DCKX/CCKX and MAC address encryption (MAE) are not implemented.

pub mod crypt;
pub mod keys;

pub use tetra_core::AieAlg;

/// TEA algorithms compiled into this build, selected with the `aie-*` Cargo features. Whether a
/// base station may use them is decided at runtime by its configuration, which needs an explicit
/// approval (`[security] aie_approval`) for every enabled algorithm.
pub const COMPILED_ALGS: &[AieAlg] = &[
    #[cfg(feature = "aie-tea1")]
    AieAlg::Tea1,
    #[cfg(feature = "aie-tea2")]
    AieAlg::Tea2,
    #[cfg(feature = "aie-tea3")]
    AieAlg::Tea3,
];

/// Whether an algorithm is compiled into this build.
pub fn is_compiled(alg: AieAlg) -> bool {
    COMPILED_ALGS.contains(&alg)
}

/// For tests: returns early, skipping the test, if any of the given algorithms is not compiled
/// into this build, e.g. `require_aie!(Tea2, Tea3)`.
#[macro_export]
macro_rules! require_aie {
    ($($alg:ident),+ $(,)?) => {
        $(
            if !$crate::components::aie::is_compiled($crate::components::aie::AieAlg::$alg) {
                eprintln!("skipped: {} is not compiled into this build", stringify!($alg));
                return;
            }
        )+
    };
}
