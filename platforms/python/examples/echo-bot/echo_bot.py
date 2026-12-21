"""Echo bot: registers, answers every incoming call and sends the caller's audio back.

python echo_bot.py USER PASSWORD DOMAIN [--port 5060]
"""

import argparse
import asyncio

from wisesip import Call, Phone, PhoneError


async def echo(call: Call, rate: int) -> None:
    call.answer()
    frames = 0
    async for samples in call.audio:
        try:
            call.send_audio(samples, rate)
        except PhoneError:
            break  # frames buffered before the end are handed out after it
        frames += 1
    end = await call.ended()
    print(f"call from {call.remote}: {end.kind.value}, {frames} frames echoed", flush=True)


async def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("user")
    parser.add_argument("password")
    parser.add_argument("domain")
    parser.add_argument("--port", type=int, default=5060)
    args = parser.parse_args()
    async with Phone(args.user, args.password, args.domain, port=args.port) as phone:
        calls = [asyncio.ensure_future(echo(call, 8000)) async for call in phone.incoming()]
        await asyncio.gather(*calls)


if __name__ == "__main__":
    asyncio.run(main())
