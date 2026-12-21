"""Phone and Call on asyncio: the call model on a fake Core, and two phones on the test server."""

from __future__ import annotations

import asyncio

import pytest
from conftest import Server
from fake_core import REGISTERED, FakeCore, FakeFactory, end

from wisesip import (
    Call,
    CallEndKind,
    CallFailed,
    CallState,
    Direction,
    Phone,
    PhoneError,
    PhoneErrorCode,
    Registration,
    RegistrationError,
    RegistrationState,
)
from wisesip._core import Change, CoreEvent, EventKind


async def test_incoming_call_follows_the_events_and_leaves_calls_at_its_end() -> None:
    factory = FakeFactory()
    async with Phone("1001", "x", "fake", _core_factory=factory) as phone:
        core = factory.core
        assert core is not None
        seen = asyncio.ensure_future(_collect(phone))
        await asyncio.sleep(0)

        core.post_call(Change.CREATED, 7, CallState.INCOMING, remote="sip:1002@fake")
        [call] = phone.calls
        assert (call.id, call.direction, call.remote) == (7, Direction.INCOMING, "sip:1002@fake")
        assert call.state is CallState.INCOMING
        assert (call.video, call.held, call.remote_held, call.end) == (False, False, False, None)

        core.post_call(Change.ANSWERED, 7, CallState.ACTIVE, video=True, answered=True)
        assert phone.calls == [call]
        assert (call.state, call.video, call.held, call.remote_held) == (
            CallState.ACTIVE, True, False, False,
        )  # fmt: skip

        core.post_call(
            Change.REMOTE_HELD, 7, CallState.ACTIVE, video=True, remote_held=True, answered=True
        )
        assert (call.state, call.held, call.remote_held) == (CallState.ACTIVE, False, True)

        core.post_call(Change.REMOTE_RESUMED, 7, CallState.ACTIVE, video=True, answered=True)
        assert (call.state, call.held, call.remote_held) == (CallState.ACTIVE, False, False)

        core.post_call(
            Change.ENDED, 7, CallState.ENDED, video=True, answered=True,
            end=end(CallEndKind.REMOTE_HANGUP),
        )  # fmt: skip
        assert call.state is CallState.ENDED
        assert call.end is not None and call.end.kind is CallEndKind.REMOTE_HANGUP
        assert phone.calls == []

    assert await asyncio.wait_for(seen, 2) == [call]


async def _collect(phone: Phone) -> list:
    return [call async for call in phone.incoming()]


async def test_connected_raises_when_the_call_ends_unanswered_and_returns_when_answered() -> None:
    factory = FakeFactory()
    async with Phone("1001", "x", "fake", _core_factory=factory) as phone:
        core = factory.core
        assert core is not None

        declined = phone.start_call("1002")
        waiting = asyncio.ensure_future(declined.connected())
        await asyncio.sleep(0)
        core.post_call(
            Change.ENDED, declined.id, CallState.ENDED, direction=Direction.OUTGOING,
            end=end(CallEndKind.DECLINED, 603),
        )  # fmt: skip
        with pytest.raises(CallFailed) as failed:
            await asyncio.wait_for(waiting, 2)
        assert failed.value.end.kind is CallEndKind.DECLINED
        assert (await asyncio.wait_for(declined.ended(), 2)).kind is CallEndKind.DECLINED
        # asked again after the call is over: the same answers
        assert (await asyncio.wait_for(declined.ended(), 2)).sip_status == 603
        with pytest.raises(CallFailed):
            await asyncio.wait_for(declined.connected(), 2)

        answered = phone.start_call("1002")
        waiting = asyncio.ensure_future(answered.connected())
        await asyncio.sleep(0)
        assert not waiting.done()
        core.post_call(
            Change.ANSWERED, answered.id, CallState.ACTIVE, direction=Direction.OUTGOING,
            answered=True,
        )  # fmt: skip
        await asyncio.wait_for(waiting, 2)
        core.post_call(
            Change.ENDED, answered.id, CallState.ENDED, direction=Direction.OUTGOING,
            answered=True, end=end(CallEndKind.LOCAL_HANGUP),
        )  # fmt: skip
        assert (await asyncio.wait_for(answered.ended(), 2)).kind is CallEndKind.LOCAL_HANGUP
        await asyncio.wait_for(answered.connected(), 2)  # it did connect, so it still returns


