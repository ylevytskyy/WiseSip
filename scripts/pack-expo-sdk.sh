#!/usr/bin/env bash
# Stage self-contained iOS native files inside platforms/expo/wisesip-expo so it can be packed (`npm pack`) or used
# outside the monorepo without symlinks into platforms/swift.
# Usage: scripts/pack-expo-sdk.sh [--tarball]
#   --tarball  also runs `npm pack` in platforms/expo/wisesip-expo and prints the tarball path
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

make_tarball=0
while [[ $# -gt 0 ]]; do
  case "$1" in
    --tarball) make_tarball=1 ;;
    *) echo "usage: scripts/pack-expo-sdk.sh [--tarball]" >&2; exit 2 ;;
  esac
  shift
done

XCFRAMEWORK="$ROOT_DIR/platforms/swift/WiseSipCore.xcframework"
if [[ ! -d "$XCFRAMEWORK/ios-arm64-simulator" ]]; then
  scripts/build-apple-xcframework.sh
fi

MOD_IOS="$ROOT_DIR/platforms/expo/wisesip-expo/ios"
rm -rf "$MOD_IOS/WiseSipSDK" "$MOD_IOS/WiseSipCore.xcframework"
cp -R "$ROOT_DIR/platforms/swift/Sources/WiseSip" "$MOD_IOS/WiseSipSDK"
cp -R "$XCFRAMEWORK" "$MOD_IOS/WiseSipCore.xcframework"
echo "staged $MOD_IOS/WiseSipSDK and $MOD_IOS/WiseSipCore.xcframework"

if [[ $make_tarball -eq 1 ]]; then
  (cd "$ROOT_DIR/platforms/expo/wisesip-expo" && npm pack)
fi
