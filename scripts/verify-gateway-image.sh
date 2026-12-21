#!/usr/bin/env bash
# The Push Gateway as one thing to deploy (specs/platform-sdks/m9-push.md, M9.5).
# Usage: scripts/verify-gateway-image.sh
# Builds the image of docker/gateway from the files of this checkout, starts the compose project of docker/gateway in a
# clean directory the way docker/gateway/README.md says (the Docker Asterisk is the PBX, a webhook of this script is the
# push sender), and checks:
#   1. the README's commands end with a passing "doctor" (also with --user, which registers at the PBX and removes it);
#   2. the image holds the system's CA certificates (the push sender needs them) and both programs;
#   3. the enrolment of 1071 returns 201 over HTTPS through Caddy (its local certificate authority);
#   4. a call to 1071 while no phone is registered: the gateway pushes to the webhook, the woken phone (the wisesip
#      CLI, signed in through the gateway) rings and answers, and both sides decode pictures and exchange audio;
#   5. the gateway-to-sender hop with the real push sender: the gateway's own push JSON is accepted by it (503 for a
#      platform it has no keys for, 400 for what it must refuse), and a call to a device with such a platform ends
#      480 at once with one failed token in /status.
# Not covered: the sender's success path to Apple or Google (200 {}, the 410 token_invalid path), which needs the
# vendors or a local HTTP/2 TLS stand-in; the push sender's own tests cover those against such stand-ins.
# Everything it starts is removed on exit (docker compose down -v, the image, the temporary directory), also on failure.
# Environment: EXTERNAL_IP (the address of this host that the PBX container can reach; default: the host's LAN address).
# Exit 0: all checks pass. 1: a check failed. 2: setup error (Docker, the PBX, a busy port, a stale contact).
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

PBX_CONTAINER=wisesip-asterisk
PBX_NETWORK=wisesip_default
# Ports of this script's project: the SIP port of docker/gateway/compose.yml, and Caddy's, high so that they collide
# with neither the PBX (5070, 10100-10199) nor the other containers.
SIP_PORT=5090
HTTP_PORT=28080
HTTPS_PORT=28443
WEBHOOK_PORT=28099
export COMPOSE_PROJECT_NAME="wisesipgwimg$$"
export WISESIP_GATEWAY_IMAGE="wisesip-gateway-verify:$$"
export CADDY_HTTP_PORT=$HTTP_PORT CADDY_HTTPS_PORT=$HTTPS_PORT GATEWAY_DOMAIN=localhost

WORK=""
DEPLOY=""
PIDS=()
STARTED=0

step() { echo "== $*"; }
fail() { echo "FAIL: $*" >&2; exit 1; }
setup_error() { echo "SETUP ERROR: $*" >&2; exit 2; }

# shellcheck disable=SC2329  # called by the EXIT trap
cleanup() {
  local rc=$? pid
  set +e
  for pid in ${PIDS[@]+"${PIDS[@]}"}; do kill "$pid" 2>/dev/null; wait "$pid" 2>/dev/null; done
  if [[ -n "$DEPLOY" && -d "$DEPLOY" ]]; then
    (cd "$DEPLOY" && WISESIP_SRC="$WORK/src" docker compose down -v --remove-orphans --timeout 5 >/dev/null 2>&1)
  fi
  if (( STARTED )); then
    docker rmi -f "$WISESIP_GATEWAY_IMAGE" >/dev/null 2>&1
    clear_pbx_contacts >/dev/null 2>&1
  fi
  [[ -n "$WORK" && -d "$WORK" ]] && rm -rf "$WORK"
  if (( rc == 0 )); then echo "PASS verify-gateway-image"; else echo "verify-gateway-image exited $rc" >&2; fi
  exit "$rc"
}
trap cleanup EXIT
trap 'exit 130' INT TERM

# --- setup ------------------------------------------------------------------------------------------------------
command -v docker >/dev/null || setup_error "docker is missing"
command -v python3 >/dev/null || setup_error "python3 is missing"
command -v curl >/dev/null || setup_error "curl is missing"
docker info >/dev/null 2>&1 || setup_error "the Docker daemon does not answer"
[[ "$(docker inspect -f '{{.State.Health.Status}}' "$PBX_CONTAINER" 2>/dev/null)" == healthy ]] \
  || setup_error "$PBX_CONTAINER is not healthy (scripts/run-pbx.sh starts it)"
