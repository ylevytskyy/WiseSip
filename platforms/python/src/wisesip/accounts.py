"""Several accounts on one Bridge: each is a Phone, and the Bridge decides which call is heard."""

from __future__ import annotations

import asyncio
import threading
import weakref
from collections.abc import AsyncIterator, Callable
from dataclasses import dataclass
from types import TracebackType
from typing import Any, Protocol, Self

import numpy as np

from . import _abi
from ._core import BridgeCore, CoreFactory, CoreLike, new_entry
from .call import Call, Mode
from .media import AudioStream
from .phone import Account, Phone, _cancel_requested
from .types import CallState, Direction, PhoneError, PhoneErrorCode, Registration, RegistrationState

__all__ = ["Account", "AccountEvent", "Accounts", "Mode"]

_MODES = {
    _abi.WS_LEG_IDLE: Mode.IDLE,
    _abi.WS_LEG_HELD: Mode.HELD,
    _abi.WS_LEG_PRIVATE: Mode.PRIVATE,
    _abi.WS_LEG_MERGED: Mode.MERGED,
}


class BridgeLike(Protocol):
    """What Accounts needs of a Bridge; `tests/fake_core.py` stands in for it."""

    @property
    def handle(self) -> int | None: ...
    def push_audio(self, samples: np.ndarray, sample_rate: int) -> None: ...
    def focus_call(self, phone: int, call_id: int) -> None: ...
    def merge_calls(self, phones: list[int], call_ids: list[int]) -> None: ...
    def split_call(self, phone: int, call_id: int) -> None: ...
    def hold_call(self, phone: int, call_id: int) -> None: ...
    def enter(self, entry: threading.Lock) -> int: ...
    def leave(self, entry: threading.Lock) -> None: ...
    async def stop(self) -> None: ...


BridgeFactory = Callable[
    [
        int,
        int,
        asyncio.AbstractEventLoop,
        Callable[[np.ndarray], None],
        Callable[[int, int], None],
    ],
    BridgeLike,
]


@dataclass(frozen=True)
class AccountEvent:
    """Something that happened to one account. `kind` is "registration" (`registration` is
    set), "incoming" (a call rings; `call` is set), "call" (`call` changed) or "mode" (the
    Bridge gave `call` a new `mode`)."""

    account: Account
    kind: str
    call: Call | None = None
    registration: Registration | None = None
    mode: Mode | None = None


