"""The bridge to libwisesip: starts a phone, keeps the callback objects, turns events into
plain Python objects.

The Core calls back on threads of its own. A callback copies what it needs into a `CoreEvent`
and posts it to the event loop with `call_soon_threadsafe`; it touches no asyncio object.
"""

from __future__ import annotations

import asyncio
import atexit
import contextlib
import ctypes
import enum
import threading
import time
import traceback
from collections.abc import Callable
from dataclasses import dataclass
from typing import Any, Protocol

import numpy as np

from . import _abi
from .media import VideoFrame
from .types import (
    CallEnd,
    CallEndKind,
    CallState,
    CallStats,
    Direction,
    IceServer,
    PhoneError,
    PhoneErrorCode,
    Registration,
    RegistrationState,
)


class EventKind(enum.StrEnum):
    REGISTRATION = "registration"
    CALL = "call"
    STOPPED = "stopped"
    AUDIO = "audio"
    VIDEO = "video"


class Change(enum.StrEnum):
    CREATED = "created"
    RINGING = "ringing"
    ANSWERED = "answered"
    HELD = "held"
    RESUMED = "resumed"
    REMOTE_HELD = "remote_held"
    REMOTE_RESUMED = "remote_resumed"
    HOLD_FAILED = "hold_failed"
    ENDED = "ended"
    ICE_INTERRUPTED = "ice_interrupted"
    ICE_FAILED = "ice_failed"
    ICE_RESTORED = "ice_restored"


class Stream(enum.StrEnum):
    """What an ICE_* change is about."""

    AUDIO = "audio"
    VIDEO = "video"


@dataclass(frozen=True)
class CallSnapshot:
    """A call as one event says it is."""

    id: int
    direction: Direction
    state: CallState
    video: bool
    held: bool
    remote_held: bool
    answered: bool
    end: CallEnd | None
    remote: str
    sip_call_id: str


@dataclass(frozen=True)
class CoreEvent:
    kind: EventKind
    registration: Registration
    change: Change | None = None
    call: CallSnapshot | None = None
    stream: Stream | None = None  # of an ICE_* change
    # AUDIO and VIDEO events: the call they belong to and what arrived
    call_id: int = 0
    samples: np.ndarray | None = None
    frame: VideoFrame | None = None


@dataclass(frozen=True)
class CoreConfig:
    user: str
    password: str
    domain: str
    port: int = 5060
    transport: str = "udp"
    playback_rate: int = 8000
    outbound_proxy: str | None = None
    media: str = "feed"
    tone_hz: int = 0
    bridge: int | None = None  # the handle of a started BridgeCore: the phone's audio goes there
    media_encryption: str = "off"
    key_exchange: str = "sdes"
    ice: str = "off"
    ice_servers: tuple[IceServer, ...] = ()
    follows_network_changes: bool = False


class CoreLike(Protocol):
    """What `Phone` and `Call` need of the Core; `tests/fake_core.py` stands in for it."""

    @property
    def needs_stop(self) -> bool: ...
    def open(self) -> None: ...
    def enter(self, entry: threading.Lock) -> int: ...
    def leave(self, entry: threading.Lock) -> None: ...
    def dial(self, target: str, video: bool) -> int: ...
    def answer(self, call_id: int, video: bool) -> None: ...
    def decline(self, call_id: int) -> None: ...
    def hang_up(self, call_id: int) -> None: ...
    def hold(self, call_id: int) -> None: ...
    def resume(self, call_id: int) -> None: ...
    def send_dtmf(self, call_id: int, digits: str) -> None: ...
    def stats(self, call_id: int) -> CallStats: ...
    def set_muted(self, muted: bool | ctypes.c_bool) -> None: ...
    def set_camera_enabled(self, enabled: bool | ctypes.c_bool) -> None: ...
    def set_ice_servers(self, servers: tuple[IceServer, ...]) -> None: ...
    def network_changed(self) -> None: ...
    def push_audio(self, samples: np.ndarray, sample_rate: int) -> None: ...
    def push_video(self, rgba: np.ndarray) -> None: ...
    async def stop(self) -> None: ...


CoreFactory = Callable[
    [CoreConfig, asyncio.AbstractEventLoop, Callable[[CoreEvent], None]], CoreLike
]


