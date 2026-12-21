#!/usr/bin/env bash
# Build and run the .NET demo (platforms/dotnet/samples/Demo, Avalonia) on macOS.
# Usage: scripts/run-dotnet-demo.sh [<launch argument>...]
#   Every argument goes to the demo as it is (key=value or --key=value). Examples:
#     --simulated                       the simulated phone: no PBX, no native library needed at run time
#     accounts=1001:test1001 server=127.0.0.1 port=5070 transport=udp synthetic=1 auto-register=1
#     accounts=1001:test1001 server=127.0.0.1 port=5070 script=wait=4,call=1003
#   Without --simulated the demo uses the real phone and needs the native library; this script builds it when it is missing
#   (scripts/build-dotnet-native-macos.sh, needs Rust and an arm64 Mac).
# Runs from platforms/dotnet/samples so that its global.json pins the .NET SDK. Windows: see platforms/dotnet/samples/README.md.
# Exit code: the demo's; 2 a setup error or a failed native build.
set -euo pipefail

setup_error() {
  echo "SETUP ERROR: $*" >&2
  exit 2
}

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

[[ "$(uname -s)" == "Darwin" ]] || setup_error "this script runs the demo on macOS; on Windows use 'dotnet run --project Demo' (platforms/dotnet/samples/README.md)"
command -v dotnet >/dev/null 2>&1 || setup_error "dotnet is not on PATH (install the .NET 10 SDK)"

LIB="$ROOT_DIR/platforms/dotnet/artifacts/native/osx-arm64/libwisesip_native.dylib"
if [[ ! -f "$LIB" ]]; then
  echo "run-dotnet-demo: building the native library" >&2
  scripts/build-dotnet-native-macos.sh >&2
fi

cd platforms/dotnet/samples
exec dotnet run --project Demo -- "$@"
