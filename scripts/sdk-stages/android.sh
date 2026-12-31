#!/usr/bin/env bash
# Stage android: the Kotlin SDK's media on an emulator: the Android libraries of the Core, an emulator (scripts/android-emulator.sh;
# the stage then uses only an emulator of API 33 or later, never a phone: see android_pick_emulator),
# then the instrumented tests (connectedDebugAndroidTest) against the PBX, which the emulator reaches as 10.0.2.2:5070. The
# tests: two Synthetic phones exchange 30 frames and 100 audio pieces, an Automatic phone calls the echo 9001 with its camera and
# microphone (skipped when the emulator has no camera), a Custom picture arrives with its bright half on the left; then the
# Telecom tests (:wisesip-telecom, 3 tests, none skipped: the smoke test and the two of the incoming-call UI), then the UI tests,
# then the quickstart app (:sample) twice: 1045 calls the echo 9001 (no Telecom), and 1047 answers by itself a call of 1045 from the
# host (the Core's command line, with video and a tone): each must log decoded >= 30 and audio_frames >= 100 within 60 s.
# The screenshots go to .logs/android-quickstart.png and .logs/android-quickstart-incoming.png.
# Last, the push wake-up (M9.7, :wisesip-push): the Push Gateway of docker/gateway is built and started the way
# scripts/verify-gateway-image.sh does (compose project on the PBX's Docker network, a webhook of this script where the push
# sender would be, the gateway's HTTP port published for the emulator), and one instrumented test signs in as 1045 through it,
# lets its phone go away like an app in the background, and, when the host calls 1045 from 1047, takes the webhook's push as
# the Firebase service would: the incoming-call notification must be up within 15 s, and answering it gives 30 pictures.
# The gateway publishes UDP 5090: only one run may have it (the caller of this script keeps other gateways off).
# shellcheck disable=SC2034,SC2329  # variables and stage_* are read by scripts/verify-sdks.sh
STAGE_ORDER_android=71
STAGE_NEEDS_PBX_android=1
STAGE_ACCOUNTS_android="1045 1047"

ANDROID_TESTS=3
ANDROID_UI_TESTS=3
ANDROID_TELECOM_TESTS=3
# The stage allows no skipped Telecom or UI test, and LockScreenTest's channel test needs API 33 (notifications as a runtime
# permission), RenderTest's pictures API 30, LockScreenTest's picture API 31 (executeShellCommandRw): below 33 it cannot pass.
ANDROID_MIN_API=33
ANDROID_QS_MIN_DECODED=30
ANDROID_QS_MIN_AUDIO=100
ANDROID_QS_REGISTER_SECONDS=60
ANDROID_QS_PACKAGE=org.wisesip.sample
ANDROID_PUSH_TESTS=1
ANDROID_PUSH_GATEWAY_PORT=28181
ANDROID_PUSH_HOOK_PORT=28199
ANDROID_PUSH_WORK=""
ANDROID_PUSH_DEPLOY=""
ANDROID_PUSH_PIDS=()
ANDROID_PUSH_STARTED=0
ANDROID_UI_PICTURES=(android-callscreen-calling android-callscreen-active-video android-callscreen-hold
  android-callscreen-ended-declined android-incoming-video android-incoming-audio android-lockscreen-incoming)

# android_count <results dir>: prints "tests failed skipped" summed over every <testsuite> of the TEST-*.xml files of the directory
# (a file holds one suite per test class).
android_count() {
  local xml tests=0 failed=0 skipped=0 n
  while IFS= read -r xml; do
    n="$(android_sum "$xml" tests)"; tests=$((tests + n))
    n="$(android_sum "$xml" failures)"; failed=$((failed + n))
    n="$(android_sum "$xml" errors)"; failed=$((failed + n))
    n="$(android_sum "$xml" skipped)"; skipped=$((skipped + n))
  done < <(find "$1" -name 'TEST-*.xml' 2>/dev/null)
  echo "$tests $failed $skipped"
}

# android_sum <xml> <attribute>: the attribute summed over the <testsuite> elements of the file.
android_sum() {
  grep -o '<testsuite [^>]*' "$1" | sed -n "s/.* $2=\"\([0-9]*\)\".*/\1/p" | awk '{ s += $1 } END { print s + 0 }'
}

