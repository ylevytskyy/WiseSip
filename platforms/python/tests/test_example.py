"""The example bot and the wheel: what a customer installs and runs."""

from __future__ import annotations

import asyncio
import importlib.util
import os
import subprocess
import sys
import time
import zipfile
from pathlib import Path

import numpy as np
import pytest
from conftest import Server
from fake_core import FakeCore, end

from wisesip import Call, CallEndKind, CallFailed, CallState, Direction, Phone
from wisesip._core import CallSnapshot

PROJECT = Path(__file__).resolve().parents[1]
BOT = PROJECT / "examples" / "echo-bot" / "echo_bot.py"


def _strongest(samples: np.ndarray, rate: int) -> float:
    spectrum = np.abs(np.fft.rfft(samples.astype(np.float64)))
    return float(np.argmax(spectrum)) * rate / len(samples)


async def test_the_echo_bot_sends_a_440_hz_tone_back_and_logs_one_line_for_the_call(
    server: Server,
) -> None:
    (a_user, a_password), (b_user, b_password) = server.users[:2]
    bot = await asyncio.create_subprocess_exec(
        sys.executable,
        str(BOT),
        b_user,
        b_password,
        server.host,
        "--port",
        str(server.port),
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
    )
    heard: list[np.ndarray] = []
    try:
        async with Phone(a_user, a_password, server.host, port=server.port) as a:
            # The bot registers on its own clock: dial until it answers.
            for _ in range(20):
                try:
                    call = await asyncio.wait_for(a.dial(b_user), 5)
                    break
                except CallFailed:
                    await asyncio.sleep(0.5)
            else:
                raise AssertionError("the bot never answered")

            async def listen() -> None:
                async for frame in call.audio:
                    heard.append(frame)

            listener = asyncio.ensure_future(listen())
            begin = time.monotonic()
            for i in range(100):  # 2 s of 20 ms frames at 8 kHz
                n = np.arange(i * 160, (i + 1) * 160)
                call.send_audio((8000 * np.sin(2 * np.pi * 440 * n / 8000)).astype(np.int16), 8000)
                await asyncio.sleep(max(0.0, begin + (i + 1) * 0.02 - time.monotonic()))
            await asyncio.sleep(0.5)
            call.hang_up()
            await asyncio.wait_for(call.ended(), 5)
            listener.cancel()
    finally:
        bot.terminate()
        raw, _ = await asyncio.wait_for(bot.communicate(), 10)
    output = raw.decode()
    assert heard, "no audio came back from the bot"
    assert abs(_strongest(np.concatenate(heard), 8000) - 440) <= 20
    lines = [line for line in output.splitlines() if line.strip()]
    assert len(lines) == 1, f"the bot's output: {output!r}"


def test_the_wheel_has_the_library_and_a_platform_tag_and_imports_from_a_fresh_environment(
    tmp_path: Path,
) -> None:
    if not (PROJECT / "pyproject.toml").is_file():
        pytest.skip("the source tree is not next to the tests (the container run builds it itself)")
    dist = tmp_path / "dist"
    subprocess.run(
        ["uv", "build", "--wheel", "--project", str(PROJECT), "--out-dir", str(dist)],
        check=True,
        capture_output=True,
        text=True,
    )
    (wheel,) = dist.glob("wisesip-*.whl")
    assert not wheel.name.endswith("-any.whl"), wheel.name
    assert wheel.name.startswith("wisesip-0.0.0-py3-none-"), wheel.name
    with zipfile.ZipFile(wheel) as archive:
        names = archive.namelist()
    assert any(n.startswith("wisesip/_native/libwisesip.") for n in names), names

    env = tmp_path / "env"
    subprocess.run(["uv", "venv", "--quiet", str(env)], check=True)
    python = env / ("Scripts" if sys.platform == "win32" else "bin") / "python"
    subprocess.run(
        ["uv", "pip", "install", "--quiet", "--python", str(python), str(wheel)], check=True
    )
    elsewhere = tmp_path / "elsewhere"
    elsewhere.mkdir()
    shown = subprocess.run(
        [str(python), "-I", "-c", "import wisesip; print(wisesip.__file__)"],
        check=True,
        capture_output=True,
        text=True,
        cwd=elsewhere,
    ).stdout.strip()
    assert Path(shown).resolve().is_relative_to(env.resolve()), shown


async def test_the_echo_bot_keeps_its_log_line_when_frames_buffered_before_the_end_come_after_it(
    capsys: pytest.CaptureFixture[str],
) -> None:
    spec = importlib.util.spec_from_file_location("echo_bot", BOT)
    assert spec is not None and spec.loader is not None
    bot = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(bot)

    def snapshot(state: CallState) -> CallSnapshot:
        finished = state is CallState.ENDED
        return CallSnapshot(
            7, Direction.INCOMING, state, False, False, False, True,
            end(CallEndKind.REMOTE_HANGUP) if finished else None, "sip:1002@fake", "cid",
        )  # fmt: skip

    core = FakeCore(None, asyncio.get_running_loop(), lambda _event: None)  # type: ignore[arg-type]
    call = Call(core, snapshot(CallState.ACTIVE))
    for _ in range(3):
        call._on_audio(np.zeros(160, dtype=np.int16))
    call._apply(snapshot(CallState.ENDED))  # the end arrives, the three frames are still queued
    await asyncio.wait_for(bot.echo(call, 8000), 2)
    assert capsys.readouterr().out == "call from sip:1002@fake: remote_hangup, 0 frames echoed\n"


@pytest.mark.parametrize("kind", [None, "", "proxy"])
def test_a_server_without_a_known_kind_fails_the_session_with_a_message(
    tmp_path: Path, kind: str | None
) -> None:
    """The fixture of conftest.py, run on its own: it must not guess `testproxy`."""
    (tmp_path / "conftest.py").write_text((Path(__file__).parent / "conftest.py").read_text())
    (tmp_path / "test_it.py").write_text("def test_it(server):\n    assert server.kind\n")
    env = {k: v for k, v in os.environ.items() if not k.startswith("WISESIP_TEST_")}
    env["WISESIP_TEST_SERVER"] = "127.0.0.1:9"
    env["WISESIP_TEST_USERS"] = "1:x,2:x"
    if kind is not None:
        env["WISESIP_TEST_SERVER_KIND"] = kind
    done = subprocess.run(
        [sys.executable, "-m", "pytest", "-p", "no:cacheprovider", "-q", str(tmp_path)],
        capture_output=True,
        text=True,
        env=env,
        cwd=tmp_path,
        timeout=60,
        check=False,
    )
    assert done.returncode != 0, done.stdout
    assert "WISESIP_TEST_SERVER_KIND" in done.stdout + done.stderr
    assert "passed" not in done.stdout
