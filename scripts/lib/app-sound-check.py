"""Whether the Kotlin sample got sound again after each change of its network.
Usage: app-sound-check.py <its log, with `logcat -v epoch`> <seconds allowed> <the emulator's time of a change>...
The sample says every second how many blocks that are not silent it has played (audio_frames). After each change there must be a
line, in the time allowed, from which on every line but one in five has more of them than the one before, until the next change, and it must be
the same call. Exit 0 and the times: so. 1: not so."""
import re
import sys

log, limit, *changes = sys.argv[1:]
changes = [float(c) for c in changes]
lines = [(float(m[1]), int(m[2])) for m in re.finditer(r"^\s*(\d+\.\d+) .*QUICKSTART_CALL .*audio_frames=(\d+)", open(log, errors="replace").read(), re.M)]
if any(b[1] < a[1] for a, b in zip(lines, lines[1:])):
    sys.exit("the count went back: that is another call")
took = []
for change, until in zip(changes, changes[1:] + [float("inf")]):
    ours = [line for line in lines if change <= line[0] < until]
    steps = [(b[0], b[1] - a[1] > 10) for a, b in zip(ours, ours[1:])]
    if len(steps) < 5:
        sys.exit(f"only {len(ours)} lines after the change")
    # The first line may still count sound from before the change.
    back = next((n for n in range(1, len(steps) - 3) if steps[n][1] and sum(s[1] for s in steps[n:]) >= 0.8 * len(steps[n:])), None)
    if back is None:
        sys.exit("no lasting sound after the change")
    # Without a pause that the lines show, it was back at once.
    silent = [at for at, grew in steps[:back] if not grew]
    took.append(steps[back][0] - change if silent else 0.0)
print("sound in the app again after " + " and ".join(f"{t:.1f} s" for t in took))
sys.exit(any(t > float(limit) for t in took))