# android_qs_count <field>: the field of the latest QUICKSTART_CALL line of .logs/android-quickstart.log, 0 if there is none.
android_qs_count() {
  local value
  value="$(grep -E 'QUICKSTART_CALL ' .logs/android-quickstart.log 2>/dev/null | tail -n 1 | sed -n "s/.* $1=\([0-9][0-9]*\).*/\1/p")"
  echo "${value:-0}"
}

# android_qs_wait: within 60 s the log of the app (pulled from logcat into .logs/android-quickstart.log) reaches both thresholds.
android_qs_wait() {
  local adb="$ANDROID_HOME/platform-tools/adb" _
  for _ in $(seq 1 30); do
    "$adb" logcat -d -s WiseSipQuickstart:I >.logs/android-quickstart.log 2>&1 || true
    if [[ $(android_qs_count decoded) -ge $ANDROID_QS_MIN_DECODED && $(android_qs_count audio_frames) -ge $ANDROID_QS_MIN_AUDIO ]]; then
      return 0
    fi
    sleep 2
  done
  return 1
}

# android_qs_registered <extension>: within ANDROID_QS_REGISTER_SECONDS the PBX has a contact of the extension (the app logs no
# line for its registration). The caller clears older contacts before it starts the app.
android_qs_registered() {
  local deadline=$((SECONDS + ANDROID_QS_REGISTER_SECONDS)) contacts
  while (( SECONDS < deadline )); do
    contacts="$(docker exec "${PBX_CONTAINER:-wisesip-asterisk}" asterisk -rx 'database show registrar/contact' 2>/dev/null || true)"
    [[ "$contacts" == *"/registrar/contact/$1;@"* ]] && return 0
    sleep 1
  done
  return 1
}

# android_qs_quit: the app is closed by the Back key, which stops its phone (it unregisters); the log says QUICKSTART_STOPPED.
android_qs_quit() {
  local adb="$ANDROID_HOME/platform-tools/adb" _
  "$adb" shell input keyevent KEYCODE_BACK >/dev/null 2>&1 || true
  for _ in $(seq 1 20); do
    "$adb" logcat -d -s WiseSipQuickstart:I 2>/dev/null | grep -q QUICKSTART_STOPPED && return 0
    sleep 1
  done
  "$adb" shell am force-stop "$ANDROID_QS_PACKAGE" >/dev/null 2>&1 || true
}

# android_quickstart: the two runs of the quickstart app described at the top of this file.
android_quickstart() {
  local adb="$ANDROID_HOME/platform-tools/adb" caller_pid=0
  run_logged android-quickstart-first scripts/run-android-quickstart.sh user=1045 password=test1045 server=10.0.2.2 port=5070 \
    synthetic=true no_telecom=true auto_call=9001 || return 1
  if ! android_qs_wait; then
    STAGE_REASON="within 60 s: decoded=$(android_qs_count decoded) audio_frames=$(android_qs_count audio_frames); need $ANDROID_QS_MIN_DECODED and $ANDROID_QS_MIN_AUDIO (log: .logs/android-quickstart.log)"
    android_qs_quit
    return 1
  fi
  "$adb" exec-out screencap -p >.logs/android-quickstart.png
  cp .logs/android-quickstart.log .logs/android-quickstart-first.log
  android_qs_quit
  [[ -s .logs/android-quickstart.png ]] || { STAGE_REASON="the screenshot .logs/android-quickstart.png is empty"; return 1; }

  # An incoming call: 1047 answers by itself; 1045 calls it from the host with the Core's command line.
  run_logged android-quickstart-core cargo build -p wisesip-cli --release || return 1
  android_push_clear_contacts
  run_logged android-quickstart-second scripts/run-android-quickstart.sh user=1047 password=test1047 server=10.0.2.2 port=5070 \
    synthetic=true auto_answer=true || return 1
  if ! android_qs_registered 1047; then
    STAGE_REASON="the app did not register as 1047 at the PBX within $ANDROID_QS_REGISTER_SECONDS s (log: .logs/android-quickstart.log)"
    "$adb" logcat -d -s WiseSipQuickstart:I >.logs/android-quickstart.log 2>&1 || true
    android_qs_quit
    return 1
  fi
  target/release/wisesip call 1047 --duration 30 --user 1045 --password test1045 --domain "${WISESIP_PBX_HOST:-127.0.0.1}" --port 5070 \
    --video-source camera --audio-source tone:440 >.logs/android-quickstart-caller.log 2>&1 &
  caller_pid=$!
  if android_qs_wait && grep -q 'QUICKSTART_STATE incoming' .logs/android-quickstart.log; then
    "$adb" exec-out screencap -p >.logs/android-quickstart-incoming.png
    wait "$caller_pid" || true
    android_qs_quit
    [[ -s .logs/android-quickstart-incoming.png ]] || { STAGE_REASON="the screenshot .logs/android-quickstart-incoming.png is empty"; return 1; }
    return 0
  fi
  STAGE_REASON="the answered call: incoming=$(grep -c 'QUICKSTART_STATE incoming' .logs/android-quickstart.log) decoded=$(android_qs_count decoded) audio_frames=$(android_qs_count audio_frames) (logs: .logs/android-quickstart.log .logs/android-quickstart-caller.log)"
  kill "$caller_pid" >/dev/null 2>&1 || true
  android_qs_quit
  return 1
}

