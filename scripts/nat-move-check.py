"""Checks calls that moved to another network, by what each program printed and what Asterisk logged.
Usage: nat-move-check.py <capture taken at the clients> <directory> <asterisk.log> <audio|video> <first user> <the client's address as Asterisk sees it>...
The directory has <user>.out of ten programs: those of the first five users made their call, those of the others took one. The
addresses are those of the first network and of each one after it. The log has every message (`pjsip set logger on`).
Exit 0: in every call and after every move the sound was back within 5 s of the signal, over a re-INVITE of the same call from the
new address with new ICE credentials and new ports; every phone was registered again, took a call after that and never stopped
by itself. With `video`: pictures came back too, within 5 s in every call, and no DTLS handshake followed a move, so the keys are
the same; there those that made the calls were told of the first move well after the others. 1: not so. 2: the files do not show the calls."""
import importlib.util
import os
import re
import sys

LIMIT = 5.0
capture, folder, log, kind, first, *addresses = sys.argv[1:]
moves = len(addresses) - 1


def unusable(why):
    print(f"cannot tell: {why}")
    sys.exit(2)


def messages():
    """Of each message: whether Asterisk got it, the address at the other end, the first line, the headers and the body."""
    text = re.sub(r"\x1b\[[0-9;]*m", "", open(log, errors="replace").read()).replace("\r", "")
    head = re.compile(r"^<--- (Received|Transmitting) SIP (?:request|response) \(\d+ bytes\) (?:from|to) \w+:([\d.]+):\d+ --->$", re.M)
    found = list(head.finditer(text))
    for here, after in zip(found, found[1:] + [None]):
        lines = text[here.end():after.start() if after else len(text)].strip("\n").split("\n")
        # Over TCP, messages that came together are logged as one.
        starts = [n for n, line in enumerate(lines) if re.match(r"[A-Z]+ sips?:\S+ SIP/2\.0$|SIP/2\.0 \d{3} ", line)]
        for start, until in zip(starts, starts[1:] + [len(lines)]):
            one = lines[start:until]
            end = one.index("") if "" in one else len(one)
            headers = {}
            for line in one[1:end]:
                name, _, value = line.partition(":")
                headers.setdefault(name.lower(), value.strip())
            yield here[1] == "Received", here[2], one[0], headers, one[end + 1:]


def description(body):
    """What must not stay the same: the credentials, and the ports of the candidates by which they are known here."""
    some = lambda pattern: {m[1] for line in body if (m := re.match(pattern, line))}
    ports = {m[1] + " " + m[2] for line in body if (m := re.match(r"a=candidate:\S+ \d+ \S+ \d+ (\S+) (\d+) typ host", line))}
    return some(r"a=ice-ufrag:(.*)"), some(r"a=ice-pwd:(.*)"), ports


def printed(user):
    lines = (line.rstrip("\n").partition(" ") for line in open(f"{folder}/{user}.out"))
    return [(float(when), text) for when, _, text in lines]


every = list(messages())
if not every:
    unusable("no message in Asterisk's log")
