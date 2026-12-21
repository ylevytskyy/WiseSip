#!/usr/bin/env bash
# Checks the macOS native library of the .NET demo (the artifact only; it does not build).
# Usage: scripts/tests/dotnet-native-macos.sh. Exit 0: all pass; 1: a check failed.
# Build it first with scripts/build-dotnet-native-macos.sh.
set -uo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
LIB="$ROOT_DIR/platforms/dotnet/artifacts/native/osx-arm64/libwisesip_native.dylib"

failed=0
pass() { echo "ok   $1"; }
fail() { echo "FAIL $1"; failed=1; }

if [[ -f "$LIB" ]]; then
  pass "the library exists"
else
  fail "the library exists: $LIB is missing (run scripts/build-dotnet-native-macos.sh)"
  echo "1 or more checks failed"
  exit 1
fi

if [[ "$(lipo -archs "$LIB" 2>&1)" == "arm64" ]]; then pass "lipo says arm64"; else fail "lipo says arm64"; fi

if grep -q 'Mach-O 64-bit dynamically linked shared library' <<<"$(file "$LIB")"; then
  pass "file says a Mach-O 64-bit dynamically linked shared library"
else
  fail "file says a Mach-O 64-bit dynamically linked shared library"
fi

exports="$(nm -gU "$LIB" 2>&1)"
for sym in ws_abi_version ws_status_text ws_phone_start ws_phone_dial ws_bridge_start; do
  if grep -q " _${sym}\$" <<<"$exports"; then pass "exports $sym"; else fail "exports $sym"; fi
done

version="$(python3 -I -c '
import ctypes, sys
lib = ctypes.CDLL(sys.argv[1])
lib.ws_abi_version.restype = ctypes.c_uint
lib.ws_abi_version.argtypes = []
print(lib.ws_abi_version())
' "$LIB" 2>&1)"
if [[ "$version" == "2" ]]; then pass "ws_abi_version() is 2"; else fail "ws_abi_version() is 2 (got '$version')"; fi

if codesign --verify "$LIB" 2>/dev/null; then pass "codesign --verify passes"; else fail "codesign --verify passes"; fi

if [[ -z "$(git -C "$ROOT_DIR" status --porcelain -- crates)" ]]; then pass "git status shows no change under crates/"; else fail "git status shows no change under crates/"; fi
if [[ -z "$(git -C "$ROOT_DIR" diff --stat HEAD -- crates)" ]]; then pass "git diff shows no change under crates/"; else fail "git diff shows no change under crates/"; fi

if [[ $failed -eq 0 ]]; then echo "all checks passed"; else echo "1 or more checks failed"; fi
exit $failed
