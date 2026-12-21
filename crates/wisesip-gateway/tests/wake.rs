//! A call to an app that sleeps: the gateway pushes, keeps the INVITE and delivers it when the
//! app registers (or gives 487 and 480).

mod common;

use common::*;
use std::time::{Duration, Instant};
use wisesip_core::{CallEnd, PhoneEvent};
use wisesip_gateway::{Gateway, GatewayConfig};

async fn ended(side: &mut Side) -> (CallEnd, Option<u16>) {
    let PhoneEvent::Ended { end, status, .. } =
        side.until(|e| matches!(e, PhoneEvent::Ended { .. })).await
    else {
        unreachable!()
    };
    (end, status)
}

#[tokio::test]
async fn a_call_to_an_enrolled_user_with_no_phone_pushes_with_the_call_id_the_caller_and_the_video_and_the_woken_phone_gets_that_call_and_media()
 {
    let rig = wake_rig(&[], 25).await;
    let mut a = rig.caller().await;
    let _a_out = pump(&a, 1000, 5000);

    let started = Instant::now();
    let a_call = a.phone.dial("b", true).unwrap();
    let push = rig.hook.first().await;
    assert_eq!(push["caller"], "a", "{push}");
    assert_eq!(push["video"], true, "{push}");
    assert_eq!(push["platform"], "webhook", "{push}");
    assert_eq!(push["token"], "token-b", "{push}");
    let call_id = push["call_id"].as_str().unwrap().to_string();
    assert!(!call_id.is_empty());

    let mut b = rig.wake_b().await;
    let _b_out = pump(&b, -2000, 9000);
    let incoming = b.until(|e| matches!(e, PhoneEvent::Incoming { .. })).await;
    let PhoneEvent::Incoming {
        call, sip_call_id, ..
    } = incoming
    else {
        unreachable!()
    };
    assert_eq!(sip_call_id, call_id);
    b.phone.answer(call, true).unwrap();
    a.until(|e| matches!(e, PhoneEvent::Answered { .. })).await;
    b.until(|e| matches!(e, PhoneEvent::Answered { .. })).await;
    wait_for("media both ways", || {
        b.heard_near(1000) >= 800
            && a.heard_near(-2000) >= 800
            && b.newest_counter() >= Some(5000)
            && a.newest_counter() >= Some(9000)
    })
    .await;
    assert_eq!(rig.hook.pushes().len(), 1, "one call, one push");
    a.phone.hang_up(a_call).unwrap();
    assert_eq!(ended(&mut a).await.0, CallEnd::LocalHangup);
    assert_eq!(ended(&mut b).await.0, CallEnd::RemoteHangup);
    assert!(started.elapsed() < Duration::from_secs(20));
}

#[tokio::test]
async fn a_caller_who_hangs_up_after_one_second_ends_cancelled_and_the_phone_woken_three_seconds_later_registers_and_gets_no_call()
 {
    let rig = wake_rig(&[], 25).await;
    let mut a = rig.caller().await;
    let a_call = a.phone.dial("b", false).unwrap();
    rig.hook.first().await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    a.phone.hang_up(a_call).unwrap();
    assert_eq!(ended(&mut a).await.0, CallEnd::Cancelled);

    tokio::time::sleep(Duration::from_secs(3)).await;
    let mut b = rig.wake_b().await;
    b.until(|e| matches!(e, PhoneEvent::Registered { .. }))
        .await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    while let Ok(event) = b.events.try_recv() {
        assert!(
            !matches!(event, PhoneEvent::Incoming { .. }),
            "a cancelled call was delivered: {event:?}"
        );
    }
    assert_eq!(rig.hook.pushes().len(), 1);
}

#[tokio::test]
async fn when_the_app_never_wakes_the_call_ends_not_found_within_the_wake_timeout_plus_three_seconds()
 {
    let rig = wake_rig(&[], 4).await;
    let mut a = rig.caller().await;
    let started = Instant::now();
    a.phone.dial("b", false).unwrap();
    let (end, status) = ended(&mut a).await;
    assert_eq!((end, status), (CallEnd::NotFound, Some(480)));
    let took = started.elapsed();
    assert!(took >= Duration::from_secs(3), "answered early: {took:?}");
    assert!(took < Duration::from_secs(7), "took {took:?}");
}

#[tokio::test]
async fn a_webhook_that_answers_500_twice_gives_480_within_8_seconds_and_healthz_counts_one_failed_token()
 {
    let rig = wake_rig(&[500, 500], 25).await;
    let mut a = rig.caller().await;
    let started = Instant::now();
    a.phone.dial("b", false).unwrap();
    let (end, status) = ended(&mut a).await;
    assert_eq!((end, status), (CallEnd::NotFound, Some(480)));
    assert!(
        started.elapsed() < Duration::from_secs(8),
        "{:?}",
        started.elapsed()
    );
    assert_eq!(rig.hook.pushes().len(), 2, "the push and one retry");
    let health = rig.healthz().await;
    assert_eq!(health["failed_tokens"], 1, "{health}");
    assert_eq!(health["token_invalid"], 0, "{health}");
}

