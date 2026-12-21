# WiseSip Python Echo Bot

Standalone asyncio SIP bot that registers an account, answers every incoming call, and echoes the caller's audio back.

## Prerequisites

1. Python 3.11+ and [`uv`](https://docs.astral.sh/uv/).
2. Build the native library and the wheel once, from the repository root:

```bash
scripts/build-python-sdk.sh
uv build --wheel --project platforms/python -o platforms/python/dist
```

## Run inside this repository

```bash
cd platforms/python/examples/echo-bot
uv run echo_bot.py USER PASSWORD DOMAIN --port 5060
```

`pyproject.toml` takes `wisesip` only from the wheel directory `../../dist` (an explicit flat index, so a package of the
same name on a public index is never used). `uv.lock` is not checked in: uv writes the wheel directory into it as an absolute path.
After rebuilding the wheel (same version 0.0.0), run once with `uv run --reinstall-package wisesip echo_bot.py ...`.

## Run standalone (copied out of the repository)

Copy `echo-bot/` anywhere, put the `wisesip-*.whl` in a directory next to it, and point `url` of the
`wisesip-wheels` index in `pyproject.toml` at that directory (for example `url = "wheels"`). Then run:

```bash
uv run echo_bot.py USER PASSWORD DOMAIN --port 5060
```
