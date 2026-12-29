# WiseSip for .NET

A SIP phone for .NET 10: register, place and answer audio and video calls, read the call's state through
`INotifyPropertyChanged` and tasks. The package holds the managed assembly and the native core under
`runtimes/<rid>/native/` (the `linux-arm64` library today; a build on another machine adds its own).

## Install from the local package

No package source is needed beyond the folder that holds `WiseSip.0.0.0.nupkg` (made by `dotnet pack` in
`src/WiseSip`, it lands in `platforms/dotnet/artifacts/`):

```sh
dotnet add package WiseSip --version 0.0.0 --source /path/to/platforms/dotnet/artifacts
```

## A call in ten lines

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

`RegisterAsync` throws `RegistrationException` when the registrar refuses; a call that fails makes
`WaitConnectedAsync` throw `CallFailedException`; a refused command throws `PhoneException`.

**Changed: waits can fail with `PhoneError.Stopped`.** When the phone is over and the Core never told how a call ended
(its stop or its events failed, or it stopped without the end), `WaitEndedAsync` throws `PhoneException` with
`PhoneError.Stopped`; before, it waited for ever. `WaitConnectedAsync` and `DialAsync` do the same for a call that had
not been answered. An end that was told before the phone was over still reaches them. Code that catches only `CallFailedException` should
catch `PhoneException` too. The call keeps its last `State`, and its `End` stays null.

## TLS and encrypted media

```csharp
Account account = new("1001", "secret", "sip.example.com", Transport: Transport.Tls)
{
    CaFile = "/etc/myapp/ca.pem",                   // only for a private CA
    MediaEncryption = MediaEncryption.Required,
};
```

`Transport.Tls` registers over TLS, at port 5061 when the account names none (5060 for `Udp` and `Tcp`). The server's certificate and
its name are always verified, against the system's roots and, when set, the PEM file `CaFile`. A server that is not trusted fails the
registration, and the reason says why.

- The port is chosen when the account is made. A copy (`account with { Transport = Transport.Tls }`) keeps the port it had: name the
  port there too.
- `MediaEncryption`: `Off` (the default) is plain RTP; `Optional` encrypts when the far end can and is plain otherwise; `Required`
  makes an encrypted call or none. The SDK does not say whether an `Optional` call is encrypted.
- `Optional` and `Required` need `Transport.Tls`. Without it the phone does not start: `RegisterAsync`, `new Phone(…)` and
  `Accounts.Add` throw `PhoneException` with `PhoneError.Unsupported`.
