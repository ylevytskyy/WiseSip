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
encrypted <pcap> <dtls|sdes> <direct|relayed> <address>[,<address>] <streams> <hashes>... [--video <received.h264>...]
        The clients are seen at these addresses. Each of so many streams has at least 100 RTP packets each way, and there
        are no others. Nothing of them is in the clear: the hash files are those of the clients' --debug-plain-hashes, the
        pictures those they received. No media and no DTLS leaves a client's socket for where no check of ICE's from it has
        been answered yet. With `dtls` each stream has a handshake before its media, and with `sdes` there is none. With
        `relayed` it all goes in the TURN server's messages.
cut <pcap> <client> <output> <seconds> <gone> <back> <cut>
        Taken at the client, whose output has a time before each line. The path was gone from <gone> to <back>, and is
        since <cut>. The client told of it once, 15 s after the far end's last answer to a check of its own and not
        before the cut; its last media packet left within 30 s of that answer, and it ended the call for the silence, at
        most so many seconds after the cut. Its checks were 4 to 6 s apart, from the first one after that answer on.
app <pbx's pcap> <TURN server's pcap> <PBX> <TURN server> <far end> <output.wav>
        An app outside the PBX's network, which may come to it through any address of Docker's, called the far end once with a
        relay alone, with sound and pictures (scripts/lib/sdk-ice.sh). At the PBX: its descriptions name no address but the TURN
        server's and no candidate but relayed ones, one or more for each of the two streams, and all RTP and RTCP is between
        the PBX and the TURN server or the far end. At the TURN server: only what is in its messages comes from the app or goes to
        it, with at least 100 RTP packets of each stream each way. The sound that goes to the app is written to the output.

