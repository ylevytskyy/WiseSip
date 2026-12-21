"""A slow or blocked mode handler on the real library: nothing waits for it in a cycle.

The header: the on_event of a call's end waits for an on_mode of its phone that is running; a phone
stop waits for its callbacks. This package's callbacks only copy and post to the loop, so there is
no cycle; the test holds up a mode handler (on the Bridge's thread, and on the loop) and checks that
a hang-up, a remote hang-up, a phone stop, `remove` and `Accounts.stop` all finish, and that R13
still holds: when a call's mode was not idle at its end, an idle mode event comes before its ended
event.
"""

from __future__ import annotations

import asyncio
import time
from collections.abc import Awaitable, Callable
from typing import Any

import pytest
from conftest import Server

from wisesip import Phone, _abi
from wisesip._core import BridgeCore
from wisesip.accounts import Account, AccountEvent, Accounts, Mode

SLOW = 0.3


async def until(check: Callable[[], bool], seconds: float = 10) -> None:
    end = time.monotonic() + seconds
    while not check():
        if time.monotonic() > end:
            raise TimeoutError
        await asyncio.sleep(0.01)


def hold_up_modes(where: str, monkeypatch: pytest.MonkeyPatch) -> None:
    if where == "on the Bridge's thread":
        real = BridgeCore._mode_callback

        def slow_callback(self: BridgeCore, context: Any, phone: Any, mode: int) -> None:
            time.sleep(SLOW)  # the on_mode itself is slow
            real(self, context, phone, mode)

        monkeypatch.setattr(BridgeCore, "_mode_callback", slow_callback)
    else:
        real_handler = Accounts._on_mode

        def slow_handler(self: Accounts, handle: int, raw: int) -> None:
            time.sleep(SLOW)  # the loop is blocked by the app's own mode handling
            real_handler(self, handle, raw)

        monkeypatch.setattr(Accounts, "_on_mode", slow_handler)


ACTIONS = ("hang up", "remote hang up", "phone stop", "remove", "Accounts.stop")


@pytest.mark.parametrize("where", ["on the Bridge's thread", "on the loop"])
@pytest.mark.parametrize("action", ACTIONS)
async def test_a_slow_mode_handler_does_not_hold_up_a_hang_up_a_stop_or_a_removal(
    server: Server, monkeypatch: pytest.MonkeyPatch, action: str, where: str
) -> None:
    (user_a, pw_a), (user_b, pw_b) = server.users[0], server.users[1]
    hold_up_modes(where, monkeypatch)
    account = Account(user_a, pw_a, server.host, port=server.port)
    accounts = Accounts()
    await accounts.__aenter__()
    seen: list[AccountEvent] = []

    async def collect() -> None:
        async for event in accounts.events():
            seen.append(event)

    reader = asyncio.ensure_future(collect())
    async with Phone(user_b, pw_b, server.host, port=server.port) as far:
        phone = await accounts.add(account)
        call = accounts.start_call(account, user_b)
        await until(lambda: bool(far.calls))
        far.calls[0].answer()
        await call.connected()  # the mode handler is now busy for a while
        await asyncio.sleep(0.6)  # (a hang-up straight after the answer is M13.10, not this test)
        steps: dict[str, Callable[[], Awaitable[Any]]] = {
            "hang up": lambda: _hang_up(call),
            "remote hang up": lambda: _remote_hang_up(far, call),
            "phone stop": phone.stop,
            "remove": lambda: accounts.remove(account),
            "Accounts.stop": accounts.stop,
        }
        began = time.monotonic()
        await asyncio.wait_for(steps[action](), 20)
        assert (
            time.monotonic() - began < 5
        )  # a cycle would show as the wait of a callback's own timeout
    await asyncio.wait_for(accounts.stop(), 20)
    await asyncio.wait_for(reader, 5)
    mine = [e for e in seen if e.call is call]
    modes = [e for e in mine if e.kind == "mode"]
    if any(e.mode is not Mode.IDLE for e in modes):  # R13: idle, then ended
        ended = max(i for i, e in enumerate(mine) if e.kind != "mode")  # the ended event is last
        idles = [i for i, e in enumerate(mine) if e.kind == "mode" and e.mode is Mode.IDLE]
        assert idles and idles[-1] < ended and mine[-1].kind == "call"
    assert call.mode is Mode.IDLE and _abi is not None


async def _hang_up(call: Any) -> None:
    call.hang_up()
    await call.ended()


async def _remote_hang_up(far: Phone, call: Any) -> None:
    far.calls[0].hang_up()
    await call.ended()
