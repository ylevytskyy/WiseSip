"""Received media as Python objects: the streams of a call's audio and pictures."""

from __future__ import annotations

import asyncio
import wave
from collections import deque
from pathlib import Path
from typing import Self

import numpy as np

from . import _abi

AUDIO_QUEUE_FRAMES = 50  # 1 s of 20 ms frames


class AudioStream:
    """The audio of one call: an async iterator of int16 arrays, 20 ms each.

    Keeps at most `AUDIO_QUEUE_FRAMES`; when it is full the oldest frame is dropped and
    `dropped` counts it. It ends when the call has ended and what it still holds was read.
    Meant for one reader."""

    def __init__(self) -> None:
        self._frames: deque[np.ndarray] = deque()
        self._wake = asyncio.Event()
        self._finished = False
        self.dropped = 0

    def put(self, samples: np.ndarray) -> None:
        if self._finished:
            return
        if len(self._frames) >= AUDIO_QUEUE_FRAMES:
            self._frames.popleft()
            self.dropped += 1
        self._frames.append(samples)
        self._wake.set()

    def finish(self) -> None:
        self._finished = True
        self._wake.set()

    def __aiter__(self) -> AudioStream:
        return self

    async def __anext__(self) -> np.ndarray:
        while True:
            if self._frames:
                return self._frames.popleft()
            if self._finished:
                raise StopAsyncIteration
            self._wake.clear()
            await self._wake.wait()


class WavRecorder:
    """Writes received audio to a 16-bit mono WAV file."""

    def __init__(self, path: str | Path, sample_rate: int) -> None:
        self._file = wave.open(str(path), "wb")  # noqa: SIM115 - closed by close()
        self._file.setnchannels(1)
        self._file.setsampwidth(2)
        self._file.setframerate(sample_rate)

    def write(self, samples: np.ndarray) -> None:
        self._file.writeframes(samples.astype("<i2", copy=False).tobytes())

    def close(self) -> None:
        self._file.close()


class _NativeFrame:
    """A frame of the library that this object owns, and releases when nothing uses it any more:
    `VideoFrame.close` only lets go of it, so it waits for no copy that another thread makes,
    and the frame is not freed under that copy."""

    def __init__(self, handle: int) -> None:
        self.handle = handle

    def __del__(self) -> None:
        try:
            _abi.lib.ws_frame_release(self.handle)
        except Exception:  # noqa: BLE001, S110 - at interpreter shutdown there may be nothing left
            pass


class VideoFrame:
    """One received picture, held by the Core until `close()` (or until the object is collected).
    When another thread is in `to_ndarray`, that goes on and the picture is given back after it.

    `width` and `height` stay readable after `close()`; `to_ndarray` then raises ValueError."""

    FORMATS = ("rgb24", "bgra", "i420")

    def __init__(self, handle: int) -> None:
        """Takes over `handle`, a frame the caller has retained and no longer releases."""
        self._frame: _NativeFrame | None = _NativeFrame(handle)
        self.width = int(_abi.lib.ws_frame_width(handle))
        self.height = int(_abi.lib.ws_frame_height(handle))

    @classmethod
    def retain(cls, borrowed: int) -> VideoFrame | None:
        """Keep the frame an `on_video` callback was given beyond the callback."""
        handle = _abi.lib.ws_frame_retain(borrowed)
        return cls(handle) if handle else None

    @property
    def closed(self) -> bool:
        return self._frame is None

    def close(self) -> None:
        self._frame = None

    def __enter__(self) -> Self:
        return self

    def __exit__(self, *_exc: object) -> None:
        self.close()

    def __repr__(self) -> str:
        state = "closed" if self.closed else "open"
        return f"<VideoFrame {self.width}x{self.height} {state}>"

    def to_ndarray(self, format: str) -> np.ndarray:
        """`"rgb24"` (HxWx3), `"bgra"` (HxWx4) or `"i420"` (one flat array: Y, U, V planes)."""
        if format not in self.FORMATS:
            raise ValueError(f"format is one of {self.FORMATS}, not {format!r}")
        w, h = self.width, self.height
        if format == "i420":
            stride = w + (w & 1)  # the chroma rows are half of it
            out = np.empty(stride * h + 2 * (stride // 2) * ((h + 1) // 2), dtype=np.uint8)
            native, stride_bytes = _abi.WS_PIXEL_I420, stride
        else:
            out = np.empty((h, w, 4), dtype=np.uint8)
            native = _abi.WS_PIXEL_BGRA if format == "bgra" else _abi.WS_PIXEL_RGBA
            stride_bytes = 4 * w
        frame = self._frame  # keeps it while it is copied
        if frame is None:
            raise ValueError("this VideoFrame is closed")
        status = _abi.lib.ws_frame_copy(
            frame.handle, native, out.ctypes.data, out.nbytes, stride_bytes
        )
        if status != _abi.WS_OK:
            text = _abi.lib.ws_status_text(status).decode("utf-8", "replace")
            raise RuntimeError(f"ws_frame_copy answered status {status}: {text}")
        return np.ascontiguousarray(out[..., :3]) if format == "rgb24" else out


class VideoStream:
    """The pictures of one call: an async iterator that keeps only the newest.

    A picture nobody took is closed when the next arrives and when the call ends; a picture
    the reader took is the reader's to close. Meant for one reader."""

    def __init__(self) -> None:
        self._pending: VideoFrame | None = None
        self._wake = asyncio.Event()
        self._finished = False

    def put(self, frame: VideoFrame) -> None:
        if self._finished:
            frame.close()
            return
        if self._pending is not None:
            self._pending.close()
        self._pending = frame
        self._wake.set()

    def finish(self) -> None:
        self._finished = True
        pending, self._pending = self._pending, None
        if pending is not None:
            pending.close()
        self._wake.set()

    def __aiter__(self) -> VideoStream:
        return self

    async def __anext__(self) -> VideoFrame:
        while True:
            frame, self._pending = self._pending, None
            if frame is not None:
                return frame
            if self._finished:
                raise StopAsyncIteration
            self._wake.clear()
            await self._wake.wait()
