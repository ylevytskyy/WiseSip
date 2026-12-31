# WiseSip for Android

Four modules (`wisesip`, `wisesip-ui`, `wisesip-telecom`, `wisesip-push`), built from this repository; there is no remote repository yet, but they publish to `mavenLocal()` (see "Maven" below). Three of them: `:wisesip` (the Phone, the Core's JNI
library, the media drivers), `:wisesip-ui` (Compose: `CallScreen`, `IncomingCallScreen`) and `:wisesip-telecom` (Android
Telecom and the incoming-call screen). `minSdk` 26, Kotlin 2.x.

```kotlin
// settings.gradle.kts of the app (the three modules sit in platforms/android of this repository)
include(":wisesip"); project(":wisesip").projectDir = file("path/to/platforms/android/wisesip")
include(":wisesip-ui"); project(":wisesip-ui").projectDir = file("path/to/platforms/android/wisesip-ui")
include(":wisesip-telecom"); project(":wisesip-telecom").projectDir = file("path/to/platforms/android/wisesip-telecom")

// build.gradle.kts of the app
dependencies {
    implementation(project(":wisesip"))          // org.wisesip:Phone, Call
    implementation(project(":wisesip-ui"))       // org.wisesip.ui:CallScreen, IncomingCallScreen
    implementation(project(":wisesip-telecom"))  // org.wisesip.telecom:enableTelecom, enableIncomingCallUi
}
```

Build the JNI library first: `scripts/build-android-core.sh` (needs `cargo-ndk`).

## Maven

Each library module publishes its release AAR as `org.wisesip:<module>:0.0.0` (`wisesip`, `wisesip-ui`, `wisesip-telecom`, `wisesip-push`); the POMs list the inter-module dependencies.

```bash
scripts/build-android-core.sh                     # first: puts libwisesip.so into wisesip/src/main/jniLibs
cd platforms/android && ./gradlew publishToMavenLocal   # writes ~/.m2/repository/org/wisesip/*
```

Without `jniLibs` the published AAR has no `libwisesip.so` (the build does not fail), and an app using it cannot make calls: run
`scripts/build-android-core.sh` before publishing. An app then adds `mavenLocal()` to its repositories and depends on
`org.wisesip:wisesip:0.0.0` (and the others). `platforms/android/sample` does this with `-Pwisesip.useMaven=true`, or once it is
copied out of the repository (see its README). The Expo module (`platforms/expo/wisesip-expo`) does the same outside the repository.

## The ten lines of a call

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

`platforms/android/sample` is a standalone Gradle project (open it directly in Android Studio or run `./gradlew assembleDebug` inside it, about 150 lines): `scripts/run-android-quickstart.sh user=1045 password=test1045 server=10.0.2.2 port=5070 synthetic=true auto_call=9001 no_telecom=true`
builds it, installs it and starts it; its log is `adb logcat -s WiseSipQuickstart`.

## TLS and messages

