//! Enrolment: the gateway registers at the PBX for the user, and keeps only HA1.

mod common;

use std::time::Duration;

use common::{Pbx, TempDir, account, gateway_for, http, pbx, unregistered_at};
use wisesip_core::PhoneEvent;

fn enrol_body(user: &str, password: &str) -> String {
    format!(
        "{{\"user\":\"{user}\",\"password\":\"{password}\",\"platform\":\"webhook\",\"token\":\"tok-1\",\"topic\":null,\"sandbox\":false}}"
    )
}

fn field(json: &str, name: &str) -> String {
    let v: serde_json::Value = serde_json::from_str(json).unwrap_or_else(|e| panic!("{e}: {json}"));
    v[name]
        .as_str()
        .unwrap_or_else(|| panic!("no {name} in {json}"))
        .to_string()
}

async fn wait_for_contact(pbx: &Pbx, user: &str, within: Duration) -> Option<String> {
    let deadline = tokio::time::Instant::now() + within;
    loop {
        if let Some(c) = pbx.contact(user) {
            return Some(c);
        }
        if tokio::time::Instant::now() >= deadline {
            return None;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test]
async fn the_public_healthz_is_a_bare_200_and_the_counts_are_on_status_which_the_proxy_does_not_route()
 {
    let pbx = pbx().await;
    let dir = TempDir::new();
    let gateway = gateway_for(&pbx, &dir).await;
    let (status, body) = http(gateway.http_addr(), "GET", "/healthz", &[], "").await;
    assert_eq!(status, 200);
    assert!(
        !body.contains("devices") && !body.contains("pbx") && !body.contains("token"),
        "{body}"
    );
    let (status, body) = http(gateway.http_addr(), "GET", "/status", &[], "").await;
    assert_eq!(status, 200, "{body}");
    let counts: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(counts["devices"], 0);
    assert_eq!(counts["pbx"], "ok");
}

#[tokio::test]
async fn enrolling_registers_the_user_at_the_pbx_and_the_state_file_has_no_password() {
    let pbx = pbx().await;
    let (user, password) = account();
    let dir = TempDir::new();
    let gateway = gateway_for(&pbx, &dir).await;

    let (status, body) = http(
        gateway.http_addr(),
        "POST",
        "/v1/devices",
        &[],
        &enrol_body(&user, &password),
    )
    .await;
    assert_eq!(status, 201, "{body}");
    let secret = field(&body, "secret");
    assert_eq!(field(&body, "sip_proxy"), gateway.sip_addr().to_string());
    assert!(!field(&body, "device_id").is_empty());
    assert!(!field(&body, "realm").is_empty());

    let contact = wait_for_contact(&pbx, &user, Duration::from_secs(5))
        .await
        .expect("a contact at the PBX");
    assert!(
        contact.contains(&format!("127.0.0.1:{}", gateway.sip_addr().port())),
        "{contact}"
    );

    let state = std::fs::read_to_string(dir.0.join("devices.json")).unwrap();
    assert!(
        !state.contains(&password),
        "the password is in the state file"
    );
    assert!(!state.contains(&secret), "the secret is in the state file");
    assert!(state.contains(&user));
    use std::os::unix::fs::PermissionsExt as _;
    let mode = std::fs::metadata(dir.0.join("devices.json"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);

    let (status, _) = http(
        gateway.http_addr(),
        "DELETE",
        &format!("/v1/devices/{}", field(&body, "device_id")),
        &[("Authorization", &format!("Bearer {secret}"))],
        "",
    )
    .await;
    assert_eq!(status, 204);
}

#[tokio::test]
async fn a_wrong_password_is_401_and_nothing_is_stored() {
    let pbx = pbx().await;
    let (user, _) = account();
    let dir = TempDir::new();
    let gateway = gateway_for(&pbx, &dir).await;

    let (status, body) = http(
        gateway.http_addr(),
        "POST",
        "/v1/devices",
        &[],
        &enrol_body(&user, "not-the-password"),
    )
    .await;
    assert_eq!(status, 401, "{body}");
    assert!(pbx.contact(&user).is_none());
    let stored =
        std::fs::read_to_string(dir.0.join("devices.json")).unwrap_or_else(|_| "[]".into());
    assert_eq!(stored.trim(), "[]");
    let (status, health) = http(gateway.http_addr(), "GET", "/status", &[], "").await;
    assert_eq!(status, 200);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&health).unwrap()["devices"],
        0
    );
}

#[tokio::test]
async fn delete_with_the_right_secret_removes_the_contact_and_with_a_wrong_secret_is_refused() {
    let pbx = pbx().await;
    let (user, password) = account();
    let dir = TempDir::new();
    let gateway = gateway_for(&pbx, &dir).await;
    let (status, body) = http(
        gateway.http_addr(),
        "POST",
        "/v1/devices",
        &[],
        &enrol_body(&user, &password),
    )
    .await;
    assert_eq!(status, 201, "{body}");
    let (id, secret) = (field(&body, "device_id"), field(&body, "secret"));
    wait_for_contact(&pbx, &user, Duration::from_secs(5))
        .await
        .expect("a contact");

    let path = format!("/v1/devices/{id}");
    let (status, _) = http(
        gateway.http_addr(),
        "DELETE",
        &path,
        &[("Authorization", "Bearer wrong")],
        "",
    )
    .await;
    assert_eq!(status, 403);
    assert!(
        pbx.contact(&user).is_some(),
        "a refused DELETE removed the contact"
    );

    let (status, _) = http(
        gateway.http_addr(),
        "DELETE",
        &path,
        &[("Authorization", &format!("Bearer {secret}"))],
        "",
    )
    .await;
    assert_eq!(status, 204);
    assert!(pbx.contact(&user).is_none(), "the contact is still there");
    let stored = std::fs::read_to_string(dir.0.join("devices.json")).unwrap();
    assert_eq!(stored.trim(), "[]");
}

#[tokio::test]
async fn after_a_restart_the_contact_is_back_within_5_s_and_the_app_registers_with_its_password() {
    let pbx = pbx().await;
    let (user, password) = account();
    let dir = TempDir::new();
    let first = gateway_for(&pbx, &dir).await;
    let (status, body) = http(
        first.http_addr(),
        "POST",
        "/v1/devices",
        &[],
        &enrol_body(&user, &password),
    )
    .await;
    assert_eq!(status, 201, "{body}");
    wait_for_contact(&pbx, &user, Duration::from_secs(5))
        .await
        .expect("a contact");
    drop(first);
    pbx.clear_contacts();
    assert!(pbx.contact(&user).is_none());

    let second = gateway_for(&pbx, &dir).await;
    let contact = wait_for_contact(&pbx, &user, Duration::from_secs(5))
        .await
        .expect("the contact is back");
    assert!(
        contact.contains(&format!("127.0.0.1:{}", second.sip_addr().port())),
        "{contact}"
    );

    let mut app = unregistered_at(&user, &password, second.sip_addr(), pbx.addr().port()).await;
    app.until(|e| matches!(e, PhoneEvent::Registered { .. }))
        .await;
    let mut wrong = unregistered_at(
        &user,
        "not-the-password",
        second.sip_addr(),
        pbx.addr().port(),
    )
    .await;
    wrong
        .until(|e| matches!(e, PhoneEvent::RegistrationFailed { .. }))
        .await;
}

#[tokio::test]
async fn a_registration_the_pbx_grants_for_2_s_is_refreshed_while_no_app_is_registered() {
    let pbx = pbx().await;
    let Some(stand) = pbx.stand() else {
        eprintln!("skipped: the Asterisk cannot be made to grant 2 s");
        return;
    };
    stand.set_grant(2);
    let (user, password) = account();
    let dir = TempDir::new();
    let gateway = gateway_for(&pbx, &dir).await;
    let (status, body) = http(
        gateway.http_addr(),
        "POST",
        "/v1/devices",
        &[],
        &enrol_body(&user, &password),
    )
    .await;
    assert_eq!(status, 201, "{body}");
    tokio::time::sleep(Duration::from_secs(7)).await;
    assert!(pbx.contact(&user).is_some(), "the contact lapsed");
    assert!(
        stand.registers(&user) >= 3,
        "the registration was refreshed {} times",
        stand.registers(&user).saturating_sub(1)
    );
}

#[tokio::test]
async fn a_body_that_is_not_the_json_is_400_and_a_new_token_needs_the_secret() {
    let pbx = pbx().await;
    let (user, password) = account();
    let dir = TempDir::new();
    let gateway = gateway_for(&pbx, &dir).await;
    for bad in ["not json", "{}", "{\"user\":\"1071\"}"] {
        let (status, _) = http(gateway.http_addr(), "POST", "/v1/devices", &[], bad).await;
        assert_eq!(status, 400, "{bad}");
    }
    let (status, body) = http(
        gateway.http_addr(),
        "POST",
        "/v1/devices",
        &[],
        &enrol_body(&user, &password),
    )
    .await;
    assert_eq!(status, 201, "{body}");
    let (id, secret) = (field(&body, "device_id"), field(&body, "secret"));
    let path = format!("/v1/devices/{id}/token");
    let (status, _) = http(
        gateway.http_addr(),
        "PUT",
        &path,
        &[],
        "{\"secret\":\"wrong\",\"token\":\"tok-2\"}",
    )
    .await;
    assert_eq!(status, 403);
    let (status, _) = http(
        gateway.http_addr(),
        "PUT",
        &path,
        &[],
        &format!("{{\"secret\":\"{secret}\",\"token\":\"tok-2\"}}"),
    )
    .await;
    assert_eq!(status, 204);
    let state = std::fs::read_to_string(dir.0.join("devices.json")).unwrap();
    assert!(
        state.contains("tok-2") && !state.contains("tok-1"),
        "{state}"
    );
}

#[tokio::test]
async fn a_second_enrolment_of_the_same_user_replaces_the_first() {
    let pbx = pbx().await;
    let (user, password) = account();
    let dir = TempDir::new();
    let gateway = gateway_for(&pbx, &dir).await;
    let (_, first) = http(
        gateway.http_addr(),
        "POST",
        "/v1/devices",
        &[],
        &enrol_body(&user, &password),
    )
    .await;
    let (status, second) = http(
        gateway.http_addr(),
        "POST",
        "/v1/devices",
        &[],
        &enrol_body(&user, &password),
    )
    .await;
    assert_eq!(status, 201, "{second}");
    assert_ne!(field(&first, "device_id"), field(&second, "device_id"));
    let (_, health) = http(gateway.http_addr(), "GET", "/status", &[], "").await;
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&health).unwrap()["devices"],
        1
    );
    let old = format!("/v1/devices/{}", field(&first, "device_id"));
    let (status, _) = http(
        gateway.http_addr(),
        "DELETE",
        &old,
        &[(
            "Authorization",
            &format!("Bearer {}", field(&first, "secret")),
        )],
        "",
    )
    .await;
    assert_eq!(status, 403, "the replaced device still answers");
    assert!(pbx.contact(&user).is_some());
}