# android_push_compose <docker compose arguments>: runs in the deploy directory of the push stage's compose project.
android_push_compose() {
  (cd "$ANDROID_PUSH_DEPLOY" && docker compose "$@")
}

# android_push_clear_contacts: removes the contacts of 1045 and 1047 at the PBX (what a gateway or a phone stopped without a DELETE leaves).
android_push_clear_contacts() {
  local pbx="${PBX_CONTAINER:-wisesip-asterisk}" key
  for key in $(docker exec "$pbx" asterisk -rx 'database show registrar/contact' | grep -oE '/registrar/contact/(1045|1047);@[0-9a-f]+'); do
    docker exec "$pbx" asterisk -rx "database del registrar/contact ${key#/registrar/contact/}" >/dev/null
  done
}

# android_push_cleanup: everything android_push_wake started (processes, the compose project, the image, the files).
android_push_cleanup() {
  local pid
  for pid in ${ANDROID_PUSH_PIDS[@]+"${ANDROID_PUSH_PIDS[@]}"}; do
    pkill -P "$pid" >/dev/null 2>&1 || true
    kill "$pid" >/dev/null 2>&1 || true
    wait "$pid" >/dev/null 2>&1 || true
  done
  ANDROID_PUSH_PIDS=()
  if [[ -n "$ANDROID_PUSH_DEPLOY" && -d "$ANDROID_PUSH_DEPLOY" ]]; then
    android_push_compose down -v --remove-orphans --timeout 5 >/dev/null 2>&1 || true
  fi
  if (( ANDROID_PUSH_STARTED )); then
    docker rmi -f "$WISESIP_GATEWAY_IMAGE" >/dev/null 2>&1 || true
    android_push_clear_contacts >/dev/null 2>&1 || true
    ANDROID_PUSH_STARTED=0
  fi
  if [[ -n "$ANDROID_PUSH_WORK" && -d "$ANDROID_PUSH_WORK" ]]; then rm -rf "$ANDROID_PUSH_WORK"; fi
  ANDROID_PUSH_WORK=""
  ANDROID_PUSH_DEPLOY=""
}

