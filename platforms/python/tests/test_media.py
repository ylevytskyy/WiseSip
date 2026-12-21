"""Media as numpy arrays: audio and pictures through two phones on the test server."""

from __future__ import annotations

import asyncio
import gc
import resource
import sys
import threading
import time
import wave
from collections.abc import AsyncIterator, Awaitable, Callable
from contextlib import asynccontextmanager
from pathlib import Path

import numpy as np
import pytest
from conftest import Server

from wisesip import Call, Phone, PhoneError, PhoneErrorCode, _abi


def _phone(server: Server, index: int, **options: object) -> Phone:
    user, password = server.users[index]
    return Phone(user, password, server.host, port=server.port, **options)  # type: ignore[arg-type]


@asynccontextmanager
async def _connected(
    server: Server,
    *,
    video: bool = True,
    a_options: dict[str, object] | None = None,
    b_options: dict[str, object] | None = None,
) -> AsyncIterator[tuple[Call, Call]]:
    """A calls B and B answers; yields (A's call, B's call). Both phones are stopped at the end."""
    async with (
        _phone(server, 0, **{"media": "feed", **(a_options or {})}) as a,
        _phone(server, 1, **{"media": "feed", **(b_options or {})}) as b,
    ):

        async def answer_first() -> Call:
            async for call in b.incoming():
                call.answer(video=video)
                return call
            raise AssertionError("the phone stopped before a call came")

        answering = asyncio.ensure_future(answer_first())
        a_call = await asyncio.wait_for(a.dial(server.users[1][0], video=video), 15)
        b_call = await asyncio.wait_for(answering, 5)
        await asyncio.wait_for(b_call.connected(), 5)
        yield a_call, b_call


def _sine(freq: float, rate: int, start: int, count: int, channels: int = 1) -> np.ndarray:
    """`count` samples of a sine from sample number `start`, int16, mono or interleaved."""
    n = np.arange(start, start + count)
    mono = (8000 * np.sin(2 * np.pi * freq * n / rate)).astype(np.int16)
    return mono if channels == 1 else np.stack([mono] * channels, axis=1)


async def _paced(count: int, period: float, step: Callable[[int], Awaitable[None] | None]) -> None:
    """Run `step(i)` for i in range(count), one per `period` seconds, on an absolute schedule."""
    begin = time.monotonic()
    for i in range(count):
        result = step(i)
        if result is not None:
            await result
        await asyncio.sleep(max(0.0, begin + (i + 1) * period - time.monotonic()))


def _strongest(samples: np.ndarray, rate: int) -> float:
    spectrum = np.abs(np.fft.rfft(samples.astype(np.float64)))
    return float(np.argmax(spectrum)) * rate / len(samples)


async def _read_all(stream: AsyncIterator[np.ndarray], into: list[np.ndarray]) -> None:
    async for item in stream:
        into.append(item)


async def test_a_48k_stereo_sine_arrives_as_320_sample_frames_with_the_same_pitch(
    server: Server,
) -> None:
    async with _connected(server, b_options={"playback_rate": 16000}) as (a_call, b_call):
        arrays: list[np.ndarray] = []
        reader = asyncio.ensure_future(_read_all(b_call.audio, arrays))
        await _paced(
            100, 0.02, lambda i: a_call.send_audio(_sine(440, 48000, i * 960, 960, 2), 48000)
        )
        await asyncio.sleep(0.4)
        reader.cancel()
    assert arrays, "B's call.audio gave nothing"
    assert all(a.dtype == np.int16 and a.shape == (320,) for a in arrays)
    joined = np.concatenate(arrays)
    assert abs(_strongest(joined, 16000) - 440) <= 20


async def test_a_red_1280x720_picture_arrives_as_640x480_and_red(server: Server) -> None:
    red = np.zeros((720, 1280, 3), dtype=np.uint8)
    red[..., 0] = 255
    async with _connected(server) as (a_call, b_call):
        sender = asyncio.ensure_future(_paced(30, 1 / 15, lambda _i: a_call.send_video(red)))
        frames = []
        try:
            async with asyncio.timeout(10):
                async for frame in b_call.video_frames:
                    frames.append(frame)
                    if len(frames) >= 8:
                        break
        except TimeoutError:
            pass
        await sender
    assert len(frames) >= 8, f"only {len(frames)} pictures arrived"
    frame = frames[-1]
    assert (frame.width, frame.height) == (640, 480)
    rgb = frame.to_ndarray("rgb24")
    assert rgb.shape == (480, 640, 3) and rgb.dtype == np.uint8
    mean = rgb.reshape(-1, 3).mean(axis=0)
    assert mean[0] > 150 and mean[1] < 100 and mean[2] < 100, mean
    for frame in frames:
        frame.close()


