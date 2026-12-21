"""The binding agrees with the header: layout, constants, status texts, a missing library."""

from __future__ import annotations

import asyncio
import ctypes
import os
import subprocess
import sys
from pathlib import Path

import pytest
from conftest import Server

from wisesip import PhoneError, PhoneErrorCode, Registration, RegistrationState, _abi
from wisesip._core import BridgeCore, Core, CoreConfig, CoreEvent, _check

LAYOUT = Path(__file__).resolve().parents[3] / "target" / "abi-layout.txt"


def test_layout_and_constants_match_the_header() -> None:
    lines = [line for line in LAYOUT.read_text().splitlines() if line]
    assert lines, "run scripts/abi-layout.sh first"
    problems = []
    for line in lines:
        name, _, value = line.partition("=")
        expected = int(value)
        if name.endswith(".size"):
            struct = getattr(_abi, name[: -len(".size")], None)
            actual = None if struct is None else ctypes.sizeof(struct)
        elif "." in name:
            struct_name, field = name.split(".")
            struct = getattr(_abi, struct_name, None)
            actual = getattr(struct, field).offset if struct and hasattr(struct, field) else None
        else:
            actual = getattr(_abi, name, None)
        if actual != expected:
            problems.append(f"{name}: header {expected}, python {actual}")
    assert not problems, "\n".join(problems)

    # no counterpart without a line: every struct field and every WS_ constant is in the file
    named = {line.partition("=")[0] for line in lines}
    extra = []
    for attr in dir(_abi):
        obj = getattr(_abi, attr)
        if attr.startswith("Ws") and isinstance(obj, type) and issubclass(obj, ctypes.Structure):
            if f"{attr}.size" not in named:
                extra.append(attr)
            extra += [f"{attr}.{f[0]}" for f in obj._fields_ if f"{attr}.{f[0]}" not in named]
        elif attr.startswith("WS_") and attr not in named:
            extra.append(attr)
    assert not extra, f"in _abi.py but not in the header's layout: {extra}"


@pytest.mark.parametrize(
    "kind",
    [_abi.WS_EVENT_MESSAGE_SENT, _abi.WS_EVENT_MESSAGE_FAILED, _abi.WS_EVENT_MESSAGE_RECEIVED],
)
def test_message_events_are_ignored_not_a_crash(kind: int) -> None:
    core = Core.__new__(Core)
    core._last_registration = Registration(RegistrationState.REGISTERING)
    registration = _abi.WsRegistration(state=_abi.WS_REG_REGISTERED)
    event = _abi.WsEvent(
        struct_size=ctypes.sizeof(_abi.WsEvent),
        kind=kind,
        registration=ctypes.pointer(registration),
        message_id=7,
        message_status=200,
    )
    assert core._convert(event) is None


def test_status_text_is_distinct_for_eleven_statuses() -> None:
    texts = [_abi.lib.ws_status_text(n).decode() for n in range(11)]
    assert all(texts)
    assert len(set(texts)) == 11


def test_bridge_core_starts_and_stops_and_the_new_statuses_are_errors() -> None:
    async def run() -> None:
        bridge = BridgeCore.start(8000, 1000, asyncio.get_running_loop(), lambda _s: None, _ignore)
        assert bridge.handle
        await bridge.stop()
        with pytest.raises(PhoneError) as merged:
            _check(_abi.WS_ERR_MERGED)
        assert merged.value.code is PhoneErrorCode.MERGED
        with pytest.raises(PhoneError) as not_merged:
            _check(_abi.WS_ERR_NOT_MERGED)
        assert not_merged.value.code is PhoneErrorCode.NOT_MERGED

    asyncio.run(run())


def _ignore(*_args: object) -> None:
    return None


async def test_a_phone_started_with_the_bridge_registers_and_the_bridge_waits_for_its_stop(
    server: Server,
) -> None:
    loop = asyncio.get_running_loop()
    registered = asyncio.Event()

    def on_event(event: CoreEvent) -> None:
        if event.registration.state is RegistrationState.REGISTERED:
            registered.set()

    bridge = BridgeCore.start(8000, 1000, loop, lambda _s: None, _ignore)
    user, password = server.users[0]
    config = CoreConfig(
        user, password, server.host, port=server.port, tone_hz=1000, bridge=bridge.handle
    )
    core = Core.start(config, loop, on_event)
    assert core.handle
    try:
        await asyncio.wait_for(registered.wait(), 10)
        with pytest.raises(PhoneError) as refused:
            await bridge.stop()
        assert refused.value.code is PhoneErrorCode.WRONG_STATE
    finally:
        await core.stop()
    await bridge.stop()


def test_missing_library_is_an_import_error_naming_the_path(tmp_path: Path) -> None:
    missing = tmp_path / "nowhere" / "libwisesip.dylib"
    env = {**os.environ, "WISESIP_LIBRARY": str(missing)}
    result = subprocess.run(
        [sys.executable, "-c", "import wisesip._abi"],
        check=False,
        env=env,
        capture_output=True,
        text=True,
    )
    assert result.returncode != 0
    assert "ImportError" in result.stderr
    assert str(missing) in result.stderr


@pytest.mark.parametrize("missing", ["ws_bridge_hold", "ws_callbacks_close"])
def test_a_library_without_one_function_is_an_import_error_naming_it(missing: str) -> None:
    class Stub:
        """The real library minus one function (an older or newer release than the package)."""

        def __getattr__(self, name: str):  # type: ignore[no-untyped-def]
            if name == missing:
                raise AttributeError(name)
            return getattr(_abi.lib, name)

    with pytest.raises(ImportError) as raised:
        _abi._declare(Stub())  # type: ignore[arg-type]
    assert missing in str(raised.value)
    assert "same release" in str(raised.value)