#[tokio::test]
async fn a_refresh_the_pbx_refuses_makes_the_apps_next_register_403() {
    let pbx = pbx().await;
    let Some(stand) = pbx.stand() else {
        eprintln!("skipped: the Asterisk's password is not changed by a test");
        return;
    };
    stand.set_grant(2);
    let (user, password) = account();
    let dir = TempDir::new();
    let gateway = gateway_for(&pbx, &dir).await;
    let (status, body) = http(
        gateway.http_addr(),
        "POST",
        "/v1/devices",
        &[],
        &enrol_body(&user, &password),
    )
    .await;
    assert_eq!(status, 201, "{body}");
    stand.change_password(&user, "changed-at-the-pbx");
    tokio::time::sleep(Duration::from_secs(4)).await;
    let mut app = unregistered_at(&user, &password, gateway.sip_addr(), pbx.addr().port()).await;
    let event = app
        .until(|e| matches!(e, PhoneEvent::RegistrationFailed { .. }))
        .await;
    assert!(
        matches!(
            event,
            PhoneEvent::RegistrationFailed {
                status: Some(403),
                ..
            }
        ),
        "{event:?}"
    );
    let state = std::fs::read_to_string(dir.0.join("devices.json")).unwrap();
    assert!(state.contains("\"rejected\":true"), "{state}");
}

#[tokio::test]
async fn a_pbx_that_does_not_answer_is_504_after_10_s() {
    let silent = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let dir = TempDir::new();
    let gateway = wisesip_gateway::Gateway::start(wisesip_gateway::GatewayConfig {
        listen: "127.0.0.1:0".parse().unwrap(),
        public_host: "127.0.0.1".into(),
        pbx: silent.local_addr().unwrap().to_string(),
        state_dir: dir.0.clone(),
        http_listen: "127.0.0.1:0".parse().unwrap(),
        push_url: None,
        wake_timeout: 25,
        trusted_proxies: None,
    })
    .await
    .unwrap();
    let started = std::time::Instant::now();
    let (status, _) = http(
        gateway.http_addr(),
        "POST",
        "/v1/devices",
        &[],
        &enrol_body("1071", "x"),
    )
    .await;
    assert_eq!(status, 504);
    assert!(
        started.elapsed() >= Duration::from_secs(9) && started.elapsed() < Duration::from_secs(13),
        "{:?}",
        started.elapsed()
    );
    let (_, health) = http(gateway.http_addr(), "GET", "/status", &[], "").await;
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&health).unwrap()["devices"],
        0
    );
}
