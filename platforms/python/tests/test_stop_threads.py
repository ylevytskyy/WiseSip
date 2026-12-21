"""Stops on the real library: a thread of their own each, and a cancel never reaches a later caller.

* Every native stop runs on a thread of its own, not in the loop's default executor that the app
  shares: with more phones than workers, or with every worker busy with the app's jobs, the phones
  are all asked at once and nothing waits for the app.
* After a cancel-all (a loop shutting down), the first call of `Accounts.stop`, `remove` or
  `Phone.stop` that nobody cancelled finishes; it is not given the CancelledError of the stop that
  was cancelled and is still unwinding.

Other uses of the default executor in this package: none (the library calls that can wait for a
callback or the network are the stops; start, dial, stats, hold, push_audio and the Bridge's start
run on the caller's thread and do not wait for the shared pool).
"""

from __future__ import annotations

import asyncio
import os
import signal
import subprocess
import threading
import time
from collections.abc import Iterator
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from typing import Any

import pytest
from conftest import Server

from wisesip import Phone, PhoneError, PhoneErrorCode, _abi
from wisesip.accounts import Account, Accounts

ROOT = Path(__file__).resolve().parents[3]


class StopSpy:
    """The library, with `ws_phone_stop` noted (when it was asked) and optionally slowed."""

    def __init__(self, real: Any, delay: float = 0.0) -> None:
        self._real, self.delay, self.asked = real, delay, []
        self.release: threading.Event | None = None

    def ws_phone_stop(self, handle: Any) -> int:
        self.asked.append(time.monotonic())
        if self.release is not None:
            self.release.wait(10)
        time.sleep(self.delay)
        return self._real.ws_phone_stop(handle)  # type: ignore[no-any-return]

    def __getattr__(self, name: str) -> Any:
        return getattr(self._real, name)


async def phones(accounts: Accounts, server: Server, count: int, base: int = 3000) -> None:
    for number in range(count):
        await accounts.add(Account(str(base + number), "x", server.host, port=server.port))


@pytest.mark.parametrize("workers", [2, 5])
async def test_more_phones_than_workers_are_all_asked_to_stop_at_once(
    server: Server, workers: int, monkeypatch: pytest.MonkeyPatch
) -> None:
    asyncio.get_running_loop().set_default_executor(ThreadPoolExecutor(workers))
    accounts = Accounts()
    await accounts.__aenter__()
    await phones(accounts, server, 10)
    spy = StopSpy(_abi.lib, delay=0.4)
    monkeypatch.setattr(_abi, "lib", spy)
    began = time.monotonic()
    await asyncio.wait_for(accounts.stop(), 20)
    assert len(spy.asked) == 10
    assert max(spy.asked) - min(spy.asked) < 0.3  # all asked together
    assert time.monotonic() - began < 1.5  # not ten in a row, nor five in two rounds


async def test_workers_all_busy_with_the_apps_jobs_do_not_hold_up_stop_or_remove(
    server: Server, monkeypatch: pytest.MonkeyPatch
) -> None:
    loop = asyncio.get_running_loop()
    pool = ThreadPoolExecutor(2)
    loop.set_default_executor(pool)
    accounts = Accounts()
    await accounts.__aenter__()
    await phones(accounts, server, 4)
    blocked = threading.Event()
    for _ in range(2):  # every worker of the shared pool is busy
        loop.run_in_executor(None, blocked.wait, 20)
    try:
        await asyncio.wait_for(accounts.remove(accounts.list[0]), 10)
        await asyncio.wait_for(accounts.stop(), 10)
    finally:
        blocked.set()
        pool.shutdown(wait=False)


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


async def test_forty_phones_on_a_silent_server_stop_in_about_one_phones_time(
    own_proxy: tuple[subprocess.Popen[str], int],
) -> None:
    proxy, port = own_proxy
    accounts = Accounts()
    await accounts.__aenter__()
    for number in range(40):
        await accounts.add(Account(str(3000 + number), "x", "127.0.0.1", port=port))
    os.kill(proxy.pid, signal.SIGSTOP)  # the server stops answering
    began = time.monotonic()
    await asyncio.wait_for(accounts.stop(), 60)
    assert time.monotonic() - began < 9  # the Core's own wait for one phone is about 5 s


async def cancel_all(ticks: int) -> None:
    for _ in range(ticks):
        await asyncio.sleep(0)
    for task in asyncio.all_tasks():
        if task is not asyncio.current_task():
            task.cancel()
    await asyncio.sleep(0)


@pytest.mark.parametrize("what", ["Accounts.stop", "remove", "Phone.stop"])
@pytest.mark.parametrize("ticks", range(11))
async def test_the_first_call_after_a_cancel_all_is_not_given_the_cancelled_stops_error(
    server: Server, what: str, ticks: int
) -> None:
    accounts = Accounts()
    await accounts.__aenter__()
    await phones(accounts, server, 3, base=3100)
    first = accounts.list[0]
    phone = accounts.phones[0]
    started = {
        "Accounts.stop": accounts.stop,
        "remove": lambda: accounts.remove(first),
        "Phone.stop": phone.stop,
    }[what]
    task = asyncio.ensure_future(started())
    await cancel_all(ticks)
    await asyncio.gather(task, return_exceptions=True)
    if what == "Accounts.stop":
        await asyncio.wait_for(accounts.stop(), 15)  # the first call: no CancelledError
    elif what == "remove":
        await asyncio.wait_for(accounts.remove(first), 15)
        await asyncio.wait_for(accounts.stop(), 15)
    else:
        await asyncio.wait_for(phone.stop(), 15)
        await asyncio.wait_for(accounts.stop(), 15)
    assert accounts._unstopped == [] and accounts._bridge is None


