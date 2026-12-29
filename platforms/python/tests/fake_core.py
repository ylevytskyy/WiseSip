"""A stand-in for the Core: the test posts the events, the phone's commands are recorded."""

from __future__ import annotations

import asyncio
import ctypes
import threading
from collections.abc import Callable

import numpy as np

from wisesip import (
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
from wisesip._core import (
    CallSnapshot,
    Change,
    CoreConfig,
    CoreEvent,
    EventKind,
    NativeHandle,
    Stream,
)

REGISTERED = Registration(RegistrationState.REGISTERED, expires=300)
STOPPED = Registration(RegistrationState.STOPPED)


def end(kind: CallEndKind, sip_status: int | None = None) -> CallEnd:
    return CallEnd(kind, sip_status, kind.value, "")


class FakeHandle(NativeHandle):
    """As the real one: the stop takes `handle` away, then waits for the calls that use it, then
    frees it (`freed`)."""

    def __init__(self, handle: int) -> None:
        super().__init__()
        self._handle = handle
        self.freed = False

    def open(self) -> None:
        """As `Core.open`: a fake has started when it is made."""

    def _take_handle(self) -> None:
        self._handle = None
        self._wait_for_entries()
        self.freed = True


class FakeCore(FakeHandle):
    def __init__(
        self,
        config: CoreConfig,
        loop: asyncio.AbstractEventLoop,
        handler: Callable[[CoreEvent], None],
        handle: int = 1,
        log: list[str] | None = None,
    ) -> None:
        super().__init__(handle)
        self.config = config
        self._log = log if log is not None else []
        self.loop = loop
        self._handler = handler
        self.commands: list[tuple[object, ...]] = []
        self.registration = REGISTERED
        self._next_id = 1
        self._live: set[int] = set()
        self._stopped = False
        loop.call_soon(self.post, CoreEvent(EventKind.REGISTRATION, REGISTERED))

    def post(self, event: CoreEvent) -> None:
        """Deliver an event as the Core would: on the loop, after the current callback."""
        self._handler(event)

    def post_call(
        self,
        change: Change,
        call_id: int,
        state: CallState,
        *,
        direction: Direction = Direction.INCOMING,
        video: bool = False,
        held: bool = False,
        remote_held: bool = False,
        answered: bool = False,
        end: CallEnd | None = None,
        remote: str = "sip:1002@fake",
        stream: Stream | None = None,
    ) -> None:
        snapshot = CallSnapshot(
            call_id, direction, state, video, held, remote_held, answered, end, remote, "cid"
        )
        if state is CallState.ENDED:
            self._live.discard(call_id)
        self.post(CoreEvent(EventKind.CALL, self.registration, change, snapshot, stream))

    # --- CoreLike
    def dial(self, target: str, video: bool) -> int:
        self.commands.append(("dial", target, video))
        if self._live:
            raise PhoneError(PhoneErrorCode.BUSY)
        call_id = self._next_id
        self._next_id += 1
        self._live.add(call_id)
        snapshot = CallSnapshot(
            call_id, Direction.OUTGOING, CallState.CALLING, video, False, False, False, None,
            target, "cid",
        )  # fmt: skip
        # The Core's CREATED event may be delivered before dial has returned the id.
        self.loop.call_soon(
            self.post, CoreEvent(EventKind.CALL, self.registration, Change.CREATED, snapshot)
        )
        return call_id

    def answer(self, call_id: int, video: bool) -> None:
        self.commands.append(("answer", call_id, video))

    def decline(self, call_id: int) -> None:
        self.commands.append(("decline", call_id))

    def hang_up(self, call_id: int) -> None:
        self.commands.append(("hang_up", call_id))

    def hold(self, call_id: int) -> None:
        if self.handle is None:
            raise PhoneError(PhoneErrorCode.STOPPED)
        self.commands.append(("hold", call_id))

    def resume(self, call_id: int) -> None:
        self.commands.append(("resume", call_id))

    def push_audio(self, samples: np.ndarray, sample_rate: int) -> None:
        self.commands.append(("push_audio", len(samples), sample_rate))

    def push_video(self, rgba: np.ndarray) -> None:
        self.commands.append(("push_video", rgba.shape))

    def send_dtmf(self, call_id: int, digits: str) -> None:
        self.commands.append(("send_dtmf", call_id, digits))

    def stats(self, call_id: int) -> CallStats:
        raise PhoneError(PhoneErrorCode.WRONG_STATE)

    def set_muted(self, muted: bool | ctypes.c_bool) -> None:
        self.commands.append(("set_muted", bool(getattr(muted, "value", muted))))

    def set_camera_enabled(self, enabled: bool | ctypes.c_bool) -> None:
        self.commands.append(("set_camera_enabled", bool(getattr(enabled, "value", enabled))))

    def set_ice_servers(self, servers: tuple[IceServer, ...]) -> None:
        self.commands.append(("set_ice_servers", servers))

    def network_changed(self) -> None:
        self.commands.append(("network_changed",))

    async def stop(self) -> None:
        if self._stopped:
            return
        self._stopped = True
        await self.loop.run_in_executor(None, self._take_handle)
        self._log.append(f"core {self.config.user} stop")  # as ws_phone_stop: nothing uses it
        self.registration = STOPPED
        self.post(CoreEvent(EventKind.REGISTRATION, STOPPED))
        self.post(CoreEvent(EventKind.STOPPED, STOPPED))


class FakeFactory:
    """`Phone(..., _core_factory=FakeFactory())`; `.core` is the FakeCore once the phone starts.
    Several phones may share one factory: `.cores` holds each, with handles 101, 102, ..."""

    def __init__(self, log: list[str] | None = None) -> None:
        self.core: FakeCore | None = None
        self.cores: list[FakeCore] = []
        self.log = log

    def __call__(
        self,
        config: CoreConfig,
        loop: asyncio.AbstractEventLoop,
        handler: Callable[[CoreEvent], None],
    ) -> FakeCore:
        self.core = FakeCore(config, loop, handler, 100 + len(self.cores) + 1, self.log)
        self.cores.append(self.core)
        return self.core


class FakeBridge(FakeHandle):
    """A stand-in for BridgeCore: commands are recorded, `refuse` makes the next command fail,
    `post_mode` is the Bridge's on_mode callback."""

    def __init__(self, log: list[str] | None = None) -> None:
        super().__init__(9000)
        self.commands: list[tuple[object, ...]] = []
        self.refuse: PhoneErrorCode | None = None
        self.started: tuple[int, int] | None = None
        self.on_audio: Callable[[np.ndarray], None] | None = None
        self.on_mode: Callable[[int, int], None] | None = None
        self.loop: asyncio.AbstractEventLoop | None = None
        self._log = log if log is not None else []
        self.started_phones = 0
        self.named: list[tuple[object, ...]] = []  # the commands with the call ids they named

    def factory(
        self,
        playback_rate: int,
        tone_hz: int,
        loop: asyncio.AbstractEventLoop,
        on_audio: Callable[[np.ndarray], None],
        on_mode: Callable[[int, int], None],
    ) -> FakeBridge:
        """`Accounts(_bridge_factory=bridge.factory)`."""
        self.started = (playback_rate, tone_hz)
        self.loop = loop
        self.on_audio = on_audio
        self.on_mode = on_mode
        return self

    def post_mode(self, phone: int, mode: int) -> None:
        assert self.on_mode is not None
        self.on_mode(phone, mode)

    def _command(self, *command: object) -> None:
        self.commands.append(command)
        if self.refuse is not None:
            raise PhoneError(self.refuse)

    def push_audio(self, samples: np.ndarray, sample_rate: int) -> None:
        self._command("push_audio", samples, sample_rate)

    def focus(self, phone: int) -> None:
        self._command("focus", phone)

    def merge(self, phones: list[int]) -> None:
        self._command("merge", list(phones))

    def split(self, phone: int) -> None:
        self._command("split", phone)

    def hold(self, phone: int) -> None:
        self._command("hold", phone)

    # What Accounts calls: the call's own id comes with the phone (the Core checks it).
    def focus_call(self, phone: int, call: int) -> None:
        self.named.append(("focus", phone, call))
        self.focus(phone)

    def split_call(self, phone: int, call: int) -> None:
        self.named.append(("split", phone, call))
        self.split(phone)

    def hold_call(self, phone: int, call: int) -> None:
        self.named.append(("hold", phone, call))
        self.hold(phone)

    def merge_calls(self, phones: list[int], calls: list[int]) -> None:
        self.named.append(("merge", list(phones), list(calls)))
        self.merge(list(phones))

    def enter(self, entry: threading.Lock) -> int:
        """Accounts enters the Bridge itself only to start a phone on it."""
        handle = super().enter(entry)
        self.started_phones += 1
        return handle

    async def stop(self) -> None:
        await asyncio.get_running_loop().run_in_executor(None, self._take_handle)
        self._log.append("bridge stop")
