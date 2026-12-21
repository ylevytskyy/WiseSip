#!/usr/bin/env bash
# Builds the Python SDK's wheel in a linux/arm64 container on this Mac's Docker and tests the installed wheel (M6.5).
# Usage: scripts/verify-python-linux.sh
#
# Builds docker/verify-python/Dockerfile, then runs this script inside it with
#   - the repository mounted at /work, as the host's user, so that nothing in it is owned by root;
#   - one named volume (wisesip-python-linux-cache) for target (CARGO_TARGET_DIR is /work/target, inside the volume;
#     one target and one _native per checkout, named by a hash of its path, because cargo judges freshness by file
#     times and two checkouts mounted at /work would otherwise share stale output),
#     the package's _native directory (the Linux library never lands in the Mac's tree), cargo's registry and git
#     caches, and uv's cache, so the host's macOS build output is never touched;
#   - the host's Docker socket, with the socket's group added to the user;
#   - WISESIP_PBX_HOST (default: the Mac's LAN address, the PBX's published ports) and EXTERNAL_IP (that address).
# Inside, in order: the library and the test proxy; the C layout of the header (gcc); the wheel (its file name must
# carry a Linux aarch64 tag); a fresh virtual environment outside the source tree with the wheel and the dev
# dependencies of uv.lock; pytest from a copy of platforms/python/tests, so that the installed wheel is what is
# imported, on the test proxy and then the conformance test on the PBX with users 1141 to 1144.
# Logs (in the repository, under .logs/): verify-python-linux-{build,layout,wheel,pytest,conformance-pbx}.log.
# Exit codes: 0 pass, 1 a step failed, 2 setup error.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
IMAGE="${WISESIP_PYTHON_LINUX_IMAGE:-wisesip-python-linux:latest}"
VOLUME="${WISESIP_PYTHON_LINUX_VOLUME:-wisesip-python-linux-cache}"
PLATFORM=linux/arm64
TREE="$(printf %s "$ROOT_DIR" | shasum | cut -c1-12)"  # this checkout's own target and _native in the volume

if [[ "${WISESIP_IN_PYTHON_LINUX_CONTAINER:-}" == 1 ]]; then
  cd "$ROOT_DIR"
  mkdir -p .logs
  step() {  # <name> <command...>: output to .logs/verify-python-linux-<name>.log; stops the run when it fails
    local name="$1" rc=0
    shift
    echo "==> $name" >&2
    "$@" >".logs/verify-python-linux-$name.log" 2>&1 || rc=$?
    if [[ $rc -ne 0 ]]; then
      tail -n 30 ".logs/verify-python-linux-$name.log" >&2
      echo "FAIL $name: exit $rc (log: .logs/verify-python-linux-$name.log)" >&2
      exit 1
    fi
  }
  fail() { echo "FAIL $*" >&2; exit 1; }

  step build scripts/build-python-sdk.sh
  step layout scripts/abi-layout.sh
  echo "gcc: $(cc --version | head -n 1)" >&2

  rm -rf target/wheels
  step wheel uv build --wheel --project platforms/python --out-dir target/wheels
  wheel="$(ls target/wheels/wisesip-*.whl)"
  [[ "$wheel" == *linux*aarch64.whl ]] || fail "the wheel's name has no Linux aarch64 tag: $wheel"
  echo "WHEEL $(basename "$wheel")"

  work="$(mktemp -d)"
  trap 'rm -rf "$work"' EXIT
  uv venv --quiet --python /usr/bin/python3 "$work/venv"
  python="$work/venv/bin/python"
  uv export --project platforms/python --frozen --no-emit-project --group dev --no-hashes \
    --output-file "$work/requirements.txt" >/dev/null
  step install uv pip install --quiet --python "$python" -r "$work/requirements.txt" "$wheel"
  # Outside the source tree, the import finds the wheel's copy.
  shown="$(cd "$work" && "$python" -I -c 'import wisesip; print(wisesip.__file__)')"
  [[ "$shown" == "$work/venv/"* ]] || fail "wisesip is imported from $shown, not from the virtual environment"
  echo "IMPORT $shown"

  # The tests run from a copy laid out like the repository (conftest.py finds the root three levels up), with the
  # scenarios and the build output linked in; no pyproject.toml, so nothing of the source tree is importable.
  mkdir -p "$work/copy/platforms/python"
  cp -R platforms/python/tests platforms/python/examples "$work/copy/platforms/python/"
  ln -s "$ROOT_DIR/conformance" "$work/copy/conformance"
  ln -s "$ROOT_DIR/target" "$work/copy/target"
  cd "$work/copy/platforms/python"
  pytest_args=(-m pytest -s -p no:cacheprovider -o asyncio_mode=auto -o asyncio_default_fixture_loop_scope=function)
  log="$ROOT_DIR/.logs/verify-python-linux"
  env -u WISESIP_TEST_SERVER -u WISESIP_TEST_SERVER_KIND -u WISESIP_TEST_USERS \
    "$python" "${pytest_args[@]}" tests >"$log-pytest.log" 2>&1 || { tail -n 30 "$log-pytest.log" >&2; fail "pytest on the test proxy (log: .logs/verify-python-linux-pytest.log)"; }
  tail -n 3 "$log-pytest.log"
  grep -q 'CONFORMANCE TOTAL pass=15 skip=0 fail=0' "$log-pytest.log" || fail "the test proxy run did not total pass=15 skip=0 fail=0"
  WISESIP_TEST_SERVER="$WISESIP_PBX_HOST:5070" WISESIP_TEST_SERVER_KIND=pbx \
    WISESIP_TEST_USERS=1141:test1141,1142:test1142,1143:test1143,1144:test1144 \
    "$python" "${pytest_args[@]}" tests/conformance/test_conformance.py >"$log-conformance-pbx.log" 2>&1 \
    || { tail -n 30 "$log-conformance-pbx.log" >&2; fail "conformance on the PBX (log: .logs/verify-python-linux-conformance-pbx.log)"; }
  grep 'CONFORMANCE TOTAL' "$log-conformance-pbx.log"
  grep -q 'CONFORMANCE TOTAL pass=14 skip=1 fail=0' "$log-conformance-pbx.log" || fail "the PBX run did not total pass=14 skip=1 fail=0"
  echo "OK"
  exit 0
