#!/usr/bin/env bash
# Gate of the Platform SDKs (specs/platform-sdks/plan.md, M3.3).
# Usage: scripts/verify-sdks.sh [stage...]
# Every scripts/sdk-stages/<name>.sh is sourced; it defines stage_<name> (dashes as underscores) and the
# variables STAGE_ORDER_<name> (orders the default run), STAGE_NEEDS_PBX_<name> (0 or 1) and
# STAGE_ACCOUNTS_<name> (the stage's PBX accounts, "1011 1013"; empty without PBX) and, optionally,
# STAGE_PBX_IN_NETWORK_<name>=1 (its PBX calls run from a container on the PBX's Docker network, so they do not
# need Docker Desktop's forwarding of the published ports, B28).
# With no argument all stages run, in the order of STAGE_ORDER. Prints "PASS <stage>" or "FAIL <stage>: <reason>".
# Logs: .logs/verify-sdks-<stage>-<step>.log.
# Exit 0: all stages pass. 1: a stage failed. 2: setup error (unknown stage, the PBX is needed and not up,
# a stage's account missing on the PBX or a stale contact for it, a call left on the PBX, a published PBX port without Docker Desktop's listener on the Mac).
# Environment: WISESIP_PBX_HOST (the PBX's address, default 127.0.0.1).
# shellcheck disable=SC2329  # run_logged is called by the stages, cleanup by the trap
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

PBX_CONTAINER=wisesip-asterisk
STAGE_REASON=""
CURRENT_STAGE=""

setup_error() {
  echo "SETUP ERROR: $*" >&2
  exit 2
}

# run_logged <step> <command...>: the output goes to .logs/verify-sdks-<stage>-<step>.log
# (a step name that starts with the stage's name keeps that name once).
run_logged() {
  local step="$1" rc=0 log
  shift
  case "$step" in
    "$CURRENT_STAGE"-*) log=".logs/verify-sdks-$step.log" ;;
    *) log=".logs/verify-sdks-$CURRENT_STAGE-$step.log" ;;
  esac
  "$@" >"$log" 2>&1 || rc=$?
  if [[ $rc -ne 0 ]]; then
    STAGE_REASON="'$*' exited $rc (log: $log)"
    return 1
  fi
}

