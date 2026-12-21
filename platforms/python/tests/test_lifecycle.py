"""A phone that is dropped, and commands that race the stop: the process must not crash."""

from __future__ import annotations

import asyncio
import subprocess
import sys
import threading
import wave
from pathlib import Path
from typing import Any

import numpy as np
from conftest import Server
from fake_core import FakeCore, end

from wisesip import CallEndKind, CallState, Phone, PhoneError, PhoneErrorCode, _abi
from wisesip._core import Change

# Two synthetic phones in a call; the loop ends without stop(), the phones are garbage, and
# the Core goes on calling back for two seconds.
DROPPED = """
import asyncio, gc, sys, time
from wisesip import Phone

host, port, a_user, a_pw, b_user, b_pw = sys.argv[1:7]

async def main():
    a = Phone(a_user, a_pw, host, port=int(port), media="synthetic")
    b = Phone(b_user, b_pw, host, port=int(port), media="synthetic")
    await a.__aenter__()
    await b.__aenter__()
    call = a.start_call(b_user)
    async for incoming in b.incoming():
        incoming.answer()
        break
    await asyncio.wait_for(call.connected(), 5)
    await asyncio.sleep(0.3)

asyncio.run(main())
gc.collect()
time.sleep(2)
print("alive")
"""


def test_a_running_phone_dropped_without_stop_does_not_crash_the_process(
    server: Server, tmp_path: Path
) -> None:
    script = tmp_path / "dropped.py"
    script.write_text(DROPPED)
    (a_user, a_password), (b_user, b_password) = server.users[:2]
    done = subprocess.run(
        [sys.executable, str(script), server.host, str(server.port)]
        + [a_user, a_password, b_user, b_password],
        capture_output=True,
        text=True,
        timeout=60,
        check=False,
    )
    assert done.returncode == 0, (done.returncode, done.stdout, done.stderr)
    assert done.stdout.strip() == "alive"


class _Lib:
    """The library, with two functions replaced: a slow push and a stop that is written down."""

    def __init__(self, real: Any, log: list[str], entered: threading.Event) -> None:
        self._real, self._log, self._entered = real, log, entered
        self.release = threading.Event()

    def ws_phone_push_audio(self, *_args: Any) -> int:
        self._entered.set()
        self.release.wait(5)
        self._log.append("push returned")
        return _abi.WS_OK

    def ws_phone_stop(self, handle: Any) -> int:
        self._log.append("stop")
        return self._real.ws_phone_stop(handle)

    def __getattr__(self, name: str) -> Any:
        return getattr(self._real, name)


async def test_stop_waits_for_a_command_in_flight_before_it_stops_the_phone(
    server: Server, monkeypatch: Any
) -> None:
    user, password = server.users[0]
    log: list[str] = []
    entered = threading.Event()
    lib = _Lib(_abi.lib, log, entered)
    async with Phone(user, password, server.host, port=server.port) as phone:
        monkeypatch.setattr(_abi, "lib", lib)
        core = phone._core
        assert core is not None
        pusher = threading.Thread(
            target=lambda: core.push_audio(np.zeros(160, dtype=np.int16), 8000)
        )
        pusher.start()
        assert entered.wait(5)
        stopping = asyncio.ensure_future(phone.stop())
        await asyncio.sleep(0.3)
        assert log == [], "the stop reached the Core while a command was still in it"
        lib.release.set()
        await asyncio.wait_for(stopping, 10)
        pusher.join(5)
    assert log == ["push returned", "stop"]


async def test_commands_from_another_thread_racing_the_stop_get_stopped_or_wrong_state(
    server: Server,
) -> None:
    user, password = server.users[0]
    answers: set[str] = set()
    for round_ in range(40):
        async with Phone(user, password, server.host, port=server.port) as phone:
            core = phone._core
            assert core is not None
            started = threading.Event()

            def push(core: Any = core, started: threading.Event = started) -> None:
                samples = np.zeros(160, dtype=np.int16)
                while True:
                    started.set()
                    try:
                        core.push_audio(samples, 8000)
                    except PhoneError as error:
                        answers.add(error.code.value)
                        if error.code is PhoneErrorCode.STOPPED:
                            return

            pusher = threading.Thread(target=push)
            pusher.start()
            started.wait(5)
            await asyncio.sleep(round_ * 0.0005)
            await phone.stop()
            await asyncio.get_running_loop().run_in_executor(None, pusher.join, 10)
            assert not pusher.is_alive()
    assert answers <= {"stopped", "wrong_state"}, answers


class _StoppingCore(FakeCore):
    """As the real Core: stop() takes the handle away at once, and the call's ENDED comes later."""

    def push_audio(self, samples: np.ndarray, sample_rate: int) -> None:
        if self._stopped:
            raise PhoneError(PhoneErrorCode.STOPPED)

    async def stop(self) -> None:
        self._stopped = True
        await asyncio.sleep(0.05)
        for call_id in sorted(self._live):
            self.post_call(
                Change.ENDED, call_id, CallState.ENDED, end=end(CallEndKind.PHONE_STOPPED)
            )
        await super().stop()


async def test_play_ends_without_an_error_when_the_phone_stops_during_it(tmp_path: Path) -> None:
    wav = tmp_path / "tone.wav"
    with wave.open(str(wav), "wb") as out:
        out.setnchannels(1)
        out.setsampwidth(2)
        out.setframerate(8000)
        out.writeframes(np.zeros(8000 * 2, dtype=np.int16).tobytes())  # 2 s
    for trial in range(25):

        def factory(config: Any, loop: Any, handler: Any) -> _StoppingCore:
            return _StoppingCore(config, loop, handler)

        async with Phone("1001", "x", "fake", _core_factory=factory) as phone:
            core = phone._core
            assert isinstance(core, _StoppingCore)
            core.post_call(Change.CREATED, 7, CallState.INCOMING)
            [call] = phone.calls
            core.post_call(Change.ANSWERED, 7, CallState.ACTIVE, answered=True)
            core._live.add(7)
            playing = asyncio.ensure_future(call.play(wav))
            await asyncio.sleep(0.1 + trial * 0.0073)
            await phone.stop()
            await asyncio.wait_for(playing, 5)  # raises what play raised
