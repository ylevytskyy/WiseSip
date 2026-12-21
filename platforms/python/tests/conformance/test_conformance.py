"""The conformance suite played through the public API of the package, on the server of the
environment (WISESIP_TEST_*) or on a test proxy the `server` fixture starts."""

from __future__ import annotations

import json
import time
from pathlib import Path

import numpy as np
import pytest
from conftest import ROOT, Server
from runner import (
    TONE_ABSENT,
    TONE_PRESENT,
    Outcome,
    check_server_kind,
    goertzel,
    report,
    run_dir,
    run_is_good,
)
from runner import Server as RunServer

SCENARIOS = ROOT / "conformance" / "scenarios"
BRIDGE = ROOT / "conformance" / "bridge"


def _server(server: Server) -> RunServer:
    return RunServer(server.host, server.port, server.kind, list(server.users))


def _play(tmp_path: Path, server: Server, *scenarios: dict) -> list[tuple[str, Outcome]]:
    """Write the scenarios as 01.json, 02.json, ... and play them."""
    for number, scenario in enumerate(scenarios, 1):
        (tmp_path / f"{number:02d}.json").write_text(json.dumps(scenario))
    return run_dir(tmp_path, _server(server))


def _only_fail(results: list[tuple[str, Outcome]]) -> str:
    assert len(results) == 1, results
    assert results[0][1].status == "FAIL", results
    return results[0][1].reason


def test_every_scenario_passes_on_the_server_of_the_environment(server: Server) -> None:
    results = run_dir(SCENARIOS, _server(server)) + run_dir(BRIDGE, _server(server))
    assert len(results) == 15, "the thirteen scenarios of the first set, then the two of the Bridge"
    assert results[-1][0].startswith("15-"), results[-1]
    report(results)
    assert run_is_good(results), "a scenario failed, or none passed"


def test_a_scenario_with_an_unknown_do_fails_naming_it(server: Server, tmp_path: Path) -> None:
    results = _play(
        tmp_path,
        server,
        {
            "name": "u",
            "servers": ["testproxy", "pbx"],
            "steps": [{"do": "frobnicate", "phone": "a"}],
        },
    )
    why = _only_fail(results)
    assert "frobnicate" in why and "step 1" in why, why


def test_an_expectation_that_cannot_come_true_fails_with_its_step_number_in_time(
    server: Server, tmp_path: Path
) -> None:
    impossible = {"expect": "call", "phone": "a", "state": "active", "within_ms": 300}
    both = ["testproxy", "pbx"]
    # No phone has a call: the failure comes from the deadline of the step alone.
    begin = time.monotonic()
    why = _only_fail(_play(tmp_path, server, {"name": "i", "servers": both, "steps": [impossible]}))
    elapsed = time.monotonic() - begin
    assert "step 1" in why and "300 ms" in why, why
    assert elapsed < 1.0, f"the failure took {elapsed:.2f} s"
    # With a registered phone the step number is the third.
    steps = [
        {"do": "start", "phone": "a"},
        {"expect": "registration", "phone": "a", "state": "registered"},
        impossible,
    ]
    other = tmp_path / "second"
    other.mkdir()
    why = _only_fail(_play(other, server, {"name": "i", "servers": both, "steps": steps}))
    assert "step 3" in why, why


def _end_scenario(end: object, servers: list[str]) -> dict:
    """Phone a dials a target the server does not know (the call ends `not_found` on both
    servers) and expects that end."""
    return {
        "name": "end",
        "servers": servers,
        "steps": [
            {"do": "start", "phone": "a"},
            {"expect": "registration", "phone": "a", "state": "registered"},
            {"do": "dial", "phone": "a", "target": "1999", "video": False},
            {"expect": "call", "phone": "a", "state": "ended", "end": end, "within_ms": 5000},
        ],
    }


