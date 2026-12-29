"""A device that changes its network, down to the registration that a phone sends from there."""

from __future__ import annotations

import asyncio

import pytest
from fake_core import FakeBridge, FakeFactory
from ice_servers import HOST, SipServer, listening

from wisesip import Account, Accounts, Phone, PhoneError, PhoneErrorCode, RegistrationState

PATIENCE = 30.0


async def test_a_phone_that_follows_the_device_registers_from_the_other_network() -> None:
    sip = SipServer()
    async with listening(sip.answer) as port:
        async with Phone("7", "pw", HOST, port=port, follows_network_changes=True) as phone:
            before = sip.contacts[-1]
            phone.network_changed()
            async with asyncio.timeout(PATIENCE):
                while sip.contacts[-1] == before:
                    await asyncio.sleep(0.02)
            assert phone.registration.state is RegistrationState.REGISTERED
        with pytest.raises(PhoneError) as refused:
            phone.network_changed()
        assert refused.value.code is PhoneErrorCode.STOPPED


async def test_a_phone_that_does_not_is_not_moved() -> None:
    sip = SipServer()
    async with listening(sip.answer) as port, Phone("7", "pw", HOST, port=port) as phone:
        with pytest.raises(PhoneError) as refused:
            phone.network_changed()
        assert refused.value.code is PhoneErrorCode.WRONG_STATE


async def test_accounts_hands_the_choice_of_each_account_to_its_phone() -> None:
    factory = FakeFactory()
    async with Accounts(_bridge_factory=FakeBridge().factory, _core_factory=factory) as accounts:
        await accounts.add(Account("1", "x", "fake", follows_network_changes=True))
        await accounts.add(Account("2", "x", "fake"))
    assert [core.config.follows_network_changes for core in factory.cores] == [True, False]
