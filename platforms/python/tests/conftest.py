"""Shared fixtures: the server the tests talk to."""

from __future__ import annotations

import os
import subprocess
from collections.abc import Iterator
from pathlib import Path
from typing import NamedTuple

import pytest

ROOT = Path(__file__).resolve().parents[3]
SERVER_KINDS = ("testproxy", "pbx")


class Server(NamedTuple):
    host: str
    port: int
    kind: str
    users: list[tuple[str, str]]


def _users(text: str) -> list[tuple[str, str]]:
    return [tuple(pair.split(":", 1)) for pair in text.split(",") if pair]  # type: ignore[misc]


@pytest.fixture(scope="session")
def server() -> Iterator[Server]:
    """(host, port, kind, users): from the WISESIP_TEST_* variables, else a test proxy; a set server needs a known kind."""
    address = os.environ.get("WISESIP_TEST_SERVER")
    if address:
        host, _, port = address.rpartition(":")
        kind = os.environ.get("WISESIP_TEST_SERVER_KIND", "")
        if kind not in SERVER_KINDS:
            pytest.exit(
                f"WISESIP_TEST_SERVER_KIND is {kind!r}: with WISESIP_TEST_SERVER set it must be "
                f"one of {', '.join(SERVER_KINDS)}",
                returncode=2,
            )
        users = _users(os.environ.get("WISESIP_TEST_USERS", ""))
        yield Server(host, int(port), kind, users)
        return
    binary = ROOT / "target" / "release" / "wisesip-testproxy"
    proc = subprocess.Popen(
        [str(binary), "--port", "0"], stdout=subprocess.PIPE, text=True, cwd=ROOT
    )
    try:
        assert proc.stdout is not None
        line = proc.stdout.readline().split()
        assert line[:1] == ["LISTENING"], f"test proxy said {line!r}"
        yield Server(
            "127.0.0.1", int(line[1]), "testproxy", [(str(user), "x") for user in range(2001, 2005)]
        )
    finally:
        proc.terminate()
        try:
            proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait()
