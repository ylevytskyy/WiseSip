"""ICE and its servers: what the app names reaches the library and what a phone sends, and a call
says of its way what the Core says."""

from __future__ import annotations

import asyncio
import ctypes
import traceback
from collections.abc import Callable
from typing import Any

import pytest
from fake_core import FakeBridge, FakeFactory
from ice_servers import HOST, RELAYED, SipServer, TurnServer, answer_with_ice, listening

from wisesip import (
    Account,
    Accounts,
    CallEndKind,
    CallState,
    Direction,
    IceServer,
    MediaPath,
    Phone,
    PhoneError,
    PhoneErrorCode,
    _abi,
)
from wisesip._core import Change, Core, CoreConfig, CoreEvent, Stream

PATIENCE = 30.0
SETTINGS = {
    "off": _abi.WS_ICE_OFF,
    "on": _abi.WS_ICE_ON,
    "relay_only": _abi.WS_ICE_RELAY_ONLY,
}
SERVERS = (
    IceServer("stun", "stun.test"),
    IceServer("turn_udp", "192.0.2.1", 3479, "anna", "word-a"),
    IceServer("turn_tcp", "2001:db8::1", 443, "ben", "wörd-b"),
    IceServer("turn_tls", "turn.test", user="cleo", password="word-c"),
)
NATIVE = [
    (_abi.WS_ICE_SERVER_STUN, "stun.test", 0, "", ""),
    (_abi.WS_ICE_SERVER_TURN_UDP, "192.0.2.1", 3479, "anna", "word-a"),
    (_abi.WS_ICE_SERVER_TURN_TCP, "2001:db8::1", 443, "ben", "wörd-b"),
    (_abi.WS_ICE_SERVER_TURN_TLS, "turn.test", 0, "cleo", "word-c"),
]


def _turn(port: int, user: str, password: str) -> IceServer:
    return IceServer("turn_udp", HOST, port, user, password)


async def _called(phone: Phone) -> CallEndKind:
    """How a call to somebody ends that its server refuses."""
    end = await asyncio.wait_for(phone.start_call("1003").ended(), PATIENCE)
    return end.kind


async def _until(holds: Callable[[], bool]) -> None:
    async with asyncio.timeout(PATIENCE):
        while not holds():
            await asyncio.sleep(0.02)


def _candidates(offer: str) -> list[str]:
    return [line for line in offer.split("\r\n") if line.startswith("a=candidate:")]


# --- to the library


def _read(servers: Any, count: int) -> list[tuple[int, str, int, str, str]]:
    listed = [servers[n].contents for n in range(count)]
    assert all(s.struct_size == ctypes.sizeof(_abi.WsIceServer) and s.reserved == 0 for s in listed)
    return [
        (s.kind, s.host.decode(), s.port, s.username.decode(), s.password.decode()) for s in listed
    ]


@pytest.mark.parametrize("ice", SETTINGS)
async def test_the_library_is_given_the_setting_and_each_server_in_its_order(
    ice: str, monkeypatch: pytest.MonkeyPatch
) -> None:
    given: list[Any] = []

    def start(config: Any, _callbacks: Any, _out: Any) -> int:
        native = config._obj
        given.extend((native.ice, _read(native.ice_servers, native.ice_server_count)))
        return _abi.WS_ERR_UNSUPPORTED

    monkeypatch.setattr(_abi.lib, "ws_phone_start", start)
    with pytest.raises(PhoneError):
        await Phone("1001", "x", "fake", ice=ice, ice_servers=list(SERVERS)).__aenter__()
    assert given == [SETTINGS[ice], NATIVE]


async def test_a_phone_that_names_no_ice_is_off_without_servers() -> None:
    account = Account("1001", "x", "fake")
    assert (account.ice, account.ice_servers) == ("off", ())
    factory = FakeFactory()
    async with Phone("1001", "x", "fake", _core_factory=factory) as phone:
        assert (phone.account.ice, phone.account.ice_servers) == ("off", ())
    assert (factory.cores[0].config.ice, factory.cores[0].config.ice_servers) == ("off", ())


async def test_accounts_hands_the_ice_of_each_account_to_its_phone() -> None:
    factory = FakeFactory()
    async with Accounts(_bridge_factory=FakeBridge().factory, _core_factory=factory) as accounts:
        phone = await accounts.add(
            Account("1", "x", "fake", ice="relay_only", ice_servers=list(SERVERS))
        )
        await accounts.add(Account("2", "x", "fake"))
        assert (phone.account.ice, phone.account.ice_servers) == ("relay_only", SERVERS)
    assert [(c.config.ice, c.config.ice_servers) for c in factory.cores] == [
        ("relay_only", SERVERS),
        ("off", ()),
    ]


