"""The phone: one registration and its calls."""

from __future__ import annotations

import asyncio
import contextlib
import ctypes
import threading
import time
from collections.abc import AsyncIterator, Callable, Sequence
from dataclasses import dataclass, field
from types import TracebackType
from typing import ClassVar, Self

from ._core import (
    CallSnapshot,
    Change,
    Core,
    CoreConfig,
    CoreEvent,
    CoreFactory,
    CoreLike,
    EventKind,
    new_entry,
)
from .call import Call
from .types import (
    CallState,
    Direction,
    IceServer,
    PhoneError,
    PhoneErrorCode,
    Registration,
    RegistrationError,
    RegistrationState,
)


@dataclass(frozen=True)
class Account:
    """The identity of one phone: where it registers and as whom. Two accounts are the same
    when their user and domain are (R10); the rest is how that phone connects, as in `Phone`."""

    user: str
    password: str = field(compare=False, repr=False)  # an app may log its accounts
    domain: str
    port: int = field(default=None, compare=False)  # type: ignore[assignment]  # see __post_init__
    transport: str = field(default="udp", compare=False)
    outbound_proxy: str | None = field(default=None, compare=False)
    media_encryption: str = field(default="off", compare=False)
    key_exchange: str = field(default="sdes", compare=False)
    ice: str = field(default="off", compare=False)
    ice_servers: Sequence[IceServer] = field(default=(), compare=False)
    follows_network_changes: bool = field(default=False, compare=False)

    def __post_init__(self) -> None:
        object.__setattr__(self, "ice_servers", tuple(self.ice_servers))
        if self.port is None:  # not given: the transport's own; `port` is always a number
            object.__setattr__(self, "port", 5061 if self.transport == "tls" else 5060)


def _cancel_requested(future: asyncio.Future[None]) -> bool:
    """A task that has been cancelled but has not finished unwinding: joining it would give the
    joiner a CancelledError that nobody asked for."""
    return isinstance(future, asyncio.Task) and future.cancelling() > 0


class Switch:
    """`Phone.muted` or `Phone.camera_enabled`, for setters in any thread at once and in signal
    handlers. In the end the Core has what the last setter said. One value is `private` (muted,
    camera off): when its setter has returned, no older call with the other value takes effect.
    Older: its value was stored in `said` before the private one. The exception is a private
    setter that runs in the middle of a call with the other value of its own thread, of any
    switch of any phone (see `_tell_private`).

    No lock spans a call. A call with the private value is made at once. If calls of this switch
    with the other value were running in other threads by then, it waits for these and is made
    again. They wait for nothing: no push, no callback and no other setter. A thread that is
    inside one, of any switch, does not wait for another, so no threads wait for each other."""

    # The calls with the other value of every switch, and their threads. It holds no switch and
    # no phone. An entry that an interrupt left here is released, so nothing counts it, and the
    # next such call of any switch removes it.
    _anywhere: ClassVar[dict[threading.Lock, int]] = {}

    def __init__(self, value: bool, private: bool, send: Callable[[bool | ctypes.c_bool], None]):
        self.said = ctypes.c_bool(value)  # what the last setter said
        self._version = object()  # another one after each change of it
        self._private = private
        self._send = send
        # those of this switch: the ones that may be in the Core, which a private setter waits for
        self._running: dict[threading.Lock, int] = {}

    @property
    def is_private(self) -> bool:
        return self.said.value == self._private

    def set(self, value: bool, is_open: Callable[[], bool]) -> None:
        """Store `value` first, then look whether there is a Core to tell: the start does the
        opposite, so one of the two tells it."""
        try:
            self.said.value = value
            self._version = object()
            if is_open():
                self.tell()
        except PhoneError:
            raise
        except BaseException:  # an interrupt: what is said to be private has to be
            if self.is_private and is_open():
                with contextlib.suppress(PhoneError):  # stopped: there is nothing to mute
                    self._send(self._private)
            raise

    def tell(self) -> None:
        """Tell the Core what was said last. Another setter may have told it something newer
        before this call took effect, so look again after each call."""
        while True:
            version, value = self._version, self.said.value
            if value == self._private:
                self._tell_private()
            else:
                self._tell_other()
            if self._version is version and self.said.value == value:
                return

    def _tell_other(self) -> None:
        for calls in (self._running, self._anywhere):
            for old in calls.copy():  # an interrupt came between a release and its pop
                if not old.locked():
                    calls.pop(old, None)
        entry = new_entry()
        try:
            # Counted first, then `said` is read, inside the C function, where no signal handler
            # and no other thread can come between. A private setter does the opposite, so either
            # it finds this entry, or this call has the private value too. In `_anywhere` before
            # others can wait for it: from then on this thread waits for nobody.
            self._anywhere[entry] = threading.get_ident()
            self._running[entry] = threading.get_ident()
            self._send(self.said)
        finally:
            entry.release()  # first, as in `NativeHandle`
            self._running.pop(entry, None)
            self._anywhere.pop(entry, None)

    def _tell_private(self) -> None:
        # Before the call: one that has left by now took effect before it.
        running = {entry: who for entry, who in self._running.copy().items() if entry.locked()}
        self._send(self._private)  # before the wait, which an interrupt can end
        if not running:
            return
        anywhere = self._anywhere.copy().items()
        if threading.get_ident() in [who for entry, who in anywhere if entry.locked()]:
            # In a signal handler (or a `__del__`) that came in a call of this thread with the
            # other value, of this switch or another, which goes on only after this. To wait for
            # other threads could be for ever: they could wait for that call. So an older call of
            # this switch in another thread can still take effect. Its own thread then looks
            # again (`tell`) and tells the private value. If the interrupted call is one of this
            # switch, it reads `said` later or has taken effect already, and its thread looks
            # again too, and waits. If it is one of another switch, it does not look at this one.
            return
        for entry in running:
            while entry.locked():  # never taken: an interrupt could leave it locked
                time.sleep(0.0005)
        self._send(self._private)


