//! The APNs half of the push sender, against a local HTTPS/2 server that plays Apple.

mod common;

use std::time::Duration;

use common::{Dir, FakeVendor, Pki, Sender, apns_key, path_str, push_json};
use jsonwebtoken::{Algorithm, DecodingKey, Validation, decode, decode_header};
use serde::Deserialize;

const DEVICE_TOKEN: &str = "00fc13adff785122b4ad28809a3420982341241421348097878e577c991de8f0";

#[derive(Deserialize)]
struct Claims {
    iss: String,
    iat: u64,
}

fn config(dir: &Dir, pki: &Pki, key: &std::path::Path, endpoint: &str, sandbox: &str) -> String {
    let ca = dir.file("ca.pem", &pki.ca_pem);
    format!(
        "listen = \"127.0.0.1:0\"\nroot_ca = {ca:?}\n[apns]\nkey_path = {key:?}\nkey_id = \"TESTKEY123\"\nteam_id = \"TEAM123456\"\nendpoint = {endpoint:?}\nsandbox_endpoint = {sandbox:?}\n",
        ca = path_str(&ca),
        key = path_str(key),
    )
}

fn apple_ok() -> impl Fn(&common::Recorded) -> (u16, String) + Send + Sync + 'static {
    |_| (200, String::new())
}

#[tokio::test]
async fn an_apns_push_is_one_http2_post_with_apples_headers_and_a_provider_token_that_verifies() {
    let dir = Dir::new();
    let pki = Pki::new();
    let apple = FakeVendor::start(&pki, apple_ok()).await;
    let (key, public) = apns_key(&dir);
    let sender = Sender::start(&dir, &config(&dir, &pki, &key, &apple.url(), &apple.url())).await;

    let (status, body) = sender
        .push(&push_json(
            "apns",
            DEVICE_TOKEN,
            Some("com.example.app"),
            false,
        ))
        .await;
    assert_eq!((status, body.as_str()), (200, "{}"));

    let seen = apple.requests();
    assert_eq!(seen.len(), 1, "Apple received one request");
    let request = &seen[0];
    assert_eq!(request.version, hyper::Version::HTTP_2);
    assert_eq!(request.method, "POST");
    assert_eq!(request.path, format!("/3/device/{DEVICE_TOKEN}"));
    assert_eq!(request.header("apns-topic"), Some("com.example.app.voip"));
    assert_eq!(request.header("apns-push-type"), Some("voip"));
    assert_eq!(request.header("apns-priority"), Some("10"));
    assert_eq!(request.header("apns-expiration"), Some("0"));
    assert_eq!(
        request.json(),
        serde_json::json!({"wisesip": {
            "call_id": "a84b4c76e66710@gateway.example",
            "caller": "1073",
            "caller_name": "Alice Caller",
            "video": true,
        }})
    );

    let bearer = request
        .header("authorization")
        .expect("an authorization header");
    let jwt = bearer
        .strip_prefix("bearer ")
        .expect("the scheme is bearer");
    let header = decode_header(jwt).expect("a JWT header");
    assert_eq!(header.alg, Algorithm::ES256);
    assert_eq!(header.kid.as_deref(), Some("TESTKEY123"));
    assert_eq!(
        header.typ, None,
        "Apple's header has the two keys alg and kid only"
    );
    let mut validation = Validation::new(Algorithm::ES256);
    validation.required_spec_claims.clear();
    validation.validate_exp = false;
    let claims = decode::<Claims>(
        jwt,
        &DecodingKey::from_ec_pem(public.as_bytes()).expect("public key"),
        &validation,
    )
    .expect("the signature verifies against the test key")
    .claims;
    assert_eq!(claims.iss, "TEAM123456");
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("time")
        .as_secs();
    assert!(
        claims.iat.abs_diff(now) < 60,
        "iat {} is not near now {now}",
        claims.iat
    );
}

