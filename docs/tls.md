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
.NET `Transport.Tls` with `Account.CaFile` ([.NET](../platforms/dotnet/README.md#tls-and-encrypted-media)).
Each account also has `mediaEncryption` and `keyExchange`, for encrypted media over TLS. The test
PBX's certificate names `localhost`, `127.0.0.1` and `10.0.2.2`, so an Android emulator reaches it over TLS too.

TLS encrypts the signalling only. Media is plain RTP unless the account asks for encrypted media (SRTP);
with `optional` it can still be plain, when the other side does not encrypt. `scripts/verify-tls.sh`
registers over TLS, checks that an untrusted CA is refused and makes a video call between 1001 and 1003.
