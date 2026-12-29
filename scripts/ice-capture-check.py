#!/usr/bin/env python3
"""Check a capture taken at a client that made one audio call over UDP.

Usage: python3 -I scripts/ice-capture-check.py <pair|pair-elsewhere|plain> <pcap> <client's ip>[,<ip>] [<the client's ICE line>
           [<NAT64 prefix, of 96 bits>]]

pair            The call used ICE: before the client's first RTP both sides had sent a check signed with the other's
                password and the client had a signed answer; its RTP and RTCP went only where ICE chose. For RTCP on a
                port of its own the client's check and its answer are enough.
pair-elsewhere  The same, and the address in the far end's SDP is another one than the chosen one.
plain           The client offered ICE and the far end did not take it: no STUN at all, RTP to the SDP's address.

An address of the NAT64 prefix stands for the IPv4 address in it. The pcap is of `tcpdump -i any -w`. SIP is read from it, and so are the passwords. Exit 0: all checks pass, 1: one
failed, 2: the capture cannot be judged.
"""
import hashlib
import hmac
import ipaddress
import re
import struct
import sys

MIN_PACKETS = 100
REQUEST, SUCCESS = 0x0001, 0x0101
USERNAME, INTEGRITY = 0x0006, 0x0008


def unusable(why):
    print(f"cannot judge the capture: {why}")
    sys.exit(2)


def fail(why):
    print(f"FAIL {why}")
    sys.exit(1)


def as_said(address, prefix):
    """The address as text, and an IPv4 address where one of the NAT64 `prefix` stands for it."""
    address = ipaddress.ip_address(address)
    if prefix and address.version == 6 and address.packed[:12] == ipaddress.ip_address(prefix).packed[:12]:
        address = ipaddress.ip_address(address.packed[12:])
    return str(address)


def udp_packets(data, prefix):
    """((source ip, port), (target ip, port), payload) of each UDP packet, in order."""
    order = {b"\xd4\xc3\xb2\xa1": "<", b"\xa1\xb2\xc3\xd4": ">"}.get(data[:4])
    link = order and struct.unpack(order + "I", data[20:24])[0]
    if link not in (113, 276):
        unusable(f"link type {link}")
    head, kind = (16, 14) if link == 113 else (20, 0)
    at = 24
    while at + 16 <= len(data):
        size = struct.unpack(order + "I", data[at + 8:at + 12])[0]
        frame = data[at + 16:at + 16 + size]
        at += 16 + size
        ip = frame[head:]
        if frame[kind:kind + 2] == b"\x86\xdd" and len(ip) >= 48 and ip[6] in (17, 44):
            if ip[6] == 44:
                unusable("a packet in fragments")
            udp, ends = ip[40:], (ip[8:24], ip[24:40])
        elif frame[kind:kind + 2] == b"\x08\x00" and len(ip) >= 28 and ip[9] == 17:
            if struct.unpack(">H", ip[6:8])[0] & 0x3FFF:
                unusable("a packet in fragments")
            udp, ends = ip[(ip[0] & 15) * 4:], (ip[12:16], ip[16:20])
        else:
            continue
        source, target, length = struct.unpack(">HHH", udp[:6])
        address = [as_said(end, prefix) for end in ends]
        yield (address[0], source), (address[1], target), udp[8:length]


def attributes(message):
    """(type, value, offset) of each attribute of a STUN message."""
    at = 20
    while at + 4 <= len(message):
        kind, size = struct.unpack(">HH", message[at:at + 4])
        yield kind, message[at + 4:at + 4 + size], at
        at += 4 + (size + 3) // 4 * 4


def is_signed(message, password):
    for kind, value, at in attributes(message):
        if kind == INTEGRITY:
            text = message[:2] + struct.pack(">H", at + 24 - 20) + message[4:at]
            return hmac.compare_digest(hmac.new(password.encode(), text, hashlib.sha1).digest(), value)
    return False


class Side:
    """One side's SDP."""

    def __init__(self, sdp):
        def one(pattern, default=None):
            found = re.search(pattern, sdp, re.M)
            return found.group(1) if found else default
        self.address = (as_said(one(r"^c=IN IP[46] (\S+)"), None), int(one(r"^m=audio (\d+)", 0)))
        self.ports = {int(port) for port in re.findall(r"^a=candidate:.* (\d+) typ host", sdp, re.M)}
        self.ufrag, self.password = one(r"^a=ice-ufrag:(\S+)"), one(r"^a=ice-pwd:(\S+)")
        self.muxed = bool(re.search(r"^a=rtcp-mux\r?$", sdp, re.M))
        self.candidates = {(as_said(ip, None), int(port)): int(component) for component, ip, port in
                           re.findall(r"^a=candidate:\S+ (\d) UDP \d+ (\S+) (\d+) typ", sdp, re.M | re.I)}