#[tokio::test]
async fn a_token_apple_calls_unregistered_gives_410_and_any_other_failure_gives_502_without_secrets()
 {
    let dir = Dir::new();
    let pki = Pki::new();
    let apple = FakeVendor::start(&pki, |request| {
        if request.path.ends_with("deadbeef") {
            (
                410,
                r#"{"reason":"Unregistered","timestamp":1700000000000}"#.into(),
            )
        } else {
            (500, r#"{"reason":"InternalServerError"}"#.into())
        }
    })
    .await;
    let (key, _) = apns_key(&dir);
    let key_text = std::fs::read_to_string(&key).expect("key file");
    let key_body: String = key_text
        .lines()
        .filter(|l| !l.starts_with("-----"))
        .collect();
    let sender = Sender::start(&dir, &config(&dir, &pki, &key, &apple.url(), &apple.url())).await;

    let (status, _) = sender
        .push(&push_json(
            "apns",
            "deadbeef",
            Some("com.example.app"),
            false,
        ))
        .await;
    assert_eq!(status, 410);
    let (status, body) = sender
        .push(&push_json(
            "apns",
            DEVICE_TOKEN,
            Some("com.example.app"),
            false,
        ))
        .await;
    assert_eq!(status, 502);
    assert!(
        body.contains("InternalServerError"),
        "the vendor's reason is passed on: {body}"
    );

    tokio::time::sleep(Duration::from_millis(200)).await;
    let everything = format!("{body}{}", sender.output());
    assert!(!everything.contains(&key_body), "the key leaked");
    assert!(!everything.contains(DEVICE_TOKEN), "a device token leaked");
}

#[tokio::test]
async fn fifty_pushes_over_ten_seconds_make_the_provider_token_once() {
    let dir = Dir::new();
    let pki = Pki::new();
    let apple = FakeVendor::start(&pki, apple_ok()).await;
    let (key, _) = apns_key(&dir);
    let sender = Sender::start(&dir, &config(&dir, &pki, &key, &apple.url(), &apple.url())).await;

    for _ in 0..50 {
        let (status, _) = sender
            .push(&push_json(
                "apns",
                DEVICE_TOKEN,
                Some("com.example.app"),
                false,
            ))
            .await;
        assert_eq!(status, 200);
        tokio::time::sleep(Duration::from_millis(200)).await;
    }

    let seen = apple.requests();
    assert_eq!(seen.len(), 50);
    let mut tokens: Vec<_> = seen
        .iter()
        .filter_map(|r| r.header("authorization"))
        .collect();
    tokens.sort_unstable();
    tokens.dedup();
    assert_eq!(
        tokens.len(),
        1,
        "the provider token was made {} times",
        tokens.len()
    );
}

#[tokio::test]
async fn the_sandbox_flag_picks_apples_development_server() {
    let dir = Dir::new();
    let pki = Pki::new();
    let production = FakeVendor::start(&pki, apple_ok()).await;
    let development = FakeVendor::start(&pki, apple_ok()).await;
    let (key, _) = apns_key(&dir);
    let sender = Sender::start(
        &dir,
        &config(&dir, &pki, &key, &production.url(), &development.url()),
    )
    .await;

    let (status, _) = sender
        .push(&push_json(
            "apns",
            DEVICE_TOKEN,
            Some("com.example.app"),
            true,
        ))
        .await;
    assert_eq!(status, 200);
    assert_eq!(
        (production.requests().len(), development.requests().len()),
        (0, 1)
    );
}

#[tokio::test]
async fn healthz_names_what_is_configured_and_a_push_it_cannot_send_is_refused_at_once() {
    let dir = Dir::new();
    let pki = Pki::new();
    let apple = FakeVendor::start(&pki, apple_ok()).await;
    let (key, _) = apns_key(&dir);
    let sender = Sender::start(&dir, &config(&dir, &pki, &key, &apple.url(), &apple.url())).await;

    let (status, body) = sender.get("/healthz").await;
    assert_eq!(status, 200);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&body).expect("JSON"),
        serde_json::json!({"apns": "configured", "fcm": "absent"})
    );
    assert_eq!(
        sender.push(&push_json("fcm", "token", None, false)).await.0,
        503,
        "FCM is not configured"
    );
    assert_eq!(
        sender
            .push(&push_json("webhook", "token", None, false))
            .await
            .0,
        400
    );
    assert_eq!(
        sender
            .push(&push_json(
                "apns",
                "../../x",
                Some("com.example.app"),
                false
            ))
            .await
            .0,
        400
    );
    assert_eq!(
        sender
            .push(&push_json("apns", DEVICE_TOKEN, None, false))
            .await
            .0,
        400,
        "no topic"
    );
    assert_eq!(sender.push("not json").await.0, 400);
    assert!(apple.requests().is_empty(), "nothing reached Apple");
}
