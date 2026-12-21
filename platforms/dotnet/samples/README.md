# The .NET demo

`Demo` is a desktop app (Avalonia, .NET 10) that mirrors the Expo sample (`platforms/expo/wise_sip_demo`): the same screens, the same
behaviour, on macOS and Windows. It replaced the WinUI Quickstart. The projects:

| Project | What it is |
|---|---|
| `Demo` | The app: window, launch arguments, the phone on the `WiseSip` SDK, secret stores. |
| `Demo.Core` | The logic without UI types: model, design tokens, strings, simulated phone. |
| `Demo.Core.Tests`, `Demo.Tests` | Their tests (xUnit). |

`global.json` here pins the .NET SDK, so run every `dotnet` command from this folder.

## Run it

macOS (arm64, needs the .NET 10 SDK, Rust for the native library), from the repository root:

```bash
scripts/run-dotnet-demo.sh --simulated
```

The script builds `libwisesip_native.dylib` when it is missing, then builds and runs the demo. Your arguments go to the demo as they are.

Windows (x64, .NET 10 SDK): build `wisesip_native.dll` and put it at `platforms/dotnet/artifacts/native/win-x64/wisesip_native.dll`
(the `cargo build --release -p wisesip-abi` step of `.github/workflows/windows.yml`; the output `wisesip.dll` is copied under that name). Then:

```powershell
cd platforms/dotnet/samples
dotnet run --project Demo -- --simulated
```

## Launch arguments

Each is `key=value` or `--key=value`; unknown ones are ignored, the first of a key wins.

| Argument | Meaning |
|---|---|
| `--simulated` | A simulated phone: no network, no native library, nothing written to your files or secret store. `clock`, `preview`, `profiles`, `incoming` and `editor` also select it. |
| `accounts=1001:pw,1003:pw` | Accounts to sign in as (user:password). Such a launch is temporary: the saved accounts and the secret store stay closed. |
| `server=`, `port=`, `transport=udp\|tcp` | The SIP server and its port (the test PBX: 127.0.0.1, 5070). |
| `synthetic=1`, `silent=1` | Test tone and synthetic camera; mute the ringing. |
| `auto-register=1`, `auto-answer=1` | Register at start; answer incoming calls. |
| `script=wait=4,call=1003,wait-calls=1,wait=5,hang-up` | Steps the app runs by itself after the start. |
| `theme=light\|dark`, `lang=pl` | Appearance and language. |

Examples:

```bash
scripts/run-dotnet-demo.sh --simulated --theme=dark
scripts/run-dotnet-demo.sh accounts=1001:test1001 server=127.0.0.1 port=5070 transport=udp synthetic=1 auto-register=1
scripts/run-dotnet-demo.sh accounts=1001:test1001 server=127.0.0.1 port=5070 transport=udp synthetic=1 auto-register=1 script=wait=4,call=1003
```

(`scripts/run-pbx.sh` starts the test PBX.) A real launch logs `DOTNET_CALL decoded=<n> audio_frames=<m>` to standard output during a call.

## Where passwords go

A password is kept in the operating system's secret store: the Keychain on macOS, the Credential Manager on Windows. The saved accounts, the theme and the language are in one `settings.json`: `~/Library/Application Support/WiseSipDemo` on macOS,
`%APPDATA%\WiseSipDemo` on Windows. Passwords given on the command line (`accounts=`) are kept nowhere, but any user of the machine sees them in `ps` while the demo runs (the same as the Expo gate): use them only for throwaway PBX accounts, and add a real account in the account editor, which keeps its password in the Keychain. A password longer than 1000 bytes is refused by the Keychain store (`security -i` cuts longer lines). Simulated launches keep everything in memory.

## Tests

```bash
cd platforms/dotnet/samples
dotnet test Demo.sln --filter "Category!=Look&Category!=Native&Category!=Secrets"   # logic
```

Category `Look` compares the app's pictures with the reference pictures of `specs/dotnet-demo/reference`; `Native` needs the native library and
the test PBX; `Secrets` uses the macOS Keychain. All of them, and the check that the frozen paths are untouched, run with:

```bash
scripts/verify-dotnet-demo.sh [--allow-skip] [logic look mac-call secrets windows untouched]
```
