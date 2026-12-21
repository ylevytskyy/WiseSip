"""The conformance suite (`conformance/README.md`) played through the public API of `wisesip`.

`run_dir` plays every scenario of a directory against one server and returns one outcome per file;
`report` prints the `CONFORMANCE` lines the gate script reads. Two phones, `a` and `b`, are
`wisesip.Phone` objects with `media="synthetic"`; what they see is read from `Phone`, `Call`,
`call.audio` and `call.video_frames` only (no private name of the package). Phones `a` to `d`
take the users of WISESIP_TEST_USERS in order (2 to 4); the phones of a `bridge` step share one
`wisesip.Accounts`, the others are plain `Phone`s.
"""

from __future__ import annotations

import asyncio
import json
import math
from collections import deque
from collections.abc import Callable
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any, NamedTuple

import numpy as np

from wisesip import (
    Account,
    Accounts,
    Call,
    CallEndKind,
    CallState,
    Phone,
    PhoneError,
    PhoneErrorCode,
    RegistrationError,
    RegistrationState,
)

SERVER_KINDS = ("testproxy", "pbx")
ENDS = frozenset(kind.value for kind in CallEndKind)
CALL_STATES = frozenset(state.value for state in CallState)
REGISTRATION_STATES = frozenset(state.value for state in RegistrationState)
COMMAND_ERRORS = frozenset(code.value for code in PhoneErrorCode)
PHONES = ("a", "b", "c", "d")
BRIDGE = 4  # the index of "bridge" in `expect tone`
MODES = frozenset(("idle", "held", "private", "merged"))
MAX_USERS = 4
DEFAULT_WITHIN_MS = 10_000
DEFAULT_WINDOW_MS = 500
SAMPLES_PER_MS = 8  # the runner leaves playback_rate at 8 kHz
KEEP_SAMPLES = 10 * 1000 * SAMPLES_PER_MS  # at least 10 s of audio
TONE_PRESENT = 4.0e6  # `tone_power` above this: the tone is present (wisesip-audio tone.rs)
TONE_ABSENT = 0.4e6  # below this: absent
POLL_SECONDS = 0.01
STOP_SECONDS = 20.0


class Server(NamedTuple):
    host: str
    port: int
    kind: str
    users: list[tuple[str, str]]  # (user, password) of phones a, b, c, d in that order (2 to 4)


@dataclass(frozen=True)
class Outcome:
    status: str  # "PASS", "SKIP" or "FAIL"
    reason: str = ""


class ScenarioError(Exception):
    """The scenario does not follow the format."""


class StepFailed(Exception):
    """A step did not do what the scenario says."""


# ---- Reading the JSON -------------------------------------------------------------------------


class Obj:
    """A JSON object as its pairs, so that a repeated key is seen."""

    def __init__(self, pairs: list[tuple[str, Any]]) -> None:
        self.pairs = pairs


def _refuse_constant(name: str) -> Any:
    raise ValueError(f"{name} is not JSON")


def parse_json(text: str) -> Any:
    try:
        return json.loads(text, object_pairs_hook=Obj, parse_constant=_refuse_constant)
    except ValueError as why:
        raise ScenarioError(f"not JSON: {why}") from why


def _plain(value: Any) -> Any:
    if isinstance(value, Obj):
        return {key: _plain(item) for key, item in value.pairs}
    if isinstance(value, list):
        return [_plain(item) for item in value]
    return value


class Fields:
    """The fields of one object; whatever is not taken is an unknown field."""

    def __init__(self, value: Any) -> None:
        if not isinstance(value, Obj):
            raise ScenarioError("not an object")
        self._fields: dict[str, Any] = {}
        for key, item in value.pairs:
            if key in self._fields:
                raise ScenarioError(f'field "{key}" is given twice')
            self._fields[key] = item

    def take(self, name: str) -> Any:
        return self._fields.pop(name, None)

    def has(self, name: str) -> bool:
        return name in self._fields

    def string(self, name: str) -> str | None:
        value = self.take(name)
        if value is not None and not isinstance(value, str):
            raise ScenarioError(f'field "{name}" is not a string')
        return value

    def boolean(self, name: str) -> bool | None:
        value = self.take(name)
        if value is not None and not isinstance(value, bool):
            raise ScenarioError(f'field "{name}" is not true or false')
        return value

    def count(self, name: str) -> int | None:
        value = self.take(name)
        if value is None:
            return None
        whole = isinstance(value, int | float) and not isinstance(value, bool)
        if not whole or not math.isfinite(value) or value < 0 or value != int(value):
            raise ScenarioError(f'field "{name}" is not a whole number')
        return int(value)

    @staticmethod
    def required(name: str, value: Any) -> Any:
        if value is None:
            raise ScenarioError(f'field "{name}" is missing')
        return value

    def finish(self) -> None:
        for name in self._fields:
            raise ScenarioError(f'unknown field "{name}"')


