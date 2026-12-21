//! The FCM half of the push sender, against a local HTTPS/2 server that plays Google's token endpoint and FCM.

mod common;

use std::time::Duration;

use common::{
    Dir, FakeVendor, Pki, Recorded, Sender, path_str, push_json, service_account, test_push,
};
use jsonwebtoken::{Algorithm, DecodingKey, Validation, decode, decode_header};
use serde::Deserialize;

const DEVICE_TOKEN: &str =
    "cX1-example-registration-token:APA91bExampleExampleExampleExampleExample";
const SEND_PATH: &str = "/v1/projects/test-project/messages:send";

#[derive(Deserialize)]
struct Claims {
    iss: String,
    scope: String,
    aud: String,
    iat: u64,
    exp: u64,
}

const UNREGISTERED: &str = r#"{"error":{"code":404,"message":"Requested entity was not found.","status":"NOT_FOUND","details":[{"@type":"type.googleapis.com/google.firebase.fcm.v1.FcmError","errorCode":"UNREGISTERED"}]}}"#;

fn google(
    send: impl Fn(&Recorded) -> (u16, String) + Send + Sync + 'static,
) -> impl Fn(&Recorded) -> (u16, String) + Send + Sync + 'static {
    move |request| {
        if request.path == "/token" {
            (200, r#"{"access_token":"ya29.test-access-token","expires_in":3599,"token_type":"Bearer"}"#.into())
        } else {
            send(request)
        }
    }
}

fn config(dir: &Dir, pki: &Pki, account: &std::path::Path, endpoint: &str) -> String {
    let ca = dir.file("ca.pem", &pki.ca_pem);
    format!(
        "listen = \"127.0.0.1:0\"\nroot_ca = {ca:?}\n[fcm]\nservice_account_path = {account:?}\nendpoint = {endpoint:?}\n",
        ca = path_str(&ca),
        account = path_str(account),
    )
}

#[tokio::test]
async fn an_fcm_push_first_asks_for_a_token_with_a_signed_assertion_then_sends_one_data_only_high_priority_message()
 {
    let dir = Dir::new();
    let pki = Pki::new();
    let fake = FakeVendor::start(
        &pki,
        google(|_| {
            (
                200,
                r#"{"name":"projects/test-project/messages/0:1"}"#.into(),
            )
        }),
    )
    .await;
    let (account, public) = service_account(&dir, &format!("{}/token", fake.url()));
    let sender = Sender::start(&dir, &config(&dir, &pki, &account, &fake.url())).await;

    let (status, body) = sender
        .push(&push_json("fcm", DEVICE_TOKEN, None, false))
        .await;
    assert_eq!((status, body.as_str()), (200, "{}"));

    let seen = fake.requests();
    assert_eq!(seen.len(), 2, "one token request and one send");
    let (token_request, send) = (&seen[0], &seen[1]);

    assert_eq!(
        (token_request.method.as_str(), token_request.path.as_str()),
        ("POST", "/token")
    );
    assert_eq!(
        token_request.header("content-type"),
        Some("application/x-www-form-urlencoded")
    );
    let form = token_request.text();
    let assertion = form
        .strip_prefix("grant_type=urn%3Aietf%3Aparams%3Aoauth%3Agrant-type%3Ajwt-bearer&assertion=")
        .expect("the form is the jwt-bearer grant");
    let header = decode_header(assertion).expect("a JWT header");
    assert_eq!(header.alg, Algorithm::RS256);
    assert_eq!(header.kid.as_deref(), Some("0123456789abcdef"));
    let mut validation = Validation::new(Algorithm::RS256);
    validation.required_spec_claims.clear();
    validation.validate_exp = false;
    validation.validate_aud = false;
    let claims = decode::<Claims>(
        assertion,
        &DecodingKey::from_rsa_pem(public.as_bytes()).expect("public key"),
        &validation,
    )
    .expect("the assertion verifies against the test service account's key")
    .claims;
    assert_eq!(claims.iss, "sender@test-project.iam.gserviceaccount.com");
    assert_eq!(
        claims.scope,
        "https://www.googleapis.com/auth/firebase.messaging"
    );
    assert_eq!(claims.aud, format!("{}/token", fake.url()));
    assert!(
        claims.exp > claims.iat && claims.exp - claims.iat <= 3600,
        "exp is at most an hour after iat"
    );

    assert_eq!(
        (send.method.as_str(), send.path.as_str()),
        ("POST", SEND_PATH)
    );
    assert_eq!(send.version, hyper::Version::HTTP_2);
    assert_eq!(
        send.header("authorization"),
        Some("Bearer ya29.test-access-token")
    );
    assert_eq!(
        send.json(),
        serde_json::json!({"message": {
            "token": DEVICE_TOKEN,
            "data": {
                "call_id": "a84b4c76e66710@gateway.example",
                "caller": "1073",
                "caller_name": "Alice Caller",
                "video": "true",
            },
            "android": {"priority": "HIGH", "ttl": "0s"},
        }})
    );
}

