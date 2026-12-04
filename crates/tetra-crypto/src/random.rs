//! Random values for the security protocols, from the operating system's secure random source.
//!
//! TS 100 392-7 requires challenges (RAND1, RAND2) and seeds (RS) to be unpredictable and
//! non-repeating (clauses 4.1.2 to 4.1.4). [`gen_cs_rand80`] produces such 80-bit values.

/// Source of cryptographically secure random generation
/// Uses `getrandom` by default, may be expanded in offering multiple backends
/// to be selected through compile time feature flags
#[inline]
pub fn gen_cs_rand(dest: &mut [u8]) {
    // On supported platforms, getrandom should always work, so we unwrap
    getrandom::fill(dest).expect("system random source");
}

/// Cryptographically secure 80-bit random value
pub fn gen_cs_rand80() -> [u8; 10] {
    let mut rand = [0u8; 10];
    gen_cs_rand(&mut rand);
    rand
}
