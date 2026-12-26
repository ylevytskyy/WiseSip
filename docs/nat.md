# Calls through NAT

Back to the [README](../README.md).

A phone behind a router has a private address, which the other side cannot send media to. WiseSip is getting its own STUN, TURN and
ICE for this. **The work is under way:** what there is today is in the Core and the `wisesip` CLI only. It takes audio calls through
a router that keeps one public port for a phone's socket; it has been tested with Linux routers only. Where nothing goes directly,
such as behind a router that gives a phone another public port for every destination, the audio can go through a TURN server.

| | Today |
| --- | --- |
| STUN | `wisesip stun` asks a server for the public address. With `--stun <server>` a call offers that address |
| ICE | `--ice on` for `wisesip call` and `wisesip listen`, off by default. Audio only, with the phone's own address and the public one |
| TURN (a relay) | `--turn <server>` for the same calls, over UDP. A network that blocks UDP still blocks the call. `--ice relay` sends all audio that way |
| C ABI and the SDKs | No setting yet: their calls go without ICE |

Without these, a call from behind a router needs a server that sends media back to where it came from, as Asterisk does with
`rtp_symmetric=yes`. Use SDES keys there, not DTLS: see [Encrypted media](srtp.md#limits).

SIP itself needs a server that answers to where a request came from (`rport`, RFC 3581, which our requests ask for over UDP) and
reaches the phone there, or a connection over TCP or TLS: the phone's `Contact` still has its private address. In Asterisk these are
`force_rport=yes` and `rewrite_contact=yes`.

## The public address

```bash
wisesip stun stun.example.com
```

prints `public address <ip>:<port>`, as the server sees it. The server is `host` or `host:port` (3478 when the port is left out).

## A call with ICE

With `--ice on` each side lists its address in the call's description, both check which pair of addresses works, and the audio takes the
pair that they agree on. The CLI then prints `ICE local=<address> remote=<address>`.

- **Behind a router, add `--stun <server>`.** The phone then asks for the public address of its audio before each call that it makes or
  answers, offers it, and names it as the address of the call, so a far end without ICE gets it too. The asking takes at most a second:
  after that the call goes on with the phone's own address. An incoming call rings at once and is answered when the asking is done.
  While the phone rings and during the call, a small packet to the STUN server every 15 s keeps the router from forgetting the address.
- **A server on the phone's own network or VPN** is given the public address as well. If the call goes without ICE, it sends the audio
  there, and few routers take it back in: leave `--stun` out for such a server.
- **The far end needs ICE too.** Without it the call is an ordinary one, and the audio goes to the address in the description. The same
  holds when a server on the way has rewritten the address in the offer.
- **A known gap:** when a server rewrites the address in the answer only, the side that called goes on without ICE and the side that
  answered still waits for it and sends nothing. The caller hears nothing, and with some servers neither side does. Leave ICE off behind
  such a server.
- **Calls with video or with DTLS keys go without ICE.** SDES keys work with it.
- **When no pair works**, no audio goes out, and a call in which nothing is heard ends after 30 s with `reason=media-timeout`. The CLI does
  not say that ICE was the cause.
- **Hold and resume** keep the pair. If the far end starts ICE again during the call, the call goes on without it.

## A call through a relay

```bash
wisesip call 1003 --ice on --stun stun.example.com --turn turn.example.com --turn-user anna --turn-password <password> ...
```

- **The server** is `host` or `host:port` (3478 when the port is left out) and speaks TURN over UDP with a long-term user name and
  password, as coturn does with `lt-cred-mech`. Tested with coturn 4.18. Without `--stun` it tells the phone its public address too.
- **The relay is the last choice.** ICE takes it when no direct pair works. A direct pair that is slow to answer can lose to it.
- **A relay costs its owner traffic**, so a phone asks for one only when a call begins, and gives it back when the call is over or
  is refused, or when the far end has no ICE. It is held, without media, for the length of a call that goes directly. A far end
  without ICE is told to send to the public address, or to the phone's own, not to the relay's; the offer of a call that goes out
  still lists the relay for ICE.
- **It lasts as long as the call:** the phone renews its hold on the relay before the server's limits end it.
- **No relay in time, or a wrong password:** after a second at most the call goes on without one, and a warning in the log says why.
- **Another password while the phone runs:** in the Core, `Client::set_ice_servers` and `PhoneHandle::set_ice_servers` replace the servers
  for the calls that come after.

### Relay only

`--ice relay` sends and takes audio through the TURN server only, with a far end without ICE too. The description, the audio and its
reports then name no address of the phone to the far end.

- **SIP still names it:** the `Via`, `Contact` and `Call-ID` headers have the phone's own address. Whether the far end sees them is up
  to the SIP server.
- **There is no call without a relay.** A call that goes out fails (`FAILED relay: …` in the CLI); one that comes in gets `480
  Temporarily Unavailable`.
- **Audio only, without DTLS keys.** A call out with video or DTLS keys is refused, a video call that comes in is answered without the
  video, and one that has DTLS keys only is refused.

## Try it

Two phones on one machine, without a relay, through the small test proxy of this repository. The extensions for audio calls of the
Docker PBX have ICE switched off.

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
| `nat-pbx` | From behind a router, a call to an Asterisk extension with `rtp_symmetric=no` has sound both ways |
| `nat-direct` | Two clients behind a router each: the audio goes from one router to the other, past the proxy |
| `nat-incoming` | The same after 60 s of ringing, with routers that forget a silent flow after 30 s. A STUN server that never answers delays neither the ringing nor a CANCEL, and an offer or answer by about a second |
| `relay-udp` | The routers pass UDP to the servers only: the audio of the two clients goes through coturn, and the relays are given back |
| `relay-only` | With `--ice relay` and open routers: no address of the clients in the descriptions and reports, no audio past the relay, and sound with an extension without ICE |
| `relay-long` | `relay-udp` for 11 minutes, longer than a relay lasts by itself |

The code is in `crates/wisesip-ice` (STUN, TURN and the ICE agent, with no sockets), `crates/wisesip-sdp/src/ice.rs`,
`crates/wisesip-core/src/ice.rs` and `crates/wisesip-core/src/gather.rs`.
