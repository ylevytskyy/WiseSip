# Calls through NAT

Back to the [README](../README.md).

A phone behind a router has a private address, which the other side cannot send media to. WiseSip is getting its own STUN, TURN and
ICE for this. **The work is under way:** what there is today is in the Core and the `wisesip` CLI only, and it does not take a call
through a router by itself yet.

| | Today |
| --- | --- |
| STUN | `wisesip stun` asks a server for the public address. Calls do not use that address yet |
| ICE | `--ice on` for `wisesip call` and `wisesip listen`, off by default. Audio only, with the phone's own address as the only candidate |
| TURN (a relay) | Not yet |
| C ABI and the SDKs | No setting yet: their calls go without ICE |

Until then, a call from behind a router needs a server that sends media back to where it came from, as Asterisk does with
`rtp_symmetric=yes`. Use SDES keys there, not DTLS: see [Encrypted media](srtp.md#limits).

## The public address

```bash
wisesip stun stun.example.com
```

prints `public address <ip>:<port>`, as the server sees it. The server is `host` or `host:port` (3478 when the port is left out).

## A call with ICE

With `--ice on` each side lists its address in the call's description, both check which pair of addresses works, and the audio takes the
pair that they agree on. The CLI then prints `ICE local=<address> remote=<address>`.

- **The far end needs ICE too.** Without it the call is an ordinary one, and the audio goes to the address in the description. The same
  holds when a server on the way has rewritten the address in the offer.
- **A known gap:** when a server rewrites the address in the answer only, the side that called goes on without ICE and the side that
  answered still waits for it and sends nothing. The caller hears nothing, and with some servers neither side does. Leave ICE off behind
  such a server.
- **Calls with video or with DTLS keys go without ICE.** SDES keys work with it.
- **When no pair works**, no audio goes out, and a call in which nothing is heard ends after 30 s with `reason=media-timeout`. The CLI does
  not say that ICE was the cause.
- **Hold and resume** keep the pair. If the far end starts ICE again during the call, the call goes on without it.

### Try it

Two phones on one machine, through the small test proxy of this repository. The extensions for audio calls of the Docker PBX have ICE
switched off.

```bash
cargo build --release -p wisesip-cli -p wisesip-testproxy
```

In one terminal, the proxy:

```bash
target/release/wisesip-testproxy --port 5080
```

In a second, a phone that answers one call:

```bash
target/release/wisesip listen --user 1003 --password none --domain 127.0.0.1 --port 5080 --ice on \
  --auto-answer --max-calls 1 --audio-source tone:880
```

In a third, the call:

```bash
target/release/wisesip call 1003 --duration 5 --user 1001 --password none --domain 127.0.0.1 --port 5080 --ice on \
  --audio-source tone:440
```

## The live checks

`scripts/verify-nat.sh <stage>...` runs in Docker, in networks of its own. The ICE stages use the image of the test PBX, so run
`scripts/run-pbx.sh` once before them.

| Stage | What it checks |
| --- | --- |
| `stun` | Behind a NAT router, `wisesip stun` prints the router's outer address, and nothing unasked gets in |
| `ice-audio` | A call to Asterisk has sound over the pair that ICE chose while the address in the description is dead; two WiseSip clients connect directly |
| `ice-audio-nomux` | The Asterisk call again, with RTCP on a port and a pair of its own |
| `ice-fallback` | A call with `--ice on` to an extension without ICE is an ordinary one |

The code is in `crates/wisesip-ice` (STUN and the ICE agent, with no sockets), `crates/wisesip-sdp/src/ice.rs` and
`crates/wisesip-core/src/ice.rs`.