fi

setup_error() {
  echo "SETUP ERROR: $*" >&2
  exit 2
}

command -v docker >/dev/null 2>&1 || setup_error "docker is not installed"
docker info >/dev/null 2>&1 || setup_error "Docker is not running"

# `--mount ... volume-subpath` needs Docker Engine 26 or newer.
engine_version="$(docker version --format '{{.Server.Version}}' 2>/dev/null || true)"
engine_major="${engine_version%%.*}"
if ! [[ "$engine_major" =~ ^[0-9]+$ ]] || (( engine_major < 26 )); then
  setup_error "Docker Engine 26 or newer is needed for the volume-subpath mounts; this server is ${engine_version:-of unknown version}"
fi

# The Mac's LAN address, found as scripts/run-pbx.sh finds it.
lan_ip="${EXTERNAL_IP:-}"
if [[ -z "$lan_ip" ]]; then
  lan_ip="$(ipconfig getifaddr en0 2>/dev/null || ipconfig getifaddr en1 2>/dev/null \
    || ipconfig getifaddr en15 2>/dev/null || hostname -I 2>/dev/null | awk '{print $1}' || true)"
fi
[[ -n "$lan_ip" ]] || setup_error "cannot find this machine's LAN address (set EXTERNAL_IP)"
pbx_host="${WISESIP_PBX_HOST:-$lan_ip}"
# 127.0.0.1 is the host's own address for the stages that run on it; in a container it is the container.
case "$pbx_host" in 127.* | localhost) pbx_host="$lan_ip" ;; esac

# WISESIP_PYTHON_LINUX_NO_BUILD=1 runs the image as it is (when the registry cannot be reached to check the base).
if [[ "${WISESIP_PYTHON_LINUX_NO_BUILD:-}" != 1 ]]; then
  echo "==> Building $IMAGE ($PLATFORM)" >&2
  docker build --quiet --platform "$PLATFORM" -t "$IMAGE" "$ROOT_DIR/docker/verify-python" >/dev/null \
    || setup_error "docker build failed (run: docker build --platform $PLATFORM docker/verify-python)"
fi

docker run --rm --platform "$PLATFORM" -v "$VOLUME:/v" "$IMAGE" sh -c \
  "cd /v && mkdir -p target-$TREE native-$TREE cargo-registry cargo-git uv-cache && chmod a+rwx . target-$TREE native-$TREE cargo-registry cargo-git uv-cache" \
  || setup_error "cannot prepare the volume $VOLUME"

sock_gid="$(docker run --rm --platform "$PLATFORM" -v /var/run/docker.sock:/var/run/docker.sock "$IMAGE" \
  stat -c %g /var/run/docker.sock)" || setup_error "cannot read the Docker socket's group"

mount_cache() {  # <subpath in the volume> <path in the container>
  printf -- '--mount\ntype=volume,src=%s,dst=%s,volume-subpath=%s\n' "$VOLUME" "$2" "$1"
}
mounts=()
while IFS= read -r line; do mounts+=("$line"); done < <(
  mount_cache "target-$TREE" /work/target
  mount_cache "native-$TREE" /work/platforms/python/src/wisesip/_native
  mount_cache cargo-registry /usr/local/cargo/registry
  mount_cache cargo-git /usr/local/cargo/git
  mount_cache uv-cache /uv-cache)

echo "==> Running the Python SDK's wheel and tests in the container (PBX $pbx_host, EXTERNAL_IP $lan_ip)" >&2
exec docker run --rm --init --platform "$PLATFORM" \
  --user "$(id -u):$(id -g)" --group-add "$sock_gid" \
  -v "$ROOT_DIR:/work" "${mounts[@]}" \
  -v /var/run/docker.sock:/var/run/docker.sock \
  -e WISESIP_IN_PYTHON_LINUX_CONTAINER=1 -e "WISESIP_PBX_HOST=$pbx_host" -e "EXTERNAL_IP=$lan_ip" \
  -e HOME=/tmp -e CARGO_TARGET_DIR=/work/target -e UV_CACHE_DIR=/uv-cache -e UV_PYTHON_DOWNLOADS=never \
  "$IMAGE" scripts/verify-python-linux.sh
