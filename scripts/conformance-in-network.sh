#!/usr/bin/env bash
# The reference runner (crates/wisesip-abi/tests/conformance.rs) against the PBX from a linux/arm64 container on
# the PBX's own Docker network, aimed at the PBX's address there (B28). Its calls and media never cross Docker
# Desktop's forwarding of the published ports on the Mac. Accounts 1081 to 1084: they carry no media_address
# (docker/asterisk/entrypoint.sh), and the PBX treats its own network as local (local_net), so its SDP names its
# address on that network.
# Usage: scripts/conformance-in-network.sh. Prints the runner's output; exit status is cargo test's.
# Exit 2: setup error (the PBX is not running, the image cannot be built, the volume cannot be prepared).
# Image: docker/verify-python/Dockerfile (wisesip-python-linux:latest, shared with scripts/verify-python-linux.sh).
# Cache: the named volume wisesip-conformance-net-cache (target and cargo's registry and git).
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

PBX_CONTAINER=wisesip-asterisk
IMAGE="${WISESIP_PYTHON_LINUX_IMAGE:-wisesip-python-linux:latest}"
VOLUME="${WISESIP_CONFORMANCE_NET_VOLUME:-wisesip-conformance-net-cache}"
PLATFORM=linux/arm64

setup_error() {
  echo "SETUP ERROR: $*" >&2
  exit 2
}

[[ "$(docker inspect -f '{{.State.Running}}' "$PBX_CONTAINER" 2>/dev/null || true)" == true ]] \
  || setup_error "$PBX_CONTAINER is not running (start it: scripts/run-pbx.sh)"
# The PBX's first network and its address there.
read -r network pbx_ip < <(docker inspect -f \
  '{{range $name, $net := .NetworkSettings.Networks}}{{$name}} {{$net.IPAddress}}{{"\n"}}{{end}}' "$PBX_CONTAINER" | head -n 1)
[[ -n "${network:-}" && -n "${pbx_ip:-}" ]] || setup_error "cannot read the network and address of $PBX_CONTAINER"

if [[ "${WISESIP_PYTHON_LINUX_NO_BUILD:-}" != 1 ]]; then
  docker build --quiet --platform "$PLATFORM" -t "$IMAGE" "$ROOT_DIR/docker/verify-python" >/dev/null \
    || setup_error "docker build failed (run: docker build --platform $PLATFORM docker/verify-python)"
fi

docker run --rm --platform "$PLATFORM" -v "$VOLUME:/v" "$IMAGE" sh -c \
  'cd /v && mkdir -p target cargo-registry cargo-git && chmod a+rwx . target cargo-registry cargo-git' \
  || setup_error "cannot prepare the volume $VOLUME"

mount_cache() {  # <subpath in the volume> <path in the container>
  printf -- '--mount\ntype=volume,src=%s,dst=%s,volume-subpath=%s\n' "$VOLUME" "$2" "$1"
}
mounts=()
while IFS= read -r line; do mounts+=("$line"); done < <(
  mount_cache target /work/target
  mount_cache cargo-registry /usr/local/cargo/registry
  mount_cache cargo-git /usr/local/cargo/git)

echo "==> The reference runner on the PBX at $pbx_ip:5070 from network $network" >&2
exec docker run --rm --init --platform "$PLATFORM" --network "$network" \
  --user "$(id -u):$(id -g)" \
  -v "$ROOT_DIR:/work" "${mounts[@]}" \
  -e HOME=/tmp -e CARGO_TARGET_DIR=/work/target \
  -e "WISESIP_TEST_SERVER=$pbx_ip:5070" -e WISESIP_TEST_SERVER_KIND=pbx \
  -e WISESIP_TEST_USERS=1081:test1081,1082:test1082,1083:test1083,1084:test1084 \
  "$IMAGE" cargo test -p wisesip-abi --release --test conformance -- --nocapture
