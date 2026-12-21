#!/usr/bin/env bash
# Writes G.711 test vectors into .cache/g711/ with the ffmpeg CLI (a dev-only oracle, never
# linked): for each law, the decoding of all 256 codes and the encoding of all 65,536 16-bit
# sample values. Usage: scripts/audio/make-g711-vectors.sh
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
OUT="$ROOT_DIR/.cache/g711"
command -v ffmpeg >/dev/null 2>&1 || { echo "ffmpeg is not installed" >&2; exit 2; }
command -v python3 >/dev/null 2>&1 || { echo "python3 is not installed" >&2; exit 2; }
mkdir -p "$OUT"

# Inputs: every code 0..255, and every sample -32768..32767 as little-endian 16-bit.
python3 - "$OUT" <<'PY'
import struct, sys
out = sys.argv[1]
open(f"{out}/codes.raw", "wb").write(bytes(range(256)))
open(f"{out}/samples.s16le", "wb").write(b"".join(struct.pack("<h", v) for v in range(-32768, 32768)))
PY

for law in mulaw alaw; do
  ffmpeg -nostdin -loglevel error -y -f "$law" -ar 8000 -ac 1 -i "$OUT/codes.raw" \
    -f s16le -c:a pcm_s16le "$OUT/${law}_decode.s16le"
  ffmpeg -nostdin -loglevel error -y -f s16le -ar 8000 -ac 1 -i "$OUT/samples.s16le" \
    -f "$law" -c:a "pcm_$law" "$OUT/${law}_encode.raw"
  [[ $(wc -c <"$OUT/${law}_decode.s16le") -eq 512 ]] || { echo "$law: decode output is not 512 bytes" >&2; exit 1; }
  [[ $(wc -c <"$OUT/${law}_encode.raw") -eq 65536 ]] || { echo "$law: encode output is not 65536 bytes" >&2; exit 1; }
done
echo "G.711 vectors written to $OUT"
