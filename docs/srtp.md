# Encrypted media

Back to the [README](../README.md).

WiseSip can encrypt the audio and video of a call with SRTP. It is **off by default** and is set for each account. It needs
[SIP over TLS](tls.md), because the keys, or what proves whose they are, travel in the signalling.

Encrypted chat is something else: see [ADR 0010](adr/0010-sip-messaging-and-e2e.md).

## The two settings

**Media encryption** says whether calls are encrypted:

| Value | A call you make | A call that comes in |
| --- | --- | --- |
| Off (default) | Plain RTP | Plain RTP; an offer that takes only encrypted media is refused (488) |
| Optional | Encrypted when the other side takes the key exchange that is set, else plain or refused | Encrypted when the offer has keys that WiseSip can use; else plain, if the offer allows it |
| Required | Encrypted; it ends if the answer is plain | Encrypted; an offer without usable keys is refused (488) |

**Key exchange** says how the calls **you make** agree on the keys:

| Value | How | Who can read the keys |
| --- | --- | --- |
| SDES (default) | In the signalling (`a=crypto`, RFC 4568) | Every SIP server the call passes, and anyone on a part of the way that is not over TLS |
| DTLS | By a DTLS 1.2 handshake on the media path (RFC 5764) | Only the two ends of the media |

A call you make asks for this one way only and does not fall back to the other. When the other side knows only the other way, an
Optional call is plain, or refused if that side insists on encryption, and a Required call fails. So set the one that your PBX uses.

An incoming call is answered with the keys that its offer asks for, SDES or DTLS. So choosing DTLS does not keep an incoming call
from using SDES. When an offer has both, WiseSip takes the one that is set.

## What it protects, and what it does not

- **A PBX that carries the media can decrypt it.** Asterisk is one end of the media for each phone: it decrypts what one sends and
  encrypts it again for the other. Each phone's settings cover only its own way to the PBX: the other phone's may be plain.
- **TLS is checked on the first hop only.** WiseSip knows that its own connection to the SIP server is over TLS, not how the server
  passes the call on. Over UDP or TCP from there, anyone on the way can read SDES keys and change the signalling, as in the next
  points.
- **Optional can be made plain.** A SIP server on the way can take the keys out of the signalling, and the call is then plain. Use
  Required where a plain call is not acceptable.
- **The app cannot tell.** The SDKs and the CLI do not say whether an Optional call is encrypted. With Required, every connected call is.
- **DTLS trusts the signalling too.** The other side's certificate is checked against the fingerprint in the signalling, so a SIP
  server that changes the fingerprint can put itself in between.
- **An encrypted call stays encrypted.** A change during the call that would make it plain is refused, also with Optional. New keys
  from the other side are followed.
- **Video is never less protected than audio.** In an encrypted call, video without usable keys is left out and the call goes on
  with audio.

## In each SDK

