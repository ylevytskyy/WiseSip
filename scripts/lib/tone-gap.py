"""The longest time, in seconds, that a mono 16-bit WAV file goes without a tone of one frequency, after the tone began.
Usage: tone-gap.py <file.wav> <hz>. Counted in 20 ms blocks; a block holds the tone as in tone-share.py. The end of the file ends
a gap too. A file without the tone is an error."""
import array
import math
import sys
import wave

with wave.open(sys.argv[1]) as f:
    if f.getnchannels() != 1 or f.getsampwidth() != 2:
        sys.exit("not mono 16-bit")
    rate = f.getframerate()
    samples = array.array("h", f.readframes(f.getnframes()))
size = rate // 50
turn = [2 * math.pi * float(sys.argv[2]) * n / rate for n in range(size)]
longest = gap = 0
began = False
for start in range(0, len(samples) - size + 1, size):
    block = samples[start:start + size]
    re = sum(x * math.cos(t) for x, t in zip(block, turn))
    im = sum(x * math.sin(t) for x, t in zip(block, turn))
    power = sum(x * x for x in block)
    if power > size * 100 ** 2 and 2 * (re * re + im * im) / size > 0.8 * power:
        began, gap = True, 0
    elif began:
        gap += 1
        longest = max(longest, gap)
if not began:
    sys.exit("the tone is not there")
print(f"{longest / 50:.1f}")
