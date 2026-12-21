"""The interpreter exits while the server does not answer: the phones stop together, then the Bridge.

A phone's stop waits for its server to answer the unregistration, which the Core gives up on
after about 5 s. The test starts its own test proxy, registers two phones through it and calls one from the other, suspends
that proxy (SIGSTOP; it is the test's own child, and it is continued and ended in `finally`)
and lets the child process exit. Run one after another the stops would use up the budget before
any Bridge was stopped; the exit must stop the phones at once, then the Bridge, and leave
nothing pinned. Worst case for the exit's duration: `_EXIT_STOP_SECONDS`, `_EXIT_BRIDGE_SECONDS`
and `_EXIT_CALLBACKS_SECONDS` (10 s), only reached by a stop that hangs.
"""

from __future__ import annotations

import asyncio
import os
import signal
import subprocess
import sys
import time
from pathlib import Path

from wisesip.accounts import Account, Accounts

ROOT = Path(__file__).resolve().parents[3]

CHILD = """
import atexit, asyncio, sys
def last():  # registered before wisesip: it runs after wisesip's own exit handler
    from wisesip import _core
    left = [b for b in _core._LIVE_BRIDGES if b._handle is not None or b._stopping is not None]
    pinned = bool(left) or bool(_core._RUNNING)
    print("PINNED" if pinned else "CLEAN", flush=True)
atexit.register(last)
from wisesip.accounts import Account, Accounts

port = int(sys.argv[1])
keep = []

async def main():
    accounts = Accounts()
    await accounts.__aenter__()
    keep.append(accounts)
    a = await accounts.add(Account("2001", "x", "127.0.0.1", port=port))
    b = await accounts.add(Account("2002", "x", "127.0.0.1", port=port))
    call = accounts.start_call(a.account, "2002")  # a call to end: its BYE gets no answer
    while not b.calls:
        await asyncio.sleep(0.01)
    b.calls[0].answer()
    await call.connected()
    print("ready", flush=True)
    await asyncio.to_thread(sys.stdin.readline)

asyncio.run(main())
"""


def test_the_exit_stops_two_phones_whose_server_is_silent_and_then_the_bridge() -> None:
    proxy = subprocess.Popen(
        [str(ROOT / "target" / "release" / "wisesip-testproxy"), "--port", "0"],
        stdout=subprocess.PIPE,
        text=True,
        cwd=ROOT,
    )
    child: subprocess.Popen[str] | None = None
    try:
        assert proxy.stdout is not None
        port = int(proxy.stdout.readline().split()[1])
        child = subprocess.Popen(
            [sys.executable, "-c", CHILD, str(port)],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
        )
        assert child.stdout is not None and child.stdin is not None
        assert child.stdout.readline().strip() == "ready"
        os.kill(proxy.pid, signal.SIGSTOP)  # the server stops answering
        began = time.monotonic()
        child.stdin.write("go\n")
        child.stdin.flush()
        out, err = child.communicate(timeout=30)
        took = time.monotonic() - began
        assert child.returncode == 0, (child.returncode, err[-300:])
        assert out.split()[-1] == "CLEAN", (out, err[-300:])  # no phone and no Bridge pinned
        print(f"exit took {took:.1f}s")
        assert took < 12, took
    finally:
        if child is not None and child.poll() is None:
            child.kill()
            child.wait()
        os.kill(proxy.pid, signal.SIGCONT)
        proxy.terminate()
        try:
            proxy.wait(timeout=5)
        except subprocess.TimeoutExpired:
            proxy.kill()
            proxy.wait()


async def test_accounts_stop_asks_all_phones_at_once_when_the_server_is_silent() -> None:
    """Four phones in two calls, the server suspended: each phone's stop takes the Core about 5 s,
    so one after another it would take about 20 s; together it takes about 5 s."""
    proxy = subprocess.Popen(  # noqa: ASYNC220 - the test's own proxy
        [str(ROOT / "target" / "release" / "wisesip-testproxy"), "--port", "0"],
        stdout=subprocess.PIPE,
        text=True,
        cwd=ROOT,
    )
    try:
        assert proxy.stdout is not None
        port = int(proxy.stdout.readline().split()[1])
        accounts = Accounts()
        await accounts.__aenter__()
        phones = [
            await accounts.add(Account(user, "x", "127.0.0.1", port=port))
            for user in ("2001", "2002", "2003", "2004")
        ]
        for caller, callee in ((0, 1), (2, 3)):
            call = accounts.start_call(phones[caller].account, phones[callee].account.user)
            while not phones[callee].calls:
                await asyncio.sleep(0.01)
            phones[callee].calls[0].answer()
            await call.connected()
        os.kill(proxy.pid, signal.SIGSTOP)  # the server stops answering
        began = time.monotonic()
        await asyncio.wait_for(accounts.stop(), 30)
        took = time.monotonic() - began
        assert took < 9, took
        assert accounts.list == [] and accounts._unstopped == []
    finally:
        os.kill(proxy.pid, signal.SIGCONT)
        proxy.terminate()
        try:
            proxy.wait(timeout=5)
        except subprocess.TimeoutExpired:
            proxy.kill()
            proxy.wait()