The pcap is of `tcpdump -i any -w`. Exit 0: all checks pass, 1: one failed, 2: the capture cannot be judged.
"""
import hashlib
import ipaddress
import re
import struct
import sys
import wave

MIN_PACKETS = 100
RTP_HEADER, PCMU_FRAME, TAG = 12, 160, 10


def unusable(why):
    print(f"cannot judge the capture: {why}")
    sys.exit(2)


def fail(why):
    print(f"FAIL {why}")
    sys.exit(1)


def udp_packets(path, whole=False):
    """(time, (source ip, port), (target ip, port), payload) of each UDP packet, in order. With `whole`, an IPv4 packet that
    came in fragments, in their order, is put together again; otherwise it cannot be judged."""
    parts = {}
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
        if frame[kind:kind + 2] == b"\x86\xdd" and len(ip) >= 48 and ip[6] in (17, 44):
            if ip[6] == 44:
                unusable("a packet in fragments")
            udp, ends = ip[40:], (ip[8:24], ip[24:40])
        elif frame[kind:kind + 2] == b"\x08\x00" and len(ip) >= 28 and ip[9] == 17:
            fragment, ends = struct.unpack(">H", ip[6:8])[0] & 0x3FFF, (ip[12:16], ip[16:20])
            udp = ip[(ip[0] & 15) * 4:struct.unpack(">H", ip[2:4])[0]]
            if fragment:
                if not whole:
                    unusable("a packet in fragments")
                key = ip[4:6], *ends
                before = parts.pop(key, b"")
                if len(before) != (fragment & 0x1FFF) * 8:
                    unusable("fragments out of order")
                udp = before + udp
                if fragment & 0x2000:
                    parts[key] = udp
                    continue
        else:
            continue
        source, target, length = struct.unpack(">HHH", udp[:6])
        address = [str(ipaddress.ip_address(end)) for end in ends]
        yield seconds + micros / 1e6, (address[0], source), (address[1], target), udp[8:length]


def candidates(sdp):
    return re.findall(r"^a=candidate:\S+ \d+ \S+ \d+ (\S+)", sdp, re.M)


def descriptions(packets, client):
    """(time, first line, SDP) of what the client itself sent. No candidate may be an address that leads nowhere."""
    for time, source, _, payload in packets:
        head, _, body = payload.partition(b"\r\n\r\n")
        if source[0] == client and b"application/sdp" in head:
            for candidate in candidates(body.decode()):
                address = ipaddress.ip_address(candidate)
                if address.is_loopback or address.is_link_local:
                    fail(f"the client offers {candidate}")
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
        # The id that a DNS message begins with may look like RTP.
        if len(payload) >= 8 and payload[0] >> 6 == 2 and 53 not in (source[1], target[1]):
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
            addresses = set(re.findall(r"\b\d+\.\d+\.\d+\.\d+\b", sdp)) - {"0.0.0.0"} | set(candidates(sdp))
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


def app(packets, path, pbx, server, far, output):
    ours, turn = {pbx, server, far}, (server, 3478)
    invites = {source[0] for _, source, target, payload in packets
               if source[0] not in ours and target == (pbx, 5070) and payload.startswith(b"INVITE ")}
    if len(invites) != 1:
        unusable(f"INVITEs from {sorted(invites)}")
    for _, first, sdp in descriptions(packets, invites.pop()):
        named = set(re.findall(r"\b\d+\.\d+\.\d+\.\d+\b", sdp)) - {"0.0.0.0"} | set(candidates(sdp))
        kinds = [set(re.findall(r" typ (\w+)", media)) for media in re.split(r"^m=", sdp, flags=re.M)[1:]]
        if named != {server} or kinds != [{"relay"}] * 2:
            fail(f"{first}: names {sorted(named)}, candidates {[sorted(kind) for kind in kinds]}")
    for _, source, target, payload in packets:
        if len(payload) >= 8 and payload[0] >> 6 == 2 and 53 not in (source[1], target[1]) \
                and {source[0], target[0]} not in ({pbx, server}, {pbx, far}):
            fail(f"media from {source} to {target}, past the relay")
    counts = dict.fromkeys(((stream, way) for stream in ("sound", "pictures") for way in ("from", "to")), 0)
    sound = {}
    for _, source, target, payload in udp_packets(path, whole=True):
        if turn not in (source, target):
            if not {source[0], target[0]} <= ours and 53 not in (source[1], target[1]):
                fail(f"at the TURN server, a packet from {source} to {target}")
            continue
        inner = in_turn(payload)
        if inner is None and stun_type(payload) is None:
            fail(f"what goes from {source} to {target} is no TURN message")
        if inner and len(inner) >= 12 and inner[0] >> 6 == 2 and not 192 <= inner[1] <= 223:
            stream, way = "pictures" if inner[1] & 127 else "sound", "from" if target == turn else "to"
            counts[stream, way] += 1
            if (stream, way) == ("sound", "to"):
                sound[struct.unpack(">I", inner[4:8])[0]] = inner[RTP_HEADER:]
    if min(counts.values()) < MIN_PACKETS:
        fail(f"RTP packets in the relay's messages: {counts}")
    with wave.open(output, "wb") as wav:
        wav.setnchannels(1)
        wav.setsampwidth(2)
        wav.setframerate(8000)
        wav.writeframes(b"".join(struct.pack("<h", from_mu_law(byte)) for time in sorted(sound) for byte in sound[time]))
    print("the app names the relay alone; RTP in the relay's messages: "
          + ", ".join(f"{count} of {stream} {way} the app" for (stream, way), count in counts.items()))


def from_mu_law(byte):
    byte ^= 0xFF
    size = ((byte & 0x0F) * 8 + 0x84 << (byte >> 4 & 7)) - 0x84
    return -size if byte & 0x80 else size


def stun_type(payload):
    return struct.unpack(">H", payload[:2])[0] if len(payload) >= 20 and payload[4:8] == b"\x21\x12\xa4\x42" else None


def in_turn(payload):
    """What a TURN message carries of somebody else's: on a channel, or in a Send or Data indication."""
    if len(payload) >= 4 and payload[0] >> 6 == 1:
        return payload[4:4 + struct.unpack(">H", payload[2:4])[0]]
    if stun_type(payload) in (0x0016, 0x0017):
        at = 20
        while at + 4 <= len(payload):
            kind, size = struct.unpack(">HH", payload[at:at + 4])
            if kind == 0x0013:
                return payload[at + 4:at + 4 + size]
            at += 4 + (size + 3) // 4 * 4
    return None


