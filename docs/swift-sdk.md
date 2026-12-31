# The Swift SDK

The `WiseSip` Swift package for iOS and macOS. Back to the [README](../README.md). The rules shared by every SDK (several accounts, hold, what is sent, devices, errors, limits) are in [Several accounts, in every SDK](multi-account.md).

Add `platforms/swift` as a package (products `WiseSip` and `WiseSipUI`; build the Core first with
`scripts/build-apple-xcframework.sh`). A phone that registers, calls and answers with the SDK's views:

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
            .task { phone = try? await Phone.register(.init(user: "1001", password: "test1001", domain: "127.0.0.1", port: 5070)) }
    }
}
```

Call `await phone.stop()` before the app quits, so the Core hangs up and unregisters, and note that `.automatic` media
(the default) needs `NSCameraUsageDescription` and `NSMicrophoneUsageDescription` in the app's Info.plist and, in a
sandboxed app, the camera and audio-input entitlements.

`CallView` and `IncomingCallView` show the user part of the far end's address (`1003` for `sip:1003@127.0.0.1`). Pass
`name:` to show your own name for that person: `CallView(call, name: "Sam")`.

`platforms/swift/Examples/WiseSipDemo` is a full macOS app on this API; `scripts/run-macos-sample.sh --pair --auto-call`
opens two of it that call each other through the PBX.

## Several accounts

`Accounts` holds one `Phone` for each account and one audio Bridge under them (what that means, and the errors, are in
[Several accounts, in every SDK](multi-account.md)). It is `@MainActor` like `Phone`; `events` is an `AsyncStream` of
`Accounts.Event` (registration, incoming, call, mode, message), each with its account.

```swift
import WiseSip

@MainActor
func twoAccounts() async throws {
    let accounts = try Accounts()
    do {
        let one = Phone.Account(user: "1001", password: "secret", domain: "pbx.example.com")
        let two = Phone.Account(user: "1002", password: "secret", domain: "pbx.example.com")
        for account in [one, two] {
            let phone = try accounts.add(account)
            while phone.registration == .registering { try await Task.sleep(for: .milliseconds(100)) }
            guard case .registered = phone.registration else { throw PhoneError.notRegistered }
        }
        let first = try await accounts.dial(from: one, to: "2001")   // returns when it is answered
        let second = try await accounts.dial(from: two, to: "2002")  // answering the second holds the first
        try accounts.focus(first)                // the first is heard again, the second is held
        try first.hold()
        try first.resume()
        try accounts.merge([first, second])      // one conference
        try accounts.split(second)               // the second alone again, the first is held
        try second.hangUp()
    } catch {
        await accounts.stop()                    // whatever failed: hang up what is up, unregister
        throw error
    }
    if let refused = await accounts.stop() { print("the Bridge would not stop: \(refused)") }
}
```

`add` returns at once: the registration arrives as an event and in `phone.registration`. A refused command throws a
`PhoneError`; `stop()` returns the Bridge's refusal, if there was one. Whatever fails, `stop()` must still run, as in the `catch`
above: a dropped `Accounts` stops its devices but only stops its phones later, in the background (and not at all if the process
exits first or something still holds a phone), so the calls would stay up.

`dial` waits until the call is answered, and **cancelling the task that waits does not hang the call up**: it goes on, and an
answer later opens the devices. Where you may cancel, use `startCall` and hang up yourself:

```swift
let call = try accounts.startCall(from: one, to: "2001")
do { try await call.connected() } catch { try? call.hangUp(); throw error }
```

- **Await `accounts.stop()` before the app exits.** It stops every phone, then the Bridge, and unregisters.
- **A dropped `Accounts`** stops its devices (microphone, speaker, camera) at once and ends `events`; its phones and Bridge are
  stopped in the background, once nothing else holds them. That gives no result and no order with what follows, so a
  process that exits right after the drop does not unregister. A phone, a call or a stream that you keep holds its native
  phone running until you let it go. A device (microphone, speaker or camera) whose start is still under way when its owner
  goes away is stopped when the start returns. **Keep the `Accounts` for as long as you want its calls**, not only a `Call` or a
  `Phone` of it: its devices go with it.
- **A dropped plain `Phone`** (one not made by an `Accounts`) takes nothing more from its microphone and camera and ends
  `incomingCalls` at once; its devices close in the background, and its native phone is stopped there (it hangs up and
  unregisters) once nothing else holds it. A `Call` that you keep holds the phone, and so does a ringing call that nobody has read
  from a kept `incomingCalls`: that call stays up at the far end **without your microphone and camera** (with `.synthetic` media
  the Core's tone and pictures go on), and the `Call` shows no change. **So keep the `Phone` for as long as you want its calls,
  not only a `Call`**, and await `phone.stop()` before the app exits.
- **On iOS all phones and `Accounts` share the app's one audio session.** It is activated when a call becomes active and
  deactivated, a little after the last call's end, when no call of any of them needs it and no device is starting, running or
  closing (a close that hangs holds that up). For a plain `Phone` with CallKit the system does both; with `.custom` media the session is yours. An `Accounts` activates
  and deactivates the session itself, also with CallKit, unless its media is `.custom`: then the session is yours.
- Under an `Accounts`, `Phone.cameraPosition` does nothing: the shared camera is the front one (on iOS the front camera is sent even
  after `.back`).
- On the main actor, closing a device, switching a camera, and a change of who gets the camera's pictures (a call held, begun or
  ended, a `remove`) can wait for one running push of that device to the Core: with four video phones a picture took 4 to 20 ms on a
  Mac, and longer if the system stalls the thread that pushes it.
- On iOS a ringing call can change another live call's audio category until it ends, and another call's settings can replace a
  ringing CallKit call's mode until it becomes active.
- Up to 200 ms of a call that has ended can still be played on the local speaker while another call keeps the device running. On
  one phone, a video call that starts during an audio call sets `isSpeakerOn` to true but leaves the session's speaker off, and
  the other way round; the flag matches again when the second call ends. At 22.05, 24, 96 and 192 kHz the microphone's converter keeps
  0.15 to 1.2 ms of its filter's history over a mute.
- **Callbacks.** `Accounts.onAudio` and `Phone.onAudio` run on a thread of the Core. They may call `pushAudio`. They
  must not wait for anything: not for `stop()` or `remove`, not for another callback, not for the main actor
  (no `DispatchQueue.main.sync`). Hand the work over and return.
- `accounts.hold(call)` of a call that is held already succeeds (see "Hold"); `call.hold()` of one is `.wrongState` unless the
  far end refused the hold. `accounts.focus(call)` and `call.resume()` resume a held call.
- Under an `Accounts` the received audio of the calls is mixed by the Bridge: `Phone.onAudio` gets nothing, `Accounts.onAudio` is the
  speaker's audio.
- The Core is linked in as `platforms/swift/WiseSipCore.xcframework`, built from the same checkout (`scripts/build-apple-xcframework.sh`).
  A framework that lacks a function the SDK calls fails when the app is built.

## Messages and end-to-end text

A phone sends and receives SIP MESSAGE, and, when it starts with an `EndToEnd`, end-to-end encrypted text:

```swift
import WiseSip