class Accounts:
    """Several phones that share one Bridge: at most one call (or one merged group) is heard at
    a time. Use it on one event loop (only `push_audio` may be called from any thread); `async
    with` stops it. Call ids are per phone, so every event and every `Call` carries its
    account."""

    def __init__(
        self,
        *,
        media: str = "feed",
        tone_hz: int = 0,
        playback_rate: int = 8000,
        _bridge_factory: BridgeFactory | None = None,
        _core_factory: CoreFactory | None = None,
    ) -> None:
        self._media = media
        self._tone_hz = tone_hz
        self._playback_rate = playback_rate
        self._bridge_factory: BridgeFactory = _bridge_factory or BridgeCore.start
        self._core_factory = _core_factory
        self._bridge: BridgeLike | None = None
        self._phones: dict[Account, Phone] = {}
        self._events: asyncio.Queue[AccountEvent | None] = asyncio.Queue()
        self._modes: dict[int, Mode] = {}  # the last mode of each live phone handle
        self._speaker = AudioStream()
        self._stopped = False  # stop has begun: every command fails with STOPPED
        self._closed = False  # stop has finished: no more events
        self._stopping: asyncio.Future[None] | None = None
        # Every phone whose Core exists, from the moment it exists until its native stop has
        # succeeded, whatever happens to the task that was stopping it (a failed or cancelled
        # add, remove or stop): the next `stop` stops it again. The Bridge refuses to stop while
        # one is left.
        self._unstopped: list[Phone] = []
        # the cores of every phone this Accounts started: a call of any other is not its call
        self._cores: weakref.WeakSet[Any] = weakref.WeakSet()

    async def __aenter__(self) -> Self:
        self._the_bridge()
        return self

    async def __aexit__(
        self,
        exc_type: type[BaseException] | None,
        exc: BaseException | None,
        tb: TracebackType | None,
    ) -> None:
        await self.stop()

    def _the_bridge(self) -> BridgeLike:
        bridge = self._bridge  # read before the check: a stop gives it up after it sets _stopped
        if self._stopped:
            raise PhoneError(PhoneErrorCode.STOPPED)
        if bridge is None:  # only ever made on the loop's thread
            bridge = self._bridge = self._bridge_factory(
                self._playback_rate,
                self._tone_hz,
                asyncio.get_running_loop(),
                self._on_audio,
                self._on_mode,
            )
        return bridge

    @property
    def list(self) -> list[Account]:
        """The accounts, in the order they were added."""
        return [*self._phones]

    @property
    def phones(self) -> list[Phone]:
        return [*self._phones.values()]

    async def add(self, account: Account) -> Phone:
        """Start a phone for `account` on the Bridge and wait until it is registered (raises
        RegistrationError when it is not; the account is then not in the list). Accounts is used
        on one event loop: call this, `remove` and `stop` from it, never from another thread."""
        bridge = self._the_bridge()
        if account in self._phones:  # an account is its user and domain (R10)
            raise PhoneError(PhoneErrorCode.INVALID_ARGUMENT)
        phone = Phone(
            account.user,
            account.password,
            account.domain,
            port=account.port,
            transport=account.transport,
            media=self._media,
            playback_rate=self._playback_rate,
            outbound_proxy=account.outbound_proxy,
            media_encryption=account.media_encryption,
            key_exchange=account.key_exchange,
            ice=account.ice,
            ice_servers=account.ice_servers,
            follows_network_changes=account.follows_network_changes,
            _bridge=bridge.handle,
            _core_factory=self._core_factory,
        )
        phone._observer = lambda kind, call: self._observe(phone, kind, call)
        phone._on_stopped = self._settle  # a stop the app made itself ends the tracking too
        phone._open_core = lambda core: self._open_core(phone, bridge, core)
        self._phones[account] = phone
        try:
            await phone.__aenter__()
        except BaseException:
            if self._phones.get(account) is phone:
                del self._phones[account]
            self._settle(phone)  # still tracked when its stop did not finish
            raise
        return phone

    def _open_core(self, phone: Phone, bridge: BridgeLike, core: CoreLike) -> None:
        """Start the phone's Core. It runs on the loop without a break, so no `stop` begins
        meanwhile. The phone has its Core, and it is tracked and known as ours (R9), before the
        Core starts: an interrupt at any moment loses no phone, and `stop` stops it before the
        Bridge. The Bridge is entered while `ws_phone_start` names it, so its stop (on a thread
        of its own) waits for that; a Bridge that has begun to stop is STOPPED. (The header: no
        ws_phone_start that names a Bridge during or after its stop.)"""
        if self._stopped:
            raise PhoneError(PhoneErrorCode.STOPPED)
        self._unstopped.append(phone)
        self._cores.add(core)
        entry = new_entry()
        try:
            bridge.enter(entry)
            core.open()
            phone._last_handle = getattr(core, "handle", None)
        finally:
            entry.release()
            bridge.leave(entry)

    async def remove(self, account: Account) -> None:
        """Stop the phone of `account` (only that one); an unknown account is ignored. The account
        leaves `list` at once. A second `remove` of it finds nothing and returns at once: it
        does not wait for the first, and does not try again after one that failed or was
        cancelled (`stop` waits for a stop that is running, and tries again what is left).
        If the account has been added again, a second `remove` stops the new phone."""
        # Out of the list first, then stopped (see _legs). The stop waits for the commands that
        # use the phone, on its own thread (R4).
        phone = self._phones.pop(account, None)
        if phone is None:
            return
        self._forget(phone)
        # a caller's cancel ends only its own wait; the phone stays in `_unstopped` until its
        # stop has succeeded, even when this task is cancelled too
        await asyncio.shield(asyncio.ensure_future(self._stop_phone(phone)))

    async def _stop_phone(self, phone: Phone) -> None:
        await phone.stop()
        self._settle(phone)

    def _settle(self, phone: Phone) -> None:
        """Stop tracking `phone` once it has no Core to stop or its stop has succeeded."""
        stopping = phone._stopping
        done = (
            phone._core is None
            or phone._native_done
            or (
                stopping is not None
                and stopping.done()
                and not stopping.cancelled()
                and stopping.exception() is None
            )
        )
        if done and phone in self._unstopped:
            self._unstopped.remove(phone)

    def _forget(self, phone: Phone) -> None:
        """The phone has stopped or left: drop its mode once, and only while the handle is still
        its own (a phone started later may have been given the same pointer)."""
        handle, phone._last_handle = phone._last_handle, None
        if handle is None or any(p._last_handle == handle for p in self._phones.values()):
            return
        self._modes.pop(handle, None)

    def _phone(self, account: Account | None) -> Phone:
        phone = self._phones.get(account) if account is not None else None
        if phone is None:
            raise PhoneError(PhoneErrorCode.INVALID_ARGUMENT)
        return phone

    def start_call(self, from_: Account, to: str, *, video: bool = False) -> Call:
        self._the_bridge()
        return self._phone(from_).start_call(to, video=video)

    async def dial(self, from_: Account, to: str, *, video: bool = False) -> Call:
        """start_call, then wait until the call is answered (as `Phone.dial`)."""
        self._the_bridge()
        return await self._phone(from_).dial(to, video=video)

    def _route(
        self, calls: list[Call], command: Callable[[BridgeLike, list[int], list[int]], None]
    ) -> None:
        """Check `calls`, then give `command` the Bridge, their phones' handles and their ids (R9,
        R12). The phones are entered from before the checks until the command has returned, so
        none is freed while it is named; only their own stops wait for that."""
        entry = new_entry()
        try:
            command(*self._legs(calls, entry))
        finally:
            entry.release()  # every phone at once
            for call in calls:
                call._core.leave(entry)

    def _legs(
        self, calls: list[Call], entry: threading.Lock
    ) -> tuple[BridgeLike, list[int], list[int]]:
        """Enter the phones of `calls` with `entry` and check every call before any command is
        made (these checks decide the order of the errors). The native command names the call by
        its id too: the Core checks it against the leg's current call in the same step, which
        this SDK's own view of the calls, a loop behind the Core, cannot."""
        # The order of the errors, whatever the order of the calls (the same in every SDK): after
        # `Accounts.stop` has begun, STOPPED; else INVALID_ARGUMENT (a call of a phone that was
        # never this Accounts' own, or of an unknown account), then STOPPED (a listed phone that
        # was stopped), then NO_SUCH_CALL (a removed phone's call, an ended call, a call that is
        # not its phone's current one); the Core's own errors follow.
        bridge = self._the_bridge()
        if any(call._core not in self._cores for call in calls):  # never ours (R9)
            raise PhoneError(PhoneErrorCode.INVALID_ARGUMENT)
        handles: list[int | None] = []
        for call in calls:
            try:
                handles.append(call._core.enter(entry))
            except PhoneError:  # its stop has begun
                handles.append(None)
        # Looked up after the phones were entered: `remove` takes a phone out of the list before
        # its stop begins, so one that is stopping and still listed is one that the app stopped.
        phones = [self._phones.get(call.account) for call in calls]  # type: ignore[arg-type]
        # a phone is the call's own only if it is the one that made the call's Core: a call of
        # a phone that was removed (and maybe added again) belongs to no listed phone
        owners = [
            phone if phone is not None and phone._core is call._core else None
            for call, phone in zip(calls, phones, strict=True)
        ]
        if self._stopped:  # meanwhile: it empties the list
            raise PhoneError(PhoneErrorCode.STOPPED)
        legs = [*zip(calls, owners, handles, strict=True)]
        if any(owner is not None and handle is None for _, owner, handle in legs):
            raise PhoneError(PhoneErrorCode.STOPPED)  # before any no_such_call
        named = [
            handle
            for call, owner, handle in legs
            if owner is not None and handle is not None and self._current(owner, call)
        ]
        if len(named) != len(calls):
            raise PhoneError(PhoneErrorCode.NO_SUCH_CALL)
        return bridge, named, [call.id for call in calls]

    @classmethod
    def _current(cls, phone: Phone, call: Call) -> bool:
        """Whether `call` is the one call of `phone` that its leg carries: the phone's own call
        (not one of a phone that was removed and added again), not ended, and the newest active
        one, else the newest that has not ended. A dial that has not been answered while an older
        call is live is skipped: the Core ends it at once ("another call came first") and never
        makes it current."""
        live = phone.calls
        if call.state is CallState.ENDED or not any(c is call for c in live):
            return False
        counted = [
            c
            for i, c in enumerate(live)
            if i == 0 or c.direction is not Direction.OUTGOING or c.state is CallState.ACTIVE
        ]
        return call is (cls._active(phone) or counted[-1])

    def merge(self, calls: list[Call]) -> None:
        """Mix these calls together. PhoneError when the Bridge refuses, or when a call has
        ended or is not its phone's current call (NO_SUCH_CALL; nothing changes). With several
        causes the error is, wherever the calls stand in the list: STOPPED when `stop` has begun;
        else INVALID_ARGUMENT (a call that is not this Accounts' own), then STOPPED (a listed
        phone that was stopped), then NO_SUCH_CALL (a removed phone's call, an ended call, one
        that is not current); the Core's own errors follow."""
        self._route(calls, lambda bridge, phones, ids: bridge.merge_calls(phones, ids))

    def split(self, call: Call) -> None:
        """Take `call` out of the merged group: it becomes the one the user talks to."""
        self._route([call], lambda bridge, phones, ids: bridge.split_call(phones[0], ids[0]))

    def focus(self, call: Call) -> None:
        """Talk to `call` alone; every other call is held."""
        self._route([call], lambda bridge, phones, ids: bridge.focus_call(phones[0], ids[0]))

    def hold(self, call: Call) -> None:
        """Put `call` on hold (ws_bridge_hold_call). The Core answers OK for a call that is held
        already, so this is also the retry of a hold that failed. There is no "already held"
        shortcut from this SDK's own view of the call: only the Core knows."""
        self._route([call], lambda bridge, phones, ids: bridge.hold_call(phones[0], ids[0]))

    def push_audio(self, samples: np.ndarray, sample_rate: int) -> None:
        """Send one audio feed (int16, mono (N) or stereo (N, 2), at 8000, 16000, 44100 or 48000
        Hz) to the Bridge, which plays it to the call that is heard. May be called from any
        thread: it waits for no command and no other push. A stop waits for a push that is
        running; a later one raises STOPPED. A bridged phone's own push_audio raises
        WRONG_STATE: its audio is its leg's."""
        array = np.asarray(samples)
        if array.dtype != np.int16:
            raise TypeError(f"push_audio takes int16 samples, not {array.dtype}")
        if array.ndim not in (1, 2) or (array.ndim == 2 and array.shape[1] != 2):
            raise ValueError(f"push_audio takes shape (N) or (N, 2), not {array.shape}")
        array, rate = np.ascontiguousarray(array), int(sample_rate)
        bridge = self._the_bridge()
        if len(array):
            bridge.push_audio(array, rate)

    def audio(self) -> AudioStream:
        """The Bridge's speaker: int16 arrays of 20 ms at playback_rate. It ends when Accounts
        stops. Meant for one reader."""
        return self._speaker

    async def events(self) -> AsyncIterator[AccountEvent]:
        """Registration, incoming, call and mode events of every account, in order; ends when
        Accounts stops. Meant for one reader."""
        while True:
            event = await self._events.get()
            if event is None:
                self._events.put_nowait(None)
                return
            yield event

    async def stop(self) -> None:
        """Stop every phone, then the Bridge (it refuses while a phone still names it). Every
        phone is stopped even when one fails; the first failure is raised. A second stop waits
        for the first and gives its result (or starts a new one when the first is being
        cancelled); after a failure it tries what is left again. The Bridge stays referenced
        until its stop succeeds, because it may still call back. `list` and `phones` are empty
        from the start of a stop: after one that failed or was cancelled a phone that they no
        longer show may still be running. The event stream then stays open, and a later `stop`
        tries again the phones that are left and the Bridge."""
        self._stopped = True
        previous = self._stopping
        if (
            previous is None
            or (previous.done() and self._left_over())
            # cancelled but not yet unwound: joining it would give this caller a CancelledError
            or (not previous.done() and _cancel_requested(previous))
        ):
            self._stopping = asyncio.ensure_future(self._stop())
        assert self._stopping is not None
        await asyncio.shield(self._stopping)

    def _left_over(self) -> bool:
        return bool(self._unstopped) or self._bridge is not None or not self._closed

    async def _stop(self) -> None:
        self._phones = {}
        self._modes.clear()
        first: Exception | None = None
        # every phone with a Core, including one a removal or a failed add is still stopping (it
        # shares that stop): the Bridge refuses while one is left
        phones = [*self._unstopped]
        # all at once, then wait for all: a silent server makes one stop take about 5 s, and ten
        # in a row would take ten times that. The first failure reported is in the order the
        # phones were added.
        results = await asyncio.gather(*(phone.stop() for phone in phones), return_exceptions=True)
        cancelled: BaseException | None = None
        for phone, result in zip(phones, results, strict=True):
            if isinstance(result, Exception):  # the rest have stopped anyway
                first = first or result
            elif isinstance(result, BaseException):
                cancelled = cancelled or result
            else:
                self._settle(phone)
        if cancelled is not None:
            raise cancelled
        if self._bridge is not None:
            try:
                await self._bridge.stop()
                self._bridge = None
            except Exception as failure:  # noqa: BLE001
                first = first or failure
        if first is not None:
            # a failed stop can be tried again: the event stream stays open until one succeeds
            raise first
        self._closed = True
        self._speaker.finish()
        self._events.put_nowait(None)

    # --- on the loop
    def _observe(self, phone: Phone, kind: str, call: Call | None) -> None:
        if self._closed:
            return
        if call is None and phone.registration.state is RegistrationState.STOPPED:
            # the phone has stopped (also when the app stopped it): its handle may be reused
            self._forget(phone)
        if call is not None and call.state is CallState.ENDED and call.mode is not Mode.IDLE:
            # the mode belonged to this call: it says idle, once, before the ended event, whether
            # the Core's end or the Bridge's idle came first; the Bridge will say the next mode
            if phone.handle is not None:
                self._modes.pop(phone.handle, None)
            self._set_mode(phone, call, Mode.IDLE)
        self._events.put_nowait(
            AccountEvent(phone.account, kind, call, phone.registration if call is None else None)
        )
        if call is not None:
            self._apply_modes(phone)

    @staticmethod
    def _active(phone: Phone) -> Call | None:
        """The call the phone's leg carries: its newest active call that is not held, else its
        newest active call."""
        live = [c for c in phone.calls if c.state is CallState.ACTIVE]
        # a held call keeps the leg when it is the only live one: the Bridge's HELD mode is what
        # makes the Core hold it
        free = [c for c in live if not c.held]
        return (free or live)[-1] if live else None

    def _apply_modes(self, phone: Phone) -> None:
        """The phone's mode goes to its active call; every other call of it is idle (R3). A mode
        that came before its call waits in `_modes` until a call becomes active."""
        handle = phone.handle
        if handle is None:
            return
        mode = self._modes.get(handle, Mode.IDLE)
        active = self._active(phone)
        for call in phone.calls:
            target = mode if call is active else Mode.IDLE
            if call.mode is not target:
                self._set_mode(phone, call, target)

    def _set_mode(self, phone: Phone, call: Call, mode: Mode) -> None:
        call.mode = mode
        self._events.put_nowait(AccountEvent(phone.account, "mode", call, mode=mode))

    def _on_mode(self, handle: int, raw: int) -> None:
        mode = _MODES.get(raw)
        if mode is None or self._closed:
            return
        for phone in self._phones.values():
            if phone.handle == handle:
                self._modes[handle] = mode
                self._apply_modes(phone)
                return

    def _on_audio(self, samples: Any) -> None:
        """The Bridge's speaker: 20 ms of mono int16."""
        if not self._closed:
            self._speaker.put(samples)