def is_plain_rtcp(payload):
    """A whole chain of RTCP packets. SRTCP has an index and a tag after the last one."""
    at = 0
    while at + 4 <= len(payload):
        if payload[at] >> 6 != 2 or not 192 <= payload[at + 1] <= 223:
            return False
        at += 4 * (1 + struct.unpack(">H", payload[at + 2:at + 4])[0])
    return at == len(payload)


def sps_of(path):
    """The sequence parameter sets of an Annex B stream."""
    with open(path, "rb") as f:
        units = f.read().replace(b"\0\0\0\1", b"\0\0\1").split(b"\0\0\1")
    return {unit.rstrip(b"\0") for unit in units if len(unit) >= 6 and unit[0] & 0x1F == 7}


def in_the_clear(payload, plain, pictures):
    if 192 <= payload[1] <= 223:
        return "RTCP" if is_plain_rtcp(payload) else None
    if payload[1] & 0x7F == 0 and len(payload) != RTP_HEADER + PCMU_FRAME + TAG:
        return f"audio of {len(payload)} bytes"
    if any(hashlib.sha256(payload[RTP_HEADER:end]).hexdigest() in plain for end in (len(payload) - TAG, len(payload))):
        return "a payload"
    return "a picture" if any(unit in payload for unit in pictures) else None


def encrypted(packets, keys, way, clients, streams, *files):
    clients = clients.split(",")
    hashes, videos = files, ()
    if "--video" in files:
        hashes, videos = files[:files.index("--video")], files[files.index("--video") + 1:]
    logged = {path: [line.split()[3] for line in open(path)] for path in hashes}
    plain, pictures = set().union(*logged.values()), set().union(*map(sps_of, videos))
    paired, shaken, counts, first = set(), set(), {}, packets[0][0] if packets else 0
    for time, source, target, payload in packets:
        ours = source[0] in clients
        if not ours and target[0] not in clients:
            continue
        carried = in_turn(payload)
        flow = (source, target) if ours else (target, source)
        if carried is not None:
            payload = carried
        if stun_type(payload) == 0x0101 and not ours and (way == "direct" or carried is not None or source[1] != 3478):
            paired.add(flow)
        if len(payload) < 13 or not (20 <= payload[0] <= 63 or payload[0] >> 6 == 2):
            continue
        what = "DTLS" if payload[0] <= 63 else "media"
        where = f"{what} from {source} to {target} after {time - first:.2f} s"
        if ours and way == "relayed" and carried is None:
            fail(f"{where}, past the relay")
        if ours and flow not in paired:
            fail(f"{where}, before ICE had a way")
        if what == "DTLS":
            if keys != "dtls":
                fail(f"{where}, though the keys are in the description")
            shaken.add((flow, ours))
            continue
        clear = in_the_clear(payload, plain, pictures)
        if clear:
            fail(f"{where}: {clear} in the clear")
        if keys == "dtls" and not {(flow, True), (flow, False)} <= shaken:
            fail(f"{where}, before the handshake")
        if not 192 <= payload[1] <= 223:
            counts.setdefault(flow, [0, 0])[ours] += 1
    if len(counts) != int(streams) or any(min(count) < MIN_PACKETS for count in counts.values()):
        fail(f"not {streams} streams with {MIN_PACKETS} packets each way: {sorted(counts.items())}")
    if any(len(lines) < MIN_PACKETS for lines in logged.values()) or any(not sps_of(path) for path in videos):
        fail("a client logged too few packets, or received no picture")
    if not counts:
        own = sum(source[0] in clients for _, source, _, _ in packets)
        if own == 0:
            fail(f"nothing at all from {', '.join(clients)}: the capture did not work")
        return print(f"no media and no DTLS over UDP, in {own} packets")
    said = ", ".join(f"{count[1]} out and {count[0]} in" for _, count in sorted(counts.items()))
    print(f"{len(counts)} streams, encrypted, each after ICE had its way{' and a handshake' if keys == 'dtls' else ''}: {said}")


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