docker network inspect "$PBX_NETWORK" >/dev/null 2>&1 || setup_error "the Docker network $PBX_NETWORK does not exist"
for port in $SIP_PORT $HTTP_PORT $HTTPS_PORT $WEBHOOK_PORT; do
  # A listener (no "->" in its line); a leftover flow of a stopped container is not one.
  if lsof -nP -i ":$port" 2>/dev/null | awk 'NR > 1 && $0 !~ /->/ { found = 1 } END { exit !found }'; then setup_error "port $port is in use"; fi
done
pbx_contacts() { docker exec "$PBX_CONTAINER" asterisk -rx 'pjsip show contacts'; }
# Removes the contacts of the two test users (what a gateway that is stopped without a DELETE leaves behind).
# shellcheck disable=SC2329  # called by cleanup
clear_pbx_contacts() {
  local key
  for key in $(docker exec "$PBX_CONTAINER" asterisk -rx 'database show registrar/contact' \
    | grep -oE '/registrar/contact/(1071|1073);@[0-9a-f]+'); do
    docker exec "$PBX_CONTAINER" asterisk -rx "database del registrar/contact ${key#/registrar/contact/}" >/dev/null
  done
}
for user in 1071 1073; do
  if pbx_contacts | grep -q "Contact: *$user/"; then setup_error "the PBX holds a contact for $user already"; fi
done
host_ip() {
  local ip
  if [[ -n "${EXTERNAL_IP:-}" ]]; then echo "$EXTERNAL_IP"; return; fi
  ip="$(ipconfig getifaddr en0 2>/dev/null || ipconfig getifaddr en1 2>/dev/null \
    || hostname -I 2>/dev/null | awk '{print $1}' || true)"
  echo "$ip"
}
HOST_IP="$(host_ip)"
[[ -n "$HOST_IP" ]] || setup_error "no address of this host that the PBX container could reach (set EXTERNAL_IP)"

step "build the wisesip command line (the two phones)"
cargo build --quiet --release -p wisesip-cli --bin wisesip || setup_error "cargo build --release -p wisesip-cli failed"
CLI="$ROOT_DIR/target/release/wisesip"

WORK="$(mktemp -d)"
SRC="$WORK/src"
DEPLOY="$WORK/deploy"
mkdir -p "$SRC" "$DEPLOY"

# The files of this checkout (tracked and not ignored), so that the build is of what is written here, and so that the
# build context holds neither target/ nor .cache/.
step "collect the build context"
git ls-files -z --cached --others --exclude-standard | tar -c --null -T - -f - | tar -x -C "$SRC"

# --- the README's commands, in a clean directory ----------------------------------------------------------------
step "the README's commands in a clean directory"
cp "$ROOT_DIR"/docker/gateway/{compose.yml,Caddyfile,gateway.example.toml,push-sender.example.toml} "$DEPLOY/"
cd "$DEPLOY"
cp gateway.example.toml gateway.toml && cp push-sender.example.toml push-sender.toml
# "Edit": the three values of the README's table; the PBX is reached as a container of its network, and the webhook
# stands where the sender would (the second half of this script puts the real sender back).
sed -i.bak \
  -e "s|^public_host = .*|public_host = \"$HOST_IP\"|" \
  -e "s|^pbx = .*|pbx = \"$PBX_CONTAINER:5070\"|" \
  -e "s|^push_url = .*|push_url = \"http://host.docker.internal:$WEBHOOK_PORT/push\"|" gateway.toml
rm -f gateway.toml.bak
# The test puts the three services on the PBX's own Docker network and nowhere else, as the PBX itself is: a container on
# several networks has its published UDP port answered from the wrong network by Docker Desktop (the replies are lost).
cat >compose.override.yml <<EOF
services:
  gateway:
    networks: !override
      pbx: {}
    extra_hosts:
      - "host.docker.internal:host-gateway"
  push-sender:
    networks: !override
      pbx: {}
  caddy:
    networks: !override
      pbx: {}
networks:
  pbx:
    name: $PBX_NETWORK
    external: true
