"""The app of the stage ice-python: one relay-only video call with the Python SDK. For live checks only.

For 8 s it sends a 440 Hz tone and a picture, and writes what it hears to the WAV file. Prints "STATS decoded=<n> audio=<n>": the
pictures of the far end that it decoded and the packets of sound that it got.

Usage: ice-python-call.py <user> <number to call> <port> <TURN port> <TURN user> <TURN password> <heard.wav>
Exit 0: the call was answered and we hung up.
"""

import asyncio
import sys
import wave

from wisesip import CallEndKind, IceServer, Phone

RATE = 8000


async def main(user: str, far: str, port: int, turn: IceServer, heard: str) -> int:
    async with Phone(
        user,
        f"test{user}",
        "127.0.0.1",
        port=port,
        media="synthetic",
        playback_rate=RATE,
        ice="relay_only",
        ice_servers=[turn],
    ) as phone:
        call = await phone.dial(far, video=True)
        print("CALL answered", flush=True)
        blocks: list[bytes] = []

        async def listen() -> None:
            async for block in call.audio:
                blocks.append(block.tobytes())

        listening = asyncio.create_task(listen())
        await asyncio.sleep(8)
        stats = await call.stats()
        assert stats is not None
        print(f"STATS decoded={stats.video_frames_decoded} audio={stats.audio_rtp_received}", flush=True)
        print(f"PATHS {call.audio_path} {call.video_path}", flush=True)
        call.hang_up()
        end = await call.ended()
        await asyncio.wait_for(listening, 10)
        with wave.open(heard, "wb") as file:
            file.setnchannels(1)
            file.setsampwidth(2)
            file.setframerate(RATE)
            file.writeframes(b"".join(blocks))
        print(f"ENDED {end.kind}", flush=True)
        return 0 if end.kind is CallEndKind.LOCAL_HANGUP else 1


me, number, sip_port, turn_port, turn_user, turn_password, wav = sys.argv[1:]
server = IceServer("turn_udp", "127.0.0.1", int(turn_port), turn_user, turn_password)
sys.exit(asyncio.run(main(me, number, int(sip_port), server, wav)))