# ---- The scenario model -----------------------------------------------------------------------


@dataclass(frozen=True)
class EndSpec:
    """What an `expect call` accepts as the end: one list for every server, or one per kind."""

    any_kind: tuple[str, ...] | None = None
    per_kind: dict[str, tuple[str, ...]] | None = None

    def for_kind(self, kind: str) -> tuple[str, ...] | None:
        """The list the server of `kind` takes; None when a per-kind object has none for it."""
        if self.per_kind is None:
            return self.any_kind
        return self.per_kind.get(kind)


@dataclass(frozen=True)
class Do:
    action: str
    phone: int
    error: str | None = None
    refused: bool = False  # start
    target: int | str | None = None  # dial: a phone's index or a literal target
    video: bool = False
    digits: str = ""
    on: bool = False
    ms: int = 0
    phones: tuple[int, ...] = ()  # bridge, merge
    tone_hz: int | None = None  # start, bridge


@dataclass(frozen=True)
class Expect:
    what: str  # "registration", "call" or "media"
    phone: int
    within_ms: int
    state: str = ""
    video: bool | None = None
    held: bool | None = None
    remote_held: bool | None = None
    ends: EndSpec | None = None
    audio_frames_min: int = 0
    pictures_min: int = 0
    hz: int = 0  # tone
    present: bool = True
    window_ms: int = DEFAULT_WINDOW_MS
    mode: str = ""  # leg


@dataclass(frozen=True)
class Step:
    number: int
    text: str  # the step as JSON, for messages
    body: Do | Expect


@dataclass(frozen=True)
class Scenario:
    name: str
    servers: tuple[str, ...]
    steps: tuple[Step, ...] = field(default_factory=tuple)


def _phone_named(name: Any, *, bridge: bool = False) -> int:
    if name == "bridge" and bridge:
        return BRIDGE
    if not isinstance(name, str) or name not in PHONES:
        raise ScenarioError(f'unknown phone "{name}"')
    return PHONES.index(name)


def _phone_of(fields: Fields, *, bridge: bool = False) -> int:
    return _phone_named(Fields.required("phone", fields.string("phone")), bridge=bridge)


def _phones_of(fields: Fields, least: int) -> tuple[int, ...]:
    names = fields.take("phones")
    if not isinstance(names, list) or len(names) < least:
        raise ScenarioError(f'field "phones" is not a list of at least {least} phones')
    phones = tuple(_phone_named(name) for name in names)
    if len(set(phones)) != len(phones):
        raise ScenarioError('field "phones" names a phone twice')
    return phones


def _tone_hz(fields: Fields) -> int | None:
    hz = fields.count("tone_hz")
    if hz is not None and not 1 <= hz <= 3999:
        raise ScenarioError('field "tone_hz" is not from 1 to 3999')
    return hz


def _end_list(items: Any) -> tuple[str, ...]:
    if not isinstance(items, list):
        raise ScenarioError("not a list")
    names = []
    for item in items:
        if not isinstance(item, str):
            raise ScenarioError("an end is not a string")
        if item not in ENDS:
            raise ScenarioError(f'unknown end "{item}"')
        names.append(item)
    return tuple(names)


def _end_spec(value: Any) -> EndSpec:
    if isinstance(value, list):
        return EndSpec(any_kind=_end_list(value))
    if not isinstance(value, Obj):
        raise ScenarioError('field "end" is not a list of ends or an object')
    lists: dict[str, tuple[str, ...]] = {}
    for kind, item in value.pairs:
        if kind not in SERVER_KINDS:
            raise ScenarioError(f'end names "{kind}", which is not a server kind')
        if kind in lists:
            raise ScenarioError(f"end names server {kind} twice")
        if not isinstance(item, list):
            raise ScenarioError(f"end of server {kind} is not a list")
        try:
            lists[kind] = _end_list(item)
        except ScenarioError as why:
            raise ScenarioError(f"end of server {kind}: {why}") from why
    return EndSpec(per_kind=lists)


