#!/usr/bin/env bash
# Stage srtp-dotnet: platforms/dotnet/tests/EncryptedCall makes an SDES call over TLS (scripts/lib/sdk-srtp.sh), from a
# container on the PBX's network. It checks the tone it hears; the far end's recording is checked here. No DTLS call: the
# .NET package is built without DTLS.
# shellcheck disable=SC2034,SC2329  # variables and functions are read by scripts/verify-sdks.sh and scripts/lib/sdk-srtp.sh
STAGE_ORDER_srtp_dotnet=85
STAGE_NEEDS_PBX_srtp_dotnet=1
STAGE_PBX_IN_NETWORK_srtp_dotnet=1
# shellcheck disable=SC1091  # sourced by path at run time
source "$(dirname "${BASH_SOURCE[0]}")/../lib/sdk-srtp.sh"
STAGE_ACCOUNTS_srtp_dotnet="1231 1232"

srtp_dotnet_build() {
  run_logged build scripts/dotnet.sh build tests/EncryptedCall -c Release
}

srtp_dotnet_launch() {
  local keys="$1" me="$2" far="$3" log="$4" network
  network="$(docker inspect -f '{{range $name, $net := .NetworkSettings.Networks}}{{$name}}{{"\n"}}{{end}}' "$PBX_CONTAINER" | head -n 1)"
  # The CA is read inside the container, where the checkout is /work.
  WISESIP_DOTNET_NETWORK="$network" scripts/dotnet.sh run --no-build --project tests/EncryptedCall -c Release -- \
    "$me" "test$me" "$PBX_CONTAINER" "$SRTP_TLS_PORT" "/work/$SRTP_CA" "$far" "$keys" >"$log" 2>&1 &
  SRTP_APP_PID=$!
}

stage_srtp_dotnet() {
  local SRTP_CALLS=sdes wav=.logs/verify-sdks-srtp-dotnet-far.wav log=.logs/verify-sdks-srtp-dotnet-sdes-app.log
  local SRTP_FAR_SINK="file:$wav" share
  rm -f "$wav"
  srtp_stage srtp_dotnet_build srtp_dotnet_launch || return 1
  if ! grep -q '^UNTRUSTED refused' "$log" || ! grep -q '^PLAIN refused' "$log" || grep -q '^FAILED' "$log" \
    || ! grep -q '^HEARD ' "$log"; then
    STAGE_REASON="the app did not refuse the untrusted server, was given a plain call or did not hear the far end (log: $log)"
    return 1
  fi
  share="$(python3 -I scripts/lib/tone-share.py "$wav" 440)" || { STAGE_REASON="cannot read the far end's recording $wav"; return 1; }
  echo "NOTE srtp-dotnet: $(grep '^HEARD ' "$log"); 440 Hz in $share% of what the far end heard"
  (( share >= 80 )) || { STAGE_REASON="the far end did not hear the app's 440 Hz tone: $share% (recording: $wav)"; return 1; }
}
