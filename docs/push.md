# Push: a phone that rings when the app is closed

Three steps: run the gateway, add a few lines to the iOS app, add a few lines to the Android app. Then check it.
Background (what the gateway does, why): `docker/gateway/README.md`.

## 1. Run the gateway

The gateway knows the PBX only by its UDP address and port, and SIP over UDP can be forged by anyone on a network that
does not filter source addresses: **firewall UDP port 5090 to the PBX and to the phones.** The gateway also keeps at most
3 waiting calls per user and 256 in total, and lets the PBX start at most 30 new calls for sleeping apps in 10 seconds; it
refuses the rest with 503.

The gateway sits next to your PBX and needs UDP port 5090, a DNS name and, for real pushes, Apple's key file and
Google's service-account file. The five commands, from a checkout of this repository (the full table of settings is in
`docker/gateway/README.md`):

```sh
cd docker/gateway
cp gateway.example.toml gateway.toml && cp push-sender.example.toml push-sender.toml
$EDITOR gateway.toml push-sender.toml     # public_host, pbx; the [apns] and [fcm] sections (key files go into secrets/)
docker compose build
docker compose run --rm gateway doctor --config /etc/wisesip/gateway.toml
docker compose up -d
```

Without Apple's and Google's files you can still try everything except the real push: in `gateway.toml` set
`push_url` to a web address of your own that accepts a JSON POST (a "webhook"); the gateway then sends each push there
instead of to the push sender, and you read it by hand. It must also answer `GET /healthz` with 200: `doctor` asks that
of the host and port in `push_url`.

## 2. iOS

1. In Xcode, target, Signing & Capabilities: add **Push Notifications** and **Background Modes** with *Voice over IP*
   (no sample app in this repository has either now).
2. Apple's key into the gateway: create an APNs key in your Apple developer account, put `AuthKey_XXXXXXXXXX.p8` into
   `docker/gateway/secrets/`, and fill `[apns]` of `push-sender.toml` (`key_path`, `key_id`, `team_id`).
3. The line at launch and the sign-in (package `WiseSipPush`):

```swift
import WiseSipPush

PushCalls.shared.install(gateway: URL(string: "https://gateway.example.com")!)   // once, at the app's start
let phone = try await PushCalls.shared.signIn(Phone.Account(user: "1045", password: "secret", domain: "pbx.example.com"))
```

`PushCalls.shared.phone` is the phone to show; it is nil while the app sleeps.

No sample app shows push on iOS any more: the iOS quickstart that did was deleted on 2026-12-10, and the Expo sample has no push or
CallKit. The Swift package's unit suites still cover push; the end-to-end check is debt T56 in `specs/platform-sdks/debt.md`.

The gateway's address must be HTTPS on both platforms, because the sign-in carries the SIP password and the answer names the
phone's SIP server. The one exception is a debug build, which may use plain http to this machine: `http://localhost:<port>` or
`http://127.0.0.1:<port>` on iOS (a local test gateway), `http://10.0.2.2:<port>` or `http://localhost:<port>` on
Android. `signIn` throws before any request leaves when the address breaks the rule.

## 3. Android

1. In the Firebase console add your app (its package name), download `google-services.json` and put it in the app module's
   folder (the Android quickstart: `platforms/android/sample/`). Without that file the app builds and runs, and push is off.
2. Google's file into the gateway: Project settings, Service accounts, Generate new private key; put it into
   `docker/gateway/secrets/` and fill `[fcm]` of `push-sender.toml`.
3. Add `implementation(project(":wisesip-push"))`, the Google services plugin, and the gateway's address in the manifest,
   then sign in:

```xml
<meta-data android:name="org.wisesip.push.gateway" android:value="https://gateway.example.com" />
```
```kotlin
PushCalls.signIn(Account("1045", "secret", "pbx.example.com"))   // a suspend function; PushCalls.phone is the phone to show
```

The quickstart takes the address as an extra instead:
`scripts/run-android-quickstart.sh user=1045 password=secret server=pbx.example.com gateway=https://gateway.example.com`.
A debug build may use plain `http://10.0.2.2:<port>` (the emulator's name for your computer); a release build needs HTTPS.

Sign-out removes the device at the gateway. When the gateway does not confirm (no network, an error), the app keeps the sign-in's
secret and a pending-delete record on both platforms, and retries at the next launch and at the next `signIn` until the gateway
answers; the phone stays stopped meanwhile. On Android `signOut` throws the failure; on iOS it returns and the retry runs by itself.

## Check it works

```sh
cd docker/gateway
docker compose run --rm gateway doctor --config /etc/wisesip/gateway.toml --user 1045 --password secret
curl https://gateway.example.com/healthz
docker compose exec push-sender wisesip-push-sender test-push --config /etc/wisesip/push-sender.toml \
    --platform apns --token <the phone's push token> --topic <the app's bundle id>      # apns; for Android: --platform fcm --token <token>
```

`doctor` prints one line per check and exits 0 when none says `FAIL` (what each `FAIL` means: `docker/gateway/README.md`).
`/healthz` only says the gateway is up (a bare 200). The number of devices, the PBX state, `failed_tokens` and `token_invalid` are on `/status`, which Caddy does not route: read it on the gateway's host with `docker compose exec gateway curl -fsS http://127.0.0.1:8080/status`. `test-push` sends one real push; the phone must show its
wake-up (the app starts in the background).

## What a failure looks like

| On the phone | Cause |
|---|---|
| `signIn` throws `NotRegistered` (Android), or fails (iOS) | The PBX refused the user name or password (the gateway answered 401). |
| Android `signIn` throws `InvalidArgument` | The gateway's address is not HTTPS (a release build) or the gateway did not accept the request (400). |
| iOS `signIn` throws a `GatewayError` with no status, "must be https" | The gateway's address is not HTTPS (http works only to localhost or 127.0.0.1 in a debug build). |
| Android `signIn` fails with a Firebase error | The app has no `google-services.json`: no push token. |
| iOS `signIn` throws `noPushToken` | The app has no Push Notifications capability, or the phone did not give a PushKit token within 15 s. |
| iOS `signIn` throws `notInstalled` | `install(gateway:)` was not called at the start. |
| `signIn` takes about 10 s and then fails | The gateway could not reach the PBX (it answers 504): check `pbx` in `gateway.toml`. |
| The caller hears ringing for 25 s, then the call fails with 480 | The app never woke and registered: no push arrived (`test-push`; `/healthz` `/status` `failed_tokens` above 0), or the app did not start its phone. |
| Nothing rings and `/status` shows `token_invalid` above 0 | Apple or Google no longer accept the push token (wrong key, wrong bundle id or sandbox/production mix, app reinstalled): sign in again. |
| The app is asleep, the call fails at once | `push_url` is not set in `gateway.toml`. |