# android_push_up: builds the image from the files of this checkout and starts the gateway, the push sender and the webhook.
android_push_up() {
  local host_ip pbx="${PBX_CONTAINER:-wisesip-asterisk}" network=wisesip_default src
  host_ip="$(host_lan_ip)"
  docker info >/dev/null 2>&1 || { STAGE_REASON="the Docker daemon does not answer"; return 1; }
  docker network inspect "$network" >/dev/null 2>&1 || { STAGE_REASON="the Docker network $network does not exist"; return 1; }
  if lsof -nP -iUDP:5090 2>/dev/null | grep -q .; then
    STAGE_REASON="UDP port 5090 is in use (another Push Gateway runs)"
    return 1
  fi
  ANDROID_PUSH_WORK="$(mktemp -d)"
  ANDROID_PUSH_DEPLOY="$ANDROID_PUSH_WORK/deploy"
  src="$ANDROID_PUSH_WORK/src"
  mkdir -p "$src" "$ANDROID_PUSH_DEPLOY"
  export COMPOSE_PROJECT_NAME="wisesipandroidpush$$"
  export WISESIP_GATEWAY_IMAGE="wisesip-gateway-android:$$"
  export WISESIP_SRC="$src"
  ANDROID_PUSH_STARTED=1
  # The files of this checkout (tracked and not ignored), so that the build holds neither target/ nor .cache/.
  git ls-files -z --cached --others --exclude-standard | tar -c --null -T - -f - | tar -x -C "$src"
  cp docker/gateway/{compose.yml,Caddyfile,gateway.example.toml,push-sender.example.toml} "$ANDROID_PUSH_DEPLOY/"
  cp "$ANDROID_PUSH_DEPLOY/gateway.example.toml" "$ANDROID_PUSH_DEPLOY/gateway.toml"
  cp "$ANDROID_PUSH_DEPLOY/push-sender.example.toml" "$ANDROID_PUSH_DEPLOY/push-sender.toml"
  sed -i.bak \
    -e "s|^public_host = .*|public_host = \"$host_ip\"|" \
    -e "s|^pbx = .*|pbx = \"$pbx:5070\"|" \
    -e "s|^push_url = .*|push_url = \"http://host.docker.internal:$ANDROID_PUSH_HOOK_PORT/push\"|" "$ANDROID_PUSH_DEPLOY/gateway.toml"
  rm -f "$ANDROID_PUSH_DEPLOY/gateway.toml.bak"
  # The services sit on the PBX's own Docker network and nowhere else (Docker Desktop loses the replies of a published UDP port
  # for a container on several networks, B53); the gateway's HTTP port is published for the emulator (10.0.2.2), and Caddy is not
  # started: the emulator may use plain HTTP to 10.0.2.2 in a debuggable build.
  cat >"$ANDROID_PUSH_DEPLOY/compose.override.yml" <<EOF
services:
  gateway:
    ports:
      - "$ANDROID_PUSH_GATEWAY_PORT:8080"
    networks: !override
      pbx: {}
    extra_hosts:
      - "host.docker.internal:host-gateway"
  push-sender:
    networks: !override
      pbx: {}
networks:
  pbx:
    name: $network
    external: true
EOF
  # The webhook where the push sender would be: it records each push, and lists them at GET /pushes (the test reads that).
  cat >"$ANDROID_PUSH_WORK/webhook.py" <<'EOF'
import http.server, sys

OUT = sys.argv[2]

class Hook(http.server.BaseHTTPRequestHandler):
    def reply(self, body):
        data = body.encode()
        self.send_response(200)
        self.send_header("Content-Type", "text/plain")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_POST(self):
        body = self.rfile.read(int(self.headers.get("Content-Length", "0")))
        with open(OUT, "ab") as f:
            f.write(body + b"\n")
        self.reply("{}")

    def do_GET(self):
        if self.path == "/pushes":
            with open(OUT, "rb") as f:
                self.reply(f.read().decode())
        else:
            self.reply("{}")

    def log_message(self, *args):
        pass

http.server.ThreadingHTTPServer(("0.0.0.0", int(sys.argv[1])), Hook).serve_forever()
EOF
  : >"$ANDROID_PUSH_WORK/pushes.jsonl"
  python3 -I "$ANDROID_PUSH_WORK/webhook.py" "$ANDROID_PUSH_HOOK_PORT" "$ANDROID_PUSH_WORK/pushes.jsonl" &
  ANDROID_PUSH_PIDS+=($!)
  run_logged android-push-build android_push_compose build || return 1
  run_logged android-push-up android_push_compose up -d --wait --wait-timeout 120 gateway push-sender || return 1
  curl -fsS --max-time 10 "http://127.0.0.1:$ANDROID_PUSH_GATEWAY_PORT/status" >.logs/android-push-healthz.json 2>&1 \
    || { STAGE_REASON="the gateway's /status does not answer on port $ANDROID_PUSH_GATEWAY_PORT (.logs/android-push-healthz.json)"; return 1; }
  grep -q '"pbx": *"ok"' .logs/android-push-healthz.json \
    || { STAGE_REASON="the gateway cannot reach the PBX: $(cat .logs/android-push-healthz.json)"; return 1; }
  echo "$ANDROID_PUSH_WORK/pushes.jsonl"
}

