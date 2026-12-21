#!/usr/bin/env bash
# The iOS E2E store of the Expo module (platforms/expo/wisesip-expo/ios/EndToEndStore.swift), tested on macOS: the store and
# ios/Tests/EndToEndStoreTests.swift are compiled together with swiftc (Swift 6, warnings are errors) and run. Most cases use a
# memory key store; one goes through the real (login) Keychain.
# Usage: scripts/test-expo-e2e-store.sh
# Exit 0: every case passed. 1: a case failed or the build failed. Prints "PASS <case>" / "FAIL <case>" and a total.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
IOS="$ROOT_DIR/platforms/expo/wisesip-expo/ios"
OUT="$(mktemp -d "${TMPDIR:-/tmp}/expo-e2e-store.XXXXXX")"
trap 'rm -rf "$OUT"' EXIT

xcrun swiftc -swift-version 6 -parse-as-library -warnings-as-errors -O \
  -module-name EndToEndStoreTests \
  "$IOS/EndToEndStore.swift" "$IOS/Tests/EndToEndStoreTests.swift" \
  -o "$OUT/e2e-store-tests"
"$OUT/e2e-store-tests"
