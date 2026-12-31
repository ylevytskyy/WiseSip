# Several accounts, in every SDK

How `Accounts`, the Bridge and calls behave in every Platform SDK, and the limits that apply to every phone. Back to the [README](../README.md).

Each Platform SDK has an `Accounts` type for an app that is signed in on several SIP accounts at once. It holds one
`Phone` for each account (each with its own registration and socket) and, under them, one Bridge: the Core's audio mixer,
which owns the microphone and the speaker for all of them (`docs/adr/0008-multi-account-phones-and-bridge.md`). The
commands and rules here are the same in Swift, Kotlin, .NET and Python; each SDK has its own names and example ([Swift](swift-sdk.md),
then [`platforms/android/README.md`](../platforms/android/README.md), [`platforms/dotnet/README.md`](../platforms/dotnet/README.md), [`platforms/python/README.md`](../platforms/python/README.md)).

- `Accounts` has `add`, `remove`, the list of accounts and phones, `dial` from an account, one stream of events with the
  account on every event, and `merge`, `split`, `focus`, `hold`, `stop`. Every call has its `account` and its `mode`:
  `idle` (not active), `held`, `private` (the one call that is heard and spoken to) or `merged` (in the conference).
- **An account is its user and domain, nothing else.** `add` of a user and domain that are there already is refused even
  with another password or port; `remove` and `dial` find the account the same way. The SDK saves no accounts: that is
  the app's job.
- **One call at a time for each account.** A second `dial` from an account that has a call (even one that is only ringing) is
  `busy`, and one before the registration has finished is `not_registered`. A caller to an account that is in an outgoing call (looking up the server's name, dialling or answered) gets
  480 at once; to one that has a call that came in (ringing or answered), 486; to one that is stopping, or whose connection was
  lost, 480. A call that comes while the account is ending a call is not refused: it rings as soon as that end is over. In every
  case an OPTIONS is answered 200 and a BYE for no call 481. Calls on several accounts are what call waiting is for.
- **Call waiting.** A call that becomes active, answered either way, takes the focus: the private call that had it is held
  (a merged group is dissolved into held calls). Hanging up the private call leaves the others held. Nothing is merged
  unless you ask: `merge`, `split` and `focus` happen only on request. `focus(call)` makes that call the private one and
  holds the others.
- **Merge.** The merged far ends and you are one conference, mixed by the Bridge: every far end hears your microphone and
  every other merged far end, never its own voice; you hear all of them. The Core's test merges four calls and checks what each far end hears (the other three and the
  microphone, never itself); what you hear at the speaker, more than four calls, and the SDKs on their own are not tested, though
  there is no fixed limit. A merged call cannot be held alone: `split` takes one call out as the private one (the others are held).
  When a merged call ends and one is left, that one becomes private.
- **Video is one to one.** The Bridge mixes no video and the far ends never see each other. Each call has its own pictures
  (`videoFrames`, `VideoFrames`, `video_frames`): show each far end in its own tile, as the macOS demo does.
- **The camera is shared.** With the platform's devices (`automatic`), one camera feeds every call with video of every
  account (on Android the camera belongs to the process, see its README). It runs exactly while some active call has video and that call's phone has its camera switched on: switch the
  last one off and the device stops (its light goes out); switch one on and it starts again. With `synthetic` media each
  call with video sends the synthetic pictures; with `custom` the SDK sends none and the app pushes them. (Python has no
  device.)
- **Mute** leaves out only the microphone from what that phone's far end hears: it still hears the other merged calls, and
  the other calls still hear the microphone.
- **The received audio is the Bridge's.** Under an `Accounts` a phone's own audio tap gets nothing (Swift and Kotlin
  `Phone.onAudio`, .NET `Call.AudioFrames`, Python `call.audio` and `call.record()`), and its own audio input is not used
  (Python `call.send_audio` is `wrong_state`). Read the mixed audio from `Accounts.onAudio` (Swift, Kotlin),
  `Accounts.Speaker` (.NET) or `accounts.audio()` (Python), and give the microphone to `pushAudio` / `PushAudio` / `push_audio`
  of the `Accounts`. Pictures are still per call.
