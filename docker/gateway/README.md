# Run the Push Gateway

The Push Gateway lets a phone ring when its app is closed. It sits next to your PBX, registers at the PBX as each
user who signs in, and when a call comes for an app that sleeps it sends a push, waits for the app to wake and
register, and hands the call over. This directory is everything you deploy: one image holding the gateway and the
push sender, and a compose file with three services (the gateway, the push sender, Caddy for HTTPS).

## What you need

- A host the phones can reach on **UDP port 5090** (SIP) and on **TCP ports 80 and 443** (HTTPS), with Docker and the
  Compose plugin. The PBX must be able to send UDP to the same host on port 5090.
- The gateway knows the PBX only by its UDP address and port, and SIP over UDP can be forged by anyone on a network that
  does not filter source addresses: **firewall UDP port 5090 to the PBX and to the phones.** The gateway also keeps at most
  3 waiting calls per user and 256 in total, and lets the PBX start at most 30 new calls for sleeping apps in 10 seconds; it
  refuses the rest with 503.
- Enrolment attempts are limited. The lockout is **per user**: after 5 failed sign-ins of one user name (the PBX refused the password or did not answer) in 60 seconds, a further sign-in of that name is refused with 429 for the rest of the window, from any address, so anyone who knows a user name can keep that user from signing in by guessing wrongly; a successful sign-in does not count toward it, and wake-ups and phones already enrolled are not affected. Separately, every attempt counts toward 30 per source address in 60 seconds. A refused attempt is answered 429 ( nothing is sent to the PBX), and at most 16 at once (answer 503). Behind Caddy the source is the address Caddy puts last into `X-Forwarded-For`; an IPv6 client counts as its /64. The gateway remembers at most 4096 users and 4096 sources: when a table is full, the entry with the oldest attempt is forgotten to make room, so a flood from many addresses never locks new users out. `X-Forwarded-For` is believed from a peer on a loopback or private address (the shipped compose: the peer is Caddy). If anything else can reach port 8080 from a private address, set `trusted_proxies` in `gateway.toml` (addresses or CIDRs, see `gateway.example.toml`): then only those peers are believed. Every attempt that is let through is a REGISTER from the gateway's one address at your PBX, so a PBX that bans an address after failed logins can still ban the gateway: tell its operator to whitelist the gateway's address or to set the ban threshold above 5 per user per minute.
- A **DNS name** that points at that host. Caddy gets the HTTPS certificate for it by itself.
- Your **PBX's address** (host and SIP UDP port), and the SIP user names and passwords of your users.
- For iPhones: Apple's **key file** (`AuthKey_XXXXXXXXXX.p8`), the key id and your team id.
- For Android phones: Google's **service-account file** of your Firebase project (a JSON file).

Keep the key files out of version control. They are mounted into the push sender from the `secrets/` directory next
to `compose.yml`; they are never part of the image.

## From nothing to a passing doctor

Run these five commands in this directory (`docker/gateway` of the repository):

```sh
cd docker/gateway
cp gateway.example.toml gateway.toml && cp push-sender.example.toml push-sender.toml
$EDITOR gateway.toml push-sender.toml          # see the table below
docker compose build
docker compose run --rm gateway doctor --config /etc/wisesip/gateway.toml
```

The last command prints one line per check and exits 0 only when none says `FAIL`. Then start everything:

```sh
docker compose up -d
```

What to change in the two files:

| File | Setting | Put |
|---|---|---|
| `gateway.toml` | `public_host` | the DNS name or address of this host, without a port |
| `gateway.toml` | `pbx` | your PBX as `host:port` |
| `push-sender.toml` | `[apns]`, `[fcm]` | remove the `#` in front of the section you use and fill in the paths and ids; put the key files into `secrets/` |

Also set the DNS name for Caddy before `docker compose up`: `export GATEWAY_DOMAIN=gateway.example.com` (or put
`GATEWAY_DOMAIN=...` into a file named `.env` here).

Your apps then send their sign-in to `https://<your DNS name>/v1/devices` and use the `sip_proxy` the answer names
as the SIP server.

