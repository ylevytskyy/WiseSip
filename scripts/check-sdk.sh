#!/usr/bin/env bash
# One SDK's checks of a pull request (.github/workflows/sdks.yml): builds the Core and the SDK, runs the SDK's tests on the
# test proxy, and wants every scenario file played (scripts/conformance-total.sh). Needs no PBX, phone or simulator.
# Usage: scripts/check-sdk.sh swift|kotlin|dotnet|python [--judge <log>]
#   swift   on a Mac: every test of platforms/swift for macOS
#   kotlin  on this machine's JVM: the unit tests of :wisesip, :wisesip-telecom and :wisesip-push (needs ANDROID_HOME)
#   dotnet  the tests of platforms/dotnet: with this machine's .NET SDK on Linux, else in the container of scripts/dotnet.sh
#   python  the tests of platforms/python (needs uv)
#   --judge runs nothing: it judges the log of an earlier run
# A skipped test is red too, since it checked nothing, but for the tests named in may_skip.
# Log: .logs/check-sdk-<sdk>.log. Exit 0: all pass; 1: a build or test failed, or not everything ran; 2: usage or setup error.
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/.."
setup_error() { echo "SETUP ERROR: $*" >&2; exit 2; }
fail() { echo "FAIL $sdk: $*"; exit 1; }
need() { command -v "$1" >/dev/null 2>&1 || setup_error "$1 is not installed"; }

[[ $# -eq 1 || ( $# -eq 3 && "$2" == --judge ) ]] || setup_error "usage: scripts/check-sdk.sh swift|kotlin|dotnet|python [--judge <log>]"
sdk="$1"
log=".logs/check-sdk-$sdk.log"

# What the SDK's runner plays; how its test tool writes a skipped test; the tests that may skip: they need the PBX's TLS
# port, and one a real camera.
plays=(conformance/scenarios conformance/bridge)
may_skip='^$'
case "$sdk" in
  swift)
    plays+=(conformance/messages)
    skip_line='(Test|Suite) .* skipped'
    may_skip='Test (accountOverTLSRegistersWithThePBXsCA|accountOverTLSWithAnotherCAFailsToRegister|theRealCamerasBuffersHoldWhatTheABIReads)\(\) skipped'
    ;;
  kotlin)
    plays+=(conformance/messages)
    skip_line='^[^ ]+ > .* SKIPPED$'
    may_skip='^(AccountsMessagesTest > overTlsOnThePbx|TlsTest > anAccountOverTls)[A-Za-z0-9]* SKIPPED$'
    ;;
  dotnet) skip_line='^ +Skipped ' ;;
  python) skip_line='^SKIPPED ' ;;
  *) setup_error "unknown SDK: $sdk" ;;
esac

judge() {
  scripts/conformance-total.sh "$log" "${plays[@]}" || fail "the conformance scenarios"
  local skipped
  skipped="$(grep -aE "$skip_line" "$log" | grep -avE "$may_skip" || true)"
  [[ -z "$skipped" ]] || { echo "$skipped"; fail "these tests were skipped"; }
  echo "PASS $sdk"
}

if [[ $# -eq 3 ]]; then
  log="$3"
  judge
  exit 0
fi

mkdir -p .logs
# The tests must use the proxy that is started here, not a server of the caller.
unset WISESIP_TEST_SERVER WISESIP_TEST_SERVER_KIND WISESIP_TEST_USERS WISESIP_PBX_TLS WISESIP_TEST_REAL_DEVICES
# tests <command...>: shows the output and adds it to the log for the judge. Where a Core that tells no answer of a call
# leaves the other tests waiting past the job's time (Swift, Python), the scenarios go first: they name what is wrong.
: >"$log"
tests() { "$@" 2>&1 | tee -a "$log" || fail "the tests (log: $log)"; }

case "$sdk" in
  swift)
    need swift
    scripts/build-apple-xcframework.sh --macos-only
    swift build --package-path platforms/swift --build-tests
    # One after another on GitHub: its Macs are slow, and over 300 tests at once share one main thread there.
    # shellcheck disable=SC2086 # no argument at all when CI is not set
    for part in --filter --skip; do
      tests scripts/with-testproxy.sh swift test ${CI:+--no-parallel} --package-path platforms/swift $part '^WiseSipConformanceTests\.'
    done
    ;;
  kotlin)
    [[ -n "${ANDROID_HOME:-}" ]] || setup_error "ANDROID_HOME is not set"
    cargo build -p wisesip-jni --release
    tests scripts/with-testproxy.sh platforms/android/gradlew -p platforms/android --continue --console=plain \
      :wisesip:testDebugUnitTest :wisesip-telecom:testDebugUnitTest :wisesip-push:testDebugUnitTest
    ;;
  dotnet)
    if [[ "$(uname -s)" == Linux ]]; then
      need dotnet
      # The part of scripts/dotnet.sh that runs inside its container, on this machine itself.
      export WISESIP_IN_DOTNET_CONTAINER=1
    fi
    # A restore on Linux drops the Windows target of this file (as scripts/sdk-stages/dotnet.sh tells): it is put back.
    lock=platforms/dotnet/src/WiseSip.Windows/packages.lock.json
    saved="$(mktemp)"
    cp "$lock" "$saved"
    trap 'cp "$saved" "$lock"; rm -f "$saved"' EXIT
    tests scripts/dotnet.sh --with-testproxy test --logger "console;verbosity=detailed"
    ;;
  python)
    need uv
    scripts/abi-layout.sh
    scripts/build-python-sdk.sh
    # -s shows the runner's lines. The tests start the proxy themselves.
    tests uv run --locked --project platforms/python pytest -s -rs platforms/python/tests/conformance
    tests uv run --locked --project platforms/python pytest -s -rs platforms/python/tests --ignore platforms/python/tests/conformance
    ;;
esac
judge
