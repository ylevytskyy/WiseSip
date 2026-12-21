#!/usr/bin/env bash
# Usage: scripts/build-android-core.sh
# Builds the JNI library of the Kotlin SDK: libwisesip_jni.so for arm64-v8a and x86_64 into
# platforms/android/wisesip/src/main/jniLibs (ignored by git), and the host build
# target/release/libwisesip_jni.{dylib,so} that the JVM unit tests load.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

command -v cargo-ndk >/dev/null 2>&1 || { echo "build-android-core: cargo-ndk is not installed (cargo install cargo-ndk)" >&2; exit 2; }
: "${ANDROID_HOME:?build-android-core: ANDROID_HOME is not set}"

cargo ndk -t arm64-v8a -t x86_64 -o platforms/android/wisesip/src/main/jniLibs build -p wisesip-jni --release
# cargo ndk also copies the C ABI crate's own library, which the JNI library holds inside itself.
rm -f platforms/android/wisesip/src/main/jniLibs/*/libwisesip.so
cargo build -p wisesip-jni --release
