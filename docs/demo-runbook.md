# Customer demo runbook

A live audio/video call between the macOS demo and the Expo sample, both registered with a SIP server.
Run every command from the repository root.

## 1. SIP server

- **Test PBX:** `scripts/run-pbx.sh` starts Asterisk in Docker on port **5070** (UDP and TCP). Accounts:
  `1001` / `test1001` and `1003` / `test1003`.
- **Customer server:** have two accounts with their server address, port and transport ready.
- The server address each app uses:
  - **Mac and iOS Simulator only:** `127.0.0.1` in both apps.
  - **A physical phone in the call:** the Mac's LAN IP (`ipconfig getifaddr en0`) in every app, the Mac's too, with
    the phone on the same Wi-Fi.
  - **Android emulator:** `10.0.2.2`.

## 2. Native SDKs

`scripts/build-apple-xcframework.sh` builds the Core for macOS, iOS devices and the iOS Simulator; run it once and again
after Core changes. For Android, also run `scripts/build-android-core.sh`. To run the samples outside this repository,
`scripts/pack-sdks.sh` writes the packed SDKs to `dist/`.

## 3. macOS demo (first phone)

Open `platforms/swift/Examples/WiseSipDemo/WiseSipDemo.xcodeproj` in Xcode and press ⌘R. You can also run
`scripts/run-macos-sample.sh`. The app starts with no account: add one (`1001` / `test1001`, server from step 1,
port `5070`, UDP) and register. Allow camera and microphone when macOS asks.

## 4. Expo sample (second phone)

```bash
scripts/demo-expo-sample.sh --ios                          # iOS Simulator
scripts/demo-expo-sample.sh --ios --device "<iPhone name>" --release   # physical iPhone
scripts/demo-expo-sample.sh --android --release            # Android emulator or phone
```

The script builds whatever is missing (the Core slices and the sample's `node_modules`) and then runs `expo run`. With
`--device` and no name, Expo asks which device to use. A debug build loads its JavaScript from Metro on the Mac, so use
`--release` on a phone. The app starts empty: add `1003` / `test1003` with the server from step 1 and register.
Allow camera and microphone.

The build never sets `EXPO_PUBLIC_WISESIP_AUTOMATION`, so a `--release` build ignores deep links and launch arguments
(a debug build still honours them).
`scripts/run-expo-sample.sh` is the scripted path used by `scripts/verify-expo-sample.sh`. Don't use it for demos.

## 5. The call

1. Both apps show their account as registered.
2. On the Mac, dial `1003` and start a video call; answer on the phone.
3. Show two-way video and audio, hold and resume, the DTMF keypad, then hang up.

## If something fails

- **Doesn't register:** check that the PBX container is healthy (`docker ps`), that the server address matches step 1,
  and that port 5070 is reachable from the phone (same Wi-Fi, Mac firewall).
- **Registered but no audio:** run `docker restart wisesip-asterisk` (Docker's UDP forwards go stale), then register both
  apps again.
- **iPhone build fails at signing:** set your team in Xcode (`platforms/expo/wise_sip_demo/ios`) or in
  `ios.appleTeamId` in `platforms/expo/wise_sip_demo/app.json`.
- **Intel Macs:** the iOS Simulator isn't supported, because there is no x86_64 Simulator slice.