EOF
# --- the webhook: where the push sender would be (doctor asks it for /healthz, as it asks the sender) --------------
cat >"$WORK/webhook.py" <<'EOF'
import http.server, sys

OUT = sys.argv[2]

class Hook(http.server.BaseHTTPRequestHandler):
    def do_POST(self):
        body = self.rfile.read(int(self.headers.get("Content-Length", "0")))
        with open(OUT, "ab") as f:
            f.write(body + b"\n")
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", "2")
        self.end_headers()
        self.wfile.write(b"{}")

    def do_GET(self):
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", "2")
        self.end_headers()
        self.wfile.write(b"{}")

    def log_message(self, *args):
        pass

http.server.ThreadingHTTPServer(("0.0.0.0", int(sys.argv[1])), Hook).serve_forever()
EOF
: >"$WORK/pushes.jsonl"
python3 -I "$WORK/webhook.py" "$WEBHOOK_PORT" "$WORK/pushes.jsonl" &
PIDS+=($!)

export WISESIP_SRC="$SRC"
STARTED=1
docker compose build 2>&1 | tail -n 5
docker compose run --rm gateway doctor --config /etc/wisesip/gateway.toml > "$WORK/doctor.out" 2>&1 \
  || { cat "$WORK/doctor.out" >&2; fail "doctor did not pass"; }
cat "$WORK/doctor.out"
grep -q '^OK   PBX' "$WORK/doctor.out" || fail "doctor has no OK line for the PBX"
if grep -q '^FAIL' "$WORK/doctor.out"; then fail "doctor printed a FAIL line"; fi
grep -q '^OK   push sender' "$WORK/doctor.out" || fail "doctor has no OK line for the push sender"
docker compose run --rm gateway doctor --config /etc/wisesip/gateway.toml --user 1071 --password test1071 \
  > "$WORK/doctor-user.out" 2>&1 || { cat "$WORK/doctor-user.out" >&2; fail "doctor --user did not pass"; }
grep -q '^OK   registration' "$WORK/doctor-user.out" || fail "doctor --user has no OK registration line"
sleep 1
if pbx_contacts | grep -q "Contact: *1071/"; then fail "doctor left the registration of 1071 at the PBX"; fi

step "the image has the system's CA certificates and both programs"
docker run --rm --entrypoint sh "$WISESIP_GATEWAY_IMAGE" -c 'test -s /etc/ssl/certs/ca-certificates.crt && ls /etc/ssl/certs | wc -l' \
  || fail "the image has no /etc/ssl/certs/ca-certificates.crt"
docker run --rm --entrypoint sh "$WISESIP_GATEWAY_IMAGE" -c 'command -v wisesip-gateway && command -v wisesip-push-sender' \
  || fail "the image does not hold both programs"

step "up"
docker compose up -d --wait --wait-timeout 90 2>&1 | tail -n 8
for _ in $(seq 1 30); do
  docker compose cp caddy:/data/caddy/pki/authorities/local/root.crt "$WORK/caddy-root.crt" >/dev/null 2>&1 && break
  sleep 1
done
[[ -s "$WORK/caddy-root.crt" ]] || fail "Caddy's local root certificate could not be copied out"
API="https://localhost:$HTTPS_PORT"
api() { curl -sS --max-time 15 --cacert "$WORK/caddy-root.crt" "$@"; }
json_get() { python3 -I -c 'import json,sys; print(json.load(sys.stdin)[sys.argv[1]])' "$1"; }

step "enrol 1071 over HTTPS through Caddy"
code="$(api -o "$WORK/enrol.json" -w '%{http_code}' -X POST "$API/v1/devices" -H 'Content-Type: application/json' \
  -d '{"user":"1071","password":"test1071","platform":"webhook","token":"verify-token"}')" \
  || fail "the HTTPS request to $API/v1/devices failed"
