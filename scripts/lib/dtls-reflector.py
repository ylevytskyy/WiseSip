"""Brings Asterisk's DTLS packets to a phone behind Docker's port forwarding. For live checks only.

Asterisk without ICE sends its side of a DTLS handshake to the address in the phone's SDP, which means nothing in the
PBX's network for a phone on the Mac, a simulator or an emulator. This runs in the PBX's network namespace, learns from
what arrives where each media port's phone really is, and sends a copy of each such DTLS packet there, from the port
Asterisk used. It reads and changes nothing else: both ends of the handshake and all the media are the real ones.
Asterisk sends SRTP to where the phone's media comes from by itself (rtp_symmetric), so only DTLS needs this.

The phone must speak first, so it has to be the DTLS client: the one that is called (Asterisk offers actpass).

Usage: python3 -I dtls-reflector.py <first port> <last port>   Prints READY, then a line for each port learned.
"""

import socket
import struct
import sys

FIRST, LAST = int(sys.argv[1]), int(sys.argv[2])
DTLS = range(20, 64)  # RFC 7983: the first byte of a DTLS packet

sniffer = socket.socket(socket.AF_PACKET, socket.SOCK_DGRAM, socket.htons(3))
sender = socket.socket(socket.AF_INET, socket.SOCK_RAW, socket.IPPROTO_RAW)
own = socket.gethostbyname(socket.gethostname())
phones = {}  # Asterisk's port -> the address its phone's packets come from
print("READY", own, flush=True)

while True:
    packet, link = sniffer.recvfrom(65535)
    if link[1] != 0x0800 or len(packet) < 29 or packet[9] != 17:
        continue
    head = (packet[0] & 15) * 4
    source, target = socket.inet_ntoa(packet[12:16]), socket.inet_ntoa(packet[16:20])
    sport, dport, length = struct.unpack("!HHH", packet[head : head + 6])
    payload = packet[head + 8 : head + length]
    if not payload or payload[0] not in DTLS:
        continue
    if target == own and FIRST <= dport <= LAST and link[2] != socket.PACKET_OUTGOING:
        if phones.get(dport) != (source, sport):
            phones[dport] = (source, sport)
            print(f"LEARNED {dport} {source}:{sport}", flush=True)
    elif FIRST <= sport <= LAST and link[2] == socket.PACKET_OUTGOING and sport in phones:
        phone = phones[sport]
        if (target, dport) == phone:
            continue  # Asterisk has the right address, or this is our own copy
        udp = struct.pack("!HHHH", sport, phone[1], 8 + len(payload), 0) + payload
        ip = struct.pack("!BBHHHBBH4s4s", 0x45, 0, 20 + len(udp), 0, 0, 64, 17, 0,
                         socket.inet_aton(own), socket.inet_aton(phone[0]))
        sender.sendto(ip + udp, (phone[0], 0))
