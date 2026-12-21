# Conformance suite

Every Platform SDK (Swift, Kotlin, C#, Python) and the C ABI itself play the same scenarios, using their public API only. A scenario is one JSON file in `scenarios/`; one behaviour each. The reference runner is `crates/wisesip-abi/tests/conformance.rs`, which plays them through the exported C functions.

## Servers and inputs

- `wisesip-testproxy` (a registrar and proxy binary made from the in-test proxy) runs anywhere with no Docker and is the hermetic server (kind `testproxy`). The Docker Asterisk (`scripts/run-pbx.sh`, kind `pbx`) is the second server. A scenario lists the servers it holds on in `"servers"`.
- A runner reads `WISESIP_TEST_SERVER` (`host:port`), `WISESIP_TEST_SERVER_KIND` (`testproxy` or `pbx`) and `WISESIP_TEST_USERS` (2 to 4 `user:password` pairs, comma-separated, for phones `a`, `b`, `c`, `d` in that order). The inputs of every phone are the tone and the synthetic camera. A runner that has no Bridge reads the first two pairs only, so a longer list does not change scenarios 01–13. A runner that has the Bridge fails the run, before anything is played, when the list holds fewer than 2 or more than 4 pairs, or a pair that is not `user:password`.
- The reference runner, with no `WISESIP_TEST_SERVER`, starts a test proxy itself with users `2001` to `2004`.

## The format

`{"name", "servers": [...], "steps": [...]}`. A step is one of:

- `{"do": "start", "phone": "a"}`; with `"account": "refused"` it registers user `9999` with password `wrong`.
- `{"do": "dial", "phone": "a", "to": "b" | "target": "1999", "video": true}`.
- `{"do": "answer" | "decline" | "hang_up" | "hold" | "resume", "phone": "b"}`; `answer` takes `"video"`. `video` is false when it is left out of `dial` and of `answer`.
- `{"do": "dtmf", "phone": "a", "digits": "12#"}`, `{"do": "mute" | "camera", "phone": "a", "on": true}`, `{"do": "stop", "phone": "a"}`, `{"do": "wait", "ms": 500}`.
- Any `do` except `wait` may carry `"error": "<command error>"`: the command must be refused with exactly that error. Without it the command must be accepted. A `wait` cannot be refused, so `"error"` on it is an unknown field.
- `{"expect": "registration", "phone": "a", "state": "registered"}`.
- `{"expect": "call", "phone": "b", "state": "incoming"}` with optional `"video"`, `"held"`, `"remote_held"`, and for `ended` `"end": ["declined", "busy"]` (any one of the list). `end` is a list, even for one end (a bare string is an error), or, where the two servers give different ends, an object with one list per server kind: `"end": {"testproxy": ["declined"], "pbx": ["rejected"]}`.
  - A list holds on every server. An object holds the list of the runner's `WISESIP_TEST_SERVER_KIND` (the call's end must be one of that list) and no other.
  - A scenario is refused, as a FAIL naming the step and the cause, on every server kind (before anything is played, also when its `servers` skips the run's kind), when: the object has no list for a kind its `"servers"` names; a key of the object is not a server kind (`testproxy`, `pbx`); a kind is named twice; a value is not a list; or a list holds a name that is not an end. An empty object is refused by the first rule.
- `{"expect": "media", "phone": "a", "audio_frames_min": 50, "pictures_min": 10}`: counted from the moment the step starts.
- Every `expect` takes `"within_ms"` (default 10000) and fails when the time is up. `expect call` looks at the phone's newest call.

### Several phones and the Bridge

Scenarios that use these steps live in `bridge/` (not in `scenarios/`, so that a runner without the Bridge keeps passing 01–13). A runner that supports the Bridge reads `scenarios/` and then `bridge/`, with the same `CONFORMANCE <name> …` lines. The steps below are in addition to the ones above.

The scenarios of `bridge/` use four phones (`a` and `b` on the Bridge, `c` and `d` plain), so a run that plays them needs four users, and both servers play them:

- `14-two-accounts-conference.json`: two calls on two Accounts, the second holds the first, merge, split.
- `15-outgoing-second-call-hold-and-merged-end.json`: the second call is outgoing and holds the first; `focus`; `bridge_hold`; `hold` of a merged call is refused with `merged` and changes nothing; `hold` of a private call stays held after 1.5 s and its far end hears no microphone; `merge` resumes a held call; when a merged call ends, the one left is private. It uses no step of its own: it is plain `dial`, `hold`, `merge`, `focus`, `bridge_hold`, `expect call` (`held`), `expect leg` and `expect tone`. An `expect leg` is met by the newest mode, so it names a mode the leg did not have before the step.

The totals of a run of `scenarios/` and `bridge/` (01 to 15): the test proxy `CONFORMANCE TOTAL pass=15 skip=0 fail=0`; the PBX `pass=14 skip=1 fail=0` (09, hold seen by the far end, does not list `pbx`). The gate scripts (`scripts/sdk-stages/*.sh`, `scripts/verify-python-linux.sh`) and each runner's own test check these numbers.

- **Phones.** `a`, `b`, `c`, `d` (any `phone` or `to`). A scenario that names a phone for which `WISESIP_TEST_USERS` holds no user fails as a setup error naming the step and the phone, before anything is played. Any other phone name (`e`) is an error.
- `{"do": "start", "phone": "c", "tone_hz": 600}`: `tone_hz` is optional (the tone of the phone's audio input; default 440), 1 to 3999. A phone started on a Bridge has no inputs of its own (the Bridge's microphone is its), so `tone_hz` and the inputs are ignored for it.
- `{"do": "bridge", "phones": ["a", "b"], "tone_hz": 1000}`: starts the scenario's one Bridge (a second `bridge` step is an error) with a microphone that is that tone (`tone_hz` optional: with none the microphone is silent). The phones named share it: they are started on it. It comes before the `start` of every phone it names (after it, an error). At the end of the scenario the runner stops the phones, then the Bridge.
- `{"do": "merge", "phones": ["a", "b"]}`, `{"do": "split" | "focus" | "bridge_hold", "phone": "b"}`: the Bridge's `ws_bridge_merge`, `ws_bridge_split`, `ws_bridge_focus`, `ws_bridge_hold`. Each may carry `"error"`, as every `do`: `merged`, `not_merged`, `wrong_state` or `invalid_argument` are the ones the Bridge gives (the snake_case names of the statuses of `abi-v2.h`).
- `{"expect": "tone", "phone": "c" | "bridge", "hz": 800, "present": true, "window_ms": 500}`: `hz` and `present` are required; `window_ms` defaults to 500 and is from 400 to 5000 (a scenario with another value is refused, naming the step and the field). The step is polled until `within_ms`; the first poll that holds ends it. The judgement and the window are exact, so that a runner in any language reads them the same way:
  - **The audio.** For a phone, the audio its audio tap (`on_audio`) is given; for `"bridge"`, the audio the Bridge's speaker (`on_audio` of the Bridge) is given. The runner leaves `playback_rate` at 0, so it is 8 kHz mono signed 16-bit. Every delivery counts, silence too (the Core plays silence while nothing arrives), and the window runs across deliveries.
  - **The window.** The last `window_ms × 8` samples received, all of them received after the step started. Until `window_ms` of audio has been received since the step started the step is not met (so audio from before a change, such as a mode change or a merge, can never be judged by a step that follows it). The runner keeps at least 10 s of audio.
  - **The power.** The Goertzel power of the window at `hz` at 8000 Hz, divided by the square of the number of samples of the window. The Core's tone has amplitude 8000, which gives about 1.6e7 for any window length.
  - **The judgement.** `present`: true holds when the power is above 4.0e6; `present`: false holds when it is below 4.0e5. A power between the two is neither: the poll does not hold.
  - **Test vector** (run it before trusting a runner): 400 ms of a 600 Hz sine of amplitude 8000 at 8 kHz (3200 samples, `round(8000 × sin(2π × 600 × n / 8000))`, from n = 0) gives 1.6e7 ± 1e6 at 600 Hz and below 1e5 at 800 Hz. The reference runner's constants are `TONE_PRESENT` and `TONE_ABSENT` of `wisesip-audio/src/tone.rs`, which are these two numbers.
- `{"expect": "leg", "phone": "a", "mode": "idle" | "held" | "private" | "merged"}`: the newest `on_mode` the Bridge gave for that phone; until it has given one the step is not met (so `idle` is met only by an `on_mode` that says idle).

### Messages

Scenarios that use these steps live in `messages/` (not in `scenarios/` or `bridge/`, so that a runner without messages keeps its totals). A runner that supports messages reads `scenarios/`, then `bridge/`, then `messages/`, with the same `CONFORMANCE <name> …` lines. Both servers play them (on the PBX, the accounts of the stage route MESSAGE: `message_context=messages` in `docker/asterisk/config/pjsip.conf`). The steps below are in addition to the ones above.

- `{"do": "start", "phone": "a", "e2e": true}`: `e2e` is optional (default false); true starts the phone with a fresh end-to-end key of 32 random bytes and no saved state. A phone without it cannot send or receive encrypted text.
- `{"do": "send_text", "phone": "a", "to": "b", "text": "…", "encrypted": true}`: `phone`, `to` and `text` are required; `encrypted` is optional (default false). Plain text goes as `text/plain; charset=UTF-8` (`ws_phone_send_message`), encrypted text through `ws_e2e_send_text`; `to` is the user of phone `b`. It may carry `"error"`, as every `do`. When the command is accepted the step is met only when the PBX has answered the text with a 2xx (`MESSAGE_SENT` or `E2E_SENT` for its id), within 10 s; a failure event or any other status fails the step.
- `{"expect": "text", "phone": "b", "from": "a", "text": "…", "encrypted": true}`: `from` and `text` are required, `encrypted` is optional (default false). Met when `b` has received, since it started, a text from the user of phone `a` with exactly that text, and `encrypted` says whether it arrived as an end-to-end text (`E2E_TEXT`) or as a plain message (`MESSAGE_RECEIVED`).
- `{"expect": "delivered", "phone": "a"}`: met when the far end has decrypted the newest text that `a` sent (`E2E_DELIVERED` for its id). Encrypted only: it fails at once when the newest text `a` sent was plain or `a` sent none.

A scenario that names a phone for which `WISESIP_TEST_USERS` holds no user (also as the `to` of `send_text` or the `from` of `expect text`) is a FAIL `setup: step <n>: …` before anything is played; a `send_text` without `to` or `text` and an `expect text` without `from` or `text` are refused as a FAIL naming the step and the field, before anything is played.

The scenarios of `messages/`: `16-text-both-ways.json` (A texts B in plain, B replies; both 2xx) and `17-encrypted-text-both-ways.json` (the same encrypted, with `delivered` both ways). The totals of a run of `scenarios/`, `bridge/` and `messages/` (01 to 17): the test proxy `CONFORMANCE TOTAL pass=17 skip=0 fail=0`; the PBX `pass=16 skip=1 fail=0`. A runner that reads only `scenarios/` and `bridge/` keeps 15 and 14 + 1 skipped.

The names (states, ends, command errors) are the snake_case names of `specs/platform-sdks/spec.md`, The call model, Names.

The reference runner reads the rest of the format like this (an SDK's runner does the same, so that one scenario means one thing everywhere):

- "The phone's newest call" is the call with the highest id the phone has been told about (or has dialled). `expect call` is met when that call, as its newest event says it is, has the given `state` and every given flag; it is polled until `within_ms`.
- `expect registration` is met when the phone has been told that registration state at any time since it started.
- `answer`, `decline`, `hang_up`, `hold`, `resume` and `dtmf` act on the phone's newest call; with no call they pass id 0, so they are refused with `no_such_call`. `start`, `dial`, `mute`, `camera` and `stop` act on the phone.
- `expect media` counts, since the step began, audio frames and pictures. An audio frame is one delivery of received audio to the SDK's audio tap (the callback that gets the received audio) that holds at least one non-zero sample (the Core plays silence while nothing arrives). A picture is one decoded picture delivered to its video tap (the callback that gets the decoded pictures).

### Errors of a scenario with the Bridge

- A scenario that cannot be played with the users of the run (it names a phone for which `WISESIP_TEST_USERS` holds no user) is a FAIL of that scenario with the reason `setup: step <n>: …`, before anything of it is played. The run goes on with the next scenario.
- A step that names a phone that has not been started (a `merge`, `split`, `focus` or `bridge_hold` before its `start`, or an `expect tone`, `expect leg` or `expect media` on it) is a FAIL at run time, naming the step. A `bridge` step that names a phone that is never started is a FAIL at the end of the scenario, after the phones and the Bridge are stopped.
- A `ws_bridge_stop` that is not answered `ok` at the end of the scenario is a FAIL of the scenario.
- More than 4 users in `WISESIP_TEST_USERS` is a run error: the run fails before anything is played.

## What a runner must do

1. Parse every `*.json` of `scenarios/` in name order; a runner with the Bridge then those of `bridge/`.
2. Skip a scenario whose `servers` lacks `WISESIP_TEST_SERVER_KIND`, and print that it was skipped.
3. Fail a scenario that has an unknown `do`, `expect` or field, naming it and its step number (counted from 1). A scenario that fails says which step.
4. At the end of every scenario, stop every phone still running, then check the call invariant for every call id it saw: exactly one `ended`, and it is the last event of that call; after the phone's `stopped`, nothing more.
5. Print `CONFORMANCE <name> PASS|SKIP|FAIL <reason>` for each scenario, where `<name>` is the file's name without `.json` (not the `"name"` field), and `CONFORMANCE TOTAL pass=<n> skip=<n> fail=<n>`. The run fails when `fail` is not 0 and when `pass` is 0. The gate script reads these lines.
6. A server kind other than `testproxy` or `pbx` is an error: the run fails before it plays anything (it does not skip every scenario).

### A worked example

Scenario 07, "cancel while ringing": the caller dials, the callee's phone rings, the caller hangs up before the answer.

```json
{
  "name": "cancel while ringing",
  "servers": ["testproxy", "pbx"],
  "steps": [
    {"do": "start", "phone": "a"},
    {"do": "start", "phone": "b"},
    {"expect": "registration", "phone": "a", "state": "registered"},
    {"expect": "registration", "phone": "b", "state": "registered"},
    {"do": "dial", "phone": "a", "to": "b", "video": true},
    {"expect": "call", "phone": "b", "state": "incoming"},
    {"do": "hang_up", "phone": "a"},
    {"expect": "call", "phone": "a", "state": "ended", "end": ["cancelled"]},
    {"expect": "call", "phone": "b", "state": "ended", "end": ["missed"]}
  ]
}
```

The runner starts both phones, waits for both registrations, dials from `a` to the user of `b`, waits for `b`'s newest call to be `incoming`, makes `a` hang up (a cancel, since nothing answered), then waits for `a`'s call to end as `cancelled` and `b`'s as `missed`. Then it stops both phones and checks the invariant.

## Writing a runner for an SDK

- **The SIP side must send the `Expires` header** in every REGISTER. The test proxy reads an expiry only from that header, not from the Contact's `expires` parameter; without it the proxy grants 300 seconds and an unregister (`Expires: 0` only in the Contact) is not seen as one.
- **Inside a callback, do not block, and do not wait for the events thread or call stop from inside one.** The Core delivers events one at a time on a thread of its own. `ws_phone_stop` waits until `WS_EVENT_STOPPED` has been delivered and until the callbacks that are running have returned, so a callback that never returns holds `ws_phone_stop` for ever. A callback that waits for something that only a later event can give (or for the thread that calls `ws_phone_stop`) never returns. `ws_phone_stop` and `ws_call_stats` called inside a callback do nothing and return `WS_ERR_IN_CALLBACK`; the header (`crates/wisesip-abi/include/wisesip.h`, THREADS and LIFETIME) lists what may be called there. Copy what you need out of the event (its pointers are valid only until the callback returns), put it on your own queue and return.
- **A command is answered at once; what follows is an event.** A command that passes the checks of `spec.md`, What a command answers, is accepted; whether the far end agrees comes later as an event (for a hold or resume that fails: the hold-failed change).

## Ends the scenarios accept

What each far end gave when the reference runner played the scenarios, and what `spec.md` states.

| Scenario | testproxy | pbx (Asterisk, seen 2026-11-19) |
|---|---|---|
| 02, refused registration | `failed`, status 403 | `failed`, status 401 |
| 06, decline | caller `declined` (603) | caller `rejected` (status 403: the Asterisk does not pass 603 on) |
| 11, unknown target | caller `not_found` (404) | caller `not_found` (404) |

Scenario 06 accepts `declined` on the test proxy and `rejected` on the PBX (an end per server kind); 11 accepts `not_found`: only the ends that were seen, so that a change of either server or of the Core shows. The status table of `spec.md` (Which end a SIP status gives an outgoing call) says the rest: 408 and the answer timeout are `no_answer`, a transport error is `network`, a target that cannot be put on the wire is `invalid_target`. No scenario here plays a silent far end.