_STATUS = {
    _abi.WS_ERR_INVALID_ARGUMENT: PhoneErrorCode.INVALID_ARGUMENT,
    _abi.WS_ERR_STOPPED: PhoneErrorCode.STOPPED,
    _abi.WS_ERR_NOT_REGISTERED: PhoneErrorCode.NOT_REGISTERED,
    _abi.WS_ERR_BUSY: PhoneErrorCode.BUSY,
    _abi.WS_ERR_NO_SUCH_CALL: PhoneErrorCode.NO_SUCH_CALL,
    _abi.WS_ERR_WRONG_STATE: PhoneErrorCode.WRONG_STATE,
    _abi.WS_ERR_UNSUPPORTED: PhoneErrorCode.UNSUPPORTED,
    _abi.WS_ERR_IN_CALLBACK: PhoneErrorCode.IN_CALLBACK,
    _abi.WS_ERR_MERGED: PhoneErrorCode.MERGED,
    _abi.WS_ERR_NOT_MERGED: PhoneErrorCode.NOT_MERGED,
}
_REGISTRATION = {
    _abi.WS_REG_REGISTERING: RegistrationState.REGISTERING,
    _abi.WS_REG_REGISTERED: RegistrationState.REGISTERED,
    _abi.WS_REG_FAILED: RegistrationState.FAILED,
    _abi.WS_REG_LOST: RegistrationState.LOST,
    _abi.WS_REG_STOPPED: RegistrationState.STOPPED,
}
_DIRECTION = {_abi.WS_OUTGOING: Direction.OUTGOING, _abi.WS_INCOMING: Direction.INCOMING}
_STATE = {
    _abi.WS_CALL_CALLING: CallState.CALLING,
    _abi.WS_CALL_RINGING: CallState.RINGING,
    _abi.WS_CALL_INCOMING: CallState.INCOMING,
    _abi.WS_CALL_ACTIVE: CallState.ACTIVE,
    _abi.WS_CALL_ENDED: CallState.ENDED,
}
_END = {
    _abi.WS_END_LOCAL_HANGUP: CallEndKind.LOCAL_HANGUP,
    _abi.WS_END_REMOTE_HANGUP: CallEndKind.REMOTE_HANGUP,
    _abi.WS_END_DECLINED: CallEndKind.DECLINED,
    _abi.WS_END_BUSY: CallEndKind.BUSY,
    _abi.WS_END_NOT_FOUND: CallEndKind.NOT_FOUND,
    _abi.WS_END_REJECTED: CallEndKind.REJECTED,
    _abi.WS_END_NO_ANSWER: CallEndKind.NO_ANSWER,
    _abi.WS_END_CANCELLED: CallEndKind.CANCELLED,
    _abi.WS_END_MISSED: CallEndKind.MISSED,
    _abi.WS_END_LOCAL_DECLINED: CallEndKind.LOCAL_DECLINED,
    _abi.WS_END_NETWORK: CallEndKind.NETWORK,
    _abi.WS_END_MEDIA: CallEndKind.MEDIA,
    _abi.WS_END_INVALID_TARGET: CallEndKind.INVALID_TARGET,
    _abi.WS_END_MEDIA_TIMEOUT: CallEndKind.MEDIA_TIMEOUT,
    _abi.WS_END_SESSION_EXPIRED: CallEndKind.SESSION_EXPIRED,
    _abi.WS_END_NO_ACK: CallEndKind.NO_ACK,
    _abi.WS_END_REGISTRATION_LOST: CallEndKind.REGISTRATION_LOST,
    _abi.WS_END_PHONE_STOPPED: CallEndKind.PHONE_STOPPED,
}
_CHANGE = {
    _abi.WS_CHANGE_CREATED: Change.CREATED,
    _abi.WS_CHANGE_RINGING: Change.RINGING,
    _abi.WS_CHANGE_ANSWERED: Change.ANSWERED,
    _abi.WS_CHANGE_HELD: Change.HELD,
    _abi.WS_CHANGE_RESUMED: Change.RESUMED,
    _abi.WS_CHANGE_REMOTE_HELD: Change.REMOTE_HELD,
    _abi.WS_CHANGE_REMOTE_RESUMED: Change.REMOTE_RESUMED,
    _abi.WS_CHANGE_HOLD_FAILED: Change.HOLD_FAILED,
    _abi.WS_CHANGE_ENDED: Change.ENDED,
    _abi.WS_CHANGE_ICE_INTERRUPTED: Change.ICE_INTERRUPTED,
    _abi.WS_CHANGE_ICE_FAILED: Change.ICE_FAILED,
    _abi.WS_CHANGE_ICE_RESTORED: Change.ICE_RESTORED,
}
_STREAM = {_abi.WS_STREAM_AUDIO: Stream.AUDIO, _abi.WS_STREAM_VIDEO: Stream.VIDEO}
_TRANSPORT = {
    "udp": _abi.WS_TRANSPORT_UDP,
    "tcp": _abi.WS_TRANSPORT_TCP,
    "tls": _abi.WS_TRANSPORT_TLS,
}
_MEDIA_ENCRYPTION = {
    "off": _abi.WS_MEDIA_ENCRYPTION_OFF,
    "optional": _abi.WS_MEDIA_ENCRYPTION_OPTIONAL,
    "required": _abi.WS_MEDIA_ENCRYPTION_REQUIRED,
}
_KEY_EXCHANGE = {"sdes": _abi.WS_KEY_EXCHANGE_SDES, "dtls": _abi.WS_KEY_EXCHANGE_DTLS}
_ICE = {
    "off": _abi.WS_ICE_OFF,
    "on": _abi.WS_ICE_ON,
    "relay_only": _abi.WS_ICE_RELAY_ONLY,
}
_ICE_SERVER = {
    "stun": _abi.WS_ICE_SERVER_STUN,
    "turn_udp": _abi.WS_ICE_SERVER_TURN_UDP,
    "turn_tcp": _abi.WS_ICE_SERVER_TURN_TCP,
    "turn_tls": _abi.WS_ICE_SERVER_TURN_TLS,
}
# what `media` sets the Core's inputs to: (audio, video) of ws_phone_set_inputs
_INPUTS = {"feed": (0, 0), "synthetic": (1, 1), "silence": (2, 0)}


def _text(raw: bytes | None) -> str:
    return raw.decode("utf-8", "replace") if raw else ""


