# 0010 — SIP MESSAGE for chat, Olm (vodozemac) for end-to-end encryption

Status: accepted (2026-12-05)

## Context
The new Swift messenger sample needs real text chat, and the user wants it secure: TLS, end-to-end encryption with forward secrecy, and hardening. ADR 0002 says every protocol layer is ours, but crypto defaults to an audited third-party plugin until our own crypto is audited. ADR 0006 allows permissive dependencies only.

## Decision
1. Chat runs over pager-mode SIP MESSAGE (RFC 3428), outside dialogs, with any MIME body. The Core owns the protocol, as it does for every other SIP feature.
2. End-to-end encryption is a plugin behind a Core trait (`MessageCipher`). The default plugin, `wisesip-e2e-vodozemac`, wraps Matrix's vodozemac (Olm: X3DH-style triple Diffie-Hellman and a double ratchet; Apache-2.0). Only that crate may depend on vodozemac (deny.toml wrappers), the same pattern as `wisesip-tls-rustls`.
3. Keys are exchanged in-band over SIP MESSAGE (a key-bundle request and reply), with trust on first use, safety numbers and key-change alerts. No key server.
4. The SDK keeps no state on disk: Olm account and session state is exported as an encrypted blob, and the app stores it.

## Consequences
- Both people must be online for the first message, the same as for every message, because the PBX does not store messages.
- One device per account; multi-device would need Megolm or per-device fan-out, which is a later decision.
- A new crypto dependency tree (curve25519-dalek, aes, hmac, sha2 …) enters through one wrapper crate; deny.toml grows the wrappers it needs.
- libsignal (AGPL-3.0) and a home-grown ratchet were rejected (licence; unaudited crypto).
