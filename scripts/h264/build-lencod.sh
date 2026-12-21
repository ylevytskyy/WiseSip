#!/usr/bin/env bash
# Build the JM 19.1 reference encoder (lencod) from the same tagged source as build-jm.sh, into .cache/jm/enc/,
# with scripts/h264/lencod-synthetic.patch applied. JM is a dev-only tool: fetched and built here, never vendored
# or linked. The patch adds what the stock lencod lacks: the options SyntheticMmco5Period, SyntheticMmco6Period
# and SyntheticFrameNumGapAt (each 0 = off), and constraint_set1_flag 1 for profile_idc 66. Stock lencod has no
# way to emit MMCO 5, MMCO 6 or a frame_num gap.
#
# Usage: build-lencod.sh        prints the path of the lencod binary on success
# Exit: 0 ok, 2 setup error.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
JM_DIR="$ROOT_DIR/.cache/jm"
ENC_DIR="$JM_DIR/enc"
PATCH="$ROOT_DIR/scripts/h264/lencod-synthetic.patch"
JM_URL="https://vcgit.hhi.fraunhofer.de/jvet/JM.git"
JM_TAG="JM-19.1"
JM_COMMIT="7e6fe3e6eb3fb671bdfcb126008bf921fe998976"
LENCOD="$ENC_DIR/bin/lencod"

die() { echo "SETUP ERROR: $*" >&2; exit 2; }

# Rebuild when the patch is newer than the binary.
if [[ -x "$LENCOD" && "$LENCOD" -nt "$PATCH" ]]; then echo "$LENCOD"; exit 0; fi

for tool in git cmake cc make patch; do command -v "$tool" >/dev/null 2>&1 || die "$tool not found"; done
[[ -f "$PATCH" ]] || die "missing $PATCH"
mkdir -p "$JM_DIR"
if [[ ! -d "$JM_DIR/src/.git" ]]; then
  rm -rf "$JM_DIR/src"
  git clone --quiet -c advice.detachedHead=false --depth 1 --branch "$JM_TAG" "$JM_URL" "$JM_DIR/src"
fi
[[ "$(git -C "$JM_DIR/src" rev-parse HEAD)" == "$JM_COMMIT" ]] || die "$JM_TAG is not $JM_COMMIT in $JM_DIR/src"

rm -rf "$ENC_DIR"
mkdir -p "$ENC_DIR/work" "$ENC_DIR/bin"
git -C "$JM_DIR/src" archive HEAD | tar -x -C "$ENC_DIR/work"
# Same adjustments as build-jm.sh: no -msse4.1, clang and gcc warnings are not errors.
sed -i.orig -e '/add_compile_options( "-msse4.1" )/d' \
  -e 's/bb_enable_warnings( clang warnings-as-errors/bb_enable_warnings( clang/' \
  -e 's/bb_enable_warnings( gcc warnings-as-errors/bb_enable_warnings( gcc/' "$ENC_DIR/work/CMakeLists.txt"
grep -q 'msse4.1' "$ENC_DIR/work/CMakeLists.txt" && die "-msse4.1 patch did not apply"
( cd "$ENC_DIR/work" && patch -p1 --quiet < "$PATCH" ) || die "$PATCH does not apply to $JM_TAG"
cmake -S "$ENC_DIR/work" -B "$ENC_DIR/build" -DCMAKE_BUILD_TYPE=Release -DCMAKE_POLICY_VERSION_MINIMUM=3.5 -DCMAKE_C_FLAGS=-fsigned-char \
  > "$ENC_DIR/cmake.log" 2>&1 || die "cmake failed, see $ENC_DIR/cmake.log"
cmake --build "$ENC_DIR/build" --target lencod --parallel > "$ENC_DIR/build.log" 2>&1 \
  || die "build failed, see $ENC_DIR/build.log"
built="$(find "$ENC_DIR/work/bin" -type f -name lencod -perm -u+x | head -n 1)"
[[ -n "$built" ]] || die "lencod binary not found under $ENC_DIR/work/bin"
cp "$built" "$LENCOD"
echo "$LENCOD"