def _parse_do(action: str, fields: Fields) -> Do:
    # A wait cannot be refused, so there "error" is an unknown field.
    error = None
    if action != "wait":
        error = fields.string("error")
        if error is not None and error not in COMMAND_ERRORS:
            raise ScenarioError(f'unknown command error "{error}"')
    if action == "start":
        phone = _phone_of(fields)
        account = fields.string("account")
        if account not in (None, "refused"):
            raise ScenarioError(f'unknown account "{account}"')
        step = Do(action, phone, error, refused=account == "refused", tone_hz=_tone_hz(fields))
    elif action == "dial":
        phone = _phone_of(fields)
        to, target = fields.string("to"), fields.string("target")
        if (to is None) == (target is None):
            raise ScenarioError('dial takes one of "to" and "target"')
        where: int | str = _phone_named(to) if to is not None else target  # type: ignore[assignment]
        step = Do(action, phone, error, target=where, video=bool(fields.boolean("video")))
    elif action == "answer":
        step = Do(action, _phone_of(fields), error, video=bool(fields.boolean("video")))
    elif action in (
        "decline",
        "hang_up",
        "hold",
        "resume",
        "stop",
        "split",
        "focus",
        "bridge_hold",
    ):
        step = Do(action, _phone_of(fields), error)
    elif action == "bridge":
        step = Do(action, 0, error, phones=_phones_of(fields, 1), tone_hz=_tone_hz(fields))
    elif action == "merge":
        step = Do(action, 0, error, phones=_phones_of(fields, 2))
    elif action == "dtmf":
        phone = _phone_of(fields)
        digits = Fields.required("digits", fields.string("digits"))
        step = Do(action, phone, error, digits=digits)
    elif action in ("mute", "camera"):
        phone = _phone_of(fields)
        on = Fields.required("on", fields.boolean("on"))
        step = Do(action, phone, error, on=on)
    elif action == "wait":
        step = Do(action, 0, None, ms=Fields.required("ms", fields.count("ms")))
    else:
        raise ScenarioError(f'unknown do "{action}"')
    fields.finish()
    return step


def _parse_expect(what: str, fields: Fields) -> Expect:
    phone = _phone_of(fields, bridge=what == "tone")
    within = fields.count("within_ms")
    within_ms = DEFAULT_WITHIN_MS if within is None else within
    if what == "registration":
        state = Fields.required("state", fields.string("state"))
        if state not in REGISTRATION_STATES:
            raise ScenarioError(f'unknown registration state "{state}"')
        step = Expect(what, phone, within_ms, state=state)
    elif what == "call":
        state = Fields.required("state", fields.string("state"))
        if state not in CALL_STATES:
            raise ScenarioError(f'unknown call state "{state}"')
        ends = _end_spec(fields.take("end")) if fields.has("end") else None
        step = Expect(
            what,
            phone,
            within_ms,
            state=state,
            video=fields.boolean("video"),
            held=fields.boolean("held"),
            remote_held=fields.boolean("remote_held"),
            ends=ends,
        )
    elif what == "media":
        step = Expect(
            what,
            phone,
            within_ms,
            audio_frames_min=fields.count("audio_frames_min") or 0,
            pictures_min=fields.count("pictures_min") or 0,
        )
    elif what == "tone":
        hz = Fields.required("hz", fields.count("hz"))
        present = Fields.required("present", fields.boolean("present"))
        window = fields.count("window_ms")
        window_ms = DEFAULT_WINDOW_MS if window is None else window
        if not 400 <= window_ms <= 5000:
            raise ScenarioError('field "window_ms" is not from 400 to 5000')
        step = Expect(what, phone, within_ms, hz=hz, present=present, window_ms=window_ms)
    elif what == "leg":
        mode = Fields.required("mode", fields.string("mode"))
        if mode not in MODES:
            raise ScenarioError(f'unknown mode "{mode}"')
        step = Expect(what, phone, within_ms, mode=mode)
    else:
        raise ScenarioError(f'unknown expect "{what}"')
    fields.finish()
    return step


def _parse_step(raw: Any) -> Do | Expect:
    fields = Fields(raw)
    action, expect = fields.string("do"), fields.string("expect")
    if action is not None and expect is None:
        return _parse_do(action, fields)
    if expect is not None and action is None:
        return _parse_expect(expect, fields)
    raise ScenarioError('a step has exactly one of "do" and "expect"')


def _check_bridge_order(steps: list[Step]) -> None:
    """One `bridge` step at most, and before the `start` of every phone it names."""
    started: set[int] = set()
    seen = False
    for step in steps:
        body = step.body
        if not isinstance(body, Do):
            continue
        if body.action == "start":
            started.add(body.phone)
        elif body.action == "bridge":
            if seen:
                raise ScenarioError(f"step {step.number}: a second bridge step")
            seen = True
            late = sorted(started & set(body.phones))
            if late:
                raise ScenarioError(
                    f"step {step.number}: bridge comes after the start of phone {PHONES[late[0]]}"
                )


