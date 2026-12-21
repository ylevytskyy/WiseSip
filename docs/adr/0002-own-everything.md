# 0002 — WiseSip writes every layer itself, crypto and codecs included

## Context
The goal is a SIP video SDK built from the very bottom. The user chose to write not only the protocols (SIP, SDP, RTP/RTCP, jitter buffer, STUN/TURN/ICE, SRTP, DTLS) but also the cryptography (TLS 1.3, DTLS 1.2/1.3, AES-GCM/CTR, HMAC-SHA1/SHA-256, ECDHE, X.509) and the codecs (H.264 encoder and decoder, Opus, G.711).

## Decision
No third-party SIP, media, crypto or codec library in the core. Crypto and codecs are pluggable, so a third-party implementation can be added as a plugin, but WiseSip's own implementations are built in and are enough to run (ADR 0004). Platform hardware codecs (VideoToolbox, MediaCodec, Media Foundation, VA-API) are still allowed as an alternative to our own codecs, because they are OS services rather than libraries.

## Consequences
- Home-made crypto is the largest risk in the project: timing side channels and parser bugs that standard test vectors do not catch. **Recorded exception:** WiseSip is a commercial product. v1 ships with an audited third-party crypto plugin as the default. WiseSip's own crypto is built in and used by the MVP and internal builds; it becomes a customer default only after an independent audit of TLS, DTLS, SRTP and the primitives has passed.
- Writing our own H.264 and Opus codecs makes each one a project in its own right. H.264 is covered by patents: a patent-pool licence (Via LA) is a release blocker for a commercial product.
- Every primitive is tested against published vectors (NIST CAVP, Wycheproof, RFC test vectors) and fuzzed.

## Alternatives
- Own the protocols, use audited crypto (rustls/aws-lc-rs) and libopus/openh264: lost, because the user wants the full stack.

## Status
Accepted 2026-11-15.
