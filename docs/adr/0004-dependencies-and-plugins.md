# 0004 — Practical crates are allowed; crypto and codecs are pluggable

The Core may use practical general-purpose crates (for example `tokio`, `serde`, `tracing`); "own everything" (ADR 0002) covers the protocol, crypto and codec layers, not the runtime plumbing. Crypto and codecs sit behind plugin interfaces, so a third-party implementation (for example an audited TLS library, libopus, openh264) can replace ours, but the MVP must run end to end on WiseSip's own implementations with no plugin installed. A zero-dependency core lost because writing our own async runtime, serialization and logging adds months and no SIP or video capability.

Plugins are chosen at compile time: Rust crates implementing Core traits (crypto provider, video codec, audio codec), selected by Cargo features or at construction. A runtime-loaded C plugin ABI lost because iOS does not allow loading unsigned code at runtime, and a stable plugin ABI would need its own versioning and security.