@MainActor
func texting(key: Data, savedState: Data?, stateFile: URL) async throws {
    // key: 32 bytes the app keeps (the keychain); save: keep each new state before returning, on the Core's thread.
    let endToEnd = EndToEnd(key: key, state: savedState, save: { state in _ = try? state.write(to: stateFile) })
    let phone = try await Phone.register(
        .init(user: "1001", password: "secret", domain: "pbx.example.com", port: 5061, transport: .tls),
        endToEnd: endToEnd)
    Task {
        for await event in phone.messages {
            switch event {
            case .received(let message): print(message.isEncrypted, message.text ?? "")
            case .delivered(let id): print("decrypted by the far end:", id)  // can come before sendMessage returns
            case .keyChanged(let peer, let number): print("ask the user about", peer, number)
            case .trusted, .undecryptable: break
            }
        }
    }
    _ = try await phone.sendMessage(to: "1002", contentType: "text/plain", body: Data("plain".utf8))
    _ = try await phone.sendMessage(to: "1002", text: "end to end")
}
```

- **The state is the app's.** The SDK saves and logs nothing: `save` gets each new state on a thread of the Core, and the Core
  sends nothing that depends on it until `save` returns. `save` must not call the phone or wait for the main actor.
- **Ids.** A plain and an encrypted message can have the same `MessageID` number; keep the two kinds apart in the app.
  `.delivered` can arrive before the `sendMessage` that returns its id: keep delivered ids not known yet.
- **Key changes.** After `.keyChanged` the peer's texts are held and sending to it throws `.wrongState` until
  `acceptIdentity` or `rejectIdentity`. A pending decision is raised again at each start from a saved state.
- **Cancelling** a `sendMessage` cancels only the wait; the message goes out.
- **`messages` holds what is not read yet**, without a limit, until the phone stops: read it. Under an `Accounts` the
  messages are `Accounts.events` (`.message`), and `Accounts.sendMessage(from:to:…)` sends them.
- **TLS:** `port` left out (nil) is 5061 for `.tls` and 5060 for `.udp` and `.tcp`; the stored `port` is always a number. A port you give is kept as it is (0 asks the Core for its default, 5061). `caFile` names private CAs, trusted besides those of the [system](tls.md#ios-and-android): a server with a public certificate needs none.
- **Encrypted media:** `Account(…, transport: .tls, mediaEncryption: .required, keyExchange: .sdes)`. `.optional` encrypts when the far
  end can and is plain otherwise; `.off` is the default. Without `.tls` the registration fails with "media encryption needs SIP over
  TLS". `.dtls` agrees the keys between the two ends; through Asterisk it works from behind NAT only with `ice`: use `.sdes`
  without it. The SDK does not say whether an `.optional` call is encrypted. `keyExchange` is for the calls you make: they ask for that one way
  only, so an `.optional` call to a far end that knows only the other is plain or refused. An incoming call is answered with the keys it asks for. More in [Encrypted media](srtp.md).
- **Behind a router:** `Account(…, ice: .on, iceServers: [.init(.stun, host: …), .init(.turnUDP, host: …, user: …, password: …)])` lets a call
  find a way through it, or go through a TURN server; `.relayOnly` always takes the server, and `.off` is the default. `phone.setICEServers(_:)`
  replaces the servers while the phone runs, and `call.audioPath` and `call.videoPath` say when the way is lost. More in
  [Calls through NAT](nat.md#from-swift-kotlin-and-expo).
- **From Wi-Fi to mobile data:** with `Account(…, followsNetworkChanges: true)` the phone watches the networks of the device, registers anew
  from each new one and takes its calls there. Off by default: then a phone whose connection is lost stops, and its calls end. More in
  [When the phone changes networks](nat.md#when-the-phone-changes-networks).
- Printing an `Account`, an `EndToEnd` or a message shows no password, key, state or body.
