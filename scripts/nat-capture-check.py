#!/usr/bin/env python3
"""Check a capture taken at a router, or at a client, of the two-router network (scripts/lib/routers-rig.sh).

Usage: python3 -I scripts/nat-capture-check.py <mode> <pcap> <inner ip> <outer ip> ...

media <pcap> <client> <router's outer> <far end>
        The client's description names the router's outer address; every RTP and RTCP packet outside is between that
        address and the far end's, with at least 100 RTP packets each way, and so is every one inside.
kept <pcap> <client> <router's outer> <STUN server> <table> <seconds>
        The client's answer came that long after its 180, and the last `conntrack -L` in <table> before the answer, at
        most 5 s old, has a flow to the STUN server whose outer port is the one named in the answer. Each listing there
        ends with a line `at <time>`.
offered <pcap> <client> <STUN server>
        The first INVITE left within 1.1 s of the first question to a STUN server that never answers.
relayed <pcap> <client> <router's outer> <TURN server> <any|only> [<ip:port> of a SIP server]...
        No RTP or RTCP packet goes by itself; in the TURN server's channels, outside, there are at least 100 RTP packets
        each way. With `only`, the client's descriptions name no address but the TURN server's, no candidate but relayed
        ones, no packet to it (such as an RTCP report) has the client's own, and the client sends UDP to nobody but it
        and the SIP servers.

The pcap is of `tcpdump -i any -w`. Exit 0: all checks pass, 1: one failed, 2: the capture cannot be judged.
"""
import re
import struct
import sys

MIN_PACKETS = 100


def unusable(why):
    print(f"cannot judge the capture: {why}")
    sys.exit(2)


def fail(why):
    print(f"FAIL {why}")
    sys.exit(1)


def udp_packets(path):
    """(time, (source ip, port), (target ip, port), payload) of each UDP packet over IPv4, in order."""
    with open(path, "rb") as f:
        data = f.read()
    order = {b"\xd4\xc3\xb2\xa1": "<", b"\xa1\xb2\xc3\xd4": ">"}.get(data[:4])
    link = order and struct.unpack(order + "I", data[20:24])[0]
    if link not in (113, 276):
        unusable(f"link type {link}")
    head, kind = (16, 14) if link == 113 else (20, 0)
    at = 24
    while at + 16 <= len(data):
        seconds, micros, size = struct.unpack(order + "III", data[at:at + 12])
        frame = data[at + 16:at + 16 + size]
        at += 16 + size
        ip = frame[head:]
        if frame[kind:kind + 2] != b"\x08\x00" or len(ip) < 28 or ip[9] != 17:
            continue
        if struct.unpack(">H", ip[6:8])[0] & 0x3FFF:
            unusable("a packet in fragments")
        udp = ip[(ip[0] & 15) * 4:]
        source, target, length = struct.unpack(">HHH", udp[:6])
        address = [".".join(map(str, ip[n:n + 4])) for n in (12, 16)]
        yield seconds + micros / 1e6, (address[0], source), (address[1], target), udp[8:length]


def descriptions(packets, client):
    """(time, first line, SDP) of what the client itself sent."""
    for time, source, _, payload in packets:
        head, _, body = payload.partition(b"\r\n\r\n")
        if source[0] == client and b"application/sdp" in head:
            yield time, head.split(b"\r\n")[0].decode(), body.decode()


def named(sdp):
    return re.search(r"^c=IN IP4 (\S+)", sdp, re.M).group(1), int(re.search(r"^m=audio (\d+)", sdp, re.M).group(1))


def media(packets, client, outer, far):
    said = next(descriptions(packets, client), None) or unusable("the client sent no description")
    if named(said[2])[0] != outer:
        fail(f"the client names {named(said[2])[0]}, not {outer}")
    counts = {}
    for _, source, target, payload in packets:
        if len(payload) < 8 or payload[0] >> 6 != 2:
            continue
        ends = source[0], target[0]
        if ends not in ((client, far), (far, client), (outer, far), (far, outer)):
            fail(f"media from {source} to {target}")
        if not 192 <= payload[1] <= 223:
            counts[ends] = counts.get(ends, 0) + 1
    outside = counts.get((outer, far), 0), counts.get((far, outer), 0)
    if min(outside) < MIN_PACKETS:
        fail(f"outside, {outside[0]} RTP packets to the far end and {outside[1]} from it")
    print(f"outside the router: RTP {outside[0]} out, {outside[1]} in, all between {outer} and {far}")


