# Calls through NAT

Back to the [README](../README.md).

A phone behind a router has a private address, which the other side cannot send media to. WiseSip has its own STUN, TURN and
ICE for this, in the Core, the `wisesip` CLI, the C interface and every SDK. They take calls through
a router that keeps one public port for a phone's socket. Where nothing goes directly,
such as behind a router that gives a phone another public port for every destination, or in a network that blocks UDP, a call can go
through a TURN server.

[Set it up](#set-it-up) tells what an app and its servers need. The parts after it tell what happens in a call, and
[Limits](#limits) what does not work.

| | Where it is |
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

## Set it up

### What to turn on

ICE is off until an account turns it on, and an account names its servers itself: WiseSip comes with none.

| Where the phone is | ICE | Servers |
| --- | --- | --- |
| In the same network or VPN as everything it talks to | off | none |
| Behind a router that keeps one public port for a phone's socket | on | STUN |
| Behind one that takes another public port for every destination | on | TURN over UDP |
| In a network that blocks UDP | on | TURN over TLS or TCP, and [SIP over TLS or TCP](#asterisk) |
| Anywhere, but its media and call descriptions must not show its address (SIP headers [still do](#relay-only)) | relay only | TURN |

**For an app that is used anywhere,** turn ICE on, give the account the same TURN server twice, over UDP and over TLS, and take SIP over TLS
or TCP, which a network that blocks UDP needs. The phone takes a direct way where
there is one, unless that is slow to answer, and otherwise the relay. A TURN server that is asked over UDP tells the public address too, so a STUN server
of its own is needed only without one.

**The far end needs ICE as well,** for the pair to be found: another WiseSip phone with the same setting, or a PBX, as [below](#asterisk).

How to write it: [in C](#from-c), [in Swift, Kotlin and Expo](#from-swift-kotlin-and-expo), [in .NET and Python](#from-net-and-python). The rest of this part
is about the servers.

### The TURN server

Any server that speaks TURN with a long-term user name and password should do. We have tried only [coturn](https://github.com/coturn/coturn) 4.18. This is a
whole configuration for a server with a public address:

```ini
# turnserver.conf
realm=turn.example.com
lt-cred-mech
user=anna:<password>
listening-port=3478
tls-listening-port=5349
cert=/etc/coturn/fullchain.pem
pkey=/etc/coturn/privkey.pem
min-port=49152
max-port=65535
no-tcp-relay
no-multicast-peers
denied-peer-ip=10.0.0.0-10.255.255.255
denied-peer-ip=100.64.0.0-100.127.255.255
denied-peer-ip=169.254.0.0-169.254.255.255
denied-peer-ip=172.16.0.0-172.31.255.255
denied-peer-ip=192.168.0.0-192.168.255.255
denied-peer-ip=fc00::-fdff:ffff:ffff:ffff:ffff:ffff:ffff:ffff
denied-peer-ip=fe80::-febf:ffff:ffff:ffff:ffff:ffff:ffff:ffff
```

- **Let in** 3478 over UDP and TCP, 5349 over TCP, and 49152 to 65535 over UDP, where the relays are.
- **Take port 443 for TLS** (`tls-listening-port=443`) if the phones may be in networks that let only web traffic out. The app then gives that port.
  In coturn's Docker image this works as it is. Without Docker, a coturn that is not started as root needs the right to a port below 1024.
  SIP has to get out of such a network as well, so its server needs a port that the network lets out too, at an address of its own if that is 443.
- **The certificate** has to be for the name that the app gives, and coturn must be able to read both files as the user that it runs as.
  On iOS and Android the app needs [`caFile`](#from-swift-kotlin-and-expo) as well.
- **In coturn's Docker image** the configuration is `/etc/coturn/turnserver.conf` and the user is `nobody`. Start it with a command of its own,
  such as `--log-file=stdout`: the default one adds an `external-ip` that it finds out by itself.
- **The `denied-peer-ip` lines** keep whoever has a password from sending packets into your private network through the server. If that
  network has public addresses, as is usual with IPv6, add them.
- **One password for everybody,** as here, is for a first try. Whoever takes it out of the app can send traffic through your server to the internet:
  use [passwords that expire](#passwords-that-expire).
- **Relays:** a phone asks for two for a call with sound and four for one with video, and gives half of them back when RTCP shares
  the port of the media. Count with that if you limit them (`user-quota`, `total-quota`).

**When the PBX has a private address** behind the TURN server, let that one address through, or relayed calls to it have no sound:

```ini
allowed-peer-ip=10.0.0.7
```

**When the TURN server itself has a private address,** and its provider maps a public one to it, as most clouds do, name both, the public one first:

```ini
external-ip=203.0.113.5/10.0.0.5
```

coturn then passes packets on to its own private address too, whatever is denied. So let nothing else on that machine listen on UDP there.

### Passwords that expire

A password that is built into an app can be read out of it, and then others use your server. coturn also takes passwords that your own
backend makes for each user. For that, these lines replace `lt-cred-mech` and `user`:

```ini
use-auth-secret
static-auth-secret=<secret>
user-quota=12
total-quota=1200
```

The last two limit how many relays one name, and all of them together, can have at a time. Here one name has enough for three calls with video.

The user name is then the time when it expires, in seconds since 1970, with a name after it. The password is made from that and the secret. In a shell, for a day:

```bash
user="$(( $(date +%s) + 86400 )):anna"
password="$(printf %s "$user" | openssl dgst -sha1 -hmac "<secret>" -binary | base64)"
```

The secret stays on your servers. The app fetches the two when it signs in, and again before they expire, and gives them to the running
phone: `setICEServers` in Swift, `setIceServers` in Kotlin and Expo, `SetIceServers` in .NET, `set_ice_servers` in Python,
`ws_phone_set_ice_servers` in C. The new ones are for the calls that begin afterwards. A call that is up when its password expires keeps its relay.

### Asterisk

```ini
; rtp.conf
[general]
icesupport=yes
```

```ini
; pjsip.conf, in the endpoint of each account whose phone has ICE on
ice_support=yes
rtcp_mux=yes
rtp_symmetric=yes
force_rport=yes
rewrite_contact=yes
direct_media=no
```

- **`ice_support` belongs to accounts whose phone has ICE on, and to no others.** When Asterisk 22 calls a phone that answers without ICE by an
  account that has it, that phone hears the caller but is not heard: so it went in our test. This goes for a version of your app without ICE too. Expect the same of a desk phone without ICE, which we have not tried.
- **`rtcp_mux`** puts RTCP on the port of the media, so that there is one pair to find instead of two.
- **The next three** let SIP and media reach a phone behind a router also in a call without ICE. They suit the accounts without `ice_support` too.
  `direct_media=no` keeps the media going through Asterisk.
- **For phones in networks that block UDP** Asterisk needs a transport over TCP or TLS as well, and the app sets the same one. For
  TLS ([SIP over TLS](tls.md)) the certificate has to be for the name that the app gives as its domain:

  ```ini
  ; pjsip.conf, beside the transport that you have
  [transport-tls]
  type=transport
  protocol=tls
  bind=0.0.0.0:5061
  cert_file=/etc/asterisk/keys/fullchain.pem
  priv_key_file=/etc/asterisk/keys/privkey.pem
  method=tlsv1_2
  ```
- **An Asterisk that is itself behind a router** we have not tested. We test with Asterisk 22 at an address that the phone, or its TURN server, reaches.

### See whether it works

From the network that the phones will be in, with the [`wisesip` CLI](#try-it):

```bash
wisesip stun turn.example.com
```

prints the public address when the server can be reached over UDP. Then a call that can go through the relay only, to an extension that answers by itself (here an echo test):

```bash
wisesip call 9001 --user 1001 --password <password> --domain sip.example.com --duration 10 \
  --ice relay --turn turn.example.com --turn-user anna --turn-password <password>
```

- **`ICE local=…`** with an address of the TURN server: the call goes through it. (Behind the `external-ip` line, the PBX and so this line may have its private address.)
- **`FAILED relay: there is no relay`:** the server was not reached, did not take the user name and password, or had no relay left to give; or, over TLS, its certificate was not accepted. With
  `verbose` in its configuration, coturn's log tells of a wrong password: `credentials are incorrect`.
- **No `ICE` line, and `rtp_received=0` in the last one:** the server gave a relay, but nothing came back through it. If coturn's log has
  `peer IP … denied`, it refuses to send to the PBX. If not, look at the firewalls between the two.
- **No `ICE` line, but packets received:** the call has sound, without ICE. Usually the account has no `ice_support` in the PBX.

Then the same with `--turn-tls` in place of `--turn`, and with `--transport tls`.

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
  there, and few routers take it back in. For such a server leave out `--stun`, and a TURN server over UDP too, which tells the public address
  as well, or turn ICE off.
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
  took. Only a phone that [follows the device's network](#when-the-phone-changes-networks) chooses again.
- **In Asterisk,** `rtp_ipv6=yes` on the endpoint makes it offer both.

## When the way is lost

Each side asks the other every 4 to 6 s whether it still wants the media, on hold too (RFC 7675). Only a signed answer counts.

- **After 15 s without an answer** the CLI prints `ICE interrupted stream=audio` (or `video`). When answers come again before the 30 s are
  over, it prints `ICE restored`. A break of a few seconds is not told.
- **After 30 s** the phone sends no more media on that stream, and answers that come later do not change that.
- **The call ends** with `reason=media-timeout`: 30 s after the last sound, and 60 s after the last answer on hold, or when the
  far end is still heard but wants or gets nothing from us. The limit of 30 s is the one of `--media-timeout`; with `0` the call stays up. A video whose way alone is lost does not end the call.
- **The phone starts ICE again** when the app says that it is [in another network](#when-the-phone-changes-networks), and only then. A way that
  is lost in the network where the phone stays is not looked for again.

An app gets these, with the stream, as `IceInterrupted`, `IceRestored` and `IceFailed` in the call's progress and among the events of
the Core's phone, and [in C](#from-c) as changes of the call.

## When the phone changes networks

A phone that goes from Wi-Fi to mobile data has another address there, and its connection to the SIP server is gone. By default the phone
stops then: `Stopped` is its last event, and its calls end. With the setting below it goes on, with ICE and without, over UDP, TCP and
TLS, with every kind of keys.

**What we tried:** calls with ICE through Asterisk from behind one router to behind another, over UDP and TCP without keys, and over TLS
with DTLS keys and video. On an Android emulator, a video call through a TURN server over UDP went on from Wi-Fi to the mobile network and back.
On a real iPhone and a real Samsung phone, calls with ICE over TLS without media keys went on when Wi-Fi was switched off by hand, with less
than 10 s without sound; with the setting off they died. Those were our sample apps, open on the screen, with made-up sound instead of the
microphone, and each kind of call was made only once or twice. Calls without ICE and those with keys in the description moved only in tests on one
machine. Not tried yet: a call with DTLS keys but without ICE; on real phones also a call with media keys, the way back to Wi-Fi, and
Expo on Android. A move between a network with IPv4 and one that has IPv6 only was not tested as such. The iPhone's mobile network may have
been one: there it reached the server by a host name, but not by its IPv4 address.

**In Swift, Kotlin and Expo the setting is all.** The SDK watches the networks of the device itself, for as long as the phone runs:

| | The setting |
| --- | --- |
| Swift | `followsNetworkChanges: true` in the `Account` |
| Kotlin | `followsNetworkChanges = true` in the `Account` |
| Expo | `followsNetworkChanges: true` in the account |

- **What counts as another network:** the one that the system now prefers is another one, or all addresses of the device in it are new. A
  network that comes back after there was none counts as well. An address that comes beside a kept one does not, nor does the loss of a
  network: the phone waits for the next.
- **On Android** the SDK's manifest declares `ACCESS_NETWORK_STATE`, which is granted at install without a prompt. The phone needs a
  `Context` for it: `Phone.register` and `Accounts` without one refuse such an account with `PhoneError.InvalidArgument`.
- **An app that iOS or Android has suspended** sees no change until it runs again.
- **An older native part of the Expo module** refuses an account with the setting with `unsupported`.
- **An account that was saved** by an earlier version has it off.

**With C, .NET and Python the app has to say it.** Nothing there watches the networks of the device. Turn the setting on when the phone
starts, and call the function each time the device can use another network. Don't wait for the phone to notice: over TCP and TLS it can
take long until a connection to a network that is gone counts as lost.

| | The setting | Another network is there |
| --- | --- | --- |
| C | `network_changes = WS_NETWORK_CHANGES_ON` in `WsPhoneConfig` | `ws_phone_network_changed(phone)` |
| .NET | `FollowsNetworkChanges = true` in the `Account` | `phone.NetworkChanged()` |
| Python | `follows_network_changes=True` for `Phone` or `Account` | `phone.network_changed()` |

The `wisesip` CLI does not have it.

- **The phone connects anew,** from a new socket, and registers again: the app gets another "registered" event. It takes its old address back,
  so that a new call does not ring there.
- **Each call goes on:** the phone sends the far end a new description, with its new address and, with ICE, new credentials and candidates.
  In our tests between routers with Asterisk the sound was nearly always back within 0.3 s, with DTLS keys and video too, and the keys
  stayed the same. Where the other phone of the call changed networks as well, and came back 1 s later, it took up to 1.5 s.
  On the two real phones the sound was away for up to about 2 s at a time.
- **Without a connection the phone waits 30 s** for the word of another network, or since the last one, and tries to connect until
  then. After that it stops as without the setting. Over UDP there is no connection to lose: the phone stops when a registration gets no
  answer for 32 s. Several networks in a row are one move, to the last.
- **A call without sound still ends** after the time of its media timeout, 30 s by default, as [above](#when-the-way-is-lost). So does one whose far end
  refuses the new description.
- **In between,** a hang-up ends the call here at once, or within 2 s if it was already on its way, and the far end is told once there is a
  connection (over UDP, if that is within 32 s). A hold or a resume waits for the new network. A new call or a message fails at once. A
  call that rings here is told as missed. One of ours that nobody has answered yet ends here, while the far end may ring on until the
  server gives up.
- **While ICE still looks for a way** the phone waits until that is over, up to 15 s, and then moves the call.
- **A phone that never was registered** does not wait: it fails as without the setting when its first connection or registration does.

## A call through a relay

```bash
wisesip call 1003 --ice on --stun stun.example.com --turn turn.example.com --turn-user anna --turn-password <password> ...
```

- **The server** is `host` or `host:port` (3478 when the port is left out) and speaks TURN with a long-term user name and password, as
  coturn does with `lt-cred-mech`. Tested with coturn 4.18. Without `--stun` it tells the phone its public address too, over UDP.
- **The relay is the last choice.** ICE takes it when no direct pair works. A direct pair that is slow to answer can lose to it.
- **The audio and the video have a relay each,** and one more each for RTCP when it has a port of its own.
- **A relay costs its owner traffic**, so a phone asks for one only when a call begins, and gives it back when the call is over or
  is refused. It is held, without media, for the length of a call that goes directly.
- **With a far end without ICE** the phone gives its relay back, and tells it to send to the public address, or to the phone's own; the offer
  of a call that goes out still lists the relay for ICE. With ["relay only"](#relay-only), and where only the relay has an address
  [of the family](#ipv4-and-ipv6) that the far end needs, it is the relay's address, and the phone keeps it.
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
- **UDP comes first.** The phone connects over TCP and TLS only when no TURN server has answered over UDP within 0.2 s, when all of
  them have refused, or when none is given, and takes the first relay that it gets. Without an answer over UDP the call begins 0.2 s later, and the time to connect. With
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

These fields were added at the end of `WsPhoneConfig`, so a program that was compiled with an older `wisesip.h` has phones without ICE, as before.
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
  `normal` for a call without ICE as well, and while a way is still looked for. A call that ends for want of one has the same end reason as a
  call that has gone silent.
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
- **The text that a server or an account prints** has no password.

## Limits

- **With the CLI a call does not move to another network.** In C, .NET and Python the app itself has to
  [say when to](#when-the-phone-changes-networks). On iOS and Android it has been tried on one real phone each, from Wi-Fi to mobile data.
  On iOS the SDK does not notice a change to another Wi-Fi network where the device has the same address as before, unless iOS reports
  mobile data, or no network at all, in between.
- **Tested with** Linux routers, coturn 4.18, Asterisk 22 and WiseSip itself at the far end. Other routers, TURN servers, PBXs and phones have not been tried.
- **One address of each family:** a phone offers the address from which it reaches its SIP server and, of the other family, that of its default
  route. If the way to the SIP server is a VPN, the far end learns the phone's address in it. It offers none of any other network: two phones that
  share only such a one take the way through the router or the relay.
- **ICE itself goes over UDP only.** TCP and TLS lead to the TURN server, not to the far end (no RFC 6544), and there is no TURN over DTLS. All addresses are in the
  offer and the answer: none come later (no trickle ICE, RFC 8840).
- **Nothing tells the app why it got no relay,** such as a wrong password or a certificate that is refused.
- **On iOS and Android, TURN over TLS needs `caFile`,** also for a server with a public certificate. The push store on Android does not keep
  `caFile`, so a phone that a push has started there goes without such a server.
- **With SIP over UDP** a long offer may not arrive, and [some ways over IPv6](#ipv4-and-ipv6) are left out. SIP over TCP or TLS has neither limit.
- **A relay over TCP or TLS that stalls** can deliver [sound late](#where-udp-is-blocked).
- **STUN and TURN are signed with our own HMAC-SHA1 and MD5,** which nobody outside has audited. They never protect the sound or the
  picture: that is what [encrypted media](srtp.md) is for.

Why it is built this way is in [ADR 0012](adr/0012-nat-traversal.md).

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
| `move-plain` | Ten phones on the C interface, over UDP and TCP, have a call with Asterisk each when their device leaves its network for one behind another router, and then goes back. Each time the sound of every call is back within 5 s, in the same call with new credentials and ports, and every phone is registered again. Afterwards each takes a new call. Two more phones lose their connection and are told of no network: the one without the setting stops at once, the other after 30 s |
| `move-dtls-video` | The same over TLS with DTLS keys; the phones call each other through Asterisk, with video, which goes on as well. In the first move one phone of each call is told a second after the other |
| `path-cut` | Calls that nobody holds, that we hold and that the far end holds go on after a break of 2 s. When the way is gone for good, each end is told once, sends no media after 30 s and ends its call by itself. A call begun then is told that ICE found no way |

`scripts/verify-sdks.sh ice-swift ice-kotlin ice-expo-ios ice-expo-android` makes a video call from each sample app, on the iOS simulator and an
Android emulator, with "relay only": through an Asterisk and a coturn of its own, in Docker. The descriptions that the app sends name the
relay alone, all of its media goes through it, and each end gets the sound and the pictures of the other. The Expo app then makes a second call
with a TURN server that its phone was given while it ran. `scripts/verify-sdks.sh ice-dotnet ice-python` makes the same call from a small
program on the .NET SDK, in Docker, and one on the Python SDK, on this machine. Each must also hear the tone of the other end.

`scripts/verify-sdks.sh move-kotlin` switches the Wi-Fi of an Android emulator off during a call and on again 15 s later. After both changes the app
and the far end must hear each other again within 10 s, in the same call; with the setting off that call must end.

The code is in `crates/wisesip-ice` (STUN, TURN and the ICE agent, with no sockets), `crates/wisesip-sdp/src/ice.rs`,
`crates/wisesip-core/src/ice.rs`, `crates/wisesip-core/src/gather.rs`,
`crates/wisesip-core/src/path.rs`, `crates/wisesip-core/src/follow.rs`, `crates/wisesip-core/src/moving.rs`, `crates/wisesip-core/src/line.rs`, `crates/wisesip-core/src/network.rs` and
`crates/wisesip-core/src/socket.rs`.
