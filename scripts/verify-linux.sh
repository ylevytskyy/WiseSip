#!/usr/bin/env bash
# Runs scripts/verify-mvp.sh in a linux/arm64 container on this Mac's Docker (M7 slice 6).
# Usage: scripts/verify-linux.sh [stage...]   (the stages of scripts/verify-mvp.sh; all of them by default)
#
# Builds docker/verify/Dockerfile, then runs the harness with
#   - the repository mounted at /work, as the host's user, so that nothing in it is owned by root;
#   - one named volume (wisesip-verify-cache) for .cache, target, fuzz/target and cargo's registry, git and
#     advisory-db caches, so the host's macOS oracles and build output are never touched;
#   - the host's Docker socket (the harness's docker exec and docker inspect of the PBX run unchanged), with the
#     socket's group added to the user;
#   - WISESIP_PBX_HOST (default: the Mac's LAN address, the PBX's published ports) and EXTERNAL_IP (the Mac's LAN
#     address, which check_external_ip compares with the PBX's), and WISESIP_FUZZ_SECONDS when set.
# The first run fetches the conformance corpus and builds the JM oracles into the volume; later runs reuse them.
# Exit codes are the harness's (0 pass, 1 a stage failed, 2 setup error).
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
IMAGE="${WISESIP_VERIFY_IMAGE:-wisesip-verify:latest}"
VOLUME="${WISESIP_VERIFY_VOLUME:-wisesip-verify-cache}"
PLATFORM=linux/arm64

if [[ "${WISESIP_IN_VERIFY_CONTAINER:-}" == 1 ]]; then
  # Inside the container: make what the stages need, then run the harness.
  cd "$ROOT_DIR"
  need_oracles=0
  if [[ $# -eq 0 ]]; then need_oracles=1; fi
  # WISESIP_VERIFY_PREP=0 skips making the oracles and corpora (the cache must already hold them).
  for stage in "$@"; do
    case "$stage" in h264-decode | h264-encode | tests) need_oracles=1 ;; esac
  done
  if [[ $need_oracles -eq 1 && "${WISESIP_VERIFY_PREP:-1}" == 1 ]]; then
    scripts/h264/fetch-conformance.sh
    scripts/h264/build-jm.sh
    scripts/h264/build-jm.sh --predeblock
    scripts/h264/build-lencod.sh >/dev/null
    scripts/h264/make-synthetic.sh
    scripts/audio/make-g711-vectors.sh
  fi
  mkdir -p .logs
  exec scripts/verify-mvp.sh "$@"
fi

setup_error() {
  echo "SETUP ERROR: $*" >&2
  exit 2
}

command -v docker >/dev/null 2>&1 || setup_error "docker is not installed"
docker info >/dev/null 2>&1 || setup_error "Docker is not running"

# `--mount ... volume-subpath` (the cache mounts below) needs Docker Engine 26 or newer.
engine_version="$(docker version --format '{{.Server.Version}}' 2>/dev/null || true)"
engine_major="${engine_version%%.*}"
if ! [[ "$engine_major" =~ ^[0-9]+$ ]] || (( engine_major < 26 )); then
  setup_error "Docker Engine 26 or newer is needed for the volume-subpath mounts; this server is ${engine_version:-of unknown version} (update Docker Desktop)"
fi

# The Mac's LAN address, found as scripts/run-pbx.sh finds it.
lan_ip="${EXTERNAL_IP:-}"
if [[ -z "$lan_ip" ]]; then
  lan_ip="$(ipconfig getifaddr en0 2>/dev/null || ipconfig getifaddr en1 2>/dev/null \
    || ipconfig getifaddr en15 2>/dev/null || hostname -I 2>/dev/null | awk '{print $1}' || true)"
fi
[[ -n "$lan_ip" ]] || setup_error "cannot find this machine's LAN address (set EXTERNAL_IP)"
pbx_host="${WISESIP_PBX_HOST:-$lan_ip}"

# WISESIP_VERIFY_NO_BUILD=1 runs the image named by WISESIP_VERIFY_IMAGE as it is (for a variant made by hand).
if [[ "${WISESIP_VERIFY_NO_BUILD:-}" != 1 ]]; then
  echo "==> Building $IMAGE ($PLATFORM)" >&2
  docker build --quiet --platform "$PLATFORM" -t "$IMAGE" "$ROOT_DIR/docker/verify" >/dev/null \
    || setup_error "docker build failed (run: docker build --platform $PLATFORM docker/verify)"
fi

# The volume's sub-directories exist and are open to the host's user before they are mounted.
docker run --rm --platform "$PLATFORM" -v "$VOLUME:/v" "$IMAGE" sh -c \
  'cd /v && mkdir -p cache target fuzz-target cargo-registry cargo-git cargo-advisory-dbs && chmod a+rwx . cache target fuzz-target cargo-registry cargo-git cargo-advisory-dbs' \
  || setup_error "cannot prepare the volume $VOLUME"

# The group that owns the Docker socket inside the VM, so that a non-root user can use it.
sock_gid="$(docker run --rm --platform "$PLATFORM" -v /var/run/docker.sock:/var/run/docker.sock "$IMAGE" \
  stat -c %g /var/run/docker.sock)" || setup_error "cannot read the Docker socket's group"

mount_cache() {  # <subpath in the volume> <path in the container>
  printf -- '--mount\ntype=volume,src=%s,dst=%s,volume-subpath=%s\n' "$VOLUME" "$2" "$1"
}
mounts=()
while IFS= read -r line; do mounts+=("$line"); done < <(
  mount_cache cache /work/.cache
  mount_cache target /work/target
  mount_cache fuzz-target /work/fuzz/target
  mount_cache cargo-registry /usr/local/cargo/registry
  mount_cache cargo-git /usr/local/cargo/git
  mount_cache cargo-advisory-dbs /usr/local/cargo/advisory-dbs)

env_args=(-e WISESIP_IN_VERIFY_CONTAINER=1 -e "WISESIP_PBX_HOST=$pbx_host" -e "EXTERNAL_IP=$lan_ip" -e HOME=/tmp)
if [[ -n "${WISESIP_FUZZ_SECONDS:-}" ]]; then env_args+=(-e "WISESIP_FUZZ_SECONDS=$WISESIP_FUZZ_SECONDS"); fi
if [[ -n "${WISESIP_VERIFY_PREP:-}" ]]; then env_args+=(-e "WISESIP_VERIFY_PREP=$WISESIP_VERIFY_PREP"); fi
if [[ -n "${WISESIP_KEEP_LOGS:-}" ]]; then env_args+=(-e "WISESIP_KEEP_LOGS=$WISESIP_KEEP_LOGS"); fi

echo "==> Running scripts/verify-mvp.sh ${*:-} in the container (PBX $pbx_host, EXTERNAL_IP $lan_ip)" >&2
exec docker run --rm --init --platform "$PLATFORM" \
  --user "$(id -u):$(id -g)" --group-add "$sock_gid" \
  -v "$ROOT_DIR:/work" "${mounts[@]}" \
  -v /var/run/docker.sock:/var/run/docker.sock \
  "${env_args[@]}" "$IMAGE" scripts/verify-linux.sh "$@"
