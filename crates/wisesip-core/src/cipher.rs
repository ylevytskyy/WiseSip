//! The seam between the Core and an end-to-end cipher.
//!
//! The Core holds no crypto of its own beyond `wisesip-crypto`'s hash: every key, session and
//! ratchet operation goes through [`MessageCipher`], and a plugin crate implements it
//! (`wisesip-e2e-vodozemac`). Nothing here prints key material or plaintext.

use std::fmt;

use wisesip_crypto::sha256;

/// The peer's long-term Curve25519 identity key, as the cipher reports it.
///
/// `Debug` prints a fingerprint (the first 8 hex digits of its SHA-256), never the key.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct IdentityKey(pub [u8; 32]);

impl fmt::Debug for IdentityKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let digest = sha256(&self.0);
        write!(
            f,
            "IdentityKey({:02x}{:02x}{:02x}{:02x})",
            digest[0], digest[1], digest[2], digest[3]
        )
    }
}

/// A key bundle: opaque to the Core. The plugin puts in it the identity key, a signing key,
/// one fresh one-time key and a signature.
#[derive(Clone, PartialEq, Eq)]
pub struct KeyBundle(pub Vec<u8>);

impl fmt::Debug for KeyBundle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "KeyBundle({} bytes)", self.0.len())
    }
}

/// A decrypted message and the identity of the session that carried it.
pub struct Decrypted {
    pub plaintext: Vec<u8>,
    pub sender: IdentityKey,
}

impl fmt::Debug for Decrypted {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Decrypted")
            .field(
                "plaintext",
                &format_args!("<{} bytes>", self.plaintext.len()),
            )
            .field("sender", &self.sender)
            .finish()
    }
}

/// Why a cipher operation failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CipherError {
    /// The bundle is malformed, or its signature or keys do not check out.
    BadBundle,
    /// No session with that peer and identity.
    NoSession,
    /// The message does not decrypt (garbled, replayed, or for no session we hold).
    Undecryptable,
    /// An exported state is malformed, or it fails to restore.
    BadState,
    /// An exported state does not authenticate with this key.
    WrongKey,
}

impl fmt::Display for CipherError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::BadBundle => "bad key bundle",
            Self::NoSession => "no session",
            Self::Undecryptable => "message does not decrypt",
            Self::BadState => "bad exported state",
            Self::WrongKey => "wrong state key",
        })
    }
}

impl std::error::Error for CipherError {}

/// The end-to-end cipher the Core drives. Sessions are keyed by (peer, identity); `peer` is the
/// far end's normalised SIP address.
pub trait MessageCipher: Send + 'static {
    /// Our own long-term identity key.
    fn identity(&self) -> IdentityKey;
    /// Fills `out` from the OS generator.
    fn random(&mut self, out: &mut [u8]);
    /// The bundle to send `peer`, the far end that asked for it. Its one-time key is one that only
    /// `peer` may use to start a session with us (see `decrypt`).
    fn new_bundle(&mut self, peer: &str) -> KeyBundle;
    /// The bundle's identity, once its signature checks out. Starts nothing.
    fn bundle_identity(&self, bundle: &KeyBundle) -> Result<IdentityKey, CipherError>;
    /// Starts a session with the bundle's owner and returns its identity.
    fn start_session(&mut self, peer: &str, bundle: &KeyBundle)
    -> Result<IdentityKey, CipherError>;
    fn has_session(&self, peer: &str, identity: &IdentityKey) -> bool;
    fn encrypt(
        &mut self,
        peer: &str,
        identity: &IdentityKey,
        plaintext: &[u8],
    ) -> Result<Vec<u8>, CipherError>;
    /// A pre-key message creates the inbound session. A failure changes no state.
    fn decrypt(&mut self, peer: &str, message: &[u8]) -> Result<Decrypted, CipherError>;
    /// Drops every session with that identity.
    fn forget(&mut self, peer: &str, identity: &IdentityKey);
    /// Renames every peer the cipher keeps state for (sessions, one-time keys issued) to
    /// `rename(peer)`, after an import under another domain. When two names become one, a session
    /// of the same identity or an issued key already held under the new name wins. The default
    /// keeps nothing by peer.
    fn rename_peers(&mut self, _rename: &mut dyn FnMut(&str) -> String) {}
    /// One blob, encrypted and authenticated with the app's key; `extra` is inside it.
    fn export(&self, key: &[u8; 32], extra: &[u8]) -> Vec<u8>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_key_debug_prints_the_fingerprint_only() {
        let key = IdentityKey([0xAB; 32]);
        // The SHA-256 of 32 bytes of 0xAB starts with 9a2db2e2 (computed independently with Python hashlib).
        assert_eq!(format!("{key:?}"), "IdentityKey(9a2db2e2)");
    }
}