- **Cancelling a dial.** `DialAsync` (.NET) and `dial` (Python) hang the call up when the wait is cancelled. `dial` of Swift and
  Kotlin does not: the call goes on, and if it is answered later the devices open. Use `startCall`, wait, and hang up yourself
  (examples in the Swift and Kotlin sections).

## Hold

A hold stops what is sent to that call at once: no microphone and no new picture, whatever the far end answers to the hold on
SIP, until you resume it, focus it, or merge it. A held call is not heard. **It does not close the devices**: a held call is still
an active call. With the platform's devices (`automatic` media: Swift, Kotlin, and .NET through `WindowsAccounts`) the microphone and
speaker stay open while any call is active, and the camera, with its light, stays on while an active call has video and its phone's
camera is switched on. With `synthetic` media only the speaker is opened, and with `custom` no device (the app's own devices are its
business); Python has no device.

Normally the far end agrees to the hold. If it refuses (488, 491, 500), the call is held on your side but the far end was asked and
refused, so it is not held there: the Core tries twice more by itself. You can try again with the same command (`hold` again;
`resume` or `focus` again for a failed resume), which sends the hold again without changing anything else. Do it after a pause,
not in a loop straight from a failure: it would go on for as long as the far end refuses. The SDKs do not tell the app of a
refused hold. `Accounts.hold` of a call that is held already is accepted in every SDK, and is that retry; `Call.hold` of a held
call is `wrong_state` unless the far end refused the hold and the call is not held there. `hold` of a merged call is `merged`: split it first.

## What is sent

- **Nothing old is sent.** A call sends only sound and pictures that were pushed, or that a device gave to the SDK, after that call's
  own media started. What counts is the moment when the SDK gets the sound or picture (from the device, or from your
  `pushAudio` / `pushVideo` call), not when it was captured. So do not push a backlog: old sound that is pushed late is sent (the
  Core keeps at most 200 ms of audio and drops the oldest).
- **Push a one-off picture or prompt again** after the call is answered, after a resume (when the resume, focus or merge has
  returned, and again after the far end resumes), and after the camera is switched on again: what is pushed before the sending goes
  on may be dropped, and a push that is dropped can still return success. Pictures, and a plain phone's sound, may go out before the
  answer is told; the Bridge's sound only after the Bridge has handled the answer.
- **After a switch, merge, focus, resume or unmute**, a far end that could not hear the microphone before hears nothing from before
  the command, even with a backlog queued; calls that could hear it already are not cut. After a merge, the merged far ends hear
  nothing from each other that the Core had read before both were merged (the local speaker may). A call that an answer puts on
  hold no longer hears the microphone.