@pytest.mark.parametrize("ticks", [0, 3, 10])
@pytest.mark.parametrize("what", ["Accounts.stop", "remove", "Phone.stop"])
async def test_the_first_call_after_a_cancel_all_with_a_silent_server(
    own_proxy: tuple[subprocess.Popen[str], int], what: str, ticks: int
) -> None:
    proxy, port = own_proxy
    accounts = Accounts()
    await accounts.__aenter__()
    for number in range(2):
        await accounts.add(Account(str(3200 + number), "x", "127.0.0.1", port=port))
    first, phone = accounts.list[0], accounts.phones[0]
    os.kill(proxy.pid, signal.SIGSTOP)
    started = {
        "Accounts.stop": accounts.stop,
        "remove": lambda: accounts.remove(first),
        "Phone.stop": phone.stop,
    }[what]
    task = asyncio.ensure_future(started())
    await asyncio.sleep(0.2)  # the native stops are under way
    await cancel_all(ticks)
    await asyncio.gather(task, return_exceptions=True)
    if what == "Accounts.stop":
        await asyncio.wait_for(accounts.stop(), 30)
    elif what == "remove":
        await asyncio.wait_for(accounts.remove(first), 30)
        await asyncio.wait_for(accounts.stop(), 30)
    else:
        await asyncio.wait_for(phone.stop(), 30)
        await asyncio.wait_for(accounts.stop(), 30)
    assert accounts._unstopped == []


async def test_a_cancelled_stop_whose_native_stop_later_succeeds_is_no_longer_tracked(
    server: Server, monkeypatch: pytest.MonkeyPatch
) -> None:
    accounts = Accounts()
    await accounts.__aenter__()
    await phones(accounts, server, 1, base=3300)
    phone = accounts.phones[0]
    spy = StopSpy(_abi.lib)
    spy.release = threading.Event()
    monkeypatch.setattr(_abi, "lib", spy)
    stopping = asyncio.ensure_future(phone.stop())
    await asyncio.sleep(0.2)  # ws_phone_stop is running, held open
    assert phone._stopping is not None
    phone._stopping.cancel()  # the awaiting task is cancelled; the native stop is not
    await asyncio.gather(stopping, return_exceptions=True)
    assert accounts._unstopped == [phone]
    spy.release.set()
    for _ in range(200):
        if not accounts._unstopped:
            break
        await asyncio.sleep(0.02)
    assert accounts._unstopped == []  # settled when the native stop finished
    monkeypatch.undo()
    await accounts.stop()


async def test_splitting_a_private_call_is_not_merged_not_a_focus(server: Server) -> None:
    """The real Core's answer: split of a leg that is not merged is NOT_MERGED, where focus of the
    same call would be OK (a split that called ws_bridge_focus_call would not raise)."""
    (user_a, pw_a), (user_b, pw_b) = server.users[0], server.users[1]
    account = Account(user_a, pw_a, server.host, port=server.port)
    async with Accounts() as accounts, Phone(user_b, pw_b, server.host, port=server.port) as far:
        await accounts.add(account)
        call = accounts.start_call(account, user_b)
        while not far.calls:
            await asyncio.sleep(0.01)
        far.calls[0].answer()
        await call.connected()
        await asyncio.sleep(0.3)
        accounts.focus(call)  # private: OK
        with pytest.raises(PhoneError) as raised:
            accounts.split(call)
        assert raised.value.code is PhoneErrorCode.NOT_MERGED


async def test_a_native_stop_that_fails_does_not_settle_the_phone(
    server: Server, monkeypatch: pytest.MonkeyPatch
) -> None:
    accounts = Accounts()
    await accounts.__aenter__()
    await phones(accounts, server, 1, base=3400)
    phone = accounts.phones[0]
    assert phone._core is not None
    handle = phone._core.handle
    real = _abi.lib

    class Failing:
        def ws_phone_stop(self, _handle: Any) -> int:
            return _abi.WS_ERR_WRONG_STATE  # the library says no (and has not stopped it)

        def __getattr__(self, name: str) -> Any:
            return getattr(real, name)

    monkeypatch.setattr(_abi, "lib", Failing())
    with pytest.raises(PhoneError):
        await asyncio.wait_for(phone.stop(), 10)
    assert accounts._unstopped == [phone] and not phone._native_done  # still tracked
    monkeypatch.undo()
    real.ws_phone_stop(handle)  # the test's own clean-up of what it left running
    phone._core._stop_status = _abi.WS_OK  # type: ignore[union-attr]
    await asyncio.wait_for(accounts.stop(), 10)
