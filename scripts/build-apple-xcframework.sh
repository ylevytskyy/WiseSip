#!/usr/bin/env bash
# Build the Core's C ABI as platforms/swift/WiseSipCore.xcframework (a static library per slice).
# Usage: scripts/build-apple-xcframework.sh [--macos-only]
#   --macos-only   the aarch64-apple-darwin slice alone (no iOS Rust targets needed)
# Slices: aarch64-apple-darwin, aarch64-apple-ios, aarch64-apple-ios-sim. Each carries libwisesip.a
# and a headers directory with wisesip.h and a module.modulemap naming the module CWiseSip.
# The framework is ignored by git; platforms/swift/Package.swift names it as a binaryTarget.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

targets=(aarch64-apple-darwin aarch64-apple-ios aarch64-apple-ios-sim)
macos_only=0
while [[ $# -gt 0 ]]; do
  case "$1" in
    --macos-only) targets=(aarch64-apple-darwin); macos_only=1 ;;
    *) echo "unknown option: $1" >&2; echo "usage: scripts/build-apple-xcframework.sh [--macos-only]" >&2; exit 2 ;;
  esac
  shift
done

export MACOSX_DEPLOYMENT_TARGET=14.0
export IPHONEOS_DEPLOYMENT_TARGET=17.0

OUT="$ROOT_DIR/platforms/swift/WiseSipCore.xcframework"
HEADER="$ROOT_DIR/crates/wisesip-abi/include/wisesip.h"
STAGE="$(mktemp -d "${TMPDIR:-/tmp}/wisesip-xcframework.XXXXXX")"
trap 'rm -rf "$STAGE"' EXIT

args=()
for target in "${targets[@]}"; do
  cargo rustc -p wisesip-abi --lib --release --target "$target" --crate-type staticlib
  lib="target/$target/release/libwisesip.a"
  [[ -f "$lib" ]] || { echo "build-apple-xcframework: $lib was not built" >&2; exit 1; }
  headers="$STAGE/$target/headers"
  mkdir -p "$headers"
  cp "$HEADER" "$headers/wisesip.h"
  cat >"$headers/module.modulemap" <<'MODULEMAP'
module CWiseSip {
    header "wisesip.h"
    export *
}
MODULEMAP
  args+=(-library "$ROOT_DIR/$lib" -headers "$headers")
done

# When rebuilding only macOS, preserve any existing iOS slices so iOS / Expo samples do not break.
if [[ $macos_only -eq 1 && -d "$OUT" ]]; then
  for slice in ios-arm64 ios-arm64-simulator; do
    if [[ -f "$OUT/$slice/libwisesip.a" && -d "$OUT/$slice/Headers" ]]; then
      mkdir -p "$STAGE/preserve/$slice"
      cp "$OUT/$slice/libwisesip.a" "$STAGE/preserve/$slice/libwisesip.a"
      cp -R "$OUT/$slice/Headers" "$STAGE/preserve/$slice/Headers"
      echo "kept the existing $slice slice (not rebuilt; run without --macos-only to rebuild it)" >&2
      args+=(-library "$STAGE/preserve/$slice/libwisesip.a" -headers "$STAGE/preserve/$slice/Headers")
    fi
  done
fi

rm -rf "$OUT"
xcodebuild -create-xcframework "${args[@]}" -output "$OUT"
echo "built $OUT (${targets[*]})"