[[ "$code" == 201 ]] || fail "the enrolment returned $code, not 201: $(cat "$WORK/enrol.json")"
DEVICE_ID="$(json_get device_id <"$WORK/enrol.json")"
SECRET="$(json_get secret <"$WORK/enrol.json")"
echo "enrolled: device $DEVICE_ID, sip_proxy $(json_get sip_proxy <"$WORK/enrol.json")"
status_json() { docker compose exec -T gateway curl -fsS http://127.0.0.1:8080/status; }
[[ "$(api -o /dev/null -w '%{http_code}' "$API/healthz")" == 200 ]] || fail "/healthz through Caddy is not 200"
[[ -z "$(api "$API/healthz")" ]] || fail "/healthz through Caddy answers with a body"
[[ "$(api -o /dev/null -w '%{http_code}' "$API/status")" == 404 ]] || fail "/status is reachable through Caddy"
[[ "$(status_json | json_get pbx)" == ok ]] || fail "/status does not say pbx ok"
pbx_contacts | grep -q "Contact: *1071/" || fail "the PBX holds no contact for 1071 after the enrolment"

step "a call to 1071 while no phone is registered: push, wake, answer, media"
"$CLI" call 1071 --user 1073 --password test1073 --domain 127.0.0.1 --port 5070 --duration 12 \
  --video-source camera --audio-source tone:440 --audio-sink "file:$WORK/caller.wav" >"$WORK/call.out" 2>&1 &
CALLER=$!
PIDS+=("$CALLER")
for _ in $(seq 1 100); do [[ -s "$WORK/pushes.jsonl" ]] && break; sleep 0.1; done
[[ -s "$WORK/pushes.jsonl" ]] || { cat "$WORK/call.out" >&2; fail "no push reached the webhook within 10 s"; }
PUSH="$(head -n 1 "$WORK/pushes.jsonl")"
echo "push: $(python3 -I -c 'import json,sys; p=json.loads(sys.argv[1]); p["token"]="<token>"; print(json.dumps(p, sort_keys=True))' "$PUSH")"
python3 -I -c '
import json, sys
p = json.loads(sys.argv[1])
assert p["caller"] == "1073", p
assert p["video"] is True, p
assert p["platform"] == "webhook" and p["token"] == "verify-token", p
assert p["call_id"], p
' "$PUSH" || fail "the push is not what the call should give"
"$CLI" listen --user 1071 --password test1071 --domain 127.0.0.1 --port $SIP_PORT --auto-answer --max-calls 1 \
  --video-source camera --audio-source tone:880 --audio-sink "file:$WORK/callee.wav" >"$WORK/listen.out" 2>&1 &
LISTENER=$!
PIDS+=("$LISTENER")
for _ in $(seq 1 450); do kill -0 "$CALLER" 2>/dev/null || break; sleep 0.1; done
if kill -0 "$CALLER" 2>/dev/null; then fail "the call did not finish within 45 s: $(tail -n 3 "$WORK/call.out")"; fi
rc=0; wait "$CALLER" || rc=$?
cat "$WORK/call.out" "$WORK/listen.out"
(( rc == 0 )) || fail "wisesip call exited $rc"
for _ in $(seq 1 50); do kill -0 "$LISTENER" 2>/dev/null || break; sleep 0.1; done
if kill -0 "$LISTENER" 2>/dev/null; then fail "wisesip listen still runs 5 s after the call"; fi
rc=0; wait "$LISTENER" || rc=$?
(( rc == 0 )) || fail "wisesip listen exited $rc"
field() {
  local v
  v="$(grep -oE "(^| )$1=-?[0-9]+" <<<"$2" | head -n 1 | cut -d= -f2)"
  echo "${v:--1000000}"
}
CALL_END="$(grep '^ENDED' "$WORK/call.out" | tail -n 1 || true)"
LISTEN_END="$(grep '^ENDED' "$WORK/listen.out" | tail -n 1 || true)"
[[ -n "$CALL_END" && -n "$LISTEN_END" ]] || fail "a side printed no ENDED line"
if ! grep -q '^ANSWERED' "$WORK/call.out" || ! grep -q '^ANSWERED' "$WORK/listen.out"; then fail "a side was not answered"; fi
for side in "caller:$CALL_END" "woken phone:$LISTEN_END"; do
  who="${side%%:*}"; line="${side#*:}"
  decoded="$(field video_frames_decoded "$line")"
  first="$(field video_counter_first "$line")"
  last="$(field video_counter_last "$line")"
  (( decoded >= 100 )) || fail "$who: video_frames_decoded=$decoded is below 100: $line"
  (( first >= 0 && last > first )) || fail "$who: the picture counters do not advance (first=$first last=$last): $line"
done
[[ -s "$WORK/caller.wav" && -s "$WORK/callee.wav" ]] || fail "an audio sink file is empty"
[[ "$(wc -l <"$WORK/pushes.jsonl" | tr -d ' ')" == 1 ]] || fail "one call gave more than one push"

# --- the real push sender ----------------------------------------------------------------------------------------
step "the gateway's push JSON against the real push sender"
sender_post() {
  # POST a body to the sender from inside the gateway's container, where only the gateway can reach it: the status.
  docker compose exec -T gateway curl -sS -o /dev/null -w '%{http_code}' -X POST \
    http://push-sender:8787/v1/push -H 'Content-Type: application/json' --data-binary "$1"
}
docker compose exec -T gateway curl -fsS http://push-sender:8787/healthz >"$WORK/sender-health.json" \
  || fail "the gateway's container cannot reach the push sender's /healthz"
cat "$WORK/sender-health.json"; echo
python3 -I -c '
import json, sys
h = json.load(open(sys.argv[1]))
assert h == {"apns": "absent", "fcm": "absent"}, h
' "$WORK/sender-health.json" || fail "the sender's /healthz is not {apns: absent, fcm: absent}"
for platform in apns fcm; do
  body="$(python3 -I -c 'import json,sys; p=json.loads(sys.argv[1]); p["platform"]=sys.argv[2]; p["topic"]="com.example.app"; print(json.dumps(p))' "$PUSH" "$platform")"
  status="$(sender_post "$body")"
  [[ "$status" == 503 ]] || fail "the sender answered $status (not 503) to the gateway's push JSON as $platform"
done
[[ "$(sender_post "$PUSH")" == 400 ]] || fail "the sender did not answer 400 to platform webhook"
# A body without a token: 400 by the sender's contract, but axum's own extractor answers 422 (debt, the sender is not in
# this slice's files); either way it is a refusal of the request, never a push.
status="$(sender_post '{"platform":"apns"}')"
[[ "$status" == 400 || "$status" == 422 ]] || fail "the sender answered $status, not 400 or 422, to a body without a token"
echo "the sender answered $status to a body without a token"
if docker port "$(docker compose ps -q push-sender)" 2>/dev/null | grep -q .; then fail "the push sender publishes a port"; fi

step "a call to a device whose platform the sender has no keys for: 480 at once, one failed token"
sed -i.bak "s|^push_url = .*|push_url = \"http://push-sender:8787/v1/push\"|" gateway.toml && rm -f gateway.toml.bak
docker compose up -d --force-recreate --wait --wait-timeout 90 gateway 2>&1 | tail -n 3
code="$(api -o "$WORK/enrol2.json" -w '%{http_code}' -X POST "$API/v1/devices" -H 'Content-Type: application/json' \
  -d '{"user":"1071","password":"test1071","platform":"apns","token":"00ff00ff","topic":"com.example.app","sandbox":true}')"
[[ "$code" == 201 ]] || fail "the second enrolment returned $code: $(cat "$WORK/enrol2.json")"
DEVICE_ID="$(json_get device_id <"$WORK/enrol2.json")"
SECRET="$(json_get secret <"$WORK/enrol2.json")"
started=$SECONDS
rc=0
"$CLI" call 1071 --user 1073 --password test1073 --domain 127.0.0.1 --port 5070 --duration 3 >"$WORK/call2.out" 2>&1 || rc=$?
took=$((SECONDS - started))
cat "$WORK/call2.out"
(( rc != 0 )) || fail "a call to a device whose push cannot be sent succeeded"
grep -q 'FAILED 480' "$WORK/call2.out" || fail "the call did not end with FAILED 480"
(( took <= 10 )) || fail "the 480 took $took s"
failed="$(status_json | json_get failed_tokens)"
[[ "$failed" == 1 ]] || fail "/status failed_tokens is $failed, not 1"

step "remove the device"
code="$(api -o /dev/null -w '%{http_code}' -X DELETE "$API/v1/devices/$DEVICE_ID" -H "Authorization: Bearer $SECRET")"
[[ "$code" == 204 ]] || fail "the removal returned $code, not 204"
sleep 1
if pbx_contacts | grep -q "Contact: *1071/"; then fail "the PBX still holds a contact for 1071 after the removal"; fi
exit 0
