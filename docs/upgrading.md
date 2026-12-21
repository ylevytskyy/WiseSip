# Upgrading

Back to the [README](../README.md).

What changed for an app that uses one phone (details in [Several accounts, in every SDK](multi-account.md)):

- **All SDKs.**
  - A one-off picture or prompt pushed before the answer, before a resume or before the camera is switched on again may be dropped: push
    it again after (see "What is sent").
  - A far end that could not hear the microphone hears no sound pushed before a resume, unmute, focus or merge (exceptions: "What can
    still go out").
  - The sending stops at once at a hang-up. Devices now close asynchronously. Kotlin also begins it at a hang-up, and
    `WindowsPhone` as `StopAsync` is called (see "Devices").
  - While a dial looks up the server's name, a call that comes in now gets 480 at once. A call that comes while another ends rings
    after it (see "Several accounts, in every SDK").
  - A call that comes while the phone registers is kept and rings once it is registered, and a hang-up, stop or lost registration
    ends a dial during the lookup of the server's name (see "Limits").
  - A remote hang-up can come before the answer: the call ends as a remote hang-up and was never active (no answered event).
  - The SDK and its native library must be of the same release (see "The native library").
- **Swift.** A dropped `Phone` ends its media: keep the `Phone`, not only a `Call`. It unregisters in the background, so await
  `stop()`. Devices close asynchronously, off the main actor. All phones share one audio session on iOS. `PhoneError` has two new cases, `.merged` and `.notMerged`: an exhaustive
  `switch` needs them.
- **Kotlin.** `LocalPreviewView` and `CallScreen` show no picture before the call is active, and the camera is the process's (see the
  Android README). `stop()` and `close()` can throw `IllegalStateException`, and `close()` can return before the devices have closed. The callback rules are stricter. `PhoneError`
  has two new members, `Merged` and `NotMerged`: an exhaustive `when` needs them. The `Phone` constructor gained a `toneHz`
  parameter: **recompile** against this version (a default value does not keep the old binary signature). With `:wisesip-push`,
  `PushCalls.signIn` stops the running phone, with its calls, before it asks the gateway, so a refused sign-in has already ended
  that call; a stop that fails is tried again later, and `signOut` can throw `IllegalStateException` (call it again).
- **.NET.** `Phone.ActiveCall` prefers the active call. The Windows `MediaController` closes devices asynchronously. A stop that the
  Core refuses now throws, and is final. `WaitEndedAsync`, `WaitConnectedAsync` and `DialAsync` can fail with
  `PhoneError.Stopped`: catch `PhoneException` too. The `Phone` constructor gained a `toneHz` parameter: **recompile**. `PhoneError` has two new values, `Merged` and
  `NotMerged`.
- **Python.** `PhoneErrorCode` has two new codes, `MERGED` and `NOT_MERGED`. `Phone` has an `account` and takes `tone_hz`; `Call`
  has an `account` and a `mode`; `Account` (new in the package) compares by user and domain. Pushes, `hang_up`, mute and camera may
  now be used from any thread; everything else stays on the loop (see "Callbacks and handlers"). A mute or camera setter that the
  Core refuses still changes the property. When phones were not stopped, the exit can take 10 s (it was 5 s), and it ends with no more callbacks (`ws_callbacks_close`).
- **C ABI.** Zero `WsPhoneConfig` before filling it: it has new `bridge` and `tone_hz` fields. `WsStatus` has two new values,
  `WS_ERR_MERGED` and `WS_ERR_NOT_MERGED`. `ws_callbacks_close` is new. The callback rules are stricter (see `wisesip.h`).
- **CLI.** `call` also prints `CALL <unix ms> answered`, and can end with `FAILED remote-bye` (exit code 1).
