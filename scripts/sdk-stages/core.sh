#!/usr/bin/env bash
# Stage core: the whole Rust workspace is sound and the C ABI ships no new third-party crate.
# shellcheck disable=SC2034,SC2329  # variables and stage_* are read by scripts/verify-sdks.sh
STAGE_ORDER_core=10
STAGE_NEEDS_PBX_core=0
STAGE_ACCOUNTS_core=""

stage_core() {
  run_logged core-test env -u WISESIP_H264_SETS cargo test --workspace --no-fail-fast --release || return 1
  run_logged core-clippy cargo clippy --workspace --all-targets -- -D warnings || return 1
  run_logged core-fmt cargo fmt --check || return 1
  run_logged core-deny cargo deny check || return 1
  # What ships with the C ABI: workspace crates and the crates the Core already had, nothing else.
  local shipped allowed extra
  shipped="$(set -o pipefail; cargo tree -p wisesip-abi -e normal --prefix none --format '{p}' | awk '{print $1}' | sort -u)" \
    && allowed="$(set -o pipefail; cargo tree -p wisesip-cli -e normal --prefix none --format '{p}' | awk '{print $1}' | sort -u)" \
    && [[ -n "$shipped" && -n "$allowed" ]] || { STAGE_REASON="cargo tree failed"; return 1; }
  extra="$(comm -23 <(echo "$shipped") <(echo "$allowed") | grep -v '^wisesip-' || true)"
  if [[ -n "$extra" ]]; then
    STAGE_REASON="the C ABI ships crates the CLI does not: $(echo "$extra" | tr '\n' ' ')"
    return 1
  fi
}