mkdir -p .logs
# shellcheck disable=SC1091  # sourced by path at run time
source scripts/lib/pbx-ports.sh
# shellcheck disable=SC1091
source scripts/lib/pbx-channels.sh
names=()
for file in scripts/sdk-stages/*.sh; do
  # shellcheck disable=SC1090
  source "$file"
  names+=("$(basename "$file" .sh)")
done

var() { local v="$1_${2//-/_}"; echo "${!v:-}"; }

all_stages=()
while IFS= read -r line; do all_stages+=("$line"); done < <(
  for n in "${names[@]}"; do echo "$(var STAGE_ORDER "$n") $n"; done | sort -n | awk '{print $2}')

stages=("$@")
[[ ${#stages[@]} -gt 0 ]] || stages=("${all_stages[@]}")
for stage in "${stages[@]}"; do
  [[ " ${all_stages[*]} " == *" $stage "* ]] || setup_error "unknown stage: $stage (stages: ${all_stages[*]})"
done

# The host's address as scripts/run-pbx.sh takes it (EXTERNAL_IP wins when set).
host_lan_ip() {
  local ip
  if [[ -n "${EXTERNAL_IP:-}" ]]; then echo "$EXTERNAL_IP"; return; fi
  ip="$(ipconfig getifaddr en0 2>/dev/null || ipconfig getifaddr en1 2>/dev/null \
    || ipconfig getifaddr en15 2>/dev/null || hostname -I 2>/dev/null | awk '{print $1}' || true)"
  echo "${ip:-127.0.0.1}"
}

# check_host_ports: on macOS, every UDP port the PBX publishes has Docker Desktop's listener on the Mac (B28:
# Docker Desktop can fail to open some and still list them, and a call given such a port loses that stream).
check_host_ports() {
  local published missing
  [[ "$(uname -s)" == Darwin ]] || return 0
  published="$(docker port "$PBX_CONTAINER" | published_udp_ports)"
  [[ -n "$published" ]] || setup_error "$PBX_CONTAINER publishes no UDP port (start it: scripts/run-pbx.sh)"
  local listing
  listing="$(lsof -nP -iUDP 2>/dev/null)" || setup_error "cannot list the Mac's UDP sockets (lsof -nP -iUDP failed)"
  missing="$(missing_ports "$published" <<<"$listing")" || setup_error "cannot compare the PBX's published ports with the Mac's sockets"
  [[ -z "$missing" ]] \
    || setup_error "Docker Desktop has no listener on the Mac for the PBX's published UDP ports $missing, so media sent there is lost (B28); recreate the PBX: docker compose down && scripts/run-pbx.sh"
}

# check_pbx <stage>: the container runs with the host's address as its EXTERNAL_IP, has the stage's accounts, no
# phone of those accounts left a contact behind, and, unless the stage reaches the PBX from inside its Docker network
# (STAGE_PBX_IN_NETWORK_<stage>=1), every published port is forwarded from the Mac.
check_pbx() {
  local stage="$1" running accounts acct endpoint stale container_ip host_ip
  running="$(docker inspect -f '{{.State.Running}}' "$PBX_CONTAINER" 2>/dev/null || true)"
  [[ "$running" == true ]] || setup_error "stage $stage needs the PBX, and $PBX_CONTAINER is not running (start it: scripts/run-pbx.sh)"
  container_ip="$(docker inspect --format '{{range .Config.Env}}{{println .}}{{end}}' "$PBX_CONTAINER" \
    | sed -n 's/^EXTERNAL_IP=//p')"
  host_ip="$(host_lan_ip)"
  [[ "$container_ip" == "$host_ip" ]] \
    || setup_error "$PBX_CONTAINER has EXTERNAL_IP=${container_ip:-unset} but the host LAN address is $host_ip (restart: scripts/run-pbx.sh)"
  accounts="$(var STAGE_ACCOUNTS "$stage")"
  for acct in $accounts; do
    # Read whole before grep -q: under pipefail, grep leaving early can fail docker exec with SIGPIPE.
    endpoint="$(docker exec "$PBX_CONTAINER" asterisk -rx "pjsip show endpoint $acct" 2>&1 || true)"
    grep -qE "Endpoint: +$acct( |/)" <<<"$endpoint" \
      || setup_error "the PBX has no account $acct (its container is older than docker/asterisk/config/pjsip.conf; recreate it: docker compose down && scripts/run-pbx.sh)"
    stale="$(docker exec "$PBX_CONTAINER" asterisk -rx 'pjsip show contacts' 2>&1 | grep -cE "Contact: +$acct/" || true)"
    [[ "$stale" == 0 ]] \
      || setup_error "the PBX still has $stale contacts for $acct from an earlier run (stop those phones, or clear them: docker exec $PBX_CONTAINER asterisk -rx 'database deltree registrar/contact')"
  done
  pbx_require_no_channels "$PBX_CONTAINER" 2>.logs/verify-sdks-pbx-channels.err \
    || setup_error "$(cat .logs/verify-sdks-pbx-channels.err)"
  [[ "$(var STAGE_PBX_IN_NETWORK "$stage")" == 1 ]] || check_host_ports
}

for stage in "${stages[@]}"; do
  [[ "$(var STAGE_NEEDS_PBX "$stage")" == 1 ]] && check_pbx "$stage"
done

failed=0
for stage in "${stages[@]}"; do
  STAGE_REASON=""
  CURRENT_STAGE="$stage"
  if "stage_${stage//-/_}"; then
    echo "PASS $stage"
  else
    echo "FAIL $stage: $STAGE_REASON"
    failed=1
  fi
done
exit "$failed"