def _arg(text: str) -> bytes:
    """A string for the C side: UTF-8 without a NUL (which would cut it short)."""
    if "\0" in text:
        raise PhoneError(PhoneErrorCode.INVALID_ARGUMENT)
    try:
        return text.encode("utf-8")
    except UnicodeEncodeError:
        raise PhoneError(PhoneErrorCode.INVALID_ARGUMENT) from None


def _ice_servers(servers: tuple[IceServer, ...]) -> Any:
    """The list as the library reads it: an array of pointers, which keeps alive what they point
    to. Refused here is only what the C types would change; the rest is for the library."""
    array = (ctypes.POINTER(_abi.WsIceServer) * len(servers))()
    for n, server in enumerate(servers):
        if not 0 <= server.port <= 0xFFFF:
            raise PhoneError(PhoneErrorCode.INVALID_ARGUMENT)
        array[n] = ctypes.pointer(
            _abi.WsIceServer(
                struct_size=ctypes.sizeof(_abi.WsIceServer),
                kind=_ICE_SERVER[server.kind],
                host=_arg(server.host),
                port=server.port,
                reserved=0,
                username=_arg(server.user),
                password=_arg(server.password),
            )
        )
    return array


def _check(status: int) -> None:
    if status == _abi.WS_OK:
        return
    code = _STATUS.get(status)
    if code is None:  # a status this package does not know
        text = _abi.lib.ws_status_text(status).decode("utf-8", "replace")
        raise RuntimeError(f"libwisesip answered status {status}: {text}")
    raise PhoneError(code)


# Every Core from before its ws_phone_start until its ws_phone_stop has returned OK. The Core's
# threads call its callbacks until then, so a phone that is dropped without stop() must not free
# them: the registry keeps the Core (and with it the callback objects) alive, and a stop at
# interpreter exit ends the phone (see _stop_leftovers). It has no lock: an interrupt could leave
# one locked, and `add`, `discard` and `copy` are each one step.
_RUNNING: set[Core] = set()
_exiting = False  # set before the exit copies the registries: no start begins after that
# At exit all phones are stopped at once, then all Bridges, then the library's callbacks are shut
# off. A phone whose server is silent takes the Core about 5 s to stop (its unregister waits for
# an answer), so the phones get 8 s together; the Bridges, which stop in milliseconds once no
# phone names them, get 1 s; the last step gets 1 s (see the atexit registrations below). The worst case for
# the exit's duration is therefore 10 s, and it is only reached when a stop hangs.
# What is not stopped by then is pinned (its callbacks stay referenced), unless an interrupt ends
# the stops early: what is left is then neither stopped nor pinned, and may be freed as Python
# ends. The closing of the library's callback gate keeps its threads from calling into the
# interpreter while it finalizes. Only a callback that is still running at the end of its 1 s, or is blocked for
# ever, is left: that is the limit that stays.
_EXIT_STOP_SECONDS = 8.0
_EXIT_BRIDGE_SECONDS = 1.0
_EXIT_CALLBACKS_SECONDS = 1.0


def _stop_leftovers() -> None:
    """At interpreter exit: stop the phones nobody stopped. Each stop runs on a daemon thread
    (ws_phone_stop needs the interpreter lock, which this thread gives up while it waits), and
    all are given `_EXIT_STOP_SECONDS` together, so a stop that hangs cannot hold the exit. A
    start that meets this is either in the copies (and waited for) or refused with STOPPED.
    The library's callbacks are shut off after this, by a handler of their own (see below)."""
    global _exiting
    _exiting = True
    _stop_all([*_RUNNING.copy()], time.monotonic() + _EXIT_STOP_SECONDS)
    # the Bridges after their phones: ws_bridge_stop is refused while a phone still names one
    _stop_all([*_LIVE_BRIDGES.copy()], time.monotonic() + _EXIT_BRIDGE_SECONDS)


def _absorb_pending_interrupt() -> None:
    """Does nothing, and runs first among this module's handlers. A SIGINT that is pending when the
    exit begins is raised in the first Python code that runs (a handler registered later than this
    one, if there is one, otherwise this function), not in the stops: atexit prints it and goes on
    with the next handler. Only an interrupt that is already pending is taken here; one that
    comes while the stops run still ends `_stop_leftovers` early (its remaining stops and their
    pinning are skipped; those objects may be freed as Python ends), but it cannot skip the
    closing of the callbacks."""


def _stop_all(things: list[Any], deadline: float) -> None:
    """Stop each of `things` (Cores or Bridges) on a thread of its own, together, until
    `deadline`. What is not stopped by then (it timed out, or the stop was refused) is pinned:
    its callbacks stay referenced for the rest of the process, because the library's threads
    may still call them while the interpreter finalizes."""
    outcome: dict[int, int] = {}

    def stop(index: int, thing: Any) -> None:
        try:
            outcome[index] = thing._stop_blocking()
        except BaseException:  # noqa: BLE001 - nothing may escape a thread at exit
            outcome[index] = -1

    threads = [
        threading.Thread(target=stop, args=(index, thing), daemon=True)
        for index, thing in enumerate(things)
    ]
    for thread in threads:
        thread.start()
    for thread in threads:
        thread.join(max(0.0, deadline - time.monotonic()))
    for index, thing in enumerate(things):
        if outcome.get(index) != _abi.WS_OK:
            ctypes.pythonapi.Py_IncRef(ctypes.py_object(thing))