# android_push_wake: the push wake-up described at the top of this file.
android_push_wake() {
  local adb="$ANDROID_HOME/platform-tools/adb" gradle=platforms/android/gradlew prefix=-Pandroid.testInstrumentationRunnerArguments
  local results=platforms/android/wisesip-push/build/outputs/androidTest-results/connected tests failed skipped watcher rc=0
  [[ -x target/release/wisesip ]] || run_logged android-push-core cargo build -p wisesip-cli --release || return 1
  android_push_up >.logs/android-push-up.out 2>&1 || { cat .logs/android-push-up.out >&2; return 1; }
  rm -rf "$results"
  "$adb" logcat -c
  # The test logs PUSH_TEST_READY once its phone is gone; then the host (1047) calls 1045, which the gateway answers with the push.
  (
    for _ in $(seq 1 300); do
      [[ "$("$adb" logcat -d -s WiseSipPushTest:I 2>/dev/null)" == *PUSH_TEST_READY* ]] && break
      sleep 1
    done
    target/release/wisesip call 1045 --user 1047 --password test1047 --domain "${WISESIP_PBX_HOST:-127.0.0.1}" --port 5070 \
      --duration 40 --video-source camera --audio-source tone:440 >.logs/android-push-caller.log 2>&1
  ) &
  watcher=$!
  ANDROID_PUSH_PIDS+=("$watcher")
  run_logged android-push-tests "$gradle" -p platforms/android :wisesip-push:connectedDebugAndroidTest \
    "$prefix.WISESIP_GATEWAY_URL=http://10.0.2.2:$ANDROID_PUSH_GATEWAY_PORT" \
    "$prefix.WISESIP_PUSH_HOOK=http://10.0.2.2:$ANDROID_PUSH_HOOK_PORT/pushes" \
    "$prefix.WISESIP_TEST_SERVER=10.0.2.2:5070" "$prefix.WISESIP_TEST_USERS=1045:test1045" || rc=1
  "$adb" logcat -d -s WiseSipPushTest:I >.logs/android-push-test.log 2>&1 || true
  android_push_compose logs --no-color gateway >.logs/android-push-gateway.log 2>&1 || true
  pkill -P "$watcher" >/dev/null 2>&1 || true
  kill "$watcher" >/dev/null 2>&1 || true
  wait "$watcher" >/dev/null 2>&1 || true
  grep -E 'PUSH_TEST_(RINGING|CALL)' .logs/android-push-test.log || true
  if (( rc != 0 )); then return 1; fi
  read -r tests failed skipped < <(android_count "$results")
  echo "NOTE android: push tests=$tests failed=$failed skipped=$skipped"
  if [[ $tests -ne $ANDROID_PUSH_TESTS || $failed -ne 0 || $skipped -ne 0 ]]; then
    STAGE_REASON="the push tests ran $tests (want $ANDROID_PUSH_TESTS) with $failed failed and $skipped skipped (results: $results; logs: .logs/android-push-test.log .logs/android-push-gateway.log)"
    return 1
  fi
  android_push_cleanup
}

# android_pick_emulator: exports ANDROID_SERIAL as the emulator the stage uses, so every adb call and every gradle
# connected*AndroidTest goes to it alone: WISESIP_ANDROID_SERIAL or ANDROID_SERIAL when it names one, else the first attached
# device that is "emulator-*", says ro.kernel.qemu=1 (a phone is never used), is booted, and runs API $ANDROID_MIN_API or later.
android_pick_emulator() {
  local adb="$ANDROID_HOME/platform-tools/adb" serial api seen=""
  for serial in ${WISESIP_ANDROID_SERIAL:-${ANDROID_SERIAL:-$("$adb" devices | awk 'NR > 1 && $2 == "device" {print $1}')}}; do
    [[ "$serial" == emulator-* ]] || continue
    [[ "$("$adb" -s "$serial" shell getprop ro.kernel.qemu 2>/dev/null | tr -d '\r')" == 1 ]] || continue
    [[ "$("$adb" -s "$serial" shell getprop sys.boot_completed 2>/dev/null | tr -d '\r')" == 1 ]] || continue
    api="$("$adb" -s "$serial" shell getprop ro.build.version.sdk 2>/dev/null | tr -d '\r')"
    if [[ "$api" =~ ^[0-9]+$ && "$api" -ge $ANDROID_MIN_API ]]; then
      export ANDROID_SERIAL="$serial"
      echo "NOTE android: the emulator $serial (API $api)"
      return 0
    fi
    seen+=" $serial (API ${api:-?})"
  done
  STAGE_REASON="no booted emulator of API $ANDROID_MIN_API or later (the Telecom and UI tests skip below it; a phone is never used); found:${seen:- none}. Start one (WISESIP_AVD=<avd> scripts/android-emulator.sh, e.g. SipSdk_API34) or name it with WISESIP_ANDROID_SERIAL"
  return 1
}

# android_emulator_stop: stops the emulator only when this run of the stage started it (scripts/android-emulator.sh --stop).
android_emulator_stop() {
  scripts/android-emulator.sh --stop >>.logs/verify-sdks-android-android-emulator-stop.log 2>&1 || true
}