def test_an_end_object_picks_the_list_of_the_runs_kind(server: Server, tmp_path: Path) -> None:
    kind = server.kind
    other = "pbx" if kind == "testproxy" else "testproxy"
    both = ["testproxy", "pbx"]
    good = tmp_path / "good"
    good.mkdir()
    results = _play(good, server, _end_scenario({kind: ["not_found"], other: ["busy"]}, both))
    assert [r[1].status for r in results] == ["PASS"], results
    # The end fits only the other kind's list: the scenario fails.
    bad = tmp_path / "bad"
    bad.mkdir()
    results = _play(bad, server, _end_scenario({kind: ["busy"], other: ["not_found"]}, both))
    why = _only_fail(results)
    assert "not_found" in why and "step 4" in why, why


@pytest.mark.parametrize(
    ("servers", "end", "wants"),
    [
        (["testproxy", "pbx"], {"testproxy": ["declined"]}, "pbx"),
        (["pbx"], {"testproxy": ["declined"]}, "pbx"),
        (
            ["testproxy", "pbx"],
            {"testproxy": ["declined"], "pbx": ["rejected"], "asterisk": ["busy"]},
            "asterisk",
        ),
        (["testproxy", "pbx"], {"testproxy": "declined", "pbx": ["rejected"]}, "testproxy"),
        (["testproxy", "pbx"], {"testproxy": [1], "pbx": ["rejected"]}, "testproxy"),
        (["testproxy", "pbx"], {"testproxy": ["nonsense"], "pbx": ["rejected"]}, "nonsense"),
        (["testproxy", "pbx"], {}, "testproxy"),
        (["testproxy"], "busy", "end"),
    ],
)
def test_a_malformed_end_is_refused_before_anything_is_played(
    server: Server, tmp_path: Path, servers: list[str], end: object, wants: str
) -> None:
    # The scenario never starts a phone, so a refusal can only come from the parse.
    scenario = {
        "name": "m",
        "servers": servers,
        "steps": [{"expect": "call", "phone": "a", "state": "ended", "end": end, "within_ms": 50}],
    }
    why = _only_fail(_play(tmp_path, server, scenario))
    assert wants in why and "step 1" in why and "not met" not in why, why


def test_an_end_object_with_a_kind_twice_is_refused(server: Server, tmp_path: Path) -> None:
    text = (
        '{"name": "t", "servers": ["testproxy", "pbx"], "steps": [{"expect": "call", "phone": "a",'
        ' "state": "ended", "end": {"testproxy": ["declined"], "pbx": ["rejected"], "pbx": ["busy"]}}]}'
    )
    (tmp_path / "01.json").write_text(text)
    why = _only_fail(run_dir(tmp_path, _server(server)))
    assert "pbx" in why and "twice" in why, why


def test_an_unknown_server_kind_is_an_error_and_a_run_that_passes_nothing_fails() -> None:
    assert check_server_kind("testproxy") == "testproxy"
    assert check_server_kind("pbx") == "pbx"
    for bad in ("bogus", "", None):
        with pytest.raises(ValueError):
            check_server_kind(bad)
    assert run_is_good([("a", Outcome("PASS")), ("b", Outcome("SKIP"))])
    assert not run_is_good([("a", Outcome("SKIP"))])
    assert not run_is_good([("a", Outcome("PASS")), ("b", Outcome("FAIL"))])
    assert not run_is_good([])


# ---- The Bridge steps: shapes, users and the tone judgement (no server is reached) ------------

NO_SERVER = RunServer("127.0.0.1", 9, "testproxy", [("1", "x"), ("2", "x")])