def parse_scenario(text: str) -> Scenario:
    """A scenario, or ScenarioError saying why it cannot be played (with the number of the step)."""
    fields = Fields(parse_json(text))
    name = Fields.required("name", fields.string("name"))
    servers = fields.take("servers")
    if not isinstance(servers, list):
        raise ScenarioError('field "servers" is not a list')
    if not all(isinstance(kind, str) for kind in servers):
        raise ScenarioError("a server is not a string")
    raw_steps = fields.take("steps")
    if not isinstance(raw_steps, list):
        raise ScenarioError('field "steps" is not a list')
    fields.finish()
    steps = []
    for number, raw in enumerate(raw_steps, 1):
        try:
            body = _parse_step(raw)
        except ScenarioError as why:
            raise ScenarioError(f"step {number}: {why}") from why
        steps.append(Step(number, json.dumps(_plain(raw)), body))
    _check_bridge_order(steps)
    # An end per server kind holds a list for every kind the scenario plays on.
    for step in steps:
        body = step.body
        if isinstance(body, Expect) and body.ends is not None and body.ends.per_kind is not None:
            for kind in servers:
                if kind not in body.ends.per_kind:
                    raise ScenarioError(f"step {step.number}: end has no list for server {kind}")
    return Scenario(name, tuple(servers), tuple(steps))


# ---- Playing ----------------------------------------------------------------------------------


def goertzel(samples: np.ndarray, hz: int, rate: int) -> float:
    """The Goertzel power of `samples` at `hz` divided by the square of their count, so that a
    sine of amplitude A gives about A^2 / 4 for any window and any rate (0 for no samples)."""
    count = len(samples)
    if count == 0:
        return 0.0
    angle = 2.0 * math.pi * hz / rate * np.arange(count)
    x = samples.astype(np.float64)
    real, imag = float(np.dot(x, np.cos(angle))), float(np.dot(x, np.sin(angle)))
    return (real * real + imag * imag) / (count * count)


class _Window:
    """The audio received so far (at least the last 10 s), counted in samples."""

    def __init__(self) -> None:
        self.chunks: deque[np.ndarray] = deque()
        self.kept = 0
        self.total = 0  # every sample ever received

    def feed(self, samples: np.ndarray) -> None:
        self.chunks.append(samples)
        self.kept += len(samples)
        self.total += len(samples)
        while len(self.chunks) > 1 and self.kept - len(self.chunks[0]) >= KEEP_SAMPLES:
            self.kept -= len(self.chunks.popleft())

    def last(self, count: int) -> np.ndarray:
        return np.concatenate(list(self.chunks))[-count:]

    async def read(self, stream: Any) -> None:
        async for samples in stream:
            self.feed(samples)


class _Bridge:
    """The scenario's one Bridge: its `Accounts`, its speaker's audio and the phones on it."""

    def __init__(self, accounts: Accounts, members: tuple[int, ...], step: int) -> None:
        self.accounts = accounts
        self.members = members
        self.step = step
        self.speaker = _Window()
        self.tasks: list[asyncio.Future[None]] = []
        self.started: set[int] = set()  # the members that got a `start`


class _Slot:
    """One of the phones of a scenario, and what the runner saw of it."""

    def __init__(self, name: str) -> None:
        self.name = name
        self.index = PHONES.index(name)
        self.phone: Phone | None = None
        self.started = False  # a `start` step was played
        self.account: Account | None = None  # set for a phone on the Bridge
        self.bridge: _Bridge | None = None
        self.leg: str | None = None  # the newest mode the Bridge gave this phone
        self.audio = _Window()
        self.stopped = False
        self.entering: asyncio.Future[None] | None = None
        self.tasks: list[asyncio.Future[None]] = []
        self.registrations: list[str] = []  # every state seen, in order
        self.calls: dict[int, Call] = {}
        self.audio_frames = 0
        self.pictures = 0

    def note(self, state: str | None = None) -> None:
        """Record the registration state (the phone's own, or `state`) when it is a new one."""
        if state is None:
            if self.phone is None:
                return
            state = self.phone.registration.state.value
        if not self.registrations or self.registrations[-1] != state:
            self.registrations.append(state)

    def track(self, call: Call) -> None:
        if call.id not in self.calls:
            self.calls[call.id] = call
            self.tasks.append(asyncio.ensure_future(self._count_audio(call)))
            self.tasks.append(asyncio.ensure_future(self._count_pictures(call)))

    def newest(self) -> Call | None:
        """The call with the highest id the phone has been told about or has dialled."""
        return self.calls[max(self.calls)] if self.calls else None

    async def _count_audio(self, call: Call) -> None:
        # An audio frame counts when it holds a non-zero sample (the Core plays silence otherwise).
        async for samples in call.audio:
            self.audio.feed(samples)
            if np.any(samples):
                self.audio_frames += 1

    async def _count_pictures(self, call: Call) -> None:
        async for frame in call.video_frames:
            self.pictures += 1
            frame.close()

    async def _watch_incoming(self) -> None:
        assert self.phone is not None
        async for call in self.phone.incoming():
            self.track(call)

    async def _enter(self) -> None:
        """Start the phone and wait for its registration, without holding the scenario."""
        assert self.phone is not None
        try:
            await self.phone.__aenter__()
        except RegistrationError as failed:
            self.note(failed.registration.state.value)  # the phone stops itself; keep what it said
        else:
            self.note(RegistrationState.REGISTERED.value)

    async def _enter_on_bridge(self) -> None:
        """Add the phone to the Bridge's Accounts (which waits for the registration)."""
        assert self.bridge is not None and self.account is not None
        try:
            self.phone = await self.bridge.accounts.add(self.account)
        except RegistrationError as failed:
            self.note(failed.registration.state.value)
            return
        self.tasks.append(asyncio.ensure_future(self._watch_incoming()))
        self.note(RegistrationState.REGISTERED.value)

    def start(self) -> None:
        if self.bridge is not None:
            self.entering = asyncio.ensure_future(self._enter_on_bridge())
            return
        self.entering = asyncio.ensure_future(self._enter())
        self.tasks.append(asyncio.ensure_future(self._watch_incoming()))

    def snapshot(self) -> tuple[Any, ...]:
        assert self.phone is not None
        calls = tuple((i, c.state.value, c.end) for i, c in sorted(self.calls.items()))
        return (self.phone.registration, tuple(self.registrations), calls)