def test_ice_does_not_make_another_account() -> None:
    plain = Account("1", "x", "fake")
    other = Account("1", "x", "fake", ice="on", ice_servers=[SERVERS[1]])
    assert plain == other
    assert hash(plain) == hash(other)


def test_no_printed_text_has_the_password_of_a_server() -> None:
    server = IceServer("turn_tls", "turn.test", 443, "anna", "s3cret-word")
    phone = Phone("1", "x", "fake", ice="on", ice_servers=[server])
    assert "anna" in repr(server)
    for printed in (server, phone.account, phone._config, [server]):
        assert "s3cret-word" not in repr(printed) + str(printed)


@pytest.mark.parametrize(
    "bad",
    [
        IceServer("turn_udp", "turn:h", 0, "anna", "s3cret-word"),
        IceServer("turn_udp", "h", 70000, "anna", "s3cret-word"),
        IceServer("turn_udp", "h", 0, "anna", "s3cret-word\0"),
        IceServer("turn_udp", "h", 0, "anna", "s3cret-word\ud800"),
    ],
)
async def test_an_error_about_a_server_does_not_have_its_password(bad: IceServer) -> None:
    with pytest.raises(PhoneError) as refused:
        await Phone("1", "x", HOST, port=9, ice="on", ice_servers=[bad]).__aenter__()
    # what a program that does not catch it prints
    assert "s3cret-word" not in "".join(traceback.format_exception(refused.value))


def test_an_unknown_setting_or_kind_raises() -> None:
    for ice in ("relay-only", "On", "", None):
        with pytest.raises(ValueError, match="ice"):
            Phone("1", "x", "fake", ice=ice)  # type: ignore[arg-type]
    for kind in ("turn", "STUN", ""):
        with pytest.raises(ValueError, match="kind"):
            IceServer(kind, "h", 0, "u", "p")


async def test_an_account_with_an_unknown_setting_starts_no_phone() -> None:
    factory = FakeFactory()
    async with Accounts(_bridge_factory=FakeBridge().factory, _core_factory=factory) as accounts:
        with pytest.raises(ValueError, match="ice"):
            await accounts.add(Account("1", "x", "fake", ice="relay"))
        assert (accounts.list, factory.cores) == ([], [])


# --- what a phone sends


async def test_a_call_offers_what_the_account_says() -> None:
    server, offered = TurnServer("word", grants=True), {}
    async with listening(server.answer) as turn:
        for ice in SETTINGS:
            sip = SipServer()
            async with (
                listening(sip.answer) as port,
                Phone(
                    "7", "pw", HOST, port=port, ice=ice, ice_servers=[_turn(turn, "anna", "word")]
                ) as phone,
            ):
                assert await _called(phone) is CallEndKind.BUSY
            (offer,) = set(sip.offers)
            assert ("a=ice-ufrag:" in offer) == (ice != "off")
            offered[ice] = _candidates(offer)
    assert offered["off"] == []
    assert any(" typ host" in line for line in offered["on"])
    assert offered["relay_only"]
    assert all(f" {RELAYED} typ relay" in line for line in offered["relay_only"])


async def test_every_server_is_asked_with_its_own_user_and_password() -> None:
    sip, stun, a, b = SipServer(), TurnServer(""), TurnServer("word-a"), TurnServer("word-b")
    async with (
        listening(sip.answer) as port,
        listening(stun.answer) as stun_port,
        listening(a.answer) as a_port,
        listening(b.answer) as b_port,
    ):
        servers = [
            # nobody's address: whoever asks at the host of another asks nobody
            IceServer("turn_udp", "192.0.2.1", user="nobody", password="word"),
            IceServer("stun", HOST, stun_port),
            _turn(a_port, "anna", "word-a"),
            _turn(b_port, "ben", "word-b"),
        ]
        async with Phone("7", "pw", HOST, port=port, ice="on", ice_servers=servers) as phone:
            await _called(phone)
    assert set(stun.asked) == {("binding", None)}
    assert (a.users, b.users) == ({"anna"}, {"ben"})


