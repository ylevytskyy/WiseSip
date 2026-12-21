"""Accounts: one audio feed into the Bridge, and the Bridge's speaker as a stream."""

from __future__ import annotations

import asyncio

import numpy as np
import pytest
from conftest import Server
from fake_core import FakeBridge, FakeFactory

from wisesip import PhoneError, PhoneErrorCode
from wisesip._core import BridgeCore, Core, CoreConfig
from wisesip.accounts import Account, Accounts, Mode
from wisesip.phone import Phone

A = Account("1111", "pw", "pbx.test")


def make() -> tuple[Accounts, FakeBridge]:
    bridge = FakeBridge()
    return Accounts(_bridge_factory=bridge.factory, _core_factory=FakeFactory()), bridge


async def test_push_audio_reaches_the_bridge_unchanged_and_stereo_keeps_two_channels() -> None:
    accounts, bridge = make()
    async with accounts:
        mono = np.arange(160, dtype=np.int16)
        accounts.push_audio(mono, 8000)
        stereo = np.arange(320, dtype=np.int16).reshape(160, 2)
        accounts.push_audio(stereo, 48000)
        (_, got_mono, mono_rate), (_, got_stereo, stereo_rate) = bridge.commands
        assert np.array_equal(got_mono, mono) and got_mono.dtype == np.int16
        assert mono_rate == 8000
        assert got_stereo.shape == (160, 2) and np.array_equal(got_stereo, stereo)
        assert stereo_rate == 48000


async def test_push_audio_refuses_what_is_not_int16_mono_or_stereo() -> None:
    accounts, bridge = make()
    async with accounts:
        with pytest.raises(TypeError):
            accounts.push_audio(np.zeros(160, dtype=np.float32), 8000)
        with pytest.raises(ValueError):
            accounts.push_audio(np.zeros((160, 3), dtype=np.int16), 8000)
        assert bridge.commands == []


async def test_the_speaker_stream_yields_the_bridge_audio_and_ends_after_stop() -> None:
    accounts, bridge = make()
    async with accounts:
        speaker = accounts.audio()
        assert accounts.audio() is speaker
        assert bridge.on_audio is not None
        frame = np.full(160, 7, dtype=np.int16)
        bridge.on_audio(frame)
        assert np.array_equal(await asyncio.wait_for(speaker.__anext__(), 2), frame)
    with pytest.raises(StopAsyncIteration):
        await asyncio.wait_for(speaker.__anext__(), 2)


async def test_a_bridged_phones_own_push_audio_is_wrong_state(server: Server) -> None:
    loop = asyncio.get_running_loop()
    bridge = BridgeCore.start(8000, 0, loop, lambda _s: None, lambda _p, _m: None)
    user, password = "m83w", "x"
    registered = asyncio.Event()
    core = Core.start(
        CoreConfig(user, password, server.host, port=server.port, bridge=bridge.handle),
        loop,
        lambda event: registered.set() if event.registration.state.value == "registered" else None,
    )
    try:
        await asyncio.wait_for(registered.wait(), 10)
        with pytest.raises(PhoneError) as refused:
            core.push_audio(np.zeros(160, dtype=np.int16), 8000)
        assert refused.value.code is PhoneErrorCode.WRONG_STATE
    finally:
        await core.stop()
    await bridge.stop()


async def test_a_private_call_puts_non_zero_samples_on_the_speaker_stream(server: Server) -> None:
    near = Account("m83a", "x", server.host, port=server.port)
    async with (
        Accounts(media="synthetic", tone_hz=1000) as accounts,
        Phone("m83b", "x", server.host, port=server.port, media="synthetic", tone_hz=600) as far,
    ):
        await accounts.add(near)
        answering = asyncio.ensure_future(_answer(far))
        call = await asyncio.wait_for(accounts.dial(near, "m83b"), 15)
        await asyncio.wait_for(answering, 5)
        accounts.focus(call)
        deadline = asyncio.get_running_loop().time() + 10
        speaker = accounts.audio()
        while call.mode is not Mode.PRIVATE:
            assert asyncio.get_running_loop().time() < deadline, "the call never became private"
            await asyncio.sleep(0.05)

        async def non_zero() -> np.ndarray:
            async for frame in speaker:
                if frame.any():
                    return frame
            raise AssertionError("the speaker stream ended")

        frame = await asyncio.wait_for(non_zero(), 10)
        assert frame.dtype == np.int16 and len(frame) == 160


async def _answer(phone: Phone) -> None:
    async for call in phone.incoming():
        call.answer()
        await asyncio.wait_for(call.connected(), 5)
        return
