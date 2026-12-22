#!/usr/bin/env bash
# Builds the macOS arm64 native library of the .NET demo from crates/wisesip-abi.
# Usage: scripts/build-dotnet-native-macos.sh
# Output: platforms/dotnet/artifacts/native/osx-arm64/libwisesip_native.dylib (gitignored build product);
# the last stdout line is its path. Log: .logs/dotnet-native-macos-build.log.
# Exit 0: built; 2: setup error or failed build.
set -euo pipefail

setup_error() {
  echo "SETUP ERROR: $*" >&2
  exit 2
}

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

TARGET=aarch64-apple-darwin
OUT_DIR="$ROOT_DIR/platforms/dotnet/artifacts/native/osx-arm64"
OUT="$OUT_DIR/libwisesip_native.dylib"

[[ "$(uname -s)" == "Darwin" ]] || setup_error "this script builds the macOS library and needs macOS"
[[ "$(uname -m)" == "arm64" ]] || setup_error "this script needs an arm64 Mac (found $(uname -m))"
command -v cargo >/dev/null 2>&1 || setup_error "cargo is not installed (https://rustup.rs)"
command -v rustup >/dev/null 2>&1 || setup_error "rustup is not installed (https://rustup.rs)"
grep -qx "$TARGET" <<<"$(rustup target list --installed)" \
  || setup_error "the Rust target $TARGET is missing: run 'rustup target add $TARGET'"

# Same deployment target as scripts/build-apple-xcframework.sh, so dependency builds are shared.
export MACOSX_DEPLOYMENT_TARGET=14.0

mkdir -p .logs "$OUT_DIR"
log=".logs/dotnet-native-macos-build.log"
{
  # Without DTLS, as in scripts/dotnet.sh.
  cargo build -p wisesip-abi --release --target "$TARGET" \
    --no-default-features --features wisesip-abi/tls,wisesip-abi/e2e,wisesip-abi/srtp \
    && cp "target/$TARGET/release/libwisesip.dylib" "$OUT"
} >"$log" 2>&1 || {
  tail -n 40 "$log" >&2
  echo "build-dotnet-native-macos: the build failed (log: $log)" >&2
  exit 2
}

echo "$OUT"
