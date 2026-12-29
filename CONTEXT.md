# WiseSip — Context

## Glossary

- **Core**: the Rust library that does all SIP, SDP, media transport, crypto and codec work. Platform-neutral.
  _Avoid_: engine, stack.
- **Platform SDK**: the native, idiomatic API for one platform (Swift, Kotlin, C#, C++, JS/TS) over the Core.
  _Avoid_: wrapper, binding (a binding is only the generated FFI layer inside a Platform SDK).
- **Platform Driver**: platform code the Core calls for things only the OS provides: camera, microphone/speaker, hardware codec, video rendering.
- **Phone**: the Core's interactive entry point: one registration that makes and answers calls on command, one call at a time, and tells what happens as events. The CLI's scripted calls and the Phone run the same call loops.
  _Avoid_: user agent, softphone (the app is the softphone).
- **Account Profile**: a saved SIP account configuration (label, credentials, server, port, transport, optional outbound proxy, and auto-register preference) in the sample app; each profile can be registered at the same time as others.
  _Avoid_: identity, credential set.
- **Accounts**: the Platform SDK type that holds several Phones, one per SIP account, registered at the same time; it dials from a chosen account, delivers every Phone's events tagged with their account, and owns the Bridge.
  _Avoid_: line, multi-phone, identity.
- **Bridge**: the Core's single audio mixer for concurrent calls. It owns the device microphone and speaker for all Phones; each call is either private (only it is connected to you; any other call is on hold) or merged (in the conference: each far end hears you and every other merged call, and you hear all of them). Video is never mixed.
  _Avoid_: mixer (the Bridge's internal part), conference server.
- **Demo app**: a sample app that mirrors the Expo sample's screens and behaviour on one platform (the macOS demo, the Expo sample, the .NET demo). The .NET demo replaced the WinUI Quickstart.
  _Avoid_: quickstart (no longer exists for .NET), showcase.
- **Simulated phone**: the scripted stand-in for the Platform SDK that a demo app runs on for its screens and tests, without a PBX.
  _Avoid_: mock phone, fake SDK.
- **Merge / Split**: put chosen calls into the Bridge's conference / take one back out to a private call.
- **Feed**: where live media enters a call: an audio feed is a short queue of captured samples, a video feed holds the newest captured picture.
- **Tap**: where live media leaves a call: a callable that is given each received audio frame or decoded picture.
  _Avoid_: sink (a sink is the CLI's file or null output), renderer.
- **Plugin**: a replaceable implementation of a crypto or codec interface. WiseSip's own implementations are the built-in plugins; third-party ones are optional.
  _Avoid_: extension, provider.
- **MVP**: the first end-to-end build. It runs on built-in plugins only, with no external crypto or codec library. A headless `wisesip` CLI on macOS and Linux registers over UDP/TCP with digest auth and makes and answers video calls: our own H.264 Constrained Baseline encoder and decoder, G.711 audio, RTP/RTCP with PLI/FIR, a jitter buffer, DTMF, hold, and synthetic camera frames.
- **v1**: the first commercial release. It covers all six platforms (iOS, Android, macOS, Windows, Linux, Web), ships an audited third-party crypto plugin by default, and is blocked on the H.264 licence (ADR 0002).

## Decided

- Language: Rust (ADR 0001).
- Depth: every layer is ours, crypto and codecs included (ADR 0002).
- Purpose: commercial product.
- v1 platforms: all six together.
- Web media: wasm Core for signalling, browser WebRTC for media (ADR 0003).
- Dependencies: practical crates (tokio, serde, tracing) allowed; crypto and codecs pluggable; MVP runs on built-in plugins only (ADR 0004).
- Crypto audit: v1 defaults to an audited third-party crypto plugin; our own crypto becomes the default only after its own audit (ADR 0002). What signs STUN and TURN messages is an exception (ADR 0012).
- FFI: one C ABI (`wisesip-abi`) for every platform (ADR 0007).
- Plugins: chosen at compile time, as Rust crates implementing Core traits (ADR 0004).
- Team: the user leads, AI agents implement in test-first slices with independent review; no deadline, milestones ordered by risk.
- Licence: AGPL-3.0 plus commercial; CLA for contributors; permissive dependencies only (ADR 0006).
- MVP interop: video calls through the Docker Asterisk, WiseSip to WiseSip and WiseSip to SipSdk's `sip_cli` (baresip), each end decoding the other's video. FreeSWITCH and browser (JsSIP) interop wait for v1.

- Media encryption: SRTP and DTLS-SRTP come only from plugins on third-party crypto (ADR 0011).
- NAT traversal: our own ICE, STUN and TURN, off by default, with our own HMAC-SHA1 for their messages, never for media; the relay comes last (ADR 0012).
- Several accounts: one Phone per account under an Accounts type, a Core Bridge for concurrent-call audio, calls merged only on request, video one-to-one (ADR 0008; spec `specs/multi-account/spec.md`).

- .NET demo: Avalonia, replaces the Quickstart (ADR 0009; spec `specs/dotnet-demo/spec.md`).

## Open

- Beyond Asterisk, FreeSWITCH and browsers, what else is in the v1 interop matrix?
- What comes after NAT traversal (a call that moves to another network is its last part: `docs/nat.md`), and in what order (Opus, call transfer, Web SDK)?
