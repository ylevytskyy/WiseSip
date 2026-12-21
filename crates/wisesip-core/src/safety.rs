//! Safety numbers: sixty digits two people compare to check they hold each other's identity keys.

use std::fmt::Write;

use wisesip_crypto::sha256;

use crate::cipher::IdentityKey;

/// The safety number of two identities: the same for both, whichever is `a`.
///
/// The keys are sorted bytewise into `min` and `max`; `h1 = sha256(0x01 || "WSSN1" || min || max)`
/// and `h2` the same with `0x02`. For each of 12 groups, 5 bytes of `h1 || h2` read as a big-endian
/// integer, modulo 100000, in five digits; the groups are joined by single spaces.
pub fn safety_number(a: &IdentityKey, b: &IdentityKey) -> String {
    let (min, max) = if a.0 <= b.0 { (a, b) } else { (b, a) };
    let hash = |tag: u8| {
        let mut input = Vec::with_capacity(1 + 5 + 64);
        input.push(tag);
        input.extend_from_slice(b"WSSN1");
        input.extend_from_slice(&min.0);
        input.extend_from_slice(&max.0);
        sha256(&input)
    };
    let mut digest = [0u8; 64];
    digest[..32].copy_from_slice(&hash(1));
    digest[32..].copy_from_slice(&hash(2));
    let mut number = String::with_capacity(12 * 6);
    let (groups, _) = digest.as_chunks::<5>();
    for group in groups.iter().take(12) {
        let value = group
            .iter()
            .fold(0u64, |acc, byte| (acc << 8) | u64::from(*byte));
        if !number.is_empty() {
            number.push(' ');
        }
        let _ = write!(number, "{:05}", value % 100_000);
    }
    number
}
