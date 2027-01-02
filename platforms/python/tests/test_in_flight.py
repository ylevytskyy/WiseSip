"""Calls into the library run side by side: a stalled one holds up only the stop of what it names.

No lock of this package spans a native call. The tests hold one native function open (`Stall`,
before the real function runs) and look at what the others do meanwhile, on the real library:

* commands do not wait for a push, and no push waits for a command, so the Core stamps what is
  pushed when the app pushes it: a far end that comes to hear the microphone hears none of it;
* a stop waits for the calls that use its handle, frees nothing under them, holds up no other
  phone, and refuses new calls with STOPPED;
* what a native function raises, and what a signal raises in the main thread, leaves no call
  counted as running and loses no phone or Bridge that has started. CPython raises the latter
  between its steps, not inside a C function; that is what the interrupt tests show, at many
  moments but not at every one, and only on the Python that runs them. A second interrupt while
  the first is being handled can leave a phone or Bridge running until `stop` or the exit.

The race test at the end does a few rounds; WISESIP_STRESS=1 does many (about a minute).
"""

from __future__ import annotations

import asyncio
import collections
import contextlib
import ctypes
import gc
import os
import random
import signal
import subprocess
import sys
import threading
import time
import types
import weakref
from collections.abc import AsyncIterator, Callable, Iterator
from pathlib import Path
from typing import Any

import numpy as np
import pytest
from conftest import Server
from fake_core import REGISTERED, FakeBridge, FakeCore, FakeFactory

from wisesip import Call, CallState, Phone, PhoneError, PhoneErrorCode, _abi, _core
from wisesip import phone as phone_module
from wisesip._core import BridgeCore, Change, Core, CoreConfig
from wisesip.accounts import Account, Accounts, Mode
from wisesip.media import VideoFrame

ROOT = Path(__file__).resolve().parents[3]
LOUD = (12000 * np.sin(2 * np.pi * 440 * np.arange(1600) / 8000)).astype(np.int16)  # 200 ms
PICTURE = np.zeros((480, 640, 4), dtype=np.uint8)


class Stall:
    """The library, with the functions `names` held open before the real one until `release`, and
    for `linger` seconds after it (a held far end is sent to again only when SIP has resumed)."""

    def __init__(self, real: Any, *names: str) -> None:
        self._real, self._names = real, names
        self.entered, self.release = threading.Event(), threading.Event()
        self.linger = 0.0
        self.log: list[str] = []
        self._stopped: set[Any] = set()  # so that a stop that did not wait is no crash here

    def __getattr__(self, name: str) -> Any:
        real = getattr(self._real, name)
        if name in self._names:

            def held(*args: Any) -> Any:
                self.entered.set()
                assert self.release.wait(20)
                try:
                    if self._stopped & {arg for arg in args[:2] if isinstance(arg, int)}:
                        self.log.append("freed under a call")
                        return _abi.WS_ERR_STOPPED
                    status = real(*args)
                    time.sleep(self.linger)
                    return status
                finally:
                    self.log.append(name)

            return held
        if name in ("ws_phone_stop", "ws_bridge_stop"):

            def noted(*args: Any) -> Any:
                self.log.append(name)
                self._stopped.add(args[0])
                return real(*args)

            return noted
        return real


@pytest.fixture
def stall(monkeypatch: pytest.MonkeyPatch) -> Iterator[Callable[..., Stall]]:
    """`stall(name, ...)` holds these functions open from now on; released at the end anyway."""
    made: list[Stall] = []

    def start(*names: str) -> Stall:
        lib = Stall(_abi.lib, *names)
        made.append(lib)
        monkeypatch.setattr(_abi, "lib", lib)
        return lib

    yield start
    for lib in made:
        lib.release.set()


@pytest.fixture
def own_proxy() -> Iterator[tuple[subprocess.Popen[str], int]]:
    proxy = subprocess.Popen(
        [str(ROOT / "target" / "release" / "wisesip-testproxy"), "--port", "0"],
        stdout=subprocess.PIPE,
        text=True,
        cwd=ROOT,
    )
    assert proxy.stdout is not None
    try:
        yield proxy, int(proxy.stdout.readline().split()[1])
    finally:
        os.kill(proxy.pid, signal.SIGCONT)
        proxy.terminate()
        try:
            proxy.wait(timeout=5)
        except subprocess.TimeoutExpired:
            proxy.kill()
            proxy.wait()


class Doing:
    """`action` on a thread of its own; what it raised is kept."""

    def __init__(self, action: Callable[[], object]) -> None:
        self.error: BaseException | None = None
        self._action = action
        self._over = threading.Event()
        threading.Thread(target=self._run, daemon=True).start()

    def _run(self) -> None:
        try:
            self._action()
        except BaseException as error:  # noqa: BLE001 - looked at by the test
            self.error = error
        finally:
            self._over.set()

    async def returned(self, seconds: float = 10) -> bool:
        """Whether it returns within `seconds` (the loop goes on meanwhile)."""
        end = time.monotonic() + seconds
        while not self._over.is_set() and time.monotonic() < end:
            await asyncio.sleep(0.002)
        return self._over.is_set()


async def until(check: Callable[[], bool], seconds: float = 10) -> None:
    end = time.monotonic() + seconds
    while not check():
        if time.monotonic() > end:
            raise TimeoutError
        await asyncio.sleep(0.01)


async def answered(near: Call, far: Phone, *, video: bool = False) -> Call:
    """`far` answers `near`; gives the far end's call."""
    await until(lambda: bool(far.calls))
    far_call = far.calls[0]
    far_call.answer(video=video)
    await asyncio.wait_for(near.connected(), 10)
    await asyncio.wait_for(far_call.connected(), 10)
    return far_call


class Ear:
    """What a far end hears: the loudest sample since `clear`."""

    def __init__(self, call: Call) -> None:
        self.peak = 0
        self.task = asyncio.ensure_future(self._listen(call))

    async def _listen(self, call: Call) -> None:
        async for samples in call.audio:
            self.peak = max(self.peak, int(np.abs(samples.astype(np.int32)).max()))

    @property
    def loud(self) -> bool:
        return self.peak > 1500


async def hears_what_comes_later(ear: Ear, push: Callable[[np.ndarray], None]) -> None:
    """The proof that the ear would have heard it: the same sound, pushed after the command."""
    end = time.monotonic() + 8
    while not ear.loud:
        assert time.monotonic() < end, "the far end never hears the microphone"
        push(LOUD[:160])
        await asyncio.sleep(0.02)


# --- A: no command waits for a push


async def rtp_received(call: Call) -> int:
    stats = await call.stats()
    assert stats is not None
    return stats.audio_rtp_received


@pytest.mark.parametrize("command", ["hang_up", "muted", "camera_enabled"])
async def test_a_command_does_not_wait_for_a_stalled_picture(
    own_proxy: tuple[subprocess.Popen[str], int], stall: Callable[..., Stall], command: str
) -> None:
    proxy, port = own_proxy
    async with (
        Phone("2001", "x", "127.0.0.1", port=port) as near,
        Phone("2002", "x", "127.0.0.1", port=port) as far,
    ):
        call = near.start_call("2002", video=True)
        far_call = await answered(call, far, video=True)
        before = await rtp_received(far_call)
        await asyncio.sleep(0.3)
        assert await rtp_received(far_call) > before  # the near end sends
        lib = stall("ws_phone_push_video")
        pushing = Doing(lambda: call.send_video(PICTURE))
        assert await asyncio.to_thread(lib.entered.wait, 5)
        os.kill(proxy.pid, signal.SIGSTOP)  # no BYE comes through: only the media can stop
        try:
            given = Doing(
                {
                    "hang_up": call.hang_up,
                    "muted": lambda: setattr(near, "muted", True),
                    "camera_enabled": lambda: setattr(near, "camera_enabled", False),
                }[command]
            )
            assert await given.returned(0.2), f"{command} waits for a push"
            assert given.error is None and not await pushing.returned(0)
            if command == "hang_up":
                await asyncio.sleep(0.05)  # what was on its way
                before = await rtp_received(far_call)
                await asyncio.sleep(0.5)
                assert await rtp_received(far_call) == before, "still sending after the hang-up"
                assert far_call.state.value == "active" and not await pushing.returned(0)
        finally:
            lib.release.set()
            os.kill(proxy.pid, signal.SIGCONT)
        assert await pushing.returned()


# --- B: no push waits for a command, so nothing pushed before a command is heard after it

STALLED = {
    "focus": "ws_bridge_focus_call",
    "merge": "ws_bridge_merge_calls",
    "resume": "ws_call_resume",
    "unmute": "ws_phone_set_muted",
}


@contextlib.asynccontextmanager
async def two_calls(port: int) -> AsyncIterator[tuple[Accounts, Call, Call, Call]]:
    """Two accounts in a call each, the second heard, the first held: (accounts, first, second,
    the first one's far end)."""

    def account(user: str) -> Account:
        return Account(user, "x", "127.0.0.1", port=port)

    async with (
        Accounts() as accounts,
        Phone("2003", "x", "127.0.0.1", port=port) as far_one,
        Phone("2004", "x", "127.0.0.1", port=port) as far_two,
    ):
        await accounts.add(account("2001"))
        await accounts.add(account("2002"))
        first = accounts.start_call(account("2001"), "2003")
        heard = await answered(first, far_one)
        second = accounts.start_call(account("2002"), "2004")
        await answered(second, far_two)
        await until(lambda: (first.mode, second.mode) == (Mode.HELD, Mode.PRIVATE))
        await until(lambda: first.held)
        yield accounts, first, second, heard


@pytest.mark.parametrize("command", STALLED)
async def test_sound_pushed_while_a_command_is_stalled_is_not_heard_after_it(
    server: Server, stall: Callable[..., Stall], command: str
) -> None:
    async with two_calls(server.port) as (accounts, first, second, heard):
        phone = accounts.phones[0]
        if command == "unmute":
            accounts.focus(first)
            await until(lambda: first.mode is Mode.PRIVATE and not first.held)
            phone.muted = True
            await asyncio.sleep(0.3)
        ear = Ear(heard)
        lib = stall(STALLED[command])
        lib.linger = 0.6
        commanding = Doing(
            {
                "focus": lambda: accounts.focus(first),
                "merge": lambda: accounts.merge([first, second]),
                "resume": first.resume,
                "unmute": lambda: setattr(phone, "muted", False),
            }[command]
        )
        assert await asyncio.to_thread(lib.entered.wait, 5)
        pushing = Doing(lambda: accounts.push_audio(LOUD, 8000))
        at_once = await pushing.returned(0.5)
        lib.release.set()
        assert await commanding.returned() and await pushing.returned()
        assert commanding.error is None and pushing.error is None
        await asyncio.sleep(1.0)
        assert not ear.loud, f"heard what was pushed before the {command}: {ear.peak}"
        assert at_once, f"a push waits for a {command}"
        await hears_what_comes_later(ear, lambda pcm: accounts.push_audio(pcm, 8000))


