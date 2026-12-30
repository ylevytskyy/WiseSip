# WiseSip Expo samples

`platforms/expo` holds the Expo (React Native) samples, the same two as the Swift platform's, plus the Expo Module they call the SDK through.

| Folder | What it is |
| --- | --- |
| `wise_sip_demo/` | The softphone: looks and behaves like the macOS demo (`platforms/swift/Examples/WiseSipDemo`). Expo SDK 58, TypeScript, one screen with overlays. Runs on iOS, Android and the web. This README is mostly about it. |
| `messenger/` | The messenger: a port of the Swift Messenger (`platforms/swift/Examples/Messenger`), with chats with end-to-end encrypted text over TLS, calls, history and settings. See [messenger/README.md](messenger/README.md). |
| `wisesip-expo/` | The Expo Module: Swift over the `WiseSip` SDK on iOS, Kotlin over `:wisesip` on Android, one JavaScript API, native video views. Transports UDP, TCP and TLS (with a CA file); encrypted media over TLS (`mediaEncryption`, `keyExchange`: [Encrypted media](../../docs/srtp.md)); calls through routers and TURN servers (`ice`, `iceServers`, `setIceServers`, and `audioPath` and `videoPath` of a call: [Calls through NAT](../../docs/nat.md#from-swift-kotlin-and-expo)); calls that go on when the device changes its network (`followsNetworkChanges`: [When the phone changes networks](../../docs/nat.md#when-the-phone-changes-networks)); messaging and end-to-end text (`WiseSipMessaging`: `addWithEndToEnd`, `sendText`, `acceptIdentity`, `rejectIdentity`, `safetyNumber`, `forgetEndToEnd`; events `{ type: 'message' }`). The end-to-end key and state are kept natively: the Keychain on iOS, a Keystore-wrapped file on Android. `WiseSipVideoView` takes `scaling`: `fill` (default) or `fit`. |

Spec and plan: `specs/expo-sample/spec.md`, `specs/expo-sample/plan.md`.

## How it maps to the macOS demo

- `WiseSipDemoKit` (call board, history, peer, phone status, stats history, account policy, account store, launch script) and `PhoneModel` are ported to TypeScript (`wise_sip_demo/src/kit`, `wise_sip_demo/src/model`), with the `WiseSipDemoKitTests` cases. One copy of the logic serves every platform.
- Design tokens, palette and components are ported one for one (`wise_sip_demo/src/design`); strings are the demo's (en, uk, pl).
- Window 1000 pt wide or more: the three panes (sidebar 272, stage, inspector 288). Narrower: the stage fills the screen and the same two buttons open the sidebar and the inspector as panels.
- Menu commands: everything is in the UI; Appearance and Language are in the sidebar's "..." menu. The web has the demo's keyboard shortcuts.
- iOS and Android: real calls through the native module. The web runs a simulated phone (no Web SDK exists yet), which also backs the unit tests.
- Icons are SF Symbols on iOS and mapped Material Symbols elsewhere; type is the system font of each platform.

## Run

Prerequisites: `npm install` in `wise_sip_demo/` and `wisesip-expo/`; for real calls the PBX (`scripts/run-pbx.sh`, container `wisesip-asterisk`, port 5070).

```
scripts/run-expo-sample.sh --web
scripts/run-expo-sample.sh --ios
scripts/run-expo-sample.sh --android
scripts/run-expo-sample.sh --ios -- 'accounts=1001:test1001&server=127.0.0.1&port=5070&transport=udp&synthetic=1&auto-register=1&script=wait=4,call=1003'
```

- **web**: exports the app and serves it on `127.0.0.1:8099` (`WISESIP_WEB_PORT`). No PBX needed.
- **iOS**: debug build on the project's own simulator (`ws-sim wise-sip`) with Metro on port 8191 (`WISESIP_METRO_PORT`); the first run builds `WiseSipCore.xcframework` (iOS slices) when missing and the app (once per simulator; `WISESIP_EXPO_REBUILD=1` builds again). This is a development build, not Expo Go. For a standalone Release build without the automation flag, use `scripts/demo-expo-sample.sh --ios --release` (see `docs/demo-runbook.md`).
- **Android**: release APK on an emulator, never a phone (`scripts/android-emulator.sh` starts one when no device is attached; `WISESIP_ANDROID_SERIAL` or `ANDROID_SERIAL` picks one; with only a phone attached it stops with exit 2, as the APK carries the automation flag); builds the Android core (`scripts/build-android-core.sh`) when the JNI libraries are missing. The emulator reaches the PBX at `10.0.2.2`.
- Far end for a real call: the macOS demo as 1003 (iOS) or 1013 (Android) with `--auto-answer` (`scripts/run-macos-sample.sh --pair`, or its `.app` started by hand). Accounts: 1001/1003 and 1011/1013, passwords `test<number>`.

## Launch steps

The macOS demo's `--script` steps and options are accepted as a URL query. Native: a deep link `wisesip://launch?<query>` (iOS also takes each name as a launch argument `-name value`); web: `/?<query>`.

**Security: native builds honour launch steps only when they are development or automation builds.** A link can carry accounts with passwords, a PBX address, `auto-answer` (microphone and camera) and a script that dials, and any app or web page can open `wisesip://`. So a native build reads the link and the launch arguments only when it is a development build (`__DEV__`, such as the iOS debug build) or was made with the build-time flag `EXPO_PUBLIC_WISESIP_AUTOMATION=1`; in every other build they are ignored and the app starts on its saved accounts. `scripts/run-expo-sample.sh`, `scripts/verify-expo-sample.sh` and `scripts/verify-ios-device.sh` are the only places that set the flag (the first two build the Android release APK with it, the last a signed iOS Release build for the test iPhone, which it ends and uninstalls from the phone at exit unless `WISESIP_IOS_KEEP_APP=1` is set; then uninstall it yourself); never set it for a build you give to users. The app never logs the link, the launch arguments or a password. Note that Android's own system log may still record the intent of a link that opens the app; do not put a real password in a link. The web build is a simulated phone and reads its address as before.

| Key | Meaning |
| --- | --- |
| `accounts` | `user:password`, several separated by commas |
| `server`, `port`, `transport` | PBX address, port, `udp` or `tcp` |
| `synthetic`, `silent`, `auto-register`, `auto-answer` | `1` turns it on |
| `tone-hz` | the microphone plays a tone of this many hertz (1 to 24000) in place of the microphone or the synthetic 440 Hz |
| `script` | steps separated by commas: `wait=2`, `call=1003`, `call-audio=1003`, `answer`, `answer-audio`, `decline`, `hold`, `resume`, `mute`, `unmute`, `camera-off`, `camera-on`, `digits=12#`, `hang-up`, `call-from=1171:1173`, `answer=<user>`, `hold=<user>`, `resume=<user>`, `hang-up=<user>`, `split=<user>`, `merge`, `wait-calls=2`, `screenshot` |
| `theme`, `lang` | `light`/`dark`; `en`/`uk`/`pl` (web) |
| `capture=flat` | web: draw without glass and material surfaces, as the macOS in-app capture does |
| `clock`, `preview`, `profiles`, `editor=1`, `incoming=<user>:<seconds>` | web: the simulated phone's states for the look tests (`wise_sip_demo/src/model/web.ts`) |

In an automation or development build the app logs `EXPO_CALL decoded=<n> audio_frames=<m>` once per call when it has received media (30 pictures decoded, 100 audio packets received), and `EXPO_VIDEO frames=<n>` about once a second: the pictures the native remote video view has drawn. What the far end received (the app's own sending) is read from the far end's log, not from the app.

## Look harness

`verify/e2e` drives the web build at 1180x760 into each macOS state with Playwright and compares it with the reference picture (pixelmatch, at most 2% difference per picture; times, counters, video and chart lines masked). References are the macOS demo's own pictures in `specs/expo-sample/reference/`; the web build uses `capture=flat` because the in-app references have no glass. Diff images go to `.logs/expo-sample/`. Recapture the references from the current demo with `scripts/capture-macos-references.sh` (without `--in-app` it needs an unlocked screen and Screen Recording permission, and then holds the real glass and video).

## Verify

`scripts/verify-expo-sample.sh [--allow-skip] [logic] [look-web] [ios-call] [android-call] [core-untouched]` runs the stages (default all) and logs each to `.logs/expo-sample/verify-<stage>.log`. The PBX must be up for the two call stages. Set `WISESIP_MACOS_APP` to use another macOS demo `.app`.

- `logic`: the unit tests, `tsc`, `npm run lint` (no warnings allowed: `--max-warnings 0`) and the Kotlin JUnit tests; they build through `wise_sip_demo/android`, and without it the stage fails unless `--allow-skip` is given (then it prints SKIP).
- A call stage asserts: the app's `EXPO_CALL` counters and `EXPO_VIDEO frames >= 30`; the far end's log shows the call answered and, at the hang-up (the app hangs up 15 s after the call is up), `video_frames_decoded >= 30` and `rtp_received >= 100`, which is the media the app sent; the call screenshot shows the test pattern and the idle screenshot does not (`verify/scripts/check-test-pattern.js`: the share of saturated colourful pixels in the middle 60% of the screen, at least 25%).
- Not asserted: what the sound is, and that the audio the far end got is the tone.

## Known gaps

- No iPad runtime here (the only iOS runtime offers "iPhone Duo"), so the three-pane layout and the iPad comparison are checked on the web only.
- iOS hardware-keyboard shortcuts: React Native 0.88 has no key events on iOS; they need a native `UIKeyCommand` module. The web has them.
- Android: the real camera preview needs an SDK API that is internal today.
- Android and the web use Material Symbols, not SF Symbols, and Roboto/the web font stack, so those look different from the Mac by design.
- The web has no real calls (no Web SDK).
- Not provable by script: the real camera, microphone and speaker on a device, and how it looks next to the Mac app by eye.