def main():
    mode, path, client = sys.argv[1:4]
    client = {as_said(ip, None) for ip in client.split(",")}
    with open(path, "rb") as f:
        packets = list(udp_packets(f.read(), sys.argv[5] if len(sys.argv) > 5 else None))
    ours = theirs = None
    for source, _, payload in packets:
        head, _, body = payload.partition(b"\r\n\r\n")
        if b"application/sdp" not in head:
            continue
        if source[0] in client and head.startswith(b"INVITE "):
            ours = Side(body.decode())
        elif source[0] not in client and head.startswith(b"SIP/2.0 200") and theirs is None:
            theirs = Side(body.decode())
    if not ours or not theirs or not ours.password:
        unusable("no offer with ICE and its answer")

    # Everything else of the client's sockets, whatever its address there.
    ports = ours.ports
    sent, received, checks = [], [], 0
    is_checked, checked_by, answered = set(), set(), set()
    for source, target, payload in packets:
        out = source[1] in ports and (target[1] not in ports or source[0] in client)
        if not out and target[1] not in ports or not payload:
            continue
        far = target if out else source
        if payload[0] < 4 and payload[4:8] == b"\x21\x12\xa4\x42":
            checks += 1
            kind = struct.unpack(">H", payload[:2])[0]
            if mode == "plain":
                fail(f"STUN between {source} and {target}")
            if not theirs.password:
                continue
            asked, asker = (theirs, ours) if out == (kind == REQUEST) else (ours, theirs)
            if not is_signed(payload, asked.password):
                continue
            names = {k: v for k, v, _ in attributes(payload)}
            if kind == REQUEST and names.get(USERNAME) == f"{asked.ufrag}:{asker.ufrag}".encode():
                (is_checked if out else checked_by).add(far)
            elif kind == SUCCESS and not out:
                answered.add(far)
        elif payload[0] >> 6 == 2:
            rtcp = 192 <= payload[1] <= 223
            if out:
                sent.append((far, rtcp))
                if mode == "plain":
                    continue
                if far not in is_checked or far not in answered:
                    fail(f"{'RTCP' if rtcp else 'RTP'} to {far} before it had answered a check")
                # Asterisk makes none of its own for RTCP when we have chosen its pair by then.
                if not rtcp and far not in checked_by:
                    fail(f"RTP to {far} before that address had sent a check")
            else:
                received.append((far, rtcp))

    to = {rtcp: {far for far, kind in sent if kind == rtcp} for rtcp in (False, True)}
    if mode == "plain":
        if theirs.password:
            unusable("the far end took ICE")
        chosen = theirs.address
        control = (chosen[0], chosen[1] + (0 if theirs.muxed else 1))
    else:
        if not theirs.password:
            fail("the far end did not take ICE")
        line = re.search(r"remote=\[?([\da-f.:]+?)\]?:(\d+)$", sys.argv[4])
        if not line:
            fail("the client did not say which pair it has")
        chosen = (as_said(line.group(1), None), int(line.group(2)))
        if mode == "pair-elsewhere" and chosen == theirs.address:
            unusable("the pair is the SDP's own address")
        if theirs.candidates.get(chosen) != 1:
            fail(f"{chosen} is no candidate for RTP: {theirs.candidates}")
        control = chosen
        if not theirs.muxed:
            control = next(iter(to[True]), None)
            if theirs.candidates.get(control) != 2:
                fail(f"RTCP to {control}, which is no candidate for it")
    if to[False] != {chosen}:
        fail(f"RTP went to {to[False]}, not only to {chosen}")
    if to[True] != {control}:
        fail(f"RTCP went to {to[True]}, not only to {control}")
    counts = [sum(1 for _, rtcp in way if not rtcp) for way in (sent, received)]
    if min(counts) < MIN_PACKETS:
        fail(f"{counts[0]} RTP packets sent and {counts[1]} received")
    print(f"RTP {counts[0]} out, {counts[1]} in, to {chosen[0]}:{chosen[1]}, SDP {theirs.address[0]}:{theirs.address[1]}, "
          f"RTCP to port {control[1]}, {checks} STUN messages")


main()
