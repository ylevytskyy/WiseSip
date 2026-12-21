#!/usr/bin/env bash
# One-command local SDK prep, so every sample can be built from packed artifacts (no paths into the monorepo):
#   apple   universal platforms/swift/WiseSipCore.xcframework (macOS + iOS + iOS simulator)
#   android the Core's JNI libraries (scripts/build-android-core.sh), then :wisesip, :wisesip-ui, :wisesip-telecom and
#           :wisesip-push published as org.wisesip:<module>:0.0.0 to the local Maven repository (~/.m2)
#   expo    wisesip-expo staged with its own Swift sources and xcframework (scripts/pack-expo-sdk.sh), packed to dist/
#   python  the Core library in the package (scripts/build-python-sdk.sh), the wheel in platforms/python/dist and dist/
# Usage: scripts/pack-sdks.sh [apple|android|expo|python ...]   (no argument: all four, in that order)
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

parts=("$@")
[[ ${#parts[@]} -gt 0 ]] || parts=(apple android expo python)
for part in "${parts[@]}"; do
  case "$part" in
    apple | android | expo | python) ;;
    *) echo "unknown part: $part" >&2; echo "usage: scripts/pack-sdks.sh [apple|android|expo|python ...]" >&2; exit 2 ;;
  esac
done

DIST="$ROOT_DIR/dist"
mkdir -p "$DIST"

for part in "${parts[@]}"; do
  echo "== pack-sdks: $part"
  case "$part" in
    apple)
      scripts/build-apple-xcframework.sh
      ;;
    android)
      scripts/build-android-core.sh
      platforms/android/gradlew -p platforms/android publishToMavenLocal
      ;;
    expo)
      scripts/pack-expo-sdk.sh --tarball
      rm -f "$DIST"/wisesip-expo-*.tgz
      mv -f platforms/expo/wisesip-expo/wisesip-expo-*.tgz "$DIST/"
      ;;
    python)
      scripts/build-python-sdk.sh
      rm -f platforms/python/dist/wisesip-*.whl
      uv build --wheel --project platforms/python -o platforms/python/dist
      rm -f "$DIST"/wisesip-*.whl
      cp -f platforms/python/dist/wisesip-*.whl "$DIST/"
      ;;
  esac
done

echo "packed: ${parts[*]}"
ls -1 "$DIST"
