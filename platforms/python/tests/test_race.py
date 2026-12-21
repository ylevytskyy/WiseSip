"""A routing command for a call that has ended, while the SDK has not been told, on the real library.

Call 1 of phone A ends in the Core and A's next call (call 2) becomes active, but the SDK is held
back from hearing about either (the gate keeps A's events, as a loop that lags behind would). The
SDK still thinks call 1 is A's current call, so its own checks pass; only the Core knows. Each of
the four commands is given for call 1:

* with the per-call functions (what Accounts uses) the Core answers no_such_call and call 2's mode,
  SIP hold and the other phone's mode come out as in a run where the command was never given;
* the control runs the same with the functions that name only the phone (the mutation: Accounts
  as it was before M13.15): there the command acts on call 2, which shows the test would see it.

The microphone and the camera are not observed here (the Bridge's mode is what routes them).
"""

from __future__ import annotations

import asyncio
import subprocess
import time
from collections.abc import Callable
from pathlib import Path
from typing import Any

import pytest

from wisesip import Phone, PhoneError, PhoneErrorCode, _abi, _core
from wisesip._core import BridgeCore
from wisesip.accounts import Account, Accounts, Mode

ROOT = Path(__file__).resolve().parents[3]
COMMANDS = ("focus", "split", "hold", "merge")


class Gate:
    """Keeps back the events of one Core until `release` (the Core's own order is kept)."""

    def __init__(self, core: Any) -> None:
        self._real, self.held, self.closed = core._post, [], False
        core._post = self.post

    def post(self, event: Any) -> bool:
        if self.closed:
            self.held.append(event)
            return True
        return bool(self._real(event))

    def release(self) -> None:
        self.closed = False
        for event in self.held:
            self._real(event)
        self.held = []


def legacy(monkeypatch: pytest.MonkeyPatch) -> None:
    """The functions that name only the phone, in place of the per-call ones."""

    def focus(self: BridgeCore, phone: int, call: int) -> None:
        _core._check(self._call("ws_bridge_focus", phone))

    def split(self: BridgeCore, phone: int, call: int) -> None:
        _core._check(self._call("ws_bridge_split", phone))

    def hold(self: BridgeCore, phone: int, call: int) -> None:
        _core._check(self._call("ws_bridge_hold", phone))

    def merge(self: BridgeCore, phones: list[int], calls: list[int]) -> None:
        array = (_abi.WsPhonePtr * len(phones))(*phones)
        _core._check(self._call("ws_bridge_merge", array, len(phones)))

    monkeypatch.setattr(BridgeCore, "focus_call", focus)
    monkeypatch.setattr(BridgeCore, "split_call", split)
    monkeypatch.setattr(BridgeCore, "hold_call", hold)
    monkeypatch.setattr(BridgeCore, "merge_calls", merge)


async def until(check: Callable[[], bool], seconds: float = 10) -> None:
    end = time.monotonic() + seconds
    while not check():
        if time.monotonic() > end:
            raise TimeoutError
        await asyncio.sleep(0.01)


async def race(port: int, command: str, give: bool) -> tuple[str, tuple[object, ...]]:
    """Run the scene that `command` can change; give `command` for call 1 when `give`. Returns the answer and what
    call 2, its far end and phone D's call look like afterwards."""

    def account(user: str) -> Account:
        return Account(user, "x", "127.0.0.1", port=port)

    def far(user: str) -> Phone:
        return Phone(user, "x", "127.0.0.1", port=port)

    async with (
        Accounts() as accounts,
        far("2003") as b,
        far("2004") as c,
        far("2005") as e,
    ):
        a = await accounts.add(account("2001"))
        d = await accounts.add(account("2002"))
        call1 = accounts.start_call(a.account, "2003")
        await until(lambda: bool(b.calls))
        b.calls[0].answer()
        await call1.connected()
        dcall = accounts.start_call(d.account, "2005")
        await until(lambda: bool(e.calls))
        e.calls[0].answer()
        await dcall.connected()
        await until(lambda: call1.mode is not Mode.IDLE and dcall.mode is not Mode.IDLE)
        gate = Gate(a._core)
        gate.closed = True
        b.calls[0].hang_up()  # call 1 ends in the Core; the SDK is not told
        await asyncio.sleep(0.3)
        call2 = accounts.start_call(a.account, "2004")  # A's next call
        await until(lambda: bool(c.calls))
        c.calls[0].answer()
        await asyncio.sleep(0.4)  # active in the Core, still "calling" in the SDK
        assert call1.state.value == "active" and call2.state.value == "calling"
        bridge = accounts._bridge
        assert bridge is not None
        ha, hd = a.handle, d.handle  # the scene each command can change (native)
        assert ha is not None and hd is not None
        if command == "focus":
            bridge.focus_call(hd, dcall.id)  # D has the microphone, A's leg is held
        if command == "split":
            bridge.merge_calls([ha, hd], [call2.id, dcall.id])  # A and D are merged
        await asyncio.sleep(0.3)
        answer = "none"
        if give:
            try:
                if command == "merge":
                    accounts.merge([call1, dcall])
                else:
                    getattr(accounts, command)(call1)
                answer = "ok"
            except PhoneError as error:
                answer = error.code.value
        await asyncio.sleep(0.4)
        gate.release()
        await until(lambda: call2.state.value == "active")
        await asyncio.sleep(0.6)
        far_call = c.calls[0]
        return answer, (
            call2.mode.value,
            call2.held,
            far_call.remote_held,
            dcall.mode.value,
            dcall.held,
        )


@pytest.fixture(scope="module")
def proxy_port() -> Any:
    proxy = subprocess.Popen(
        [str(ROOT / "target" / "release" / "wisesip-testproxy"), "--port", "0"],
        stdout=subprocess.PIPE,
        text=True,
        cwd=ROOT,
    )
    assert proxy.stdout is not None
    try:
        yield int(proxy.stdout.readline().split()[1])
    finally:
        proxy.terminate()
        proxy.wait(timeout=5)


@pytest.mark.parametrize("command", COMMANDS)
async def test_a_command_for_a_call_that_has_ended_changes_nothing_on_the_real_library(
    proxy_port: int, command: str
) -> None:
    baseline_answer, baseline = await asyncio.wait_for(race(proxy_port, command, False), 60)
    assert baseline_answer == "none"
    answer, outcome = await asyncio.wait_for(race(proxy_port, command, True), 60)
    assert answer == PhoneErrorCode.NO_SUCH_CALL.value
    assert outcome == baseline  # call 2's mode, SIP hold, the far end's view, D's call: unchanged


@pytest.mark.parametrize("command", COMMANDS)
async def test_the_functions_that_name_only_the_phone_would_act_on_call_two(
    proxy_port: int, command: str, monkeypatch: pytest.MonkeyPatch
) -> None:
    """The control (the mutation): this is what the race test sees when Accounts is as it was."""
    _, baseline = await asyncio.wait_for(race(proxy_port, command, False), 60)
    legacy(monkeypatch)
    answer, outcome = await asyncio.wait_for(race(proxy_port, command, True), 60)
    assert answer == "ok"
    assert outcome != baseline