def _phone(server: Server, index: int, **options: object) -> Phone:
    user, password = server.users[index]
    return Phone(user, password, server.host, port=server.port, **options)  # type: ignore[arg-type]


async def test_two_phones_call_each_other_and_stop_cleanly(server: Server) -> None:
    b_user = server.users[1][0]
    async with _phone(server, 0) as a, _phone(server, 1) as b:

        async def answer_first() -> Call:
            async for call in b.incoming():
                call.answer(video=True)
                return call
            raise AssertionError("the phone stopped before a call came")

        answering = asyncio.ensure_future(answer_first())
        call = await asyncio.wait_for(a.dial(b_user, video=True), 15)
        assert call.state is CallState.ACTIVE
        assert call.video
        answered = await asyncio.wait_for(answering, 5)
        await asyncio.wait_for(answered.connected(), 5)  # B hears of its answer a little later
        assert answered.state is CallState.ACTIVE
        assert b.calls == [answered]
        stats = await call.stats()
        assert stats is not None and stats.has_video

    assert a.registration.state is RegistrationState.STOPPED
    assert b.registration.state is RegistrationState.STOPPED
    seen = (a._core.callbacks_seen, b._core.callbacks_seen)  # type: ignore[attr-defined]
    await asyncio.sleep(0.5)
    assert (a._core.callbacks_seen, b._core.callbacks_seen) == seen  # type: ignore[attr-defined]


class _RefusingCore(FakeCore):
    """A Core whose registrar answers 403 Forbidden."""

    def post(self, event: CoreEvent) -> None:
        if event.kind is EventKind.REGISTRATION and event.registration is REGISTERED:
            event = CoreEvent(
                EventKind.REGISTRATION,
                Registration(RegistrationState.FAILED, sip_status=403, reason="Forbidden"),
            )
        super().post(event)


async def test_refused_registration_error_carries_the_sip_status_and_reason() -> None:
    with pytest.raises(RegistrationError) as refused:
        async with Phone("9999", "wrong", "fake", _core_factory=_refusing_factory):
            pass
    assert refused.value.status == 403
    assert refused.value.reason == "Forbidden"


def _refusing_factory(config, loop, handler):  # type: ignore[no-untyped-def]
    return _RefusingCore(config, loop, handler)


async def test_cancelling_a_wait_for_connected_or_ended_stops_it_at_once() -> None:
    factory = FakeFactory()
    async with Phone("1001", "x", "fake", _core_factory=factory) as phone:
        call = phone.start_call("1002")
        for wait in (call.connected, call.ended):
            task = asyncio.ensure_future(wait())
            await asyncio.sleep(0)
            task.cancel()
            with pytest.raises(asyncio.CancelledError):
                await asyncio.wait_for(task, 1)
            assert task.cancelled()


async def test_refused_registration_raises_and_a_second_start_call_is_busy(
    server: Server,
) -> None:
    with pytest.raises(RegistrationError) as refused:
        async with Phone("9999", "wrong", server.host, port=server.port):
            pass
    assert refused.value.registration.state is RegistrationState.FAILED
    assert refused.value.registration.sip_status in (401, 403)

    # the callee must be registered, else the proxy answers 404 at once and the first call has
    # ended before the second start_call is made
    async with _phone(server, 0) as phone, _phone(server, 1):
        phone.start_call(server.users[1][0])
        with pytest.raises(PhoneError) as busy:
            phone.start_call(server.users[1][0])
        assert busy.value.code is PhoneErrorCode.BUSY


def test_unknown_transport_or_media_is_refused_when_the_phone_is_made() -> None:
    with pytest.raises(ValueError, match="transport"):
        Phone("1001", "x", "fake", transport="sctp")
    with pytest.raises(ValueError, match="media"):
        Phone("1001", "x", "fake", media="camera")
