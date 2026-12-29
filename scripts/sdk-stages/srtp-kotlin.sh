#!/usr/bin/env bash
# Stage srtp-kotlin: the Kotlin sample on an Android emulator makes an SDES and a DTLS call (scripts/lib/sdk-srtp.sh).
# shellcheck disable=SC2034,SC2329  # variables and functions are read by scripts/verify-sdks.sh and scripts/lib/sdk-srtp.sh
STAGE_ORDER_srtp_kotlin=82
STAGE_NEEDS_PBX_srtp_kotlin=1
# shellcheck disable=SC1091  # sourced by path at run time
source "$(dirname "${BASH_SOURCE[0]}")/../lib/sdk-srtp.sh"
STAGE_ACCOUNTS_srtp_kotlin="$SRTP_ACCOUNTS"

srtp_kotlin_build() {
  run_logged core scripts/build-android-core.sh || return 1
  srtp_emulator
}

srtp_kotlin_launch() {
  srtp_kotlin_run "$@" "port=$SRTP_TLS_PORT" transport=tls "ca_pem=$(base64 <"$SRTP_DIR/ca.pem" | tr -d '\n')" \
    media_encryption=required "key_exchange=$1"
}

# srtp_kotlin_run <name of the call> <me> <far> <log> <option of the app>...
# The sample has no script: this waits until both ends had time, then its Back key stops the phone, which hangs up.
srtp_kotlin_run() {
  local keys="$1" me="$2" far="$3" log="$4" adb="$ANDROID_HOME/platform-tools/adb"
  shift 4
  run_logged "$keys-run" scripts/run-android-quickstart.sh "user=$me" "password=test$me" server=10.0.2.2 "$@" synthetic=true \
    "auto_call=$far" no_telecom=true || return 1
  "$adb" logcat -s WiseSipQuickstart:V >"$log" 2>&1 &
  SRTP_APP_PID=$!
  srtp_wait "$log" 'QUICKSTART_CALL ' 40 \
    || { STAGE_REASON="$keys: the app's call did not become active (log: $log)"; android_qs_quit; return 1; }
  sleep 8
  android_qs_quit
}

stage_srtp_kotlin() { srtp_stage srtp_kotlin_build srtp_kotlin_launch; }
