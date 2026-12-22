#!/usr/bin/env python3
"""Independent SRTP/SRTCP reference (RFC 3711) for known-answer vectors.

Written from the RFC text, not from the Rust crate: AES-128 comes from the `openssl` CLI
(ECB on explicit counter blocks), HMAC-SHA1 from Python's stdlib. It first reproduces
libsrtp's published SRTP and SRTCP vectors (test/srtp_driver.c:2589-2626 at commit
c671cd8d0fba6b984e890e3ce1b150c8daccf364) and refuses to print anything if they do not match.

Usage: python3 -I crates/wisesip-srtp-rustcrypto/tests/reference/srtp_ref.py
"""
import hashlib
import hmac
import subprocess
import sys

MASTER_KEY = bytes.fromhex("E1F97A0D3E018BE0D64FA32C06DE4139")  # RFC 3711 B.3 / libsrtp test_key
MASTER_SALT = bytes.fromhex("0EC675AD498AFEEBB6960B3AABE6")


def aes_ecb(key, data):
    out = subprocess.run(
        ["openssl", "enc", "-aes-128-ecb", "-K", key.hex(), "-nopad", "-nosalt"],
        input=data, capture_output=True, check=True,
    ).stdout
    assert len(out) == len(data)
    return out


def keystream(key, iv16, n):
    """AES-CM (RFC 3711 4.1.1): E(k, IV + j) for j = 0, 1, ... (low 16 bits count)."""
    blocks = (n + 15) // 16
    base = int.from_bytes(iv16, "big")
    counters = b"".join(((base + j) % (1 << 128)).to_bytes(16, "big") for j in range(blocks))
    return aes_ecb(key, counters)[:n]


def kdf(label, n):
    """RFC 3711 4.3.1, kdr = 0: x = (label || 0^48) XOR master_salt; input x * 2^16."""
    x = int.from_bytes(MASTER_SALT, "big") ^ (label << 48)
    return keystream(MASTER_KEY, (x << 16).to_bytes(16, "big"), n)


def session(enc, auth, salt):
    return kdf(enc, 16), kdf(auth, 20), kdf(salt, 14)


def iv(salt, ssrc, index):
    """RFC 3711 4.1.1: IV = (k_s * 2^16) XOR (SSRC * 2^64) XOR (i * 2^16)."""
    v = (int.from_bytes(salt, "big") << 16) ^ (ssrc << 64) ^ (index << 16)
    return v.to_bytes(16, "big")


def xor(a, b):
    return bytes(x ^ y for x, y in zip(a, b))


def protect_rtp(pkt, roc, tag_len=10):
    k_e, k_a, k_s = session(0, 1, 2)
    cc = pkt[0] & 0x0F
    hdr = 12 + 4 * cc
    if pkt[0] & 0x10:
        hdr += 4 + 4 * int.from_bytes(pkt[hdr + 2:hdr + 4], "big")
    seq = int.from_bytes(pkt[2:4], "big")
    ssrc = int.from_bytes(pkt[8:12], "big")
    index = (roc << 16) | seq
    body = pkt[hdr:]
    m = pkt[:hdr] + xor(body, keystream(k_e, iv(k_s, ssrc, index), len(body)))
    tag = hmac.new(k_a, m + roc.to_bytes(4, "big"), hashlib.sha1).digest()[:tag_len]
    return m + tag


def protect_rtcp(pkt, index, encrypt=True):
    k_e, k_a, k_s = session(3, 4, 5)
    ssrc = int.from_bytes(pkt[4:8], "big")
    body = pkt[8:]
    if encrypt:
        body = xor(body, keystream(k_e, iv(k_s, ssrc, index), len(body)))
    m = pkt[:8] + body + (((1 << 31) if encrypt else 0) | index).to_bytes(4, "big")
    return m + hmac.new(k_a, m, hashlib.sha1).digest()[:10]


RTP_PLAIN = bytes.fromhex("800f1234decafbadcafebabe" + "ab" * 16)
RTCP_PLAIN = bytes.fromhex("81c8000bcafebabe" + "ab" * 16)
LIBSRTP_RTP = bytes.fromhex(
    "800f1234decafbadcafebabe4e55dc4ce79978d88ca4d215949d2402b78d6acc99ea179b8dbb")
LIBSRTP_SRTCP = bytes.fromhex(
    "81c8000bcafebabe7128035be487b9bdbef89041f977a5a880000001993e08cd54d6c1230798")


def with_seq(seq):
    return RTP_PLAIN[:2] + seq.to_bytes(2, "big") + RTP_PLAIN[4:]


def main():
    ok_rtp = protect_rtp(RTP_PLAIN, 0) == LIBSRTP_RTP
    ok_rtcp = protect_rtcp(RTCP_PLAIN, 1) == LIBSRTP_SRTCP
    print(f"self-check libsrtp SRTP vector: {ok_rtp}")
    print(f"self-check libsrtp SRTCP vector: {ok_rtcp}")
    if not (ok_rtp and ok_rtcp):
        sys.exit(1)
    print("roc0 seq ffff:", protect_rtp(with_seq(0xFFFF), 0).hex())
    print("roc1 seq 0000:", protect_rtp(with_seq(0x0000), 1).hex())
    print("roc1 seq 0005:", protect_rtp(with_seq(0x0005), 1).hex())
    print("srtcp E=0 index 2:", protect_rtcp(RTCP_PLAIN, 2, encrypt=False).hex())
    # V=2, X=1, CC=1; CSRC 11111111; extension profile BEDE, 1 word 22222222; 16 x AB.
    ext = bytes.fromhex("910f1234decafbadcafebabe11111111bede000122222222" + "ab" * 16)
    print("x+csrc roc0 seq 1234:", protect_rtp(ext, 0).hex())


if __name__ == "__main__":
    main()