# stage_android: the body below, then the emulator is stopped when the stage started it, on success, on failure and when the
# run is interrupted (the trap).
stage_android() {
  local rc=0
  trap 'android_push_cleanup; android_emulator_stop' EXIT
  trap 'exit 130' INT
  trap 'exit 143' TERM
  android_stage_body || rc=$?
  android_push_cleanup
  android_emulator_stop
  trap - EXIT INT TERM
  return "$rc"
}

android_stage_body() {
  local gradle=platforms/android/gradlew results=platforms/android/wisesip/build/outputs/androidTest-results/connected
  local ui_results=platforms/android/wisesip-ui/build/outputs/androidTest-results/connected
  local adb="$ANDROID_HOME/platform-tools/adb" device_dir=/data/local/tmp/wisesip-ui picture
  local telecom_results=platforms/android/wisesip-telecom/build/outputs/androidTest-results/connected
  local prefix=-Pandroid.testInstrumentationRunnerArguments
  run_logged android-core scripts/build-android-core.sh || return 1
  run_logged android-emulator scripts/android-emulator.sh || return 1
  android_pick_emulator || return 1
  rm -rf "$results"
  # SystemTrustInstrumentedTest needs the internet and a registrar of its own: scripts/verify-mobile-tls.sh runs it.
  run_logged android-tests "$gradle" -p platforms/android :wisesip:connectedDebugAndroidTest \
    "$prefix.class=org.wisesip.MediaInstrumentedTest" \
    "$prefix.WISESIP_TEST_SERVER=10.0.2.2:5070" "$prefix.WISESIP_TEST_SERVER_KIND=pbx" \
    "$prefix.WISESIP_TEST_USERS=1045:test1045,1047:test1047" || return 1
  local tests failed skipped
  read -r tests failed skipped < <(android_count "$results")
  echo "NOTE android: instrumented tests=$tests failed=$failed skipped=$skipped"
  if [[ $tests -ne $ANDROID_TESTS || $failed -ne 0 ]]; then
    STAGE_REASON="the instrumented tests ran $tests (want $ANDROID_TESTS) with $failed failed (results: $results)"
    return 1
  fi
  # Telecom: a Synthetic phone calls the echo through the controller on the real core-telecom (1045 on the PBX); the
  # incoming-call UI on a locked screen (1047 rings, 1045 calls), whose picture goes to the device directory pulled below.
  rm -rf "$telecom_results" .logs/ui/android-*.png
  mkdir -p .logs/ui
  "$adb" shell rm -rf "$device_dir" >/dev/null 2>&1 || true
  run_logged android-telecom-tests "$gradle" -p platforms/android :wisesip-telecom:connectedDebugAndroidTest \
    "$prefix.WISESIP_TEST_SERVER=10.0.2.2:5070" "$prefix.WISESIP_TEST_SERVER_KIND=pbx" \
    "$prefix.WISESIP_TEST_USERS=1045:test1045,1047:test1047" || return 1
  read -r tests failed skipped < <(android_count "$telecom_results")
  echo "NOTE android: telecom tests=$tests failed=$failed skipped=$skipped"
  if [[ $tests -ne $ANDROID_TELECOM_TESTS || $failed -ne 0 || $skipped -ne 0 ]]; then
    STAGE_REASON="the Telecom tests ran $tests (want $ANDROID_TELECOM_TESTS) with $failed failed and $skipped skipped (results: $telecom_results)"
    return 1
  fi
  # The screens: the pictures a test writes on the device (the app's own storage goes with the test app) are pulled to .logs/ui.
  rm -rf "$ui_results"
  run_logged android-ui-tests "$gradle" -p platforms/android :wisesip-ui:connectedDebugAndroidTest || return 1
  read -r tests failed skipped < <(android_count "$ui_results")
  echo "NOTE android: ui tests=$tests failed=$failed skipped=$skipped"
  if [[ $tests -ne $ANDROID_UI_TESTS || $failed -ne 0 || $skipped -ne 0 ]]; then
    STAGE_REASON="the UI tests ran $tests (want $ANDROID_UI_TESTS) with $failed failed and $skipped skipped (results: $ui_results)"
    return 1
  fi
  run_logged android-ui-pull "$adb" pull "$device_dir/." .logs/ui/ || return 1
  for picture in "${ANDROID_UI_PICTURES[@]}"; do
    [[ -s ".logs/ui/$picture.png" ]] || { STAGE_REASON="the UI test wrote no picture .logs/ui/$picture.png"; return 1; }
  done
  android_quickstart || return 1
  android_push_wake || return 1
}
