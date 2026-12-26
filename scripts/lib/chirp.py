"""A sound that tells its own time, to see how late audio is: the tone rises by 100 Hz each second, from 400 Hz.

Usage: python3 -I chirp.py make <file.wav> <seconds>
       python3 -I chirp.py delay <received.wav> <seconds of the stall>

`make` writes such a sound (8 kHz, mono, 16-bit). `delay` looks at what came back of it in a call whose line was held up
once: how late the sound was before, where the hold-up begins, and that from 2 s after its end all sound is there and at
most 100 ms later than before. Exit 0: so it is, 1: it is not, 2: the file cannot be judged."""
import array
import math
import sys
import wave

RATE, START, RISE = 8000, 400, 100
BLOCK, STEP = 320, 160  # 40 ms, each 20 ms
LATER = 0.1


def make(path, seconds):
    time = (n / RATE for n in range(RATE * seconds))
    turns = (START * t + RISE * t * t / 2 for t in time)
    samples = array.array("h", (round(8000 * math.sin(2 * math.pi * turn)) for turn in turns))
    with wave.open(path, "wb") as f:
        f.setparams((1, 2, RATE, 0, "NONE", ""))
        f.writeframes(samples.tobytes())


def tone(block):
    """The frequency of a block that holds one tone and little else, or None."""
    power = sum(x * x for x in block)
    if power < len(block) * 300 ** 2:
        return None
    turn = None
    # For a tone, x[n-k] + x[n+k] = 2 cos(k w) x[n]. The longer the lag k, the finer w is, but only up to whole turns.
    for lag in (1, 4, 16):
        middle = block[lag:-lag]
        both = [a + b for a, b in zip(block, block[2 * lag:])]
        square = sum(x * x for x in middle)
        c = sum(a * b for a, b in zip(both, middle)) / (2 * square)
        rest = sum((a - 2 * c * b) ** 2 for a, b in zip(both, middle))
        if abs(c) >= 1 or rest > 0.1 * square:
            return None
        angle = math.acos(c)
        if turn is not None:
            near = lag * turn
            whole = 2 * math.pi * round(near / (2 * math.pi))
            angle = min((whole + angle, whole - angle), key=lambda a: abs(a - near))
            if abs(math.sin(near)) < 0.2:
                continue  # here the cosine hardly tells one angle from the next
        turn = angle / lag
    return turn * RATE / (2 * math.pi)


def delays(path):
    """(when, how late) each block with the sound is, in seconds."""
    with wave.open(path) as f:
        if (f.getnchannels(), f.getsampwidth(), f.getframerate()) != (1, 2, RATE):
            raise ValueError("not mono 16-bit at 8 kHz")
        samples = array.array("h", f.readframes(f.getnframes()))
    found = []
    for start in range(0, len(samples) - BLOCK + 1, STEP):
        hz = tone(samples[start:start + BLOCK])
        when = (start + BLOCK / 2) / RATE
        if hz is not None and 0 <= when - (hz - START) / RISE < 10:
            found.append((when, when - (hz - START) / RISE))
    return found, len(samples) / RATE


def check(path, stall):
    found, length = delays(path)
    gap = max(range(1, len(found)), key=lambda i: found[i][0] - found[i - 1][0], default=0)
    if gap < 1 or found[gap][0] - found[gap - 1][0] < stall / 2:
        return 2, f"no gap of a stall in {len(found)} blocks of sound in {length:.1f} s"
    begins = found[gap - 1][0]
    before = sorted(late for when, late in found if begins - 4 < when < begins - 0.2)
    if len(before) < 150:
        return 2, f"only {len(before)} blocks of sound in the 4 s before the stall at {begins:.1f} s"
    usual = before[len(before) // 2]
    back = begins + stall + 2
    if length < back + 5:
        return 2, f"the sound ends at {length:.1f} s, less than 5 s after {back:.1f} s"
    after = [late - usual for when, late in found if when >= back]
    share = 100 * len(after) * STEP / RATE / (length - back)
    late = sorted(after)
    settled = next((w for i, (w, l) in enumerate(found) if i >= gap and all(m - usual <= LATER for _, m in found[i:])), None)
    said = (f"{1000 * usual:.0f} ms late before a stall of {stall:.1f} s at {begins:.1f} s; sound again from {found[gap][0]:.1f} s, "
            + (f"in time from {settled:.1f} s" if settled is not None else "never in time") +
            f"; from {back:.1f} s on, {share:.0f} % of the sound is there" + (f", at most {1000 * late[-1]:.0f} ms later" if late else ""))
    if share < 90:
        return 1, "sound is missing after the stall: " + said
    if late[-1] > LATER:
        return 1, "the sound stays late after the stall: " + said
    return 0, said


if sys.argv[1] == "make":
    make(sys.argv[2], int(sys.argv[3]))
else:
    try:
        code, said = check(sys.argv[2], float(sys.argv[3]))
    except (ValueError, EOFError, OSError, wave.Error) as e:
        code, said = 2, f"{sys.argv[2]}: {e}"
    print(said)
    sys.exit(code)