@pytest.mark.parametrize("command", ["resume", "unmute"])
async def test_sound_pushed_while_a_plain_phones_command_is_stalled_is_not_heard_after_it(
    server: Server, stall: Callable[..., Stall], command: str
) -> None:
    async with (
        Phone("2001", "x", "127.0.0.1", port=server.port) as near,
        Phone("2002", "x", "127.0.0.1", port=server.port) as far,
    ):
        call = near.start_call("2002")
        heard = await answered(call, far)
        if command == "resume":
            call.hold()
            await until(lambda: call.held)
        else:
            near.muted = True
        await asyncio.sleep(0.3)
        ear = Ear(heard)
        lib = stall(STALLED[command])
        lib.linger = 0.6
        commanding = Doing(
            call.resume if command == "resume" else lambda: setattr(near, "muted", False)
        )
        assert await asyncio.to_thread(lib.entered.wait, 5)
        pushing = Doing(lambda: call.send_audio(LOUD, 8000))
        at_once = await pushing.returned(0.5)
        lib.release.set()
        assert await commanding.returned() and await pushing.returned()
        assert commanding.error is None and pushing.error is None
        await asyncio.sleep(1.0)
        assert not ear.loud, f"heard what was pushed before the {command}: {ear.peak}"
        assert at_once, f"a push waits for a {command}"
        await hears_what_comes_later(ear, lambda pcm: call.send_audio(pcm, 8000))


async def test_sound_does_not_wait_for_a_stalled_picture_and_so_never_loses_to_a_later_unmute(
    server: Server, stall: Callable[..., Stall]
) -> None:
    async with (
        Phone("2001", "x", "127.0.0.1", port=server.port) as near,
        Phone("2002", "x", "127.0.0.1", port=server.port) as far,
    ):
        call = near.start_call("2002", video=True)
        heard = await answered(call, far, video=True)
        near.muted = True
        await asyncio.sleep(0.3)
        ear = Ear(heard)
        lib = stall("ws_phone_push_video")
        picture = Doing(lambda: call.send_video(PICTURE))
        assert await asyncio.to_thread(lib.entered.wait, 5)
        pushing = Doing(lambda: call.send_audio(LOUD, 8000))
        assert await pushing.returned(0.5), "a push of sound waits for a picture"
        near.muted = False  # on the loop: it does not wait either
        assert not await picture.returned(0)
        lib.release.set()
        assert await picture.returned()
        assert (pushing.error, picture.error) == (None, None)
        await asyncio.sleep(1.0)
        assert not ear.loud, f"heard what was pushed before the unmute: {ear.peak}"
        await hears_what_comes_later(ear, lambda pcm: call.send_audio(pcm, 8000))


# --- C: a stop waits for the calls that use its handle, and nothing else does


def refused(code: PhoneErrorCode, command: Callable[[], object]) -> None:
    with pytest.raises(PhoneError) as raised:
        command()
    assert raised.value.code is code


@pytest.mark.parametrize("how", ["Phone.stop", "remove"])
@pytest.mark.parametrize("stalled", ["ws_phone_push_video", "ws_bridge_focus_call"])
async def test_a_stop_waits_for_a_stalled_call_frees_nothing_and_holds_up_no_other_phone(
    server: Server, stall: Callable[..., Stall], stalled: str, how: str
) -> None:
    async with Accounts() as accounts:
        one = await accounts.add(Account("2001", "x", server.host, port=server.port))
        two = await accounts.add(Account("2002", "x", server.host, port=server.port))
        call = accounts.start_call(one.account, "2002")
        core, other = one._core, two._core
        assert core is not None and other is not None
        lib = stall(stalled)
        using = Doing(
            (lambda: core.push_video(PICTURE))
            if stalled == "ws_phone_push_video"
            else (lambda: accounts.focus(call))
        )
        assert await asyncio.to_thread(lib.entered.wait, 5)
        stopping = asyncio.ensure_future(
            one.stop() if how == "Phone.stop" else accounts.remove(one.account)
        )
        await asyncio.sleep(0.3)
        assert lib.log == [], "the phone was freed while a call was using it"
        for late in (lambda: core.set_muted(True), lambda: core.push_video(PICTURE)):
            began = time.monotonic()
            refused(PhoneErrorCode.STOPPED, late)
            assert time.monotonic() - began < 0.2
        routed = PhoneErrorCode.STOPPED if how == "Phone.stop" else PhoneErrorCode.NO_SUCH_CALL
        refused(routed, lambda: accounts.hold(call))
        silence = np.zeros(160, dtype=np.int16)
        for free in (
            lambda: other.set_muted(True),
            lambda: accounts.push_audio(silence, 8000),
        ):
            assert await Doing(free).returned(0.2), "another phone or the Bridge is held up"
        await asyncio.wait_for(accounts.remove(two.account), 5)  # nor is the stop of another
        assert lib.log == ["ws_phone_stop"] and not stopping.done()
        lib.release.set()
        await asyncio.wait_for(stopping, 10)
        assert await using.returned()
        assert lib.log == ["ws_phone_stop", stalled, "ws_phone_stop"]


async def test_the_bridges_stop_waits_for_a_stalled_push_after_all_phones_have_stopped(
    server: Server, stall: Callable[..., Stall]
) -> None:
    accounts = Accounts()
    await accounts.__aenter__()
    for user in ("2001", "2002"):
        await accounts.add(Account(user, "x", server.host, port=server.port))
    lib = stall("ws_bridge_push_audio")
    silence = np.zeros(160, dtype=np.int16)
    pushing = Doing(lambda: accounts.push_audio(silence, 8000))
    assert await asyncio.to_thread(lib.entered.wait, 5)
    bridge = accounts._bridge
    assert bridge is not None
    stopping = asyncio.ensure_future(accounts.stop())
    await until(lambda: len(lib.log) >= 2 and bridge.handle is None)
    await asyncio.sleep(0.2)
    assert lib.log == ["ws_phone_stop"] * 2 and not stopping.done()  # the Bridge is not freed
    for late in (accounts.push_audio, bridge.push_audio):
        refused(PhoneErrorCode.STOPPED, lambda late=late: late(silence, 8000))
    lib.release.set()
    await asyncio.wait_for(stopping, 10)
    assert await pushing.returned() and pushing.error is None
    assert lib.log == ["ws_phone_stop"] * 2 + ["ws_bridge_push_audio", "ws_bridge_stop"]
    from_a_thread = Doing(lambda: accounts.push_audio(silence, 8000))
    assert await from_a_thread.returned()
    assert isinstance(from_a_thread.error, PhoneError), from_a_thread.error
    assert from_a_thread.error.code is PhoneErrorCode.STOPPED


async def test_a_stalled_picture_holds_up_no_routing_command_and_not_the_microphone(
    server: Server, stall: Callable[..., Stall]
) -> None:
    async with two_calls(server.port) as (accounts, first, second, _heard):
        core = accounts.phones[0]._core
        assert core is not None
        lib = stall("ws_phone_push_video")
        picture = Doing(lambda: core.push_video(PICTURE))
        assert await asyncio.to_thread(lib.entered.wait, 5)
        for free in (
            lambda: accounts.focus(first),
            lambda: accounts.merge([first, second]),
            lambda: accounts.split(first),
            lambda: accounts.hold(first),
            lambda: accounts.push_audio(LOUD, 8000),
        ):
            doing = Doing(free)
            at_once = await doing.returned(0.2)
            if not at_once:
                lib.release.set()
            assert at_once, "held up by another call's picture"
            assert doing.error is None
        assert not await picture.returned(0)
        lib.release.set()  # the stop at the end would wait for it


