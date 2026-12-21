"""Accounts: several phones on one Bridge, over a fake Core and a fake Bridge."""

from __future__ import annotations

import asyncio
import contextlib
import ctypes
import gc
import itertools
import sys
import threading
import time
import wave
import weakref
from collections.abc import AsyncIterator, Callable
from typing import Any

import numpy as np
import pytest
from conformance.runner import Do, _Bridge, _bridge_command, _Slot, _World
from conftest import Server
from fake_core import REGISTERED, FakeBridge, FakeCore, FakeFactory

from wisesip import PhoneError, PhoneErrorCode, _abi, _core
from wisesip._core import BridgeCore, Change, CoreConfig, CoreEvent, EventKind
from wisesip.accounts import Account, AccountEvent, Accounts, Mode
from wisesip.call import Call
from wisesip.phone import Phone
from wisesip.types import CallState, Direction, Registration, RegistrationState

A = Account("1111", "pw", "pbx.test")
B = Account("1112", "pw", "pbx.test")
WS_LEG = {Mode.IDLE: 0, Mode.HELD: 1, Mode.PRIVATE: 2, Mode.MERGED: 3}


def make() -> tuple[Accounts, FakeBridge, FakeFactory, list[str]]:
    log: list[str] = []
    bridge, factory = FakeBridge(log), FakeFactory(log)
    accounts = Accounts(_bridge_factory=bridge.factory, _core_factory=factory)
    return accounts, bridge, factory, log


async def take(events: AsyncIterator[AccountEvent], kind: str) -> AccountEvent:
    async def find() -> AccountEvent:
        async for event in events:
            if event.kind == kind:
                return event
        raise AssertionError(f"no {kind} event")

    return await asyncio.wait_for(find(), 2)


async def two_phones(accounts: Accounts, factory: FakeFactory):
    await accounts.add(A)
    await accounts.add(B)
    return factory.cores[0], factory.cores[1]


async def test_events_carry_their_account_and_calls_with_the_same_id_stay_distinct() -> None:
    accounts, bridge, factory, _ = make()
    async with accounts:
        core_a, core_b = await two_phones(accounts, factory)
        assert core_a.config.bridge == bridge.handle == core_b.config.bridge
        assert bridge.started == (8000, 0)
        events = accounts.events()
        core_a.post_call(Change.CREATED, 1, CallState.RINGING, remote="sip:x@a")
        core_b.post_call(Change.CREATED, 1, CallState.RINGING, remote="sip:y@b")
        first = await take(events, "incoming")
        second = await take(events, "incoming")
        assert (first.account, second.account) == (A, B)
        assert first.call is not None and second.call is not None
        assert first.call is not second.call
        assert first.call.id == second.call.id == 1
        assert (first.call.account, second.call.account) == (A, B)
        assert first.call.remote != second.call.remote
        core_b.post_call(Change.ANSWERED, 1, CallState.ACTIVE, answered=True)
        changed = await take(events, "call")
        assert changed.account == B and changed.call is second.call
        core_a.post(CoreEvent(EventKind.REGISTRATION, Registration(RegistrationState.LOST)))
        lost = await take(events, "registration")
        assert lost.account == A and lost.registration is not None


async def test_registration_events_are_tagged_with_their_account() -> None:
    accounts, _, factory, _ = make()
    async with accounts:
        events = accounts.events()
        await accounts.add(A)
        event = await take(events, "registration")
        assert event.account == A and event.registration is not None
        assert event.registration.state.value == "registered"
        assert factory.cores[0].config.user == "1111"


async def calls_in_two_phones(accounts: Accounts, factory: FakeFactory):
    core_a, core_b = await two_phones(accounts, factory)
    events = accounts.events()
    core_a.post_call(Change.CREATED, 1, CallState.ACTIVE, answered=True)
    core_b.post_call(Change.CREATED, 1, CallState.ACTIVE, answered=True)
    one = (await take(events, "incoming")).call
    two = (await take(events, "incoming")).call
    assert one is not None and two is not None
    return core_a, core_b, one, two, events


async def test_modes_from_the_bridge_update_calls_and_give_mode_events() -> None:
    accounts, bridge, factory, _ = make()
    async with accounts:
        core_a, core_b, one, two, events = await calls_in_two_phones(accounts, factory)
        assert one.mode is Mode.IDLE
        assert core_a.handle is not None and core_b.handle is not None
        bridge.post_mode(core_a.handle, WS_LEG[Mode.PRIVATE])
        bridge.post_mode(core_b.handle, WS_LEG[Mode.HELD])
        first = await take(events, "mode")
        second = await take(events, "mode")
        assert (first.account, first.call, first.mode) == (A, one, Mode.PRIVATE)
        assert (second.account, second.call, second.mode) == (B, two, Mode.HELD)
        assert (one.mode, two.mode) == (Mode.PRIVATE, Mode.HELD)
        assert Mode.MERGED == "merged"


async def test_merge_split_focus_hold_reach_the_bridge_with_phone_handles() -> None:
    accounts, bridge, factory, _ = make()
    async with accounts:
        core_a, core_b, one, two, _ = await calls_in_two_phones(accounts, factory)
        accounts.merge([one, two])
        accounts.split(one)
        accounts.focus(two)
        accounts.hold(two)
        assert bridge.commands == [
            ("merge", [core_a.handle, core_b.handle]),
            ("split", core_a.handle),
            ("focus", core_b.handle),
            ("hold", core_b.handle),
        ]
        assert bridge.named == [  # each names the call the app named (the Core checks it)
            ("merge", [core_a.handle, core_b.handle], [one.id, two.id]),
            ("split", core_a.handle, one.id),
            ("focus", core_b.handle, two.id),
            ("hold", core_b.handle, two.id),
        ]


@pytest.mark.parametrize(
    "code", [PhoneErrorCode.MERGED, PhoneErrorCode.NOT_MERGED, PhoneErrorCode.WRONG_STATE]
)
async def test_a_refusal_of_the_bridge_is_raised_unchanged(code: PhoneErrorCode) -> None:
    accounts, bridge, factory, _ = make()
    async with accounts:
        _, _, one, two, _ = await calls_in_two_phones(accounts, factory)
        bridge.refuse = code
        for command in (
            lambda: accounts.merge([one, two]),
            lambda: accounts.split(one),
            lambda: accounts.focus(one),
        ):
            with pytest.raises(PhoneError) as raised:
                command()
            assert raised.value.code is code


@pytest.mark.parametrize(
    "code", [PhoneErrorCode.MERGED, PhoneErrorCode.WRONG_STATE, PhoneErrorCode.NO_SUCH_CALL]
)
async def test_hold_names_its_call_and_the_cores_refusal_is_raised_unchanged(
    code: PhoneErrorCode,
) -> None:
    accounts, bridge, factory, _ = make()
    async with accounts:
        core_a, _, one, _, _ = await calls_in_two_phones(accounts, factory)
        bridge.refuse = code
        refused(code, lambda: accounts.hold(one))
        assert bridge.named == [("hold", core_a.handle, one.id)]  # ws_bridge_hold_call
        bridge.refuse = None
        accounts.hold(one)  # a retry of a hold that failed is just the command again
        assert bridge.named[-1] == ("hold", core_a.handle, one.id)


async def test_start_call_from_an_unknown_account_and_a_duplicate_are_invalid() -> None:
    accounts, _, factory, _ = make()
    async with accounts:
        with pytest.raises(PhoneError) as raised:
            accounts.start_call(A, "1112")
        assert raised.value.code is PhoneErrorCode.INVALID_ARGUMENT
        await accounts.add(A)
        with pytest.raises(PhoneError) as raised:
            await accounts.add(Account("1111", "other", "pbx.test"))
        assert raised.value.code is PhoneErrorCode.INVALID_ARGUMENT
        assert len(factory.cores) == 1
        call = accounts.start_call(A, "1112")
        assert call.account == A and call.direction is Direction.OUTGOING
        assert factory.cores[0].commands == [("dial", "1112", False)]
        await accounts.remove(A)
        with pytest.raises(PhoneError) as raised:
            accounts.focus(call)  # its phone is gone: no such call (R9), not invalid_argument
        assert raised.value.code is PhoneErrorCode.NO_SUCH_CALL


async def test_remove_stops_that_phone_only_and_stop_stops_phones_before_the_bridge() -> None:
    accounts, bridge, factory, log = make()
    async with accounts:
        _, core_b = await two_phones(accounts, factory)
        assert accounts.list == [A, B] and len(accounts.phones) == 2
        await accounts.remove(A)
        assert log == ["core 1111 stop"]
        assert accounts.list == [B] and accounts.phones[0].account == B
        assert core_b.handle is not None and bridge.handle is not None
    assert log == ["core 1111 stop", "core 1112 stop", "bridge stop"]


# --- review fixes R1 to R6


class StopRefusingBridge(FakeBridge):
    """A Bridge whose stop is refused `refusals` times (as WRONG_STATE)."""

    def __init__(self, log: list[str], refusals: int = 1) -> None:
        super().__init__(log)
        self.refusals = refusals

    async def stop(self) -> None:
        if self.refusals:
            self.refusals -= 1
            self._log.append("bridge refused")
            raise PhoneError(PhoneErrorCode.WRONG_STATE)
        await super().stop()


class FailingStopFactory(FakeFactory):
    """The core of `failing` raises on stop (after recording it)."""

    def __init__(self, log: list[str], failing: str) -> None:
        super().__init__(log)
        self.failing = failing

    def __call__(self, config, loop, handler):  # type: ignore[no-untyped-def]
        core = super().__call__(config, loop, handler)
        if config.user == self.failing:
            real = core.stop

            async def stop() -> None:
                await real()
                raise PhoneError(PhoneErrorCode.INVALID_ARGUMENT)

            core.stop = stop  # type: ignore[method-assign]
        return core


