"""The share, in whole percent, of a mono 16-bit WAV file's 20 ms blocks that hold a tone of one frequency: not silent, and
at least 80 % of the block's power is at it.
Usage: tone-share.py <file.wav> <hz> [<last> <least>]. The first second is skipped; a file with less than 5 s after it is
an error. With <last>, only that many seconds at the end count, and a file of less than <least> seconds is an error."""
import array
import math
import sys
import wave

with wave.open(sys.argv[1]) as f:
    if f.getnchannels() != 1 or f.getsampwidth() != 2:
        sys.exit("not mono 16-bit")
    rate = f.getframerate()
    samples = array.array("h", f.readframes(f.getnframes()))[rate:]
hz = float(sys.argv[2])
if len(sys.argv) > 3:
    last, least = map(int, sys.argv[3:5])
    if len(samples) < (least - 1) * rate:
        sys.exit(f"it lasts only {len(samples) / rate + 1:.0f} s")
    samples = samples[-last * rate:]
if len(samples) < 5 * rate:
    sys.exit(f"only {len(samples) / rate:.1f} s after the first second")
size = rate // 50
turn = [2 * math.pi * hz * n / rate for n in range(size)]
blocks = held = 0
for start in range(0, len(samples) - size + 1, size):
    block = samples[start:start + size]
    re = sum(x * math.cos(t) for x, t in zip(block, turn))
    im = sum(x * math.sin(t) for x, t in zip(block, turn))
    power = sum(x * x for x in block)
    blocks += 1
    held += power > size * 100 ** 2 and 2 * (re * re + im * im) / size > 0.8 * power
print(100 * held // blocks)