def _tone(hz: int, ms: int, rate: int = 8000, amplitude: int = 8000) -> np.ndarray:
    n = np.arange(rate * ms // 1000)
    return np.round(amplitude * np.sin(2 * np.pi * hz * n / rate)).astype(np.int16)


def test_the_tone_judgement_follows_the_readme_test_vector() -> None:
    sine = _tone(600, 400)
    assert len(sine) == 3200
    assert abs(goertzel(sine, 600, 8000) - 1.6e7) < 1e6
    assert goertzel(sine, 800, 8000) < 1e5
    assert goertzel(np.zeros(3200, dtype=np.int16), 600, 8000) < TONE_ABSENT
    # any window length and any rate give the same power
    assert abs(goertzel(_tone(600, 1000), 600, 8000) - 1.6e7) < 1e6
    loud = goertzel(_tone(600, 500, 48000), 600, 48000)
    assert loud > TONE_PRESENT and goertzel(_tone(800, 500, 48000), 600, 48000) < TONE_ABSENT
    assert goertzel(np.zeros(0, dtype=np.int16), 600, 8000) == 0.0
    assert (TONE_PRESENT, TONE_ABSENT) == (4.0e6, 0.4e6)


def _scenario(*steps: dict) -> dict:
    return {"name": "s", "servers": ["testproxy", "pbx"], "steps": list(steps)}


START_A = {"do": "start", "phone": "a"}


@pytest.mark.parametrize(
    ("steps", "wants"),
    [
        ([{"do": "start", "phone": "a", "volume": 3}], ("step 1", "volume")),
        ([{"do": "start", "phone": "e"}], ("step 1", '"e"')),
        ([START_A, {"expect": "tone", "phone": "a", "present": True}], ("step 2", "hz")),
        ([START_A, {"do": "bridge", "phones": ["a"], "tone_hz": 1000}], ("step 2", "bridge")),
        (
            [
                {"do": "bridge", "phones": ["a"]},
                {"do": "bridge", "phones": ["b"]},
            ],
            ("step 2", "bridge"),
        ),
        ([{"do": "start", "phone": "a", "tone_hz": 4000}], ("step 1", "tone_hz")),
        ([{"do": "start", "phone": "a", "tone_hz": 0}], ("step 1", "tone_hz")),
        (
            [{"expect": "tone", "phone": "a", "hz": 600, "present": True, "window_ms": 399}],
            ("step 1", "window_ms"),
        ),
        (
            [{"expect": "tone", "phone": "a", "hz": 600, "present": True, "window_ms": 5001}],
            ("step 1", "window_ms"),
        ),
        ([{"expect": "tone", "phone": "a", "hz": 600}], ("step 1", "present")),
        ([{"expect": "leg", "phone": "a", "mode": "loud"}], ("step 1", "loud")),
        ([{"do": "merge", "phones": ["a", "b"], "extra": 1}], ("step 1", "extra")),
        ([{"do": "split", "phone": "a", "error": "no_idea"}], ("step 1", "no_idea")),
        ([{"do": "start", "phone": "c"}], ("setup: step 1", "phone c")),
        (
            [START_A, {"do": "dial", "phone": "a", "to": "d"}],
            ("setup: step 2", "phone d"),
        ),
        ([START_A, {"expect": "leg", "phone": "c", "mode": "idle"}], ("setup: step 2", "phone c")),
    ],
)
def test_a_bad_bridge_shape_fails_naming_its_step(
    tmp_path: Path, steps: list[dict], wants: tuple[str, ...]
) -> None:
    (tmp_path / "01.json").write_text(json.dumps(_scenario(*steps)))
    why = _only_fail(run_dir(tmp_path, NO_SERVER))
    assert all(want in why for want in wants), why


@pytest.mark.parametrize(
    "users",
    [
        [("2001", "x")],
        [(str(2001 + n), "x") for n in range(5)],
        [("2001", "x"), ("2002",)],
        [("2001", "x"), ("", "x")],
    ],
)
def test_a_run_with_the_wrong_users_is_an_error_before_anything_is_played(
    tmp_path: Path, users: list[tuple[str, ...]]
) -> None:
    (tmp_path / "01.json").write_text(json.dumps(_scenario(START_A)))
    with pytest.raises(ValueError, match="users"):
        run_dir(tmp_path, RunServer("127.0.0.1", 9, "testproxy", users))  # type: ignore[arg-type]
