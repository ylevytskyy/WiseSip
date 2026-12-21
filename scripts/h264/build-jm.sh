#!/usr/bin/env bash
# Build the JM 19.1 reference decoder from its tagged source into .cache/jm/, with the syntax trace enabled,
# then write each manifest stream's trace_dec.txt into .cache/h264-conformance/<name>/.
# JM is a dev-only oracle: fetched and built by this script, never vendored or linked. Its source is the only
# thing built; nothing from the conformance zips is executed (ldecod only reads them as bitstreams).
#
# Usage: build-jm.sh [--build-only | --predeblock]
#   (default)     build ldecod if missing, then trace every manifest stream that has no trace yet
#   --build-only  build ldecod and stop
#   --predeblock  build a second ldecod with scripts/h264/ldecod-predeblock.patch (it dumps every frame before
#                 the deblocking filter runs) and write predeblock.yuv, 8-bit I420 uncropped in decoding order,
#                 into each manifest stream's cache directory that has none yet. Nothing from the zips is run.
# Exit: 0 ok, 1 a decode failed or JM output disagrees with a reference YUV, 2 setup error.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
SELF="$ROOT_DIR/scripts/h264/build-jm.sh"
MANIFEST="$ROOT_DIR/crates/wisesip-h264/tests/conformance/streams.toml"
CORPUS="$ROOT_DIR/.cache/h264-conformance"
JM_DIR="$ROOT_DIR/.cache/jm"
JM_URL="https://vcgit.hhi.fraunhofer.de/jvet/JM.git"
JM_TAG="JM-19.1"
JM_COMMIT="7e6fe3e6eb3fb671bdfcb126008bf921fe998976"
LDECOD="$JM_DIR/work/bin/umake/ldecod"
PREDEBLOCK_PATCH="$ROOT_DIR/scripts/h264/ldecod-predeblock.patch"
PREDEBLOCK_DIR="$JM_DIR/predeblock"
LDECOD_PREDEBLOCK="$PREDEBLOCK_DIR/ldecod"
JOBS="${JM_JOBS:-6}"

die() { echo "SETUP ERROR: $*" >&2; exit 2; }

build_jm() {
  [[ -x "$LDECOD" ]] && return 0
  for tool in git cmake cc make; do command -v "$tool" >/dev/null 2>&1 || die "$tool not found"; done
  mkdir -p "$JM_DIR"
  if [[ ! -d "$JM_DIR/src/.git" ]]; then
    rm -rf "$JM_DIR/src"
    git clone --quiet -c advice.detachedHead=false --depth 1 --branch "$JM_TAG" "$JM_URL" "$JM_DIR/src"
  fi
  [[ "$(git -C "$JM_DIR/src" rev-parse HEAD)" == "$JM_COMMIT" ]] \
    || die "$JM_TAG is not $JM_COMMIT in $JM_DIR/src"
  # Patch a copy so the tagged checkout stays pristine.
  rm -rf "$JM_DIR/work"
  mkdir -p "$JM_DIR/work"
  git -C "$JM_DIR/src" archive HEAD | tar -x -C "$JM_DIR/work"
  # macOS and Linux arm64: no -msse4.1, and clang and gcc warnings are not errors (Debian's gcc stops on JM's strncpy). -fsigned-char: JM assumes it, and plain char is unsigned on Linux arm64.
  sed -i.orig -e '/add_compile_options( "-msse4.1" )/d' \
    -e 's/bb_enable_warnings( clang warnings-as-errors/bb_enable_warnings( clang/' \
    -e 's/bb_enable_warnings( gcc warnings-as-errors/bb_enable_warnings( gcc/' "$JM_DIR/work/CMakeLists.txt"
  # Per-macroblock syntax trace, written to trace_dec.txt in the working directory.
  sed -i.orig -e 's/^\(# define TRACE  *\)0/\11/' "$JM_DIR/work/source/app/ldecod/defines.h"
  grep -q '^# define TRACE  *1' "$JM_DIR/work/source/app/ldecod/defines.h" || die "TRACE patch did not apply"
  grep -q 'msse4.1' "$JM_DIR/work/CMakeLists.txt" && die "-msse4.1 patch did not apply"
  cmake -S "$JM_DIR/work" -B "$JM_DIR/build" -DCMAKE_BUILD_TYPE=Release -DCMAKE_POLICY_VERSION_MINIMUM=3.5 -DCMAKE_C_FLAGS=-fsigned-char \
    > "$JM_DIR/cmake.log" 2>&1 || die "cmake failed, see $JM_DIR/cmake.log"
  cmake --build "$JM_DIR/build" --target ldecod --parallel > "$JM_DIR/build.log" 2>&1 \
    || die "build failed, see $JM_DIR/build.log"
  built="$(find "$JM_DIR/work/bin" -type f -name ldecod -perm -u+x | head -n 1)"
  [[ -n "$built" ]] || die "ldecod binary not found under $JM_DIR/work/bin"
  mkdir -p "$(dirname "$LDECOD")"
  cp "$built" "$LDECOD"
}

