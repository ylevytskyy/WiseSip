# wisesip

Python SDK for WiseSip: a SIP phone for asyncio, a `ctypes` binding over `libwisesip`. Audio and
pictures are `numpy` arrays. Python 3.11 or newer.

## Install from the wheel

The wheel holds the native library (`wisesip/_native/libwisesip.*`) and is tagged for the machine
it was built on (`py3-none-<platform>`), so build it on the system it will run on.

```
scripts/build-python-sdk.sh                      # the library, from the repository root
uv build --wheel --project platforms/python      # writes platforms/python/dist/wisesip-*.whl
uv venv /tmp/env && uv pip install --python /tmp/env/bin/python platforms/python/dist/wisesip-*.whl
```

`WISESIP_LIBRARY` names a library file to load instead of the one inside the package.

## The echo bot

`examples/echo-bot/` is a standalone `uv` project (`echo_bot.py`) that registers, answers every
incoming call and sends the caller's audio back. It prints one line per call when the call ends. It installs `wisesip`
from the built wheel in `platforms/python/dist` only (never from a public index):

```
scripts/build-python-sdk.sh
uv build --wheel --project platforms/python -o platforms/python/dist
cd platforms/python/examples/echo-bot
uv run echo_bot.py USER PASSWORD DOMAIN --port 5060
```

## An outgoing call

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

## TLS and encrypted media

```python
Phone("1001", "secret", "pbx.example.com", transport="tls", media_encryption="required")
```

- `transport="tls"` is SIP over TLS. `port` left out is then 5061 (5060 for `"udp"` and `"tcp"`). An
  `Account` keeps its port in `dataclasses.replace(account, transport=...)`, so give the new port there too. The server's certificate must name `domain` (or the host of `outbound_proxy`, when there is
  one) and be trusted by the system; otherwise the registration fails.
- For a private CA, set the environment variable `SSL_CERT_FILE` to its PEM file before the phone starts: the library then trusts that
  file (and the folders of `SSL_CERT_DIR`, if that is set) **instead of** the system's certificates, for a TURN server over TLS too. It counts for the whole process: Python's own
  `ssl` reads it too, so other TLS connections of your program may then fail.
- `media_encryption` (SRTP) is `"off"` (the default: plain RTP), `"optional"` (encrypted when the far end can, else plain: the server, or a
  proxy on the way, can make a call plain) or `"required"` (encrypted, or no call). All but `"off"` raise `ValueError` without `transport="tls"`.
