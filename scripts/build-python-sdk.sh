#!/usr/bin/env bash
# Builds the Core library and the test proxy, and copies the dynamic library into the Python
# package (platforms/python/src/wisesip/_native/, ignored by git).
set -euo pipefail
cd "$(dirname "$0")/.."

cargo build -p wisesip-abi -p wisesip-testproxy --release

case "$(uname -s)" in
  Darwin) lib=libwisesip.dylib ;;
  Linux) lib=libwisesip.so ;;
  MINGW* | MSYS* | CYGWIN*) lib=wisesip.dll ;;
  *) echo "build-python-sdk: unknown system $(uname -s)" >&2; exit 2 ;;
esac

target_dir="${CARGO_TARGET_DIR:-target}"
native=platforms/python/src/wisesip/_native
mkdir -p "$native"
# Not over the one that is there: macOS kills a process that loads a library whose file was written over.
cp "$target_dir/release/$lib" "$native/$lib.new"
mv -f "$native/$lib.new" "$native/$lib"
echo "build-python-sdk: $native/$lib"