class Phone:
    """A phone: registers when entered, stops when left. Use it on one event loop; only the
    setters of `muted` and `camera_enabled`, and `hang_up`, `send_audio` and `send_video` of its
    calls, may be used in any thread. Those wait for nothing, but for a mute and a camera that is
    switched off (see `Switch`). A stop waits for those that run; later ones raise STOPPED.

    `transport` is "udp", "tcp" or "tls"; `port` left out is 5061 for "tls", else 5060.
    `media_encryption` (SRTP) is "off", "optional" (encrypted when the far end can, else plain) or
    "required" (encrypted, or no call); all but "off" need transport="tls". `key_exchange` is how
    the calls you make agree on the keys: "sdes" (in the signalling: the servers it passes can read
    them) or "dtls" (between the two ends of the media). A call that comes in is answered with the
    keys it asks for.

    `ice` (RFC 8445) is how the media finds its way through routers, with `ice_servers`. "off":
    media goes to the address in the far end's call description. "on": the best way that works:
    direct, through routers, else by a TURN server; a far end without ICE is called as with "off",
    but with the public address that a server told, if any. "relay_only": by a TURN server only: the
    call description and the media show the far end no address of the phone (SIP's own headers still
    have it), and without a relay there is no call: it ends with CallEndKind.MEDIA. It works over
    every `transport` and with every `media_encryption`. `ice_servers` has one "stun" at most and
    any number for TURN, one for each way to reach it. The list must be right with "off" too, but
    has no effect then; `set_ice_servers` replaces it on a running phone.

    `follows_network_changes`: whether the phone goes on when the device moves to another network.
    Without it a phone that loses its connection to the server stops. With it the app calls
    `network_changed` when there is another network, and a registered phone that has lost its
    connection waits 30 s for that. The library does not watch the networks of the device itself."""

    def __init__(
        self,
        user: str,
        password: str,
        domain: str,
        *,
        port: int | None = None,
        transport: str = "udp",
        media: str = "feed",
        playback_rate: int = 8000,
        outbound_proxy: str | None = None,
        tone_hz: int = 0,
        media_encryption: str = "off",
        key_exchange: str = "sdes",
        ice: str = "off",
        ice_servers: Sequence[IceServer] = (),
        follows_network_changes: bool = False,
        _bridge: int | None = None,
        _core_factory: CoreFactory | None = None,
    ) -> None:
        if transport not in ("udp", "tcp", "tls"):
            raise ValueError(f"transport is 'udp', 'tcp' or 'tls', not {transport!r}")
        if media not in ("feed", "synthetic", "silence"):
            raise ValueError(f"media is 'feed', 'synthetic' or 'silence', not {media!r}")
        if media_encryption not in ("off", "optional", "required"):
            raise ValueError(
                f"media_encryption is 'off', 'optional' or 'required', not {media_encryption!r}"
            )
        if key_exchange not in ("sdes", "dtls"):
            raise ValueError(f"key_exchange is 'sdes' or 'dtls', not {key_exchange!r}")
        if ice not in ("off", "on", "relay_only"):
            raise ValueError(f"ice is 'off', 'on' or 'relay_only', not {ice!r}")
        if media_encryption != "off" and transport != "tls":
            raise ValueError(
                f"media_encryption={media_encryption!r} needs SIP over TLS: transport='tls', "
                f"not {transport!r}"
            )
        self.account = Account(
            user,
            password,
            domain,
            port,  # type: ignore[arg-type]
            transport,
            outbound_proxy,
            media_encryption,
            key_exchange,
            ice,
            ice_servers,
            follows_network_changes,
        )
        self._config = CoreConfig(
            user,
            password,
            domain,
            self.account.port,
            transport,
            playback_rate,
            outbound_proxy,
            media,
            tone_hz,
            _bridge,
            media_encryption,
            key_exchange,
            ice,
            tuple(self.account.ice_servers),
            follows_network_changes,
        )
        # Accounts listens here: (kind, call) with kind "registration", "incoming" or "call".
        self._observer: Callable[[str, Call | None], None] | None = None
        self._core_factory: CoreFactory = _core_factory or Core.make
        self._open_core: Callable[[CoreLike], None] = lambda core: core.open()
        self._core: CoreLike | None = None  # stored before it is opened: no interrupt loses it
        self._opened = False  # commands may use the Core
        self.registration = Registration(RegistrationState.REGISTERING)
        self._calls: dict[int, Call] = {}
        self._incoming: asyncio.Queue[Call | None] = asyncio.Queue()
        self._reg_changed = asyncio.Event()
        self._finished = False
        self._stopping: asyncio.Future[None] | None = None
        self._muted = Switch(False, True, lambda value: self._the_core().set_muted(value))
        self._camera = Switch(True, False, lambda value: self._the_core().set_camera_enabled(value))
        self._last_handle: int | None = None  # the Core's handle, kept after the phone stops
        self._on_stopped: Callable[[Phone], None] | None = None  # told when a stop succeeds
        self._native_done = False  # the native stop has returned OK (whoever awaited it)

    @property
    def calls(self) -> list[Call]:
        """The calls that have not ended."""
        return list(self._calls.values())

    @property
    def handle(self) -> int | None:
        """The Core's phone handle (what a Bridge names its legs by); None before start and
        after stop."""
        return getattr(self._core, "handle", None)

    def _the_core(self) -> CoreLike:
        if self._core is None or not self._opened:
            raise PhoneError(PhoneErrorCode.NOT_REGISTERED)
        return self._core

    async def __aenter__(self) -> Self:
        if self._core is not None:
            raise RuntimeError("this phone has been started already")
        core = self._core_factory(self._config, asyncio.get_running_loop(), self._handle)
        if hasattr(core, "on_native_stop"):  # the Core says when its native stop is over
            core.on_native_stop = self._native_stopped
        self._core = core
        try:
            self._open_core(core)
            # Before the values are read (see Switch.set). A new Core is not muted and its
            # camera is enabled; it is told only the opposite.
            self._opened = True
            for switch in (self._muted, self._camera):
                if switch.is_private:
                    switch.tell()
            await self.registered()
        except BaseException:
            if self._opened or core.needs_stop:
                await self.stop()  # __aexit__ does not run when __aenter__ raises
            else:
                self._core = None  # nothing has started: the phone can be entered again
            raise
        return self

    async def __aexit__(
        self,
        exc_type: type[BaseException] | None,
        exc: BaseException | None,
        tb: TracebackType | None,
    ) -> None:
        await self.stop()

    async def registered(self) -> None:
        """Returns once the phone is registered; raises RegistrationError when it is not."""
        while True:
            state = self.registration.state
            if state is RegistrationState.REGISTERED:
                return
            if state is not RegistrationState.REGISTERING:
                raise RegistrationError(self.registration)
            self._reg_changed.clear()
            await self._reg_changed.wait()

    async def stop(self) -> None:
        if self._core is not None:
            stopping = self._stopping
            if (
                stopping is None
                or (stopping.done() and (stopping.cancelled() or stopping.exception() is not None))
                or (not stopping.done() and _cancel_requested(stopping))
            ):  # a stop that failed or was cancelled, also one that is still unwinding, is redone
                self._stopping = asyncio.ensure_future(self._core.stop())
                self._stopping.add_done_callback(self._stop_done)
            await asyncio.shield(self._stopping)
        self._finish()

    def _stop_done(self, stopping: asyncio.Future[None]) -> None:
        if stopping.cancelled() or stopping.exception() is not None:
            return
        self._native_stopped()

    def _native_stopped(self) -> None:
        """The native stop has returned OK: told by the Core, which does so also when the task
        that awaited it was cancelled."""
        self._native_done = True
        if self._on_stopped is not None:
            self._on_stopped(self)

    async def dial(self, target: str, *, video: bool = False) -> Call:
        """start_call, then wait until the call is answered. Raises CallFailed when it ends first."""
        call = self.start_call(target, video=video)
        try:
            await call.connected()
        except BaseException:
            if call.state is not CallState.ENDED:
                try:
                    call.hang_up()
                except PhoneError:
                    pass
            raise
        return call

    @property
    def muted(self) -> bool:
        """What was said last. When a setter has returned after it said True, the microphone is
        not heard, whatever other threads said before that."""
        return self._muted.said.value

    @muted.setter
    def muted(self, value: bool) -> None:
        self._muted.set(value, lambda: self._opened)

    @property
    def camera_enabled(self) -> bool:
        """As `muted`, the other way round: when a setter has returned after it said False, no
        older call enables the camera again."""
        return self._camera.said.value

    @camera_enabled.setter
    def camera_enabled(self, value: bool) -> None:
        self._camera.set(value, lambda: self._opened)

    def set_ice_servers(self, servers: Sequence[IceServer]) -> None:
        """Replace the servers for ICE, all of them (the passwords of TURN servers often expire).
        Calls that begin from now on ask the new ones; a call that has begun keeps what it got
        from the old ones. An empty list leaves the phone without a server. `account` stays as the
        phone was started. No effect with ice="off".

        Raises PhoneError, and the phone keeps the servers it has: INVALID_ARGUMENT for a host that
        is neither an address nor a name, a port that is none, a text with a NUL, and a TURN server
        without a user or password; UNSUPPORTED for a second "stun"; STOPPED after a stop."""
        self._the_core().set_ice_servers(tuple(servers))

    def network_changed(self) -> None:
        """The device is on another network now and can reach the server from it: call it when the
        new network is there, not when the old one goes. The phone connects anew and registers
        again, and an answered call goes on as the same call; nothing is heard until the far end
        has agreed. A call that has not been answered yet ends. Several calls in a row are one
        move, to the last network.

        Raises PhoneError: WRONG_STATE without `follows_network_changes`; STOPPED after a stop."""
        self._the_core().network_changed()

    def start_call(self, target: str, *, video: bool = False) -> Call:
        """Dial `target`; the call rings in the background. Raises PhoneError when refused."""
        call_id = self._the_core().dial(target, video)
        call = self._calls.get(call_id)
        if call is None:
            snapshot = CallSnapshot(
                call_id, Direction.OUTGOING, CallState.CALLING, video, False, False, False, None,
                target, "",
            )  # fmt: skip
            call = Call(
                self._the_core(),
                snapshot,
                media=self._config.media,
                playback_rate=self._config.playback_rate,
                account=self.account,
            )
            self._calls[call_id] = call
        return call

    async def incoming(self) -> AsyncIterator[Call]:
        """The calls that ring here, as they come; ends when the phone stops."""
        while True:
            call = await self._incoming.get()
            if call is None:
                self._incoming.put_nowait(None)
                return
            yield call

    def _finish(self) -> None:
        if not self._finished:
            self._finished = True
            self._incoming.put_nowait(None)

    def _handle(self, event: CoreEvent) -> None:
        """Runs on the loop, once per event, in the Core's order."""
        if event.kind is EventKind.AUDIO:
            call = self._calls.get(event.call_id)
            if call is not None and event.samples is not None:
                call._on_audio(event.samples)
            return
        if event.kind is EventKind.VIDEO:
            call = self._calls.get(event.call_id)
            if call is not None and event.frame is not None:
                call._on_video(event.frame)
            elif event.frame is not None:
                event.frame.close()  # a picture of a call that is over
            return
        changed = event.registration != self.registration
        self.registration = event.registration
        self._reg_changed.set()
        if changed and self._observer is not None:
            self._observer("registration", None)
        if event.kind is EventKind.CALL and event.call is not None:
            snapshot = event.call
            created_incoming = False
            call = self._calls.get(snapshot.id)
            if call is None:
                if event.change is not Change.CREATED or self._core is None:
                    return
                call = Call(
                    self._core,
                    snapshot,
                    media=self._config.media,
                    playback_rate=self._config.playback_rate,
                    account=self.account,
                )
                self._calls[snapshot.id] = call
                if snapshot.direction is Direction.INCOMING:
                    self._incoming.put_nowait(call)
                    created_incoming = True
            else:
                call._apply(snapshot, event.change, event.stream)
            if snapshot.state is CallState.ENDED:
                del self._calls[snapshot.id]
            if self._observer is not None:
                self._observer("incoming" if created_incoming else "call", call)
        elif event.kind is EventKind.STOPPED:
            self._finish()