def relayed(packets, client, outer, server, how, *sip):
    turn = server, 3478
    counts = {}
    for _, source, target, payload in packets:
        if len(payload) >= 8 and payload[0] >> 6 == 2:
            fail(f"media from {source} to {target}, past the relay")
        inner = payload[4:]
        if turn in (source, target) and len(inner) >= 12 and payload[0] >> 4 == 4 and inner[0] >> 6 == 2 \
                and not 192 <= inner[1] <= 223:
            ends = source[0], target[0]
            counts[ends] = counts.get(ends, 0) + 1
    outside = counts.get((outer, server), 0), counts.get((server, outer), 0)
    if min(outside) < MIN_PACKETS:
        fail(f"outside, {outside[0]} RTP packets to the relay and {outside[1]} from it")
    if how == "only":
        said = list(descriptions(packets, client)) or unusable("the client sent no description")
        for _, first, sdp in said:
            addresses = set(re.findall(r"\b\d+\.\d+\.\d+\.\d+\b", sdp)) - {"0.0.0.0"}
            kinds = set(re.findall(r" typ (\w+)", sdp))
            if addresses != {server} or kinds - {"relay"}:
                fail(f"{first}: names {sorted(addresses)}, candidates {sorted(kinds)}")
        known = {turn, *((a.split(":")[0], int(a.split(":")[1])) for a in sip)}
        reports = 0
        for _, source, target, payload in packets:
            if source[0] == client and target not in known:
                fail(f"the client sends to {target}")
            if source[0] == client and target == turn:
                reports += b"@" + server.encode() in payload
                if client.encode() in payload:
                    fail("a packet to the relay names the client's own address")
        reports or unusable("no RTCP report of the client's was captured")
    print(f"outside the router: RTP {outside[0]} out, {outside[1]} in, all in the channels of {server}")


def kept(packets, client, outer, server, table, seconds):
    ringing = next((t for t, source, _, p in packets if source[0] == client and p.startswith(b"SIP/2.0 180")), None)
    answer = next((d for d in descriptions(packets, client) if d[1].startswith("SIP/2.0 200")), None)
    if ringing is None or not answer:
        unusable("no 180 and no answer of the client")
    if answer[0] - ringing < int(seconds) - 1:
        fail(f"it rang for {answer[0] - ringing:.1f} s only")
    address, port = named(answer[2])
    with open(table) as f:
        parts = re.split(r"^at ([\d.]+)\n", f.read(), flags=re.M)
    before = [(float(time), text) for text, time in zip(parts[::2], parts[1::2]) if float(time) < answer[0]]
    if not before or answer[0] - before[-1][0] > 5:
        unusable("the router's table was not read just before the answer")
    flows = [line for line in before[-1][1].splitlines() if f"src={client} dst={server} " in line]
    if address != outer or not any(re.search(rf"src={re.escape(server)} dst={re.escape(outer)} sport=\d+ dport={port}\b", line)
                                   for line in flows):
        fail(f"the router has forgotten the mapping {address}:{port} that the answer names")
    print(f"answered after {answer[0] - ringing:.1f} s; {answer[0] - before[-1][0]:.1f} s before that the router still had the "
          f"mapping {address}:{port}")


def offered(packets, client, server):
    asked = next((t for t, source, target, _ in packets if source[0] == client and target == (server, 9)), None)
    invite = next((d for d in descriptions(packets, client) if d[1].startswith("INVITE ")), None)
    if asked is None or not invite:
        unusable("no question to the STUN server, or no INVITE")
    if "typ host" not in invite[2] or "srflx" in invite[2]:
        fail("the offer does not have just the host candidates")
    if invite[0] - asked > 1.1:
        fail(f"the offer came {invite[0] - asked:.2f} s after the first question")
    print(f"a silent STUN server held the offer up for {invite[0] - asked:.2f} s")


if __name__ == "__main__":
    mode, path, *rest = sys.argv[1:]
    {"media": media, "kept": kept, "offered": offered, "relayed": relayed}[mode](list(udp_packets(path)), *rest)