def _write_wav(path: Path, samples: np.ndarray, rate: int) -> None:
    with wave.open(str(path), "wb") as out:
        out.setnchannels(1)
        out.setsampwidth(2)
        out.setframerate(rate)
        out.writeframes(samples.tobytes())


async def test_play_sends_a_wav_in_real_time_and_record_writes_what_the_far_end_heard(
    server: Server, tmp_path: Path
) -> None:
    tone, heard = tmp_path / "tone.wav", tmp_path / "heard.wav"
    _write_wav(tone, _sine(440, 16000, 0, 16000), 16000)
    async with _connected(server, video=False) as (a_call, b_call):
        b_call.record(heard)
        started = time.monotonic()
        await asyncio.wait_for(a_call.play(tone), 10)
        took = time.monotonic() - started
        a_call.hang_up()
        await asyncio.wait_for(b_call.ended(), 5)
    assert 0.9 <= took <= 1.5, f"play of a 1 s file took {took:.2f} s"
    with wave.open(str(heard), "rb") as wav:
        assert (wav.getnchannels(), wav.getsampwidth(), wav.getframerate()) == (1, 2, 8000)
        seconds = wav.getnframes() / wav.getframerate()
        pcm = np.frombuffer(wav.readframes(wav.getnframes()), dtype=np.int16)
    assert 0.9 <= seconds <= 3, f"the recording is {seconds:.2f} s long"
    assert abs(_strongest(pcm, 8000) - 440) <= 20


class _CountingLib:
    """The library, counting the frames kept and the frames given back."""

    def __init__(self, real: object) -> None:
        self._real = real
        self._lock = threading.Lock()
        self.retained = 0
        self.released = 0

    def __getattr__(self, name: str) -> object:
        return getattr(self._real, name)

    def ws_frame_retain(self, frame: int) -> int | None:
        kept = self._real.ws_frame_retain(frame)  # type: ignore[attr-defined]
        if kept:
            with self._lock:
                self.retained += 1
        return kept

    def ws_frame_release(self, frame: int) -> None:
        self._real.ws_frame_release(frame)  # type: ignore[attr-defined]
        if frame:
            with self._lock:
                self.released += 1

    @property
    def outstanding(self) -> int:
        return self.retained - self.released


@pytest.fixture
def frames_counted(monkeypatch: pytest.MonkeyPatch) -> _CountingLib:
    counting = _CountingLib(_abi.lib)
    monkeypatch.setattr(_abi, "lib", counting)
    return counting


def _peak_rss_mb() -> float:
    peak = resource.getrusage(resource.RUSAGE_SELF).ru_maxrss
    return peak / (1024 * 1024 if sys.platform == "darwin" else 1024)  # bytes there, KB here


async def test_audio_nobody_reads_is_dropped_oldest_first_and_costs_no_memory(
    server: Server,
) -> None:
    async with _connected(server, video=False) as (a_call, b_call):
        before = _peak_rss_mb()
        await _paced(150, 0.02, lambda i: a_call.send_audio(_sine(440, 8000, i * 160, 160), 8000))
        await asyncio.sleep(0.3)
        grown = _peak_rss_mb() - before
        queued = len(b_call.audio._frames)
        dropped = b_call.audio_dropped
    assert dropped > 0, "nothing was dropped although nobody read"
    assert queued <= 50, f"{queued} audio frames are held"
    assert grown <= 20, f"the process grew by {grown:.1f} MB"


async def test_pictures_nobody_takes_are_closed_when_the_next_arrives(
    server: Server, frames_counted: _CountingLib
) -> None:
    red = np.zeros((720, 1280, 3), dtype=np.uint8)
    red[..., 0] = 255
    async with _connected(server) as (a_call, b_call):
        await _paced(45, 1 / 15, lambda _i: a_call.send_video(red))
        await asyncio.sleep(0.3)
        outstanding = frames_counted.outstanding
        assert frames_counted.retained > 10, "B hardly saw a picture"
        assert b_call.video_frames._pending is not None
    assert outstanding <= 2, f"{outstanding} pictures are held although nobody took them"
    await asyncio.sleep(0.2)  # the phones are stopped: the call ended, its last picture is closed
    gc.collect()
    assert frames_counted.outstanding == 0