#[tokio::test]
async fn a_token_fcm_calls_unregistered_gives_410_and_any_other_failure_gives_502_without_secrets()
{
    let dir = Dir::new();
    let pki = Pki::new();
    let fake = FakeVendor::start(
        &pki,
        google(|request| {
            let token = request.json()["message"]["token"].as_str().unwrap_or_default().to_string();
            match token.as_str() {
                "gone" => (404, UNREGISTERED.into()),
                "wrong-project" => (404, r#"{"error":{"code":404,"message":"Requested entity was not found.","status":"NOT_FOUND"}}"#.into()),
                _ => (500, r#"{"error":{"code":500,"message":"Internal error.","status":"INTERNAL"}}"#.into()),
            }
        }),
    )
    .await;
    let (account, _) = service_account(&dir, &format!("{}/token", fake.url()));
    let key_text = serde_json::from_str::<serde_json::Value>(
        &std::fs::read_to_string(&account).expect("file"),
    )
    .expect("json")["private_key"]
        .as_str()
        .expect("key")
        .to_string();
    let key_body: String = key_text
        .lines()
        .filter(|l| !l.starts_with("-----"))
        .collect();
    let sender = Sender::start(&dir, &config(&dir, &pki, &account, &fake.url())).await;

    assert_eq!(
        sender.push(&push_json("fcm", "gone", None, false)).await.0,
        410
    );
    let (status, body) = sender
        .push(&push_json("fcm", "wrong-project", None, false))
        .await;
    assert_eq!(
        status, 502,
        "a 404 without UNREGISTERED is not a dead token: {body}"
    );
    let (status, body) = sender
        .push(&push_json("fcm", DEVICE_TOKEN, None, false))
        .await;
    assert_eq!(status, 502);
    assert!(
        body.contains("INTERNAL"),
        "the vendor's reason is passed on: {body}"
    );

    tokio::time::sleep(Duration::from_millis(200)).await;
    let everything = format!("{body}{}", sender.output());
    assert!(!everything.contains(&key_body), "the key leaked");
    assert!(
        !everything.contains("ya29.test-access-token"),
        "the access token leaked"
    );
    assert!(!everything.contains(DEVICE_TOKEN), "a device token leaked");
}

#[tokio::test]
async fn fifty_pushes_over_ten_seconds_ask_for_the_access_token_once() {
    let dir = Dir::new();
    let pki = Pki::new();
    let fake = FakeVendor::start(&pki, google(|_| (200, "{}".into()))).await;
    let (account, _) = service_account(&dir, &format!("{}/token", fake.url()));
    let sender = Sender::start(&dir, &config(&dir, &pki, &account, &fake.url())).await;

    for _ in 0..50 {
        let (status, _) = sender
            .push(&push_json("fcm", DEVICE_TOKEN, None, false))
            .await;
        assert_eq!(status, 200);
        tokio::time::sleep(Duration::from_millis(200)).await;
    }

    let seen = fake.requests();
    let token_requests = seen.iter().filter(|r| r.path == "/token").count();
    let sends = seen.iter().filter(|r| r.path == SEND_PATH).count();
    assert_eq!((token_requests, sends), (1, 50));
}

#[tokio::test]
async fn test_push_prints_the_vendors_answer_and_exits_zero_only_when_it_was_accepted() {
    let dir = Dir::new();
    let pki = Pki::new();
    let fake = FakeVendor::start(
        &pki,
        google(|request| {
            if request.json()["message"]["token"] == "gone" {
                (404, UNREGISTERED.into())
            } else {
                (200, "{}".into())
            }
        }),
    )
    .await;
    let (account, _) = service_account(&dir, &format!("{}/token", fake.url()));
    let config = config(&dir, &pki, &account, &fake.url());

    let (code, text) = test_push(
        &dir,
        &config,
        &["--platform", "fcm", "--token", DEVICE_TOKEN],
    )
    .await;
    assert_eq!((code, text.trim()), (0, "OK: the vendor accepted the push"));
    let (code, text) = test_push(&dir, &config, &["--platform", "fcm", "--token", "gone"]).await;
    assert_eq!(code, 1);
    assert!(text.contains("no longer valid"), "{text}");
    let (code, text) = test_push(
        &dir,
        &config,
        &[
            "--platform",
            "apns",
            "--token",
            "ab",
            "--topic",
            "com.example",
        ],
    )
    .await;
    assert_eq!(code, 1);
    assert!(text.contains("apns is not configured"), "{text}");
}