bad, delays, pictures, moving, first_told, first_seen = [], [], [], [], [], []
for number in range(10):
    user = str(int(first) + number)
    wrong = lambda why: bad.append(f"{user}: {why}")
    told = printed(user)
    signals = [when for when, text in told if text == "ANOTHER NETWORK ok"]
    if len(signals) != moves:
        unusable(f"{user} was told of {len(signals)} networks, not of {moves}")
    first_told.append(signals[0])
    ends = [when for when, text in told if text.startswith("ENDED ")]
    if len(ends) != 2 or len([1 for _, text in told if text == "ANSWERED"]) != 2:
        wrong("not two calls: " + ", ".join(text for _, text in told if text[:5] in ("ENDED", "ANSWE", "NOT R", "STOPP")))
        continue
    moving.append((signals[0], ends[0]))
    if any(text == "STOPPED" and when < ends[1] or text.startswith("NOT REGISTERED") for when, text in told):
        wrong("the phone stopped by itself")
    for since, until in zip(signals, signals[1:] + [ends[0]]):
        sound = [when - since for when, text in told if since < when < until and text == "SOUND"]
        if not sound or sound[0] > LIMIT:
            wrong(f"the sound came back after {sound[0]:.1f} s" if sound else "the sound did not come back")
        else:
            delays.append(sound[0])
        if not any(since < when < until and text == "REGISTERED" for when, text in told):
            wrong("it was not registered again")
        seen = [int(text.split()[1]) for when, text in told if since < when < until and text.startswith("PICTURES ")]
        pictures.append(max(seen, default=0))
        shown = [when - since for when, text in told if since < when < until and text.startswith("PICTURES ")]
        if kind == "video" and (not shown or shown[0] > LIMIT):
            wrong(f"the first picture came after {shown[0]:.1f} s" if shown else "no picture came back")
        first_seen += shown[:1]
    if not any(ends[0] < when < ends[1] and text == "SOUND" for when, text in told):
        wrong("no sound in the call after the moves")

    # Its first call, as Asterisk saw it: the descriptions of the client, with where each came from.
    ours = f"<sip:{user}@"
    own, ids = [], []
    for received, at, start, headers, body in every:
        if ours in headers.get("from", "") + headers.get("to", "") and "INVITE" in headers.get("cseq", ""):
            # Of a call between two of them each has its own with Asterisk: the one it made, or the one it was called in.
            if headers["call-id"] not in ids and start.startswith("INVITE ") and received == (number < 5):
                ids.append(headers["call-id"])
            if ids and headers["call-id"] == ids[0] and received and body and any(line.startswith("m=") for line in body):
                # 401 makes a client send its first INVITE again, with the same description.
                if not own or description(body) != own[-1][1]:
                    own.append((at, description(body), headers["cseq"], start))
    if len(own) != 1 + moves:
        wrong(f"{len(own)} descriptions in the call, not {1 + moves}")
        continue
    if [at for at, *_ in own] != addresses:
        wrong(f"its descriptions came from {[at for at, *_ in own]}")
    for (_, before, _, _), (_, after, cseq, start) in zip(own, own[1:]):
        if not start.startswith("INVITE "):
            wrong(f"it moved with {start}")
        if any(not new or old & new for old, new in zip(before, after)):
            wrong("a credential or an address of the network before was named again")
        if not any(not received and start.startswith("SIP/2.0 200") and headers.get("cseq") == cseq and headers["call-id"] == ids[0]
                   for received, _, start, headers, _ in every):
            wrong("Asterisk did not agree to the move")
if delays:
    print(f"{len(delays)} of {10 * moves} times the sound was back, {min(delays):.2f} to {max(delays):.2f} s after the signal")
if kind == "video":
    # So that a phone is there while Asterisk has nothing for it: that must not make it begin a handshake.
    if min(first_told[:5]) - max(first_told[5:]) < 0.5:
        unusable("in the first move those that made the calls were not told well after the others")
    print(f"pictures after a move: {min(pictures, default=0)} at least, the first after {max(first_seen, default=0):.2f} s at most")
    if min(pictures, default=0) < 30:
        bad.append("too few pictures after a move")
    spec = importlib.util.spec_from_file_location("captures", os.path.join(os.path.dirname(__file__), "nat-capture-check.py"))
    captures = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(captures)
    # A handshake record of DTLS: 22, and then the version. The next calls begin when the first of these is over.
    shakes = [time for time, _, _, data in captures.udp_packets(capture, whole=True) if data[:2] == b"\x16\xfe"]
    since, until = min((s for s, _ in moving), default=0), min((e for _, e in moving), default=0)
    before, after = sum(t < since for t in shakes), sum(since <= t < until for t in shakes)
    print(f"DTLS handshake packets: {before} before the first move, {after} in the calls after it")
    if not before or after:
        bad.append("a DTLS handshake after a move, or none before it")
print("\n".join(bad) if bad else "every phone was registered again each time, and took a call after the moves")
sys.exit(bool(bad))