- `KeyExchange`: with `Sdes`, the default, the keys go in the signalling, so the SIP servers can read them. `Dtls` agrees them by a
  handshake between the two ends of the media. Through Asterisk, `Dtls` from behind NAT needs [ICE](#behind-a-router): without it use `Sdes` there.
  `KeyExchange` is for the calls you make: they ask for that one way only, so an `Optional` call to a far end that knows only
  the other is plain or refused. An incoming call is answered with the keys it asks for. More in [Encrypted media](../../docs/srtp.md).

## Behind a router

```csharp
Account account = new("1001", "secret", "sip.example.com")
{
    Ice = Ice.On,
    IceServers =
    [
        new IceServer(IceServerKind.Stun, "stun.example.com"),
        new IceServer(IceServerKind.TurnUdp, "turn.example.com", User: "anna", Password: "secret"),
    ],
};
```

- `Ice.On` lets a call find a way through the router, or go through a TURN server. `Ice.RelayOnly` always takes the TURN server, and `Ice.Off`
  is the default. `CaFile` counts for a TURN server over TLS too.
- `phone.SetIceServers(servers)` replaces the servers while the phone runs, for the calls that begin afterwards.
- `call.AudioPath` and `call.VideoPath` are `MediaPath.Interrupted` or `MediaPath.Failed` when the way is lost or was not found, and raise
  `PropertyChanged`.
- With `FollowsNetworkChanges = true` in the account the phone and its calls go on in another network: call `phone.NetworkChanged()` when the
  device has one. Without it the phone stops when its connection is lost.
- More in [Calls through NAT](../../docs/nat.md#from-net-and-python).

## Several accounts

`Accounts` holds one `Phone` for each account and one audio Bridge under them. What call waiting, focus, merge and split do, what
`StopAsync` and `RemoveAsync` mean, and the errors are in "Several accounts, in every SDK" in [`docs/multi-account.md`](../../docs/multi-account.md). Here are the
names in C#. A refused command throws `PhoneException` with a `PhoneError` (`NoSuchCall`, `WrongState`, `Merged`, `NotMerged`,
`Stopped`, `InvalidArgument`).

```csharp
using WiseSip;

Accounts accounts = new(MediaOptions.Synthetic);
try
{
    Account one = new("1001", "secret", "pbx.example.com");
    Account two = new("1002", "secret", "pbx.example.com");
    accounts.Add(one);
    accounts.Add(two);
    HashSet<Account> registered = [];
    await foreach (AccountEvent e in accounts.Events)
    {
        if (e.Kind == AccountEventKind.Incoming) e.Call!.Decline();   // not ready for calls yet
        if (e.Kind != AccountEventKind.Registration) continue;
        RegistrationState state = e.Registration!.State;
        if (state is RegistrationState.Failed or RegistrationState.Lost or RegistrationState.Stopped)
            throw new InvalidOperationException($"{e.Account.User}@{e.Account.Domain}: {state} {e.Registration.Reason}");
        if (state == RegistrationState.Registered && registered.Add(e.Account) && registered.Count == 2) break;
    }

    Call first = await accounts.DialAsync(one, "2001");   // returns when it is answered
    Call second = await accounts.DialAsync(two, "2002");  // answering the second holds the first
    accounts.Focus(first);                                // the first is heard again, the second is held
    first.Hold();
    first.Resume();
    accounts.Merge([first, second]);                      // one conference
    accounts.Split(second);                               // the second alone again, the first is held
    second.HangUp();
    await accounts.StopAsync();                           // throws PhoneException if the Bridge refuses
}
catch
{
    // Whatever failed: hang up what is up and unregister. The first error is kept; a failing stop is only logged.
    try { await accounts.StopAsync(); } catch (Exception stop) { Console.Error.WriteLine($"stop failed too: {stop.Message}"); }
    throw;
}
```

- `Add` returns at once; the registration comes as an `AccountEventKind.Registration` event and in `phone.Registration`. A refused
  registration (403, say) arrives as `Failed`, and the example above stops on it instead of waiting. `Accounts.Events` is one
  stream that its readers share (an event goes to one of them); it ends when a `StopAsync` has succeeded. Besides the errors in
  [`docs/multi-account.md`](../../docs/multi-account.md), `StartCall` and `DialAsync` give `PhoneError.Busy` for an account that has a call and `NotRegistered` before
  its registration has finished. Whatever fails, the phones must be stopped, as the `catch` of the example does (`await using` would stop them too, but
  an error from its stop would hide the first error). The example follows each account by `e.Account`, not by the user alone, because two accounts can have
  one user name on two domains. `Accounts` itself tells accounts apart by user and domain; two `Account` values are equal only when
  every field is (the password too), so keep the ones that you added.
- `Accounts.Hold(call)` of a held call tries SIP again and succeeds (use it to retry a hold the far end refused); `Call.Hold()` of
  one is `WrongState` unless the far end refused the hold. `Accounts.Focus(call)` or `Call.Resume()` resume a held call.
  `Call.Hold()` and `Call.Resume()` on a call of a removed phone give `Stopped`, also when the account was added again.
- **A hold does not close the devices.** It stops the microphone and the pictures sent to that call, but a held call is still active:
  with `WindowsAccounts.Create(MediaOptions.Automatic)` the microphone and speaker stay open, and the camera (and its light) stays on
  while an active call has video and its phone's `IsCameraEnabled` is true; `Synthetic` opens only the speaker, and `Custom` no device.
- `Phone.DialAsync` and `Accounts.DialAsync` hang the call up when the `CancellationToken` is cancelled during the wait.
- Under an `Accounts` the phones' own `Call.AudioFrames` stay empty: the received audio is mixed in the Bridge, read it from
  `accounts.Speaker`.
- This package has no devices: `MediaOptions.Automatic` is refused with `PlatformNotSupportedException`. Feed the Bridge with
  `accounts.PushAudio` and read its speaker (mono, 8000 Hz) from `accounts.Speaker`, or use `WindowsAccounts.Create` of
  `WiseSip.Windows`, which runs the machine's devices (tested with fake drivers only, on Windows CI too; not with real devices yet).
- `Phone.IsMuted` leaves out that phone's microphone only. `Phone.IsCameraEnabled` switches that phone's pictures.

**Stop.** **Await `StopAsync` (or `await using`) before the process exits**: it hangs up and unregisters. `Accounts.StopAsync`
begins to close the devices of `WindowsAccounts`, stops the phones together, then the Bridge, and throws the first failure.
`RemoveAsync` begins with the devices that no other active call needs. It throws the failure of that phone's stop, and
`Add` refuses (`InvalidArgument`) an account whose removal is not over: await `RemoveAsync` first.
- **The devices of a stop and a removal.** As either begins, nothing more is taken from the devices that no call needs any more (a
  buffer or picture already on its way to the Core still arrives). Each begins to close on a thread of its own, then the phones
  are asked to stop. **Neither task waits for a device**: it waits for the phones (and `StopAsync` for the Bridge), so it ends also
  when a device never closes, and a device may still be closing when it returns. A device that hangs, as it
  closes or as it starts, holds up only its own next start: until it returns, later calls have no microphone and speaker (or no
  camera). When a start returns after its call is over, the device closes, and opens again if a call needs it by then. A device that
  throws as it closes is not tried again. One that hangs, or throws as it closes, may stay open until the process ends.
  Nothing is taken from a device whose start failed.
- **A callback of a device that stalls.** A buffer or picture of one run of a device never goes to a later run: its check and its push
  are one step under a lock of its device, and a new run begins only under it (`WindowsAccounts` and `WindowsPhone`; for your own
  drivers, call `BridgeMedia.OnMicrophone` and `OnPicture` as their callback begins). Only that next run of the device waits for the one that is
  being pushed. That lock holds up no command, and no command or new call drops what is in hand for another call.
  **What does wait:** the native stop of a phone frees it, so it first waits for every call into the Core that is running on that
  phone: a push (a picture, or the sound of a phone of its own), a command, or the statistics of a call, which can take up to 2 s. The Bridge's
  stop waits in the same way for its running commands and the microphone's push. So the tasks of `Phone.StopAsync`,
  `RemoveAsync` and `Accounts.StopAsync` end only after them. A push of sound or a small picture normally takes well under 1 ms,
  a large picture many milliseconds, and more on a busy machine. The calls of these methods return at once, and one phone's wait keeps
  no other phone from being asked to stop.
  **What may still go out:** one buffer or picture of each device that is in hand at a command may go out in the same call. When calls
  overlap or follow each other, it may go out in the next one: when the device keeps running between them, when the second call was
  dialled or answered before it was taken, or when the second is dialled or answered while it is still being pushed. The Core goes by the
  time of the push and takes it as new. Closing this gap needs a time with each push in the C ABI.
- **`BridgeMedia.DeviceFailed`** tells a device that did not start or that threw as it closed (`audio`, `camera`), a speaker that
  failed as it played, and a buffer that the Core refused while a call needed the microphone. It tells nothing because of a stop or a
  removal, nor that a device hangs. Its handler may wait for `StopAsync`: no phone waits for it. `WindowsAccounts.Create` gives the
  app no `BridgeMedia`, so there it is not told.
- **`List` and `Phones` after a stop.** They are empty after a `StopAsync` that succeeded. When the Bridge refused to stop, they still
  name the accounts until a later `StopAsync` succeeds. A removed account is out as soon as `RemoveAsync` is called.
- **A second `RemoveAsync`** of an account whose removal is not over returns the same task: it waits for the first and has its
  result, the failure too. Once the removal is over it does nothing.
- **A stop that fails is final for a phone.** If the Core refuses to stop a phone, the phone is not stopped a second time, and a later
  `Phone.StopAsync` throws that failure again (a repeated `RemoveAsync` does nothing). It
  still tells what the Core had told before, then nothing more, and a call that had not ended keeps the state it had. Make a new
  phone to go on. Only a refusal of the Bridge's stop is tried again by a later `Accounts.StopAsync`.
- **A wait that faults.** It is the change described under "Changed: waits can fail with `PhoneError.Stopped`" above, and it holds
  for the calls of an `Accounts` too (`Accounts.DialAsync` included): after a stop that failed, a call that has not ended keeps its
  last `State`, and `WaitEndedAsync`, `WaitConnectedAsync` and `DialAsync` throw `PhoneException` instead of waiting for ever.
- **The `SynchronizationContext`.** A phone tells its changes (`PropertyChanged`) on the `SynchronizationContext` that was current
  when it was made, or on its own loop's thread when there was none. After a `StopAsync` that succeeded, no handler runs on the loop,
  and the phone has already posted every notice; the context runs them in its turn. Code that awaits `StopAsync` on a context that
  runs its posts in order comes after them; code that awaits it elsewhere may come before. A context that refuses a post (one whose
  thread has ended) loses that notice, which is written with `Trace.TraceError`; no stop or dispose throws for it.

**Handlers.** Do not block in a `PropertyChanged` handler or in a reader of `Events` (`Wait()`, `.Result`, a lock another handler
holds): the phone's next change, the end of a call and `StopAsync` wait for the handler, so one that waits for them waits for ever.
Make it `async` and await. `StopAsync` and `RemoveAsync` wait for the handlers too, so await them in a handler, never block on them.
`PushAudio` waits for no handler.

**The library.** `wisesip_native` must be the one that comes with the package. The first `Phone` or `Accounts` checks it and throws a
`WiseSipException` that names the version or the functions that are missing, instead of failing at the first command.

The tests run in the Linux container and, with `wisesip.dll`, on Windows CI (`.github/workflows/windows.yml`). No Windows machine with
real devices was used.

## Windows: devices, call screens and toasts (`WiseSip.Windows`)

`WiseSip.Windows` (target `net10.0-windows10.0.19041.0`, Windows App SDK `Microsoft.WindowsAppSDK` 2.7.0) runs the machine's
microphone, speaker and camera and holds the WinUI 3 controls.

```csharp
using WiseSip;
using WiseSip.Windows;

Phone phone = WindowsPhone.Create(new Account("1001", "secret", "sip.example.com"), MediaOptions.Automatic);
using IncomingCallToasts toasts = phone.EnableIncomingCallToasts();   // a toast with Answer and Decline for each incoming call
// In a window: new IncomingCallView(call) while it rings, then new CallView(call, phone).
```

| Piece | What it is |
|---|---|
| `CallView(call, phone)` | The call screen: remote picture or name, state text (calling, the running clock, on hold, how it ended), mute, camera, hold or resume, keypad, end, one line of error. Every button has an automation name. |
| `IncomingCallView(call)` | Who calls, "Answer with video" (for a video call), "Answer", "Decline". |
| `VideoView` | Shows the newest frame of `Call.VideoFrames` through a `SoftwareBitmapSource`; set `Call`. |
| `CallViewModel` | The logic of both views, with no UI type: state text, buttons, commands, the error line. Usable with your own UI. |
| `phone.EnableIncomingCallToasts()` | One app notification per ringing call (incoming-call scenario) with "Answer" (audio) and "Decline"; removed when the call stops ringing. Call `AppNotificationManager.Default.Register()` once at start-up. Pass an `IToastSender` to use your own. |

**The devices of `WindowsPhone`** (and of `WindowsAccounts`) begin to close when the Core tells the end of a call, and as `StopAsync` is
called, before the Core is asked to stop; neither waits for them. They do not need the `SynchronizationContext` that the phone was made
on: they close, also at a switch of `IsCameraEnabled`, when that context has ended, throws, drops posts or blocks, and only the
`PropertyChanged` notices still go there. A device opens when the phone has applied the answer: a context that blocks in an earlier
notice, or a handler that blocks on a phone without a context, holds that up. If the Core's events fail without telling a call's end,
the devices stay open until `StopAsync`.

The controls and the real toast sender were written from Microsoft's documentation and have not been compiled or run by the
author; the logic (`CallViewModel`, `IncomingCallToasts`) is tested in the Linux container and on Windows CI.
The sample app is the Avalonia demo, which uses none of these controls: see "The demo" below.

## The demo

`samples/Demo` is an Avalonia desktop app that looks and behaves like the Expo sample (`platforms/expo/wise_sip_demo`), on top of the
`WiseSip` SDK. It runs on macOS and Windows. How to run it, its launch arguments and its tests: `samples/README.md`.
On macOS: `scripts/run-dotnet-demo.sh --simulated` (run from the repository root).

## `MediaOptions`

| Value | Where the phone's media comes from |
|---|---|
| `Custom` (default) | The app: `Phone.PushAudio` and `Phone.PushVideo` send, `Call.AudioFrames` and `Call.VideoFrames` receive. |
| `Synthetic` | A 440 Hz tone and a synthetic camera; nothing to push. |
| `Automatic` | The platform's devices. This package has none: a phone made with it is refused (the `WiseSip.Windows` package runs the devices). |
