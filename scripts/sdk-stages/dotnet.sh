#!/usr/bin/env bash
# Stage dotnet: the C# SDK's tests on the test proxy, its conformance tests on the PBX, the NuGet package and a program
# that runs from that package only. Every dotnet command runs in the linux/arm64 container of scripts/dotnet.sh.
# shellcheck disable=SC2034,SC2329  # variables and stage_* are read by scripts/verify-sdks.sh
STAGE_ORDER_dotnet=80
STAGE_NEEDS_PBX_dotnet=1
STAGE_ACCOUNTS_dotnet="1051 1053 1131 1132 1133 1134"

# clean_run <log>: `dotnet test` said "Test Run Successful." and its summary has no failed or skipped line.
clean_run() {
  grep -q '^Test Run Successful\.' "$1" && ! grep -Eq '^ +(Failed|Skipped): ' "$1"
}

# The restore inside the container drops the Windows target of platforms/dotnet/src/WiseSip.Windows/packages.lock.json
# (it cannot be resolved on Linux) and writes the file back without it. The stage puts the committed file back, so a
# run leaves no tracked file changed.
stage_dotnet() {
  local lock=platforms/dotnet/src/WiseSip.Windows/packages.lock.json rc=0 saved
  if ! saved="$(mktemp)" || ! cp "$lock" "$saved"; then
    STAGE_REASON="cannot save $lock"
    return 1
  fi
  _stage_dotnet || rc=$?
  cp "$saved" "$lock" && rm -f "$saved"
  return "$rc"
}

_stage_dotnet() {
  local tests_log=.logs/verify-sdks-dotnet-tests.log pbx_log=.logs/verify-sdks-dotnet-pbx.log
  local smoke_log=.logs/verify-sdks-dotnet-smoke.log nupkg=platforms/dotnet/artifacts/WiseSip.0.0.0.nupkg
  local entries pbx_host

  # The container cannot reach the Mac as 127.0.0.1: the PBX is addressed by the Mac's LAN address.
  pbx_host="${WISESIP_PBX_HOST:-$(host_lan_ip)}"
  case "$pbx_host" in
    127.* | localhost | "")
      STAGE_REASON="a container cannot reach the PBX at '$pbx_host': set WISESIP_PBX_HOST to the Mac's LAN address"
      return 1
      ;;
  esac

  run_logged tests scripts/dotnet.sh --with-testproxy test --logger "console;verbosity=detailed" || return 1
  if ! grep -q 'CONFORMANCE TOTAL pass=15 skip=0 fail=0' "$tests_log" || ! clean_run "$tests_log"; then
    STAGE_REASON="the test proxy run did not total conformance pass=15 skip=0 fail=0 and no failed or skipped test (log: $tests_log)"
    return 1
  fi

  # The test assembly runs without parallelism; only the conformance tests are played on the PBX (users 1131 to 1134).
  run_logged pbx env WISESIP_TEST_SERVER="$pbx_host:5070" WISESIP_TEST_SERVER_KIND=pbx \
    WISESIP_TEST_USERS=1131:test1131,1132:test1132,1133:test1133,1134:test1134 \
    scripts/dotnet.sh test --filter 'FullyQualifiedName~Conformance' --logger "console;verbosity=detailed" || return 1
  if ! grep -q 'CONFORMANCE TOTAL pass=14 skip=1 fail=0' "$pbx_log" || ! clean_run "$pbx_log"; then
    STAGE_REASON="the PBX run did not total conformance pass=14 skip=1 fail=0 and no failed or skipped test (log: $pbx_log)"
    return 1
  fi

  # The package, made fresh: a nupkg left over from an earlier run is not the one that is checked.
  rm -f platforms/dotnet/artifacts/*.nupkg
  run_logged pack scripts/dotnet.sh pack src/WiseSip/WiseSip.csproj -c Release || return 1
  entries="$(unzip -Z1 "$nupkg" 2>/dev/null)" || { STAGE_REASON="no readable $nupkg after pack"; return 1; }
  local want
  for want in lib/net10.0/WiseSip.dll runtimes/linux-arm64/native/libwisesip_native.so; do
    if ! grep -qx "$want" <<<"$entries"; then
      STAGE_REASON="$nupkg holds no $want"
      return 1
    fi
  done

  # The smoke program restores WiseSip from artifacts/ only, into a folder of its own that is emptied first.
  rm -rf platforms/dotnet/tests/PackageSmoke/obj platforms/dotnet/tests/PackageSmoke/bin
  run_logged smoke scripts/dotnet.sh --with-testproxy run --project tests/PackageSmoke -c Release || return 1
  if ! grep -qx 'SMOKE OK' "$smoke_log"; then
    STAGE_REASON="the smoke program did not print SMOKE OK (log: $smoke_log)"
    return 1
  fi
}