def _describe(call: Call | None) -> str:
    if call is None:
        return "no call"
    end = call.end.kind.value if call.end else "none"
    status = call.end.sip_status if call.end else None
    return (
        f"state={call.state.value} video={call.video} held={call.held} "
        f"remote_held={call.remote_held} end={end} sip_status={status}"
    )


def _call_fits(call: Call | None, want: Expect, kind: str) -> str | None:
    """None when the phone's newest call fits what an `expect call` asks for, else why not."""
    if call is None:
        return "no call yet"
    if call.state.value != want.state:
        return f"state is {call.state.value}"
    for label, wanted, got in (
        ("video", want.video, call.video),
        ("held", want.held, call.held),
        ("remote_held", want.remote_held, call.remote_held),
    ):
        if wanted is not None and wanted != got:
            return f"{label} is {got}"
    if want.ends is not None:
        ends = want.ends.for_kind(kind)
        if ends is None:
            return f"no end for server {kind}"
        got_end = call.end.kind.value if call.end else "none"
        if got_end not in ends:
            return f"end is {got_end}"
    return None


async def _answer_of(action: Callable[[], Any]) -> str:
    """Run a command; "ok" when it was accepted, else the name of the error it was refused with."""
    try:
        result = action()
        if asyncio.iscoroutine(result):
            await result
    except PhoneError as refused:
        return refused.code.value
    except Exception as failure:  # noqa: BLE001 - not a command error: say what it was
        return f"{type(failure).__name__}: {failure}"
    return "ok"


def _running(slot: _Slot, number: int) -> Phone:
    if slot.phone is None:
        raise StepFailed(f"step {number}: phone {slot.name} has not been started")
    if slot.stopped:
        raise StepFailed(f"step {number}: phone {slot.name} has been stopped")
    return slot.phone


@dataclass
class _World:
    """What a scenario is playing: its phones (a to d) and its one Bridge, if it has started it."""

    slots: list[_Slot]
    bridge: _Bridge | None = None


def _call_of(slot: _Slot, number: int) -> Call | None:
    """The newest call of a started phone (None: it has none)."""
    if not slot.started:
        raise StepFailed(f"step {number}: phone {slot.name} has not been started")
    return slot.newest()


def _the_bridge(world: _World, number: int) -> _Bridge:
    if world.bridge is None:
        raise StepFailed(f"step {number}: there is no bridge step before this one")
    return world.bridge


async def _bridge_step(step: Step, body: Do, world: _World) -> str:
    """The `bridge` step: one Accounts, with the tone as the microphone. Returns the answer."""
    accounts = Accounts(media="synthetic", tone_hz=body.tone_hz or 0)
    got = await _answer_of(accounts.__aenter__)
    if got != "ok":
        return got
    bridge = _Bridge(accounts, body.phones, step.number)
    bridge.tasks.append(asyncio.ensure_future(bridge.speaker.read(accounts.audio())))
    bridge.tasks.append(asyncio.ensure_future(_watch_modes(bridge, world.slots)))
    world.bridge = bridge
    for index in body.phones:
        world.slots[index].bridge = bridge
    return "ok"