# The last step of the exit is the library's own function, which atexit calls (last in, first out)
# right after `_stop_leftovers`, with no Python frame in between that a signal could be raised in:
# no callback of the library begins from then on, in any thread, and the ones that run are waited
# for, at most `_EXIT_CALLBACKS_SECONDS`. This is the only thing that keeps a native thread out of an
# interpreter that finalizes: a thread that calls a callback then is ended by `PyGILState_Ensure`,
# which the Core cannot survive. The wait is short because a callback of this package only copies
# what it was given and posts it to the loop (microseconds), and it needs the interpreter lock,
# which ctypes gives up for the call. Nothing can add a callback after it: a start that meets the
# exit is refused (STOPPED) or is in the copies above, and a library thread that starts late tells
# nothing. The library answers WS_ERR_WRONG_STATE when a callback still runs at the limit (blocked
# for ever, or in a thread that is frozen): nothing more can be done about that. The function
# object and its argument are kept by atexit; no lock is held over the call. Handlers that were
# registered before this module was imported run after it and get no callbacks.
atexit.register(_abi.lib.ws_callbacks_close, int(_EXIT_CALLBACKS_SECONDS * 1000))
atexit.register(_stop_leftovers)
atexit.register(_absorb_pending_interrupt)


_MANY_ENTRIES = 64


def new_entry() -> threading.Lock:
    """The entry of one call into the library (see `NativeHandle`): its owner releases it when
    the call has returned, and only stops wait for it. It guards nothing else."""
    entry = threading.Lock()
    entry.acquire()
    return entry


class NativeHandle:
    """A `WsPhone*` or a `WsBridge*`, and the calls in flight that use it.

    No lock spans a native call: calls on one handle run side by side (the library allows it), so
    a push never waits for a command, nor a command for a push. Only the stop has to wait, as it
    frees what the calls use. Each call has an entry, made by `new_entry`:

        entry = new_entry()
        try:
            native_function(handle.enter(entry))  # one entry may enter several handles
        finally:
            entry.release()  # first: the call has left every handle
            handle.leave(entry)

    An entry never waits and takes no lock, so it can be made in a callback, and a thread that
    is frozen while Python ends can hold up nobody but a stop. The stop takes the handle away
    (`enter` says STOPPED from then on), then waits for the entries that came before
    (`_wait_for_entries`), then calls the library.

    `entry.release()` is one call of a C function. Python raises a KeyboardInterrupt only between
    such calls, so an interrupt comes either before the `finally` (which then runs) or after the
    release. So keep it the first thing in the `finally`, and not inside a function or a context
    manager of ours.

    An interrupt can also come after a native start has returned and before its pointer is
    stored. So the library writes the pointer into `_out`, which is ours from the beginning, and
    a stop finds it there (`_take`). A stop waits for a start that is running, and a start after
    a stop is refused (`_start_native`)."""

    def __init__(self) -> None:
        self._handle: int | None = None  # what calls use
        self._out = ctypes.c_void_p()  # where the native start writes the pointer
        self._opening: threading.Lock | None = None  # released when the start is over
        self._closed = False  # a stop has been asked for
        self._entries: set[threading.Lock] = set()
        # Only stops take it, to decide which of them has the handle: never for a native call or
        # a wait.
        self._lock = threading.Lock()

    @property
    def handle(self) -> int | None:
        """The native pointer; None once a stop has begun (and before the start). To use it in a
        call, `enter`."""
        return self._handle

    @property
    def needs_stop(self) -> bool:
        """Whether there is something to stop that no stop has taken yet, also when the start was
        interrupted."""
        return bool(self._handle or self._out.value)

    def _start_native(self, registry: set[Any], start: Callable[[], None]) -> None:
        """Run `start`, which makes the native start with `_out`, and all that belongs to it.
        From before that until a stop has succeeded, `registry` keeps this object and its
        callbacks, and the exit stops what it finds there. When this raises, `needs_stop` says
        whether the native start has happened."""
        opening = new_entry()
        try:
            registry.add(self)  # before the library can call back
            # In this order; a stop does the opposite, so either it finds this start and waits for
            # it, or this finds the stop. The same holds for the registry and the exit.
            self._opening = opening
            if self._closed or _exiting:
                raise PhoneError(PhoneErrorCode.STOPPED)
            start()
        except BaseException:
            if not self.needs_stop:  # no stop can have taken it: they wait for the release
                registry.discard(self)
            raise
        finally:
            opening.release()  # first, as with an entry

    def _wait_for_start(self) -> None:
        """For a stop, before it takes the handle."""
        self._closed = True
        opening = self._opening
        if opening is not None:
            with opening:
                pass

    def _take(self) -> int | None:
        """For a stop, under `_lock`: the pointer, which no other stop and no call gets now."""
        handle = self._handle or self._out.value
        self._handle = None
        self._out.value = None
        return handle

    def _stop_blocking(self) -> int:
        raise NotImplementedError

    def _stop_in_background(self) -> None:
        """On a thread of its own, so that it blocks nobody and is never in a callback. Should
        this be interrupted too: the registry still has the object, so the exit stops it."""
        threading.Thread(target=self._stop_blocking, name="wisesip-stop", daemon=True).start()

    def enter(self, entry: threading.Lock) -> int:
        """The handle, which is not freed before `entry` is released; STOPPED once a stop has
        begun."""
        # In this order. The stop does the opposite (it takes the handle away, then copies the
        # entries), so either it finds this entry or this finds no handle.
        self._entries.add(entry)
        if len(self._entries) > _MANY_ENTRIES:  # interrupts came between a release and its leave
            for old in self._entries.copy():
                if not old.locked():
                    self._entries.discard(old)
        handle = self._handle
        if handle is None:
            raise PhoneError(PhoneErrorCode.STOPPED)
        return handle

    def leave(self, entry: threading.Lock) -> None:
        """Forget an entry that has been released (or that never entered)."""
        self._entries.discard(entry)

    def _call(self, name: str, *args: Any) -> int:
        """Run the library function `name` on the handle; STOPPED once a stop has begun. Nothing
        between the entry and the function can wait: what is pushed counts from that moment."""
        function = getattr(_abi.lib, name)
        entry = new_entry()
        try:
            return function(self.enter(entry), *args)  # type: ignore[no-any-return]
        finally:
            entry.release()
            self._entries.discard(entry)

    def _wait_for_entries(self) -> None:
        """For the stop, once it has taken the handle away: wait until no call uses it."""
        for entry in self._entries.copy():
            with entry:
                pass