#[tokio::test]
async fn a_webhook_that_answers_410_marks_the_token_invalid_apart_from_failed_pushes_answers_480_and_a_new_token_clears_it()
 {
    let rig = wake_rig(&[410], 25).await;
    let mut a = rig.caller().await;
    a.phone.dial("b", false).unwrap();
    assert_eq!(ended(&mut a).await, (CallEnd::NotFound, Some(480)));
    let health = rig.healthz().await;
    assert_eq!(health["token_invalid"], 1, "{health}");
    assert_eq!(health["failed_tokens"], 0, "{health}");
    assert_eq!(rig.hook.pushes().len(), 1, "a 410 is not retried");

    // The token is known to be dead: the next call is refused without a push.
    a.phone.dial("b", false).unwrap();
    assert_eq!(ended(&mut a).await, (CallEnd::NotFound, Some(480)));
    assert_eq!(rig.hook.pushes().len(), 1);

    let (status, _) = http(
        rig.gateway.http_addr(),
        "PUT",
        &format!("/v1/devices/{}/token", rig.device_id),
        &[],
        &format!(r#"{{"secret":"{}","token":"token-b2"}}"#, rig.secret),
    )
    .await;
    assert_eq!(status, 204);
    assert_eq!(rig.healthz().await["token_invalid"], 0);
    a.phone.dial("b", false).unwrap();
    rig.hook.first().await;
    wait_for("the push with the new token", || {
        rig.hook.pushes().len() == 2
    })
    .await;
    assert_eq!(rig.hook.pushes()[1]["token"], "token-b2");
}

#[tokio::test]
async fn on_the_real_pbx_the_stored_contact_has_the_gateways_sip_port_as_its_source_and_a_call_from_the_other_user_reaches_the_gateway_and_wakes_the_app()
 {
    let pbx = pbx().await;
    if !pbx.is_real() {
        eprintln!("skipped: this test needs the Docker Asterisk (WISESIP_TEST_SERVER_KIND=pbx)");
        return;
    }
    let hook = Webhook::start(&[]).await;
    let dir = TempDir::new();
    let gateway = Gateway::start(GatewayConfig {
        listen: "127.0.0.1:0".parse().unwrap(),
        public_host: "127.0.0.1".into(),
        pbx: pbx.addr().to_string(),
        state_dir: dir.0.clone(),
        http_listen: "127.0.0.1:0".parse().unwrap(),
        push_url: Some(hook.url.clone()),
        wake_timeout: 25,
        trusted_proxies: None,
    })
    .await
    .unwrap();
    let (user, password) = account();
    let (status, body) = http(
        gateway.http_addr(),
        "POST",
        "/v1/devices",
        &[],
        &format!(r#"{{"user":"{user}","password":"{password}","platform":"webhook","token":"t"}}"#),
    )
    .await;
    assert_eq!(status, 201, "{body}");
    let stored = pbx.contact(&user).expect("the PBX holds a contact");
    // The Asterisk keeps the packet's source as the contact, and what was sent as x-ast-orig-host.
    let port = gateway.sip_addr().port();
    assert!(
        stored.contains(&format!("x-ast-orig-host=127.0.0.1:{port}")),
        "{stored}"
    );
    // The REGISTER left from the gateway's SIP socket: its Via says so (the packet's source
    // address is rewritten by Docker's network, so the port of the contact itself is not ours).
    let via_port = stored
        .split("\"via_port\":\"")
        .nth(1)
        .and_then(|s| s.split('"').next())
        .unwrap_or("");
    assert_eq!(
        via_port,
        port.to_string(),
        "the PBX's REGISTER came from another socket than the gateway's SIP socket: {stored}"
    );

    // 1073 calls 1071 straight at the PBX: the call must reach the gateway's SIP socket, which
    // wakes the app.
    let mut caller = phone_at("1073", "test1073", None, pbx.addr().port()).await;
    caller
        .until(|e| matches!(e, PhoneEvent::Registered { .. }))
        .await;
    let call = caller.phone.dial(&user, false).unwrap();
    let push = hook.first().await;
    assert_eq!(push["caller"], "1073", "{push}");
    let mut app = phone_at(
        &user,
        &password,
        Some(gateway.sip_addr()),
        pbx.addr().port(),
    )
    .await;
    let incoming = app
        .until(|e| matches!(e, PhoneEvent::Incoming { .. }))
        .await;
    let PhoneEvent::Incoming {
        call: ring,
        sip_call_id,
        ..
    } = incoming
    else {
        unreachable!()
    };
    assert_eq!(sip_call_id, push["call_id"].as_str().unwrap());
    app.phone.answer(ring, false).unwrap();
    caller
        .until(|e| matches!(e, PhoneEvent::Answered { .. }))
        .await;
    caller.phone.hang_up(call).unwrap();
    ended(&mut caller).await;
}
