"""Servers for the ICE tests, on the loopback interface and the test's own event loop: a STUN and
TURN server that looks at passwords, and the SIP server of one phone."""

from __future__ import annotations

import asyncio
import contextlib
import hashlib
import hmac
import struct
from collections.abc import AsyncIterator, Callable

HOST = "127.0.0.1"
# what a TurnServer grants, as a candidate line has it; nothing is there
RELAYED = "192.0.2.77 50000"
_REALM = "test"


class _Socket(asyncio.DatagramProtocol):
    def __init__(self, answer: Callable[[bytes], bytes | None]) -> None:
        self._answer = answer

    def connection_made(self, transport: asyncio.BaseTransport) -> None:
        self._transport = transport

    def datagram_received(self, data: bytes, addr: tuple[str, int]) -> None:
        reply = self._answer(data)
        if reply is not None:
            self._transport.sendto(reply, addr)  # type: ignore[attr-defined]


@contextlib.asynccontextmanager
async def listening(answer: Callable[[bytes], bytes | None]) -> AsyncIterator[int]:
    """A UDP port; what `answer` makes of a packet goes back to its sender."""
    transport, _ = await asyncio.get_running_loop().create_datagram_endpoint(
        lambda: _Socket(answer), local_addr=(HOST, 0)
    )
    try:
        yield transport.get_extra_info("sockname")[1]
    finally:
        transport.close()


def _attribute(kind: int, value: bytes) -> bytes:
    return struct.pack("!HH", kind, len(value)) + value + bytes(-len(value) % 4)


def _hidden(address: bytes, port: int) -> bytes:
    """An IPv4 address as the XOR- attributes have it."""
    cookie = bytes.fromhex("2112a442")
    return struct.pack("!BBH", 0, 1, port ^ 0x2112) + bytes(
        a ^ b for a, b in zip(address, cookie, strict=True)
    )


def _signature(message: bytes, user: str, password: str) -> bytes:
    """RFC 8489 14.5: over all of the message before the attribute, with a length that ends
    behind it."""
    key = hashlib.md5(f"{user}:{_REALM}:{password}".encode()).digest()
    signed = message[:2] + struct.pack("!H", len(message) + 24 - 20) + message[4:]
    return hmac.new(key, signed, hashlib.sha1).digest()


def _message(kind: int, request: bytes, body: bytes) -> bytes:
    return struct.pack("!HH", kind, len(body)) + request[4:20] + body


class TurnServer:
    """It looks whether the password of a request is `password`. It relays nothing; with `grants`
    whoever has the right password gets the address RELAYED, else it refuses all the same.
    `asked` has the method of each request, and its user when the password was right."""

    def __init__(self, password: str, *, grants: bool = False) -> None:
        self._password = password
        self._grants = grants
        self.asked: list[tuple[str, str | None]] = []

    @property
    def users(self) -> set[str | None]:
        """Who asked for an address with the right password; None stands for a wrong one."""
        return {user for method, user in self.asked if method == "allocate"}

    def answer(self, packet: bytes) -> bytes | None:
        (kind,) = struct.unpack_from("!H", packet)
        if kind == 0x0001:
            self.asked.append(("binding", None))
        if kind != 0x0003:
            return None
        at, user = 20, ""
        while at + 4 <= len(packet):
            attribute, length = struct.unpack_from("!HH", packet, at)
            value = packet[at + 4 : at + 4 + length]
            if attribute == 0x0006:
                user = value.decode()
            if attribute == 0x0008:
                right = value == _signature(packet[:at], user, self._password)
                self.asked.append(("allocate", user if right else None))
                return self._grant(packet, user) if right and self._grants else _refusal(packet, 3)
            at += 4 + length + -length % 4
        return _refusal(packet, 1)

    def _grant(self, request: bytes, user: str) -> bytes:
        """The relayed address, the caller's own (made up) and the lifetime."""
        body = (
            _attribute(0x0016, _hidden(bytes([192, 0, 2, 77]), 50000))
            + _attribute(0x0020, _hidden(bytes([198, 51, 100, 7]), 40000))
            + _attribute(0x000D, struct.pack("!I", 600))
        )
        signature = _signature(_message(0x0103, request, body), user, self._password)
        return _message(0x0103, request, body + _attribute(0x0008, signature))


def _refusal(request: bytes, code: int) -> bytes:
    """401 or 403."""
    return _message(
        0x0113,
        request,
        _attribute(0x0009, bytes([0, 0, 4, code]))
        + _attribute(0x0014, _REALM.encode())
        + _attribute(0x0015, b"nonce"),
    )


class SipServer:
    """It registers the phone and answers its calls with the SDP `description`, or refuses them
    with 486. `offers` has the call description of every INVITE, `contacts` the Contact of every
    REGISTER."""

    def __init__(self, description: str = "") -> None:
        self._description = description
        self.offers: list[str] = []
        self.contacts: list[str] = []

    def answer(self, packet: bytes) -> bytes | None:
        head, _, body = packet.decode().partition("\r\n\r\n")
        first, *lines = head.split("\r\n")
        method, *rest = first.split(" ")
        if method in ("ACK", "SIP/2.0", ""):
            return None

        def of(name: str) -> list[str]:
            return [line for line in lines if line.lower().startswith(name.lower() + ":")]

        if method == "REGISTER":
            self.contacts += of("Contact")
        status, answer = "200 OK", ""
        if method == "INVITE":
            self.offers.append(body)
            status, answer = ("200 OK" if self._description else "486 Busy Here"), self._description
        reply = [
            f"SIP/2.0 {status}",
            *of("Via"),
            *of("From"),
            *(to if ";tag=" in to else to + ";tag=far" for to in of("To")),
            *of("Call-ID"),
            *of("CSeq"),
            "Expires: 600",
            *([f"Contact: <{rest[0]}>"] if method == "INVITE" else of("Contact")),
            *(["Content-Type: application/sdp"] if answer else []),
            f"Content-Length: {len(answer)}",
        ]
        return ("\r\n".join(reply) + "\r\n\r\n" + answer).encode()


def answer_with_ice(port: int) -> str:
    """The answer of a far end with ICE and one address, HOST:port."""
    lines = [
        "v=0",
        f"o=- 1 1 IN IP4 {HOST}",
        "s=-",
        f"c=IN IP4 {HOST}",
        "t=0 0",
        "a=ice-ufrag:farr",
        "a=ice-pwd:farawayfarawayfaraway1234",
        f"m=audio {port} RTP/AVP 0",
        "a=rtcp-mux",
        "a=sendrecv",
        f"a=candidate:1 1 UDP 2130706431 {HOST} {port} typ host",
    ]
    return "".join(line + "\r\n" for line in lines)