# Build ldecod from a pristine copy of the tagged source with the pre-deblocking dump patch applied (no syntax
# trace). Rebuilt when the patch is newer than the binary.
build_predeblock() {
  [[ -x "$LDECOD_PREDEBLOCK" && "$LDECOD_PREDEBLOCK" -nt "$PREDEBLOCK_PATCH" ]] && return 0
  for tool in git cmake cc make patch; do command -v "$tool" >/dev/null 2>&1 || die "$tool not found"; done
  [[ -f "$PREDEBLOCK_PATCH" ]] || die "missing $PREDEBLOCK_PATCH"
  [[ -d "$JM_DIR/src/.git" ]] || build_jm   # fetches the tagged source
  [[ "$(git -C "$JM_DIR/src" rev-parse HEAD)" == "$JM_COMMIT" ]] \
    || die "$JM_TAG is not $JM_COMMIT in $JM_DIR/src"
  rm -rf "$PREDEBLOCK_DIR"
  mkdir -p "$PREDEBLOCK_DIR/work"
  git -C "$JM_DIR/src" archive HEAD | tar -x -C "$PREDEBLOCK_DIR/work"
  sed -i.orig -e '/add_compile_options( "-msse4.1" )/d' \
    -e 's/bb_enable_warnings( clang warnings-as-errors/bb_enable_warnings( clang/' \
    -e 's/bb_enable_warnings( gcc warnings-as-errors/bb_enable_warnings( gcc/' "$PREDEBLOCK_DIR/work/CMakeLists.txt"
  grep -q 'msse4.1' "$PREDEBLOCK_DIR/work/CMakeLists.txt" && die "-msse4.1 patch did not apply"
  ( cd "$PREDEBLOCK_DIR/work" && patch -p1 --quiet < "$PREDEBLOCK_PATCH" ) \
    || die "$PREDEBLOCK_PATCH does not apply to $JM_TAG"
  cmake -S "$PREDEBLOCK_DIR/work" -B "$PREDEBLOCK_DIR/build" -DCMAKE_BUILD_TYPE=Release \
    -DCMAKE_POLICY_VERSION_MINIMUM=3.5 -DCMAKE_C_FLAGS=-fsigned-char > "$PREDEBLOCK_DIR/cmake.log" 2>&1 \
    || die "cmake failed, see $PREDEBLOCK_DIR/cmake.log"
  cmake --build "$PREDEBLOCK_DIR/build" --target ldecod --parallel > "$PREDEBLOCK_DIR/build.log" 2>&1 \
    || die "build failed, see $PREDEBLOCK_DIR/build.log"
  built="$(find "$PREDEBLOCK_DIR/work/bin" -type f -name ldecod -perm -u+x | head -n 1)"
  [[ -n "$built" ]] || die "ldecod binary not found under $PREDEBLOCK_DIR/work/bin"
  cp "$built" "$LDECOD_PREDEBLOCK"
}

# Decode one stream with the patched ldecod in a fresh empty directory and keep its pre-deblocking dump. The
# patched decoder's normal output must still equal the reference YUV, or the patch changed decoding.
predeblock_one() {
  local name="$1" bs="$2" ref="$3" dir="$CORPUS/$1" tmp
  [[ -f "$dir/$bs" ]] || { echo "FAIL $name: no bitstream in $dir" >&2; return 1; }
  [[ -s "$dir/predeblock.yuv" ]] && { echo "have $name"; return 0; }
  tmp="$(mktemp -d "${TMPDIR:-/tmp}/jmpredeblock.XXXXXX")"
  ( cd "$tmp" && WISESIP_PREDEBLOCK_DUMP="$tmp/predeblock.yuv" timeout 900 "$LDECOD_PREDEBLOCK" \
      -i "$dir/$bs" -o "$tmp/out.yuv" > run.log 2>&1 ) \
    || { echo "FAIL $name: ldecod failed (log kept in $tmp/run.log)" >&2; return 1; }
  [[ -s "$tmp/predeblock.yuv" ]] || { echo "FAIL $name: no dump written ($tmp)" >&2; return 1; }
  cmp -s "$tmp/out.yuv" "$dir/$ref" || { echo "FAIL $name: patched JM output differs from the reference ($tmp)" >&2; return 1; }
  mv "$tmp/predeblock.yuv" "$dir/predeblock.yuv"
  echo "dumped $name"
  rm -rf "$tmp"
}

