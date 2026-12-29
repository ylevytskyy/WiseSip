"""One call."""

from __future__ import annotations

import asyncio
import enum
import time
import wave
from pathlib import Path
from typing import TYPE_CHECKING

import numpy as np

from ._core import CallSnapshot, Change, CoreLike, Stream
from .media import AudioStream, VideoFrame, VideoStream, WavRecorder
from .types import (
    CallEnd,
    CallFailed,
    CallState,
    CallStats,
    Direction,
    MediaPath,
    PhoneError,
    PhoneErrorCode,
)

if TYPE_CHECKING:
    from .phone import Account


class Mode(enum.StrEnum):
    """What the Bridge does with a call's audio: nothing yet (IDLE), the call is on hold (HELD),
    it is the one the user talks to alone (PRIVATE), or it is mixed with the other merged calls."""

    IDLE = "idle"
    HELD = "held"
    PRIVATE = "private"
    MERGED = "merged"


_PATH = {
    Change.ICE_INTERRUPTED: MediaPath.INTERRUPTED,
    Change.ICE_FAILED: MediaPath.FAILED,
    Change.ICE_RESTORED: MediaPath.NORMAL,
}


class Call:
    def __init__(
        self,
        core: CoreLike,
        snapshot: CallSnapshot,
        *,
        media: str = "feed",
        playback_rate: int = 8000,
        account: Account | None = None,
    ) -> None:
        self._core = core
        self.account = account
        self.mode = Mode.IDLE
        self._media = media
        self._playback_rate = playback_rate or 8000
        self._recorder: WavRecorder | None = None
        self._audio = AudioStream()
        self._video = VideoStream()
        self.id = snapshot.id
        self.direction: Direction = snapshot.direction
        self.remote = snapshot.remote
        self.sip_call_id = snapshot.sip_call_id
        self.state: CallState = snapshot.state
        self.end: CallEnd | None = None
        self.video = snapshot.video
        self.held = snapshot.held
        self.remote_held = snapshot.remote_held
        # the way of each stream through the network; they say something only in a call with ICE
        self.audio_path = MediaPath.NORMAL
        self.video_path = MediaPath.NORMAL
        self._answered = False
        self._settled = asyncio.Event()  # answered or ended, whichever came first
        self._over = asyncio.Event()
        self._apply(snapshot)

    def _apply(
        self, snapshot: CallSnapshot, change: Change | None = None, stream: Stream | None = None
    ) -> None:
        """Take what an event says the call is now. No snapshot has the ways of the streams: each
        stays as it was until an ICE_* change names its stream."""
        if change in _PATH and stream is Stream.AUDIO:
            self.audio_path = _PATH[change]
        if change in _PATH and stream is Stream.VIDEO:
            self.video_path = _PATH[change]
        self.remote = snapshot.remote or self.remote
        self.sip_call_id = snapshot.sip_call_id or self.sip_call_id
        self.state = snapshot.state
        self.video = snapshot.video
        self.held = snapshot.held
        self.remote_held = snapshot.remote_held
        if snapshot.state is CallState.ACTIVE or snapshot.answered:
            self._answered = True
            self._settled.set()
        if snapshot.state is CallState.ENDED:
            self.end = snapshot.end
            self._settled.set()
            if self._recorder is not None:
                self._recorder.close()
                self._recorder = None
            self._over.set()
            self._audio.finish()
            self._video.finish()

    def _on_audio(self, samples: np.ndarray) -> None:
        if self._recorder is not None:
            self._recorder.write(samples)
        self._audio.put(samples)

    def _on_video(self, frame: VideoFrame) -> None:
        self._video.put(frame)

    def __repr__(self) -> str:
        return f"<Call {self.id} {self.direction.value} {self.state.value} {self.remote}>"

    def answer(self, *, video: bool = False) -> None:
        self._core.answer(self.id, video)

    def decline(self) -> None:
        self._core.decline(self.id)

    def hang_up(self) -> None:
        self._core.hang_up(self.id)

    def hold(self) -> None:
        self._core.hold(self.id)

    def resume(self) -> None:
        self._core.resume(self.id)

    def send_dtmf(self, digits: str) -> None:
        self._core.send_dtmf(self.id, digits)

    @property
    def audio(self) -> AudioStream:
        """The received audio: int16 arrays of 20 ms at the phone's `playback_rate`."""
        return self._audio

    @property
    def audio_dropped(self) -> int:
        """Audio frames dropped because nobody read them."""
        return self._audio.dropped

    @property
    def video_frames(self) -> VideoStream:
        """The received pictures, newest only; the reader closes each `VideoFrame`."""
        return self._video

    def _require_feed(self) -> None:
        if self.state is CallState.ENDED or self._media != "feed":
            raise PhoneError(PhoneErrorCode.WRONG_STATE)

    def send_audio(self, samples: np.ndarray, sample_rate: int) -> None:
        """Send int16 samples, mono (N) or stereo (Nx2), at 8000, 16000, 44100 or 48000 Hz. May be
        called from any thread: it waits for no command and no other push."""
        array = np.asarray(samples)
        if array.dtype != np.int16:
            raise TypeError(f"send_audio takes int16 samples, not {array.dtype}")
        if array.ndim not in (1, 2) or (array.ndim == 2 and array.shape[1] != 2):
            raise ValueError(f"send_audio takes shape (N) or (N, 2), not {array.shape}")
        self._require_feed()
        if len(array):
            self._core.push_audio(np.ascontiguousarray(array), int(sample_rate))

    def send_video(self, picture: np.ndarray) -> None:
        """Send one picture: uint8, HxWx3 (RGB) or HxWx4 (RGBA). May be called from any thread: it
        waits for no command and no other push, and none of them waits for it."""
        array = np.asarray(picture)
        if array.dtype != np.uint8:
            raise TypeError(f"send_video takes uint8 pixels, not {array.dtype}")
        if array.ndim != 3 or array.shape[2] not in (3, 4):
            raise ValueError(f"send_video takes shape (H, W, 3) or (H, W, 4), not {array.shape}")
        self._require_feed()
        if array.shape[2] == 3:
            rgba = np.empty((*array.shape[:2], 4), dtype=np.uint8)
            rgba[..., :3] = array
            rgba[..., 3] = 255
        else:
            rgba = np.ascontiguousarray(array)
        self._core.push_video(rgba)

    async def play(self, wav_path: str | Path) -> None:
        """Send a 16-bit WAV file (mono or stereo) in real time; returns at the end of the file
        or of the call."""
        with wave.open(str(wav_path), "rb") as wav:
            channels, width, rate = wav.getnchannels(), wav.getsampwidth(), wav.getframerate()
            if width != 2 or channels not in (1, 2):
                raise ValueError(
                    f"play takes 16-bit mono or stereo WAV, not {width * 8}-bit x{channels}"
                )
            piece = max(rate // 50, 1)  # 20 ms
            begin, sent = time.monotonic(), 0
            while not self._over.is_set():
                raw = wav.readframes(piece)
                if not raw:
                    return
                pcm = np.frombuffer(raw, dtype="<i2").astype(np.int16)
                try:
                    self.send_audio(pcm.reshape(-1, 2) if channels == 2 else pcm, rate)
                except PhoneError as error:
                    # the call ended between the check and the push, or the phone stopped (the
                    # Core takes its handle away before it delivers the call's end)
                    if self._over.is_set() or error.code is PhoneErrorCode.STOPPED:
                        return
                    raise
                sent += 1
                await asyncio.sleep(max(0.0, begin + sent * 0.02 - time.monotonic()))

    def record(self, wav_path: str | Path) -> None:
        """Write the received audio to a 16-bit mono WAV file until the call ends."""
        if self._over.is_set():
            raise PhoneError(PhoneErrorCode.WRONG_STATE)
        if self._recorder is not None:
            raise PhoneError(PhoneErrorCode.BUSY)
        self._recorder = WavRecorder(wav_path, self._playback_rate)

    async def stats(self) -> CallStats | None:
        """The counters of an answered call; None when there are none to give."""
        try:
            return self._core.stats(self.id)
        except PhoneError:
            return None

    async def connected(self) -> None:
        """Returns once the call is answered; raises CallFailed when it ends first."""
        await self._settled.wait()
        if not self._answered:
            assert self.end is not None
            raise CallFailed(self.end)

    async def ended(self) -> CallEnd:
        """The end of the call; returns at once when the call is already over."""
        await self._over.wait()
        assert self.end is not None
        return self.end
