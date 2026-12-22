#!/usr/bin/env python3
"""Check that a capture taken on the PBX holds one SRTP call and nothing in the clear.

Usage: python3 -I scripts/srtp-capture-check.py [--dtls [--reinvited <seconds> <count,count>]] <pcap> <user,user> <plain-hashes>... [--video <received.h264>...]

The pcap has every UDP packet of the PBX's media port range during the call. The hash files are those of the
clients' --debug-plain-hashes. Two legs are expected, each with audio and, with --video, a video stream: an even
port (SRTP) with traffic both ways, and the odd port above it (SRTCP). The files after --video are the Annex B
streams the clients received; their SPS must not be in the capture.

With --dtls everything of a stream is on its even port: first one DTLS handshake, with nothing but handshake packets
until both ends have changed to the new keys, then SRTP and SRTCP. With --reinvited there may be more handshakes, all
of them later than so many seconds after the first packet: Asterisk begins anew at each re-INVITE. The counts are the
re-INVITEs that each client saw, in the order of the hash files, and no port of a client may have more new handshakes.
The media stays encrypted meanwhile. Exit 0: all checks pass.
"""
import hashlib
import struct
import sys

PORTS = range(10100, 10200)
MIN_PACKETS = 100
# Packets the PBX may still send to a client that has left: about 100 ms of video.
MAX_AFTER_THE_END = 20
RTP_HEADER, PCMU_FRAME, TAG = 12, 160, 10


def udp_packets(data):
    """(time, source port, destination port, payload) of each UDP packet of an Ethernet pcap."""
    order = {b"\xd4\xc3\xb2\xa1": "<", b"\xa1\xb2\xc3\xd4": ">"}.get(data[:4])
    if order is None or struct.unpack(order + "I", data[20:24])[0] != 1:
        sys.exit("FAIL not an Ethernet pcap")
    at = 24
    while at + 16 <= len(data):
        seconds, micros, size = struct.unpack(order + "III", data[at:at + 12])
        frame = data[at + 16:at + 16 + size]
        at += 16 + size
        # The capture filter takes UDP only: anything else here would go unchecked.
        if frame[12:14] != b"\x08\x00" or frame[23] != 17:
            sys.exit("FAIL a frame that is not UDP over IPv4")
        udp = frame[14 + (frame[14] & 15) * 4:]
        source, target, length = struct.unpack(">HHH", udp[:6])
        yield seconds + micros / 1e6, source, target, udp[8:length]


def is_plain_rtcp(payload):
    """Whether the payload is a whole chain of RTCP packets. SRTCP is not: only its first header is readable,
    and the index and tag come after the last packet."""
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
    found = {unit.rstrip(b"\0") for unit in units if unit and unit[0] & 0x1F == 7}
    return {unit for unit in found if len(unit) >= 6}