# name|bitstream|reference rows from the manifest. Synthetic streams are skipped: make-synthetic.sh makes their traces.
manifest_rows() {
  awk '
    function flush() { if (name != "" && set != "synthetic") print name "|" bs "|" ref; name = bs = ref = set = "" }
    /^\[\[stream\]\]/ { flush(); next }
    match($0, /^name = "[^"]*"/)      { name = substr($0, 9, RLENGTH - 9) }
    match($0, /^set = "[^"]*"/)       { set = substr($0, 8, RLENGTH - 8) }
    match($0, /^bitstream = "[^"]*"/) { bs = substr($0, 14, RLENGTH - 14) }
    match($0, /^reference = "[^"]*"/) { ref = substr($0, 14, RLENGTH - 14) }
    END { flush() }
  ' "$MANIFEST"
}

# Decode one stream in a fresh empty directory (ldecod reads decoder.cfg from its cwd, so never run it inside
# the extracted zip), keep the trace, and compare JM's output with the reference YUV.
trace_one() {
  local name="$1" bs="$2" ref="$3" dir="$CORPUS/$1" tmp
  if [[ -z "$bs" ]]; then   # bootstrap rows without file names: take them from the extracted zip
    bs="$(cd "$dir" && ls | grep -iE '\.(264|jsv|h264|26l|avc|jvt)$' | head -n 1)"
  fi
  [[ -f "$dir/$bs" ]] || { echo "FAIL $name: no bitstream in $dir" >&2; return 1; }
  [[ -s "$dir/trace_dec.txt" ]] && { echo "have $name"; return 0; }
  tmp="$(mktemp -d "${TMPDIR:-/tmp}/jmtrace.XXXXXX")"
  ( cd "$tmp" && timeout 900 "$LDECOD" -i "$dir/$bs" -o "$tmp/out.yuv" > run.log 2>&1 ) \
    || { echo "FAIL $name: ldecod failed (log kept in $tmp/run.log)" >&2; return 1; }
  [[ -s "$tmp/trace_dec.txt" ]] || { echo "FAIL $name: no trace written ($tmp)" >&2; return 1; }
  mv "$tmp/trace_dec.txt" "$dir/trace_dec.txt"
  local match=none f
  for f in "$dir"/*.yuv "$dir"/*_rec.qcif; do
    [[ -f "$f" ]] || continue
    if cmp -s "$tmp/out.yuv" "$f"; then match="$(basename "$f")"; fi
  done
  echo "traced $name: JM output equals reference: $match"
  rm -rf "$tmp"
}

case "${1:-}" in
  --trace-row) IFS='|' read -r n b r <<<"$2"; trace_one "$n" "$b" "$r"; exit $? ;;
  --predeblock-row) IFS='|' read -r n b r <<<"$2"; predeblock_one "$n" "$b" "$r"; exit $? ;;
  --build-only) build_jm; echo "built $LDECOD"; exit 0 ;;
  --predeblock)
    build_predeblock
    [[ -f "$MANIFEST" ]] || die "missing $MANIFEST"
    export TMPDIR="${TMPDIR:-/tmp}"
    manifest_rows | xargs -n 1 -P "$JOBS" "$SELF" --predeblock-row || { echo "FAIL: a stream did not dump" >&2; exit 1; }
    exit 0 ;;
  "") ;;
  *) echo "usage: $0 [--build-only | --predeblock]" >&2; exit 2 ;;
esac

build_jm
[[ -f "$MANIFEST" ]] || die "missing $MANIFEST"
export TMPDIR="${TMPDIR:-/tmp}"
# xargs exits 123 when any trace failed.
manifest_rows | xargs -n 1 -P "$JOBS" "$SELF" --trace-row || { echo "FAIL: a stream did not trace" >&2; exit 1; }
