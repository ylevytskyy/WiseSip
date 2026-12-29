# 0012 — NAT traversal: our own ICE, off by default, and the relay last

A phone behind a router gets media both ways if its server sends back to where media comes from. Without such a server it needs STUN and ICE, and behind some routers TURN. ADR 0002 has WiseSip write these itself, so no ICE library was a candidate. This record holds what else had to be decided, most of it on 2026-12-25 (R1 to R8), with what it costs and, where there was another choice, what lost. How it behaves is in [Calls through NAT](../nat.md).

**Where it lives.** `crates/wisesip-ice` has the messages of STUN and TURN and the ICE agent. It has no sockets, no clock and no `unsafe`, and depends on `wisesip-crypto` alone, so that a test can play both ends and lose any packet. The Core has the sockets: it asks the servers before a call's description is written (`gather.rs`), and runs the checks on the sockets of the call. ICE is off until an account turns it on, so it changes nothing for apps that exist.

**HMAC-SHA1 is ours (R1).** STUN and TURN sign their messages with HMAC-SHA1, under a key that for TURN is an MD5 of the user name, the realm and the password. Both come from `wisesip-crypto`, as the MD5 of SIP's digest does. RustCrypto behind a plugin lost: `deny.toml` lets only the SRTP plugin use `sha1`, so ICE would need that plugin in every build. The cost: customers run crypto of ours that nobody outside has audited, which ADR 0002 calls the largest risk in the project and rules out as a default for v1. This is an exception to that rule, and it is narrow: this code signs connection checks and requests to a TURN server, and never protects media.

**Off, On and Relay only (R2).** Relay only keeps the phone's address out of the media and the call descriptions. SIP headers still have it, and whether the far end sees those is up to the SIP server. The cost: all media goes through the relay, and without one a call fails.

**The description names the public address, not the relay (R3).** A far end without ICE sends to the one address in the description. RFC 8445 recommends the relay there, as the address most likely to work. We name the public address that STUN found, or else the phone's own, because relayed traffic costs the owner of the server money. The relay is named with Relay only, and where nothing else could work: by a phone that has no address of the family that the far end needs. The cost: without ICE at the far end, a phone behind a strict router needs Relay only, or a server that sends media back to where it came from.

**Servers can be replaced while the phone runs (R4).** One call replaces the whole list, for the calls that begin afterwards. TURN services hand out passwords that expire, and a new registration for each of them would be worse. A call that is up keeps its relay.

**One address of each family (R5),** without a list of the network interfaces, and so without `unsafe` code. It is the address of the default route, with one exception: of the family that SIP goes over, it is the address from which the phone reaches its SIP server, as it was before ICE. If that way is a VPN, the far end learns the phone's address in it. It learns nothing of any other network. The cost: two phones that share only another network go through the router or the relay.

**A lost way ends the call as silence does (R6).** The limit of 30 s and its reason `media-timeout` were there before. New are one event after 15 s without an answered check, and that we stop sending when the far end's consent has expired, after 30 s, as RFC 7675 demands. A held call, which had no limit, ends 30 s after that. The event waits for 15 s because the checks are 4 to 6 s apart, and one lost packet is no news.

**Hold names the chosen pair alone (R7),** as RFC 8839 has it. Asterisk 22 takes the shorter list for a new session and starts ICE again. We had meant to go on listing every address, against the RFC, to keep it from that. An experiment decided otherwise: when our consent checks carry the nomination, Asterisk completes each new start (20 of 20 calls), and without it none (0 of 12). So the side that nominated repeats that in its consent checks.

**Waiting for a new network is a setting of its own, off by default (R8).** This is decided and not built. A phone whose connection is lost stops at once today, and apps may rely on it. With the setting on it will wait up to 30 s to be told of a new network. It will not depend on ICE, since registering again helps every account.

**What we took on later,** each accepted on 2026-12-26 or 2026-12-28:

- **Sound after a stall.** After the network has stalled for a second or more, the phone drops what came late and is in time again. That holds for every call, also over UDP and without ICE. On a network that stalls so every few seconds, less of the sound is heard than before, and a few calls without a long stall play slightly differently too.
- **A stalled relay over TCP or TLS** can still deliver what the operating system holds, up to about 3 s of sound, late. After a stall of up to about a second on a slow connection it can take up to 22 s until the sound is in time.
- **With SIP over UDP the relay's IPv6 address is left out** of a call that the phone makes, and of its answer if it has an IPv6 address of its own, unless the setting is Relay only. With it the request no longer fits in one packet, and in our test a network dropped the fragments and with them a call that had worked. So a phone with IPv4 only cannot call a far end with IPv6 only that way, and one whose own IPv6 does not lead to such a caller has no way to it.
- **STUN and TURN servers are asked over IPv4 first,** because a PBX may know nothing else. A phone whose SIP goes over IPv6 begins with IPv6, and waits up to 0.2 s more for its public IPv4 address.
- **A TURN server that refuses to give both families** is asked again for one, and the call waits longer for that, up to 2 s for the relay in place of 1 s. A phone without IPv4 may have looked for the prefix of its NAT64 for a second before.
- **Behind a NAT64 without a STUN or TURN server,** a call to a far end without ICE has sound both ways only if that end sends media back to where it came from.

**Known limits.** No trickle ICE, no ICE over TCP and no TURN over DTLS. A call does not move to another network yet. We have tested with Linux routers, coturn 4.18 and Asterisk 22 only.

**Enforcement.** `wisesip-ice` forbids `unsafe` code. Its messages are checked against the vectors of RFC 5769 and fuzzed. `scripts/verify-nat.sh` makes the calls through routers, relays and networks of one family in Docker; its stages are listed in [the guide](../nat.md#the-live-checks).
