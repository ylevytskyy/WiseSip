"""The app of the stage srtp-python: one encrypted video call with the Python SDK. For live checks only.

First it registers with a server whose CA the system does not know, which must fail; then it trusts the CA as the README
says, with SSL_CERT_FILE. Then two calls that the PBX must refuse, since the extension takes one kind of encrypted media only:
a plain one, and one with the other key exchange. Then the call.

Usage: srtp-python-call.py <sdes|dtls> <user> <number to call> <port> <CA file>   Exit 0: all three were refused, then a call was made.
"""

import asyncio
import os
import sys

from wisesip import CallEndKind, CallFailed, Phone, RegistrationError


async def main(keys: str, user: str, far: str, port: int, ca: str) -> int:
    def phone(encryption: str = "required", exchange: str = keys) -> Phone:
        return Phone(
            user,
            f"test{user}",
            "127.0.0.1",
            port=port,
            transport="tls",
            media="synthetic",
            media_encryption=encryption,
            key_exchange=exchange,
        )

    os.environ.pop("SSL_CERT_FILE", None)
    os.environ.pop("SSL_CERT_DIR", None)
    try:
        async with phone():
            print("NOT REFUSED: a certificate of an unknown CA was accepted", flush=True)
            return 1
    except RegistrationError as refused:
        reason = refused.registration.reason
        print(f"REFUSED {reason}", flush=True)
        if "certificate" not in reason.lower():
            return 1
    os.environ["SSL_CERT_FILE"] = ca
    other = "dtls" if keys == "sdes" else "sdes"
    for encryption, exchange in (("off", keys), ("required", other)):
        async with phone(encryption, exchange) as wrong:
            try:
                await wrong.dial(far, video=True)
            except CallFailed as refused:
                if refused.end.kind is not CallEndKind.MEDIA:
                    print(f"NOT REFUSED for its media: {refused}", flush=True)
                    return 1
                print(f"REFUSED {encryption} {exchange}: {refused}", flush=True)
            else:
                print(f"NOT REFUSED: a call with {encryption} {exchange}", flush=True)
                return 1
    async with phone() as registered:
        print("REGISTERED", flush=True)
        call = await registered.dial(far, video=True)
        await asyncio.sleep(8)
        stats = await call.stats()
        assert stats is not None
        print(
            f"STATS decoded={stats.video_frames_decoded} audio={stats.audio_rtp_received}",
            flush=True,
        )
        call.hang_up()
        print(f"ENDED {(await call.ended()).kind}", flush=True)
    return 0


sys.exit(asyncio.run(main(sys.argv[1], sys.argv[2], sys.argv[3], int(sys.argv[4]), sys.argv[5])))
