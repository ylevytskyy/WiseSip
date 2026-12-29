#!/usr/bin/env python3
"""Call a `wisesip listen --auto-answer` whose STUN server never answers, through the test proxy, twice.

Usage: python3 -I scripts/silent-stun-caller.py <proxy's ip> <user>

The first call is cancelled 0.3 s after its 180: the 180 must have come within 200 ms, and the 487 within 200 ms of the
CANCEL. The second must be answered within 1.3 s of its INVITE, and not before 0.9 s, which shows that it did wait. Exit
0: all as it must be, 1: not.
"""
import re
import socket
import sys
import time

proxy, user = sys.argv[1:3]
sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
sock.connect((proxy, 5060))
ip, port = sock.getsockname()
SDP = f"v=0\r\no=- 1 1 IN IP4 {ip}\r\ns=-\r\nc=IN IP4 {ip}\r\nt=0 0\r\nm=audio 40000 RTP/AVP 0\r\n"


def send(method, call, branch, cseq, to="", body=""):
    head = [f"{method} sip:{user}@{proxy} SIP/2.0", f"Via: SIP/2.0/UDP {ip}:{port};rport;branch=z9hG4bK{call}{branch}",
            "Max-Forwards: 70", f"From: <sip:7@{proxy}>;tag=7", to or f"To: <sip:{user}@{proxy}>",
            f"Call-ID: {call}@{ip}", f"CSeq: {cseq} {method}", f"Contact: <sip:7@{ip}:{port}>"]
    head += ["Content-Type: application/sdp"] if body else []
    sock.send("\r\n".join(head + [f"Content-Length: {len(body)}", "", body]).encode())
    return time.monotonic()


def answer(call, status, cseq, since):
    """The seconds from `since` to this response, and its To line."""
    sock.settimeout(5)
    while True:
        try:
            text = sock.recv(65535).decode()
        except socket.timeout:
            sys.exit(f"no {status} to {cseq}")
        if text.startswith(f"SIP/2.0 {status}") and f"Call-ID: {call}@" in text and f"CSeq: {cseq}" in text:
            return time.monotonic() - since, re.search(r"^To: .*?(?=\r)", text, re.M).group(0)


def check(what, took, least, most):
    print(f"{what} after {took * 1000:.0f} ms")
    if not least <= took <= most:
        print(f"FAIL {what} after {took:.2f} s, not {least} to {most} s")
        sys.exit(1)


mark = f"{time.time():.0f}"
sent = send("INVITE", f"a{mark}", "i", 1, body=SDP)
took, to = answer(f"a{mark}", 180, "1 INVITE", sent)
check("180", took, 0, 0.2)
time.sleep(0.3)
sent = send("CANCEL", f"a{mark}", "i", 1)
took, _ = answer(f"a{mark}", 487, "1 INVITE", sent)
check("487 to a CANCEL while it asks", took, 0, 0.2)
send("ACK", f"a{mark}", "i", 1, to)

sent = send("INVITE", f"b{mark}", "i", 1, body=SDP)
took, to = answer(f"b{mark}", 200, "1 INVITE", sent)
check("200", took, 0.9, 1.3)
send("ACK", f"b{mark}", "a", 1, to)
sent = send("BYE", f"b{mark}", "b", 2, to)
answer(f"b{mark}", 200, "2 BYE", sent)
