"""Checks what Asterisk logged of calls through ICE that the clients held once and resumed.
Usage: pbx-hold-check.py <log> <calls we made> <calls Asterisk made> <the clients' address as Asterisk sees it> [streams]
Each call has that many streams, or one.
The log is `docker logs -t` of a PBX with `pjsip set logger on` and debug 5 of res_rtp_asterisk.so.
Exit 0: every re-INVITE of a client has the form of RFC 8839 §4.4.1.2.2 with the credentials of its first description, and
each start of ICE at Asterisk was completed. 1: not so. 2: the log does not show the calls."""
import collections
import datetime
import re
import sys

LIMIT = 5.0  # Asterisk gives up on a nomination after 10 s


def unusable(why):
    print(f"cannot tell: {why}")
    sys.exit(2)


def lines_of(path):
    with open(path, errors="replace") as f:
        for line in f:
            stamp, _, text = line.rstrip("\r\n").partition(" ")
            when = datetime.datetime.fromisoformat(re.sub(r"(\.\d{6})\d*Z$", r"\1+00:00", stamp)).timestamp()
            yield when, re.sub(r"\x1b\[[0-9;]*m", "", text)


Message = collections.namedtuple("Message", "received start headers body")


def messages(lines):
    head = re.compile(r"<--- (Received|Transmitting) SIP (?:request|response) \(\d+ bytes\) ")
    found, current = [], None
    for _, text in lines:
        if match := head.match(text):
            current = (match[1] == "Received", [])
            found.append(current)
        elif current and text.startswith(("[", " ", "<---")):
            current = None
        elif current:
            current[1].append(text)
    for received, text in found:
        if not text:
            continue
        end = text.index("") if "" in text else len(text)
        headers = {name.lower(): value.strip() for name, _, value in (line.partition(":") for line in text[1:end])}
        yield Message(received, text[0], headers, [line for line in text[end + 1:] if line])


def described(message, streams):
    """The parts of a description that ICE is about, of each stream."""
    starts = [n for n, line in enumerate(message.body) if line.startswith("m=")]
    if len(starts) != streams:
        unusable(f"not {streams} of {len(starts)} streams in {message.start}")
    ends = starts[1:] + [len(message.body)]
    return [stream(message.body[:starts[0]], message.body[start:end]) for start, end in zip(starts, ends)]


def stream(session, body):
    values = lambda name: [line[len(name) + 3:] for line in body if line.startswith(f"a={name}:")]
    address = [line.split()[-1] for line in session + body if line.startswith("c=")]
    return {
        "credentials": (values("ice-ufrag"), values("ice-pwd")),
        "candidates": [(line.split()[1], line.split()[4], int(line.split()[5])) for line in values("candidate")],
        "remote": values("remote-candidates"),
        "at": (address[-1], int(body[0].split()[1])),
        "mux": "a=rtcp-mux" in body,
        "way": next((line[2:] for line in body if line in ("a=sendonly", "a=inactive", "a=recvonly")), "sendrecv"),
    }


def check(first, far, again, we_called, outside, forms):
    """What is wrong with the re-INVITEs of a client, for one stream."""
    wrong = []
    ways = [offer["way"] for offer in again]
    if [way for n, way in enumerate(ways) if way != ways[n - 1] or not n] != ["sendonly", "sendrecv"]:
        wrong.append(f"held and resumed as {ways}")
    for number, offer in enumerate(again):
        faults = []
        if offer["credentials"] != first["credentials"] or not all(first["credentials"]):
            faults.append("other credentials than the first description")
        if not offer["mux"] or [component for component, *_ in offer["candidates"]] != ["1"]:
            faults.append(f"not one candidate for the one component: {offer['candidates']}")
        elif offer["candidates"][0][1:] != offer["at"]:
            faults.append(f"the candidate {offer['candidates'][0]} is not at {offer['at']}")
        if offer["at"][0] != outside:
            faults.append(f"it names {offer['at'][0]}")
        # The controlling side names the far end's address too. That is who called; but Asterisk takes the other role when
        # it starts ICE again, and one of the two then has to change.
        # On a pair of IPv6 that is not the address of Asterisk's description, but one of its candidates.
        remote = [[f"1 {far['at'][0]} {far['at'][1]}"]]
        if ":" in outside and ":" not in far["at"][0]:
            remote = [[f"1 {host} {port}"] for _, host, port in far["candidates"] if ":" in host]
        if offer["remote"] not in (remote if we_called else [[], *remote] if number else [[]]):
            faults.append(f"remote-candidates {offer['remote']}, and Asterisk is at {remote}")
        wrong += faults
        forms["bad" if faults else "good"] += 1
    return wrong


def main():
    path, made, taken, outside = sys.argv[1], int(sys.argv[2]), int(sys.argv[3]), sys.argv[4]
    streams = int(sys.argv[5]) if len(sys.argv) > 5 else 1
    lines = list(lines_of(path))
    wrong, calls = [], collections.OrderedDict()
    for message in messages(lines):
        if "INVITE" in message.headers.get("cseq", "") and message.body:
            calls.setdefault(message.headers["call-id"], []).append(message)
    counts, forms = collections.Counter(), collections.Counter()
    wanted = 0
    for call, said in calls.items():
        ours = [message for message in said if message.received]
        theirs = [message for message in said if not message.received]
        if not ours or not theirs:
            unusable(f"call {call} was not answered")
        we_called = said[0].received
        counts[we_called] += 1
        again = {message.headers["cseq"]: described(message, streams) for message in ours[1:]
                 if message.start.startswith("INVITE ") and ";tag=" in message.headers["to"]}
        # One that Asterisk wants with authentication comes twice, the second time under a number of its own.
        for n, (first, far) in enumerate(zip(described(ours[0], streams), described(theirs[0], streams))):
            # Without IPv6 it cannot start with a client that names nothing else, and only answers that one's checks.
            hosts = [host for _, host, _ in first["candidates"]]
            wanted += 1 if ":" not in far["at"][0] and all(":" in host for host in hosts) else 2
            faulty = check(first, far, [offer[n] for offer in again.values()], we_called, outside, forms)
            wrong += [f"{call}, stream {n + 1}: {fault}" for fault in faulty]
    if counts[True] != made or counts[False] != taken:
        unusable(f"{counts[True]} calls to Asterisk and {counts[False]} of its own, not {made} and {taken}")

    running, starts, slowest = {}, 0, 0.0
    for when, text in lines:
        event = re.search(r"\((0x[0-9a-f]+)\) ICE (successfully created checklist|complete, start media)", text)
        if not event:
            continue
        if event[2].startswith("complete"):
            if (began := running.pop(event[1], None)) is None:
                continue
            slowest = max(slowest, when - began)
            if when - began > LIMIT:
                wrong.append(f"ICE {event[1]} completed only {when - began:.1f} s after its start")
        else:
            starts += 1
            if event[1] in running:
                wrong.append(f"ICE {event[1]} started again and was not completed before")
            running[event[1]] = when
    wrong += [f"ICE {name} was never completed" for name in running]
    if starts < wanted:
        wrong.append(f"only {starts} starts of ICE in {len(calls)} calls, not {wanted}")
    print(f"{forms['good']} of {sum(forms.values())} streams in re-INVITEs have the form and the first credentials; "
          f"{starts} starts of ICE at Asterisk, {starts - len(running)} completed, the slowest after {slowest:.1f} s")
    for line in wrong[:12]:
        print(f"  {line}")
    sys.exit(1 if wrong else 0)


main()
