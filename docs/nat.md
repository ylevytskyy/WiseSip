# Calls through NAT

Back to the [README](../README.md).

A phone behind a router has a private address, which the other side cannot send media to. WiseSip is getting its own STUN, TURN and
ICE for this. **The work is under way:** what there is today is in the Core, the `wisesip` CLI, the C interface and every SDK. It takes calls through
a router that keeps one public port for a phone's socket; it has been tested with Linux routers only. Where nothing goes directly,
such as behind a router that gives a phone another public port for every destination, or in a network that blocks UDP, a call can go
through a TURN server.

| | Today |
| --- | --- |
| STUN | `wisesip stun` asks a server for the public address. With `--stun <server>` a call offers that address |
| ICE | `--ice on` for `wisesip call` and `wisesip listen`, off by default: audio and video, with SDES or DTLS keys or without, with the phone's own addresses, IPv4 and IPv6, and the public one |
| TURN (a relay) | `--turn <server>` for the same calls, over UDP; `--turn-tcp` and `--turn-tls` for networks that block UDP. `--ice relay` sends all media that way |
| C interface | `ice` and `ice_servers` of `WsPhoneConfig`: [below](#from-c) |
| Swift, Kotlin and Expo | `ice` and `iceServers` of the account: [below](#from-swift-kotlin-and-expo) |
| .NET and Python | `Ice` and `IceServers`, `ice` and `ice_servers`: [below](#from-net-and-python) |

Without these, a call from behind a router needs a server that sends media back to where it came from, as Asterisk does with
`rtp_symmetric=yes`. Use SDES keys there, not DTLS: see [Encrypted media](srtp.md#limits). With ICE both work.

SIP itself needs a server that answers to where a request came from (`rport`, RFC 3581, which our requests ask for over UDP) and
reaches the phone there, or a connection over TCP or TLS: the phone's `Contact` still has its private address. In Asterisk these are
`force_rport=yes` and `rewrite_contact=yes`.

## The public address

```bash
wisesip stun stun.example.com
```

prints `public address <ip>:<port>`, as the server sees it. The server is `host` or `host:port` (3478 when the port is left out).

## A call with ICE

With `--ice on` each side lists its addresses in the call's description, both check which pair of addresses works, and the audio takes the
pair that they agree on. The CLI then prints `ICE local=<address> remote=<address>`. The video has addresses and a pair of its own,
which only the Core's log names.

- **Behind a router, add `--stun <server>`.** The phone then asks for the public address of its audio, and of its video, before each call that it makes or
  answers, offers it, and names it as the address of the call, so a far end without ICE gets it too. The asking takes at most a second, for both
  together: after that the call goes on with the phone's own address. An incoming call rings at once and is answered when the asking is done.
  While the phone rings and during the call, a small packet to the STUN server every 15 s keeps the router from forgetting the address.
- **A server on the phone's own network or VPN** is given the public address as well. If the call goes without ICE, it sends the audio
  there, and few routers take it back in: leave `--stun` out for such a server.
- **The far end needs ICE too.** Without it the call is an ordinary one, and the media goes to the address in the description. The same
  holds when a server on the way has rewritten the address in the offer. Audio and video are apart in this: one can have ICE and the
  other not.
- **When a server rewrites the address in the answer only,** the side that called goes on without ICE, and the side that answered
  notices it by the missing checks: it sends to the address in the description a second after the caller's media began to come, and after
  three seconds at the latest. With `--ice relay` it does so through the relay.
- **Nothing goes out before a pair works,** the DTLS handshake included, which begins on the pair. The exception is the side that
  answered and has heard no check for that second, or those three: it sends to the address in the description, also when the caller does have
  ICE and its checks are only late. From the first pair on, everything goes there.
- **When no pair works** and that exception does not apply, no media goes out. After 15 s the CLI prints `ICE failed stream=audio` (or `video`), and a call in which nothing
  is heard ends after 30 s with `reason=media-timeout`. ICE itself gives up after about 40 s: a call that is still up then ends too,
  with the same reason, or with `reason=no-media-keys` if it waits for DTLS keys. When there is a pair for the audio only, the call goes
  on without pictures, and when only RTCP's own port has none, without its reports.
- **Hold and resume** keep the pair. The new description names that pair alone, as RFC 8839 asks. Asterisk 22 then starts ICE again by
  itself, and finishes it on the same pair. If the far end starts ICE again on purpose, the phone answers with new credentials, and the
  media stays on the old pair until there is a new one. A video that the far end takes out of the call gets nothing more, and ICE starts
  anew for it when it comes back.

## IPv4 and IPv6

A phone that has both offers an address of each, whichever SIP goes over, and the call takes the one that works. When both do,
it is IPv6, unless the far end likes its own IPv4 address better. Without `--ice on` a call has media in the family of SIP only, as before.

A phone in a network that has IPv6 only, as some mobile networks are, gets to a server that has IPv4 only in one of two ways:

- **Through the network's NAT64,** which makes IPv4 packets of IPv6 ones. The phone asks the DNS for the prefix (RFC 7050) before each call
  that it makes or answers, for a second at most, and the pairs with IPv4 addresses are then checked as well.
- **Through a TURN server** that it reaches over IPv6, or through the NAT64. The relay's address is the address in the description then,
  since a server with IPv4 only could do nothing with the phone's own.

What to know:

- **Give the SIP server by name.** For a name the network's DNS has an IPv6 address that leads there; for an IPv4 address like
  `--domain 192.0.2.5` there may be no way. For the STUN and TURN servers either will do where the network has a NAT64.
- **A far end without ICE** gets an address of IPv4 from such a phone only with `--stun` or `--turn`, and that of IPv6 otherwise. Asterisk
  without IPv6 takes that too if it has `rtp_symmetric=yes`, and sends its media to where the phone's comes from.
- **A STUN server that has both** is asked over IPv4 first, because a PBX may know nothing else, and over IPv6 0.2 s later if it has
  not answered. A server that is silent over IPv4 holds a call up for the whole second. When SIP goes over IPv6 and the phone has IPv4
  too, it is the other way around: the server is asked over both at once, and the answer over IPv4 is waited for no longer than 0.2 s.
- **A TURN server that has both** is asked over IPv4 first too, and over IPv6 0.2 s later. When SIP goes over IPv6, IPv6 comes first.
- **The relay can have an address of IPv6 too,** beside the one of IPv4 (RFC 8656), so that a phone with IPv4 only gets to a far end with
  IPv6 only. The phone asks for both when it calls, and when it answers a far end that has IPv6 only.
- **With SIP over UDP the relay's IPv6 address is left out,** because of the length (see below), when the phone calls, and when it
  answers with an IPv6 address of its own. So a phone with IPv4 only cannot call a far end with IPv6 only then, and a phone whose
  own IPv6 does not lead to that far end has no other way to it. With `--ice relay`, or with SIP over TCP or TLS, nothing is left out.
- **A TURN server that has no IPv6 address to give,** or does not know the question, gives its IPv4 address. An address
  that only the server's own host or link can reach is left out (coturn on a host without IPv6 gives `::1`). coturn with
  `--external-ip=<address>` refuses the question; the phone then asks again for the one address, which takes one more round trip,
  and the offer waits that much longer if it has to. By default coturn relays to no private IPv6 address (`fd…`).
- **A far end of IPv6 without ICE** that calls a phone with IPv4 only is told the relay's IPv6 address, if there is one.
- **Each address makes the offer longer,** by about 170 bytes for each of audio and video. Over UDP a call with a login can need more
  than the 1,470 bytes or so that fit in one packet. It goes in fragments then, and some networks drop those, so that the call is never
  answered: take SIP over TCP or TLS there.
- **SIP over UDP** takes an IPv6 socket when the phone starts and has no way to an IPv4 address of the server, and keeps the one it
  took: a phone that moves between such networks needs TCP or TLS, or a new start.
- **In Asterisk,** `rtp_ipv6=yes` on the endpoint makes it offer both.

## When the way is lost

Each side asks the other every 4 to 6 s whether it still wants the media, on hold too (RFC 7675). Only a signed answer counts.

- **After 15 s without an answer** the CLI prints `ICE interrupted stream=audio` (or `video`). When answers come again before the 30 s are
  over, it prints `ICE restored`. A break of a few seconds is not told.
- **After 30 s** the phone sends no more media on that stream, and answers that come later do not change that.
- **The call ends** with `reason=media-timeout`: 30 s after the last sound, and 60 s after the last answer on hold, or when the
  far end is still heard but wants or gets nothing from us. The limit of 30 s is the one of `--media-timeout`; with `0` the call stays up. A video whose way alone is lost does not end the call.
- **The phone does not start ICE again itself yet,** so one that moves to another network still loses the call.

An app gets these, with the stream, as `IceInterrupted`, `IceRestored` and `IceFailed` in the call's progress and among the events of
the Core's phone, and [in C](#from-c) as changes of the call.

## A call through a relay

```bash
wisesip call 1003 --ice on --stun stun.example.com --turn turn.example.com --turn-user anna --turn-password <password> ...
```

- **The server** is `host` or `host:port` (3478 when the port is left out) and speaks TURN with a long-term user name and password, as
  coturn does with `lt-cred-mech`. Tested with coturn 4.18. Without `--stun` it tells the phone its public address too, over UDP.
- **The relay is the last choice.** ICE takes it when no direct pair works. A direct pair that is slow to answer can lose to it.
- **The audio and the video have a relay each,** and one more each for RTCP when it has a port of its own.
- **A relay costs its owner traffic**, so a phone asks for one only when a call begins, and gives it back when the call is over or
  is refused, or when the far end has no ICE. It is held, without media, for the length of a call that goes directly. A far end
  without ICE is told to send to the public address, or to the phone's own, not to the relay's; the offer of a call that goes out
  still lists the relay for ICE.
- **It lasts as long as the call:** the phone renews its hold on the relay before the server's limits end it.
- **No relay in time, or a wrong password:** after a second at most the call goes on without one, and a warning in the Core's log says why.
  The CLI does not show that log.
- **Another password while the phone runs:** in the Core, `Client::set_ice_servers` and `PhoneHandle::set_ice_servers` replace the servers
  for the calls that come after; in C it is `ws_phone_set_ice_servers`.

### Where UDP is blocked

Some offices and hotels let no UDP out. Name the same server for TCP, TLS or both as well, with the same user name and password:

```bash
wisesip call 1003 --transport tls --ice on --turn turn.example.com --turn-tls turn.example.com --turn-user anna \
  --turn-password <password> ...
```

- **`--turn-tcp <server>`** uses port 3478 and **`--turn-tls <server>`** port 5349 when the port is left out. A network
  that lets only web traffic out needs a server on port 443: `--turn-tls <host>:443`.
- **UDP comes first.** The phone connects over TCP and TLS only when no TURN server has answered over UDP within 0.2 s, or when none is
  given, and takes the first relay that it gets. Without an answer over UDP the call begins 0.2 s later, and the time to connect. With
  a `--stun` server too, which cannot answer there either, it begins a second later.
- **SIP needs TCP or TLS too** there: `--transport tcp` or `--transport tls`.
- **A far end without ICE needs `--ice relay`.** With `--ice on` it is told to send to the phone itself, which such a network blocks.
- **The certificate** of the TURN server has to be for the host in `--turn-tls`, from an authority that the operating system trusts or
  that is in `--ca-file`. Otherwise the phone closes the connection before it names its user, and goes on without that server.
- **When the connection stalls,** audio that has waited for 0.2 s is not sent any more, and video after a second, but what the system
  already holds, up to about three seconds of audio, still reaches the far end late. Of the audio that reaches the phone late it plays half a second or so, throws the rest away
  and is in time again: in our live check within two seconds after a stall of 2.5 s. When the stall was shorter, up to about a
  second, and what has waited then comes slowly, less than twice as fast as it plays, that can take up to 22 seconds.
- **When the connection is lost** during the call, the relay is lost with it. A call that goes directly goes on; one that needed the
  relay has lost its way, as above.

An app gives the Core each way as a `TurnServer` of its own, with a `transport`, and what makes TLS connections with
`Client::with_turn_tls`.

### Relay only

`--ice relay` sends and takes audio and video through the TURN server only, with a far end without ICE too. The description, the media
and its reports then name no address of the phone to the far end.

- **SIP still names it:** the `Via`, `Contact` and `Call-ID` headers have the phone's own address. Whether the far end sees them is up
  to the SIP server.
- **There is no call without a relay,** for the video as well if there is one. A call that goes out fails (`FAILED relay: …` in the
  CLI); one that comes in gets `480 Temporarily Unavailable`.

## From C

```c
WsIceServer stun = {.struct_size = sizeof stun, .kind = WS_ICE_SERVER_STUN, .host = "stun.example.com"};
WsIceServer turn = {.struct_size = sizeof turn, .kind = WS_ICE_SERVER_TURN_UDP, .host = "turn.example.com",
                    .username = "anna", .password = password};
const WsIceServer *servers[] = {&stun, &turn};
config.ice = WS_ICE_ON; /* or WS_ICE_RELAY_ONLY; 0 is off */
config.ice_servers = servers;
config.ice_server_count = 2;
```

These are the last fields of `WsPhoneConfig`, so a program that was compiled with an older `wisesip.h` has phones without ICE, as before.
[`scripts/lib/relay-call.c`](../scripts/lib/relay-call.c) is a whole program.

- **The servers:** one for STUN at most, and any number for TURN: `WS_ICE_SERVER_TURN_UDP`, `WS_ICE_SERVER_TURN_TCP` and
  `WS_ICE_SERVER_TURN_TLS`. Name a TURN server once for each way that it can be reached. A port of 0 is the usual one. The certificate
  for TLS is verified as that of the SIP server is, with `ca_file` too.
- **What cannot be is refused** by `ws_phone_start`: with `WS_ERR_UNSUPPORTED` an unknown setting or kind, a second STUN server, or TLS in a
  library that was built without it; with `WS_ERR_INVALID_ARGUMENT` a host that is neither an address nor a name, or a TURN server
  without a user name or password. A wrong password is seen only when a call begins, and no event tells it: the call has no relay
  then, and with `WS_ICE_RELAY_ONLY` it ends with `WS_END_MEDIA`. The C interface has no way to show the Core's log.
- **An older library** does not know these fields: it calls without ICE, even when the program asks for `WS_ICE_RELAY_ONLY`. It does not
  export `ws_phone_set_ice_servers` either, so a program that may meet one looks for that function first.
- **`ws_phone_set_ice_servers`** replaces the whole list on a running phone, for the calls that begin after it, so a TURN password that
  expires can be renewed. A call that is up keeps its relay. It may be called in a callback. A phone that started with a `ca_file` that cannot
  be read or holds no certificate, and needed none then, never uses a server over TLS that comes later.
- **The call tells what becomes of its way,** as above, in events of the kind `WS_EVENT_CALL`: `change` is `WS_CHANGE_ICE_INTERRUPTED`,
  `WS_CHANGE_ICE_RESTORED` or `WS_CHANGE_ICE_FAILED`, and `ice_stream` is `WS_STREAM_AUDIO` or `WS_STREAM_VIDEO`. The state of the call stays
  the same. No event tells which pair of addresses the call has.
- **No password** of a server is in an event, in a reason or in the Core's log.

## From Swift, Kotlin and Expo

The setting and the servers are part of the account. In Swift:

```swift
let turn = Phone.ICEServer(.turnUDP, host: "turn.example.com", user: "anna", password: password)
let phone = try await Phone.register(Phone.Account(user: "1001", password: secret, domain: "sip.example.com",
    ice: .on, iceServers: [Phone.ICEServer(.stun, host: "stun.example.com"), turn]))
```

In Kotlin:

```kotlin
val turn = IceServer(IceServer.Kind.TurnUdp, "turn.example.com", user = "anna", password = password)
val phone = Phone.register(Account(user = "1001", password = secret, domain = "sip.example.com",
    ice = Ice.On, iceServers = listOf(IceServer(IceServer.Kind.Stun, "stun.example.com"), turn)))
```

With the Expo module:

```ts
const id = await phone.add({
  user: '1001', password: secret, domain: 'sip.example.com', port: 5060, transport: 'udp', outboundProxy: null,
  ice: 'on',
  iceServers: [
    { kind: 'stun', host: 'stun.example.com' },
    { kind: 'turnUdp', host: 'turn.example.com', user: 'anna', password },
  ],
});
```

| | Swift | Kotlin | Expo |
| --- | --- | --- | --- |
| Off, the default | `.off` | `Ice.Off` | `'off'` |
| On | `.on` | `Ice.On` | `'on'` |
| Relay only | `.relayOnly` | `Ice.RelayOnly` | `'relayOnly'` |
| TURN over UDP, TCP, TLS | `.turnUDP`, `.turnTCP`, `.turnTLS` | `TurnUdp`, `TurnTcp`, `TurnTls` | `'turnUdp'`, `'turnTcp'`, `'turnTls'` |
| Replace the servers | `phone.setICEServers(_:)` | `phone.setIceServers(…)` | `phone.setIceServers(id, …)` |
| The way of a call | `call.audioPath`, `call.videoPath` | the same, each a `StateFlow` | the same, in `CallInfo` |

- **What cannot be is refused** as [in C](#from-c), when the phone starts and when the servers are replaced, with the SDK's own errors:
  `invalidArgument` and `unsupported`. The Expo module refuses an unknown setting or kind with `invalidArgument`.
- **Replacing the servers** is for calls that begin afterwards, and takes the whole list. The account that the app saved, and `account` of the
  running phone, stay as they were: save the new servers with the account too, if the app starts its phones from it.
- **An account that is saved** (`Codable` in Swift, the push store in Kotlin) keeps the setting and the servers with their passwords. One that
  was saved by an earlier version has ICE off. The text that an account or a server prints has no password.
- **The way of a call** is `normal`, `interrupted` or `failed`, for the audio and the video apart, [as above](#when-the-way-is-lost). It says
  `normal` for a call without ICE as well, and while a way is still looked for. When the call ends for want of one, its end reason says so.
- **With "relay only" and no relay** a call ends with the reason `media` (Swift `.media`, Kotlin `CallEndKind.Media`, Expo `'media'`). As in C,
  nothing tells the app why there was no relay, such as a wrong password.
- **TURN over TLS on iOS and Android needs `caFile`** in the account: the system's own roots are [not found](tls.md#ios-and-android) there yet,
  so without it even a server with a public certificate is refused, and the app is not told.
- **An older native part of the Expo module** knows nothing of ICE: `setIceServers`, and `add` with `ice` other than `'off'`, are refused with
  `unsupported`, so a call never goes out without the relay that the app asked for.

## From .NET and Python

In .NET the setting and the servers are part of the account:

```csharp
Account account = new("1001", secret, "sip.example.com")
{
    Ice = Ice.On,
    IceServers =
    [
        new IceServer(IceServerKind.Stun, "stun.example.com"),
        new IceServer(IceServerKind.TurnUdp, "turn.example.com", User: "anna", Password: password),
    ],
};
await using Phone phone = await Phone.RegisterAsync(account);
```

In Python they are arguments of `Phone`, and of `Account` for a phone of an `Accounts`:

```python
servers = [
    IceServer("stun", "stun.example.com"),
    IceServer("turn_udp", "turn.example.com", user="anna", password=password),
]
async with Phone("1001", secret, "sip.example.com", ice="on", ice_servers=servers) as phone:
    call = await phone.dial("1002")
```

| | .NET | Python |
| --- | --- | --- |
| Off, the default | `Ice.Off` | `"off"` |
| On | `Ice.On` | `"on"` |
| Relay only | `Ice.RelayOnly` | `"relay_only"` |
| TURN over UDP, TCP, TLS | `IceServerKind.TurnUdp`, `IceServerKind.TurnTcp`, `IceServerKind.TurnTls` | `"turn_udp"`, `"turn_tcp"`, `"turn_tls"` |
| Replace the servers | `phone.SetIceServers(…)` | `phone.set_ice_servers(…)` |
| The way of a call | `call.AudioPath`, `call.VideoPath` | `call.audio_path`, `call.video_path` |

- **What cannot be is refused** as [in C](#from-c), when the phone starts and when the servers are replaced: .NET throws `PhoneException` with
  `PhoneError.InvalidArgument` or `PhoneError.Unsupported`, Python raises `PhoneError` with the code `INVALID_ARGUMENT` or `UNSUPPORTED`. An unknown
  setting or kind is a `ValueError` in Python, as soon as the `Phone` or the `IceServer` is made.
- **Replacing the servers** is for calls that begin afterwards, and takes the whole list. The `Account` of the running phone stays as it was.
- **The way of a call** is normal, interrupted or failed, for the audio and the video apart, [as above](#when-the-way-is-lost). It is normal for a
  call without ICE as well, and while a way is still looked for. .NET raises `PropertyChanged` for it. In Python the phones of an `Accounts` tell a
  change as a `call` event of `accounts.events()`; a `Phone` of its own tells none, so read the property when you need it.
- **With "relay only" and no relay** a call ends with `CallEndKind.Media`, in Python `CallEndKind.MEDIA`: `DialAsync` throws `CallFailedException`
  and `dial` raises `CallFailed`, whose end says so. Nothing tells the program why there was no relay, such as a wrong password.
- **TURN over TLS** trusts the system's certificates. For a private CA name its file in `CaFile` of the .NET account, or for Python in the
  environment variable [`SSL_CERT_FILE`](../platforms/python/README.md#tls-and-encrypted-media).
- **The text that a server prints** has no password. That of an account has the password of the account itself, so keep it out of your logs.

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
| `relay-abi` | `relay-only` with the C program instead of the CLI: its first call has a wrong password for coturn and finds no relay, the next one has the right password, given while the phone runs, and sound both ways. Then a call is told that its way is lost and that it is back, one that begins meanwhile that none was found, and one whose way stays lost ends by itself |
| `relay-long` | `relay-udp` for 11 minutes, longer than a relay lasts by itself |
| `relay-tcp` | The router passes no UDP: a call to Asterisk has sound both ways through coturn over TCP, and is in time again 2 s after its connection stalled for a second |
| `relay-tls` | The same over TLS with a stall of 2.5 s, and with `--ice relay` sound with an extension without ICE |
| `relay-tls-badcert` | A TURN server whose certificate the client does not trust gets no message and no user name |
| `nat-dtls-video` | Two clients behind a router each have a video call through Asterisk with DTLS keys: both hear and see the other, nothing is in the clear, and no media and no handshake leaves before ICE has a way |
| `nat-sdes-video` | The same with SDES keys |
| `relay-dtls-video` | `nat-dtls-video` where the routers pass UDP to the TURN server only |
| `relay-tls-video` | `nat-dtls-video` where the caller's router passes no UDP: its audio and video go through coturn over TLS |
| `ice-hold` | 20 calls with Asterisk from behind a router, half of them made by Asterisk, are held and resumed: the sound is back within 2 s, each new description names the pair alone with the first credentials, and Asterisk finishes ICE each time that it starts it again. One more is on hold for 90 s, goes on after it and is checked in the same way |
| `ice-dtls-hold` | The same with DTLS keys; the call on hold for 90 s has video too, which goes on as well and is checked for its own ICE |
| `dual-cut-v4` | The client and Asterisk have both families, and media over IPv4 is cut while SIP goes over it: the call has sound both ways over IPv6 |
| `dual-cut-v6` | The other way around |
| `v6only-relay` | A client without any IPv4 address calls an Asterisk without any of IPv6: the sound goes through coturn, which has both, for an extension without ICE too |
| `relay-v6` | A client with IPv4 only calls an Asterisk whose media works over IPv6 only: the sound goes through coturn, from its IPv6 address (SIP over TCP). Then a call with `--ice relay` through a coturn that refuses to give an address of each family |
| `v6only-nat64` | Like `v6only-relay` without a TURN server, in a network with a NAT64. A video call with DTLS keys goes on there after 35 s on hold |
| `v6only-abi` | From the same network, a call by the C program with SIP over UDP |
| `path-cut` | Calls that nobody holds, that we hold and that the far end holds go on after a break of 2 s. When the way is gone for good, each end is told once, sends no media after 30 s and ends its call by itself. A call begun then is told that ICE found no way |

`scripts/verify-sdks.sh ice-swift ice-kotlin ice-expo-ios ice-expo-android` makes a video call from each sample app, on the iOS simulator and an
Android emulator, with "relay only": through an Asterisk and a coturn of its own, in Docker. The descriptions that the app sends name the
relay alone, all of its media goes through it, and each end gets the sound and the pictures of the other. The Expo app then makes a second call
with a TURN server that its phone was given while it ran. `scripts/verify-sdks.sh ice-dotnet ice-python` makes the same call from a small
program on the .NET SDK, in Docker, and one on the Python SDK, on this machine. Each must also hear the tone of the other end.

The code is in `crates/wisesip-ice` (STUN, TURN and the ICE agent, with no sockets), `crates/wisesip-sdp/src/ice.rs`,
`crates/wisesip-core/src/ice.rs`, `crates/wisesip-core/src/gather.rs`,
`crates/wisesip-core/src/path.rs`, `crates/wisesip-core/src/line.rs`, `crates/wisesip-core/src/network.rs` and
`crates/wisesip-core/src/socket.rs`.
