//! The enrolment API.

use std::{
    net::{IpAddr, SocketAddr},
    sync::Arc,
};

use axum::{
    Json, Router,
    body::Bytes,
    extract::{ConnectInfo, DefaultBodyLimit, Path, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{delete, get, post, put},
};
use serde::Deserialize;
use serde_json::json;

use crate::{
    config::{TrustedProxies, source_key},
    enrol::{Enrol, EnrolError, EnrolRequest},
    wake::Wake,
};

/// What the handlers share.
#[derive(Clone)]
struct Shared {
    enrol: Arc<Enrol>,
    wake: Arc<Wake>,
    trusted: Arc<TrustedProxies>,
}

impl axum::extract::FromRef<Shared> for Arc<Enrol> {
    fn from_ref(shared: &Shared) -> Arc<Enrol> {
        shared.enrol.clone()
    }
}

pub fn router(enrol: Arc<Enrol>, wake: Arc<Wake>, trusted: TrustedProxies) -> Router {
    Router::new()
        .route("/v1/devices", post(create))
        .route("/v1/devices/{id}/token", put(new_token))
        .route("/v1/devices/{id}", delete(remove))
        .route("/healthz", get(alive))
        .route("/status", get(status))
        .layer(DefaultBodyLimit::max(64 * 1024))
        .with_state(Shared {
            enrol,
            wake,
            trusted: Arc::new(trusted),
        })
}

fn error(status: StatusCode, what: &str) -> Response {
    (status, Json(json!({ "error": what }))).into_response()
}

/// Who is asking: the peer, or, when the peer is a trusted proxy (by default one on this host or a
/// private network, Caddy; with `trusted_proxies` set, only those), the last address it put in
/// X-Forwarded-For. An IPv6 address counts as its /64: one subscriber holds a whole /64, so the
/// per-source limits would otherwise cost an attacker nothing to dodge.
fn source_of(peer: SocketAddr, headers: &HeaderMap, trusted: &TrustedProxies) -> IpAddr {
    let ip = peer.ip();
    let said = trusted
        .trusts(ip)
        .then(|| {
            headers
                .get("x-forwarded-for")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.rsplit(',').next())
                .and_then(|last| last.trim().parse().ok())
        })
        .flatten();
    source_key(said.unwrap_or(ip))
}

async fn create(
    State(shared): State<Shared>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let Ok(request) = serde_json::from_slice::<EnrolRequest>(&body) else {
        return error(
            StatusCode::BAD_REQUEST,
            "the body is not the enrolment JSON",
        );
    };
    let source = source_of(peer, &headers, &shared.trusted);
    match shared.enrol.enrol(request, source).await {
        Ok(done) => (
            StatusCode::CREATED,
            Json(json!({
                "device_id": done.device_id,
                "secret": done.secret,
                "sip_proxy": done.sip_proxy,
                "realm": done.realm,
            })),
        )
            .into_response(),
        Err(EnrolError::Invalid(field)) => error(
            StatusCode::BAD_REQUEST,
            &format!("{field} is not acceptable"),
        ),
        Err(EnrolError::Refused) => {
            error(StatusCode::UNAUTHORIZED, "the PBX refused the credentials")
        }
        Err(EnrolError::PbxOdd) => error(
            StatusCode::BAD_GATEWAY,
            "the PBX did not accept the registration",
        ),
        Err(EnrolError::Silent) => error(StatusCode::GATEWAY_TIMEOUT, "the PBX did not answer"),
        Err(EnrolError::TooMany) => error(
            StatusCode::TOO_MANY_REQUESTS,
            "too many attempts: try again in a minute",
        ),
        Err(EnrolError::Busy) => error(StatusCode::SERVICE_UNAVAILABLE, "the gateway is busy"),
        Err(EnrolError::Internal) => error(StatusCode::INTERNAL_SERVER_ERROR, "the gateway failed"),
    }
}

#[derive(Deserialize)]
struct NewToken {
    secret: String,
    token: String,
}

async fn new_token(
    State(enrol): State<Arc<Enrol>>,
    Path(id): Path<String>,
    body: Bytes,
) -> Response {
    let Ok(request) = serde_json::from_slice::<NewToken>(&body) else {
        return error(StatusCode::BAD_REQUEST, "the body is not {secret, token}");
    };
    if request.token.is_empty() || request.token.len() > 4096 {
        return error(StatusCode::BAD_REQUEST, "token is not acceptable");
    }
    match enrol.update_token(&id, &request.secret, request.token) {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(_) => error(StatusCode::FORBIDDEN, "wrong secret"),
    }
}

async fn remove(
    State(enrol): State<Arc<Enrol>>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    let secret = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .unwrap_or("");
    match enrol.delete(&id, secret).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(_) => error(StatusCode::FORBIDDEN, "wrong secret"),
    }
}

