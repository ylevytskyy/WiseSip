#!/usr/bin/env bash
# Build the macOS sample app, sign it ad hoc and open it.
# Usage: scripts/run-macos-sample.sh [--pair] [--auto-call] [--synthetic] [--no-open] [-- <app args>]
#   --pair        two instances with synthetic sources: 1001 at window-x 40, 1003 (silent) at window-x 1240,
#                 server $WISESIP_PBX_HOST (default 127.0.0.1) port 5070, logs and snapshots in .logs/
#   --auto-call   with --pair: 1003 answers by itself and 1001 calls it 2 s after registering
#   --synthetic   use the synthetic camera and the test tone
#   --no-open     build and sign only
#   -- <args>     passed to the app as they are (single instance)
# Prints the path of platforms/swift/.build/WiseSipDemo.app.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

pair=0
auto_call=0
synthetic=0
open_app=1
app_args=()
while [[ $# -gt 0 ]]; do
  case "$1" in
    --pair) pair=1 ;;
    --auto-call) auto_call=1 ;;
    --synthetic) synthetic=1 ;;
    --no-open) open_app=0 ;;
    --) shift; app_args=("$@"); break ;;
    *) echo "unknown option: $1" >&2; exit 2 ;;
  esac
  shift
done

PKG="platforms/swift"
PROJECT_DIR="$ROOT_DIR/$PKG/Examples/WiseSipDemo"
DERIVED="$ROOT_DIR/$PKG/.build/macos-demo-release"
APP="$ROOT_DIR/$PKG/.build/WiseSipDemo.app"

scripts/build-apple-xcframework.sh --macos-only
xcodebuild build -project "$PROJECT_DIR/WiseSipDemo.xcodeproj" -scheme WiseSipDemo -configuration Release \
  -destination "platform=macOS" -derivedDataPath "$DERIVED" -quiet

rm -rf "$APP"
mkdir -p "$(dirname "$APP")"
cp -R "$DERIVED/Build/Products/Release/WiseSipDemo.app" "$APP"
echo "$APP"

if [[ $open_app -eq 0 ]]; then
  exit 0
fi

mkdir -p .logs
if [[ $pair -eq 1 ]]; then
  host="${WISESIP_PBX_HOST:-127.0.0.1}"
  common=(--server "$host" --port 5070 --transport udp --synthetic --auto-register)
  second=(--user 1003 --password test1003 --window-x 1240 --silent
    --log "$ROOT_DIR/.logs/demo-1003.log" --snapshot "$ROOT_DIR/.logs/demo-1003.png")
  first=(--user 1001 --password test1001 --window-x 40
    --log "$ROOT_DIR/.logs/demo-1001.log" --snapshot "$ROOT_DIR/.logs/demo-1001.png")
  if [[ $auto_call -eq 1 ]]; then
    second+=(--auto-answer)
    first+=(--auto-call 1003)
  fi
  open -n "$APP" --args "${common[@]}" "${second[@]}"
  sleep 1
  open -n "$APP" --args "${common[@]}" "${first[@]}"
else
  extra=()
  [[ $synthetic -eq 1 ]] && extra+=(--synthetic)
  open -n "$APP" --args ${extra[@]+"${extra[@]}"} ${app_args[@]+"${app_args[@]}"}
fi