- **An end stops the sending at once.** A hang-up, a stop, a remove and a lost registration stop the sending of the microphone and
  the camera when they begin, before the BYE is sent or answered. (Reports and the received sound and pictures go on until the
  call's ended state.) A stop or remove first waits for
  calls already running in the Core on that phone (see "What a stop waits for"); Kotlin's `Accounts.stop` first waits for its
  devices too (see "Devices"). Until the Core's own stop begins, sending can go on.
- **What can still go out.** In Swift, Kotlin and .NET with `WindowsAccounts` or `WindowsPhone` (they run devices): one item that the
  SDK holds when a command comes (a buffer that is being converted or pushed). In Python: one push of each of your threads that was on
  its way when the command came (the package copies or converts what you give it first, and another thread may run in between) can
  count as later than the command. In the SDKs that run devices, also: what the system itself holds in the device's buffers,
  normally some tens of ms and more after a stall; and, if a device keeps running when another call begins on it, the one item in
  the SDK's hands then, which can reach the new call.
- **A picture that is being encoded** when the camera is switched off may still go out, in every SDK and every media mode (Python
  and `synthetic` included).

## Devices

- **When they close.** After a hang-up Kotlin closes the devices that no other call needs at once. Swift and .NET close them when the
  call has ended: normally at once, and up to about 2 s later with a far end that does not answer the hang-up (in Swift also later while the main actor is blocked). The sending stops at
  once in every SDK.
- **`stop` and `remove`.** `Accounts.stop` closes the shared devices first, then asks every phone to stop; so does a Kotlin
  `Phone.stop` for its own. A .NET `WindowsPhone` begins to close its devices as `StopAsync` is called; a Swift `Phone.stop` closes them when its calls have
  ended, or at the end of the stop. `Accounts.remove` takes its phone out of what the shared devices need as it begins: they close if no other
  active call needs them. Python has no devices.
- **Kotlin waits** up to 1 s for its devices at the start of `Accounts.stop`, before the phones are asked to stop; until then the sound
  that the Core already holds (up to 200 ms) and the Core's synthetic pictures go on. Swift and .NET ask the phones at once.
- A device that is slow, hangs or fails holds up no phone. `stop` or `remove` can return before such a device has closed (Kotlin
  goes on after that 1 s, with a line in the log; Swift and .NET do not wait), and the next start of the same device waits for its
  close: until then later calls of every account are without that device (no microphone and speaker, or no camera). Nothing tells
  you of a hang. Only .NET tells a start or a close that failed, a speaker that failed as it played and a buffer that the Core refused
  (`BridgeMedia.DeviceFailed`); neither `WindowsAccounts.Create` nor `WindowsPhone.Create` gives it to you, only a `BridgeMedia` or
  `MediaController` of your own.
- When the registration of an account is lost, its sending stops at once, but the SDK learns that its calls have ended only after
  the wait of up to about 2 s for the BYE, so the devices close then (later if a callback blocks).

## Stop, remove and the end of a call

- **A call ends** when you hang up, the far end hangs up, or its phone stops; also when the network or the media fails or times out,
  the session timer runs out, the caller never sends its ACK, or the phone's registration is lost (the end says which). Its ended
  state is its last event. If its mode
  was not idle, one mode event (idle, naming that call) comes before it, whichever the Core told first. After that every
  routing command for the call is `no_such_call`.
- **`remove(account)`** stops that phone only: its calls end, it unregisters, the other accounts go on. The account can be
  added again; a call of the old phone stays `no_such_call`. Removing an account that is not there does nothing. If the phone's
  stop fails, `remove` throws that failure (Swift's `remove` has no result). A repeated `remove` stops nothing again: in Kotlin it
  gives the same failure (but if it was "no thread for the stop", a repeated `remove` tries again), in .NET and Python it does nothing (Python's `Accounts.stop` then tries that phone's stop again).
  .NET `Add` refuses (`invalid_argument`) an account whose removal is not over yet: await `RemoveAsync` first.
- **`stop`** stops every phone (also when one fails), then the Bridge, and reports the first failure (Swift reports only the
  Bridge's refusal). From the first `stop` on, every command fails with `stopped`. After a good stop the list of accounts and
  phones is empty and the event stream has ended, after everything that was decided before. A refused Bridge stop can be tried
  again, and until one succeeds the stream stays open. A phone whose server is silent takes about 5 s to stop. Every SDK stops the
  phones together, so ten take about 5 s too. Two phones that are in one call have taken about 2 s.
- **Hanging up an incoming call right after answering it** is always sent, as soon as the caller's ACK has come (its ended
  state can then take up to about 2 s, and the phone's line is busy until then). The one exception: a phone that is stopped, or
  loses its registration, waits for that ACK for 2 s at most and tells it has stopped after that wait; a hang-up whose ACK is later
  is never sent, so the far end stays up until its own timeout (a `stop` after a lost registration does not wait again). When the
  far end's answer to a call cannot be used, the phone hangs that call up; it waits for the answer to that hang-up for 2 s at most, also
  in a stop.
- **What a stop waits for**: the phone's own callbacks, the 2 s above, the server's answer to the unregister, and the commands that are
  running in the Core on that phone (a call's statistics can take up to 2 s), in every SDK. With a server that
  does not answer, a stop takes about 5 s. One other wait has no bound (a video callback that never returns): see the limits below.
- **What the SDKs do differently.** While a call rings on an account and a dial that the Core is about to end ("another call came
  first") is not over, a routing command for the ringing call is `wrong_state` in Python and may be `no_such_call` in the others.
  After a Bridge stop that was refused, `list` and `phones` still show the phones (they are stopped)
  in Swift and .NET and are empty in Kotlin and Python. A second `remove` of an account whose first `remove` is still stopping it
  returns at once in Swift and Python, and waits for the first in Kotlin and .NET. The event stream is over when `stop` returns
  in Swift, .NET and Python (.NET: later if an earlier phone's stop failed and its handler still runs); in Kotlin it completes after the Bridge has stopped and everything decided before has been collected, so it can
  end a little after `stop` returns, and events decided before can still arrive then.
- **Await `stop` before the app exits**: it is what hangs up and unregisters. At its exit the Python package stops what is left, with
  limits, and then closes the callbacks of the library for good (`ws_callbacks_close`, a C function added to ABI 2; the other SDKs do
  not use it): the exit handlers of the package take 10 s at most. After that no callback arrives, not even a call's end, for any phone
  or Bridge of the process. A process that embeds Python and also uses the library itself loses its callbacks when Python exits. See
  the Python README for what stays.

## Errors

A refused command changes nothing. `merge` checks every call before it changes any, and when there are several causes it reports
`invalid_argument` (a foreign phone or an unknown account) first, then `stopped`, then `no_such_call`, wherever the calls stand in the
list, in every SDK (after `Accounts.stop`, `stopped` comes first); the Core's own errors (`wrong_state`, `not_merged`) follow. A routing command names its call, and
never acts on another one.

| Error | Where | Meaning |
|---|---|---|
| `no_such_call` | `Accounts.focus`, `hold`, `split`, `merge` | The call has ended, is not its phone's current call (its newest active call, else its newest call that has not ended), or its phone was removed, also when the account was added again. **It does not prove that the call has ended**: only the call's ended state does. |
| `wrong_state` | the same | The call is not active yet (dialling or ringing); `Call.resume` of a call that is not held; `Call.hold` of a held call unless the far end refused the hold. |
| `merged` | `hold` | The call is merged. `split` it first. |
| `not_merged` | `split`, `merge` | `split` of a call that is not merged; `merge` of fewer than two different calls (the same call twice counts once). |
| `stopped` | every command | A `stop` has begun; or the app stopped that call's phone itself. This comes before `no_such_call`. `dial` on an account whose registration has failed or been lost is `stopped` too. |
| `invalid_argument` | `add`, `dial`, routing | `add`: the user and domain are there already. `dial`: the account is not in the list. A routing command: the call never belonged to these `Accounts`. |
| `busy` | `dial` | The account has a call already (any state). |
| `not_registered` | `dial` | The account has not finished registering. |

`Call.hold` and `Call.resume` (the call's own commands, which follow the Bridge) answer differently from the Accounts commands in
two cases: on a call of a phone that was removed (or stopped by the app) they give `stopped`, also when the account has been added
again; on a call that is alive but is not its phone's current call (a dial that came while another call was up, say), `wrong_state`.
For a call that has ended they give `no_such_call`.

`add` gives `invalid_argument` or `stopped`, or the Core's refusal of a bad account (an unknown transport, say). `remove` gives
none for an account that is not there, and otherwise only the failure of the phone's stop (see above).

## Callbacks and handlers

Audio, pictures and events arrive on threads of the Core or of the SDK. Do not block or wait in a handler: not for `stop`,
`remove` or a call's statistics, not for another callback, not for a thread that waits for one. Hand the work to another
thread or task and return. Each SDK's README says which calls are allowed inside its handlers.

In Python, `push_audio` (once its `Accounts` has started), `send_audio`, `send_video`, `hang_up` and the setters of `muted` and
`camera_enabled` may be called from any thread (for example one that reads a microphone); everything else only from the one event
loop. When `muted = True` (or `camera_enabled = False`) has returned, no unmute (or enable) that the package recorded earlier undoes
it. It waits for those still running, but for no push. An unmute that another thread has called but the package has not yet recorded
counts as later. Exception: a signal handler or `__del__` that interrupts an unmute or enable, of any phone, on its own thread does not wait for
other threads, so an older unmute of another thread can apply for a moment (see the Python README).

## The native library

Every SDK needs the Core library of the same release. The routing commands of every SDK use functions that were
added without a new ABI version (`ws_abi_version` is 2 with and without them), so an older library cannot be told by its
version: ship the library that comes with the SDK. A library of another ABI version is refused when it is loaded or first used
(Python, .NET). A function the library lacks is reported as an `ImportError` when the package
is imported (Python; it checks each one at load), an `UnsatisfiedLinkError` that names it when the SDK loads (Kotlin), a `WiseSipException` at the first
`Phone` or `Accounts` (.NET) and a link error when the app is built (Swift).

## Limits

- Of several accounts, only the two-account check has run on a real iPhone (`scripts/verify-ios-device.sh`, iPhone 11 Pro, with a tone in place of the
  microphone), and nothing on a real Android phone yet (`scripts/verify-android-device.sh` has not passed). This text promises nothing about device audio, CallKit (also with an `Accounts`) or Android Telecom with several calls. The
  device audio of `WiseSip.Windows` is tested with fake drivers only.
- A caller's BYE while the callee still rings gets 481, and the callee goes on ringing until its user acts or a CANCEL comes.
- While the phone registers, an incoming call is kept and rings once the phone is registered. At most 4 are kept; normally one rings
  and the others get 486. A call over the limit gets 480 at once. A kept call gets 480 if the registration takes longer than its time
  (8 s with the default timers), fails or is stopped. If the app dials before a kept call rings, kept calls can get 480. If the
  connection is lost they are dropped, because no answer can be sent. A CANCEL read while the phone registers ends a kept call before
  it rings; one read just after can end it after a brief ring. During this time an INVITE with a To tag gets 481, and OPTIONS (200), a
  BYE for no call (481) and other requests are answered at once. This covers `Phone` (and so `Accounts`) and the CLI's `listen`, not
  the scripted `call`.
- On a plain `Phone` (not under an `Accounts`) the audio callback runs on one of two worker threads of the Core: if your callback
  blocks, the Core's timers and sockets stall meanwhile and a far end's BYE waits (your own hang-up is still sent at once). Return from
  it quickly, and hand the work to another thread.
- A far end that asks for a session timer below 128 s can end a call with one refused refresh.
- A hang-up, a stop or a lost registration that is read while a dial looks up its server's name, or waits to do so, ends the call at
  once, with one end event and no INVITE. One read after the lookup has finished may find the INVITE already sent. The phone then
  sends a CANCEL, but only after a provisional response; a call that was answered meanwhile is ended with a BYE.
- At most 16 lookups run at once in the process, at most two for each name and port, so 8 names can fill all the places. A lookup that
  finds no place waits, with no time limit of its own. IP addresses need no lookup. A new registration or dial joins a lookup that is
  less than 3 s old. If the newest is older it starts another; if two old ones run, it waits for both and takes the first success. One
  that has already joined keeps waiting after 3 s, and can get the old lookup's error. Time asleep may not count towards the 3 s. A
  TCP or TLS phone still looks the name up through tokio's pool to connect (`connect_host`); its REGISTER and each dial then use the
  lookups described here.
- A video callback of yours that never returns holds up the end of its call and the stop of its phone: return from it at once.
- With too little processor time the threads that encode and decode pictures fall behind and skip pictures: a far end can see
  fewer than three pictures in 600 ms, and it came back within about a second in the cases traced.