async def _watch_modes(bridge: _Bridge, slots: list[_Slot]) -> None:
    """The newest mode the Bridge gave each phone (`expect leg`)."""
    async for event in bridge.accounts.events():
        if event.kind != "mode" or event.mode is None:
            continue
        for index in bridge.members:
            if slots[index].account == event.account:
                slots[index].leg = event.mode.value


async def _bridge_command(body: Do, world: _World, number: int) -> str:
    accounts = _the_bridge(world, number).accounts
    named = [world.slots[i] for i in (body.phones or (body.phone,))]
    calls = [_call_of(slot, number) for slot in named]
    if any(call is None for call in calls):
        # The public API names a call; a phone that has none is answered as the Core would (R6).
        return PhoneErrorCode.WRONG_STATE.value
    heard = [call for call in calls if call is not None]
    if body.action == "merge":
        return await _answer_of(lambda: accounts.merge(heard))
    command = {"split": accounts.split, "focus": accounts.focus, "bridge_hold": accounts.hold}
    return await _answer_of(lambda: command[body.action](heard[0]))


async def _do(step: Step, body: Do, world: _World, server: Server) -> None:
    number = step.number
    slots = world.slots
    slot = slots[body.phone]
    want = body.error or "ok"
    if body.action == "wait":
        await asyncio.sleep(body.ms / 1000)
        return
    if body.action == "bridge":
        got = await _bridge_step(step, body, world)
    elif body.action in ("merge", "split", "focus", "bridge_hold"):
        got = await _bridge_command(body, world, number)
    elif body.action == "start":
        if slot.started:
            raise StepFailed(f"step {number}: phone {slot.name} is started twice")
        slot.started = True
        user, password = ("9999", "wrong") if body.refused else server.users[body.phone]
        if slot.bridge is not None:
            slot.account = Account(user, password, server.host, port=server.port)
            slot.bridge.started.add(body.phone)
        else:
            slot.phone = Phone(
                user,
                password,
                server.host,
                port=server.port,
                media="synthetic",
                tone_hz=body.tone_hz or 0,
            )
        slot.start()
        await asyncio.sleep(0)  # the phone's start runs up to its first wait
        got = "ok"
        assert slot.entering is not None
        if slot.entering.done() and slot.entering.exception() is not None:
            exc = slot.entering.exception()
            got = exc.code.value if isinstance(exc, PhoneError) else f"{type(exc).__name__}: {exc}"
        slot.note()
    else:
        phone = _running(slot, number)
        if body.action == "dial":
            target = server.users[body.target][0] if isinstance(body.target, int) else body.target
            assert target is not None

            def dial() -> None:
                slot.track(phone.start_call(target, video=body.video))

            got = await _answer_of(dial)
        elif body.action == "stop":
            account, bridge = slot.account, slot.bridge
            if bridge is not None and account is not None:
                stopping = bridge.accounts.remove(account)
            else:
                stopping = phone.stop()
            got = await _answer_of(lambda: asyncio.wait_for(stopping, STOP_SECONDS))
            slot.stopped = True
        elif body.action == "mute":
            got = await _answer_of(lambda: setattr(phone, "muted", body.on))
        elif body.action == "camera":
            got = await _answer_of(lambda: setattr(phone, "camera_enabled", body.on))
        else:
            call = slot.newest()
            if call is None:
                # The public API has no command without a call: the Core's answer for call 0.
                got = PhoneErrorCode.NO_SUCH_CALL.value
            else:
                commands: dict[str, Callable[[], Any]] = {
                    "answer": lambda: call.answer(video=body.video),
                    "decline": call.decline,
                    "hang_up": call.hang_up,
                    "hold": call.hold,
                    "resume": call.resume,
                    "dtmf": lambda: call.send_dtmf(body.digits),
                }
                got = await _answer_of(commands[body.action])
    slot.note()
    if got != want:
        on = "" if body.action in ("bridge", "merge") else f" on phone {slot.name}"
        raise StepFailed(f"step {number}: {body.action}{on}: answered {got}, wanted {want}")


def _tone_fits(window: _Window, since: int, want: Expect) -> str | None:
    """None when the last `window_ms` of audio, all received since the step started, holds the
    tone as `want` says (conformance/README.md, `expect tone`), else why not."""
    needed = want.window_ms * SAMPLES_PER_MS
    seen = window.total - since
    if seen < needed:
        return f"{seen // SAMPLES_PER_MS} ms of audio received since the step started, need {want.window_ms}"
    power = goertzel(window.last(needed), want.hz, 8000)
    if want.present and power > TONE_PRESENT:
        return None
    if not want.present and power < TONE_ABSENT:
        return None
    wanted = "above" if want.present else "below"
    limit = TONE_PRESENT if want.present else TONE_ABSENT
    return f"power at {want.hz} Hz is {power:.3g}, wanted {wanted} {limit:.3g}"