async def test_a_server_over_tcp_and_one_over_tls_are_asked_that_way() -> None:
    first: dict[str, asyncio.Future[bytes]] = {
        kind: asyncio.get_running_loop().create_future() for kind in ("turn_tcp", "turn_tls")
    }

    async def listen(kind: str) -> asyncio.Server:
        async def read(reader: asyncio.StreamReader, writer: asyncio.StreamWriter) -> None:
            if not first[kind].done():
                first[kind].set_result(await reader.readexactly(2))
            writer.close()

        return await asyncio.start_server(read, HOST, 0)

    sip = SipServer()
    async with (
        listening(sip.answer) as port,
        await listen("turn_tcp") as tcp,
        await listen("turn_tls") as tls,
    ):
        servers = [
            IceServer(kind, HOST, server.sockets[0].getsockname()[1], "anna", "word")
            for kind, server in (("turn_tcp", tcp), ("turn_tls", tls))
        ]
        async with Phone("7", "pw", HOST, port=port, ice="on", ice_servers=servers) as phone:
            await _called(phone)
            async with asyncio.timeout(PATIENCE):
                assert await first["turn_tcp"] == b"\x00\x03"  # an Allocate request, in the clear
                assert await first["turn_tls"] == b"\x16\x03"  # a TLS handshake


# --- another list


async def test_a_new_list_is_for_the_calls_after_it() -> None:
    sip, server = SipServer(), TurnServer("new", grants=True)
    async with listening(sip.answer) as port, listening(server.answer) as turn:
        old = _turn(turn, "anna", "old")
        phone = Phone("7", "pw", HOST, port=port, ice="relay_only", ice_servers=[old])
        async with phone:
            # Without a relay a phone that may use nothing else calls nobody.
            assert await _called(phone) is CallEndKind.MEDIA
            assert (server.users, sip.offers) == ({None}, [])

            phone.set_ice_servers([_turn(turn, "ben", "new")])
            server.asked.clear()
            assert await _called(phone) is CallEndKind.BUSY
            assert server.users == {"ben"}
            assert sip.offers
            assert phone.account.ice_servers == (old,)

            phone.set_ice_servers([])
            server.asked.clear()
            assert await _called(phone) is CallEndKind.MEDIA
            assert server.asked == []
        with pytest.raises(PhoneError) as refused:
            phone.set_ice_servers([])
        assert refused.value.code is PhoneErrorCode.STOPPED


BAD = [
    ([IceServer("turn_udp", "turn:h", 0, "u", "p")], PhoneErrorCode.INVALID_ARGUMENT),
    ([IceServer("turn_udp", "", 0, "u", "p")], PhoneErrorCode.INVALID_ARGUMENT),
    ([IceServer("turn_udp", "h\0", 0, "u", "p")], PhoneErrorCode.INVALID_ARGUMENT),
    ([IceServer("turn_udp", "h", 0, "u\0", "p")], PhoneErrorCode.INVALID_ARGUMENT),
    ([IceServer("turn_udp", "h", 0, "u", "p\0")], PhoneErrorCode.INVALID_ARGUMENT),
    ([IceServer("turn_udp", "h", 65536, "u", "p")], PhoneErrorCode.INVALID_ARGUMENT),
    ([IceServer("turn_udp", "h", -1, "u", "p")], PhoneErrorCode.INVALID_ARGUMENT),
    ([IceServer("turn_udp", "h", 0, "", "p")], PhoneErrorCode.INVALID_ARGUMENT),
    ([IceServer("turn_udp", "h", 0, "u", "")], PhoneErrorCode.INVALID_ARGUMENT),
    ([IceServer("stun", "a"), IceServer("stun", "b")], PhoneErrorCode.UNSUPPORTED),
]


async def test_a_list_that_cannot_be_is_refused_and_changes_nothing() -> None:
    sip, server = SipServer(), TurnServer("word")
    async with listening(sip.answer) as port, listening(server.answer) as turn:
        servers = [_turn(turn, "anna", "word")]
        async with Phone(
            "7", "pw", HOST, port=port, ice="relay_only", ice_servers=servers
        ) as phone:
            for bad, code in BAD:
                with pytest.raises(PhoneError) as refused:
                    phone.set_ice_servers(bad)
                assert (bad, refused.value.code) == (bad, code)
                for ice in ("off", "on"):
                    never = Phone("8", "pw", HOST, port=port, ice=ice, ice_servers=bad)
                    with pytest.raises(PhoneError) as refused:
                        await never.__aenter__()
                    assert (bad, ice, refused.value.code) == (bad, ice, code)
            await _called(phone)
    assert server.users == {"anna"}


async def test_a_phone_that_has_not_started_takes_no_new_list() -> None:
    with pytest.raises(PhoneError) as refused:
        Phone("7", "pw", HOST).set_ice_servers([])
    assert refused.value.code is PhoneErrorCode.NOT_REGISTERED


