"""The encryption of a phone's media: what the app names reaches the library, and a phone that could
only send plain media when it was told to encrypt is never made."""

from __future__ import annotations

import asyncio
from typing import Any

import pytest
from fake_core import FakeBridge, FakeFactory

from wisesip import Account, Accounts, Phone, PhoneError, RegistrationState, _abi
from wisesip._core import Core, CoreConfig, CoreEvent

ENCRYPTIONS = {
    "off": _abi.WS_MEDIA_ENCRYPTION_OFF,
    "optional": _abi.WS_MEDIA_ENCRYPTION_OPTIONAL,
    "required": _abi.WS_MEDIA_ENCRYPTION_REQUIRED,
}
KEYS = {"sdes": _abi.WS_KEY_EXCHANGE_SDES, "dtls": _abi.WS_KEY_EXCHANGE_DTLS}


def _accounts(factory: FakeFactory) -> Accounts:
    return Accounts(_bridge_factory=FakeBridge().factory, _core_factory=factory)


@pytest.mark.parametrize("keys", KEYS)
@pytest.mark.parametrize("encryption", ENCRYPTIONS)
async def test_the_library_is_given_both_settings(
    encryption: str, keys: str, monkeypatch: pytest.MonkeyPatch
) -> None:
    given: list[tuple[int, int, int]] = []

    def start(config: Any, _callbacks: Any, _out: Any) -> int:
        native = config._obj
        given.append((native.transport, native.media_encryption, native.key_exchange))
        return _abi.WS_ERR_UNSUPPORTED

    monkeypatch.setattr(_abi.lib, "ws_phone_start", start)
    phone = Phone(
        "1001", "x", "fake", transport="tls", media_encryption=encryption, key_exchange=keys
    )
    with pytest.raises(PhoneError):
        await phone.__aenter__()
    assert given == [(_abi.WS_TRANSPORT_TLS, ENCRYPTIONS[encryption], KEYS[keys])]


async def test_a_phone_that_names_neither_setting_is_off_and_sdes() -> None:
    factory = FakeFactory()
    async with Phone("1001", "x", "fake", _core_factory=factory) as phone:
        assert (phone.account.media_encryption, phone.account.key_exchange) == ("off", "sdes")
    assert (factory.cores[0].config.media_encryption, factory.cores[0].config.key_exchange) == (
        "off",
        "sdes",
    )


async def test_accounts_hands_the_settings_of_each_account_to_its_phone() -> None:
    factory = FakeFactory()
    async with _accounts(factory) as accounts:
        one = Account(
            "1", "x", "fake", transport="tls", media_encryption="required", key_exchange="dtls"
        )
        phone = await accounts.add(one)
        await accounts.add(Account("2", "x", "fake"))
        assert (phone.account.media_encryption, phone.account.key_exchange) == ("required", "dtls")
    settings = [
        (c.transport, c.port, c.media_encryption, c.key_exchange)
        for c in (core.config for core in factory.cores)
    ]
    assert settings == [("tls", 5061, "required", "dtls"), ("udp", 5060, "off", "sdes")]


def test_the_settings_do_not_make_another_account() -> None:
    plain = Account("1", "x", "fake")
    encrypted = Account(
        "1", "x", "fake", transport="tls", media_encryption="required", key_exchange="dtls"
    )
    assert plain == encrypted
    assert hash(plain) == hash(encrypted)


@pytest.mark.parametrize("transport", ["udp", "tcp"])
@pytest.mark.parametrize("encryption", ["optional", "required"])
async def test_encryption_without_tls_raises_and_no_phone_starts(
    encryption: str, transport: str
) -> None:
    factory = FakeFactory()
    with pytest.raises(ValueError, match="tls"):
        Phone("1", "x", "fake", transport=transport, media_encryption=encryption)
    async with _accounts(factory) as accounts:
        account = Account("1", "x", "fake", transport=transport, media_encryption=encryption)
        with pytest.raises(ValueError, match="tls"):
            await accounts.add(account)
        assert accounts.list == []
        assert factory.cores == []
        await accounts.add(Account("1", "x", "fake", transport=transport))
        assert len(accounts.list) == 1


def test_an_unknown_setting_raises() -> None:
    with pytest.raises(ValueError, match="media_encryption"):
        Phone("1", "x", "fake", transport="tls", media_encryption="Required")
    with pytest.raises(ValueError, match="key_exchange"):
        Phone("1", "x", "fake", transport="tls", media_encryption="required", key_exchange="zrtp")
    with pytest.raises(ValueError, match="key_exchange"):
        Phone("1", "x", "fake", key_exchange="zrtp")


@pytest.mark.parametrize(
    ("transport", "given", "port"),
    [
        ("udp", {}, 5060),
        ("tcp", {}, 5060),
        ("tls", {}, 5061),
        ("tls", {"port": 5060}, 5060),
        ("udp", {"port": 5070}, 5070),
        ("tls", {"port": 0}, 0),
    ],
)
async def test_the_port_that_is_not_given_is_the_transports(
    transport: str, given: dict[str, int], port: int
) -> None:
    factory = FakeFactory()
    assert Account("1", "x", "fake", transport=transport, **given).port == port
    async with Phone(
        "1", "x", "fake", transport=transport, _core_factory=factory, **given
    ) as phone:
        assert phone.account.port == port
    assert factory.cores[0].config.port == port


async def test_the_library_itself_refuses_encryption_without_tls() -> None:
    """Below `Phone`'s own check, so that a lost check could not turn into plain media."""
    failed = asyncio.get_running_loop().create_future()

    def on_event(event: CoreEvent) -> None:
        if event.registration.state is RegistrationState.FAILED and not failed.done():
            failed.set_result(event.registration.reason)

    config = CoreConfig("1", "x", "127.0.0.1", port=9, media_encryption="required")
    core = Core.start(config, asyncio.get_running_loop(), on_event)
    try:
        assert "TLS" in await asyncio.wait_for(failed, 10)
    finally:
        await core.stop()