async def _expect(step: Step, body: Expect, world: _World, server: Server) -> None:
    number = step.number
    slots = world.slots
    named_bridge = body.what == "tone" and body.phone == BRIDGE
    slot = slots[0] if named_bridge else slots[body.phone]
    loop = asyncio.get_running_loop()
    deadline = loop.time() + body.within_ms / 1000
    baseline = (slot.audio_frames, slot.pictures)
    window: _Window | None = None
    if body.what in ("media", "tone", "leg") and not named_bridge and not slot.started:
        raise StepFailed(f"step {number}: phone {slot.name} has not been started")
    if body.what == "tone":
        window = _the_bridge(world, number).speaker if named_bridge else slot.audio
        for _ in range(3):  # let the audio that is already posted reach the window
            await asyncio.sleep(0)
    since = window.total if window is not None else 0
    who = "the bridge" if named_bridge else f"phone {slot.name}"
    while True:
        slot.note()
        why: str | None
        if body.what == "registration":
            why = (
                None
                if body.state in slot.registrations
                else f"registrations so far: {slot.registrations}"
            )
        elif body.what == "call":
            call = slot.newest()
            why = _call_fits(call, body, server.kind)
            if why is not None:
                why = f"{why} ({_describe(call)})"
        elif body.what == "tone":
            assert window is not None
            why = _tone_fits(window, since, body)
        elif body.what == "leg":
            why = None if slot.leg == body.mode else f"the newest mode is {slot.leg}"
        else:
            audio, pictures = slot.audio_frames - baseline[0], slot.pictures - baseline[1]
            met = audio >= body.audio_frames_min and pictures >= body.pictures_min
            why = (
                None
                if met
                else f"audio frames {audio} of {body.audio_frames_min}, "
                f"pictures {pictures} of {body.pictures_min}"
            )
        if why is None:
            return
        if loop.time() >= deadline:
            raise StepFailed(
                f"step {number}: expect {step.text} on {who} "
                f"not met within {body.within_ms} ms: {why}"
            )
        await asyncio.sleep(POLL_SECONDS)


async def _finish(world: _World) -> list[str]:
    """Stop every phone still running, then the Bridge, and end the helper tasks. Returns what
    went wrong."""
    slots, bridge = world.slots, world.bridge
    problems = []
    for slot in slots:
        if slot.phone is not None and not slot.stopped:
            try:
                if slot.bridge is not None and slot.account is not None:
                    await asyncio.wait_for(slot.bridge.accounts.remove(slot.account), STOP_SECONDS)
                else:
                    await asyncio.wait_for(slot.phone.stop(), STOP_SECONDS)
            except Exception as failure:  # noqa: BLE001 - reported, the scenario goes on
                problems.append(f"phone {slot.name} did not stop: {type(failure).__name__}")
            slot.stopped = True
        slot.note()
    if bridge is not None:
        try:
            await asyncio.wait_for(bridge.accounts.stop(), STOP_SECONDS)
        except Exception as failure:  # noqa: BLE001 - reported, the scenario goes on
            problems.append(f"the bridge did not stop: {type(failure).__name__}: {failure}")
        for index in bridge.members:
            if index not in bridge.started:
                problems.append(
                    f"step {bridge.step}: the bridge names phone {PHONES[index]}, which was never started"
                )
    tasks = [task for slot in slots for task in [*slot.tasks, slot.entering] if task is not None]
    if bridge is not None:
        tasks += bridge.tasks
    if tasks:
        _, pending = await asyncio.wait(tasks, timeout=5)
        for task in pending:
            task.cancel()
        await asyncio.gather(*pending, return_exceptions=True)
    for slot in slots:
        entering = slot.entering
        failure = (
            entering.exception()
            if entering is not None and entering.done() and not entering.cancelled()
            else None
        )
        if failure is not None:
            problems.append(f"phone {slot.name} failed to start: {failure!r}")
    return problems


async def _check_invariant(slots: list[_Slot]) -> None:
    """What the public API shows of the call invariant, after every phone stopped: every call the
    phone told of is ended with an end, and nothing changes afterwards. (The registration is not
    required to read `stopped`: the Core's last event keeps `failed` for a refused registration.)"""
    started = [slot for slot in slots if slot.phone is not None]
    before = [slot.snapshot() for slot in started]
    await asyncio.sleep(0.1)
    for slot in started:
        slot.note()
    for slot, earlier in zip(started, before, strict=True):
        assert slot.phone is not None
        if slot.phone.calls:
            raise StepFailed(f"end of scenario: phone {slot.name} still lists calls")
        for call_id, call in sorted(slot.calls.items()):
            if call.state is not CallState.ENDED or call.end is None:
                raise StepFailed(
                    f"end of scenario: phone {slot.name}: call {call_id} is {call.state.value} "
                    "after the phone stopped"
                )
        if slot.snapshot() != earlier:
            raise StepFailed(f"end of scenario: phone {slot.name} changed after it stopped")