def main():
    args = sys.argv[1:]
    dtls = args[:1] == ["--dtls"]
    args = args[dtls:]
    # Handshakes that a re-INVITE brings: from when on, and how many on a port of each client.
    renewed_after, renewals = float("inf"), []
    if args[:1] == ["--reinvited"]:
        renewed_after, renewals = float(args[1]), [int(count) for count in args[2].split(",")]
        args = args[3:]
    videos = args[args.index("--video") + 1:] if "--video" in args else []
    pcap, users, *hash_files = args[:args.index("--video")] if "--video" in args else args
    users = users.split(",")
    # A picture stream without one means that a client received no video: reported below.
    sps_by_file = {path: sps_of(path) for path in videos}
    sps = set().union(*sps_by_file.values())
    # The payload hashes, and the plain size of each packet by SSRC and sequence number.
    plain, sizes = set(), {}
    # The client whose log has an SSRC: the PBX uses other ones for each client.
    client_of, ports_of = {}, {}
    for client, path in enumerate(hash_files):
        with open(path) as f:
            lines = [line.split() for line in f]
        if len(lines) < MIN_PACKETS:
            sys.exit(f"FAIL {path} has {len(lines)} hashes, below {MIN_PACKETS}")
        for ssrc, sequence, size, payload_hash in lines:
            plain.add(payload_hash)
            client_of.setdefault(ssrc, set()).add(client)
            sizes[ssrc, int(sequence)] = int(size)
    # Each kind of problem, with how often it came and where it came first.
    flows, problems, known, unlogged, audio_ports = {}, {}, {}, {}, set()
    # With DTLS: the flows with RTCP, the ports with media, and the new ClientHellos of a port before and after that.
    # The flows whose sender has said that it changes to the keys of the handshake.
    reports, begun, hellos, changed = set(), set(), {}, set()
    with open(pcap, "rb") as f:
        packets = list(udp_packets(f.read()))
    for number, (time, source, target, payload) in enumerate(packets):
        to_pbx = target in PORTS
        port = target if to_pbx else source
        flow = (port, "to PBX" if to_pbx else "from PBX")
        flows[flow] = flows.get(flow, 0) + 1

        def bad(why):
            count, first = problems.get(why, (0, f"first in packet {number}, {flow[0]} {flow[1]}"))
            problems[why] = (count + 1, first)

        def early():
            return dtls and not {(port, "to PBX"), (port, "from PBX")} <= changed

        if dtls and port % 2:
            bad("a packet on an odd port, though RTP and RTCP share the even one")
        elif dtls and payload and 20 <= payload[0] <= 63:
            if port in begun and time - packets[0][0] < renewed_after:
                bad("DTLS after the media began")
            # ChangeCipherSpec may share a datagram with the records before it.
            at = 0
            while at + 13 <= len(payload):
                if payload[at] == 20:
                    changed.add(flow)
                at += 13 + struct.unpack(">H", payload[at + 11:at + 13])[0]
            # A handshake record of epoch 0 with a ClientHello: its random tells a new one from a repeated one.
            if payload[0] == 22 and payload[3:5] == b"\0\0" and payload[13] == 1:
                before, later = hellos.setdefault(port, (set(), set()))
                (later if port in begun and payload[27:59] not in before else before).add(payload[27:59])
        elif len(payload) < RTP_HEADER or payload[0] >> 6 != 2:
            bad("neither RTP nor RTCP")
        elif port % 2 or dtls and 192 <= payload[1] <= 223:
            begun.add(port)
            if early():
                bad("RTCP before the DTLS handshake was through")
            reports.add((port, flow[1]))
            if len(payload) < 8 + 4 + TAG or not payload[-TAG - 4] & 0x80:
                bad("RTCP without the SRTCP E-bit")
            if is_plain_rtcp(payload):
                bad("plain RTCP")
            if any(user.encode() + b"@" in payload for user in users):
                bad("RTCP names the user in the clear")
        else:
            kind = "video"
            begun.add(port)
            if early():
                bad("media before the DTLS handshake was through")
            if payload[1] & 0x7F == 0:
                kind = "audio"
                audio_ports.add(port)
                if len(payload) != RTP_HEADER + PCMU_FRAME + TAG:
                    bad(f"{len(payload)} bytes, not {RTP_HEADER + PCMU_FRAME + TAG}")
            elif not videos:
                bad(f"payload type {payload[1] & 0x7F}, not PCMU")
            for end in (len(payload) - TAG, len(payload)):
                if hashlib.sha256(payload[RTP_HEADER:end]).hexdigest() in plain:
                    bad(f"a plain {kind} payload")
                    break
            if any(unit in payload for unit in sps):
                bad("the encoder's SPS in the clear")
            ports_of.setdefault(port, set()).update(client_of.get(payload[8:12].hex(), ()))
            size = sizes.get((payload[8:12].hex(), struct.unpack(">H", payload[2:4])[0]))
            if size is not None:
                known[flow] = known.get(flow, 0) + 1
                # A client reads everything until it leaves: only the last packets may be missing from its log.
                if unlogged.pop(flow, 0):
                    bad(f"{kind} that no client logged, before this packet")
                if len(payload) != size + TAG:
                    bad(f"{kind} not one tag longer than its plain form")
            elif to_pbx:
                bad(f"{kind} that no client logged")
            else:
                unlogged[flow] = unlogged.get(flow, 0) + 1
                # The PBX passes payloads on as they are, so the other client logged its size.
                if len(payload) - TAG not in sizes.values():
                    bad(f"{kind} not one tag longer than any plain packet")
    for path, found in sps_by_file.items():
        if not found:
            problems[f"no SPS to look for in {path}"] = (1, "whole capture")
    for flow, count in sorted(flows.items()):
        print(f"{flow[0]} {flow[1]}: {count} packets")
    print(f"{len(plain)} plain payload hashes looked for in {len(packets)} packets")
    rtp_ports = sorted({port for port, _ in flows if port % 2 == 0})
    expected = 4 if videos else 2
    if len(rtp_ports) != expected or len(audio_ports) != 2:
        problems[f"{len(rtp_ports)} RTP ports, {len(audio_ports)} of them audio, not {expected} and 2"] = (1, "whole capture")
    for port in rtp_ports:
        for way in ("to PBX", "from PBX"):
            if flows.get((port, way), 0) < MIN_PACKETS:
                problems[f"{flows.get((port, way), 0)} RTP packets on {port} {way}, below {MIN_PACKETS}"] = (1, "whole capture")
            if unlogged.get((port, way), 0) > MAX_AFTER_THE_END:
                problems[f"the last {unlogged[port, way]} packets on {port} {way} are in no client's log"] = (1, "whole capture")
            if not (dtls and (port, way) in reports or flows.get((port + 1, way))):
                problems[f"no RTCP on {port if dtls else port + 1} {way}"] = (1, "whole capture")
        if dtls:
            first, later = (len(found) for found in hellos.get(port, ((), ())))
            if first != 1:
                problems[f"{first} DTLS handshakes on {port} before the media, not 1"] = (1, "whole capture")
            clients = ports_of.get(port, set())
            if len(clients) != 1:
                problems[f"the media on {port} is in the logs of {len(clients)} clients, not 1"] = (1, "whole capture")
            elif later > (allowed := renewals[min(clients)] if renewals else 0):
                problems[f"{later} new DTLS handshakes on {port}, above the {allowed} re-INVITEs"] = (1, "whole capture")
    for why, (count, first) in problems.items():
        print(f"FAIL {why}: {count} times, {first}")
    if problems:
        sys.exit(f"FAIL {len(problems)} kinds of problem in the capture")
    after = ""
    if dtls:
        after = ", after one DTLS handshake for each stream"
    if renewals:
        counts = ", ".join(f"{len(hellos[port][1])} of at most {renewals[min(ports_of[port])]} on {port}" for port in rtp_ports)
        after = f", after one DTLS handshake for each stream; new ones after the re-INVITEs: {counts}"
    print(f"OK every media packet is SRTP or SRTCP{after}")


main()