class Core(NativeHandle):
    """One running phone of libwisesip. Commands run on the caller's thread and return at once,
    from any thread and side by side; events come back on the Core's threads and are posted to
    `loop` as `CoreEvent`s."""

    def __init__(
        self,
        loop: asyncio.AbstractEventLoop,
        handler: Callable[[CoreEvent], None],
        config: CoreConfig | None = None,
    ) -> None:
        super().__init__()
        self._loop = loop
        self._handler = handler
        self._config = config
        # Told (on the loop) when ws_phone_stop has returned OK, whoever still awaits it.
        self.on_native_stop: Callable[[], None] | None = None
        # A stop that is tried again while the first ws_phone_stop still runs waits for it.
        self._stop_done = threading.Event()
        self._stop_done.set()
        self._stop_status = _abi.WS_OK
        self._last_registration = Registration(RegistrationState.REGISTERING)
        self.callbacks_seen = 0  # callbacks that arrived from the Core, whatever became of them
        # Kept for as long as the Core may call them: a collected callback crashes the process.
        self._on_event = _abi.ON_EVENT(self._event_callback)
        self._on_audio = _abi.ON_AUDIO(self._audio_callback)
        self._on_video = _abi.ON_VIDEO(self._video_callback)
        self._callbacks = _abi.WsCallbacks(
            struct_size=ctypes.sizeof(_abi.WsCallbacks),
            reserved=0,
            context=None,
            on_event=self._on_event,
            on_audio=self._on_audio,
            on_video=self._on_video,
        )

    @staticmethod
    def start(
        config: CoreConfig,
        loop: asyncio.AbstractEventLoop,
        handler: Callable[[CoreEvent], None],
    ) -> Core:
        """`make` and `open`; when that raises, what has started is stopped in the background."""
        core = Core.make(config, loop, handler)
        try:
            core.open()
        except BaseException:
            if core.needs_stop:
                core._stop_in_background()
            raise
        return core

    @staticmethod
    def make(
        config: CoreConfig,
        loop: asyncio.AbstractEventLoop,
        handler: Callable[[CoreEvent], None],
    ) -> Core:
        """A Core that `open` starts. Its owner stores it first: then no interrupt loses it."""
        return Core(loop, handler, config)

    def open(self) -> None:
        """Start the phone. When this raises and `needs_stop` is true (an interrupt, or inputs that
        were refused), the phone runs and its owner must stop it."""
        self._start_native(_RUNNING, self._open)

    def _open(self) -> None:
        config = self._config
        assert config is not None
        if not 0 <= config.port <= 0xFFFF:
            raise PhoneError(PhoneErrorCode.INVALID_ARGUMENT)
        proxy = config.outbound_proxy
        ice_servers = _ice_servers(config.ice_servers)
        native = _abi.WsPhoneConfig(
            struct_size=ctypes.sizeof(_abi.WsPhoneConfig),
            transport=_TRANSPORT[config.transport],
            user=_arg(config.user),
            password=_arg(config.password),
            domain=_arg(config.domain),
            port=config.port,
            reserved=0,
            playback_rate=config.playback_rate,
            outbound_proxy=_arg(proxy) if proxy else None,
            ca_file=None,
            bridge=config.bridge,
            tone_hz=config.tone_hz,
            media_encryption=_MEDIA_ENCRYPTION[config.media_encryption],
            key_exchange=_KEY_EXCHANGE[config.key_exchange],
            ice=_ICE[config.ice],
            ice_reserved=0,
            ice_servers=ice_servers,
            ice_server_count=len(ice_servers),
            network_changes=_abi.WS_NETWORK_CHANGES_ON
            if config.follows_network_changes
            else _abi.WS_NETWORK_CHANGES_OFF,
            network_reserved=0,
        )
        _check(
            _abi.lib.ws_phone_start(
                ctypes.byref(native), ctypes.byref(self._callbacks), ctypes.byref(self._out)
            )
        )
        self._handle = self._out.value
        audio, video = _INPUTS[config.media]
        _check(self._call("ws_phone_set_inputs", audio, video))

    # --- events, on the Core's threads
    def _event_callback(self, _context: int | None, event: Any) -> None:
        self.callbacks_seen += 1
        try:
            converted = self._convert(event.contents)
        except Exception:  # noqa: BLE001 - nothing may escape into the Core's thread
            traceback.print_exc()
            return
        if converted is None:
            return
        self._post(converted)

    def _post(self, event: CoreEvent) -> bool:
        """Hand `event` to the loop; False when the loop is closed and nobody is left to tell."""
        try:
            self._loop.call_soon_threadsafe(self._handler, event)
        except RuntimeError:
            return False
        return True

    # --- media, on the Core's media threads: copy, post, return (never wait for the loop)
    def _audio_callback(
        self, _context: int | None, call_id: int, samples: Any, count: int, _rate: int
    ) -> None:
        self.callbacks_seen += 1
        try:
            if not samples or not count:
                return
            copy = np.empty(count, dtype=np.int16)
            ctypes.memmove(copy.ctypes.data, samples, count * 2)
            self._post(
                CoreEvent(EventKind.AUDIO, self._last_registration, call_id=call_id, samples=copy)
            )
        except Exception:  # noqa: BLE001 - nothing may escape into the Core's thread
            traceback.print_exc()

    def _video_callback(self, _context: int | None, call_id: int, frame: Any) -> None:
        self.callbacks_seen += 1
        video: VideoFrame | None = None
        try:
            video = VideoFrame.retain(frame)
            if video is None:
                return
            event = CoreEvent(
                EventKind.VIDEO, self._last_registration, call_id=call_id, frame=video
            )
            if self._post(event):
                video = None  # the loop owns it now
        except Exception:  # noqa: BLE001 - nothing may escape into the Core's thread
            traceback.print_exc()
        finally:
            if video is not None:
                video.close()

    def _convert(self, event: _abi.WsEvent) -> CoreEvent | None:
        reg = event.registration.contents
        state = _REGISTRATION.get(reg.state)
        if state is None:  # a value this package does not know: keep what was last said
            registration = self._last_registration
        else:
            registration = Registration(
                state, reg.sip_status or None, reg.expires_s, _text(reg.reason)
            )
            self._last_registration = registration
        if event.kind == _abi.WS_EVENT_REGISTRATION:
            return CoreEvent(EventKind.REGISTRATION, registration)
        if event.kind == _abi.WS_EVENT_STOPPED:
            return CoreEvent(EventKind.STOPPED, registration)
        if event.kind != _abi.WS_EVENT_CALL or not event.call:
            return None
        info = event.call.contents
        direction = _DIRECTION.get(info.direction)
        call_state = _STATE.get(info.state)
        if direction is None or call_state is None:
            return None
        end = None
        if call_state is CallState.ENDED:
            end = CallEnd(
                # an end this package does not know still has to end the call
                _END.get(info.end, CallEndKind.NETWORK),
                info.sip_status or None,
                _text(info.reason),
                _text(info.report),
            )
        snapshot = CallSnapshot(
            id=info.id,
            direction=direction,
            state=call_state,
            video=bool(info.video),
            held=bool(info.held),
            remote_held=bool(info.remote_held),
            answered=bool(info.answered),
            end=end,
            remote=_text(info.remote),
            sip_call_id=_text(info.sip_call_id),
        )
        return CoreEvent(
            EventKind.CALL,
            registration,
            _CHANGE.get(event.change),
            snapshot,
            _STREAM.get(event.ice_stream),
        )

    # --- commands
    def dial(self, target: str, video: bool) -> int:
        out = ctypes.c_uint64()
        _check(self._call("ws_phone_dial", _arg(target), video, ctypes.byref(out)))
        return out.value

    def answer(self, call_id: int, video: bool) -> None:
        _check(self._call("ws_call_answer", call_id, video))

    def decline(self, call_id: int) -> None:
        _check(self._call("ws_call_decline", call_id))

    def hang_up(self, call_id: int) -> None:
        _check(self._call("ws_call_hang_up", call_id))

    def hold(self, call_id: int) -> None:
        _check(self._call("ws_call_resume", call_id))

    def resume(self, call_id: int) -> None:
        _check(self._call("ws_call_resume", call_id))

    def send_dtmf(self, call_id: int, digits: str) -> None:
        _check(self._call("ws_call_send_dtmf", call_id, _arg(digits)))

    def stats(self, call_id: int) -> CallStats:
        out = _abi.WsStats(struct_size=ctypes.sizeof(_abi.WsStats))
        _check(self._call("ws_call_stats", call_id, ctypes.byref(out)))
        return CallStats(
            has_video=bool(out.has_video),
            duration_ms=out.duration_ms,
            audio_rtp_sent=out.audio_rtp_sent,
            audio_rtp_received=out.audio_rtp_received,
            audio_rtp_lost=out.audio_rtp_lost,
            video_rtp_sent=out.video_rtp_sent,
            video_rtp_received=out.video_rtp_received,
            video_frames_encoded=out.video_frames_encoded,
            video_frames_decoded=out.video_frames_decoded,
            video_keyframes_sent=out.video_keyframes_sent,
            video_pli_sent=out.video_pli_sent,
            video_pli_received=out.video_pli_received,
            video_bytes_sent=out.video_bytes_sent,
        )

    def set_ice_servers(self, servers: tuple[IceServer, ...]) -> None:
        native = _ice_servers(servers)
        _check(self._call("ws_phone_set_ice_servers", native, len(native)))

    def network_changed(self) -> None:
        _check(self._call("ws_phone_network_changed"))

    # A c_bool is read inside the call (see `Switch` in phone.py): hand it on as it is.
    def set_muted(self, muted: bool | ctypes.c_bool) -> None:
        _check(self._call("ws_phone_set_muted", muted))

    def set_camera_enabled(self, enabled: bool | ctypes.c_bool) -> None:
        _check(self._call("ws_phone_set_camera_enabled", enabled))

    def push_audio(self, samples: np.ndarray, sample_rate: int) -> None:
        channels = 1 if samples.ndim == 1 else samples.shape[1]
        _check(
            self._call(
                "ws_phone_push_audio", samples.ctypes.data, samples.shape[0], sample_rate, channels
            )
        )

    def push_video(self, rgba: np.ndarray) -> None:
        height, width = rgba.shape[:2]
        picture = _abi.WsPicture(
            struct_size=ctypes.sizeof(_abi.WsPicture),
            format=_abi.WS_PIXEL_RGBA,
            width=width,
            height=height,
            rotation=0,
            reserved=0,
        )
        # one plane of `height` rows of `4 * width` bytes: exactly what `rgba` holds
        picture.planes[0] = ctypes.cast(rgba.ctypes.data, ctypes.POINTER(ctypes.c_uint8))
        picture.strides[0] = 4 * width
        _check(self._call("ws_phone_push_video", ctypes.byref(picture)))

    def _stop_blocking(self) -> int:
        """Take the handle away (one stop gets it), wait until the calls that use it have
        returned, then stop the phone."""
        self._wait_for_start()
        with self._lock:
            handle = self._take()
            if handle is not None:
                self._stop_done.clear()
        if handle is None:
            self._stop_done.wait()  # a stop that began earlier may still be inside the library
            return self._stop_status
        status = _abi.WS_ERR_WRONG_STATE  # what a stop that raised leaves
        try:
            self._wait_for_entries()
            status = _abi.lib.ws_phone_stop(handle)
            return status
        finally:
            self._stop_status = status
            if status == _abi.WS_OK:  # else it may still call back: the exit pins it
                _RUNNING.discard(self)
            self._stop_done.set()

    async def stop(self) -> None:
        """Runs off the loop's thread, on a thread of its own: it waits for commands and for the
        Core's stop, and must not wait for the app's pool of workers (the loop's default
        executor), which may be full of the app's own jobs."""
        _check(await _in_own_thread(self._loop, self._stop_blocking, self._after_stop))

    def _after_stop(self, status: int | None) -> None:
        # on the loop, when the native stop has finished, also when nobody awaits it any more
        if status == _abi.WS_OK and self.on_native_stop is not None:
            self.on_native_stop()


