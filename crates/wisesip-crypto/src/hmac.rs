//! HMAC (RFC 2104) over SHA-1.

use crate::sha1::{Sha1, sha1};

const BLOCK: usize = 64;

/// The HMAC-SHA1 of a message given in pieces, as if they were one.
pub fn hmac_sha1(key: &[u8], message: &[&[u8]]) -> [u8; 20] {
    let mut block = [0u8; BLOCK];
    if key.len() > BLOCK {
        block[..20].copy_from_slice(&sha1(key));
    } else {
        block[..key.len()].copy_from_slice(key);
    }
    let mut inner = Sha1::new();
    inner.update(&block.map(|b| b ^ 0x36));
    for piece in message {
        inner.update(piece);
    }
    let mut outer = Sha1::new();
    outer.update(&block.map(|b| b ^ 0x5c));
    outer.update(&inner.finalize());
    outer.finalize()
}
