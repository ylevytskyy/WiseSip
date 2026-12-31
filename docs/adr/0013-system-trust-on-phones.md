# 0013 — Trust on phones: Apple judges on iOS, Android's list is read through JNI

On iOS and Android WiseSip found no roots and said nothing about it, so every server was "from an unknown issuer" unless the app shipped the file of its CA. `rustls-native-certs`, which reads the system's roots on macOS, Linux and Windows, finds none on either and reports no error. Decided on 2026-12-31: a small check of our own for each of the two systems, without a new library. How it behaves is in [SIP over TLS](../tls.md#ios-and-android).

**iOS: the system judges.** Apple gives apps no list of its roots. The only way to use them is to hand the server's certificate to the Security framework, so a verifier of ours in `wisesip-tls-rustls` does that. The signatures of the handshake are still checked by rustls, and the name a second time by webpki. The CAs in `caFile` are judged by webpki alone, as on every other platform, and Apple is asked only if that refuses: trusted by either is trusted, as with one list. A refusal has the reason it has elsewhere: a fault that webpki finds, such as the dates, is told before Apple's. Apple names only one of several faults, so after a refusal the verifier asks it again: whether the name alone is wrong, and whether the issuer is unknown. Those answers never make a certificate trusted. What only Apple refuses, such as a certificate that is valid for too long or one it cannot parse, is told as "the TLS handshake failed", whatever the name.

**Android: the system lists.** The key store `AndroidCAStore` has the roots, and webpki checks against them, as on Linux. It is a Java class, so `wisesip-jni` reads it and gives `wisesip-tls-rustls` the function that does; that crate stays free of JNI and of `unsafe`. The function uses classes of the system only, so any thread can call it and no shrinker breaks it. It runs for every connection, not once, so a root that the owner of the phone switches off counts from the next one, in a phone that is already running too.

**No TLS session is resumed on a phone**, because nobody verifies the certificate of a resumed session, and a CA that has been switched off since would still count. A new connection costs a full handshake.

**CAs that the owner of the phone added are not trusted on Android.** That is Android's own rule for apps since version 7, and those CAs are how traffic is read by others. An app that needs one names it in `caFile`. On iOS the system decides, and it does trust a CA that the owner has installed and switched on.

**An empty list is an error, on every platform:** "loading the OS trust roots: none found". On Linux and Windows a system without any roots used to give "unknown issuer" at the first connection instead. With a `caFile` the phone goes on with that file alone, as before, and a server it then refuses as "from an unknown issuer" is refused with the reason why the system's roots are missing.

**What lost:**

- **`rustls-platform-verifier`** asks the system on both. It worked in our test on iOS. On Android it needs a Kotlin part of its own in every app and the app's context before the first connection, and it adds libraries.
- **Android's certificate folder** needs no Java. But it does not follow the phone's settings: in our test a root that had been switched off was still there.
- **A list of roots inside WiseSip** would age with the app, and would ignore the phone's settings on both.

**What it costs.** Some code of ours decides whom a phone trusts. On Android nobody asks whether a certificate was revoked, as on Linux; on iOS the check may not go to the network, so that a call does not wait for a third party, and knows only what the phone or the server has. A C app on Android without `wisesip-jni` has no reader: it gets an error, "loading the OS trust roots: nothing in this app reads them", unless it names a `caFile`.

**Enforcement.** The verifier's tests judge a recorded public certificate at fixed times, on macOS too. `scripts/verify-mobile-tls.sh` has a phone on the iOS simulator and one in an app on an Android emulator reach a public server without `caFile`, and a server with a private CA only with it. `crates/wisesip-tls-rustls/tests/phones.rs`, which that script runs on both, checks that no session is resumed, and on Android that a root switched off between two connections counts. That WiseSip follows the real settings of Android was checked by hand on 2026-12-31, in an app on the emulator: a root that was switched off was refused, and so was a CA added by the owner.