async def _in_own_thread(
    loop: asyncio.AbstractEventLoop,
    function: Callable[[], int],
    done: Callable[[int | None], None] | None = None,
) -> int:
    """Run `function` (a native stop) on a daemon thread of its own and await it. Every stop gets
    its own thread, so ten phones are asked at once however few workers the app's default
    executor has, and app code that fills that pool cannot hold a stop up. The thread never
    keeps the interpreter alive, and tells a loop that has been closed nothing. `done` runs on
    the loop when the function has returned, also when the awaiting task was cancelled."""
    future: asyncio.Future[int] = loop.create_future()

    def finish(result: int | None, error: BaseException | None) -> None:
        if done is not None:
            done(result)
        if future.done():
            return
        if error is not None:
            future.set_exception(error)
        else:
            assert result is not None
            future.set_result(result)

    def run() -> None:
        result: int | None = None
        error: BaseException | None = None
        try:
            result = function()
        except BaseException as failure:  # noqa: BLE001 - handed to the awaiting task
            error = failure
        with contextlib.suppress(RuntimeError):  # the loop is closed: nobody is left to tell
            loop.call_soon_threadsafe(finish, result, error)

    threading.Thread(target=run, name="wisesip-stop", daemon=True).start()
    return await future


# Bridges that may still call back: a refused stop keeps its ctypes callbacks alive here.
_LIVE_BRIDGES: set[BridgeCore] = set()


