# SIP over TLS

Back to the [README](../README.md).

The signalling can run over TLS (port 5061 by default; the test PBX listens on 5071). The CLI takes
`--transport tls` and, for a server whose certificate the system does not trust, `--ca-file <pem>`
(default: the operating system's roots); the certificate and its host name are always verified:

```bash
scripts/run-pbx.sh
wisesip register --user 1001 --password test1001 --domain 127.0.0.1 --port 5071 \
  --transport tls --ca-file docker/asterisk/tls/ca.pem
```

Through the C ABI set `WsPhoneConfig.transport = WS_TRANSPORT_TLS` and, for a private CA, `ca_file`.
Both need the `tls` Cargo feature of `wisesip-cli` and `wisesip-abi`, which is on by default; a build
without it fails to connect with "no TLS provider in this build".

The SDKs: Swift `Phone.Transport.tls` with `Phone.Account.caFile`; Kotlin `Transport.Tls` with `Account.caFile`
([Android](../platforms/android/README.md#tls-and-messages)); the Expo module `transport: 'tls'` with `caFile`;
.NET `Transport.Tls` with `Account.CaFile` ([.NET](../platforms/dotnet/README.md#tls-and-encrypted-media));
Python `transport="tls"`, with the environment variable `SSL_CERT_FILE` for a private CA
([Python](../platforms/python/README.md#tls-and-encrypted-media)). The test
PBX's certificate names `localhost`, `127.0.0.1` and `10.0.2.2`, so an Android emulator reaches it over TLS too.

## iOS and Android

A server with a certificate from a public CA needs no `caFile` (in C: `ca_file`) on a phone either: iOS and Android say whom to
trust, as macOS, Linux and Windows do. `caFile` names a private CA, which is trusted besides those. This is so for SIP over TLS and for a
[TURN server over TLS](nat.md#from-swift-kotlin-and-expo). Why the two systems are asked in different ways is in
[ADR 0013](adr/0013-system-trust-on-phones.md).

- **iOS** gives apps no list of its roots, so Apple's own check judges the certificate. It asks more than ours: a public certificate that is
  valid for too long, for example, is refused, with "the TLS handshake failed" and Apple's reason. A server whose CA is in `caFile` is
  held only to the rules of the other systems. A CA that the owner of the phone has installed and switched on is trusted, as iOS itself does.
- **Android** gives a list, and WiseSip checks the certificate against it itself. The list follows the phone's settings: a CA that its owner
  has switched off is not trusted from the next connection on. One that the owner or a company has added is not trusted either, so name it in `caFile`.
- **Revoked certificates:** Android is not asked about them. On iOS WiseSip does not let the check go to the network, so only
  what the phone already knows, or the server sends along, counts.
- **A C app on Android** without WiseSip's JNI library has nothing that can read the list, and needs `ca_file`. Without it the connection
  fails with "loading the OS trust roots".

`scripts/verify-mobile-tls.sh` checks this on the iOS simulator and an Android emulator, against a public server and one with a CA of its own.

TLS encrypts the signalling only. To encrypt the audio and video of calls too, see [Encrypted media](srtp.md).

`scripts/verify-tls.sh` registers over TLS, checks that an untrusted CA is refused and makes a video call between
1001 and 1003.
