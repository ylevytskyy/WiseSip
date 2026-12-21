"""The interpreter exits with Phones, a Bridge or both still running: no crash, no hang.

Each case is a child process, run EXITS times. The Core's and the Bridge's threads call back into
Python; the exit has to stop the phones, then the Bridges, before the interpreter goes away.

A normal run does 10 exits per case (about 80 seconds for all five). WISESIP_STRESS=1 does 50 per
case (about 7 minutes), which is the gate the exit fix was shown against. Without the fix the
short run fails for "with a call" (26 of 50 exits crashed, so 10 clean ones in a row is about
1 in 1,500) and nearly always for "a closed loop" (14 of 50), but only about 80 to 85 percent of
the time for "dropped Accounts", "an exception" (9 and 8 of 50) and under 20 percent for
"bridge only" (1 of 50): those three are only shown red by the full run.
"""

from __future__ import annotations

import os
import subprocess
import sys
import time

import pytest
from conftest import Server

EXITS = 50 if os.environ.get("WISESIP_STRESS") == "1" else 10

CHILD = """
import asyncio, gc, sys
from wisesip.accounts import Account, Accounts

port, kind = int(sys.argv[1]), sys.argv[2]
keep = []


def acct(user):
    return Account(user, "x", "127.0.0.1", port=port)


async def main():
    accounts = Accounts(media="synthetic", tone_hz=1000)
    await accounts.__aenter__()
    keep.append(accounts)
    if kind != "bridge":
        a = await accounts.add(acct("2001"))
        b = await accounts.add(acct("2002"))
        call = accounts.start_call(a.account, "2002")
        while not b.calls:
            await asyncio.sleep(0.01)
        b.calls[0].answer()
        await call.connected()
    await asyncio.sleep(0.2)
    if kind == "drop":
        keep.clear()
        gc.collect()
        await asyncio.sleep(0.2)
    if kind == "exception":
        raise RuntimeError("the app failed")


if kind == "closed":
    loop = asyncio.new_event_loop()
    loop.run_until_complete(main())
    loop.close()
else:
    asyncio.run(main())
print("end", flush=True)
"""

CASES = {
    "bridge only": ("bridge", 0),
    "with a call": ("call", 0),
    "dropped Accounts": ("drop", 0),
    "an exception": ("exception", 1),
    "a closed loop": ("closed", 0),
}


@pytest.mark.parametrize("case", CASES)
def test_the_interpreter_exits_cleanly_with_a_bridge_or_phones_running(
    server: Server, case: str
) -> None:
    kind, code = CASES[case]
    bad: list[str] = []
    for run in range(EXITS):
        began = time.monotonic()
        try:
            done = subprocess.run(
                [sys.executable, "-c", CHILD, str(server.port), kind],
                check=False,
                capture_output=True,
                text=True,
                timeout=30,
            )
        except subprocess.TimeoutExpired:
            bad.append(f"run {run}: hang")
            continue
        took = time.monotonic() - began
        if done.returncode != code or took > 15:
            bad.append(f"run {run}: exit {done.returncode} in {took:.1f}s {done.stderr[-200:]!r}")
    assert not bad, f"{len(bad)} of {EXITS} exits: {bad[:3]}"
