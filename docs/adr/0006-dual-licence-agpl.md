# 0006 — Dual licence: AGPL-3.0 plus a commercial licence

## Context
WiseSip is a commercial product (ADR 0002) and needs a revenue model and a trust story for home-made crypto.

## Decision
WiseSip is published under AGPL-3.0 and sold under a commercial licence for closed-source and server-side use. Every contributor signs a CLA that lets us relicense their work. Every dependency must be permissive (MIT, Apache-2.0, BSD, ISC, Zlib); copyleft dependencies are refused, because they would block the commercial licence.

## Consequences
- The source is public, so anyone can read, audit and fork it.
- AGPL's network clause makes server-side users (gateways, contact centres, SaaS) commercial buyers too.
- App Store distribution of AGPL code is problematic, so iOS customers in practice need the commercial licence.
- CI must enforce the dependency licence allowlist.

## Alternatives
- Proprietary binary SDK: lost; the user preferred an open model.
- GPL-3.0: lost, because server-side users would never need to buy.

## Status
Accepted 2026-11-15.

## Amendment 2026-11-22 (decision F9 (a), by the user's instruction "go with your recommendations")
The push sender (`push-sender/`, its own Cargo workspace, never linked into the Core or an SDK) also allows CDLA-Permissive-2.0, the licence of `webpki-root-certs`' list of root certificates, which `reqwest`'s rustls support pulls in. It is permissive and has no copyleft term. Its own `push-sender/deny.toml` carries it; the root `deny.toml` is unchanged.