def _missing_user(scenario: Scenario, server: Server) -> str | None:
    """The first step that names a phone for which the run has no user, as a sentence."""
    for step in scenario.steps:
        body = step.body
        named = list(body.phones) if isinstance(body, Do) else []
        named.append(body.phone)
        if isinstance(body, Do) and isinstance(body.target, int):
            named.append(body.target)
        for index in named:
            if index < len(PHONES) and index >= len(server.users):
                return (
                    f"step {step.number}: phone {PHONES[index]} has no user in WISESIP_TEST_USERS"
                )
    return None


async def play(scenario: Scenario, server: Server) -> None:
    """Play the steps, stop the phones, check the invariant; StepFailed says what is wrong."""
    world = _World([_Slot(name) for name in PHONES])
    slots = world.slots
    failure: str | None = None
    missing = _missing_user(scenario, server)
    if missing is not None:
        raise StepFailed(f"setup: {missing}")
    current = 0
    try:
        for step in scenario.steps:
            current = step.number
            if isinstance(step.body, Do):
                await _do(step, step.body, world, server)
            else:
                await _expect(step, step.body, world, server)
    except StepFailed as why:
        failure = str(why)
    except Exception as unexpected:  # noqa: BLE001 - a failure of the scenario, reported with its step
        failure = f"step {current}: {type(unexpected).__name__}: {unexpected}"
    problems = await _finish(world)
    if failure is not None:
        raise StepFailed(failure)
    if problems:
        raise StepFailed(f"end of scenario: {'; '.join(problems)}")
    await _check_invariant(slots)


# ---- Running a directory ------------------------------------------------------------------------


def check_server_kind(kind: str | None) -> str:
    """The kind a run plays on; the scenarios list kinds, so one they do not know would skip all."""
    if kind in SERVER_KINDS:
        return kind  # type: ignore[return-value]
    raise ValueError(f"WISESIP_TEST_SERVER_KIND is {kind!r}, not testproxy or pbx")


def check_users(users: list[Any]) -> None:
    """2 to 4 pairs of a user and a password; anything else fails the run before it plays."""
    if not 2 <= len(users) <= MAX_USERS:
        raise ValueError(
            f"WISESIP_TEST_USERS holds {len(users)} users, not 2 to {MAX_USERS} (user:password,...)"
        )
    for pair in users:
        if len(pair) != 2 or not pair[0]:
            raise ValueError(f"WISESIP_TEST_USERS has {pair!r}, which is not user:password (users)")


def run_dir(directory: Path, server: Server) -> list[tuple[str, Outcome]]:
    """Every `*.json` of `directory`, in name order, played or skipped."""
    check_server_kind(server.kind)
    check_users(server.users)
    results = []
    for file in sorted(directory.glob("*.json")):
        try:
            scenario = parse_scenario(file.read_text())
        except (ScenarioError, OSError, UnicodeDecodeError) as why:
            results.append((file.stem, Outcome("FAIL", str(why))))
            continue
        if server.kind not in scenario.servers:
            skip = f'servers {list(scenario.servers)} lack "{server.kind}"'
            results.append((file.stem, Outcome("SKIP", skip)))
            continue
        try:
            asyncio.run(play(scenario, server))
        except StepFailed as why:
            results.append((file.stem, Outcome("FAIL", str(why))))
        else:
            results.append((file.stem, Outcome("PASS")))
    return results


def report(
    results: list[tuple[str, Outcome]], out: Callable[[str], Any] = print
) -> tuple[int, int, int]:
    """Print the CONFORMANCE lines; returns (pass, skip, fail)."""
    counts = {"PASS": 0, "SKIP": 0, "FAIL": 0}
    for name, outcome in results:
        counts[outcome.status] += 1
        reason = " ".join(outcome.reason.split())
        out(f"CONFORMANCE {name} {outcome.status}" + (f" {reason}" if reason else ""))
    out(f"CONFORMANCE TOTAL pass={counts['PASS']} skip={counts['SKIP']} fail={counts['FAIL']}")
    return counts["PASS"], counts["SKIP"], counts["FAIL"]


def run_is_good(results: list[tuple[str, Outcome]]) -> bool:
    """No scenario failed and at least one passed (a run that skipped them all proved nothing)."""
    statuses = [outcome.status for _, outcome in results]
    return "PASS" in statuses and "FAIL" not in statuses