async def test_r1_after_stop_has_begun_every_command_fails_with_stopped() -> None:
    accounts, bridge, factory, log = make()
    await accounts.__aenter__()
    await two_phones(accounts, factory)
    core_a = factory.cores[0]
    core_a.post_call(Change.CREATED, 1, CallState.ACTIVE, answered=True)
    await asyncio.sleep(0)
    call = accounts.phones[0].calls[0]
    stopping = asyncio.ensure_future(accounts.stop())  # begun, not finished
    await asyncio.sleep(0)
    again = asyncio.ensure_future(accounts.stop())  # a second stop waits for the first
    commands: list[Callable[[], object]] = [
        lambda: accounts.merge([call]),
        lambda: accounts.split(call),
        lambda: accounts.focus(call),
        lambda: accounts.hold(call),
        lambda: accounts.start_call(A, "1112"),
        lambda: accounts.push_audio(np.zeros(160, dtype=np.int16), 8000),
    ]
    for command in commands:
        with pytest.raises(PhoneError) as raised:
            command()
        assert raised.value.code is PhoneErrorCode.STOPPED
    for coroutine in (accounts.add(Account("1113", "pw", "pbx.test")), accounts.dial(A, "1112")):
        with pytest.raises(PhoneError) as raised:
            await coroutine
        assert raised.value.code is PhoneErrorCode.STOPPED
    await asyncio.gather(stopping, again)
    assert len(factory.cores) == 2 and bridge.commands == []
    assert log.count("bridge stop") == 1


async def test_r2_one_phone_failing_to_stop_still_stops_the_others_and_the_bridge() -> None:
    log: list[str] = []
    bridge, factory = FakeBridge(log), FailingStopFactory(log, "1111")
    accounts = Accounts(_bridge_factory=bridge.factory, _core_factory=factory)
    await accounts.__aenter__()
    await accounts.add(A)
    await accounts.add(B)
    with pytest.raises(PhoneError) as raised:
        await accounts.stop()
    assert raised.value.code is PhoneErrorCode.INVALID_ARGUMENT  # the first failure
    assert log == ["core 1111 stop", "core 1112 stop", "bridge stop"]


async def test_r2_a_refused_bridge_stop_is_raised_and_the_bridge_stays_referenced() -> None:
    log: list[str] = []
    bridge = StopRefusingBridge(log)
    accounts = Accounts(_bridge_factory=bridge.factory, _core_factory=FakeFactory(log))
    await accounts.__aenter__()
    await accounts.add(A)
    ref = weakref.ref(bridge)
    with pytest.raises(PhoneError) as raised:
        await accounts.stop()
    assert raised.value.code is PhoneErrorCode.WRONG_STATE
    bridge.on_audio = bridge.on_mode = None  # the test's own references go
    del bridge
    gc.collect()
    assert ref() is not None  # Accounts still holds what the Bridge may call back into
    await accounts.stop()  # a later stop succeeds
    assert log == ["core 1111 stop", "bridge refused", "bridge stop"]


