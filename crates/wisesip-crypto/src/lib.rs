//! WiseSip's own MD5, SHA-1, SHA-256 and HMAC-SHA1 (ADR 0002: no crypto crate).
//!
//! MD5 is cryptographically broken. It is here only because SIP digest
//! authentication (RFC 2617 / RFC 7616) requires it; never use it for anything
//! that needs collision resistance. The same holds for SHA-1: it is here because STUN and TURN
//! (RFC 8489) authenticate their messages with HMAC-SHA1, which does not rest on that resistance.
//! It never protects media.

#![forbid(unsafe_code)]

mod hmac;
mod md5;
mod sha1;
mod sha256;

pub use hmac::hmac_sha1;
pub use md5::{Md5, md5};
pub use sha1::{Sha1, sha1};
pub use sha256::{Sha256, sha256};