# --- the way of the media


@pytest.mark.parametrize(
    ("change", "stream", "copied"),
    [
        (_abi.WS_CHANGE_ICE_INTERRUPTED, 1, (Change.ICE_INTERRUPTED, Stream.AUDIO)),
        (_abi.WS_CHANGE_ICE_FAILED, 2, (Change.ICE_FAILED, Stream.VIDEO)),
        (_abi.WS_CHANGE_ICE_RESTORED, 2, (Change.ICE_RESTORED, Stream.VIDEO)),
        (_abi.WS_CHANGE_ICE_RESTORED, 9, (Change.ICE_RESTORED, None)),
        (_abi.WS_CHANGE_HELD, 0, (Change.HELD, None)),
    ],
)
async def test_the_cores_word_on_a_way_is_copied_with_its_stream(
    change: int, stream: int, copied: tuple[Change, Stream | None]
) -> None:
    registration = _abi.WsRegistration(state=_abi.WS_REG_REGISTERED, reason=b"")
    call = _abi.WsCallInfo(id=7, direction=_abi.WS_OUTGOING, state=_abi.WS_CALL_ACTIVE)
    event = _abi.WsEvent(
        kind=_abi.WS_EVENT_CALL,
        change=change,
        ice_stream=stream,
        registration=ctypes.pointer(registration),
        call=ctypes.pointer(call),
    )
    core = Core.make(CoreConfig("1", "x", "fake"), asyncio.get_running_loop(), lambda _event: None)
    copy = core._convert(event)
    assert isinstance(copy, CoreEvent)
    assert (copy.change, copy.stream) == copied


async def test_a_call_shows_the_way_of_each_stream() -> None:
    normal, interrupted, failed = MediaPath.NORMAL, MediaPath.INTERRUPTED, MediaPath.FAILED
    steps = [
        # what the Core says, then what the call shows of its audio and its video
        (Change.ICE_INTERRUPTED, Stream.AUDIO, (interrupted, normal)),
        (Change.ICE_FAILED, Stream.VIDEO, (interrupted, failed)),
        (Change.HELD, None, (interrupted, failed)),
        (Change.ICE_RESTORED, None, (interrupted, failed)),  # a stream this package does not know
        (Change.ICE_RESTORED, Stream.AUDIO, (normal, failed)),
        (Change.ICE_RESTORED, Stream.VIDEO, (normal, normal)),
    ]
    factory = FakeFactory()
    async with Phone("1001", "x", "fake", _core_factory=factory) as phone:
        core = factory.cores[0]
        core.post_call(Change.CREATED, 7, CallState.CALLING, direction=Direction.OUTGOING)
        (call,) = phone.calls
        assert (call.audio_path, call.video_path) == (normal, normal)
        for change, stream, shown in steps:
            core.post_call(change, 7, CallState.ACTIVE, direction=Direction.OUTGOING, stream=stream)
            assert (change, stream, call.audio_path, call.video_path) == (change, stream, *shown)


async def test_accounts_tells_a_change_of_the_way_as_a_call_event() -> None:
    factory = FakeFactory()
    async with Accounts(_bridge_factory=FakeBridge().factory, _core_factory=factory) as accounts:
        await accounts.add(Account("1", "x", "fake", ice="on"))
        core, events = factory.cores[0], accounts.events()
        core.post_call(Change.CREATED, 7, CallState.ACTIVE, answered=True)
        core.post_call(Change.ICE_INTERRUPTED, 7, CallState.ACTIVE, stream=Stream.AUDIO)
        async with asyncio.timeout(PATIENCE):
            kinds = []
            async for event in events:
                kinds.append(event.kind)
                if event.kind == "call":
                    break
        assert kinds.count("call") == 1
        assert event.call is not None
        assert event.call.audio_path is MediaPath.INTERRUPTED


async def test_a_way_that_is_not_found_is_shown() -> None:
    """It takes the 15 s that the Core gives a call to find its way."""
    async with listening(lambda _packet: None) as silent:
        sip = SipServer(answer_with_ice(silent))
        async with (
            listening(sip.answer) as port,
            Phone("7", "pw", HOST, port=port, ice="on") as phone,
        ):
            call = await asyncio.wait_for(phone.dial("1003"), PATIENCE)
            assert call.audio_path is MediaPath.NORMAL
            await _until(lambda: call.audio_path is not MediaPath.NORMAL)
            assert (call.audio_path, call.video_path) == (MediaPath.FAILED, MediaPath.NORMAL)
            assert call.state is CallState.ACTIVE