async def test_what_send_audio_and_send_video_refuse(server: Server) -> None:
    async with _connected(server) as (a_call, _b_call):
        with pytest.raises(TypeError):
            a_call.send_audio(np.zeros(160, dtype=np.float32), 8000)
        with pytest.raises(TypeError):
            a_call.send_video(np.zeros((480, 640, 3), dtype=np.float32))
        with pytest.raises(ValueError):
            a_call.send_audio(np.zeros((160, 3), dtype=np.int16), 8000)
        with pytest.raises(ValueError):
            a_call.send_video(np.zeros((480, 640), dtype=np.uint8))
        with pytest.raises(PhoneError) as rate:  # the Core takes no 22050 Hz
            a_call.send_audio(np.zeros(160, dtype=np.int16), 22050)
        assert rate.value.code is PhoneErrorCode.UNSUPPORTED
        with pytest.raises(PhoneError) as small:  # a picture of 15 pixels across
            a_call.send_video(np.zeros((16, 15, 3), dtype=np.uint8))
        assert small.value.code is PhoneErrorCode.UNSUPPORTED
    async with _connected(server, a_options={"media": "synthetic"}) as (a_call, _b_call):
        with pytest.raises(PhoneError) as audio:
            a_call.send_audio(np.zeros(160, dtype=np.int16), 8000)
        assert audio.value.code is PhoneErrorCode.WRONG_STATE
        with pytest.raises(PhoneError) as video:
            a_call.send_video(np.zeros((480, 640, 3), dtype=np.uint8))
        assert video.value.code is PhoneErrorCode.WRONG_STATE


async def test_a_closed_frame_cannot_be_read_and_both_iterators_end_with_the_call(
    server: Server, frames_counted: _CountingLib
) -> None:
    grey = np.full((480, 640, 3), 128, dtype=np.uint8)
    async with _connected(server) as (a_call, b_call):
        sender = asyncio.ensure_future(_paced(30, 1 / 15, lambda _i: a_call.send_video(grey)))
        async with asyncio.timeout(10):
            frame = await anext(b_call.video_frames)
        assert frame.to_ndarray("bgra").shape == (480, 640, 4)
        assert frame.to_ndarray("i420").shape == (640 * 480 * 3 // 2,)
        frame.close()
        frame.close()  # closing again does nothing
        with pytest.raises(ValueError):
            frame.to_ndarray("rgb24")
        await sender
        a_call.hang_up()
        await asyncio.wait_for(b_call.ended(), 5)
        async with asyncio.timeout(5):
            async for _ in b_call.audio:
                pass
            async for late in b_call.video_frames:
                late.close()
            with pytest.raises(StopAsyncIteration):
                await anext(b_call.audio)
            with pytest.raises(StopAsyncIteration):
                await anext(b_call.video_frames)
    await asyncio.sleep(0.2)
    gc.collect()
    assert frames_counted.retained > 0, "no picture was ever kept"
    assert frames_counted.outstanding == 0, "some pictures were never given back"


@pytest.mark.parametrize(
    ("media", "loud_audio", "pictures"), [("synthetic", True, True), ("silence", False, False)]
)
async def test_media_synthetic_sends_tone_and_pictures_and_silence_sends_neither(
    server: Server, media: str, loud_audio: bool, pictures: bool
) -> None:
    async with _connected(server, a_options={"media": media}) as (_a_call, b_call):
        arrays: list[np.ndarray] = []
        frames = []

        async def take_pictures() -> None:
            async for frame in b_call.video_frames:
                frames.append(frame.to_ndarray("rgb24"))
                frame.close()

        tasks = [
            asyncio.ensure_future(_read_all(b_call.audio, arrays)),
            asyncio.ensure_future(take_pictures()),
        ]
        await asyncio.sleep(2)
        for task in tasks:
            task.cancel()
    assert len(arrays) > 20, f"{len(arrays)} audio frames arrived"
    heard = np.concatenate(arrays)
    assert (int(np.abs(heard).max()) > 1000) == loud_audio
    if loud_audio:
        assert abs(_strongest(heard, 8000) - 440) <= 20
    assert (len(frames) > 0) == pictures, f"{len(frames)} pictures arrived"
