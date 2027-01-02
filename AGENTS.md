# AGENTS.md — wise-sip · WiseSip: video SIP SDK in Rust, from the sockets up

Instructions for any coding agent working in this repo, in any harness. This is the project
layer; the shared engineering core and task pipeline live in the workspace library.
Precedence: direct user instruction > this file > the shared core.

## Shared core
Shared engineering core and task pipeline: `../../../agents/CORE.md`, `../../../agents/pipeline.md`
— for a harness without its own process layer. A harness that has one uses it; this file
is project facts only.

## Stack & tooling
- Core: Cargo workspace `crates/wisesip-*` (SIP, SDP, RTP, STUN, TURN and ICE in `wisesip-ice`, H.264, audio, crypto, C ABI, JNI,
  gateway, CLI); stable toolchain with clippy + rustfmt (`rust-toolchain.toml`); `cargo-deny`
  policy in `deny.toml`.
- Platform SDKs over the C ABI: `platforms/swift` (SwiftPM + `WiseSipCore.xcframework`),
  `platforms/android` (Gradle), `platforms/expo` (Expo Module + samples `wise_sip_demo` and `messenger`), `platforms/python` (uv), `platforms/dotnet`.
- Read `CONTEXT.md` (glossary + decisions) and `docs/adr/` before design work; use its terms
  (Core, Platform SDK, Phone, Feed, Tap, Plugin).

## Commands
- Test the Core: `cargo test --workspace --release` (2027-01-02: 2,364 passed, 16 ignored); it needs the H.264 streams and JM (`scripts/h264/`)
- What a pull request checks: `scripts/check-core.sh [fmt|lint|deps|tests]`, without the tests that read those streams
  (`scripts/core-tests-left-out.txt`: a new test of that kind is added there by its name), and
  `scripts/check-sdk.sh swift|kotlin|dotnet|python`: the SDK's tests on the test proxy, every scenario file of its runner played
- Full MVP gate: `scripts/verify-mvp.sh`; other gates `scripts/verify-*.sh` (SDKs, macOS sample,
  Linux, Python, gateway image)
- Live NAT and ICE checks, in Docker networks of their own: `scripts/verify-nat.sh <stage>...` (`docs/nat.md`)
- Test PBX (Docker Asterisk on port 5070): `scripts/run-pbx.sh`
- macOS demo: `scripts/run-macos-sample.sh` (`--pair --auto-call` for two instances);
  its gate `scripts/verify-macos-sample.sh` needs the PBX
- .NET demo (Avalonia, `platforms/dotnet/samples`): `scripts/run-dotnet-demo.sh [--simulated]`; its gate
  `scripts/verify-dotnet-demo.sh`; see `platforms/dotnet/samples/README.md`
- Expo messenger: `scripts/run-expo-messenger.sh --web|--ios|--android`; its gate `scripts/verify-expo-messenger.sh`
  (live, restart, release and shots stages need the PBX, an unlocked screen and, for Android, a booted emulator; it never
  touches a physical phone); see `platforms/expo/messenger/README.md`
- Customer demo: `docs/demo-runbook.md`; Expo sample without automation `scripts/demo-expo-sample.sh --ios|--android`
  (`scripts/run-expo-sample.sh` is the scripted path for `scripts/verify-expo-sample.sh`)
- Platform builds: `scripts/build-apple-xcframework.sh`, `scripts/build-android-core.sh`,
  `scripts/build-python-sdk.sh`

## Repo layout & gotchas
- Every SIP, media, crypto and codec layer is ours; no Baresip, libre or PJSIP (ADR 0002).
  Practical crates (tokio, serde, tracing) are allowed (ADR 0004).
- Test PBX accounts `1001`/`test1001` and `1003`/`test1003`; `1002` is WebRTC-only.
  The messengers use `1221`–`1224` (`test<n>`) over TLS on port 5071 (CA `docker/asterisk/tls/ca.pem`, git-ignored).
- `.github/workflows/windows.yml` was written on a Mac; a run on GitHub is the only proof of the Windows parts. It starts
  on every pull request, on `main`, and by hand for a branch without one (`gh workflow run windows.yml --ref <branch>`).
- Push gateway secrets (APNs `.p8`, FCM) go into `docker/gateway/secrets/`, which is gitignored
  (`docs/push.md`).
- The Expo sample (`platforms/expo/wise_sip_demo`) must have every feature of the macOS demo (`platforms/swift/Examples/WiseSipDemo`): a gap is a bug, not scope creep. Change Expo first or both. Making Expo the primary sample is undecided: ask before restructuring docs or scripts around it.
- The feature target is `../../SipSdk` (workspace id `sipsdk`), rebuilt without third-party stacks.

## Delivery
- Git: base branch and diff base `origin/main` (public repo `ylevytskyy/WiseSip`); work on a feature branch and merge into `main` through a PR, never commit to `main` directly
- CI on every pull request: `.github/workflows/core.yml` (the Core on Linux), `sdks.yml` (the Swift, Kotlin, .NET and Python SDKs), `windows.yml` (the Core's C ABI,
  the .NET SDK and the .NET demo on Windows). `main` refuses a merge until all ten jobs are green; its rule names them, so a renamed job needs a new rule
- Release: unknown (no publishing config found)
- Deploy target: push gateway Docker image (`docker/gateway`, `scripts/verify-gateway-image.sh`), host unknown; SDKs not published
- Environments: local Docker test PBX (`docker/asterisk`); others unknown
- Secrets location: `docker/gateway/secrets/` (gitignored), filled per `docs/push.md`
- Monitoring: unknown (none found)
