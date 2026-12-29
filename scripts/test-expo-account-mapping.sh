#!/usr/bin/env bash
# The mapping of accounts and calls in the Expo module's iOS half (platforms/expo/wisesip-expo/ios/{Account,Call}Mapping.swift),
# tested on macOS: a throwaway Swift package over the Swift SDK takes those files, ios/Tests and the SDK's own fake Core.
# Usage: scripts/test-expo-account-mapping.sh   (needs platforms/swift/WiseSipCore.xcframework: scripts/build-apple-xcframework.sh)
# Exit: that of swift test.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
IOS="$ROOT_DIR/platforms/expo/wisesip-expo/ios"
# Kept between runs: the SDK is compiled once.
PACKAGE="$ROOT_DIR/platforms/swift/.build/expo-account-mapping"
mkdir -p "$PACKAGE/Sources/AccountMapping" "$PACKAGE/Tests/AccountMappingTests"
cp "$IOS/AccountMapping.swift" "$IOS/CallMapping.swift" "$PACKAGE/Sources/AccountMapping/"
cp "$IOS/Tests/AccountMappingTests.swift" "$IOS/Tests/CallMappingTests.swift" "$ROOT_DIR/platforms/swift/Tests/WiseSipTests/FakeCore.swift" \
  "$PACKAGE/Tests/AccountMappingTests/"
cat >"$PACKAGE/Package.swift" <<EOF
// swift-tools-version: 6.0
import PackageDescription

let package = Package(
    name: "AccountMapping",
    platforms: [.macOS(.v14)],
    dependencies: [.package(name: "WiseSip", path: "$ROOT_DIR/platforms/swift")],
    targets: [
        .target(name: "AccountMapping", dependencies: [.product(name: "WiseSip", package: "WiseSip")]),
        .testTarget(name: "AccountMappingTests", dependencies: ["AccountMapping", .product(name: "WiseSip", package: "WiseSip")]),
    ])
EOF
swift test --package-path "$PACKAGE"