def cut(packets, client, output, seconds, *times):
    gone, back, cut = map(float, times)
    with open(output) as f:
        said = [(float(time), rest) for time, _, rest in (line.rstrip("\n").partition(" ") for line in f) if rest]
    pair = next((re.search(r"remote=([\d.]+):(\d+)", line) for _, line in said if line.startswith("ICE local=")), None)
    far = (pair.group(1), int(pair.group(2))) if pair else unusable("the client has no pair")
    ports = {source[1] for _, source, target, _ in packets if (source[0], target) == (client, far)}
    ours = [(time, payload) for time, source, target, payload in packets if (source[0], target) == (client, far)]
    theirs = [(time, payload) for time, source, target, payload in packets if (source, target[0]) == (far, client)]
    is_media = lambda payload: payload[0] >> 6 == 2
    checks = [time for time, payload in ours if stun_type(payload) == 1]
    # The client says how the call ended only after it has tried to unregister, which the cut may hinder too. So the end is
    # its BYE, from the socket that named the port of the media.
    says = [f" {client} {port} typ host".encode() for port in ports]
    sip = [(time, source, payload) for time, source, _, payload in packets if source[0] == client and b"SIP/2.0" in payload[:300]]
    by = next((source for _, source, payload in sip if any(name in payload for name in says)), None)
    bye = next((time for time, source, payload in sip if source == by and payload[:4] == b"BYE " and time > cut), None)
    answers = [time for time, payload in theirs if stun_type(payload) == 0x101 and time < cut]
    sent = [time for time, payload in ours if is_media(payload)]
    told = [time for time, line in said if line.startswith("ICE interrupted")]
    ended = next((line for _, line in said if line.startswith("ENDED ")), None)
    reason = re.search(r"reason=(\S+)", ended).group(1) if ended else "none"
    print("events: " + (", ".join(f"{time - cut:.1f} s after the cut" for time in told) or "none"), end="; ")
    print(f"last media packet {max(sent, default=0) - cut:.1f} s after it", end="; ")
    print(f"hung up {bye - cut:.1f} s after it" if bye else "never hung up", end=", ")
    print(f"reason {reason}" if ended else "still up")
    if not [time for time, payload in theirs if is_media(payload) and back + 0.5 < time < cut]:
        unusable("no media came after the short break")
    if not answers or answers[-1] < back:
        fail("no check was answered between the short break and the cut")
    if len(told) != 1 or not 14.9 <= told[0] - answers[-1] <= 16 or told[0] < cut:
        fail(f"not one event 15 s after the last answer, which was {cut - answers[-1]:.1f} s before the cut")
    if not cut < sent[-1] <= min(answers[-1] + 30.2, cut + 30.2):
        fail("the last media packet left too late, or none did after the cut")
    if reason != "media-timeout" or bye is None or bye - cut > float(seconds) + 1:
        fail(f"the call did not end for the silence within {seconds} s")
    last = max(time for time in checks if time < answers[-1])
    last = [time for time in checks if last <= time]
    gaps = [after - before for before, after in zip(last, last[1:])]
    # The one that was answered last may be the choice said again, which a hold causes at once.
    if len(gaps) < 4 or min(gaps[1:]) < 3.9 or max(gaps) > 6.2:
        fail(f"the checks were {', '.join(f'{gap:.1f}' for gap in gaps)} s apart")


if __name__ == "__main__":
    mode, path, *rest = sys.argv[1:]
    {"media": media, "kept": kept, "offered": offered, "relayed": relayed, "encrypted": encrypted, "cut": cut, "app": app}[mode](list(udp_packets(path, whole=mode == "app")), *rest)