async def test_r2_a_refused_real_bridge_stop_keeps_its_callbacks_in_the_registry(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    bridge = BridgeCore.start(8000, 0, asyncio.get_running_loop(), lambda _s: None, lambda *_: None)
    monkeypatch.setattr(bridge, "_stop_blocking", lambda: _abi.WS_ERR_WRONG_STATE)
    with pytest.raises(PhoneError):
        await bridge.stop()
    assert bridge in _core._LIVE_BRIDGES
    monkeypatch.undo()
    await bridge.stop()
    assert bridge not in _core._LIVE_BRIDGES


async def test_r3_the_mode_goes_to_the_active_call_only() -> None:
    accounts, bridge, factory, _ = make()
    async with accounts:
        core, _ = await two_phones(accounts, factory)
        events = accounts.events()
        core.post_call(Change.CREATED, 1, CallState.ACTIVE, answered=True)
        first = (await take(events, "incoming")).call
        bridge.post_mode(core.handle or 0, WS_LEG[Mode.PRIVATE])
        await take(events, "mode")
        core.post_call(Change.CREATED, 2, CallState.RINGING)  # a second call rings
        second = (await take(events, "incoming")).call
        assert first is not None and second is not None
        assert (first.mode, second.mode) == (Mode.PRIVATE, Mode.IDLE)
        # call waiting: the first is held, the second becomes the active one
        core.post_call(Change.HELD, 1, CallState.ACTIVE, held=True, answered=True)
        core.post_call(Change.ANSWERED, 2, CallState.ACTIVE, answered=True)
        await asyncio.sleep(0)
        assert (first.mode, second.mode) == (Mode.IDLE, Mode.PRIVATE)


async def test_r3_a_held_call_that_is_the_only_live_one_keeps_the_held_mode() -> None:
    accounts, bridge, factory, _ = make()
    async with accounts:
        core, _ = await two_phones(accounts, factory)
        events = accounts.events()
        core.post_call(Change.CREATED, 1, CallState.ACTIVE, answered=True)
        call = (await take(events, "incoming")).call
        bridge.post_mode(core.handle or 0, WS_LEG[Mode.HELD])
        await take(events, "mode")
        core.post_call(
            Change.HELD, 1, CallState.ACTIVE, held=True, answered=True
        )  # the Core held it
        await take(events, "call")
        await asyncio.sleep(0)
        assert call is not None and call.mode is Mode.HELD


async def test_r3_a_mode_before_its_call_is_applied_when_a_call_becomes_active() -> None:
    accounts, bridge, factory, _ = make()
    async with accounts:
        core, _ = await two_phones(accounts, factory)
        events = accounts.events()
        bridge.post_mode(core.handle or 0, WS_LEG[Mode.MERGED])  # no call yet
        core.post_call(Change.CREATED, 1, CallState.RINGING)
        call = (await take(events, "incoming")).call
        assert call is not None and call.mode is Mode.IDLE  # ringing: no leg yet
        core.post_call(Change.ANSWERED, 1, CallState.ACTIVE, answered=True)
        event = await take(events, "mode")
        assert (event.call, event.mode, call.mode) == (call, Mode.MERGED, Mode.MERGED)
        # the call ends: its mode is dropped, the next call starts idle
        core.post_call(Change.ENDED, 1, CallState.ENDED)
        core.post_call(Change.CREATED, 2, CallState.ACTIVE, answered=True)
        nxt = (await take(events, "incoming")).call
        assert nxt is not None and nxt.mode is Mode.IDLE


async def test_r3_a_reused_handle_gives_the_next_phone_no_stale_mode() -> None:
    log: list[str] = []
    cores: list[FakeCore] = []

    def reuse(config: CoreConfig, loop, handler):  # type: ignore[no-untyped-def]
        core = FakeCore(config, loop, handler, 101, log)
        cores.append(core)
        return core

    bridge = FakeBridge(log)
    accounts = Accounts(_bridge_factory=bridge.factory, _core_factory=reuse)
    async with accounts:
        events = accounts.events()
        await accounts.add(A)
        cores[0].post_call(Change.CREATED, 1, CallState.ACTIVE, answered=True)
        await take(events, "incoming")
        bridge.post_mode(101, WS_LEG[Mode.PRIVATE])
        await take(events, "mode")
        await accounts.remove(A)
        await accounts.add(B)  # the Core hands out handle 101 again
        cores[1].post_call(Change.CREATED, 1, CallState.RINGING)
        ringing = (await take(events, "incoming")).call
        assert ringing is not None and ringing.mode is Mode.IDLE
        cores[1].post_call(Change.ANSWERED, 1, CallState.ACTIVE, answered=True)
        await asyncio.sleep(0)
        assert ringing.mode is Mode.IDLE  # nothing is left of the old phone's PRIVATE


async def test_r4_remove_waits_for_a_command_that_named_the_phone() -> None:
    accounts, bridge, factory, log = make()
    async with accounts:
        _, _, one, two, _ = await calls_in_two_phones(accounts, factory)
        inside, release = threading.Event(), threading.Event()
        original = bridge.merge

        def slow_merge(phones: list[int]) -> None:
            inside.set()
            release.wait(5)
            original(phones)
            log.append("merge done")

        bridge.merge = slow_merge  # type: ignore[method-assign]
        routing = asyncio.ensure_future(asyncio.to_thread(accounts.merge, [one, two]))
        await asyncio.to_thread(inside.wait, 5)
        threading.Timer(0.3, release.set).start()
        await accounts.remove(B)  # its stop waits until the merge has returned
        assert release.is_set()
        await routing
        assert log.index("merge done") < log.index("core 1112 stop")


async def test_r5_one_incoming_then_one_call_event_per_change_and_none_dropped() -> None:
    accounts, _, factory, _ = make()
    async with accounts:
        core_a, core_b = await two_phones(accounts, factory)
        events = accounts.events()
        core_a.post_call(Change.CREATED, 1, CallState.RINGING)
        core_a.post_call(Change.ANSWERED, 1, CallState.ACTIVE, answered=True)
        core_a.post_call(Change.ENDED, 1, CallState.ENDED)
        kinds = [(await take(events, k)).kind for k in ("incoming", "call", "call")]
        assert kinds == ["incoming", "call", "call"]
        core_a.post_call(Change.CREATED, 2, CallState.ACTIVE, answered=True)
        core_b.post_call(Change.CREATED, 1, CallState.ACTIVE, answered=True)
        await take(events, "incoming")
        await take(events, "incoming")
        for _ in range(500):  # 1000 events from two phones
            core_a.post_call(Change.ANSWERED, 2, CallState.ACTIVE, answered=True)
            core_b.post_call(Change.ANSWERED, 1, CallState.ACTIVE, answered=True)
        seen = [(await take(events, "call")).account for _ in range(1000)]
        assert seen.count(A) == 500 and seen.count(B) == 500


async def test_r6_a_bridge_command_on_a_phone_with_no_call_is_wrong_state() -> None:
    accounts, _, _, _ = make()
    async with accounts:
        slots = [_Slot("a"), _Slot("b")]
        for slot in slots:
            slot.started = True
        world = _World(slots, _Bridge(accounts, (0, 1), 1))
        for action in ("merge", "split", "focus", "bridge_hold"):
            do = Do(action, 0, phones=(0, 1) if action == "merge" else ())
            assert await _bridge_command(do, world, 1) == "wrong_state"


# --- stop waits for a removal in flight


class GatedStopFactory(FakeFactory):
    """The core of `gated` waits on `gate` in stop; with `fail` it then raises."""

    def __init__(self, log: list[str], gated: str, *, fail: bool = False) -> None:
        super().__init__(log)
        self.gated, self.fail = gated, fail
        self.gate = asyncio.Event()

    def __call__(self, config, loop, handler):  # type: ignore[no-untyped-def]
        core = super().__call__(config, loop, handler)
        if config.user == self.gated:
            real = core.stop

            async def stop() -> None:
                await self.gate.wait()
                await real()
                if self.fail:
                    raise PhoneError(PhoneErrorCode.INVALID_ARGUMENT)

            core.stop = stop  # type: ignore[method-assign]
        return core


async def test_stop_waits_for_a_removal_in_flight_before_the_bridge() -> None:
    log: list[str] = []
    bridge, factory = FakeBridge(log), GatedStopFactory(log, "1111")
    accounts = Accounts(_bridge_factory=bridge.factory, _core_factory=factory)
    await accounts.__aenter__()
    await accounts.add(A)
    await accounts.add(B)
    removing = asyncio.ensure_future(accounts.remove(A))
    await asyncio.sleep(0.05)
    stopping = asyncio.ensure_future(accounts.stop())
    await asyncio.sleep(0.05)
    assert not stopping.done() and "bridge stop" not in log
    factory.gate.set()
    await asyncio.wait_for(stopping, 2)
    await removing
    assert sorted(log[:2]) == ["core 1111 stop", "core 1112 stop"] and log[2] == "bridge stop"


async def test_a_failed_removal_is_the_failure_stop_reports_and_the_bridge_still_stops() -> None:
    log: list[str] = []
    bridge, factory = FakeBridge(log), GatedStopFactory(log, "1111", fail=True)
    accounts = Accounts(_bridge_factory=bridge.factory, _core_factory=factory)
    await accounts.__aenter__()
    await accounts.add(A)
    await accounts.add(B)
    removing = asyncio.ensure_future(accounts.remove(A))
    await asyncio.sleep(0.05)
    stopping = asyncio.ensure_future(accounts.stop())
    await asyncio.sleep(0.05)
    factory.gate.set()
    with pytest.raises(PhoneError) as raised:
        await asyncio.wait_for(stopping, 2)
    assert raised.value.code is PhoneErrorCode.INVALID_ARGUMENT
    with pytest.raises(PhoneError):
        await removing
    assert log[-1] == "bridge stop" and "core 1112 stop" in log


# --- M13.7: R9 to R13


def routing(accounts: Accounts) -> dict[str, Callable[[object, object], object]]:
    return {
        "merge": lambda one, two: accounts.merge([one, two]),  # type: ignore[list-item]
        "split": lambda one, two: accounts.split(one),  # type: ignore[arg-type]
        "focus": lambda one, two: accounts.focus(one),  # type: ignore[arg-type]
        "hold": lambda one, two: accounts.hold(one),  # type: ignore[arg-type]
    }


def refused(code: PhoneErrorCode, command: Callable[[], object]) -> None:
    with pytest.raises(PhoneError) as raised:
        command()
    assert raised.value.code is code


@pytest.mark.parametrize("name", ["merge", "split", "focus", "hold"])
async def test_r9_a_command_on_an_ended_call_with_a_new_call_on_its_phone_changes_nothing(
    name: str,
) -> None:
    accounts, bridge, factory, _ = make()
    async with accounts:
        core_a, _, old, other, events = await calls_in_two_phones(accounts, factory)
        core_a.post_call(Change.ENDED, 1, CallState.ENDED)
        core_a.post_call(Change.CREATED, 2, CallState.ACTIVE, answered=True)  # the phone's new call
        new = (await take(events, "incoming")).call
        assert old.state is CallState.ENDED and new is not None and new.id == 2
        refused(PhoneErrorCode.NO_SUCH_CALL, lambda: routing(accounts)[name](old, other))
        assert bridge.commands == []
        assert all(("hold", old.id) not in core.commands for core in factory.cores)
        routing(accounts)[name](new, other)  # the new call is still routable
        holds = sum(core.commands.count(("hold", new.id)) for core in factory.cores)
        assert len(bridge.commands) + holds == 1


@pytest.mark.parametrize("name", ["merge", "split", "focus", "hold"])
async def test_r9_a_call_of_a_removed_and_added_again_phone_is_no_such_call(name: str) -> None:
    accounts, bridge, factory, _ = make()
    async with accounts:
        _, _, old, other, events = await calls_in_two_phones(accounts, factory)
        await accounts.remove(A)
        await accounts.add(A)  # a new phone, a new handle
        factory.cores[2].post_call(Change.CREATED, 1, CallState.ACTIVE, answered=True)  # same id
        await take(events, "incoming")
        refused(PhoneErrorCode.NO_SUCH_CALL, lambda: routing(accounts)[name](old, other))
        assert bridge.commands == []


async def test_r9_a_call_that_is_not_the_phones_current_one_is_no_such_call() -> None:
    accounts, bridge, factory, _ = make()
    async with accounts:
        core_a, _, one, _, events = await calls_in_two_phones(accounts, factory)
        core_a.post_call(Change.CREATED, 2, CallState.RINGING)  # call waiting
        waiting = (await take(events, "incoming")).call
        assert waiting is not None
        refused(PhoneErrorCode.NO_SUCH_CALL, lambda: accounts.focus(waiting))
        assert bridge.commands == []
        accounts.focus(one)
        assert bridge.commands == [("focus", core_a.handle)]


async def test_r9_merge_checks_every_call_before_it_changes_any() -> None:
    accounts, bridge, factory, _ = make()
    async with accounts:
        core_a, core_b, one, two, events = await calls_in_two_phones(accounts, factory)
        await accounts.add(Account("1113", "pw", "pbx.test"))
        core_c = factory.cores[2]
        core_c.post_call(Change.CREATED, 1, CallState.ACTIVE, answered=True)
        three = (await take(events, "incoming")).call
        core_b.post_call(Change.ENDED, 1, CallState.ENDED)
        await asyncio.sleep(0)
        assert three is not None and two.state is CallState.ENDED
        refused(PhoneErrorCode.NO_SUCH_CALL, lambda: accounts.merge([one, two, three]))
        refused(PhoneErrorCode.NO_SUCH_CALL, lambda: accounts.merge([two, one, three]))
        assert bridge.commands == []
        accounts.merge([one, three])
        assert bridge.commands == [("merge", [core_a.handle, core_c.handle])]


async def test_r10_an_account_is_its_user_and_domain_only() -> None:
    accounts, _, factory, log = make()
    async with accounts:
        await accounts.add(A)
        await accounts.add(B)
        same = Account("1111", "another password", "pbx.test", port=5070, transport="tcp")
        call = accounts.start_call(same, "1112")  # dial names the phone by user and domain
        assert call.account == A and factory.cores[0].commands == [("dial", "1112", False)]
        await accounts.remove(same)
        assert log == ["core 1111 stop"] and accounts.list == [B]
        elsewhere = Account("1112", "pw", "other.test")  # another domain is another account
        await accounts.remove(elsewhere)
        assert accounts.list == [B] and log == ["core 1111 stop"]


async def drain(accounts: Accounts, events: AsyncIterator[AccountEvent]) -> list[AccountEvent]:
    async def collect() -> list[AccountEvent]:
        return [event async for event in events]

    task = asyncio.ensure_future(collect())
    await accounts.stop()
    return await asyncio.wait_for(task, 2)


async def test_r11_after_a_good_stop_list_and_phones_are_empty_and_the_stream_has_ended() -> None:
    accounts, _, factory, _ = make()
    await accounts.__aenter__()
    core_a, _ = await two_phones(accounts, factory)
    events = accounts.events()
    core_a.post_call(Change.CREATED, 1, CallState.RINGING)
    seen = await drain(accounts, events)
    assert [e.kind for e in seen if e.call is not None][:1] == ["incoming"]  # decided: delivered
    assert accounts.list == [] and accounts.phones == []


async def test_r11_a_refused_bridge_stop_can_be_tried_again_and_the_stream_stays_open() -> None:
    log: list[str] = []
    bridge, factory = StopRefusingBridge(log), FakeFactory(log)
    accounts = Accounts(_bridge_factory=bridge.factory, _core_factory=factory)
    await accounts.__aenter__()
    await accounts.add(A)
    events = accounts.events()
    with pytest.raises(PhoneError):
        await accounts.stop()
    factory.cores[0].post_call(Change.CREATED, 1, CallState.RINGING)  # after the refusal
    assert (await take(events, "incoming")).account == A  # the stream is still open
    seen = await drain(accounts, events)  # the second stop succeeds
    assert accounts.list == [] and accounts.phones == []
    assert [e.kind for e in seen if e.kind == "mode"] == []
    assert log == ["core 1111 stop", "bridge refused", "bridge stop"]
    with pytest.raises(StopAsyncIteration):
        await accounts.events().__anext__()  # and it has ended


async def test_r12_a_phone_the_app_stopped_itself_refuses_routing_with_stopped() -> None:
    accounts, bridge, factory, _ = make()
    async with accounts:
        _, _, one, two, _ = await calls_in_two_phones(accounts, factory)
        await accounts.phones[0].stop()  # the app, not Accounts
        assert one.state is CallState.ACTIVE  # the call is still there to be named
        for name in ("merge", "split", "focus", "hold"):
            refused(PhoneErrorCode.STOPPED, lambda name=name: routing(accounts)[name](one, two))
        assert bridge.commands == []


async def test_r12_the_phone_is_not_freed_while_a_native_call_names_it() -> None:
    accounts, bridge, factory, _ = make()
    async with accounts:
        core_a, _, one, _, _ = await calls_in_two_phones(accounts, factory)
        inside, release = threading.Event(), threading.Event()
        alive_at_the_end: list[bool] = []

        def slow_focus(phone: int) -> None:
            inside.set()
            release.wait(5)
            alive_at_the_end.append(not core_a.freed)  # the native call ends on this phone
            bridge.commands.append(("focus", phone))

        bridge.focus = slow_focus  # type: ignore[method-assign]
        routing_task = asyncio.ensure_future(asyncio.to_thread(accounts.focus, one))
        await asyncio.to_thread(inside.wait, 5)
        stopping = asyncio.ensure_future(accounts.phones[0].stop())  # the app stops it meanwhile
        await asyncio.sleep(0.2)
        assert core_a.handle is None and not core_a.freed  # nor freed while the command names it
        assert not stopping.done()
        release.set()
        await routing_task
        await stopping
        assert alive_at_the_end == [True] and core_a.freed
        refused(PhoneErrorCode.STOPPED, lambda: accounts.focus(one))  # and no second native call
        assert len(bridge.commands) == 1


async def test_r12_a_real_cores_entry_holds_the_handle_against_stop(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    core = _core.Core(asyncio.get_running_loop(), lambda _event: None)
    entry = _core.new_entry()
    refused(PhoneErrorCode.STOPPED, lambda: core.enter(entry))
    core.leave(entry)
    freed: list[int] = []

    class Lib:
        def ws_phone_stop(self, handle: Any) -> int:
            freed.append(handle)
            return _abi.WS_OK

    monkeypatch.setattr(_abi, "lib", Lib())
    core._handle = 77
    assert core.enter(entry) == 77
    assert not core._lock.locked()  # no lock is held meanwhile: other calls enter too
    other = _core.new_entry()
    assert core.enter(other) == 77
    stopper = threading.Thread(target=core._stop_blocking)
    stopper.start()
    stopper.join(0.2)
    late = _core.new_entry()
    refused(PhoneErrorCode.STOPPED, lambda: core.enter(late))  # the stop has begun
    for left in (other, entry):  # it waits for both, not for the one it refused
        assert stopper.is_alive() and freed == []
        left.release()
        core.leave(left)
        late.locked() and late.release()
        core.leave(late)
        stopper.join(0.2)
    assert not stopper.is_alive() and freed == [77] and not core._entries


async def mode_run(first_end: bool) -> list[tuple[str, int | None, str | None]]:
    accounts, bridge, factory, _ = make()
    await accounts.__aenter__()
    core, _ = await two_phones(accounts, factory)
    events = accounts.events()
    core.post_call(Change.CREATED, 1, CallState.ACTIVE, answered=True)
    await take(events, "incoming")
    bridge.post_mode(core.handle or 0, WS_LEG[Mode.PRIVATE])
    await take(events, "mode")
    if first_end:
        core.post_call(Change.ENDED, 1, CallState.ENDED)
        await asyncio.sleep(0)
        bridge.post_mode(core.handle or 0, WS_LEG[Mode.IDLE])  # the Core's idle comes second
    else:
        bridge.post_mode(core.handle or 0, WS_LEG[Mode.IDLE])
        await asyncio.sleep(0)
        core.post_call(Change.ENDED, 1, CallState.ENDED)
    seen = await drain(accounts, events)
    for event in seen:
        assert event.kind != "mode" or event.call is not None  # never a mode with no call
    return [
        (e.kind, e.call.id if e.call else None, e.mode.value if e.mode else None)
        for e in seen
        if e.call is not None
    ]  # fmt: skip


@pytest.mark.parametrize("first_end", [True, False], ids=["end first", "idle first"])
async def test_r13_one_idle_mode_event_comes_before_the_ended_event(first_end: bool) -> None:
    run = await mode_run(first_end)
    assert run == [("mode", 1, "idle"), ("call", 1, None)]  # the call event is its end


@pytest.mark.parametrize("name", ["merge", "split", "focus", "hold"])
async def test_r9_a_call_of_a_removed_phone_is_no_such_call_added_again_or_not(name: str) -> None:
    accounts, bridge, factory, _ = make()
    async with accounts:
        _, _, old, other, _ = await calls_in_two_phones(accounts, factory)
        await accounts.remove(A)
        refused(PhoneErrorCode.NO_SUCH_CALL, lambda: routing(accounts)[name](old, other))
        assert bridge.commands == []


async def test_r9_a_current_call_that_is_not_active_yet_is_passed_on_to_the_core() -> None:
    accounts, bridge, factory, _ = make()
    async with accounts:
        core_a, _ = await two_phones(accounts, factory)
        events = accounts.events()
        core_a.post_call(Change.CREATED, 1, CallState.RINGING)
        ringing = (await take(events, "incoming")).call
        assert ringing is not None
        accounts.focus(ringing)  # the Core answers wrong_state; the SDK does not pre-judge
        assert bridge.commands == [("focus", core_a.handle)]
        # the newest call that has not ended is current when none is active
        core_a.post_call(Change.CREATED, 2, CallState.RINGING)
        newest = (await take(events, "incoming")).call
        assert newest is not None
        refused(PhoneErrorCode.NO_SUCH_CALL, lambda: accounts.hold(ringing))
        accounts.hold(newest)
        assert bridge.commands[-1] == ("hold", core_a.handle)
        assert bridge.named[-1] == ("hold", core_a.handle, newest.id)


async def test_r9_order_stop_begun_then_stopped_app_stop_before_no_such_call() -> None:
    accounts, bridge, factory, _ = make()
    await accounts.__aenter__()
    core_a, _, one, _, events = await calls_in_two_phones(accounts, factory)
    core_a.post_call(Change.CREATED, 2, CallState.RINGING)  # call waiting: not the current call
    waiting = (await take(events, "incoming")).call
    assert waiting is not None
    refused(PhoneErrorCode.NO_SUCH_CALL, lambda: accounts.focus(waiting))
    await accounts.phones[0].stop()  # the app stops a phone that is still listed
    refused(PhoneErrorCode.STOPPED, lambda: accounts.focus(waiting))  # stopped, not no_such_call
    await accounts.remove(A)
    await accounts.stop()
    refused(PhoneErrorCode.STOPPED, lambda: accounts.focus(one))  # R1 first, though A is removed
    assert bridge.commands == []


class _SpyLib:
    """The real library, with `ws_bridge_focus` held open and every stop and focus written down."""

    def __init__(self, real: Any, log: list[str], entered: threading.Event) -> None:
        self._real, self._log, self._entered = real, log, entered
        self.release = threading.Event()
        self.focus_on: list[Any] = []
        self.stopped: set[Any] = set()

    def ws_bridge_focus_call(self, bridge: Any, phone: Any, call: Any) -> int:
        self.focus_on.append(phone)
        self._entered.set()
        self.release.wait(5)
        assert phone not in self.stopped, "a freed phone reached ws_bridge_focus"
        status = self._real.ws_bridge_focus_call(bridge, phone, call)
        self._log.append("focus returned")
        return status

    def ws_phone_stop(self, handle: Any) -> int:
        self._log.append("phone stop")
        self.stopped.add(handle)
        return self._real.ws_phone_stop(handle)

    def __getattr__(self, name: str) -> Any:
        return getattr(self._real, name)


async def test_r12_on_the_real_library_no_freed_phone_reaches_ws_bridge_focus(
    server: Server, monkeypatch: pytest.MonkeyPatch
) -> None:
    (user_a, pw_a), (user_b, pw_b) = server.users[0], server.users[1]
    log: list[str] = []
    entered = threading.Event()
    lib = _SpyLib(_abi.lib, log, entered)
    accounts = Accounts()
    async with accounts:
        phone = await accounts.add(Account(user_a, pw_a, server.host, port=server.port))
        await accounts.add(Account(user_b, pw_b, server.host, port=server.port))
        call = accounts.start_call(phone.account, user_b)
        monkeypatch.setattr(_abi, "lib", lib)
        racing = asyncio.ensure_future(asyncio.to_thread(_try, accounts.focus, call))
        assert await asyncio.to_thread(entered.wait, 5)
        stopping = asyncio.ensure_future(phone.stop())  # the app stops the phone meanwhile
        await asyncio.sleep(0.3)
        assert log == [], "ws_phone_stop ran while ws_bridge_focus was still using the phone"
        lib.release.set()
        await racing
        await asyncio.wait_for(stopping, 10)
        assert log == ["focus returned", "phone stop"]
        refused(PhoneErrorCode.STOPPED, lambda: accounts.focus(call))
        assert len(lib.focus_on) == 1  # no second native call named the freed phone
        monkeypatch.undo()


def _try(command: Callable[..., object], *args: object) -> None:
    try:
        command(*args)
    except PhoneError:
        pass  # the Core may answer wrong_state for a call that is not active yet


async def three_calls(accounts: Accounts, factory: FakeFactory):
    core_a, core_b, a, b, _events = await calls_in_two_phones(accounts, factory)
    return a, b, [core_a.handle, core_b.handle]


async def test_r12_merge_with_the_same_call_twice_leases_its_phone_once() -> None:
    accounts, bridge, factory, _ = make()
    async with accounts:
        a, b, (ha, hb) = await three_calls(accounts, factory)
        for calls, handles in (([a, a], [ha, ha]), ([a, b, a], [ha, hb, ha])):
            await asyncio.wait_for(asyncio.to_thread(accounts.merge, calls), 10)
            assert bridge.commands[-1] == ("merge", handles)  # the Core counts a leg once


async def test_r12_merges_with_the_phones_in_opposite_orders_at_once_do_not_deadlock() -> None:
    accounts, bridge, factory, _ = make()
    async with accounts:
        a, b, _ = await three_calls(accounts, factory)
        pairs = [[a, b], [b, a]] * 50
        await asyncio.wait_for(
            asyncio.gather(*(asyncio.to_thread(accounts.merge, pair) for pair in pairs)), 20
        )
        assert len(bridge.commands) == 100


async def test_r12_a_merge_of_a_phone_that_is_stopping_gives_stopped_at_once_not_a_hang() -> None:
    accounts, bridge, factory, _ = make()
    async with accounts:
        a, b, _ = await three_calls(accounts, factory)
        inside, release = threading.Event(), threading.Event()
        original = bridge.merge

        def slow_merge(phones: list[int]) -> None:
            inside.set()
            release.wait(5)
            original(phones)

        bridge.merge = slow_merge  # type: ignore[method-assign]
        first = asyncio.ensure_future(asyncio.to_thread(accounts.merge, [a, b]))
        await asyncio.to_thread(inside.wait, 5)
        stopping = asyncio.ensure_future(accounts.phones[1].stop())  # the app stops B: it waits
        await asyncio.sleep(0.2)
        second = asyncio.ensure_future(asyncio.to_thread(accounts.merge, [b, a]))
        with pytest.raises(PhoneError) as raised:
            await asyncio.wait_for(second, 1)  # neither for the first merge nor for the stop
        assert raised.value.code is PhoneErrorCode.STOPPED
        assert not first.done() and not stopping.done()
        release.set()
        await asyncio.wait_for(first, 10)
        await asyncio.wait_for(stopping, 10)
        assert len(bridge.commands) == 1


@pytest.mark.parametrize("name", ["merge", "split", "focus", "hold"])
async def test_r9_a_call_of_a_phone_that_never_belonged_is_invalid_argument(name: str) -> None:
    accounts, bridge, factory, _ = make()
    async with accounts:
        _, _, one, two, _ = await calls_in_two_phones(accounts, factory)
        other, other_bridge, other_factory, _ = make()
        async with other:
            await other.add(Account("1119", "pw", "pbx.test"))
            other_factory.cores[0].post_call(Change.CREATED, 1, CallState.ACTIVE, answered=True)
            await asyncio.sleep(0)
            stranger = other.phones[0].calls[0]
            refused(PhoneErrorCode.INVALID_ARGUMENT, lambda: routing(accounts)[name](stranger, two))
            if name == "merge":  # a stranger anywhere in the list
                refused(
                    PhoneErrorCode.INVALID_ARGUMENT, lambda: routing(accounts)[name](one, stranger)
                )
        assert bridge.commands == [] and other_bridge.commands == []
        await accounts.remove(A)  # a removed phone's call stays no_such_call
        refused(PhoneErrorCode.NO_SUCH_CALL, lambda: routing(accounts)[name](one, two))


async def test_r12_on_the_real_library_merge_with_a_call_twice_neither_hangs_nor_misroutes(
    server: Server,
) -> None:
    (user_a, pw_a), (user_b, pw_b) = server.users[0], server.users[1]
    accounts = Accounts()
    async with accounts:
        events = accounts.events()
        phone_a = await accounts.add(Account(user_a, pw_a, server.host, port=server.port))
        phone_b = await accounts.add(Account(user_b, pw_b, server.host, port=server.port))
        a = accounts.start_call(phone_a.account, user_b)
        b = (await take(events, "incoming")).call
        assert b is not None and b.account == phone_b.account
        b.answer()
        await asyncio.wait_for(a.connected(), 10)
        for _ in range(100):  # the Bridge has made both legs active
            if b.state is CallState.ACTIVE:
                break
            await asyncio.sleep(0.05)
        with pytest.raises(PhoneError) as raised:  # the Core counts a repeated leg once
            await asyncio.wait_for(asyncio.to_thread(accounts.merge, [a, a]), 10)
        assert raised.value.code is PhoneErrorCode.NOT_MERGED
        await asyncio.wait_for(asyncio.to_thread(accounts.merge, [a, b, a]), 10)  # merges a and b
        await asyncio.wait_for(
            asyncio.gather(
                *(asyncio.to_thread(accounts.merge, pair) for pair in ([a, b], [b, a]) * 10)
            ),
            20,
        )
        for _ in range(100):
            if (a.mode, b.mode) == (Mode.MERGED, Mode.MERGED):
                break
            await asyncio.sleep(0.05)
        assert (a.mode, b.mode) == (Mode.MERGED, Mode.MERGED)


@pytest.mark.parametrize("state", [CallState.RINGING, CallState.ACTIVE])
async def test_r9_a_dial_the_core_accepted_and_ended_at_once_does_not_take_the_current_call(
    state: CallState,
) -> None:
    accounts, bridge, factory, _ = make()
    async with accounts:
        core_a, _ = await two_phones(accounts, factory)
        events = accounts.events()
        core_a.post_call(Change.CREATED, 1, state, answered=state is CallState.ACTIVE)
        first = (await take(events, "incoming")).call
        assert first is not None
        # the late dial: Calling, then Cancelled "another call came first"
        core_a.post_call(
            Change.CREATED, 2, CallState.CALLING, direction=Direction.OUTGOING, remote="sip:x@y"
        )
        await take(events, "call")  # the dial's Calling
        accounts.focus(first)  # between the two events the call is still the phone's current one
        core_a.post_call(Change.ENDED, 2, CallState.ENDED, direction=Direction.OUTGOING)
        await take(events, "call")
        accounts.hold(first)  # and after the dial has ended
        assert bridge.commands == [("focus", core_a.handle), ("hold", core_a.handle)]
        assert [n[2] for n in bridge.named] == [first.id, first.id]


async def test_r13_the_loop_runs_core_events_and_bridge_modes_in_the_order_they_were_posted() -> (
    None
):
    """Both go through call_soon_threadsafe, so an end the ABI delivered first is handled first."""
    accounts, bridge, factory, _ = make()
    async with accounts:
        core_a, _ = await two_phones(accounts, factory)
        events = accounts.events()
        loop = asyncio.get_running_loop()
        real_core = _core.Core(loop, core_a._handler)  # its _post is what the Core's thread uses
        real_bridge = BridgeCore(loop, accounts._on_audio, accounts._on_mode)
        handle = core_a.handle or 0

        def snapshot(call_id: int, state: CallState) -> CoreEvent:
            snap = _core.CallSnapshot(
                call_id, Direction.INCOMING, state, False, False, False, True, None, "sip:x@y", ""
            )
            change = Change.ENDED if state is CallState.ENDED else Change.CREATED
            return CoreEvent(EventKind.CALL, core_a.registration, change, snap)

        core_a.post_call(Change.CREATED, 1, CallState.ACTIVE, answered=True)
        first = (await take(events, "incoming")).call
        bridge.post_mode(handle, WS_LEG[Mode.PRIVATE])
        await take(events, "mode")
        steps: list[Callable[[], object]] = [
            lambda: real_core._post(snapshot(1, CallState.ENDED)),  # the old call ends,
            lambda: real_core._post(snapshot(2, CallState.ACTIVE)),  # the next one starts,
            lambda: real_bridge._mode_callback(None, handle, WS_LEG[Mode.PRIVATE]),  # its mode
        ]
        for step in steps:  # each from its own thread, one after the other, as the ABI would
            await asyncio.to_thread(step)
        second = (await take(events, "incoming")).call
        mode = await take(events, "mode")
        assert first is not None and second is not None
        assert first.mode is Mode.IDLE and first.state is CallState.ENDED
        assert (mode.call, mode.mode, second.mode) == (second, Mode.PRIVATE, Mode.PRIVATE)


async def test_no_callback_path_takes_a_lock_a_command_or_a_stop_holds() -> None:
    """The header: an on_event must not wait for an on_mode of its phone, nor either for a command
    or a stop. The callbacks only copy and post; hold every lock a command takes and call them."""
    accounts, _, factory, _ = make()
    async with accounts:
        await accounts.add(A)
        loop = asyncio.get_running_loop()
        core = _core.Core(loop, factory.cores[0]._handler)
        bridge = BridgeCore(loop, accounts._on_audio, accounts._on_mode)
        event = _abi.WsEvent()
        event.kind = _abi.WS_EVENT_REGISTRATION
        done = threading.Event()

        def callbacks() -> None:
            core._event_callback(None, ctypes.pointer(event))
            bridge._mode_callback(None, 5, _abi.WS_LEG_PRIVATE)
            done.set()

        with core._lock, bridge._lock:  # what a stop holds (commands: none)
            worker = threading.Thread(target=callbacks, daemon=True)
            worker.start()
            assert await asyncio.to_thread(done.wait, 3), "a callback waited for a command's lock"
        worker.join(3)


# --- M13.7 review fixes: stop retried, add and stop, modes of a stopped phone, hold by call id


async def _all(events: AsyncIterator[AccountEvent]) -> list[AccountEvent]:
    return [event async for event in events]


class FailOnceFactory(FakeFactory):
    """The core of `failing` raises on its first stop (before it stops anything)."""

    def __init__(self, log: list[str], failing: str) -> None:
        super().__init__(log)
        self.failing, self.attempts = failing, 0

    def __call__(self, config, loop, handler):  # type: ignore[no-untyped-def]
        core = super().__call__(config, loop, handler)
        if config.user == self.failing:
            real = core.stop

            async def stop() -> None:
                self.attempts += 1
                if self.attempts == 1:
                    raise RuntimeError("can't start new thread")
                await real()

            core.stop = stop  # type: ignore[method-assign]
        return core


async def test_a_phone_stop_that_failed_once_is_tried_again_and_the_stream_then_ends() -> None:
    log: list[str] = []
    bridge, factory = FakeBridge(log), FailOnceFactory(log, "1111")

    async def refuse_while_a_phone_runs() -> None:  # as the Core does (wrong_state)
        if any(core.handle for core in factory.cores):
            raise PhoneError(PhoneErrorCode.WRONG_STATE)
        log.append("bridge stop")

    bridge.stop = refuse_while_a_phone_runs  # type: ignore[method-assign]
    accounts = Accounts(_bridge_factory=bridge.factory, _core_factory=factory)
    await accounts.__aenter__()
    await accounts.add(A)
    events = accounts.events()
    with pytest.raises(RuntimeError):
        await accounts.stop()
    factory.cores[0].post_call(Change.CREATED, 1, CallState.RINGING)
    await take(events, "incoming")  # the stream is open until a stop has succeeded
    await accounts.stop()  # the failed stop is not cached: the phone is stopped again
    assert factory.attempts == 2 and log == ["core 1111 stop", "bridge stop"]
    await asyncio.wait_for(_all(events), 2)  # and now the stream has ended


async def test_a_cancelled_stop_task_loses_no_phone_and_a_later_stop_finishes_all_of_it() -> None:
    log: list[str] = []
    bridge, factory = FakeBridge(log), GatedStopFactory(log, "1111")
    accounts = Accounts(_bridge_factory=bridge.factory, _core_factory=factory)
    await accounts.__aenter__()
    await accounts.add(A)
    await accounts.add(B)
    events = accounts.events()
    stopping = asyncio.ensure_future(accounts.stop())
    await asyncio.sleep(0.05)
    assert accounts._stopping is not None
    accounts._stopping.cancel()  # the internal task, as a loop shutdown would
    with pytest.raises(asyncio.CancelledError):
        await stopping
    factory.gate.set()
    await asyncio.wait_for(accounts.stop(), 5)
    assert sorted(log[:2]) == ["core 1111 stop", "core 1112 stop"] and log[2] == "bridge stop"
    await asyncio.wait_for(_all(events), 2)  # the stream has ended
    assert accounts.list == []


async def test_one_callers_cancel_of_stop_or_remove_ends_only_that_callers_wait() -> None:
    log: list[str] = []
    bridge, factory = FakeBridge(log), GatedStopFactory(log, "1111")
    accounts = Accounts(_bridge_factory=bridge.factory, _core_factory=factory)
    await accounts.__aenter__()
    await accounts.add(A)
    await accounts.add(B)
    removing = asyncio.ensure_future(accounts.remove(A))
    await asyncio.sleep(0.05)
    first, second = (asyncio.ensure_future(accounts.stop()) for _ in range(2))
    await asyncio.sleep(0.05)
    removing.cancel()
    first.cancel()
    await asyncio.sleep(0.05)
    assert not second.done()  # the other caller still waits
    factory.gate.set()
    await asyncio.wait_for(second, 5)
    assert "core 1111 stop" in log and log[-1] == "bridge stop"  # the removal finished anyway


class HeldRegistrationFactory(FakeFactory):
    """Cores whose registration is not told until `registered` is set."""

    def __call__(self, config, loop, handler):  # type: ignore[no-untyped-def]
        core = HeldRegistrationCore(config, loop, handler, 100 + len(self.cores) + 1, self.log)
        self.core = core
        self.cores.append(core)
        return core


class HeldRegistrationCore(FakeCore):
    def post(self, event: CoreEvent) -> None:
        if event.kind is EventKind.REGISTRATION and event.registration == REGISTERED:
            return
        super().post(event)


async def test_a_call_of_a_phone_being_added_is_routable_and_after_a_failed_add_no_such_call() -> (
    None
):
    log: list[str] = []
    bridge, factory = FakeBridge(log), HeldRegistrationFactory(log)
    accounts = Accounts(_bridge_factory=bridge.factory, _core_factory=factory)
    await accounts.__aenter__()
    adding = asyncio.ensure_future(accounts.add(A))
    await asyncio.sleep(0.05)  # started, registering
    core = factory.cores[0]
    core.post_call(Change.CREATED, 1, CallState.ACTIVE, answered=True)
    call = accounts.phones[0].calls[0]
    accounts.focus(call)  # its core is ours from the moment it exists, not invalid_argument
    assert bridge.commands == [("focus", core.handle)]
    adding.cancel()
    with pytest.raises(asyncio.CancelledError):
        await adding
    refused(PhoneErrorCode.NO_SUCH_CALL, lambda: accounts.focus(call))  # the add failed
    await accounts.stop()


async def test_a_call_of_a_removed_and_re_added_phone_is_no_such_call_even_if_the_app_stopped_it() -> (
    None
):
    accounts, bridge, factory, _ = make()
    async with accounts:
        _, _, old, _, _ = await calls_in_two_phones(accounts, factory)
        await accounts.remove(A)
        again = await accounts.add(A)
        await again.stop()  # the app stops the new phone; the old call is not its call
        refused(PhoneErrorCode.NO_SUCH_CALL, lambda: accounts.focus(old))
        refused(PhoneErrorCode.NO_SUCH_CALL, lambda: accounts.hold(old))
        assert bridge.commands == []


async def test_the_modes_of_a_phone_the_app_stopped_do_not_reach_a_phone_with_its_handle() -> None:
    log: list[str] = []
    cores: list[FakeCore] = []

    def reuse(config: CoreConfig, loop, handler):  # type: ignore[no-untyped-def]
        core = FakeCore(config, loop, handler, 101, log)
        cores.append(core)
        return core

    bridge = FakeBridge(log)
    accounts = Accounts(_bridge_factory=bridge.factory, _core_factory=reuse)
    async with accounts:
        events = accounts.events()
        phone = await accounts.add(A)
        cores[0].post_call(Change.CREATED, 1, CallState.ACTIVE, answered=True)
        await take(events, "incoming")
        bridge.post_mode(101, WS_LEG[Mode.MERGED])
        await take(events, "mode")
        await phone.stop()  # the app, not Accounts: the handle is gone from the phone
        await asyncio.sleep(0.01)
        assert accounts._modes == {}  # forgotten once the phone has stopped
        await accounts.remove(A)
        await accounts.add(B)  # the Core hands out 101 again
        cores[1].post_call(Change.CREATED, 1, CallState.ACTIVE, answered=True)
        call = (await take(events, "incoming")).call
        await asyncio.sleep(0.01)
        assert call is not None and call.mode is Mode.IDLE


async def test_hold_names_the_call_so_a_loop_behind_the_core_cannot_hold_the_next_call() -> None:
    accounts, bridge, factory, _ = make()
    async with accounts:
        core_a, _, old, _, _ = await calls_in_two_phones(accounts, factory)

        def core_has_moved_on(phone: int, call_id: int) -> None:  # call 1 ended there, call 2 began
            bridge.named.append(("hold", phone, call_id))
            if call_id == 1:
                raise PhoneError(PhoneErrorCode.NO_SUCH_CALL)

        bridge.hold_call = core_has_moved_on  # type: ignore[method-assign]
        refused(PhoneErrorCode.NO_SUCH_CALL, lambda: accounts.hold(old))  # the loop was behind
        assert bridge.named == [("hold", core_a.handle, 1)]  # it named call 1, not "the phone's"
        assert bridge.commands == []  # nothing was held in its place


async def test_a_bridge_command_and_a_phone_command_are_entered_and_hold_no_lock(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    loop = asyncio.get_running_loop()
    bridge = BridgeCore(loop, lambda _s: None, lambda *_: None)
    core = _core.Core(loop, lambda _e: None)
    seen: list[tuple[str, int, bool]] = []

    def note(name: str, native: _core.NativeHandle) -> int:
        entered = sum(entry.locked() for entry in native._entries)  # what its stop waits for
        seen.append((name, entered, native._lock.locked()))
        return _abi.WS_OK

    class Lib:
        def ws_bridge_focus_call(self, handle: Any, phone: Any, call: Any) -> int:
            return note("bridge", bridge)

        def ws_call_hold(self, handle: Any, call: Any) -> int:
            return note("core", core)

    monkeypatch.setattr(_abi, "lib", Lib())
    bridge._handle, core._handle = 7, 8
    bridge.focus_call(3, 1)
    core.hold(1)
    bridge._handle = core._handle = None
    assert seen == [("bridge", 1, False), ("core", 1, False)]
    assert not bridge._entries and not core._entries  # both have left


async def test_a_phone_start_holds_the_bridge_against_its_stop() -> None:
    bridge = BridgeCore.start(8000, 0, asyncio.get_running_loop(), lambda _s: None, lambda *_: None)
    handle = bridge.handle
    inside, release = threading.Event(), threading.Event()
    stopped: list[int] = []

    def starting() -> None:
        entry = _core.new_entry()
        try:
            assert bridge.enter(entry) == handle
            inside.set()
            release.wait(5)
        finally:
            entry.release()
            bridge.leave(entry)

    starter = threading.Thread(target=starting)
    starter.start()
    assert inside.wait(5)
    stopper = threading.Thread(target=lambda: stopped.append(bridge._stop_blocking()))
    stopper.start()
    stopper.join(0.3)
    assert stopper.is_alive() and stopped == []  # the stop waits for the start in flight
    release.set()
    stopper.join(5)
    starter.join(5)
    assert stopped == [_abi.WS_OK]
    _core._LIVE_BRIDGES.discard(bridge)
    # a stopped Bridge is not handed to a phone
    refused(PhoneErrorCode.STOPPED, lambda: bridge.enter(_core.new_entry()))


async def test_a_phone_started_while_the_accounts_stops_gets_a_live_bridge_or_stopped() -> None:
    accounts, bridge, factory, log = make()
    await accounts.__aenter__()
    stopping = asyncio.ensure_future(accounts.stop())
    await asyncio.sleep(0)  # the stop has begun
    with pytest.raises(PhoneError) as raised:
        await accounts.add(A)
    assert raised.value.code is PhoneErrorCode.STOPPED and factory.cores == []
    await stopping
    assert bridge.started_phones == 0 and log == ["bridge stop"]


async def test_a_core_is_not_started_once_the_accounts_has_begun_to_stop() -> None:
    """The check and the start are one step against `stop` (defence in depth: Accounts runs on
    one loop, where the two cannot interleave)."""
    accounts, bridge, _, _ = make()
    await accounts.__aenter__()
    phone = Phone("1111", "pw", "pbx.test")
    config = CoreConfig("1111", "pw", "pbx.test", bridge=bridge.handle)
    core = _core.Core.make(config, asyncio.get_running_loop(), lambda _e: None)
    accounts._stopped = True  # stop() has begun
    refused(PhoneErrorCode.STOPPED, lambda: accounts._open_core(phone, bridge, core))
    assert not core.needs_stop and core not in _core._RUNNING
    assert accounts._unstopped == [] and bridge.started_phones == 0
    await accounts.stop()


# --- M13.7 second review: handles reused, phones never lost, a stop that is tried again


class LateStopCore(FakeCore):
    """Handle 101 every time. `stop` frees the handle at once but its STOPPED event is told only
    at `deliver()`, as a loop that lags behind the Core would."""

    defer = False

    def __init__(self, *args, **kwargs):  # type: ignore[no-untyped-def]
        super().__init__(*args, **kwargs)
        self.late: list[CoreEvent] = []

    def post(self, event: CoreEvent) -> None:
        if self.defer and event.registration.state is RegistrationState.STOPPED:
            self.late.append(event)
            return
        super().post(event)

    def deliver(self) -> None:
        for event in self.late:
            super().post(event)
        self.late.clear()


@pytest.mark.parametrize(
    "order",
    list(itertools.permutations(("add C", "remove A", "A's STOPPED event"))),
    ids=" > ".join,
)
async def test_a_stopped_phones_handle_reused_by_another_keeps_the_new_phones_mode(
    order: tuple[str, ...],
) -> None:
    log: list[str] = []
    cores: list[LateStopCore] = []

    def reuse(config: CoreConfig, loop, handler):  # type: ignore[no-untyped-def]
        core = LateStopCore(config, loop, handler, 101, log)
        core.defer = not cores  # only the first phone's STOPPED event is late
        cores.append(core)
        return core

    bridge = FakeBridge(log)
    accounts = Accounts(_bridge_factory=bridge.factory, _core_factory=reuse)
    async with accounts:
        events = accounts.events()
        phone_a = await accounts.add(A)
        await phone_a.stop()  # the app stops A: handle 101 is free, its STOPPED not told yet
        call: Call | None = None
        for step in order:
            if step == "add C":
                await accounts.add(Account("1113", "pw", "pbx.test"))
                cores[-1].post_call(Change.CREATED, 1, CallState.ACTIVE, answered=True)
                call = (await take(events, "incoming")).call
                bridge.post_mode(101, WS_LEG[Mode.PRIVATE])
                await take(events, "mode")
            elif step == "remove A":
                await accounts.remove(A)
            else:
                cores[0].deliver()
                await asyncio.sleep(0.01)
        assert call is not None and call.mode is Mode.PRIVATE
        cores[-1].post_call(
            Change.REMOTE_HELD, 1, CallState.ACTIVE, answered=True, remote_held=True
        )
        await take(events, "call")
        await asyncio.sleep(0.01)
        assert call.mode is Mode.PRIVATE  # the next event does not show a live call as idle
        assert accounts._modes == {101: Mode.PRIVATE}


async def cancel_all_after(ticks: int, target: asyncio.Future[Any]) -> None:
    for _ in range(ticks):
        await asyncio.sleep(0)
    for task in asyncio.all_tasks():
        if task is not asyncio.current_task():
            task.cancel()
    with contextlib.suppress(BaseException):  # cancelled, failed or done: all are fine here
        await target
    await asyncio.sleep(0.05)


def bridge_refusing_while_a_phone_runs(
    log: list[str], cores: list[FakeCore]
) -> tuple[FakeBridge, Callable[[], None]]:
    bridge = FakeBridge(log)

    async def stop() -> None:  # as the Core does: wrong_state while a phone names the Bridge
        if any(core.handle for core in cores):
            raise PhoneError(PhoneErrorCode.WRONG_STATE)
        log.append("bridge stop")
        bridge._handle = None

    bridge.stop = stop  # type: ignore[method-assign]
    return bridge, lambda: None


async def stops_in_one_try(accounts: Accounts, factory: FakeFactory, log: list[str]) -> None:
    await asyncio.wait_for(accounts.stop(), 5)
    assert all(core.handle is None for core in factory.cores)
    assert log[-1] == "bridge stop"
    await asyncio.wait_for(_all(accounts.events()), 2)  # the stream has ended
    assert accounts.list == [] and accounts._unstopped == []


@pytest.mark.parametrize("ticks", range(11))
async def test_a_remove_cancelled_with_every_task_loses_no_phone(ticks: int) -> None:
    log: list[str] = []
    factory = FakeFactory(log)
    bridge, _ = bridge_refusing_while_a_phone_runs(log, factory.cores)
    accounts = Accounts(_bridge_factory=bridge.factory, _core_factory=factory)
    await accounts.__aenter__()
    await accounts.add(A)
    await accounts.add(B)
    await cancel_all_after(ticks, asyncio.ensure_future(accounts.remove(A)))
    await stops_in_one_try(accounts, factory, log)


@pytest.mark.parametrize("ticks", range(11))
async def test_an_add_whose_clean_up_stop_fails_loses_no_phone(ticks: int) -> None:
    log: list[str] = []
    cores: list[FakeCore] = []
    attempts = [0]

    class FailedRegistration(FakeCore):
        def post(self, event: CoreEvent) -> None:
            if event.kind is EventKind.REGISTRATION and event.registration == REGISTERED:
                event = CoreEvent(
                    EventKind.REGISTRATION, Registration(RegistrationState.FAILED, 403)
                )
            super().post(event)

        async def stop(self) -> None:
            attempts[0] += 1
            if attempts[0] == 1:
                raise RuntimeError("can't start new thread")
            await super().stop()

    def make_core(config, loop, handler):  # type: ignore[no-untyped-def]
        core = FailedRegistration(config, loop, handler, 101, log)
        cores.append(core)
        return core

    bridge, _ = bridge_refusing_while_a_phone_runs(log, cores)
    accounts = Accounts(_bridge_factory=bridge.factory, _core_factory=make_core)
    await accounts.__aenter__()
    adding = asyncio.ensure_future(accounts.add(A))
    await cancel_all_after(ticks, adding)  # whether the add failed or was cancelled first
    for _ in range(3):  # the failed clean-up stop may surface once, from this stop
        try:
            await asyncio.wait_for(accounts.stop(), 5)
            break
        except RuntimeError:
            continue
    assert all(core.handle is None for core in cores) and accounts._unstopped == []
    assert log[-1] == "bridge stop"
    await asyncio.wait_for(_all(accounts.events()), 2)


@pytest.mark.parametrize("ticks", range(11))
async def test_an_add_cancelled_twice_while_its_phone_stops_loses_no_phone(ticks: int) -> None:
    log: list[str] = []
    gate = asyncio.Event()
    cores: list[FakeCore] = []

    class Gated(FakeCore):
        def post(self, event: CoreEvent) -> None:
            if event.kind is EventKind.REGISTRATION and event.registration == REGISTERED:
                return  # registering for ever
            super().post(event)

        async def stop(self) -> None:
            await gate.wait()
            await super().stop()

    def make_core(config, loop, handler):  # type: ignore[no-untyped-def]
        core = Gated(config, loop, handler, 101, log)
        cores.append(core)
        return core

    bridge, _ = bridge_refusing_while_a_phone_runs(log, cores)
    accounts = Accounts(_bridge_factory=bridge.factory, _core_factory=make_core)
    await accounts.__aenter__()
    adding = asyncio.ensure_future(accounts.add(A))
    for _ in range(ticks):
        await asyncio.sleep(0)
    adding.cancel()  # the add's clean-up stop starts and waits on the gate
    await asyncio.sleep(0.01)
    adding.cancel()  # and is cancelled again
    await asyncio.gather(adding, return_exceptions=True)
    asyncio.get_running_loop().call_later(0.1, gate.set)
    await asyncio.wait_for(accounts.stop(), 5)
    assert all(core.handle is None for core in cores)
    assert log[-1] == "bridge stop" and accounts._unstopped == []


async def test_a_cancelled_phone_stop_is_tried_again_not_awaited_for_ever() -> None:
    gate = asyncio.Event()
    stops = [0]

    class Gated(FakeCore):
        async def stop(self) -> None:
            stops[0] += 1
            if stops[0] == 1:
                await gate.wait()
            await super().stop()

    phone = Phone("1111", "pw", "pbx.test", _core_factory=lambda c, loop, h: Gated(c, loop, h, 101))
    await phone.__aenter__()
    first = asyncio.ensure_future(phone.stop())
    await asyncio.sleep(0.01)
    assert phone._stopping is not None
    phone._stopping.cancel()  # the Core's stop task is cancelled (a loop shutdown)
    with pytest.raises(asyncio.CancelledError):
        await first
    await asyncio.wait_for(phone.stop(), 2)  # a new stop starts the Core's stop again
    assert stops[0] == 2 and phone.handle is None


async def test_a_stop_tried_again_while_the_first_ws_phone_stop_runs_waits_for_it(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    core = _core.Core(asyncio.get_running_loop(), lambda _e: None)
    core._handle = 8
    inside, release = threading.Event(), threading.Event()

    class Lib:
        def ws_phone_stop(self, handle: Any) -> int:
            inside.set()
            release.wait(5)
            return _abi.WS_OK

    monkeypatch.setattr(_abi, "lib", Lib())
    results: list[int] = []
    first = threading.Thread(target=lambda: results.append(core._stop_blocking()))
    first.start()
    assert inside.wait(5)
    second = threading.Thread(target=lambda: results.append(core._stop_blocking()))
    second.start()
    second.join(0.3)
    assert second.is_alive() and results == []  # the handle is None, yet it must not say OK yet
    release.set()
    first.join(5)
    second.join(5)
    assert results == [_abi.WS_OK, _abi.WS_OK]


async def test_open_core_holds_the_bridge_and_no_lock_while_the_core_starts() -> None:
    accounts, bridge, _, _ = make()
    await accounts.__aenter__()
    inside, release = threading.Event(), threading.Event()

    class SlowToOpen(FakeCore):
        def open(self) -> None:
            inside.set()
            release.wait(5)

    phone = Phone("1111", "pw", "pbx.test")
    config = CoreConfig("1111", "pw", "pbx.test", bridge=bridge.handle)
    loop = asyncio.get_running_loop()
    phone._core = core = SlowToOpen(config, loop, lambda _e: None, 101)
    starting = asyncio.ensure_future(asyncio.to_thread(accounts._open_core, phone, bridge, core))
    assert await asyncio.to_thread(inside.wait, 5)
    await asyncio.wait_for(
        asyncio.to_thread(accounts.push_audio, np.zeros(160, dtype=np.int16), 8000), 1
    )  # nothing waits for a start
    stopping = asyncio.ensure_future(bridge.stop())
    await asyncio.sleep(0.2)
    assert not stopping.done() and not bridge.freed  # but the Bridge's stop does
    release.set()
    await starting
    await stopping
    assert bridge.freed and not bridge._entries
    assert phone in accounts._unstopped
    inside.clear()  # and after it, no phone is started on it
    refused(PhoneErrorCode.STOPPED, lambda: accounts._open_core(phone, bridge, core))
    assert not inside.is_set()
    await accounts.stop()


def test_what_exit_could_not_stop_stays_referenced_and_what_it_stopped_does_not() -> None:
    class Thing:
        def __init__(self, status: int) -> None:
            self.status = status

        def _stop_blocking(self) -> int:
            return self.status

    class Hangs(Thing):
        def _stop_blocking(self) -> int:
            time.sleep(0.5)
            return _abi.WS_OK

    stopped, refused_, hung = Thing(_abi.WS_OK), Thing(_abi.WS_ERR_WRONG_STATE), Hangs(0)
    before = [sys.getrefcount(x) for x in (stopped, refused_, hung)]
    _core._stop_all([stopped, refused_, hung], time.monotonic() + 0.1)
    time.sleep(0.6)  # the thread that was still stopping `hung` has let go of it
    after = [sys.getrefcount(x) for x in (stopped, refused_, hung)]
    assert after[0] == before[0]  # stopped: nothing pinned
    assert after[1] == before[1] + 1 and after[2] == before[2] + 1  # refused and timed out: pinned


# --- M13.15: stops overlap, a stopped phone leaves the tracking, a library of another release


class AllAtOnceFactory(FakeFactory):
    """Every core's stop notes that it was asked, waits for `gate`, then stops; the cores of
    `failing` raise (after stopping) the code they map to."""

    def __init__(self, log: list[str], failing: dict[str, PhoneErrorCode]) -> None:
        super().__init__(log)
        self.failing, self.asked = failing, []
        self.gate = asyncio.Event()

    def __call__(self, config, loop, handler):  # type: ignore[no-untyped-def]
        core = super().__call__(config, loop, handler)
        real, user = core.stop, config.user

        async def stop() -> None:
            self.asked.append(user)
            await self.gate.wait()
            await real()
            if user in self.failing:
                raise PhoneError(self.failing[user])

        core.stop = stop  # type: ignore[method-assign]
        return core


async def test_stop_asks_every_phone_at_once_and_reports_the_first_failure_in_account_order() -> (
    None
):
    log: list[str] = []
    bridge = FakeBridge(log)
    factory = AllAtOnceFactory(
        log, {"1113": PhoneErrorCode.WRONG_STATE, "1112": PhoneErrorCode.INVALID_ARGUMENT}
    )
    accounts = Accounts(_bridge_factory=bridge.factory, _core_factory=factory)
    await accounts.__aenter__()
    for user in ("1111", "1112", "1113"):
        await accounts.add(Account(user, "pw", "pbx.test"))
    stopping = asyncio.ensure_future(accounts.stop())
    await asyncio.sleep(0.05)
    assert factory.asked == ["1111", "1112", "1113"]  # all asked before any has finished
    assert not stopping.done()
    factory.gate.set()
    with pytest.raises(PhoneError) as raised:
        await asyncio.wait_for(stopping, 5)
    assert raised.value.code is PhoneErrorCode.INVALID_ARGUMENT  # 1112 was added before 1113
    assert log[-1] == "bridge stop"  # every phone stopped, then the Bridge


async def test_a_phone_the_app_stopped_itself_is_no_longer_tracked() -> None:
    accounts, _, _, _ = make()
    async with accounts:
        phone = await accounts.add(A)
        assert accounts._unstopped == [phone]
        await phone.stop()  # the app, not Accounts
        assert accounts._unstopped == []  # nothing left to stop until Accounts.stop


@pytest.mark.parametrize(
    "name",
    [
        "ws_bridge_focus_call",
        "ws_bridge_split_call",
        "ws_bridge_hold_call",
        "ws_bridge_merge_calls",
    ],
)
def test_a_library_of_another_release_without_a_per_call_function_is_an_import_error(
    name: str,
) -> None:
    class Stub:
        def __getattr__(self, attribute: str):  # type: ignore[no-untyped-def]
            if attribute == name:
                raise AttributeError(attribute)
            return getattr(_abi.lib, attribute)

    with pytest.raises(ImportError) as raised:
        _abi._declare(Stub())  # type: ignore[arg-type]
    assert name in str(raised.value) and "same release" in str(raised.value)


async def test_a_phone_stop_cancelled_inside_accounts_stop_ends_it_before_the_bridge() -> None:
    log: list[str] = []
    bridge, factory = FakeBridge(log), GatedStopFactory(log, "1111")
    accounts = Accounts(_bridge_factory=bridge.factory, _core_factory=factory)
    await accounts.__aenter__()
    phone = await accounts.add(A)
    stopping = asyncio.ensure_future(accounts.stop())
    await asyncio.sleep(0.05)
    assert phone._stopping is not None
    phone._stopping.cancel()  # the phone's stop is cancelled, not the caller's
    await asyncio.gather(stopping, return_exceptions=True)
    assert "bridge stop" not in log  # the Bridge is not stopped under a phone that still runs
    factory.gate.set()
    await asyncio.wait_for(accounts.stop(), 5)  # a later stop finishes it all
    assert log == ["core 1111 stop", "bridge stop"]


async def test_a_phone_stop_called_in_the_same_tick_as_a_cancel_all_is_not_given_its_cancelled_error() -> (
    None
):
    """The check of a stop that was cancelled and is still unwinding: no yield between the cancel
    and the call, so the cancelled stop has not finished when the new one looks at it."""
    gate = asyncio.Event()
    stops = [0]

    class Gated(FakeCore):
        async def stop(self) -> None:
            stops[0] += 1
            await gate.wait()
            await super().stop()

    phone = Phone("1111", "pw", "pbx.test", _core_factory=lambda c, loop, h: Gated(c, loop, h, 101))
    await phone.__aenter__()
    first = asyncio.ensure_future(phone.stop())
    await asyncio.sleep(0.01)  # the Core's stop is under way, waiting on the gate
    asyncio.get_running_loop().call_later(0.05, gate.set)
    for task in asyncio.all_tasks():
        if task is not asyncio.current_task():
            task.cancel()
    await asyncio.wait_for(phone.stop(), 5)  # the same tick: nobody cancelled this caller
    await asyncio.gather(first, return_exceptions=True)
    assert stops[0] == 2 and phone.handle is None


# --- M13.16: the order of the merge errors, what a refused Bridge stop leaves, R15 in the SDK

CAUSES = {
    "foreign": PhoneErrorCode.INVALID_ARGUMENT,
    "app-stopped": PhoneErrorCode.STOPPED,
    "removed": PhoneErrorCode.NO_SUCH_CALL,
    "ended": PhoneErrorCode.NO_SUCH_CALL,
}
RANK = {
    PhoneErrorCode.INVALID_ARGUMENT: 0,
    PhoneErrorCode.STOPPED: 1,
    PhoneErrorCode.NO_SUCH_CALL: 2,
}


async def calls_with_every_cause(accounts: Accounts, factory: FakeFactory) -> dict[str, Call]:
    """One good call and one call for each cause that a merge can be refused for."""
    calls: dict[str, Call] = {}
    users = ["1121", "1122", "1123", "1124"]
    for user in users:
        await accounts.add(Account(user, "pw", "pbx.test"))
    for core in factory.cores:
        core.post_call(Change.CREATED, 1, CallState.ACTIVE, answered=True)
    await asyncio.sleep(0)
    good, app_stopped, removed, ended = (p.calls[0] for p in accounts.phones)
    factory.cores[3].post_call(Change.ENDED, 1, CallState.ENDED)
    calls.update({"good": good, "app-stopped": app_stopped, "removed": removed, "ended": ended})
    await accounts.phones[1].stop()  # the app stops it itself; it stays listed
    await accounts.remove(Account("1123", "pw", "pbx.test"))
    other, _, other_factory, _ = make()
    await other.__aenter__()
    await other.add(Account("1129", "pw", "pbx.test"))
    other_factory.cores[0].post_call(Change.CREATED, 1, CallState.ACTIVE, answered=True)
    await asyncio.sleep(0)
    calls["foreign"] = other.phones[0].calls[0]
    calls["_other"] = other  # type: ignore[assignment]
    return calls


async def test_a_merge_refused_for_several_causes_gives_the_same_error_in_every_order() -> None:
    accounts, bridge, factory, _ = make()
    await accounts.__aenter__()
    calls = await calls_with_every_cause(accounts, factory)
    other = calls.pop("_other")
    checked = 0
    for size in (2, 3):
        for causes in itertools.permutations(CAUSES, size):
            expected = min((CAUSES[c] for c in causes), key=RANK.__getitem__)
            for position in range(size + 1):  # a good call anywhere in the list too
                named = [calls[c] for c in causes]
                named.insert(position, calls["good"])
                refused(expected, lambda named=named: accounts.merge(named))
                checked += 1
    assert checked == 12 * 3 + 24 * 4  # every ordered pair and triple, a good call anywhere
    assert bridge.commands == []  # nothing changed, whatever the cause
    await other.stop()
    await accounts.stop()
    for causes in itertools.permutations(CAUSES, 2):  # after Accounts.stop: stopped comes first
        refused(
            PhoneErrorCode.STOPPED, lambda causes=causes: accounts.merge([calls[c] for c in causes])
        )


async def test_after_a_refused_bridge_stop_nothing_is_listed_and_a_second_remove_returns_at_once() -> (
    None
):
    log: list[str] = []
    bridge, factory = StopRefusingBridge(log), GatedStopFactory(log, "1111")
    accounts = Accounts(_bridge_factory=bridge.factory, _core_factory=factory)
    await accounts.__aenter__()
    await accounts.add(A)
    await accounts.add(B)
    first = asyncio.ensure_future(accounts.remove(A))
    await asyncio.sleep(0.05)  # A's stop is under way
    await asyncio.wait_for(accounts.remove(A), 0.5)  # a second remove does not wait for the first
    factory.gate.set()
    await first
    with pytest.raises(PhoneError):
        await accounts.stop()  # the Bridge refuses once
    assert accounts.list == [] and accounts.phones == []  # the phones have stopped: not listed
    await accounts.stop()


async def test_media_pushed_before_a_calls_start_is_sent_at_once_and_never_kept_or_replayed(
    tmp_path: Any,
) -> None:
    """R15 in the SDK: nothing here holds a picture or sound back for later (the Core clears what
    was pushed before the media of a call starts); the push goes straight to the Core, once."""
    accounts, bridge, factory, _ = make()
    async with accounts:
        core, _ = await two_phones(accounts, factory)
        call = accounts.start_call(A, "1112")  # calling: its media has not started
        pcm = np.zeros(160, dtype=np.int16)
        call.send_audio(pcm, 8000)
        call.send_video(np.zeros((4, 4, 3), dtype=np.uint8))
        accounts.push_audio(pcm, 8000)
        wav = tmp_path / "tone.wav"
        with wave.open(str(wav), "wb") as out:
            out.setnchannels(1)
            out.setsampwidth(2)
            out.setframerate(8000)
            out.writeframes(np.zeros(800, dtype="<i2").tobytes())  # five 20 ms frames
        await call.play(wav)
        pushes = [c for c in core.commands if c[0] in ("push_audio", "push_video")]
        assert (
            pushes
            == [("push_audio", 160, 8000), ("push_video", (4, 4, 4))]
            + [("push_audio", 160, 8000)] * 5
        )  # each exactly once, in order, at the moment it was given
        assert [c[0] for c in bridge.commands] == ["push_audio"]
        core.post_call(
            Change.ANSWERED, 1, CallState.ACTIVE, direction=Direction.OUTGOING, answered=True
        )
        await asyncio.sleep(0.1)
        after = [c for c in core.commands if c[0] in ("push_audio", "push_video")]
        assert after == pushes and [c[0] for c in bridge.commands] == ["push_audio"]  # no replay
