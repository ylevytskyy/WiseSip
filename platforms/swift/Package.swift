// swift-tools-version: 6.0
import PackageDescription

// The Core: scripts/build-apple-xcframework.sh builds WiseSipCore.xcframework next to this file.
let package = Package(
    name: "WiseSip",
    defaultLocalization: "en",
    platforms: [.macOS(.v14), .iOS(.v17)],
    products: [
        .library(name: "WiseSip", targets: ["WiseSip"]),
        .library(name: "WiseSipUI", targets: ["WiseSipUI"]),
        .library(name: "WiseSipCallKit", targets: ["WiseSipCallKit"]),
        .library(name: "WiseSipPush", targets: ["WiseSipPush"]),
    ],
    targets: [
        .binaryTarget(name: "CWiseSip", path: "WiseSipCore.xcframework"),
        // Test-only: a dependency of every test target and of nothing else, never of a library product (it turns the
        // real-device guard of the tests on when a test bundle loads).
        .target(name: "WiseSipTestGuard"),
        .target(
            name: "WiseSip",
            dependencies: ["CWiseSip"],
            swiftSettings: [.swiftLanguageMode(.v6)]
        ),
        .target(
            name: "WiseSipUI",
            dependencies: ["WiseSip"],
            resources: [.process("Resources")],
            swiftSettings: [.swiftLanguageMode(.v6)]
        ),
        // CallKit (iOS only; every file is empty on macOS).
        .target(
            name: "WiseSipCallKit",
            dependencies: ["WiseSip"],
            swiftSettings: [.swiftLanguageMode(.v6)]
        ),
        // PushKit, the sign-in at the Push Gateway and the call that a push wakes (iOS only; every file is empty on macOS).
        .target(
            name: "WiseSipPush",
            dependencies: ["WiseSip", "WiseSipCallKit"],
            swiftSettings: [.swiftLanguageMode(.v6)]
        ),
        .testTarget(
            name: "WiseSipPushTests",
            dependencies: ["WiseSipPush", "WiseSipCallKit", "WiseSip", "CWiseSip", "WiseSipTestGuard"],
            swiftSettings: [.swiftLanguageMode(.v6)]
        ),
        .testTarget(
            name: "WiseSipCallKitTests",
            dependencies: ["WiseSipCallKit", "WiseSip", "CWiseSip", "WiseSipTestGuard"],
            swiftSettings: [.swiftLanguageMode(.v6)]
        ),
        .testTarget(
            name: "WiseSipTests",
            dependencies: ["WiseSip", "WiseSipTestGuard"],
            swiftSettings: [.swiftLanguageMode(.v6)]
        ),
        // Renders with AppKit (macOS only; empty on iOS).
        .testTarget(
            name: "WiseSipUITests",
            dependencies: ["WiseSipUI", "WiseSip", "WiseSipTestGuard"],
            swiftSettings: [.swiftLanguageMode(.v6)]
        ),
        // The conformance runner: public API only (no @testable import), the scenarios of ../../conformance.
        .testTarget(
            name: "WiseSipConformanceTests",
            dependencies: ["WiseSip", "WiseSipTestGuard"],
            swiftSettings: [.swiftLanguageMode(.v6)]
        ),
    ]
)
