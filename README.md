<div align="center">

# WiseSip

**A video SIP SDK in Rust, built for intercom and calling apps.**
One Rust Core runs the whole call, from SIP signalling to H.264 video,
behind a single C ABI with native SDKs for Swift, Kotlin, .NET, Python and Expo.

[![Licence: AGPL-3.0 or commercial](https://img.shields.io/badge/licence-AGPL--3.0%20%7C%20commercial-blue)](#licence)

![The macOS demo calls the Expo sample on the iOS Simulator: the call rings, is answered, shows two-way video, is put on hold and hung up](docs/assets/wisesip-demo.gif)

<sub>The macOS demo (account 1001) calls the Expo sample on the iOS Simulator (account 1003) through the Docker test PBX, with synthetic camera and tone.</sub>

</div>

> **Status: pre-1.0.** Voice and video calls, several accounts and encrypted chat work today, tested against
> Asterisk. Calls can be encrypted ([SRTP](docs/srtp.md), off by default). [NAT traversal](docs/nat.md) is under way: STUN,
> ICE and TURN take calls through a router (tested with Linux ones), not yet in the SDKs for .NET and Python. The
> SDKs are built from this checkout rather than installed from a registry. See the [roadmap](#roadmap).

## Why WiseSip

- **The call stack is ours.** SIP parser, transactions, dialogs, digest auth, SDP offer/answer, RTP/RTCP, the jitter
  buffer and an H.264 encoder and decoder are written in Rust in this repository. No legacy C SIP stack to patch,
  audit or license around. The only third-party crypto sits behind plugin traits: rustls for TLS, RustCrypto
  and OpenSSL for encrypted media, and vodozemac for end-to-end encrypted chat. The rest are general-purpose runtime
  crates such as tokio.
- **One Core, every platform.** The same Core runs behind one C ABI ([`wisesip.h`](crates/wisesip-abi/include/wisesip.h)),
  so iOS, macOS, Android, .NET and Python apps get the same calls, the same events and the same fixes.
- **Native, idiomatic SDKs.** `async`/`await` and SwiftUI views on Apple platforms, coroutines and Compose on Android,
  tasks and `INotifyPropertyChanged` in .NET, `asyncio` and `numpy` in Python.
- **Testable without a person.** Synthetic camera pictures and test tones, a headless `wisesip` CLI and scripted demo
  apps let the `scripts/verify-*.sh` gates place real video calls through a real PBX.

## Features

- **Signalling:** SIP over UDP, TCP and TLS, digest authentication, registration, session timers.
- **Video:** our own H.264 Constrained Baseline encoder and decoder, RTCP PLI/FIR picture-loss recovery, camera on/off.
- **Voice:** G.711, DTMF (RFC 4733 telephone events), mute, hold and resume, call statistics.
- **Encrypted media:** SRTP for audio and video, with keys from SDES or DTLS, over TLS signalling; off, optional or
  required for each account ([details](docs/srtp.md)).
- **NAT traversal, in progress:** our own STUN, ICE and TURN client (over UDP, TCP and TLS) for voice and video, off
  by default, in the CLI and the C, Swift, Kotlin and Expo interfaces ([details](docs/nat.md)).
- **Chat:** text over SIP MESSAGE, with optional end-to-end encryption (Olm), in the Swift, Kotlin and Expo SDKs
  ([ADR 0010](docs/adr/0010-sip-messaging-and-e2e.md)).
- **Several accounts at once:** one `Phone` per account under an `Accounts` type, call waiting, and a Core audio
  Bridge that merges calls into a conference and splits them again ([details](docs/multi-account.md)).
- **System call UI and wake-up:** CallKit (`WiseSipCallKit`), Android Telecom (`wisesip-telecom`), and a push
  gateway that wakes the app through APNs and FCM ([docs/push.md](docs/push.md)).
- **Ready-made UI:** `WiseSipUI` (SwiftUI) and `wisesip-ui` (Jetpack Compose) call and incoming-call screens.

## Platforms

| Platform | SDK | Get it | Guide |
| --- | --- | --- | --- |
| iOS, macOS | Swift: `WiseSip`, `WiseSipUI`, `WiseSipCallKit`, `WiseSipPush` | Swift package in `platforms/swift` | [docs/swift-sdk.md](docs/swift-sdk.md) |
| Android | Kotlin: `wisesip`, `wisesip-ui`, `wisesip-telecom`, `wisesip-push` | Gradle modules, or `mavenLocal()` | [platforms/android](platforms/android/README.md) |
| .NET 10 | C#: `WiseSip`, `WiseSip.Windows` | local NuGet package | [platforms/dotnet](platforms/dotnet/README.md) |
| Python 3.11+ | `wisesip` (asyncio) | wheel built from this repository | [platforms/python](platforms/python/README.md) |
| React Native | Expo Module `wisesip-expo` (iOS and Android); samples: softphone and messenger | `platforms/expo/wisesip-expo` | [platforms/expo](platforms/expo/README.md) |
| macOS, Linux | `wisesip` CLI | `cargo build -p wisesip-cli` | [example in docs/tls.md](docs/tls.md) |

The SDKs are not published to public package registries yet: build them from this checkout.
`scripts/pack-sdks.sh` packs the Apple, Android, Expo and Python SDKs; the .NET package comes from `dotnet pack`
(see [platforms/dotnet](platforms/dotnet/README.md)). `WiseSip.Windows` has been tested with fake device drivers only.

## Try it

Needs macOS 14, Xcode with Swift 6, Rust stable and Docker.

```bash
scripts/run-pbx.sh                             # Asterisk test PBX in Docker, port 5070
scripts/run-macos-sample.sh --pair --auto-call # two macOS demo apps, 1001 and 1003, call each other
```

Two demo windows open; 1001 calls 1003, which answers by itself, with a synthetic camera picture and tone on both
sides, so no camera or microphone is needed.

To call the Expo sample on the iOS Simulator instead, as in the GIF above, follow the [demo runbook](docs/demo-runbook.md).

## Quickstart

**Swift** (iOS and macOS): register, call and answer with the SDK's own views.

```swift
import SwiftUI
import WiseSip
import WiseSipUI

struct PhoneView: View {
    @State private var phone: Phone?
    var body: some View {
        Button("Call 1003") { _ = try? phone?.startCall(to: "1003") }
            .sheet(item: Binding(get: { phone?.activeCall }, set: { _ in })) { CallView($0) }
            .sheet(item: Binding(get: { phone?.incomingCall }, set: { _ in })) { IncomingCallView($0) }
            .task {
                phone = try? await Phone.register(
                    .init(user: "1001", password: "test1001", domain: "127.0.0.1", port: 5070))
            }
    }
}
```

**Kotlin** (Android):

```kotlin
val phone = Phone.register(Account("1045", "secret", "pbx.example.com"), MediaOptions.Automatic, applicationContext)
phone.enableTelecom(this, TelecomConfig("My app"))
phone.enableIncomingCallUi(this, IncomingCallUiConfig(contentActivity = MainActivity::class.java))
val call = phone.startCall("9001")                 // or: phone.dial("9001"), which waits until it is connected
call.state.collect { /* Calling, Ringing, Active, Ended(end) */ }
CallScreen(call, phone)                            // in Compose: the picture, the state and the controls
phone.incomingCall.collect { it?.let { IncomingCallScreen(it) } }   // a call that rings here
call.answer(); call.hangUp()
phone.stop()                                       // unregisters
```

**C#** (.NET):

```csharp
using WiseSip;

await using Phone phone = await Phone.RegisterAsync(
    new Account("1001", "secret", "sip.example.com"), MediaOptions.Synthetic);
Call call = await phone.DialAsync("1002", video: false);      // returns when the far end answered
Console.WriteLine($"{call.Remote} is {call.State}");
await Task.Delay(TimeSpan.FromSeconds(5));
call.HangUp();
CallEnd end = await call.WaitEndedAsync();
Console.WriteLine($"ended: {end.Kind}");
```

**Python:**

```python
import asyncio
import numpy as np
from wisesip import Phone


async def main() -> None:
    async with Phone("1001", "secret", "pbx.example.com") as phone:
        call = await phone.dial("1002")  # returns when the call is answered
        tone = np.arange(8000)
        call.send_audio((8000 * np.sin(2 * np.pi * 440 * tone / 8000)).astype(np.int16), 8000)
        async for samples in call.audio:  # int16, 20 ms per array
            print(len(samples))
            break
        call.hang_up()
        print((await call.ended()).kind)


asyncio.run(main())
```

## Architecture

```mermaid
flowchart TB
    subgraph Apps
        A1[iOS / macOS app] --- A2[Android app] --- A3[.NET app] --- A4[Python service] --- A5[Expo app]
    end
    subgraph SDKs[Platform SDKs]
        S1[Swift] --- S2[Kotlin] --- S3[.NET] --- S4[Python] --- S5[Expo Module]
    end
    ABI["C ABI: wisesip-abi (wisesip.h), JNI: wisesip-jni"]
    subgraph Core[Rust Core]
        C1[wisesip-core: Phone, calls, Bridge] --> C2[wisesip-sip: SIP, transactions, dialogs, digest]
        C1 --> C3[wisesip-sdp: offer/answer]
        C1 --> C4[wisesip-rtp: RTP/RTCP, jitter buffer, DTMF]
        C1 --> C5[wisesip-h264 and wisesip-video]
        C1 --> C6[wisesip-audio: G.711, resampling]
        C1 --> C8[wisesip-ice: STUN, ICE, TURN]
        C9[wisesip-srtp-rustcrypto and wisesip-dtls: encrypted media] -->|plugins| C1
        C2 --> C7[wisesip-crypto and wisesip-tls-rustls]
    end
    Apps --> SDKs --> ABI --> Core
```

Design decisions are recorded in [`docs/adr/`](docs/adr/) and the vocabulary in [CONTEXT.md](CONTEXT.md).

## Build and test

```bash
cargo test --workspace   # the Core's tests
scripts/verify-mvp.sh    # the full gate: real video calls through the test PBX (needs Docker)
```

Each SDK and sample has its own gate in `scripts/verify-*.sh`; the call scenarios that the Swift, Kotlin, C# and Python SDKs all play
are in [conformance/](conformance/README.md) (its chat scenarios run on Swift and Kotlin only).

## Documentation

- [The Swift SDK](docs/swift-sdk.md)
- [Several accounts, in every SDK](docs/multi-account.md): accounts, the Bridge, hold, what is sent, devices, errors, limits
- [Upgrading](docs/upgrading.md)
- [SIP over TLS](docs/tls.md)
- [Encrypted media](docs/srtp.md): the settings, what they protect, limits, live checks
- [Calls through NAT](docs/nat.md): what STUN, ICE and TURN do today, how to try them, live checks
- [Demo apps](docs/macos-demo.md): the macOS demo, the .NET demo, the Expo sample on small screens
- [Demo runbook](docs/demo-runbook.md): a live call between the macOS demo and the Expo sample
- [Expo messenger](platforms/expo/messenger/README.md): end-to-end encrypted chats and calls on iOS, Android and the web
- [Push wake-up](docs/push.md)
- Per platform: [Android](platforms/android/README.md), [.NET](platforms/dotnet/README.md),
  [Python](platforms/python/README.md), [Expo](platforms/expo/README.md)

## Roadmap

Planned for v1:

- **NAT traversal** (under way, [what works today](docs/nat.md)): network changes during a call, and the settings in
  every SDK.
- **More codecs:** Opus; VP8 and H.265 later; hardware codecs (VideoToolbox, MediaCodec, Media Foundation, VA-API).
- **Call transfer:** blind and attended (REFER).
- **More platforms:** a Web SDK (wasm Core for signalling, browser WebRTC for media, [ADR 0003](docs/adr/0003-web-uses-browser-webrtc.md)),
  and Windows verified on real devices.
- **Interop:** FreeSWITCH and browsers (JsSIP). Tested today: Asterisk.
- **Packages:** SDKs published to Swift Package Manager, Maven, NuGet, PyPI and npm.

## Licence

WiseSip is available under the [GNU Affero General Public License v3.0](LICENSE), or under a commercial licence for
closed-source and server-side use: an app or device firmware that ships WiseSip without publishing its own source, or a
service that runs it over a network without publishing its source, needs the commercial licence. Contributors sign a
CLA. See [ADR 0006](docs/adr/0006-dual-licence-agpl.md).
