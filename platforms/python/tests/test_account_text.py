"""The text of an account, which is what a log gets of it: everything but the password."""

from __future__ import annotations

import dataclasses
import pickle

from wisesip import Account, AccountEvent

PASSWORD = "s3cret-pw"
FULL = Account(
    "1001", PASSWORD, "pbx.test", 5070, "tls", "edge.test:5061", "required", key_exchange="dtls"
)


def test_the_text_of_an_account_leaves_the_password_out() -> None:
    event = AccountEvent(FULL, "registration")
    for text in (repr(FULL), str(FULL), f"{FULL}", repr([FULL]), repr(event)):
        assert PASSWORD not in text
        assert "password" not in text


def test_the_text_of_an_account_has_every_other_field() -> None:
    # A field that is added later has to be in the text, or left out here with a reason.
    named = [f.name for f in dataclasses.fields(Account) if f.name != "password"]
    fields = ", ".join(f"{name}={getattr(FULL, name)!r}" for name in named)
    assert repr(FULL) == f"Account({fields})"


def test_the_password_is_still_in_a_copy_and_in_a_saved_account() -> None:
    assert dataclasses.replace(FULL, port=5071).password == PASSWORD
    assert Account(**dataclasses.asdict(FULL)).password == PASSWORD
    assert pickle.loads(pickle.dumps(FULL)).password == PASSWORD
    assert FULL == Account("1001", "another", "pbx.test")  # user and domain only (R10)
