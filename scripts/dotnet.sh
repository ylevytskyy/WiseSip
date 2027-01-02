#!/usr/bin/env bash
# Runs `dotnet` for platforms/dotnet in a linux/arm64 container on this Mac's Docker (M8.1): there is no .NET SDK on
# this Mac and none is installed.
# Usage: scripts/dotnet.sh [--with-testproxy] <dotnet arguments...>
#
# Builds docker/verify-dotnet/Dockerfile, then runs in the container, as the host's user, with
#   - the repository mounted at /work;
#   - named volumes of this chain (wisesip-dotnet-*): the Rust build output (/work/target, which is also
#     CARGO_TARGET_DIR), cargo's registry and git caches, and the NuGet package cache. One target per checkout, named
#     by a hash of the checkout's path (a subpath of the volume), as scripts/verify-python-linux.sh does: cargo judges
#     freshness by file times, so two checkouts mounted at /work would otherwise share stale output;
#   - no Docker socket: nothing in the container calls docker (the PBX checks run on the host).
# Inside, it builds libwisesip.so, wisesip-testproxy and target/abi-layout.txt (scripts/abi-layout.sh, under gcc),
# copies the library to platforms/dotnet/artifacts/native/linux-arm64/ (linux-x64/ on x86-64), sets WISESIP_ABI_LAYOUT to the layout file and
# runs `dotnet <arguments>` in platforms/dotnet. WISESIP_TEST_* of the environment are passed through.
# WISESIP_DOTNET_NETWORK: the Docker network the container joins (default: Docker's own), to call from the PBX's.
# --with-testproxy runs that dotnet command under scripts/with-testproxy.sh, which starts the proxy inside the
# container and sets WISESIP_TEST_SERVER, WISESIP_TEST_SERVER_KIND and WISESIP_TEST_USERS.
# Exit codes: dotnet's; 2 a setup error or a failed native build.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
IMAGE="${WISESIP_DOTNET_IMAGE:-wisesip-dotnet:latest}"
PLATFORM=linux/arm64
# The library's folder: of the container, or of the Linux machine that scripts/check-sdk.sh runs this script on directly.
RID=linux-arm64
[[ "${WISESIP_IN_DOTNET_CONTAINER:-}" != 1 || "$(uname -m)" != x86_64 ]] || RID=linux-x64

with_testproxy=0
if [[ "${1:-}" == "--with-testproxy" ]]; then
  with_testproxy=1
  shift
fi
[[ $# -gt 0 ]] || { echo "usage: scripts/dotnet.sh [--with-testproxy] <dotnet arguments...>" >&2; exit 2; }

if [[ "${WISESIP_IN_DOTNET_CONTAINER:-}" == 1 ]]; then
  # Inside the container.
  cd "$ROOT_DIR"
  mkdir -p .logs
  native_log=".logs/dotnet-native-build.log"
  {
    # The first build of a checkout takes a minute more for OpenSSL (DTLS), which is built from source.
    cargo build -p wisesip-abi -p wisesip-testproxy --release \
      --no-default-features --features wisesip-abi/tls,wisesip-abi/e2e,wisesip-abi/srtp,wisesip-abi/dtls \
      && scripts/abi-layout.sh \
      && mkdir -p "platforms/dotnet/artifacts/native/$RID" \
      && cp target/release/libwisesip.so "platforms/dotnet/artifacts/native/$RID/libwisesip_native.so"
  } >"$native_log" 2>&1 || {
    tail -n 40 "$native_log" >&2
    echo "dotnet.sh: the native build failed (log: $native_log)" >&2
    exit 2
  }
  export WISESIP_ABI_LAYOUT="$ROOT_DIR/target/abi-layout.txt"
  cd platforms/dotnet
  if [[ $with_testproxy -eq 1 ]]; then
    cd "$ROOT_DIR"
    exec scripts/with-testproxy.sh bash -c 'cd platforms/dotnet && exec dotnet "$@"' dotnet "$@"
  fi
  exec dotnet "$@"
fi

setup_error() {
  echo "SETUP ERROR: $*" >&2
  exit 2
}

TARGET_VOLUME=wisesip-dotnet-target
TREE="$(printf %s "$ROOT_DIR" | shasum | cut -c1-12)"  # this checkout's own target in the volume

command -v docker >/dev/null 2>&1 || setup_error "docker is not installed"
docker info >/dev/null 2>&1 || setup_error "Docker is not running"

mkdir -p "$ROOT_DIR/.logs"
build_log="$ROOT_DIR/.logs/dotnet-image-build.log"
echo "==> Building $IMAGE ($PLATFORM)" >&2
docker build --quiet --platform "$PLATFORM" -t "$IMAGE" "$ROOT_DIR/docker/verify-dotnet" >"$build_log" 2>&1 \
  || { tail -n 20 "$build_log" >&2; setup_error "docker build failed (log: $build_log)"; }

# `--mount ... volume-subpath` needs Docker Engine 26 or newer.
engine_version="$(docker version --format '{{.Server.Version}}' 2>/dev/null || true)"
engine_major="${engine_version%%.*}"
if ! [[ "$engine_major" =~ ^[0-9]+$ ]] || (( engine_major < 26 )); then
  setup_error "Docker Engine 26 or newer is needed for the volume-subpath mounts; this server is ${engine_version:-of unknown version}"
fi

# The volumes of this chain. Each is made open to the host's user before it is mounted; the target volume holds
# this checkout's own directory.
volumes=(wisesip-dotnet-cargo-registry wisesip-dotnet-cargo-git wisesip-dotnet-nuget)
for v in "${volumes[@]}"; do
  docker run --rm --platform "$PLATFORM" -v "$v:/v" "$IMAGE" chmod a+rwx /v \
    || setup_error "cannot prepare the volume $v"
done
docker run --rm --platform "$PLATFORM" -v "$TARGET_VOLUME:/v" "$IMAGE" sh -c \
  "cd /v && mkdir -p target-$TREE && chmod a+rwx . target-$TREE" \
  || setup_error "cannot prepare the volume $TARGET_VOLUME"

env_args=(-e WISESIP_IN_DOTNET_CONTAINER=1 -e HOME=/tmp -e NUGET_PACKAGES=/nuget -e CARGO_TARGET_DIR=/work/target)
while IFS= read -r name; do
  env_args+=(-e "$name")
done < <(env | sed -n 's/^\(WISESIP_TEST_[A-Z_]*\)=.*/\1/p')

args=(scripts/dotnet.sh)
if [[ $with_testproxy -eq 1 ]]; then args+=(--with-testproxy); fi
[[ -z "${WISESIP_DOTNET_NETWORK:-}" ]] || env_args+=(--network "$WISESIP_DOTNET_NETWORK")

exec docker run --rm --init --platform "$PLATFORM" \
  --user "$(id -u):$(id -g)" \
  -v "$ROOT_DIR:/work" \
  --mount "type=volume,src=$TARGET_VOLUME,dst=/work/target,volume-subpath=target-$TREE" \
  -v wisesip-dotnet-cargo-registry:/usr/local/cargo/registry \
  -v wisesip-dotnet-cargo-git:/usr/local/cargo/git \
  -v wisesip-dotnet-nuget:/nuget \
  "${env_args[@]}" "$IMAGE" "${args[@]}" "$@"