/// The public check (Caddy routes it): a bare 200, no counts, and it reads nothing from disk.
async fn alive() -> StatusCode {
    StatusCode::OK
}

/// The counts. Caddy does not route this path (see the Caddyfile), so only a caller inside the
/// compose network or on the host can read it; each call reads the state file once per marked user.
async fn status(State(shared): State<Shared>) -> Response {
    let health = shared.enrol.health();
    let (failed, invalid) = shared.wake.counts();
    Json(json!({
        "devices": health.devices,
        "pbx": if health.pbx_ok { "ok" } else { "unreachable" },
        // Devices whose last push could not be delivered, and devices whose token the sender
        // said is no longer valid: told apart, because the second needs a new token from the app.
        "failed_tokens": failed,
        "token_invalid": invalid,
    }))
    .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::TrustedProxies;

    fn xff(value: &str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert("x-forwarded-for", value.parse().unwrap());
        headers
    }

    fn peer(ip: &str) -> SocketAddr {
        SocketAddr::new(ip.parse().unwrap(), 4000)
    }

    #[test]
    fn with_no_trusted_proxies_set_a_private_peer_is_believed_and_a_public_peer_is_not() {
        let trusted = TrustedProxies::default();
        let said = xff("198.51.100.7");
        assert_eq!(
            source_of(peer("10.0.0.5"), &said, &trusted),
            "198.51.100.7".parse::<IpAddr>().unwrap()
        );
        assert_eq!(
            source_of(peer("203.0.113.9"), &said, &trusted),
            "203.0.113.9".parse::<IpAddr>().unwrap()
        );
    }

    #[test]
    fn with_trusted_proxies_set_only_those_are_believed_even_when_the_peer_is_private() {
        let trusted = TrustedProxies::parse(&["172.18.0.0/16".into(), "192.0.2.1".into()]).unwrap();
        let said = xff("198.51.100.7");
        let believed: IpAddr = "198.51.100.7".parse().unwrap();
        assert_eq!(source_of(peer("172.18.0.3"), &said, &trusted), believed);
        assert_eq!(source_of(peer("192.0.2.1"), &said, &trusted), believed);
        for not_listed in ["10.0.0.5", "127.0.0.1", "172.19.0.3", "192.0.2.2"] {
            assert_eq!(
                source_of(peer(not_listed), &said, &trusted),
                not_listed.parse::<IpAddr>().unwrap(),
                "{not_listed} was believed"
            );
        }
    }

    #[test]
    fn with_several_addresses_in_x_forwarded_for_the_last_is_the_source() {
        let trusted = TrustedProxies::default();
        let said = xff("203.0.113.1, 198.51.100.2 ,198.51.100.7");
        assert_eq!(
            source_of(peer("10.0.0.5"), &said, &trusted),
            "198.51.100.7".parse::<IpAddr>().unwrap()
        );
        // A last entry that is not an address is not believed: the peer is the source.
        assert_eq!(
            source_of(peer("10.0.0.5"), &xff("198.51.100.7, nonsense"), &trusted),
            "10.0.0.5".parse::<IpAddr>().unwrap()
        );
    }

    #[test]
    fn an_ipv4_mapped_peer_behind_a_listen_on_both_families_is_the_ipv4_source() {
        let trusted = TrustedProxies::default();
        let none = HeaderMap::new();
        let direct = source_of(peer("::ffff:198.51.100.7"), &none, &trusted);
        assert_eq!(direct, "198.51.100.7".parse::<IpAddr>().unwrap());
        let via = source_of(
            peer("::ffff:10.0.0.5"),
            &xff("::ffff:198.51.100.7"),
            &trusted,
        );
        assert_eq!(via, direct);
    }

    #[test]
    fn two_addresses_of_one_ipv6_slash_64_are_one_source_and_two_slash_64s_are_two() {
        let trusted = TrustedProxies::default();
        let none = HeaderMap::new();
        let a = source_of(peer("2001:db8:1:2::1"), &none, &trusted);
        let b = source_of(peer("2001:db8:1:2:ffff:ffff:ffff:ffff"), &none, &trusted);
        let c = source_of(peer("2001:db8:1:3::1"), &none, &trusted);
        assert_eq!(a, b);
        assert_ne!(a, c);
        // The same through a proxy's X-Forwarded-For; IPv4 is kept whole.
        let via = source_of(peer("127.0.0.1"), &xff("2001:db8:1:2::9"), &trusted);
        assert_eq!(via, a);
        assert_eq!(
            source_of(peer("198.51.100.7"), &none, &trusted),
            "198.51.100.7".parse::<IpAddr>().unwrap()
        );
    }
}
