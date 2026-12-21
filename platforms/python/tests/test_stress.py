"""`add` racing `stop` on the real library: a phone is never started on a Bridge that has been (or
is being) freed, and `stop` waits for the adds in flight and the phones they reject.

A normal run does 300 rounds (a few seconds). WISESIP_STRESS=1 does 5000 (about 35 seconds).
WISESIP_STRESS_ROUNDS overrides the count; WISESIP_STRESS_LOG, when set, is a file that gets one
line per 500 rounds and the outcome counts.

This test cannot fail when the fix is removed: Accounts is single-loop, so on one loop `add`'s
start is synchronous and can never interleave with `stop`, with or without the protection. It
guards against crashes and hangs of the paths around it. The protection itself is shown red in
test_accounts.py (an entry holds the Bridge against its stop; `_open_core` refuses once `stop`
has begun).
"""

from __future__ import annotations

import asyncio
import collections
import os
import random

from conftest import Server

from wisesip import PhoneError, RegistrationError
from wisesip.accounts import Account, Accounts

ROUNDS = int(
    os.environ.get(
        "WISESIP_STRESS_ROUNDS", "5000" if os.environ.get("WISESIP_STRESS") == "1" else "300"
    )
)
DELAYS = (0.0, 0.0, 0.0005, 0.001, 0.002, 0.004)


def _note(line: str) -> None:
    path = os.environ.get("WISESIP_STRESS_LOG")
    if path:
        with open(path, "a") as log:
            log.write(line + "\n")


async def test_add_racing_stop_or_a_cancel_never_starts_a_phone_on_a_freed_bridge(
    server: Server,
) -> None:
    rng = random.Random(1337)
    outcomes: collections.Counter[str] = collections.Counter()
    account = Account("2001", "x", "127.0.0.1", port=server.port)
    for round_ in range(ROUNDS):
        accounts = Accounts()
        await accounts.__aenter__()
        adding = asyncio.ensure_future(accounts.add(account))
        await asyncio.sleep(rng.choice(DELAYS))
        if round_ % 3 == 0:
            adding.cancel()  # the task of add is cancelled while it starts or registers
        await asyncio.wait_for(accounts.stop(), 20)
        (result,) = await asyncio.gather(adding, return_exceptions=True)
        outcomes[type(result).__name__] += 1
        assert isinstance(result, (asyncio.CancelledError, PhoneError, RegistrationError)) or (
            not isinstance(result, BaseException)
        ), result
        assert accounts.list == [] and accounts.phones == []
        assert accounts._bridge is None and not accounts._unstopped  # nothing is left running
        if round_ % 500 == 499:
            _note(f"round {round_ + 1}: {dict(outcomes)}")
    _note(f"{ROUNDS} rounds done: {dict(outcomes)}")
