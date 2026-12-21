#!/usr/bin/env bash
# Make the synthetic H.264 coverage streams (M3 slice H11) with the JM encoder, and check each one.
#
# For every scripts/h264/synthetic/<name>.cfg: generate a deterministic source sequence, encode it with the
# patched JM lencod (build-lencod.sh), decode the bitstream with JM ldecod (that YUV is the reference and its
# trace_dec.txt is what the feature test reads), require the decoder output to equal the encoder's own
# reconstruction, and require ffmpeg (CLI only, dev-only oracle) to decode the bitstream to the same bytes.
# Outputs go to .cache/h264-conformance/<name>/{<name>.264,<name>.yuv,trace_dec.txt} (gitignored). The CRC32 of
# each bitstream must equal the crc32 in the manifest crates/wisesip-h264/tests/conformance/streams.toml, so a
# change in the encoder, patch or config is noticed.
#
# Usage: make-synthetic.sh [--print-manifest]
#   (default)         generate and verify against the manifest
#   --print-manifest  generate, then print [[stream]] blocks (set synthetic) for the manifest instead of comparing
# Exit: 0 ok, 1 a stream failed a check, 2 setup error.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
SCRIPTS="$ROOT_DIR/scripts/h264"
MANIFEST="$ROOT_DIR/crates/wisesip-h264/tests/conformance/streams.toml"
CACHE="$ROOT_DIR/.cache/h264-conformance"
SOURCES="$ROOT_DIR/.cache/h264-synthetic-sources"
LDECOD="$ROOT_DIR/.cache/jm/work/bin/umake/ldecod"

die() { echo "SETUP ERROR: $*" >&2; exit 2; }

print_manifest=0
case "${1:-}" in
  "") ;;
  --print-manifest) print_manifest=1 ;;
  *) echo "usage: $0 [--print-manifest]" >&2; exit 2 ;;
esac

command -v python3 >/dev/null 2>&1 || die "python3 not found"
FFMPEG="$(command -v ffmpeg || true)"
[[ -z "$FFMPEG" && -x /opt/homebrew/bin/ffmpeg ]] && FFMPEG=/opt/homebrew/bin/ffmpeg
[[ -n "$FFMPEG" ]] || die "ffmpeg not found (dev-only oracle, CLI use only)"
"$SCRIPTS/build-jm.sh" --build-only >/dev/null
[[ -x "$LDECOD" ]] || die "ldecod missing at $LDECOD"
LENCOD="$("$SCRIPTS/build-lencod.sh")"
[[ -x "$LENCOD" ]] || die "lencod missing at $LENCOD"
mkdir -p "$CACHE" "$SOURCES"

file_crc32() {
  python3 -I -c 'import sys, zlib
crc = 0
with open(sys.argv[1], "rb") as f:
    for chunk in iter(lambda: f.read(1 << 20), b""):
        crc = zlib.crc32(chunk, crc)
print("%08X" % (crc & 0xFFFFFFFF))' "$1"
}

manifest_crc() {
  awk -v want="$1" '
    /^\[\[stream\]\]/ { name = "" }
    match($0, /^name = "[^"]*"/)  { name = substr($0, 9, RLENGTH - 9) }
    match($0, /^crc32 = "[^"]*"/) { if (name == want) print substr($0, 10, RLENGTH - 10) }
  ' "$MANIFEST"
}