## The doctor

`docker compose run --rm gateway doctor --config /etc/wisesip/gateway.toml [--user <user> --password <password>]`

With `--user` and `--password` it also registers that user at your PBX and removes the registration again (the
password is not printed or kept). `docker compose run` starts a container of its own, so the doctor can run while the
gateway runs too; the checks are those of the machine and the network of that container.

Build from a clean checkout of the repository (or set `WISESIP_SRC` to one): the build copies the whole directory it
is given into the image's build stage, so a checkout full of build output makes a slow build.

| Line | A `FAIL` means |
|---|---|
| `config` | `gateway.toml` is missing, is not valid TOML, lacks a setting or has a setting the gateway does not know. Compare it with `gateway.example.toml`. |
| `state_dir` | The gateway cannot write where it keeps its devices. With compose this is the `gateway-state` volume; a volume owned by another user is the usual cause (`docker compose down -v` removes it). |
| `SIP port` | UDP port 5090 is taken on this host, or `listen` names an address this host does not have. |
| `PBX` | The PBX did not answer an OPTIONS within 3 s. The line names the address it tried: check `pbx`, that the PBX is up, and that its SIP UDP port is open to this host. |
| `push sender` | `GET /healthz` at `push_url` failed. Start the push sender (`docker compose up -d push-sender`) and look at `docker compose logs push-sender`: a `push-sender.toml` it cannot read stops it. If `push_url` is not set, a call to a sleeping app is refused. |
| `registration` | (only with `--user`) The PBX refused the user or did not answer. Check the user name and the password at the PBX. |

## Checking by hand

- `docker compose ps` shows three services, healthy.
- `curl https://<your DNS name>/healthz` answers 200 with an empty body: it says the gateway is up and nothing more.
- `docker compose exec gateway curl -fsS http://127.0.0.1:8080/status` answers `{"devices": 0, "pbx": "ok", ...}`; Caddy
  does not forward this path, so it is not public. `failed_tokens` counts devices whose
  last push could not be delivered; `token_invalid` counts devices whose push token Apple or Google no longer accept (the app
  must send a new one).
- `docker compose exec push-sender wisesip-push-sender test-push --config /etc/wisesip/push-sender.toml --platform apns --token <token> --topic <bundle id>`
  sends one real push to a phone you hold the token of.

## What is where

- The gateway's devices: the `gateway-state` volume, one file, mode 0600. It holds users, push tokens and each user's
  digest key (HA1, the MD5 of user, realm and password), which the gateway computes from the password the app sends at
  sign-in; the password itself is not kept. Treat the file as if it held passwords: for SIP authentication at your PBX
  the HA1 is as good as the password, so anyone who can read the file can register as those users. Back it up like a secret.
- What travels through Apple's and Google's push servers: with every push, the caller's number, the caller's name and the
  SIP Call-ID. If that is not acceptable for your users, do not enable push for them.
- `push_url` is plain `http://` and the gateway sends no credentials with it. The compose file's push sender is on an inner
  network, which is fine; a webhook of your own on another host receives every push token and caller in clear text on the
  wire and can be called by anyone who can reach it, so keep it on a private network or put a tunnel in front of it.
- The key files in `secrets/` are read by the push sender as user id 10001 (the `wisesip` user of the image), whatever user
  owns them on the host. A file of mode 0600 owned by you cannot be read and the sender stops. Do not fix that with
  `chmod a+r` or 0644 (everyone on the host can then read the key): make the files readable by that id alone, for example
  `sudo chown 10001 secrets/* && sudo chmod 0400 secrets/*` and keep `secrets/` itself at 0700 owned by the same id (or root with
  mode 0750 and group 10001). Keep the files out of backups and version control.
- The push sender is on a network of its own: no published port, no way in except from the gateway.
- Caddy forwards only `/v1/*` and `/healthz` (a bare 200) to the gateway, nothing else; `/status` stays inside.
- Phones talk SIP to the gateway over plain UDP; the voice and pictures do not pass through it.
