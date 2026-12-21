# Demo apps

The macOS demo, the .NET demo and the Expo sample. For a live call between the macOS demo and the Expo sample, follow the [demo runbook](demo-runbook.md). Back to the [README](../README.md).

## Run the macOS sample

A SwiftUI video phone on the Core: `platforms/swift` holds the Swift Platform SDK (`WiseSip`, with its views in
`WiseSipUI`) and the app (`WiseSipDemo`); the Core is linked as an XCFramework through the C ABI of
`crates/wisesip-abi`.
Needs macOS 14, Xcode's Swift 6 toolchain, Rust stable and, for calls, a SIP server: the Docker
Asterisk of this repository listens on port 5070 (`scripts/run-pbx.sh`).

```bash
scripts/run-macos-sample.sh
```

builds the Core and the app, signs it ad hoc and opens it. Enter an account (the test PBX has `1001`
/ `test1001` and `1003` / `test1003`; `1002` is its WebRTC endpoint and cannot be used here), server
`127.0.0.1`, port `5070`, and press Register. The password is kept in the Keychain, the other fields in
the app's preferences. The first call with the real camera and microphone asks for both permissions;
"Test pattern" sends a test pattern and a tone instead and asks for nothing.

The window has three parts. Left: the account, the source switch, the dialer (its keys send tones
during a call) and the calls of this session, each a click away from calling again. Middle: the far
end's picture with the call's buttons (mute, video, hold, keypad, end) and your own picture; a call
that rings takes the whole window. Right: the running call's rates as charts, its counters, and every
event the phone reported. After a call, "Report" shows all the counters the Core kept of it. The Call
menu has a key for each command (⌘D video call, ⇧⌘D audio call, ⇧⌘M mute, ⇧⌘V video, ⇧⌘H hold,
⌘. hang up).

`--script` makes the app act by itself, for a demonstration or a capture of a state:

```bash
scripts/run-macos-sample.sh --synthetic -- --user 1001 --password test1001 --server 127.0.0.1 \
  --port 5070 --auto-register --script "wait=3,call=1003,wait=8,digits=42#,hold,wait=3,resume,wait=3,hang-up"
```

Its steps are `wait=<seconds>`, `call=<target>`, `call-audio=<target>`, `answer`, `answer-audio`,
`decline`, `hold`, `resume`, `mute`, `unmute`, `camera-off`, `camera-on`, `digits=<digits>`, `hang-up`. With several accounts
(below) a step can name its account: `call-from=<user>:<target>`, `call-audio-from=<user>:<target>`, `answer=<user>`,
`hold=<user>`, `resume=<user>`, `hang-up=<user>`, `split=<user>`; and `merge`, `wait-calls=<n>` (waits up to 30 s until n accounts
have a call), `screenshot`.

```bash
scripts/run-macos-sample.sh --pair --auto-call
```

opens two instances with synthetic sources that register as 1001 and 1003 and call each other.

### Several accounts in the demo

The demo registers several accounts at once, each on its own `Phone` of one `Accounts` (see [Several accounts, in every SDK](multi-account.md)).

- In the account editor (⌘,) each profile has a **Register** switch. It cannot be switched off during a call on that account.
  The dialer shows **Call from** when two or more accounts are on.
- **Calls** lists every call with its account, the far end and what the Bridge does with it: *Private*, *On hold*,
  *In conference*, or still dialling or ringing. Each row has its buttons (hold or resume, split, hang up, answer or decline),
  and **Merge calls** (⇧⌘G) puts every active call into one conference. A call that comes in names the account it rings on.
- With two or more calls with video, the stage shows a tile for each far end, with its caller and account; the call that has
  the focus is marked, and held calls and audio calls show the avatar.
- `--account <user>:<password>` (repeatable) adds an account to the launch; the server, port and transport are those of
  `--server`, `--port` and `--transport`, and `--user` and `--password` name the first one. `--auto-answer` answers by itself.

```bash
scripts/run-macos-sample.sh --synthetic -- --server 127.0.0.1 --port 5070 --user 1171 --password test1171 \
  --account 1172:test1172 --auto-register --auto-answer --script wait-calls=2,merge
```

registers 1171 and 1172 of the test PBX, answers, and merges the two calls as soon as both have come in. The calls have to
come from other phones: the gate below starts `wisesip call 1171 --user 1173 --password test1173 --domain 127.0.0.1 --port 5070`
and one from 1174 to 1172.

### Check the macOS sample

```bash
scripts/verify-macos-sample.sh
```

is the sample's gate: stages `core`, `abi`, `swift`, `app` and `multi`. `app` and `multi` need the PBX; `swift` runs the SDK's
tests under the test proxy. Those SDK tests open no real microphone, speaker, audio session or camera unless you set
`WISESIP_TEST_REAL_DEVICES=1` yourself (a script never does). `app` and `multi` run the demo itself, which plays the
call's synthetic audio through the real speaker (`--silent` mutes only the ringing). `multi` has one app hold 1171 and 1172 while 1173 and 1174
call them, merges the two calls, and passes when both accounts are registered, the app reports both calls in the
conference, and in the merged span 1173's recording has 1174's 800 Hz tone and not its own 600 Hz, and 1174's the mirror image.
It keeps `.logs/multi-account/demo-merged-app.png` (the app's own drawing of its window) and, if the terminal has the Screen
Recording permission, `demo-merged-window.png`; it exits 2 when 1171 to 1174 are not all on the PBX or hold a contact or a
channel from an earlier run. The gate proves calls with synthetic media only; the camera and microphone path needs a person.

## Run the .NET demo

An Avalonia desktop app that mirrors the Expo sample, on the `WiseSip` .NET SDK (`platforms/dotnet/samples/Demo`). Needs the .NET 10 SDK.

```bash
scripts/run-dotnet-demo.sh --simulated    # no PBX needed
scripts/verify-dotnet-demo.sh             # its gate
```

Launch arguments, Windows and the tests: `platforms/dotnet/samples/README.md`.

## Expo sample on small screens

[`docs/small-screen-ui.md`](small-screen-ui.md) lists the UI/UX problems of the Expo sample (`platforms/expo/wise_sip_demo`) on
an iPhone 13 mini (375×812 pt): portrait and landscape, English, Ukrainian and Polish, dark theme and the largest Dynamic
Type size, with screenshots and the commands to capture them again.
