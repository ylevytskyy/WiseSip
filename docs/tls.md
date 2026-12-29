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

WiseSip does not find the operating system's roots on iOS and Android yet. An app there trusts only the CAs in the file that `caFile`
(in C: `ca_file`) names. Without that file no server is trusted, not even one with a certificate from a public CA: the connection fails
with "unknown issuer". So ship a PEM file with the root of your server's CA and name it in the account. This is so for SIP over TLS and
for a [TURN server over TLS](nat.md#from-swift-kotlin-and-expo). On macOS, Linux and Windows the system's roots are used.

TLS encrypts the signalling only. To encrypt the audio and video of calls too, see [Encrypted media](srtp.md).

`scripts/verify-tls.sh` registers over TLS, checks that an untrusted CA is refused and makes a video call between
1001 and 1003.
