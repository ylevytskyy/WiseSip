"""When a tone is back in a call's recording after a hold.
Usage: tone-back.py <file.wav> <hz> <output>
The output is the CLI's, each line behind the time; the recording begins with ANSWERED. Back is the tone with the first
200 ms full of it after RESUMED. Prints that delay. Exit 1: later than 2 s, or there is a whole second without it later on,
or less than 3 s follow. A share of the sound is no measure here: on a busy machine each call has gaps, on hold or not."""
import array
import math
import sys
import wave

with wave.open(sys.argv[1]) as f:
    if f.getnchannels() != 1 or f.getsampwidth() != 2:
        sys.exit("not mono 16-bit")
    rate = f.getframerate()
    samples = array.array("h", f.readframes(f.getnframes()))
said = {}
for line in open(sys.argv[3]):
    time, _, rest = line.partition(" ")
    said.setdefault(rest.split(" ")[0].strip(), float(time))
if "ANSWERED" not in said or "RESUMED" not in said:
    sys.exit("the call was not answered, held and resumed")
size, hz = rate // 50, float(sys.argv[2])
turn = [2 * math.pi * hz * n / rate for n in range(size)]
resumed, tone = int((said["RESUMED"] - said["ANSWERED"]) * 50), []
for start in range(resumed * size, len(samples) - size + 1, size):
    block = samples[start:start + size]
    re = sum(x * math.cos(t) for x, t in zip(block, turn))
    im = sum(x * math.sin(t) for x, t in zip(block, turn))
    power = sum(x * x for x in block)
    tone.append(power > size * 100 ** 2 and 2 * (re * re + im * im) / size > 0.8 * power)
back = next((n for n in range(len(tone) - 9) if all(tone[n:n + 10])), None)
if back is None:
    sys.exit("the tone never came back")
rest = tone[back:]
gap = max(map(len, "".join("#" if held else " " for held in rest).split("#")))
print(f"{back / 50:.2f}")
if back > 100:
    sys.exit(f"it came back only after {back / 50:.1f} s")
if gap >= 50:
    sys.exit(f"it was gone again for {gap / 50:.1f} s")
if len(rest) < 150:
    sys.exit(f"only {len(rest) / 50:.1f} s follow")