`Transport.Tls` registers over SIP over TLS; the registrar's certificate is verified against [Android's own roots](../../docs/tls.md#ios-and-android) and the private CAs in `Account.caFile`, a PEM file the app can read. A server with a public certificate needs no file. Text goes as SIP MESSAGE, plain or end-to-end encrypted:

```kotlin
val account = Account("1223", "secret", "pbx.example.com", port = 5071, transport = Transport.Tls, caFile = caPath)
val e2e = EndToEnd(key32Bytes, savedState) { state -> saveBeforeReturning(state) }   // the app keeps key and state
val phone = Phone.register(account, MediaOptions.Automatic, applicationContext, endToEnd = e2e)
phone.messages.collect { /* Received, Delivered, Trusted, KeyChanged, Undecryptable, StateSaveFailed */ }
phone.sendMessage("1224", "Hi")                   // encrypted; needs endToEnd (else WrongState); a MessageFailure when refused
phone.sendMessage("1224", "text/plain", bytes)    // plain, with or without endToEnd
phone.acceptIdentity(peer, safetyNumber); phone.rejectIdentity(peer, safetyNumber); phone.safetyNumber(peer)
```

- Encrypted media: `Account(…, transport = Transport.Tls, mediaEncryption = MediaEncryption.Required, keyExchange = KeyExchange.Sdes)`. `Optional` encrypts when the far end can and is plain otherwise; `Off` is the default. Without `Transport.Tls` the registration fails with "media encryption needs SIP over TLS". `KeyExchange.Dtls` agrees the keys between the two ends; through Asterisk it works from behind NAT only with `ice`: use `Sdes` without it. The SDK does not say whether an `Optional` call is encrypted. `keyExchange` is for the calls you make: they ask for that one way only, so an `Optional` call to a far end that knows only the other is plain or refused. An incoming call is answered with the keys it asks for. More in [Encrypted media](../../docs/srtp.md).
- Behind a router: `Account(…, ice = Ice.On, iceServers = listOf(IceServer(IceServer.Kind.Stun, host), IceServer(IceServer.Kind.TurnUdp, host, user = …, password = …)))` lets a call find a way through it, or go through a TURN server; `Ice.RelayOnly` always takes the server, and `Ice.Off` is the default. `phone.setIceServers(…)` replaces the servers while the phone runs, and `call.audioPath` and `call.videoPath` say when the way is lost. More in [Calls through NAT](../../docs/nat.md#from-swift-kotlin-and-expo).
- From Wi-Fi to mobile data: with `Account(…, followsNetworkChanges = true)` the phone watches the networks of the device, registers anew from each new one and takes its calls there. It needs the `Context` of `Phone.register` or `Accounts`. Off by default: then a phone whose connection is lost stops, and its calls end. More in [When the phone changes networks](../../docs/nat.md#when-the-phone-changes-networks).
- With `Accounts`, pass `endToEnd` to `add(account, endToEnd = …)` and send with `sendMessage(from, to, text)`.
- The `save` callback runs on a Core thread inside its callback, and the Core waits for it. Keep the blob before you return, and don't call the phone from it.
- The SDK saves and logs neither the key nor the state; `EndToEnd.toString` shows only their lengths.
- The Expo messenger (`platforms/expo/messenger`) uses all of this.

## Several accounts

`Accounts` holds one `Phone` for each account and one audio Bridge under them. What call waiting, focus, merge and split do,
what `stop` and `remove` mean, and the errors are in "Several accounts, in every SDK" in [`docs/multi-account.md`](../../docs/multi-account.md). Here are the
names in Kotlin. A refused command throws `PhoneException` with a `PhoneError` (`NoSuchCall`, `WrongState`, `Merged`,
`NotMerged`, `Stopped`, `InvalidArgument`).

While any account has an active call, an `Accounts` made with a `context` keeps the process in the foreground with a
foreground service of type `phoneCall` and a quiet "Call in progress" notification (tapping it opens the app). Without it
a locked phone runs the app in the background, where its threads wake up late and the calls send short silences. Android
12 and later refuse to start it while the app is in the background (an incoming call while the app is not visible): the
call goes on without it, and the next call asks for it again. A `Phone` of its own gets this service from
`enableTelecom` or `enableIncomingCallUi` instead.

```kotlin
import android.content.Context
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.withContext
import org.wisesip.Account
import org.wisesip.Accounts
import org.wisesip.MediaOptions
import org.wisesip.Registration

suspend fun twoAccounts(context: Context) {
    val accounts = Accounts(MediaOptions.Automatic, context)
    var failure: Throwable? = null
    try {
        val one = Account("1001", "secret", "pbx.example.com")
        val two = Account("1002", "secret", "pbx.example.com")
        for (account in listOf(one, two)) {
            val registration = accounts.add(account).registration.first { it !is Registration.Registering }
            check(registration is Registration.Registered) { "$account: $registration" }
        }
        val first = accounts.dial(one, "2001")    // returns when it is answered
        val second = accounts.dial(two, "2002")   // answering the second holds the first
        accounts.focus(first)                     // the first is heard again, the second is held
        first.hold()
        first.resume()
        accounts.merge(listOf(first, second))     // one conference
        accounts.split(second)                    // the second alone again, the first is held
        second.hangUp()
    } catch (e: Throwable) {
        failure = e
    }
    // Whatever failed or was cancelled: hang up what is up and unregister. The first error is kept; one from stop() is added to it.
    try {
        withContext(NonCancellable) { accounts.stop() }   // throws PhoneException if the Bridge refuses
    } catch (e: Throwable) {
        if (failure == null) failure = e else failure.addSuppressed(e)
    }
    failure?.let { throw it }
}
```

- `add` returns at once (it does not suspend); watch `phone.registration`. `dial` and `remove` suspend. A refused command throws
  `PhoneException`; besides the errors in [Several accounts, in every SDK](../../docs/multi-account.md), `startCall` and `dial` give `Busy` for an account that has a call and
  `NotRegistered` before its registration has finished. Whatever fails, `stop()` must still run, as in the example: a call that is up stays up
  (and keeps its devices) until it does. If `stop()` fails too, the first error is kept and the second is added to it.
- `Call.hold`, `resume` and `Accounts.hold` follow the Bridge: a hold stops the microphone and the picture sent to that call at
  once. **It does not close the devices**: a held call is still active. With `MediaOptions.Automatic` and a `Context` the microphone and
  speaker stay open, and the camera (and its light) stays on while an active call has video and its phone's camera is on;
  `Synthetic` opens only the speaker, and `Custom` no device. `Accounts.hold` of a held call tries SIP
  again (use it to retry a hold the far end refused); `Call.hold` of one is `WrongState` unless the far end refused the hold.
  `Call.hold` and `Call.resume` on a call of a removed phone give `Stopped`, also when the account was added again.
- **Cancelling `dial` does not hang the call up** (the .NET and Python `dial` do): the call goes on, and an answer later opens the
  devices. Where you may cancel, use `startCall`:

```kotlin
val call = accounts.startCall(one, "2001")
try { call.awaitConnected() } catch (e: Throwable) { runCatching { call.hangUp() }; throw e }
```

- When the system has no thread for a phone's stop, `stop()` of the phone or of `Accounts`, and `remove`, throw
  `IllegalStateException` (`Phone.close()` too). The phone still runs then, with its devices closed: call `stop()` again.
- `stop()` suspends until every phone and the Bridge have stopped and throws the first failure; `close()` begins a stop without
  waiting. **Await `stop()` before the process exits** (in a service or `onDestroy` use a scope that outlives the screen).
  Cancelling the caller of `stop` or `remove` ends only its wait; the stop goes on.
- `MediaOptions.Automatic` with a `Context`: one microphone and speaker run while any account has an active call, and one camera
  while an active call with video has its phone's camera on (`Phone.isCameraEnabled`), for all accounts; the app asks for
  `RECORD_AUDIO` and `CAMERA`. **The camera is the process's** (CameraX has one): the phone or `Accounts` that was asked for
  its camera last has it. Every other one's pictures stop, and the end of another phone's call does not bring them back. Each
  new active call with video, and each time `isCameraEnabled` goes from false to true during one, asks for it again (under
  `Accounts` on any of its phones, whatever the others do); so does `cameraFacing` on a phone of its own while nobody has the
  camera. **When the SDK opens its camera, and when it closes it, it unbinds every CameraX use case of the process**, also
  those that the app bound itself. The same happens when nobody has the camera and a capture that had lost it is stopped.
- **`LocalPreviewView` and `CallScreen` (`:wisesip-ui`) no longer show your picture before a call is active.** They show the
  camera that the SDK has open for that phone, beside the pictures that are sent, and never open it. So there is no picture
  while `isCameraEnabled` is false either, nor ever with `Custom` or `Synthetic` media. For a preview before a call (a lobby, say),
  bind a CameraX `Preview` of your own, with a `PreviewView`, to the screen's lifecycle
  (`ProcessCameraProvider.bindToLifecycle`). Unbind it (`ProcessCameraProvider.unbind`) before the call is active; otherwise
  the SDK unbinds it when it opens the camera. Bind nothing of your own while the SDK's camera is open: CameraX keeps only
  one lifecycle owner active, so the far end would get no pictures.
- `Phone.cameraFacing` does nothing under an `Accounts`. `Phone.isMuted` leaves out that phone's
  microphone only. `Accounts.onAudio` and `pushAudio` are the Bridge's speaker and microphone (mono, 48000 Hz for the speaker). Under an `Accounts`
  the phones' own `Phone.onAudio` gets nothing: the received audio is mixed in the Bridge.

**No command waits for sound or a picture that is being handed to the Core**, and what is in hand for one far end is not dropped
for another.
- **Sound:** after an unmute, a resume, `focus`, `merge` or `split`, a far end hears nothing that the Core was given before. The one
  piece (20 ms) that the SDK had in its hands at that moment can still be sent in that call, or in a call that overlaps or follows
  it while the microphone keeps running.
- **Pictures:** after `isCameraEnabled` is set, a hang-up, a phone's `close`, a `remove`, `close` or `stop`, or before a far end begins
  to see (the camera goes on, a call starts or is resumed), each phone is checked again just before its picture is handed over. Only
  the one that was already being handed over can still go out. While a call of the same phone already gets pictures, another
  call that starts or is resumed there can also get the one in hand.
- A device that starts again never waits for its own last push, and is never refused because of it. While that push hangs, what
  the microphone or camera gives is dropped; its sound or pictures start when the push has returned, with no new call or switch.
- A phone, or the Bridge, is freed only when no push into it is running: if one hangs, its `stop()` and `remove` wait for it.

**`events` is a `Flow`, not a `SharedFlow`** (a migration note: earlier builds of this feature typed it `SharedFlow<AccountEvent>`).
A `SharedFlow` cannot end, and this one does when a `stop` has stopped the Bridge, after everything decided before it. So it has
no `replayCache`, `subscriptionCount` or `onSubscription`; a collector that comes late misses earlier events, and one that comes
after the end completes at once (`first()` then throws `NoSuchElementException`). To miss nothing, start the collector undispatched
before the first `add`. No event is dropped, and they come in order, from one thread at a time.

**Callbacks.**
- `Phone.onAudio` and `Accounts.onAudio` run on a thread of the Core. Inside them you may use `pushAudio`, `Phone.isMuted`,
  `Phone.isCameraEnabled`, `Phone.pushVideo` and the commands of a `Call`. **Do not call `startCall` or `dial`** there: they can wait
  for a lock that a collector holds. Do not call `add`, `merge`, `split`, `focus` or `hold` of an `Accounts`, and do not make a
  `Phone` or an `Accounts`: the Core takes none of these inside a callback.
- A collector of `Call.videoFrames` that runs inline (`Dispatchers.Unconfined`) is inside the Core's video thread: the same rules
  hold. The same goes for an inline collector of any flow of a `Phone` or a `Call` (`calls`, `state`, `mode`, ...): **it must not
  block or wait** for a stop, a removal, `Call.stats`, the end of a call or any other change, because it runs under the phone's
  lock. A collector of `list` or `phones` that runs inline must not wait for `stop` either. Collect on another dispatcher, or launch
  what waits.
- The events of `events` are sent by one thread at a time, never one of the Core's, and are buffered: a collector on another
  dispatcher (`Default`, `Main`) delays nothing. A collector that runs inline (`Dispatchers.Unconfined`) runs on the sending thread,
  which can be the thread that called `add`; if it blocks or waits it holds back the events, and the `Call.mode` updates, of every
  account. An event that was decided before `remove` or `stop` returned can still arrive after it.

**R8 and ProGuard.** The JNI library finds some classes by name. `:wisesip` ships the rules for them in its AAR (`wisesip/consumer-rules.pro`, handed on
to every app that depends on the module through `consumerProguardFiles`), so an app that shrinks needs no rules of its own.

**The library.** `libwisesip_jni` must be the one built from the same release (`scripts/build-android-core.sh`). One that lacks a
function makes loading the SDK fail with an `UnsatisfiedLinkError` that names every missing function.

A microphone that cannot be had (no `RECORD_AUDIO`, or the driver refuses or throws) leaves the speaker: silence goes out and the far
end is heard. No device is refused a start because an earlier push of it hangs or an interrupt flag is set (see above).

**Limits.** `Accounts.stop`, `close` and `remove`, and the Bridge's native stop, start on `Dispatchers.Default`: an app that blocks
every thread of it delays them (the phones' native stops and the devices have threads of their own). `PushCalls.signIn` holds the
lock of its engine during its gateway requests (10 s to connect, 20 s for each read, longer when `Dispatchers.IO` is busy), and
`signOut` needs that lock before it stops the phone. `signIn` stops the running phone, with its calls, before it asks the gateway.
When the phone cannot be stopped or the gateway refuses the account, the earlier sign-in stays; once the gateway has taken the
account, the earlier one is gone, and a failure or a cancellation signs out. A cancellation while the gateway is asked waits for its
answer. If that answer is lost (a network error), the gateway may have enrolled the account without the app's knowledge: sign in
again. A stop that fails is tried again with growing pauses for about 80 minutes, and at each event; a sleeping device delays it.
**A `signOut` that throws `IllegalStateException` (the phone could not be stopped) has not signed out:** the sign-in stays, and a later
foreground or push, also after a restart, can start the phone for it again. Call `signOut` again. What is sent, what may still go out after a command, and what a stop waits
for are in [`docs/multi-account.md`](../../docs/multi-account.md).

Nothing here has run on a real Android phone yet.

## A phone that rings when the app is closed

`:wisesip-push` adds `PushCalls` (sign-in at the Push Gateway, FCM wake-up). The sample (`platforms/android/sample`) takes it with the extra
`gateway=https://gateway.example.com` (a debug build may use `http://10.0.2.2:<port>`): the quickstart then signs in
through `PushCalls`. It needs the `google-services.json` of your Firebase project in `platforms/android/sample/`; without
it the sample builds and runs as before and its log says `QUICKSTART_PUSH off`. The three steps (gateway, Firebase file,
manifest line, `signIn`) and how to check them are in `docs/push.md`.

## Permissions an app must ask for

The SDK never asks; the app does. `phone.missingPermissions()` names the ones missing for `MediaOptions.Automatic`.

- `RECORD_AUDIO` and `CAMERA` (runtime): without them a call stays up with silence or without pictures.
- `POST_NOTIFICATIONS` (runtime, Android 13 and up): without it the incoming call shows no notification
  (`phone.incomingCallUiProblems(context)` says what is in the way, including the full-screen intent of Android 14), and
  Android may hide the "Call in progress" notification of an `Accounts` (its service runs all the same).
- Declared by the libraries' manifests, no prompt: `INTERNET`, `ACCESS_NETWORK_STATE` (used only for
  an account with `followsNetworkChanges`), `MODIFY_AUDIO_SETTINGS`, `MANAGE_OWN_CALLS`,
  `FOREGROUND_SERVICE`, `FOREGROUND_SERVICE_PHONE_CALL` (`:wisesip` declares these three itself for the service of an
  `Accounts`), `USE_FULL_SCREEN_INTENT`, `VIBRATE`.
