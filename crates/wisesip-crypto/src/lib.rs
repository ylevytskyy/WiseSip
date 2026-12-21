//! WiseSip's own MD5 and SHA-256 (ADR 0002: no crypto crate).
//!
//! MD5 is cryptographically broken. It is here only because SIP digest
//! authentication (RFC 2617 / RFC 7616) requires it; never use it for anything
//! that needs collision resistance.

#![forbid(unsafe_code)]

mod md5;
mod sha256;

pub use md5::{Md5, md5};
pub use sha256::{Sha256, sha256};