class BridgeCore(NativeHandle):
    """One running Bridge of libwisesip: the audio hub of several phones. Commands name phones by
    their `Core.handle` and the id of the call meant (the per-call functions; the Core checks the
    id against the leg's current call). The Bridge calls back on its own thread; a callback copies
    what it needs, never keeps a pointer it was given past its return, and posts to `loop` with
    `call_soon_threadsafe` (the same rule as `Core`): it waits for no other callback and calls
    nothing on the Bridge, so the header's rule (a callback waits for no callback) holds, and
    `ws_bridge_push_audio`, which the header now allows in callbacks, is simply not used there.
    What a mode handler uses is kept alive until `ws_bridge_stop` has returned OK (the object
    stays in `_LIVE_BRIDGES` until then, and pinned at exit when its stop was refused)."""

    def __init__(
        self,
        loop: asyncio.AbstractEventLoop,
        on_audio: Callable[[np.ndarray], None],
        on_mode: Callable[[int, int], None],
    ) -> None:
        super().__init__()
        self._loop = loop
        self._on_audio_handler = on_audio
        self._on_mode_handler = on_mode
        self._stopping: threading.Event | None = None  # set when the stop that runs is over
        # Kept for as long as the Bridge may call them: a collected callback crashes the process.
        self._on_audio = _abi.ON_BRIDGE_AUDIO(self._audio_callback)
        self._on_mode = _abi.ON_BRIDGE_MODE(self._mode_callback)
        self._callbacks = _abi.WsBridgeCallbacks(
            struct_size=ctypes.sizeof(_abi.WsBridgeCallbacks),
            reserved=0,
            context=None,
            on_audio=self._on_audio,
            on_mode=self._on_mode,
        )

    @staticmethod
    def start(
        playback_rate: int,
        tone_hz: int,
        loop: asyncio.AbstractEventLoop,
        on_audio: Callable[[np.ndarray], None],
        on_mode: Callable[[int, int], None],
    ) -> BridgeCore:
        """`on_audio(samples)`: 20 ms of mono int16 at `playback_rate`; `on_mode(phone, mode)`:
        the leg of the phone with that `Core.handle`, a `WS_LEG_*`. Both run on `loop`."""
        bridge = BridgeCore(loop, on_audio, on_mode)
        config = _abi.WsBridgeConfig(
            struct_size=ctypes.sizeof(_abi.WsBridgeConfig),
            playback_rate=playback_rate,
            tone_hz=tone_hz,
        )

        def open_bridge() -> None:
            _check(
                _abi.lib.ws_bridge_start(
                    ctypes.byref(config),
                    ctypes.byref(bridge._callbacks),
                    ctypes.byref(bridge._out),
                )
            )
            bridge._handle = bridge._out.value

        try:
            bridge._start_native(_LIVE_BRIDGES, open_bridge)
        except BaseException:
            if bridge.needs_stop:  # interrupted
                bridge._stop_in_background()
            raise
        return bridge

    def _audio_callback(self, _context: int | None, samples: Any, count: int, _rate: int) -> None:
        try:
            if not samples or not count:
                return
            copy = np.empty(count, dtype=np.int16)
            ctypes.memmove(copy.ctypes.data, samples, count * 2)
            self._loop.call_soon_threadsafe(self._on_audio_handler, copy)
        except RuntimeError:  # the loop is closed: nobody is left to tell
            return
        except Exception:  # noqa: BLE001 - nothing may escape into the Bridge's thread
            traceback.print_exc()

    def _mode_callback(self, _context: int | None, phone: int | None, mode: int) -> None:
        try:
            self._loop.call_soon_threadsafe(self._on_mode_handler, phone or 0, mode)
        except RuntimeError:  # the loop is closed: nobody is left to tell
            return
        except Exception:  # noqa: BLE001 - nothing may escape into the Bridge's thread
            traceback.print_exc()

    def push_audio(self, samples: np.ndarray, sample_rate: int) -> None:
        channels = 1 if samples.ndim == 1 else samples.shape[1]
        _check(
            self._call(
                "ws_bridge_push_audio",
                samples.ctypes.data,
                samples.shape[0],
                sample_rate,
                channels,
            )
        )

    # The routing commands name the call the app meant: the Core checks it against the leg's
    # current call in the same step as the change (WS_ERR_NO_SUCH_CALL when it is not), so a
    # lagging loop cannot route the phone's next call. The functions without the call id stay
    # bound in _abi (they are part of the header) but nothing here uses them.
    def focus_call(self, phone: int, call_id: int) -> None:
        _check(self._call("ws_bridge_focus_call", phone, call_id))

    def merge_calls(self, phones: list[int], call_ids: list[int]) -> None:
        count = len(phones)
        handles = (_abi.WsPhonePtr * count)(*phones)
        ids = (_abi.WsCallId * count)(*call_ids)
        _check(self._call("ws_bridge_merge_calls", handles, ids, count))

    def split_call(self, phone: int, call_id: int) -> None:
        _check(self._call("ws_bridge_split_call", phone, call_id))

    def hold_call(self, phone: int, call_id: int) -> None:
        _check(self._call("ws_bridge_hold_call", phone, call_id))

    def _stop_blocking(self) -> int:
        """Take the handle away (one stop gets it; another one waits for that stop, and tries
        again when it was refused), wait until the calls that use it have returned (a
        ws_phone_start that names the Bridge too), then stop the Bridge. A refusal (WRONG_STATE
        while a phone still names it) gives the handle back: the Bridge runs and is usable."""
        self._wait_for_start()
        while True:
            with self._lock:
                running = self._stopping
                if running is None:
                    handle = self._take()
                    if handle is None:
                        return _abi.WS_OK
                    over = self._stopping = threading.Event()
                    break
            running.wait()
        status = _abi.WS_ERR_WRONG_STATE  # what a stop that raised leaves
        try:
            self._wait_for_entries()
            status = _abi.lib.ws_bridge_stop(handle)
            return status
        finally:
            with self._lock:
                if status != _abi.WS_OK:
                    self._handle = handle
                else:
                    _LIVE_BRIDGES.discard(self)  # it calls back no more
                self._stopping = None
            over.set()

    async def stop(self) -> None:
        """Runs on a thread of its own (not the app's pool): it waits for the calls and for the
        callback that are running."""
        _check(await _in_own_thread(self._loop, self._stop_blocking))