failed=0
count=0
shopt -s nullglob
for cfg in "$SCRIPTS"/synthetic/*.cfg; do
  name="$(basename "$cfg" .cfg)"
  count=$((count + 1))
  read -r w h n noise < <(sed -n 's/^# synthetic-source: *//p' "$cfg" | head -n 1)
  [[ -n "${noise:-}" ]] || { echo "FAIL $name: no '# synthetic-source: W H FRAMES NOISE' line in $cfg" >&2; failed=1; continue; }
  source_yuv="$SOURCES/${w}x${h}x${n}n${noise}.yuv"
  if [[ ! -s "$source_yuv" ]]; then
    python3 -I "$SCRIPTS/synthetic-source.py" "$w" "$h" "$n" "$source_yuv.part" "$noise"
    mv "$source_yuv.part" "$source_yuv"
  fi
  tmp="$(mktemp -d "${TMPDIR:-/tmp}/synth.XXXXXX")"
  mkdir "$tmp/enc" "$tmp/dec" "$tmp/ff"
  cp "$cfg" "$tmp/enc/encoder.cfg"
  ln -s "$source_yuv" "$tmp/enc/source.yuv"
  # lencod exits non-zero because its optional leaky-bucket file is absent; judge it by its outputs instead.
  ( cd "$tmp/enc" && timeout 900 "$LENCOD" -d encoder.cfg > enc.log 2>&1 ) || true
  if [[ ! -s "$tmp/enc/stream.264" || ! -s "$tmp/enc/recon.yuv" ]]; then
    echo "FAIL $name: lencod produced no stream (log kept in $tmp/enc/enc.log)" >&2; failed=1; continue
  fi
  if ! ( cd "$tmp/dec" && timeout 900 "$LDECOD" -i "$tmp/enc/stream.264" -o "$tmp/dec/out.yuv" > dec.log 2>&1 ) \
     || [[ ! -s "$tmp/dec/trace_dec.txt" ]]; then
    echo "FAIL $name: ldecod failed (log kept in $tmp/dec/dec.log)" >&2; failed=1; continue
  fi
  if ! cmp -s "$tmp/dec/out.yuv" "$tmp/enc/recon.yuv"; then
    echo "FAIL $name: JM decoder output differs from the JM encoder reconstruction ($tmp)" >&2; failed=1; continue
  fi
  if ! "$FFMPEG" -v error -y -i "$tmp/enc/stream.264" -f rawvideo -pix_fmt yuv420p "$tmp/ff/out.yuv" 2> "$tmp/ff/ffmpeg.log" \
     || ! cmp -s "$tmp/ff/out.yuv" "$tmp/dec/out.yuv"; then
    echo "FAIL $name: ffmpeg output differs from JM decoder output ($tmp)" >&2; failed=1; continue
  fi
  crc="$(file_crc32 "$tmp/enc/stream.264")"
  if [[ $print_manifest -eq 0 ]]; then
    want="$(manifest_crc "$name")"
    if [[ -z "$want" ]]; then
      echo "FAIL $name: not in the manifest (run with --print-manifest)" >&2; failed=1; continue
    elif [[ "$want" != "$crc" ]]; then
      echo "FAIL $name: bitstream crc32 $crc, manifest says $want (encoder, patch or config changed; use --print-manifest)" >&2
      failed=1; continue
    fi
  else
    printf '[[stream]]\nname = "%s"\nset = "synthetic"\ncrc32 = "%s"\nbitstream = "%s.264"\nreference = "%s.yuv"\n\n' \
      "$name" "$crc" "$name" "$name"
  fi
  dir="$CACHE/$name"
  rm -rf "$dir.part"; mkdir -p "$dir.part"
  cp "$tmp/enc/stream.264" "$dir.part/$name.264"
  cp "$tmp/dec/out.yuv" "$dir.part/$name.yuv"
  cp "$tmp/dec/trace_dec.txt" "$dir.part/trace_dec.txt"
  rm -rf "$dir"; mv "$dir.part" "$dir"
  rm -rf "$tmp"
  echo "made $name (crc32 $crc)" >&2
done

[[ $count -gt 0 ]] || die "no configs in $SCRIPTS/synthetic"
if [[ $failed -ne 0 ]]; then
  echo "FAIL: a synthetic stream did not pass its checks" >&2
  exit 1
fi
[[ -d "$CACHE/synth_640x480" ]] && ln -sfn synth_640x480 "$CACHE/synthetic_640x480"
echo "OK: $count synthetic streams made in $CACHE" >&2