| SDK | Settings on the account | Encryption without TLS |
| --- | --- | --- |
| [Swift](swift-sdk.md) | `mediaEncryption: .required`, `keyExchange: .dtls` | The registration fails and says why |
| [Kotlin](../platforms/android/README.md#tls-and-messages) | `mediaEncryption = MediaEncryption.Required`, `keyExchange = KeyExchange.Dtls` | The registration fails and says why |
| [Expo](../platforms/expo/README.md) | `mediaEncryption: 'required'`, `keyExchange: 'dtls'` | The registration fails and says why |
| [.NET](../platforms/dotnet/README.md#tls-and-encrypted-media) | `MediaEncryption = MediaEncryption.Required`, `KeyExchange = KeyExchange.Dtls` | `PhoneException` with `PhoneError.Unsupported`; no phone starts |
| [Python](../platforms/python/README.md#tls-and-encrypted-media) | `media_encryption="required"`, `key_exchange="dtls"` | `ValueError`; no phone starts |
| C ABI | `WsPhoneConfig.media_encryption = WS_MEDIA_ENCRYPTION_REQUIRED` (or `WS_MEDIA_ENCRYPTION_OPTIONAL`), `key_exchange = WS_KEY_EXCHANGE_DTLS` | `WS_REG_FAILED` with the reason "media encryption needs SIP over TLS" |
| CLI | `--media-encryption required`, `--key-exchange dtls` | The command fails and says why |

For a server with a private CA, every SDK takes a CA file except Python, where the environment variable `SSL_CERT_FILE` names it.
That variable replaces the system's certificates for the whole process; see the Python guide.

## Limits

- **DTLS and NAT.** Asterisk without ICE sends its side of the handshake only to the address in the phone's offer or answer, so a
  phone behind NAT gets no keys and the call ends. Use ICE there
  ([Calls through NAT](nat.md)), which the SDKs for .NET and Python do not have yet, or SDES.
- **Suites.** `AES_CM_128_HMAC_SHA1_80` is what SDES offers name; `AES_CM_128_HMAC_SHA1_32` is taken too.
- **SDES keys with a lifetime or an MKI are not taken.** A call with a phone that sends only such keys fails with Required. It mostly
  fails with Optional too: only an incoming call whose offer also allows plain media goes on, plain.
- **DTLS needs RTP and RTCP on one port** (`a=rtcp-mux`) and a SHA-256 fingerprint. With SDES they keep a port each. When the other
  side answers an Optional DTLS offer with plain media, they share a port if its answer says so too. That lasts until the other side
  sends an offer of its own, such as a hold: our answer goes back to a port each.
- **Interoperability.** Only Asterisk has been tested. The SDKs have made encrypted calls from the iOS Simulator, an Android
  emulator, macOS and Linux, not from a phone, and none has been tried with an incoming encrypted call from a live PBX.
- **No outside review.** The SRTP framing is our own code, on RustCrypto's AES and HMAC-SHA1; the DTLS handshake is OpenSSL's. Why, and
  how each is checked, is in [ADR 0011](adr/0011-media-crypto-plugins.md).

## Try it

With the test PBX (extensions 1231 and 1232 take only media encrypted with SDES keys):

```bash
scripts/run-pbx.sh
cargo build --release -p wisesip-cli
```

In one terminal, a phone that answers one call:

```bash
target/release/wisesip listen --user 1232 --password test1232 --domain 127.0.0.1 --port 5071 \
  --transport tls --ca-file docker/asterisk/tls/ca.pem --media-encryption required \
  --auto-answer --max-calls 1 --audio-source tone:880
```

In another, the call:

```bash
target/release/wisesip call 1232 --duration 5 --user 1231 --password test1231 --domain 127.0.0.1 --port 5071 \
  --transport tls --ca-file docker/asterisk/tls/ca.pem --media-encryption required --audio-source tone:440
```

With `--media-encryption off` the PBX refuses the call.

## The live checks

`scripts/verify-srtp.sh <mode>` makes one call through the test PBX and checks a capture of its packets: all of the media must be
encrypted. In the plain modes it checks instead that neither phone encrypted or decrypted a packet:

| Mode | The call |
| --- | --- |
| `sdes-audio` | Required, SDES, audio only |
| `sdes-video` | Required, SDES, audio and video |
| `sdes-hold` | The same with a hold and resume |
| `optional-required` | Optional; the PBX takes only encrypted media |
| `optional-optimistic` | Optional; the PBX takes keys in an offer that also allows plain media |
| `optional-plain` | Optional; the PBX has no SRTP, so the call is plain |
| `dtls-audio` | Required, DTLS, audio only |
| `dtls-video` | Required, DTLS, audio and video |
| `dtls-hold` | The same with a hold and resume |
| `optional-dtls` | Optional, DTLS; the PBX takes only encrypted media |
| `optional-dtls-plain` | Optional, DTLS; the PBX has no SRTP, so the call is plain |

`scripts/verify-sdks.sh` has a stage for each SDK that makes one SDES and one DTLS video call from an app: `srtp-swift`,
`srtp-kotlin`, `srtp-expo-ios`, `srtp-expo-android`, `srtp-dotnet` and `srtp-python`. Their DTLS calls use a helper beside Asterisk
(`scripts/lib/dtls-reflector.py`) that stands in for ICE, which these calls do without.

## Builds

The Cargo features `srtp` and `dtls` of `wisesip-cli` and `wisesip-abi` are on by default. `dtls` builds OpenSSL from source, which
makes the first build longer. A build without a feature refuses the setting that needs it.
