#!/usr/bin/env python3
"""Check that a capture taken on the PBX holds one SRTP audio call and nothing in the clear.

Usage: python3 -I scripts/srtp-capture-check.py <pcap> <user,user> <plain-hashes>...

The pcap has every UDP packet of the PBX's media port range during the call. Two legs are expected: two even
ports (SRTP), each with traffic both ways, and the odd port above each (SRTCP). Exit 0: all checks pass.
"""
import hashlib
import struct
import sys

PORTS = range(10100, 10200)
MIN_PACKETS = 100
RTP_HEADER, PCMU_FRAME, TAG = 12, 160, 10


def udp_packets(data):
    """(source port, destination port, payload) of each UDP packet of an Ethernet pcap."""
    order = {b"\xd4\xc3\xb2\xa1": "<", b"\xa1\xb2\xc3\xd4": ">"}.get(data[:4])
    if order is None or struct.unpack(order + "I", data[20:24])[0] != 1:
        sys.exit("FAIL not an Ethernet pcap")
    at = 24
    while at + 16 <= len(data):
        size = struct.unpack(order + "I", data[at + 8:at + 12])[0]
        frame = data[at + 16:at + 16 + size]
        at += 16 + size
        # The capture filter takes UDP only: anything else here would go unchecked.
        if frame[12:14] != b"\x08\x00" or frame[23] != 17:
            sys.exit("FAIL a frame that is not UDP over IPv4")
        udp = frame[14 + (frame[14] & 15) * 4:]
        source, target, length = struct.unpack(">HHH", udp[:6])
        yield source, target, udp[8:length]


def is_plain_rtcp(payload):
    """Whether the payload is a whole chain of RTCP packets. SRTCP is not: only its first header is readable,
    and the index and tag come after the last packet."""
    at = 0
    while at + 4 <= len(payload):
        if payload[at] >> 6 != 2 or not 192 <= payload[at + 1] <= 223:
            return False
        at += 4 * (1 + struct.unpack(">H", payload[at + 2:at + 4])[0])
    return at == len(payload)


def main():
    pcap, users = sys.argv[1], sys.argv[2].split(",")
    plain = set()
    for path in sys.argv[3:]:
        with open(path) as f:
            lines = f.read().split()
        if len(lines) < MIN_PACKETS:
            sys.exit(f"FAIL {path} has {len(lines)} hashes, below {MIN_PACKETS}")
        plain.update(lines)
    # Each kind of problem, with how often it came and where it came first.
    flows, problems = {}, {}
    with open(pcap, "rb") as f:
        packets = list(udp_packets(f.read()))
    for number, (source, target, payload) in enumerate(packets):
        to_pbx = target in PORTS
        port = target if to_pbx else source
        flow = (port, "to PBX" if to_pbx else "from PBX")
        flows[flow] = flows.get(flow, 0) + 1

        def bad(why):
            count, first = problems.get(why, (0, f"first in packet {number}, {flow[0]} {flow[1]}"))
            problems[why] = (count + 1, first)

        if len(payload) < RTP_HEADER or payload[0] >> 6 != 2:
            bad("neither RTP nor RTCP")
        elif port % 2:
            if len(payload) < 8 + 4 + TAG or not payload[-TAG - 4] & 0x80:
                bad("RTCP without the SRTCP E-bit")
            if is_plain_rtcp(payload):
                bad("plain RTCP")
            if any(user.encode() + b"@" in payload for user in users):
                bad("RTCP names the user in the clear")
        else:
            if payload[1] & 0x7F != 0:
                bad(f"payload type {payload[1] & 0x7F}, not PCMU")
            if len(payload) != RTP_HEADER + PCMU_FRAME + TAG:
                bad(f"{len(payload)} bytes, not {RTP_HEADER + PCMU_FRAME + TAG}")
            for end in (RTP_HEADER + PCMU_FRAME, len(payload)):
                if hashlib.sha256(payload[RTP_HEADER:end]).hexdigest() in plain:
                    bad("a plain payload")
                    break
    for flow, count in sorted(flows.items()):
        print(f"{flow[0]} {flow[1]}: {count} packets")
    print(f"{len(plain)} plain payload hashes looked for in {len(packets)} packets")
    rtp_ports = sorted({port for port, _ in flows if port % 2 == 0})
    if len(rtp_ports) != 2:
        problems[f"{len(rtp_ports)} RTP ports, not the two legs of one call"] = (1, "whole capture")
    for port in rtp_ports:
        for way in ("to PBX", "from PBX"):
            if flows.get((port, way), 0) < MIN_PACKETS:
                problems[f"{flows.get((port, way), 0)} RTP packets on {port} {way}, below {MIN_PACKETS}"] = (1, "whole capture")
            if not flows.get((port + 1, way)):
                problems[f"no RTCP on {port + 1} {way}"] = (1, "whole capture")
    for why, (count, first) in problems.items():
        print(f"FAIL {why}: {count} times, {first}")
    if problems:
        sys.exit(f"FAIL {len(problems)} kinds of problem in the capture")
    print("OK every media packet is SRTP or SRTCP")


main()