- `key_exchange` is what the calls you make ask for: `"sdes"` (the default: the keys travel in the signalling, where the servers it passes can
  read them) or `"dtls"` (the two ends of the media agree on them). They ask for that one way only, so an `"optional"` call to a far end that
  knows only the other is plain or refused. A call that comes in is answered with the keys **it** asks for, so `"dtls"`
  does not keep an incoming call from using SDES. Through Asterisk, `"dtls"` from behind NAT needs [ICE](#behind-a-router): without it use `"sdes"` there.
- `Account` takes the same settings for a phone of an `Accounts`. The package does not say whether an `"optional"` call is encrypted.
  More in [Encrypted media](../../docs/srtp.md).

## Behind a router

```python
servers = [
    IceServer("stun", "stun.example.com"),
    IceServer("turn_udp", "turn.example.com", user="anna", password="secret"),
]
Phone("1001", "secret", "pbx.example.com", ice="on", ice_servers=servers)
```

- `ice="on"` lets a call find a way through the router, or go through a TURN server. `"relay_only"` always takes the TURN server, and `"off"` is
  the default. `Account` takes both settings too.
- `phone.set_ice_servers(servers)` replaces the servers while the phone runs, for the calls that begin afterwards.
- `call.audio_path` and `call.video_path` are `MediaPath.INTERRUPTED` or `MediaPath.FAILED` when the way is lost or was not found.
- With `follows_network_changes=True` the phone and its calls go on in another network: call `phone.network_changed()` when the device has one.
  Without it the phone stops when its connection is lost.
- More in [Calls through NAT](../../docs/nat.md#from-net-and-python).

## Several accounts

`Accounts` holds one `Phone` for each account and one audio Bridge under them. What call waiting, focus, merge and split do, what
`stop` and `remove` mean, and the errors are in "Several accounts, in every SDK" in [`docs/multi-account.md`](../../docs/multi-account.md). Here are the names in
Python. A refused command raises `PhoneError` with a `PhoneErrorCode` (`NO_SUCH_CALL`, `WRONG_STATE`, `MERGED`, `NOT_MERGED`, `STOPPED`,
`INVALID_ARGUMENT`, `BUSY`, `NOT_REGISTERED`).

```python
import asyncio

from wisesip import Account, Accounts


async def main() -> None:
    one = Account("1001", "secret", "pbx.example.com")
    two = Account("1002", "secret", "pbx.example.com")
    async with Accounts(media="synthetic") as accounts:  # leaving it, even by an exception, stops
        await accounts.add(one)  # returns when the account is registered
        await accounts.add(two)
        first = await accounts.dial(one, "2001")  # returns when it is answered
        second = await accounts.dial(two, "2002")  # answering the second holds the first
        accounts.focus(first)  # the first is heard again, the second is held
        first.hold()
        first.resume()
        accounts.merge([first, second])  # one conference
        accounts.split(second)  # the second alone again, the first is held
        second.hang_up()


asyncio.run(main())
```

- `add` waits until the account is registered and raises `RegistrationError` if it is not (the account is then not in the list).
  `accounts.list` and `accounts.phones` are in the order of `add`. `start_call` (without waiting) and `dial` take `video=False` by
  default, unlike the other SDKs.
- `events()` is an async generator of `AccountEvent` (`kind` is `"registration"`, `"incoming"`, `"call"` or `"mode"`); it ends when `stop`
  has stopped the Bridge. `audio()` is the Bridge's speaker (20 ms `int16` arrays at `playback_rate`, 8000 by default) and ends too.
  Each is meant for one reader. `accounts.push_audio` is the Bridge's microphone; `call.send_audio` of a call of an `Accounts` phone raises
  `WRONG_STATE`, and `call.audio` and `call.record()` get nothing there: the received audio is the Bridge's, read it from
  `accounts.audio()`. `phone.muted` leaves out that phone's microphone only. There is no device: you give the audio.
- A hold stops the audio and pictures sent to that call (there is no device to close). `Call.hold` and `Call.resume` on a call of a
  removed phone give `STOPPED`, also when the account was added again. `dial` hangs the call up when the task that waits is cancelled.
  `dial` gives `BUSY` for an account that has a call; `add` waits for the registration, so `NOT_REGISTERED` comes from `start_call` or
  `dial` on an account whose `add` has not returned yet (or from a phone of your own that is not registered).
- `Accounts.hold` of a held call is accepted and tries SIP again, as in the other SDKs; `Call.hold` of one is `WRONG_STATE` unless the
  far end refused the hold. `merge`, `split`, `focus` and `hold` pass the call's id to the Core, which checks it against the phone's current call.
- `stop` stops all phones at once (each takes about 5 s when its server is silent), then the Bridge. After a failure the next
  `stop` tries what is left; the Bridge's refusal keeps `events()` open. `accounts.list` and `accounts.phones` are empty from the
  moment `stop` begins, also after a refused Bridge stop. `remove` takes the account out of `list` at once; a second `remove` of it
  returns at once, does not wait for the first, and does not try again after one that failed (`stop` does).
- **What is sent.** Under an `Accounts` the audio goes only through `accounts.push_audio` (`call.send_audio` and `call.play` are
  `WRONG_STATE` there, and with `media="synthetic"` or `"silence"` so are `call.send_video` and `call.send_audio`: the Core makes the pictures for `"synthetic"` and sends none for `"silence"`; in every mode `tone_hz` makes the Bridge's microphone a tone). With `media="feed"`, pictures come from `call.send_video`. Of what you push, a call sends only what came after its own media started, counted from the moment of your call, not of the capture: do not push a backlog
  (at most 200 ms are kept). Give a picture again after `await call.connected()`, after a resume, and after `phone.camera_enabled` is set
  to true again. After a `focus`, `merge`, resume or unmute, a far end that could not hear the microphone before hears nothing you
  pushed before the command, also when the push and the command run at the same time in two threads. What counts is when your push
  reaches the library. The package first checks and copies what it must (an RGB picture is converted to RGBA), and Python may run
  another thread in between: one push of each of your threads that was on its way when the command came can still count as later
  than the command. `hang_up` stops the sending at once, before the BYE is answered. So do `stop` and `remove`, once the calls that
  are running on that phone have returned (see "Threads"). See "What is sent" in [`docs/multi-account.md`](../../docs/multi-account.md).

**One event loop.** `Accounts` and `Phone` belong to the loop they were made on: call `add`, `remove`, `stop`, `start_call`, `dial` and the
routing commands from it, never from another thread. The Core's callbacks run none of your code: they only post to the loop. So the
rule for your code is the usual one for asyncio: do not block or wait on the loop in a handler (a reader of `events()`, a task of
yours). A blocked loop holds back the events of every account and the end of a `stop`.

**Threads.** These may be called from any thread, for example one that reads a microphone: `accounts.push_audio`, `call.send_audio`,
`call.send_video`, `call.hang_up`, and the setters of `phone.muted` and `phone.camera_enabled`, also while the phone starts. When
several threads set one of these two, the phone ends with the value that `phone.muted` (or `phone.camera_enabled`) shows. When
`phone.muted = True` (or `phone.camera_enabled = False`) has returned, no older call undoes it: no unmute (or camera enable) that the
package had recorded before it. One that another thread has called but that the package has not recorded yet counts as later. For
this the setter waits for the calls of other threads that unmute that phone (or enable its camera) and are running in the library;
these wait for nothing, and it waits for no push. It also works in a signal handler, with one exception: a handler (or a `__del__`)
that runs in the middle of an unmute or a camera enable, of any phone, on its own thread does not wait for other threads. An older
unmute (or camera enable) of another thread can then still apply for a moment, until that other thread sees the new value and
applies it. If an interrupt ends a
setter, what `phone.muted` shows as muted is muted, as soon as the unmutes that were running have returned. Push the sound of one microphone from one thread, so that it stays in order. The package holds no lock while it is in the
library. So no command waits for a push, no push waits for a command or for another push, and nothing of one phone waits for another
phone. Apart from those two setters, only a stop waits:

- `stop` and `remove` of a phone wait for the calls that are running on that phone, in every thread: its pushes, its commands, and the
  routing commands that name it. Until these have returned, the phone still sends. The other phones do not wait.
- `Accounts.stop` waits like that for each phone, and then for the `accounts.push_audio` calls that are running.
- A call that comes after the stop has begun raises `STOPPED`; it does not wait. (A phone's stop begins on a thread of its own, just
  after you call it.)

**Interrupts.** A signal handler that raises (Ctrl+C) can interrupt the start of a phone or of an `Accounts`. What has started by then is
stopped, and its callbacks stay in memory until that stop has succeeded. After a second interrupt during that, `stop` still knows the
phones of an `Accounts`; anything else that is left is stopped when the program ends. Once that has begun, a new phone or `Accounts` is refused with `STOPPED`.

`VideoFrame.close` does not wait for a `to_ndarray` in another thread: that one finishes, then the picture is given back.

**Await `stop` (or leave `async with`) before the program ends.** A phone that nobody stopped is stopped when the interpreter exits, but with
a limit: all the phones together get 8 s, then the Bridges 1 s, and then the library's callbacks are shut off (`ws_callbacks_close`, an
`atexit` handler of its own that runs right after the stops and waits 1 s at most), so the exit takes 10 s at most. A phone or Bridge whose stop
has not ended by then is left running and referenced, but no native thread calls into the interpreter any more, unless it is already
inside a callback when that second is over (a callback that is blocked for ever, or too slow, is not waited for any longer, and a thread
inside it can still crash the process). Before, a hanging stop made the process crash on Linux (`FATAL: exception not rethrown`, exit
code -6, sometimes -11). On Linux aarch64 with glibc and Python 3.13.5, with the stops' limits lowered to 1 s, an earlier build whose close
did nothing crashed 12, 20, 18 and 16 of 20 exits (a push that never returns, a Bridge stop that hangs, a phone stop that hangs, a phone
stop that hangs in a call); with the close, 400 such exits (100 each) and 100 normal exits all ended with exit code 0 and nothing on stderr.
Another 200 exits with a SIGINT forced at the exit ended with exit code 0 as well, and the last lines of their stderr were the interrupt's
traceback. With the real limits, two hung phone stops and one hung Bridge stop made the exit last 9.0 s (3 exits), and 10.0 s when a callback
of the Bridge was made to never return as well (3 exits; the test does not show that one was running at the close). What stays true: after that last step no callback arrives, for any phone or Bridge of
the process: no event (not the end of a call, nor `stopped`), no audio and no picture. That includes `atexit` handlers registered before
`wisesip` was imported (they run after it), and a program that embeds Python and also uses libwisesip on its own: it loses its callbacks
for good when Python exits. A SIGINT that is pending when the exit begins is raised in the first Python code that runs: a later-registered
`atexit` handler if there is one, otherwise one that does nothing. Any SIGINT while the stops run, even the first, can skip the remaining
stops and the pinning. Skipped objects may be freed as Python ends, but the closing of the callbacks is not skipped and no new callback can
begin.

**The library.** `import wisesip` raises `ImportError` when `libwisesip` is missing, has another ABI version, or lacks a function the
package uses ("libwisesip has no function ..."). Use the library built with the package (`WISESIP_LIBRARY` names another file).

## The `media` values of `Phone(media=...)`

| `media` | What the phone sends | What you do |
|---|---|---|
| `"feed"` (default) | what you give `call.send_audio` and `call.send_video`, or `call.play` | send the audio and pictures yourself |
| `"synthetic"` | a 440 Hz tone and a test picture, made by the Core | nothing |
| `"silence"` | silence, no picture | nothing |

Received audio and pictures of a `Phone` arrive in every mode (`call.audio`, `call.video_frames`, `call.record`). `Accounts(media=...)`
takes the same values, but a phone of an `Accounts` takes its audio from the Bridge: its microphone is `accounts.push_audio` (or a tone
when `tone_hz` is set), and the received audio is `accounts.audio()`; `call.send_audio`, `call.audio` and `call.record()` do not work there.
Pictures (`call.video_frames`) still arrive for each call.

## Tests

```
scripts/build-python-sdk.sh
uv run --project platforms/python pytest platforms/python/tests
scripts/verify-sdks.sh python python-linux        # also builds and tests the wheel on Linux (Docker)
```

The tests start their own test proxy. To use a server of your own, set `WISESIP_TEST_SERVER` (`host:port`), `WISESIP_TEST_SERVER_KIND`
(`testproxy` or `pbx`, required with the server) and `WISESIP_TEST_USERS` (`user:password,user:password,...`); `scripts/with-testproxy.sh`
sets all three.
