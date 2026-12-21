#!/usr/bin/env bash
# Stage abi: the C ABI crate's tests, the header compiled as C and C++, and the three library files.
# shellcheck disable=SC2034,SC2329  # variables and stage_* are read by scripts/verify-sdks.sh
STAGE_ORDER_abi=20
STAGE_NEEDS_PBX_abi=0
STAGE_ACCOUNTS_abi=""

stage_abi() {
  local dyn=so f
  [[ "$(uname -s)" == "Darwin" ]] && dyn=dylib
  run_logged abi-test cargo test -p wisesip-abi --release || return 1
  run_logged abi-layout scripts/abi-layout.sh || return 1
  run_logged abi-build cargo build -p wisesip-abi --release || return 1
  for f in libwisesip.a "libwisesip.$dyn" libwisesip.rlib; do
    [[ -f "target/release/$f" ]] || { STAGE_REASON="no target/release/$f"; return 1; }
  done
}