async def test_one_native_stop_of_a_bridge_runs_at_a_time_and_a_refused_one_is_tried_again(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    bridge = BridgeCore(asyncio.get_running_loop(), lambda _s: None, lambda *_: None)
    bridge._handle = 7
    inside, release = threading.Event(), threading.Event()
    answers = [_abi.WS_ERR_WRONG_STATE, _abi.WS_OK]
    stops: list[int] = []

    class Lib:
        def ws_bridge_stop(self, handle: Any) -> int:
            stops.append(handle)
            inside.set()
            assert release.wait(5)
            return answers[len(stops) - 1]

        def ws_bridge_push_audio(self, *_args: Any) -> int:
            return _abi.WS_OK

    monkeypatch.setattr(_abi, "lib", Lib())
    results: list[int] = []
    first = Doing(lambda: results.append(bridge._stop_blocking()))
    assert await asyncio.to_thread(inside.wait, 5)
    second = Doing(lambda: results.append(bridge._stop_blocking()))
    assert not await second.returned(0.2) and stops == [7]  # it waits for the first
    refused(PhoneErrorCode.STOPPED, lambda: bridge.push_audio(LOUD, 8000))
    release.set()
    assert await first.returned() and await second.returned()
    assert stops == [7, 7] and sorted(results) == [_abi.WS_OK, _abi.WS_ERR_WRONG_STATE]
    assert bridge._stop_blocking() == _abi.WS_OK and len(stops) == 2  # it has stopped
    # a refusal leaves it usable
    bridge._handle, answers = 8, [0, 0, _abi.WS_ERR_WRONG_STATE]
    assert bridge._stop_blocking() == _abi.WS_ERR_WRONG_STATE
    assert bridge.handle == 8
    bridge.push_audio(LOUD, 8000)


class Entries(set[threading.Lock]):
    """A phone's entries, with something done at the worst moment."""

    def __init__(self, before_add: Callable[[], None], before_copy: Callable[[], None]) -> None:
        super().__init__()
        self._before_add, self._before_copy = before_add, before_copy

    def add(self, entry: threading.Lock) -> None:
        self._before_add()
        super().add(entry)

    def copy(self) -> set[threading.Lock]:
        self._before_copy()
        return super().copy()


@pytest.mark.parametrize("kind", [Core, BridgeCore])
async def test_a_call_that_meets_the_stop_is_either_waited_for_or_refused(
    monkeypatch: pytest.MonkeyPatch, kind: type[Any]
) -> None:
    loop = asyncio.get_running_loop()
    freed: list[int] = []

    class Lib:
        def ws_phone_stop(self, handle: int) -> int:
            freed.append(handle)
            return _abi.WS_OK

        ws_bridge_stop = ws_phone_stop

    def nothing(*_args: Any) -> None:
        pass

    monkeypatch.setattr(_abi, "lib", Lib())
    # the whole stop comes just before the call is counted: it did not see it
    native = kind(loop, nothing) if kind is Core else kind(loop, nothing, nothing)
    native._handle = 8
    native._entries = Entries(lambda: native._stop_blocking(), nothing)
    refused(PhoneErrorCode.STOPPED, lambda: native.enter(_core.new_entry()))
    assert freed == [8]
    # the call comes just before the stop looks: the handle is gone already
    native = kind(loop, nothing) if kind is Core else kind(loop, nothing, nothing)
    native._handle = 9
    late: list[str] = []

    def enter_late() -> None:
        entry = _core.new_entry()
        try:
            native.enter(entry)
            late.append("entered")
        except PhoneError as error:
            late.append(error.code.value)
        finally:
            entry.release()

    native._entries = Entries(nothing, enter_late)
    assert native._stop_blocking() == _abi.WS_OK
    assert late == ["stopped"] and freed == [8, 9]


@pytest.mark.parametrize("kind", [Core, BridgeCore])
async def test_two_stops_at_the_same_moment_make_one_native_stop(
    monkeypatch: pytest.MonkeyPatch, kind: type[Any]
) -> None:
    class SlowToRead(kind):  # type: ignore[misc]
        """Reading the handle takes a while: two stops would both read it."""

        @property
        def _handle(self) -> int | None:
            value = self.__dict__.get("value")
            time.sleep(0.05)
            return value

        @_handle.setter
        def _handle(self, value: int | None) -> None:
            self.__dict__["value"] = value

    freed: list[int] = []

    class Lib:
        def ws_phone_stop(self, handle: int) -> int:
            freed.append(handle)
            return _abi.WS_OK

        ws_bridge_stop = ws_phone_stop

    monkeypatch.setattr(_abi, "lib", Lib())
    handlers = [lambda *_args: None] * (1 if kind is Core else 2)
    native = SlowToRead(asyncio.get_running_loop(), *handlers)
    native._handle = 8
    stops = [Doing(native._stop_blocking) for _ in range(4)]
    for stop in stops:
        assert await stop.returned(5) and stop.error is None
    assert freed == [8]


async def test_a_phone_that_is_being_opened_is_not_freed_by_a_stop_at_exit(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    config = CoreConfig("2001", "x", "127.0.0.1")
    core = Core.make(config, asyncio.get_running_loop(), lambda _event: None)
    log: list[str] = []
    stops: list[Doing] = []

    class Lib:
        def ws_phone_start(self, _config: Any, _callbacks: Any, out: Any) -> int:
            assert core in _core._RUNNING  # the exit knows it
            out._obj.value = 8  # written, and the function goes on
            stops.append(Doing(core._stop_blocking))
            time.sleep(0.2)
            log.append("started")
            return _abi.WS_OK

        def ws_phone_set_inputs(self, *_args: Any) -> int:
            time.sleep(0.1)
            log.append("inputs set")
            return _abi.WS_OK

        def ws_phone_stop(self, _handle: int) -> int:
            log.append("stopped")
            return _abi.WS_OK

    monkeypatch.setattr(_abi, "lib", Lib())
    late = Core.make(config, asyncio.get_running_loop(), lambda _event: None)
    try:
        core.open()
        assert await stops[0].returned() and log == ["started", "inputs set", "stopped"]
        assert core not in _core._RUNNING and not core.needs_stop
        assert late._stop_blocking() == _abi.WS_OK  # the stop comes before the start
        refused(PhoneErrorCode.STOPPED, late.open)
        assert log == ["started", "inputs set", "stopped"] and late not in _core._RUNNING
    finally:  # the exit must not stop what is only pretended
        _core._RUNNING.difference_update({core, late})


async def a_fake_call(accounts: Accounts, factory: FakeFactory) -> Call:
    await accounts.add(Account("1111", "pw", "pbx.test"))
    factory.cores[0].post_call(Change.CREATED, 1, CallState.ACTIVE, answered=True)
    await asyncio.sleep(0)
    return accounts.phones[0].calls[0]


@pytest.mark.parametrize(
    ("meanwhile", "code"),
    [
        ("remove", PhoneErrorCode.NO_SUCH_CALL),
        ("the app's stop", PhoneErrorCode.STOPPED),
        ("Accounts.stop", PhoneErrorCode.STOPPED),
    ],
)
async def test_a_command_that_meets_a_stop_gets_the_error_it_would_get_after_it(
    meanwhile: str, code: PhoneErrorCode
) -> None:
    """Between a command's first check and the moment it enters the phone, `meanwhile` comes."""
    bridge, factory = FakeBridge(), FakeFactory()
    accounts = Accounts(_bridge_factory=bridge.factory, _core_factory=factory)
    await accounts.__aenter__()
    call = await a_fake_call(accounts, factory)
    core = factory.cores[0]
    phone = accounts.phones[0]

    def in_between() -> None:
        if meanwhile == "Accounts.stop":
            accounts._stopped = True
            accounts._phones = {}
        else:
            if meanwhile == "remove":
                accounts._phones.clear()
            core._handle = None

    core._entries = Entries(in_between, lambda: None)
    refused(code, lambda: accounts.focus(call))
    assert bridge.commands == [] and not core._entries
    core._entries = set()
    await phone.stop()
    await accounts.stop()


async def test_a_push_that_meets_the_end_of_the_stop_is_stopped_and_makes_no_new_bridge() -> None:
    bridges: list[FakeBridge] = []

    def factory(*args: Any) -> FakeBridge:
        bridges.append(FakeBridge())
        return bridges[-1].factory(*args)

    class Stopping(Accounts):
        """The whole of a stop comes right after a push has seen that none has begun."""

        armed = False

        @property
        def _stopped(self) -> bool:
            stopped = bool(self.__dict__["stopped"])
            if self.armed and not stopped:
                self.__dict__["stopped"] = True
                bridges[0]._take_handle()
                self._bridge = None
            return stopped

        @_stopped.setter
        def _stopped(self, value: bool) -> None:
            self.__dict__["stopped"] = value

    class Refusing(FakeBridge):
        def push_audio(self, samples: np.ndarray, sample_rate: int) -> None:
            self.enter(_core.new_entry())  # as the real one

    bridges.append(Refusing())
    accounts = Stopping(_bridge_factory=factory)
    accounts._bridge = bridges[0]
    accounts.armed = True
    refused(PhoneErrorCode.STOPPED, lambda: accounts.push_audio(LOUD, 8000))
    assert len(bridges) == 1


async def test_native_calls_in_a_callback_do_not_wait_for_a_push_the_counters_or_a_stop(
    server: Server, stall: Callable[..., Stall], monkeypatch: pytest.MonkeyPatch
) -> None:
    """What the header allows in a callback (the package itself makes no calls there). The
    counters and the stop wait for callbacks, so a callback that waited for them would hang."""
    outcomes: collections.Counter[str] = collections.Counter()
    real = Core._audio_callback

    def calling(self: Core, *args: Any) -> None:
        for command in (
            lambda: self.set_muted(False),
            lambda: self.push_audio(LOUD[:160], 8000),
            lambda: self.send_dtmf(args[1], "1"),
        ):
            try:
                command()
                outcomes["ok"] += 1
            except PhoneError as error:
                outcomes[error.code.value] += 1
        real(self, *args)

    monkeypatch.setattr(Core, "_audio_callback", calling)
    async with (
        Phone("2001", "x", "127.0.0.1", port=server.port) as near,
        Phone("2002", "x", "127.0.0.1", port=server.port) as far,
    ):
        call = near.start_call("2002", video=True)
        await answered(call, far, video=True)
        lib = stall("ws_phone_push_video")
        picture = Doing(lambda: call.send_video(PICTURE))
        assert await asyncio.to_thread(lib.entered.wait, 5)
        seen = outcomes["ok"]
        await until(lambda: outcomes["ok"] > seen + 20, 3)  # they go on beside the picture
        for _ in range(5):
            began = time.monotonic()
            assert await call.stats() is not None
            assert time.monotonic() - began < 1  # 2 s: it gave up waiting for the callback
        stopping = asyncio.ensure_future(near.stop())
        await until(lambda: outcomes["stopped"] > 0, 3)  # the stop waits; callbacks are refused
        assert not stopping.done()
        lib.release.set()
        await asyncio.wait_for(stopping, 10)
        assert await picture.returned()


class Checked:
    """The library, checked: no function runs on a phone or Bridge that is being stopped or has
    been, and no handle is stopped twice. What would be such a fault is noted, not done (it
    would crash). Every call starts up to 1 ms late, which gives a missing wait time to show."""

    def __init__(self, real: Any) -> None:
        self._real, self._lock = real, threading.Lock()
        self._using: collections.Counter[int] = collections.Counter()
        self._gone: set[int] = set()  # being stopped, or stopped
        self.bad: list[str] = []
        self.calls = 0

    def __getattr__(self, name: str) -> Any:
        real = getattr(self._real, name)
        if not name.startswith(("ws_phone_", "ws_call_", "ws_bridge_")):
            return real
        if name in ("ws_phone_stop", "ws_bridge_stop"):
            return lambda handle: self._stop(name, real, handle)
        return lambda *args: self._run(name, real, args)

    def _run(self, name: str, real: Any, args: tuple[Any, ...]) -> int:
        used: list[int] = []
        if name == "ws_phone_start":
            used = [args[0]._obj.bridge] if args[0]._obj.bridge else []
        elif name == "ws_bridge_merge_calls":
            used = [args[0], *args[1]]
        elif name.startswith("ws_bridge_") and name.endswith("_call"):
            used = [args[0], args[1]]
        elif name != "ws_bridge_start":
            used = [args[0]]
        with self._lock:
            self.calls += 1
            if any(handle in self._gone for handle in used):
                self.bad.append(f"{name} on a stopped handle")
                return _abi.WS_ERR_STOPPED
            self._using.update(used)
        try:
            time.sleep(random.random() / 1000)
            status = int(real(*args))
        finally:
            with self._lock:
                self._using.subtract(used)
        if name in ("ws_phone_start", "ws_bridge_start"):
            with self._lock:
                self._gone.discard(args[2]._obj.value)  # a pointer may come again
        return status

    def _stop(self, name: str, real: Any, handle: int) -> int:
        with self._lock:
            if handle in self._gone:
                self.bad.append(f"a second {name}")
                return _abi.WS_ERR_STOPPED
            if self._using[handle]:
                self.bad.append(f"{name} while a call uses the handle")
            self._gone.add(handle)
        while self._using[handle]:
            time.sleep(0.001)
        status = int(real(handle))
        if status != _abi.WS_OK:
            with self._lock:
                self._gone.discard(handle)
        return status


RACES = 60 if os.environ.get("WISESIP_STRESS") == "1" else 3


async def test_stops_removes_adds_routing_and_pushes_race_in_many_threads(
    server: Server, monkeypatch: pytest.MonkeyPatch
) -> None:
    lib = Checked(_abi.lib)
    monkeypatch.setattr(_abi, "lib", lib)
    for round_ in range(RACES):
        await asyncio.wait_for(one_race(server.port, random.Random(round_)), 60)
        assert lib.bad == []
    assert lib.calls > RACES * 100


async def one_race(port: int, rng: random.Random) -> None:
    a, b, c = (Account(user, "x", "127.0.0.1", port=port) for user in ("2001", "2002", "2003"))
    accounts = Accounts()
    await accounts.__aenter__()
    for account in (a, b, c):
        await accounts.add(account)
    cores = [phone._core for phone in accounts.phones]
    one = accounts.start_call(a, "2002")
    await until(lambda: bool(accounts.phones[1].calls))
    two = accounts.phones[1].calls[0]
    two.answer()
    await asyncio.wait_for(one.connected(), 10)
    over = threading.Event()
    wrong: list[BaseException] = []
    silence = np.zeros(160, dtype=np.int16)

    def again_and_again(action: Callable[[], object]) -> None:
        while not over.is_set():
            try:
                action()
            except PhoneError:
                pass  # stopped, or a call that is not (any more) the one to route
            except BaseException as error:  # noqa: BLE001 - looked at below
                wrong.append(error)
                return

    def picture() -> None:
        for phone in accounts.phones:
            if phone._core is not None:
                phone._core.push_video(PICTURE[:16, :16])

    actions: list[Callable[[], object]] = [
        lambda: accounts.push_audio(silence, 8000),
        lambda: accounts.push_audio(silence, 8000),
        picture,
        lambda: [core.set_muted(False) for core in cores if core is not None],
        lambda: accounts.focus(one),
        lambda: accounts.merge([one, two]),
        lambda: accounts.hold(two),
    ]
    threads = [threading.Thread(target=again_and_again, args=(act,)) for act in actions]
    for thread in threads:
        thread.start()
    try:
        await asyncio.sleep(rng.random() / 10)
        for _ in range(3):  # the third phone comes and goes
            await accounts.remove(c)
            await accounts.add(c)
        stops = [accounts.phones[rng.randrange(2)].stop(), accounts.remove(a), accounts.remove(b)]
        rng.shuffle(stops)
        tasks = []
        for stop in stops:
            tasks.append(asyncio.ensure_future(stop))
            await asyncio.sleep(rng.choice((0, 0.001, 0.01)))
        adding = asyncio.ensure_future(accounts.add(Account("2004", "x", a.domain, port=port)))
        await asyncio.sleep(rng.choice((0, 0.001, 0.01)))
        await accounts.stop()
        await asyncio.gather(*tasks)
        await asyncio.gather(adding, return_exceptions=True)
        await asyncio.sleep(0.02)  # the threads go on after the end
    finally:
        over.set()
        for thread in threads:
            await asyncio.to_thread(thread.join, 10)
    assert wrong == [] and not any(thread.is_alive() for thread in threads)
    assert accounts._bridge is None and accounts._unstopped == []
    assert all(core is None or not core._entries for core in cores)


async def test_closing_a_picture_does_not_wait_for_a_copy_and_frees_nothing_under_it(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    inside, release = threading.Event(), threading.Event()
    log: list[str] = []

    class Lib:
        def ws_frame_width(self, _frame: int) -> int:
            return 4

        ws_frame_height = ws_frame_width

        def ws_frame_copy(self, *_args: Any) -> int:
            inside.set()
            assert release.wait(5)
            log.append("copied")
            return _abi.WS_OK

        def ws_frame_release(self, frame: int) -> None:
            log.append(f"released {frame}")

    monkeypatch.setattr(_abi, "lib", Lib())
    frame = VideoFrame(5)
    copying = Doing(lambda: frame.to_ndarray("bgra"))
    assert await asyncio.to_thread(inside.wait, 5)
    closing = Doing(frame.close)
    assert await closing.returned(0.2), "close waits for a copy"
    assert frame.closed and log == []
    with pytest.raises(ValueError):
        frame.to_ndarray("bgra")
    release.set()
    assert await copying.returned() and copying.error is None
    await until(lambda: log == ["copied", "released 5"], 2)
    frame.close()
    assert log == ["copied", "released 5"]  # once


# --- D: nothing stays counted as running, whatever is raised


@pytest.mark.parametrize("error", [RuntimeError, KeyboardInterrupt])
async def test_what_a_native_function_raises_leaves_nothing_that_a_stop_would_wait_for(
    server: Server, monkeypatch: pytest.MonkeyPatch, error: type[BaseException]
) -> None:
    accounts = Accounts()
    await accounts.__aenter__()
    one = await accounts.add(Account("2001", "x", server.host, port=server.port))
    two = await accounts.add(Account("2002", "x", server.host, port=server.port))
    call = accounts.start_call(one.account, "2002")
    await until(lambda: bool(two.calls))
    bridge, core, other = accounts._bridge, one._core, two._core
    assert isinstance(bridge, BridgeCore) and isinstance(core, Core) and isinstance(other, Core)
    real = _abi.lib

    class Raising:
        def __getattr__(self, name: str) -> Any:
            if name.startswith("ws_frame") or name == "ws_status_text":
                return getattr(real, name)

            def raising(*_args: Any) -> int:
                raise error

            return raising

    raising = Raising()
    config = CoreConfig("2003", "x", server.host, port=server.port)
    for action in (
        lambda: core.set_muted(True),
        lambda: core.push_video(PICTURE),
        lambda: accounts.push_audio(LOUD, 8000),
        lambda: accounts.focus(call),
        lambda: accounts.merge([call, two.calls[0]]),
        lambda: accounts._open_core(
            Phone("2003", "x", server.host),
            bridge,
            Core.make(config, core._loop, lambda _e: None),
        ),
    ):
        with monkeypatch.context() as patch, pytest.raises(error):
            patch.setattr(_abi, "lib", raising)
            action()
        assert [*bridge._entries, *core._entries, *other._entries] == []
    two_calls_one_good = [call, Call(core, _core.CallSnapshot(*_ended(call)))]
    refused(PhoneErrorCode.NO_SUCH_CALL, lambda: accounts.merge(two_calls_one_good))
    assert not core._entries
    with monkeypatch.context() as patch:  # a Bridge stop that raised can be tried again
        patch.setattr(_abi, "lib", raising)
        with pytest.raises(error):
            bridge._stop_blocking()
    assert bridge.handle is not None
    await asyncio.wait_for(accounts.stop(), 10)
    refused(PhoneErrorCode.STOPPED, lambda: core.set_muted(True))
    refused(PhoneErrorCode.STOPPED, lambda: accounts.focus(call))
    assert [*bridge._entries, *core._entries, *other._entries] == []  # refused: left too


def _ended(call: Call) -> tuple[Any, ...]:
    return (99, call.direction, CallState.ENDED, False, False, False, False, None, "", "")


async def test_an_interrupt_at_any_moment_leaves_nothing_that_a_stop_would_wait_for(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    """A signal's exception comes where a KeyboardInterrupt would, in the main thread: between any
    two steps of the calls below, some thousands of times at moments spread over them."""

    class Interrupted(BaseException):
        pass

    armed = False
    swallowed: list[str] = []

    def interrupt(*_args: Any) -> None:
        if armed:
            raise Interrupted

    def unraisable(args: Any) -> None:
        # Python drops what is raised in, say, a weakref's callback: the calls just go on
        swallowed.append(f"{args.exc_type.__name__} in {args.object!r}")

    class Lib:
        def __getattr__(self, name: str) -> Any:
            return lambda *_args: _abi.WS_OK

    bridge, factory = FakeBridge(), FakeFactory()
    accounts = Accounts(_bridge_factory=bridge.factory, _core_factory=factory)
    await accounts.__aenter__()
    for user in ("1111", "1112"):
        await accounts.add(Account(user, "pw", "pbx.test"))
    for fake in factory.cores:
        fake.post_call(Change.CREATED, 1, CallState.ACTIVE, answered=True)
    await asyncio.sleep(0)
    calls = [phone.calls[0] for phone in accounts.phones]
    core = Core(asyncio.get_running_loop(), lambda _e: None)
    core._handle = 8
    handles = [core, bridge, *factory.cores]
    before = signal.signal(signal.SIGALRM, interrupt)
    hits = 0
    rng = random.Random(1)
    try:
        with monkeypatch.context() as patch:
            patch.setattr(_abi, "lib", Lib())
            patch.setattr(sys, "unraisablehook", unraisable)
            end = time.monotonic() + 1.5
            while time.monotonic() < end:
                try:
                    armed = True
                    signal.setitimer(signal.ITIMER_REAL, rng.uniform(0.00001, 0.0002))
                    for _ in range(1000):  # never without an end: the interrupt may be dropped
                        core.hold(1)
                        accounts.merge(calls)
                    armed = False
                except Interrupted:
                    hits += 1
                bridge.commands.clear()
                bridge.named.clear()
    finally:
        armed = False
        signal.setitimer(signal.ITIMER_REAL, 0)
        signal.signal(signal.SIGALRM, before)
    print(f"{hits} interrupts, {len(swallowed)} dropped: {swallowed[:3]}")
    assert hits > 500
    running = [entry for handle in handles for entry in handle._entries if entry.locked()]
    assert running == [], f"{len(running)} of {hits} interrupts left a call counted"
    assert all(len(handle._entries) <= _core._MANY_ENTRIES + 1 for handle in handles)  # tidied
    await asyncio.wait_for(accounts.stop(), 5)
    core._handle = None


# --- E: an interrupt in a native start, and a mute while the phone starts


class Interrupted(BaseException):
    pass


@pytest.mark.parametrize("answer", [_abi.WS_OK, _abi.WS_ERR_WRONG_STATE])
@pytest.mark.parametrize("after", ["ws_phone_start", "ws_phone_set_inputs", "ws_bridge_start"])
async def test_an_interrupt_after_a_native_start_stops_it_before_its_callbacks_are_freed(
    monkeypatch: pytest.MonkeyPatch, after: str, answer: int
) -> None:
    release = threading.Event()
    stops: list[int] = []
    callbacks: list[weakref.ref[Any]] = []

    class Lib:
        def __getattr__(self, name: str) -> Any:
            def function(*args: Any) -> int:
                if name.endswith("_start"):
                    callbacks.append(weakref.ref(args[1]._obj))
                    args[2]._obj.value = 8
                elif name.endswith("_stop"):
                    stops.append(args[0])
                    assert release.wait(10)
                    return answer
                if name == after:
                    raise Interrupted  # where a signal's exception comes: before the next step
                return _abi.WS_OK

            return function

    loop = asyncio.get_running_loop()
    known = {*_core._RUNNING, *_core._LIVE_BRIDGES}

    def registered() -> set[Any]:
        return {*_core._RUNNING, *_core._LIVE_BRIDGES} - known

    def start() -> None:
        if after == "ws_bridge_start":
            BridgeCore.start(8000, 0, loop, lambda _s: None, lambda *_: None)
        else:
            Core.start(CoreConfig("2001", "x", "127.0.0.1"), loop, lambda _e: None)

    monkeypatch.setattr(_abi, "lib", Lib())
    try:
        with contextlib.suppress(Interrupted):
            start()
        gc.collect()
        assert callbacks[0]() is not None, "the callbacks were freed while the library may call"
        await until(lambda: stops == [8], 3)
        gc.collect()
        assert callbacks[0]() is not None and len(registered()) == 1  # the stop has not returned
        release.set()
        if answer == _abi.WS_OK:
            await until(lambda: not registered(), 3)
            await until(lambda: gc.collect() >= 0 and callbacks[0]() is None, 3)
        else:  # it may still call back: it stays, and the exit pins it
            await asyncio.sleep(0.1)
            gc.collect()
            assert callbacks[0]() is not None and len(registered()) == 1
        assert stops == [8]
    finally:  # the exit must not stop what is only pretended
        release.set()
        made_up = registered()
        _core._RUNNING.difference_update(made_up)
        _core._LIVE_BRIDGES.difference_update(made_up)


class Starts:
    """The library; `Interrupted` is raised after the real function `after`. What a start was
    given is kept, so that a phone that gets lost is a failure here and no crash."""

    def __init__(self, real: Any, after: str = "") -> None:
        self._real, self.after = real, after
        self.kept: list[Any] = []
        self.started: list[int] = []
        self.stopped: list[int] = []

    def ws_phone_start(self, *args: Any) -> int:
        self.kept.append(args)
        status = int(self._real.ws_phone_start(*args))
        self.started.append(args[2]._obj.value)
        if self.after == "ws_phone_start":
            raise Interrupted
        return status

    def ws_phone_set_inputs(self, *args: Any) -> int:
        status = int(self._real.ws_phone_set_inputs(*args))
        if self.after == "ws_phone_set_inputs":
            raise Interrupted
        return status

    def ws_phone_stop(self, handle: int) -> int:
        self.stopped.append(handle)
        return int(self._real.ws_phone_stop(handle))

    def __getattr__(self, name: str) -> Any:
        return getattr(self._real, name)

    def stop_what_was_lost(self, known: set[Core]) -> None:
        """With this library in use. First what the package knows, so that the exit does not stop
        a phone again that has been stopped here."""
        self.after = ""
        for core in _core._RUNNING - known:
            core._stop_blocking()
        for handle in collections.Counter(self.started) - collections.Counter(self.stopped):
            self._real.ws_phone_stop(handle)


def interrupting(real: Callable[..., Any]) -> Callable[..., Any]:
    def call(*args: Any) -> None:
        real(*args)
        raise Interrupted

    return call


@pytest.mark.parametrize(
    "after",
    ["ws_phone_start", "ws_phone_set_inputs", "_cores", "_unstopped", "leave", "start and stop"],
)
async def test_an_interrupt_in_an_add_leaves_no_phone_that_stop_does_not_know(
    server: Server, monkeypatch: pytest.MonkeyPatch, after: str
) -> None:
    lib = Starts(_abi.lib, "ws_phone_start" if after == "start and stop" else after)
    known = set(_core._RUNNING)
    accounts = Accounts()
    await accounts.__aenter__()
    account = Account("2001", "x", "127.0.0.1", port=server.port)
    try:
        with monkeypatch.context() as patch:
            patch.setattr(_abi, "lib", lib)
            if after == "_cores":

                class Cores(weakref.WeakSet[Any]):
                    add = interrupting(weakref.WeakSet.add)

                patch.setattr(accounts, "_cores", Cores())
            if after == "_unstopped":

                class Unstopped(list[Phone]):
                    append = interrupting(list.append)

                patch.setattr(accounts, "_unstopped", Unstopped())
            if after == "leave":
                assert accounts._bridge is not None
                patch.setattr(accounts._bridge, "leave", interrupting(accounts._bridge.leave))
            if after == "start and stop":  # the phone's own stop after it is interrupted too
                patch.setattr(Core, "stop", interrupting(lambda _core: None))
            with pytest.raises(Interrupted):
                await accounts.add(account)
            assert accounts.list == []
            assert len(accounts._unstopped) == (after == "start and stop")
            tracked = accounts._unstopped
        accounts._unstopped = [*tracked]
        monkeypatch.setattr(_abi, "lib", lib)
        lib.after = ""
        await accounts.add(account)  # it can be added again
        await asyncio.wait_for(accounts.stop(), 15)  # the Bridge refuses while a phone is left
        assert collections.Counter(lib.started) == collections.Counter(lib.stopped)
    finally:
        monkeypatch.setattr(_abi, "lib", lib)
        lib.stop_what_was_lost(known)
        await asyncio.wait_for(accounts.stop(), 15)


class Alarm:
    """Raises `Interrupted` once, at a moment after `start`, as long as it is armed."""

    def __init__(self) -> None:
        self.armed = False
        self.hits = 0

    def __call__(self, *_args: Any) -> None:
        if self.armed:
            self.armed = False
            self.hits += 1
            raise Interrupted

    def start(self, delay: float) -> None:
        self.armed = True
        signal.setitimer(signal.ITIMER_REAL, delay)


@types.coroutine
def first_step_armed(alarm: Alarm, delay: float, step: Any) -> Any:
    """Await `step`, with the alarm on only in its first step (the start), not in the loop."""
    first = True
    while True:
        try:
            if first:
                alarm.start(delay)
            waits_for = step.send(None)
        except StopIteration as over:
            return over.value
        finally:
            alarm.armed = first = False
        yield waits_for


async def test_interrupts_at_random_moments_of_an_add_lose_no_phone(
    server: Server, monkeypatch: pytest.MonkeyPatch
) -> None:
    lib = Starts(_abi.lib)
    monkeypatch.setattr(_abi, "lib", lib)
    monkeypatch.setattr(sys, "unraisablehook", lambda _args: None)
    running = set(_core._RUNNING)
    accounts = Accounts()
    await accounts.__aenter__()
    account = Account("2001", "x", "127.0.0.1", port=server.port)
    alarm, rng = Alarm(), random.Random(3)
    before = signal.signal(signal.SIGALRM, alarm)
    end = time.monotonic() + (20 if os.environ.get("WISESIP_STRESS") == "1" else 2.5)
    rounds = 0
    try:
        while time.monotonic() < end and rounds < 2000:
            rounds += 1
            adding = accounts.add(account)
            with contextlib.suppress(Interrupted):
                await asyncio.wait_for(
                    first_step_armed(alarm, rng.uniform(0.00001, 0.0002), adding), 15
                )
            await asyncio.wait_for(accounts.remove(account), 15)
    finally:
        alarm.armed = False
        signal.setitimer(signal.ITIMER_REAL, 0)
        signal.signal(signal.SIGALRM, before)
    try:
        assert alarm.hits > 10, f"{alarm.hits} interrupts in {rounds} rounds"
        await asyncio.wait_for(accounts.stop(), 15)  # refused if a phone were left on the Bridge
        left = [(core.needs_stop, core._closed) for core in _core._RUNNING - running]
        assert left == []
    finally:
        lib.stop_what_was_lost(running)
        await asyncio.wait_for(accounts.stop(), 15)
        print(f"{alarm.hits} interrupts in {rounds} rounds")


class Switches(FakeCore):
    """What the Core was told last."""

    muted, camera_enabled = False, True

    def set_muted(self, muted: bool | ctypes.c_bool) -> None:
        self.muted = bool(getattr(muted, "value", muted))

    def set_camera_enabled(self, enabled: bool | ctypes.c_bool) -> None:
        self.camera_enabled = bool(getattr(enabled, "value", enabled))


def trace_opcodes() -> None:
    """Python 3.12 reports no bytecode in a process's first trace, unless a frame asked for
    bytecodes before `sys.settrace`."""
    sys._getframe().f_trace_opcodes = True


def at_step(number: int, outer: Callable[[], object], inner: Callable[[], object]) -> bool:
    """Run `outer` and, just before the bytecode `number` of phone.py that it runs, all of
    `inner`, as another thread could. False when `outer` has no such bytecode."""
    seen = 0

    def trace(frame: Any, event: str, _arg: Any) -> Any:
        nonlocal seen
        if not frame.f_code.co_filename.endswith("wisesip/phone.py"):
            return None
        frame.f_trace_opcodes = True
        if event == "opcode":
            seen += 1
            if seen == number:
                sys.settrace(None)
                inner()
                sys.settrace(trace)
        return trace

    before = sys.gettrace()
    trace_opcodes()
    sys.settrace(trace)
    try:
        outer()
    finally:
        sys.settrace(before)
    return seen >= number


@pytest.mark.parametrize("what", ["muted", "camera_enabled"])
@pytest.mark.parametrize("order", ["set in start", "start in set", "set in set"])
async def test_a_phone_is_muted_as_the_last_setter_said_whatever_runs_in_between(
    what: str, order: str
) -> None:
    """Every order of two threads that one of them can be interrupted in, bytecode by bytecode."""
    default = what == "camera_enabled"
    number, wrong = 0, []
    while True:
        number += 1
        cores: list[Switches] = []

        def factory(*args: Any, cores: list[Switches] = cores) -> Switches:
            cores.append(Switches(*args))
            return cores[-1]

        phone = Phone("2001", "x", "fake", _core_factory=factory)
        phone.registration = REGISTERED  # so that the start has nothing to wait for
        starting = phone.__aenter__()

        def start(starting: Any = starting) -> None:
            with contextlib.suppress(StopIteration):
                starting.send(None)

        def put(value: bool, phone: Phone = phone) -> None:
            setattr(phone, what, value)

        if order == "set in start":
            more = at_step(number, start, lambda put=put: put(not default))
        elif order == "start in set":
            more = at_step(number, lambda put=put: put(not default), start)
        else:
            start()
            more = at_step(number, lambda put=put: put(not default), lambda put=put: put(default))
        said, told = getattr(phone, what), getattr(cores[0], what) if cores else default
        if more and (said != told or (order != "set in set" and said == default)):
            wrong.append((number, f"says {said}", f"the Core was told {told}"))
        starting.close()
        if not more:
            break
        assert number < 1000
    assert wrong == [], f"{len(wrong)} of {number} orders"
    assert number > 5


class Switch:
    """The library's side of one switch. What a call was given is read when it begins (as ctypes
    does, inside the call), and takes effect when it returns; `during` runs in between."""

    def __init__(self, what: str) -> None:
        self.name = f"ws_phone_set_{what}"
        self.private = what == "muted"
        self.now = not self.private
        self.log: list[bool] = []  # what took effect, in order
        self.before: Callable[[], None] = lambda: None
        self.during: Callable[[bool], None] = lambda _value: None
        self.after: Callable[[bool], None] = lambda _value: None

    def __getattr__(self, name: str) -> Any:
        if name != self.name:
            return lambda *_args: _abi.WS_OK

        def function(_handle: int, given: Any) -> int:
            self.before()
            value = bool(getattr(given, "value", given))
            try:
                self.during(value)
            finally:
                self.now = value
                self.log.append(value)
            self.after(value)
            if self.after_unmute is not None and value != self.private:
                raise self.after_unmute
            return _abi.WS_OK

        return function

    after_unmute: BaseException | None = None


@pytest.fixture(params=["muted", "camera_enabled"])
async def switched(
    request: pytest.FixtureRequest, monkeypatch: pytest.MonkeyPatch
) -> tuple[Phone, Switch, Callable[[bool], None]]:
    """A started phone, its switch in the library, and `private(bool)`: True mutes it (or turns
    its camera off)."""
    lib = Switch(request.param)
    monkeypatch.setattr(_abi, "lib", lib)
    phone = Phone("2001", "x", "fake")
    core = Core(asyncio.get_running_loop(), lambda _event: None)
    core._handle = 8
    phone._core, phone._opened = core, True
    return (
        phone,
        lib,
        lambda private: setattr(phone, request.param, lib.private if private else not lib.private),
    )


def says(phone: Phone, lib: Switch) -> bool:
    """Whether the phone says that it is muted (or that its camera is off)."""
    return bool(getattr(phone, lib.name.removeprefix("ws_phone_set_")) == lib.private)


Switched = tuple[Phone, Switch, Callable[[bool], None]]


async def test_a_mute_returns_only_when_no_older_unmute_can_take_effect(
    switched: Switched,
) -> None:
    phone, lib, private = switched
    inside, release = threading.Event(), threading.Event()

    def hold(value: bool) -> None:
        if value != lib.private:
            inside.set()
            assert release.wait(10)

    private(True)
    lib.during = hold
    unmuting = Doing(lambda: private(False))
    assert await asyncio.to_thread(inside.wait, 5)
    lib.log.clear()
    muting = Doing(lambda: private(True))
    await until(lambda: lib.log == [lib.private], 5)  # the Core is told at once, then it waits
    assert not await muting.returned(0.3), "returned, with an unmute still to take effect"
    release.set()
    assert await muting.returned() and muting.error is None
    assert lib.now == lib.private, "live after the mute has returned"
    assert await unmuting.returned() and unmuting.error is None
    assert lib.now == lib.private and says(phone, lib)


@pytest.mark.parametrize("lands", ["in the mute's wait", "right after the mute's first call"])
async def test_a_mute_needs_no_help_of_the_thread_whose_unmute_it_met(
    switched: Switched, lands: str
) -> None:
    """The unmute's thread would put it right in its second look: that is held back here."""
    phone, lib, private = switched
    switch = phone._muted if lib.private else phone._camera
    inside, release, look_again = (threading.Event() for _ in range(3))
    unmuter: list[int] = []

    def during(value: bool) -> None:
        if value != lib.private:
            unmuter.append(threading.get_ident())
            inside.set()
            assert release.wait(10)
        elif threading.get_ident() in unmuter:
            assert look_again.wait(10)

    def after(value: bool) -> None:
        if value == lib.private and not release.is_set() and lands.startswith("right"):
            release.set()  # the unmute takes effect and its call is over
            end = time.monotonic() + 5
            while any(entry.locked() for entry in switch._running.copy()):
                assert time.monotonic() < end
                time.sleep(0.001)

    private(True)
    lib.during, lib.after = during, after
    unmuting = Doing(lambda: private(False))
    assert await asyncio.to_thread(inside.wait, 5)
    lib.log.clear()
    muting = Doing(lambda: private(True))
    try:
        await until(lambda: lib.private in lib.log, 5)
        if lands.startswith("in"):
            assert not await muting.returned(0.1)
            release.set()
        assert await muting.returned(5) and muting.error is None
        assert lib.log[-1] == lib.now == lib.private, f"live after the mute: {lib.log}"
    finally:
        release.set()
        look_again.set()
    assert await unmuting.returned() and lib.now == lib.private and says(phone, lib)


async def test_an_unmute_interrupted_before_its_second_look_does_not_undo_a_mute(
    switched: Switched,
) -> None:
    phone, lib, private = switched
    inside, release = threading.Event(), threading.Event()

    def hold(value: bool) -> None:
        if value != lib.private:
            inside.set()
            assert release.wait(10)

    lib.during, lib.after_unmute = hold, Interrupted()
    unmuting = Doing(lambda: private(False))
    assert await asyncio.to_thread(inside.wait, 5)
    muting = Doing(lambda: private(True))
    await until(lambda: lib.private in lib.log, 5)
    release.set()
    assert await unmuting.returned() and isinstance(unmuting.error, Interrupted)
    assert await muting.returned() and muting.error is None
    assert lib.now == lib.private and says(phone, lib), f"says private, but: {lib.log}"


async def test_an_interrupt_while_a_mute_waits_leaves_the_phone_muted(
    switched: Switched, monkeypatch: pytest.MonkeyPatch
) -> None:
    phone, lib, private = switched
    inside, release = threading.Event(), threading.Event()

    def hold(value: bool) -> None:
        if value != lib.private:
            inside.set()
            assert release.wait(10)

    class Clock:
        @staticmethod
        def sleep(_seconds: float) -> None:
            raise Interrupted  # in the mute's wait

    lib.during = hold
    unmuting = Doing(lambda: private(False))
    assert await asyncio.to_thread(inside.wait, 5)
    with monkeypatch.context() as patch:
        patch.setattr(phone_module, "time", Clock, raising=False)
        with pytest.raises(Interrupted):
            private(True)
    assert lib.now == lib.private, "the Core was not told before the wait"
    release.set()
    assert await unmuting.returned() and unmuting.error is None
    assert lib.now == lib.private and says(phone, lib)  # the unmute's thread has put it right


async def test_a_mute_waits_for_no_push_and_for_no_mute(switched: Switched) -> None:
    phone, lib, private = switched
    inside, release = threading.Event(), threading.Event()
    core = phone._core
    assert isinstance(core, Core)

    def hold(value: bool) -> None:
        if value == lib.private and not inside.is_set():
            inside.set()
            assert release.wait(10)

    entry = _core.new_entry()
    core.enter(entry)  # a push, or any other call, that does not return
    lib.during = hold
    first = Doing(lambda: private(True))
    assert await asyncio.to_thread(inside.wait, 5)
    second = Doing(lambda: private(True))
    assert await second.returned(5) and second.error is None
    assert not await first.returned(0)
    release.set()
    assert await first.returned() and first.error is None
    entry.release()


async def test_an_unmute_that_was_turned_into_a_mute_looks_at_what_came_after_it(
    switched: Switched,
) -> None:
    """Muted and unmuted again, all between the two looks of an older unmute: the value is the same
    at both, but it has told the Core to mute."""
    phone, lib, private = switched
    switch = phone._muted if lib.private else phone._camera
    threads: list[Doing] = []

    class Running(dict[threading.Lock, int]):
        def __setitem__(self, entry: threading.Lock, who: int) -> None:
            if not threads:  # the older unmute has read its value and is not counted yet
                threads.append(Doing(lambda: private(True)))
                wait_over(threads[0])
            super().__setitem__(entry, who)

    def during(value: bool) -> None:
        if threads and lib.log:  # it is in the library now, with what the mute said
            lib.during = lambda _value: None
            assert value == lib.private
            threads.append(Doing(lambda: private(False)))
            wait_over(threads[1])

    switch._running = Running()
    lib.during = during
    older = Doing(lambda: private(False))
    assert await older.returned(10) and older.error is None
    assert [thread.error for thread in threads] == [None, None]
    assert not says(phone, lib) and lib.now != lib.private, "says unmuted, but is muted"


def wait_over(doing: Doing) -> None:
    assert doing._over.wait(5)


async def test_an_interrupted_mute_of_a_stopped_phone_still_raises_the_interrupt(
    switched: Switched,
) -> None:
    phone, _lib, private = switched
    core = phone._core
    assert isinstance(core, Core)

    def stopped_and_interrupted(_value: bool) -> None:
        core._handle = None
        raise Interrupted

    _lib.during = stopped_and_interrupted
    with pytest.raises(Interrupted):
        private(True)


def at_each_step(
    files: tuple[str, ...], outer: Callable[[], object], inner: Callable[[], object]
) -> Iterator[tuple[int, BaseException | None]]:
    """As `at_step`, for every bytecode of `files`; gives what `outer` raised."""
    for number in range(1, 3000):
        seen = 0

        def trace(frame: Any, event: str, _arg: Any, number: int = number) -> Any:
            nonlocal seen
            if not frame.f_code.co_filename.endswith(files):
                return None
            frame.f_trace_opcodes = True
            if event == "opcode":
                seen += 1
                if seen == number:
                    sys.settrace(None)
                    inner()
                    sys.settrace(trace)
            return trace

        raised: BaseException | None = None
        before = sys.gettrace()
        trace_opcodes()
        sys.settrace(trace)
        try:
            outer()
        except Interrupted as error:
            raised = error
        finally:
            sys.settrace(before)
        if seen < number:
            return
        yield number, raised
    raise AssertionError("no end")


async def test_a_handler_that_mutes_in_an_unmute_neither_hangs_nor_is_undone(
    switched: Switched, monkeypatch: pytest.MonkeyPatch
) -> None:
    """A signal handler runs between two bytecodes of the same thread: it cannot wait for the
    unmute that it interrupts, and that must not take effect after it."""
    phone, lib, private = switched

    class Clock:
        @staticmethod
        def sleep(_seconds: float) -> None:
            raise AssertionError("a mute waits for its own thread")

    monkeypatch.setattr(phone_module, "time", Clock, raising=False)

    def handler() -> None:
        private(True)
        assert lib.now == lib.private
        lib.log.clear()

    wrong = [
        number
        for number, _ in at_each_step(
            ("wisesip/phone.py", "wisesip/_core.py"), lambda: private(False), handler
        )
        # before the unmute has stored its value, the unmute is the later one
        if says(phone, lib) and (not lib.private) in lib.log
    ]
    assert wrong == [], f"live after the handler's mute had returned, at {len(wrong)} steps"


async def test_an_interrupt_at_any_step_of_a_mute_leaves_what_it_says(switched: Switched) -> None:
    phone, lib, private = switched

    def interrupt() -> None:
        raise Interrupted

    wrong, steps, unmuted_first = [], 0, False

    def mute() -> None:
        sys_trace = sys.gettrace()
        sys.settrace(None)
        private(False)
        sys.settrace(sys_trace)
        private(True)

    for number, raised in at_each_step(("wisesip/phone.py", "wisesip/_core.py"), mute, interrupt):
        steps += 1
        assert raised is not None
        unmuted_first = unmuted_first or not says(phone, lib)
        if says(phone, lib) and lib.now != lib.private:
            wrong.append(number)
    assert wrong == [], f"says private but is live, at {len(wrong)} of {steps} steps"
    assert steps > 20 and unmuted_first


async def test_two_threads_that_mute_inside_their_unmutes_do_not_wait_for_each_other(
    switched: Switched,
) -> None:
    """As two `__del__` that the garbage collector runs could: each thread has an unmute running
    when it mutes."""
    phone, lib, private = switched
    both = threading.Barrier(2, timeout=10)
    nested = threading.local()

    def during(value: bool) -> None:
        if value != lib.private and not getattr(nested, "done", False):
            nested.done = True
            both.wait()
            private(True)

    lib.during = during
    threads = [Doing(lambda: private(False)) for _ in range(2)]
    for thread in threads:
        assert await thread.returned(5), "they wait for each other"
        assert thread.error is None
    assert says(phone, lib) == (lib.now == lib.private)


async def private_inside_each_others_calls(
    monkeypatch: pytest.MonkeyPatch, sides: list[tuple[int, str]]
) -> None:
    """Two switches, each a phone (by its handle) and a property. Each of two threads is inside
    the unmute (or enable) of one when it mutes (or disables) the other. A thread that waits for
    ever is ended here, so that a deadlock is a failure and no hang."""
    both, over = threading.Barrier(2, timeout=10), threading.Event()
    nested = threading.local()
    library: dict[tuple[int, str], bool] = {}  # what took effect last
    phones = {}
    for handle in {handle for handle, _ in sides}:
        phones[handle] = phone = Phone("2001", "x", "fake")
        core = Core(asyncio.get_running_loop(), lambda _event: None)
        core._handle = handle
        phone._core, phone._opened = core, True

    def put(side: tuple[int, str], private: bool) -> None:
        handle, what = side
        setattr(phones[handle], what, private == (what == "muted"))

    class Lib:
        def __getattr__(self, name: str) -> Any:
            def function(handle: int, given: Any) -> int:
                side = (handle, name.removeprefix("ws_phone_set_"))
                value = bool(getattr(given, "value", given))
                if value != (side[1] == "muted") and not getattr(nested, "done", False):
                    nested.done = True
                    both.wait()  # both calls are in the library
                    put(sides[1 - sides.index(side)], True)
                library[side] = value
                return _abi.WS_OK

            return function

    class Clock:
        @staticmethod
        def sleep(seconds: float) -> None:
            if over.is_set():
                raise Interrupted
            time.sleep(seconds)

    monkeypatch.setattr(_abi, "lib", Lib())
    monkeypatch.setattr(phone_module, "time", Clock)
    threads = [Doing(lambda side=side: put(side, False)) for side in sides]
    try:
        for thread in threads:
            assert await thread.returned(3), "they wait for each other"
    finally:
        over.set()
        ended = [await thread.returned(5) for thread in threads]
    assert ended == [True, True] and [thread.error for thread in threads] == [None, None]
    for handle, what in sides:
        assert library[handle, what] == getattr(phones[handle], what), (handle, what, library)


@pytest.mark.parametrize("what", ["muted", "camera_enabled"])
async def test_mutes_of_two_phones_inside_each_others_unmutes_do_not_wait_for_each_other(
    monkeypatch: pytest.MonkeyPatch, what: str
) -> None:
    await private_inside_each_others_calls(monkeypatch, [(8, what), (9, what)])


async def test_a_phones_mute_and_camera_inside_each_others_calls_do_not_wait_for_each_other(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    await private_inside_each_others_calls(monkeypatch, [(8, "muted"), (8, "camera_enabled")])


async def test_an_unmute_is_known_everywhere_before_another_thread_can_wait_for_it(
    switched: Switched,
) -> None:
    """Else a mute inside it, between the two, could wait while another thread waits for it."""
    phone, lib, private = switched
    switch = phone._muted if lib.private else phone._camera
    known: list[bool] = []

    class Running(dict[threading.Lock, int]):
        def __setitem__(self, entry: threading.Lock, who: int) -> None:
            known.append(switch._anywhere.get(entry) == who)
            super().__setitem__(entry, who)

    switch._running = Running()
    private(False)
    assert known == [True]
    assert not switch._running and not switch._anywhere


async def test_an_interrupted_unmute_leaves_nothing_that_counts_and_keeps_no_phone(
    switched: Switched,
) -> None:
    phone, lib, private = switched
    switch = phone._muted if lib.private else phone._camera
    anywhere = switch._anywhere
    lib.after_unmute = Interrupted()
    with pytest.raises(Interrupted):  # in the library
        private(False)
    assert not anywhere
    lib.after_unmute = None

    class Running(dict[threading.Lock, int]):
        def pop(self, *_args: Any) -> Any:
            raise Interrupted  # after the release, before anything is removed

    other = Phone("2002", "x", "fake")
    core = Core(asyncio.get_running_loop(), lambda _event: None)
    core._handle = 9
    other._core, other._opened = core, True
    other_switch = other._muted if lib.private else other._camera
    other_switch._running = Running()
    with pytest.raises(Interrupted):
        other_switch.set(not lib.private, lambda: True)
    assert len(anywhere) == 1 and not any(entry.locked() for entry in anywhere)
    gone = weakref.ref(other)
    del other, other_switch, core
    await until(lambda: gc.collect() >= 0 and gone() is None, 3)
    private(False)  # the next one of any switch tidies it
    assert not anywhere


@pytest.mark.parametrize("registry", ["_RUNNING", "_LIVE_BRIDGES"])
@pytest.mark.parametrize("when", ["after the exit's copy", "before the start is registered"])
async def test_a_start_that_meets_the_exit_is_stopped_or_refused(
    monkeypatch: pytest.MonkeyPatch, registry: str, when: str
) -> None:
    started: list[str] = []
    stopped: list[str] = []
    outcome: list[str] = []
    loop = asyncio.get_running_loop()

    class Lib:
        def __getattr__(self, name: str) -> Any:
            def function(*args: Any) -> int:
                if name.endswith("_start"):
                    started.append(name)
                    args[2]._obj.value = 8
                if name.endswith("_stop"):
                    stopped.append(name)
                return _abi.WS_OK

            return function

    def start() -> None:
        try:
            if registry == "_RUNNING":
                Core.start(CoreConfig("2001", "x", "127.0.0.1"), loop, lambda _e: None)
            else:
                BridgeCore.start(8000, 0, loop, lambda _s: None, lambda *_: None)
            outcome.append("started")
        except PhoneError as error:
            outcome.append(error.code.value)

    class Registry(set[Any]):
        met = False

        def copy(self) -> set[Any]:
            snapshot = super().copy()
            if when == "after the exit's copy" and not self.met:
                self.met = True
                start()
            return snapshot

        def add(self, thing: Any) -> None:
            if when == "before the start is registered" and not self.met:
                self.met = True
                _core._stop_leftovers()
            super().add(thing)

    monkeypatch.setattr(_abi, "lib", Lib())
    monkeypatch.setattr(_core, "_exiting", False, raising=False)
    for name in ("_RUNNING", "_LIVE_BRIDGES"):
        monkeypatch.setattr(_core, name, Registry() if name == registry else set())
    if when == "after the exit's copy":
        _core._stop_leftovers()
    else:
        start()
    assert len(started) == len(stopped), "started, and neither stopped nor pinned"
    assert outcome == ["stopped"] and not getattr(_core, registry)
    phone = Phone("2001", "x", "127.0.0.1")  # and what an app gets
    with pytest.raises(PhoneError) as raised:
        await phone.__aenter__()
    assert raised.value.code is PhoneErrorCode.STOPPED and phone._core is None
    with pytest.raises(PhoneError) as raised:
        await Accounts().__aenter__()
    assert raised.value.code is PhoneErrorCode.STOPPED and started == []


async def test_pushes_that_race_the_stop_of_a_bridge_are_waited_for(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    """The Bridge alone, pushes straight to it: one is nearly always running when it stops."""

    class Lib:
        def __init__(self, real: Any) -> None:
            self._real, self._lock = real, threading.Lock()
            self.running = self.calls = 0
            self.bad = self.stopping = False

        def ws_bridge_push_audio(self, *args: Any) -> int:
            with self._lock:
                self.running += 1
                self.calls += 1
            try:
                time.sleep(0.0005)
                return _abi.WS_OK if self.stopping else int(self._real.ws_bridge_push_audio(*args))
            finally:
                with self._lock:
                    self.running -= 1

        def ws_bridge_stop(self, handle: int) -> int:
            with self._lock:
                self.stopping = True
                self.bad = self.running > 0
            while self.running:  # no crash: the fault is noted
                time.sleep(0.0005)
            return int(self._real.ws_bridge_stop(handle))

        def __getattr__(self, name: str) -> Any:
            return getattr(self._real, name)

    real, loop = _abi.lib, asyncio.get_running_loop()
    bad = calls = 0
    for round_ in range(30):
        lib = Lib(real)
        monkeypatch.setattr(_abi, "lib", lib)
        bridge = BridgeCore.start(8000, 0, loop, lambda _s: None, lambda *_: None)

        def push(bridge: BridgeCore = bridge) -> None:
            with contextlib.suppress(PhoneError):
                while True:
                    bridge.push_audio(LOUD[:160], 8000)

        pushers = [Doing(push) for _ in range(3)]
        await asyncio.sleep(random.Random(round_).random() / 200)
        await asyncio.wait_for(bridge.stop(), 5)
        for pusher in pushers:
            assert await pusher.returned(5) and pusher.error is None
        bad += lib.bad
        calls += lib.calls
    assert bad == 0, f"stopped under a push in {bad} of 30 rounds"
    assert calls > 30


AT_EXIT = """
import asyncio, sys, threading, time
import numpy as np
from wisesip import _abi, _core
from wisesip.accounts import Account, Accounts

port, kind = int(sys.argv[1]), sys.argv[2]
keep = []
real = _abi.lib
inside = threading.Event()

class Stalled:
    def ws_bridge_push_audio(self, *args):
        inside.set()
        time.sleep(1000)
    def __getattr__(self, name):
        return getattr(real, name)

def push(accounts):
    silence = np.zeros(160, dtype=np.int16)
    while True:
        try:
            accounts.push_audio(silence, 8000)
            for phone in accounts.phones:
                phone._core.set_muted(False)
        except Exception:
            time.sleep(0.001)

async def main():
    accounts = Accounts()
    await accounts.__aenter__()
    keep.append(accounts)
    await accounts.add(Account("2001", "x", "127.0.0.1", port=port))
    if kind == "stalled":
        _core._EXIT_STOP_SECONDS = _core._EXIT_BRIDGE_SECONDS = 1.0
        _abi.lib = Stalled()
    for _ in range(3):
        threading.Thread(target=push, args=(accounts,), daemon=True).start()
    if kind == "stalled":
        inside.wait(5)
    await asyncio.sleep(0.1)

asyncio.run(main())
print("end", flush=True)
"""


@pytest.mark.parametrize(("kind", "runs"), [("pushing", 3), ("stalled", 3)])
def test_the_interpreter_exits_in_time_while_other_threads_push(
    server: Server, kind: str, runs: int
) -> None:
    """With "stalled", the Bridge's push never returns, so its stop hangs past the exit's limit
    and its thread goes on calling back; the exit closes the library's callback gate last, so
    every exit is clean, on Linux too (it crashed 37 of 40 times before the gate)."""
    for _ in range(runs):
        began = time.monotonic()
        done = subprocess.run(
            [sys.executable, "-c", AT_EXIT, str(server.port), kind],
            check=False,
            capture_output=True,
            text=True,
            timeout=30,
        )
        took = time.monotonic() - began
        assert done.stdout.strip() == "end", (done.returncode, done.stderr[-300:])
        assert took < 6
        assert done.returncode == 0, done.stderr[-300:]
        assert done.stderr.strip() == "", done.stderr[-300:]


# A stop that hangs for ever, in the library's own function, with the pushes going on or a call
# up: the exit's limit passes, the stop is pinned, and the library's threads still call back.
HUNG_BRIDGE_STOP = AT_EXIT.replace(
    """    def ws_bridge_push_audio(self, *args):
        inside.set()
        time.sleep(1000)""",
    """    def ws_bridge_stop(self, *args):
        inside.set()
        time.sleep(1000)""",
).replace(
    "        inside.wait(5)",  # only the exit's stop sets it: waiting here would use 5 s of the 8
    "        pass",
)

HUNG_PHONE_STOP = """
import asyncio, sys, threading, time
from wisesip import Phone, _abi, _core

port = int(sys.argv[1])
keep = []
real = _abi.lib
inside = threading.Event()


class Stalled:
    def ws_phone_stop(self, *args):
        inside.set()
        time.sleep(1000)

    def __getattr__(self, name):
        return getattr(real, name)


async def main():
    a = Phone("2001", "x", "127.0.0.1", port=port, media="synthetic")
    b = Phone("2002", "x", "127.0.0.1", port=port, media="synthetic")
    await a.__aenter__()
    await b.__aenter__()
    keep.extend([a, b])
    call = a.start_call("2002")
    while not b.calls:
        await asyncio.sleep(0.01)
    b.calls[0].answer()
    await call.connected()
    _core._EXIT_STOP_SECONDS = 1.0
    _abi.lib = Stalled()
    await asyncio.sleep(0.3)


asyncio.run(main())
print("end", flush=True)
"""


@pytest.mark.parametrize(
    "script", [HUNG_BRIDGE_STOP, HUNG_PHONE_STOP], ids=["bridge stop", "phone stop in a call"]
)
def test_the_interpreter_exits_cleanly_while_a_stop_hangs_for_ever(
    server: Server, script: str
) -> None:
    assert "ws_bridge_push_audio(self" not in script  # the replacement took
    for _ in range(3):
        began = time.monotonic()
        done = subprocess.run(
            [sys.executable, "-c", script, str(server.port), "stalled"],
            check=False,
            capture_output=True,
            text=True,
            timeout=30,
        )
        assert done.stdout.strip() == "end", (done.returncode, done.stderr[-300:])
        assert time.monotonic() - began < 8
        assert done.returncode == 0, done.stderr[-300:]
        assert done.stderr.strip() == "", done.stderr[-300:]


class _Stoppable:
    """A Core or a Bridge as the exit sees it: `_stop_blocking` and nothing else."""

    def __init__(self, log: list[Any], name: str, status: int = _abi.WS_OK, hang: bool = False):
        self.log, self.name, self.status, self.hang = log, name, status, hang
        self.release = threading.Event()

    def _stop_blocking(self) -> int:
        self.log.append(self.name)
        if self.hang:
            self.release.wait(10)
        return self.status


def test_the_exit_stops_phones_then_bridges_and_does_not_wait_for_callbacks_itself(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    """The closing of the callbacks is its own atexit handler (below), so that no Python code
    stands between the stops and it: the stops are all this function does."""
    log: list[Any] = []

    class Lib:
        def __getattr__(self, name: str) -> Callable[..., int]:
            def function(*args: Any) -> int:
                log.append((name, *args))
                return _abi.WS_OK

            return function

    hung = _Stoppable(log, "hung phone", hang=True)
    refused = _Stoppable(log, "refused bridge", status=_abi.WS_ERR_WRONG_STATE)
    monkeypatch.setattr(_abi, "lib", Lib())
    monkeypatch.setattr(_core, "_exiting", False, raising=False)
    monkeypatch.setattr(_core, "_RUNNING", {hung})
    monkeypatch.setattr(_core, "_LIVE_BRIDGES", {refused})
    monkeypatch.setattr(_core, "_EXIT_STOP_SECONDS", 0.2)
    monkeypatch.setattr(_core, "_EXIT_BRIDGE_SECONDS", 0.2)
    try:
        _core._stop_leftovers()
    finally:
        hung.release.set()
    assert log == ["hung phone", "refused bridge"]  # no second wait for the callbacks here


def test_the_whole_exit_keeps_its_limit_of_ten_seconds() -> None:
    assert (
        _core._EXIT_STOP_SECONDS + _core._EXIT_BRIDGE_SECONDS + _core._EXIT_CALLBACKS_SECONDS
        == 10.0
    )


# The exit's handlers as atexit runs them: `late` is registered after wisesip is imported, `early`
# before. The library's close is a spy here (a Python function, registered as the C one is).
ORDER = """
import atexit, ctypes, sys, time
log = []
real_register = atexit.register


def register(function, *args):  # notes what wisesip registers, and when each handler runs
    name = getattr(function, "__name__", "")
    if name not in ("ws_callbacks_close", "_stop_leftovers", "_absorb_pending_interrupt"):
        return real_register(function, *args)
    if name == "ws_callbacks_close":
        log.append("native-close" if isinstance(function, ctypes._CFuncPtr) else "python-close")

    def run():
        log.append(f"close({args[0]})" if name == "ws_callbacks_close" else name)
        return function(*args)

    return real_register(run)


atexit.register = register
atexit.register(lambda: print("|".join(log), flush=True))  # early: runs after all of wisesip's
from wisesip import _core

atexit.register = real_register
atexit.register(lambda: log.append("late"))  # late: runs before them
kind = sys.argv[1]


class Thing:
    def __init__(self, name, hang):
        self.name, self.hang = name, hang

    def _stop_blocking(self):
        log.append(self.name)
        if self.hang:
            time.sleep(5)
        return 0


if kind == "hung":
    _core._EXIT_STOP_SECONDS = _core._EXIT_BRIDGE_SECONDS = 0.2
    _core._RUNNING.add(Thing("phone", True))
    _core._LIVE_BRIDGES.add(Thing("bridge", False))
elif kind == "interrupt":
    def stop_all(things, deadline):
        log.append("stops")
        raise KeyboardInterrupt
    _core._stop_all = stop_all
else:
    def stop_all(things, deadline):
        log.append("stops")
    _core._stop_all = stop_all
"""


@pytest.mark.parametrize(
    ("kind", "expected"),
    [
        (
            "plain",
            "native-close|late|_absorb_pending_interrupt|_stop_leftovers|stops|stops|close(1000)",
        ),  # nothing left: it is called all the same
        (
            "hung",
            "native-close|late|_absorb_pending_interrupt|_stop_leftovers|phone|bridge|close(1000)",
        ),  # after the limit of a stop that hangs
        (
            "interrupt",
            "native-close|late|_absorb_pending_interrupt|_stop_leftovers|stops|close(1000)",
        ),  # an interrupt ends the stops early
    ],
)
def test_the_exit_closes_the_callbacks_once_right_after_the_stops(kind: str, expected: str) -> None:
    done = subprocess.run(
        [sys.executable, "-c", ORDER, kind],
        check=False,
        capture_output=True,
        text=True,
        timeout=30,
    )
    assert done.returncode == 0, done.stderr[-300:]
    assert done.stdout.strip() == expected, done.stderr[-300:]


# A SIGINT at the exit, forced with PyErr_SetInterrupt (what the signal handler does), at three
# places among the exit's handlers, which run in this order: _absorb_pending_interrupt,
# _stop_leftovers, the library's close. "entry": pending when the exit begins. "after-absorber":
# sent between the absorber and the stops. "before-close": sent between the stops and the close.
# Two phones are in a call and their callbacks go on; `after` counts the callbacks that ran after
# the library's closing, in a handler registered before wisesip, which runs after it. `sink` (also
# registered before wisesip) takes an interrupt that is pending right after the close.
# The test starts it with SIGINT ignored, as a shell's background job has it (ws-sim runs a gate
# that way): Python then installs no handler and PyErr_SetInterrupt does nothing, so it sets its own.
INTERRUPTED = """
import asyncio, atexit, ctypes, signal, sys, time
signal.signal(signal.SIGINT, signal.default_int_handler)
count = [0]


def after_the_close():
    before = count[0]
    time.sleep(0.4)
    from wisesip import _core
    left = bool(_core._RUNNING)
    print("AFTER", count[0] - before, "LEFT" if left else "CLEAN", flush=True)


def sink():
    pass


atexit.register(after_the_close)
atexit.register(sink)
port, when, stop = int(sys.argv[1]), sys.argv[2], sys.argv[3]
real_register = atexit.register


def register(function, *args):
    name = getattr(function, "__name__", "")
    if when == "after-absorber" and name == "_absorb_pending_interrupt":
        real_register(ctypes.pythonapi.PyErr_SetInterrupt)
    if when == "before-close" and name == "_stop_leftovers":
        real_register(ctypes.pythonapi.PyErr_SetInterrupt)
    return real_register(function, *args)


atexit.register = register
from wisesip import Phone, _abi, _core

atexit.register = real_register
if when == "entry":  # pending when the exit begins
    atexit.register(ctypes.pythonapi.PyErr_SetInterrupt)

for name in ("_event_callback", "_audio_callback", "_video_callback"):
    original = getattr(_core.Core, name)

    def counted(self, *args, _original=original):
        count[0] += 1
        return _original(self, *args)

    setattr(_core.Core, name, counted)

real = _abi.lib


class Stalled:
    def ws_phone_stop(self, *args):
        time.sleep(1000)

    def __getattr__(self, name):
        return getattr(real, name)


async def main():
    a = Phone("2001", "x", "127.0.0.1", port=port, media="synthetic")
    b = Phone("2002", "x", "127.0.0.1", port=port, media="synthetic")
    await a.__aenter__()
    await b.__aenter__()
    keep.extend([a, b])
    call = a.start_call("2002")
    while not b.calls:
        await asyncio.sleep(0.01)
    b.calls[0].answer()
    await call.connected()
    if stop == "hung":
        _core._EXIT_STOP_SECONDS = 1.0
        _abi.lib = Stalled()
    await asyncio.sleep(0.3)


keep = []
asyncio.run(main())
print("end", flush=True)
"""
SIGINT_IGNORED = ["/bin/sh", "-c", 'trap "" INT; exec "$@"', "sh"]
INTERRUPT_RUNS = int(os.environ.get("WISESIP_INTERRUPT_RUNS", "20"))


@pytest.mark.parametrize(
    ("when", "stop", "raised_in"),
    [
        ("entry", "hung", "_absorb_pending_interrupt"),
        ("after-absorber", "hung", "_stop_leftovers"),  # the stops are skipped: the phones are left
        ("before-close", "hung", "sink"),
        ("entry", "normal", "_absorb_pending_interrupt"),  # and the stops still run
    ],
    ids=[
        "pending on entry, hung stop",
        "after the absorber, hung stop",
        "before the close, hung stop",
        "pending on entry",
    ],
)
def test_an_interrupt_at_the_exit_never_skips_the_closing_of_the_callbacks(
    server: Server, when: str, stop: str, raised_in: str
) -> None:
    bad: list[str] = []
    for run in range(INTERRUPT_RUNS):
        done = subprocess.run(
            [*SIGINT_IGNORED, sys.executable, "-c", INTERRUPTED, str(server.port), when, stop],
            check=False,
            capture_output=True,
            text=True,
            timeout=40,
        )
        lines = done.stdout.split()
        left = "CLEAN" if stop == "normal" and when == "entry" else "LEFT"
        expected = ["end", "AFTER", "0", left]
        # the interrupt really was sent, and raised where this case says
        sent = "KeyboardInterrupt" in done.stderr and f"in {raised_in}" in done.stderr
        if done.returncode != 0 or lines != expected or not sent:
            bad.append(f"run {run}: exit {done.returncode} {lines} {done.stderr[-160:]!r}")
    assert not bad, f"{len(bad)} of {INTERRUPT_RUNS}: {bad[:3]}"
