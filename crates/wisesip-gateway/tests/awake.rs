//! Two Core phones through the gateway, with a `TestProxy` as the PBX.

mod common;

use common::*;
use std::time::{Duration, Instant};
use wisesip_core::{CallEnd, CallId, PhoneEvent};

#[tokio::test]
async fn phones_register_through_the_gateway_with_the_right_password_and_not_with_a_wrong_or_unknown_one()
 {
    let rig = rig().await;
    let _a = side("a", &rig).await;
    let _b = side("b", &rig).await;

    let mut wrong = unregistered("a", "not-the-password", &rig).await;
    let failed = wrong
        .until(|e| matches!(e, PhoneEvent::RegistrationFailed { .. }))
        .await;
    assert!(
        matches!(failed, PhoneEvent::RegistrationFailed { .. }),
        "{failed:?}"
    );

    let mut unknown = unregistered("nobody", "secret", &rig).await;
    let failed = unknown
        .until(|e| matches!(e, PhoneEvent::RegistrationFailed { .. }))
        .await;
    assert!(
        matches!(
            failed,
            PhoneEvent::RegistrationFailed {
                status: Some(403),
                ..
            }
        ),
        "{failed:?}"
    );
}

/// A calls B with video and B answers; both are in the call when this returns.
async fn video_call(a: &mut Side, b: &mut Side) -> (CallId, CallId) {
    let a_call = a.phone.dial("b", true).unwrap();
    let b_call = incoming_id(b.until(|e| matches!(e, PhoneEvent::Incoming { .. })).await);
    b.phone.answer(b_call, true).unwrap();
    a.until(|e| matches!(e, PhoneEvent::Answered { .. })).await;
    b.until(|e| matches!(e, PhoneEvent::Answered { .. })).await;
    (a_call, b_call)
}

/// The names of the events of calls, in order.
fn names(side: &Side) -> Vec<&'static str> {
    side.log
        .iter()
        .filter_map(|e| match e {
            PhoneEvent::Calling { .. } => Some("calling"),
            PhoneEvent::Ringing { .. } => Some("ringing"),
            PhoneEvent::Incoming { .. } => Some("incoming"),
            PhoneEvent::Answered { .. } => Some("answered"),
            PhoneEvent::Held { .. } => Some("held"),
            PhoneEvent::Resumed { .. } => Some("resumed"),
            PhoneEvent::RemoteHold { .. } => Some("remote_hold"),
            PhoneEvent::RemoteResume { .. } => Some("remote_resume"),
            PhoneEvent::Ended { .. } => Some("ended"),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn a_video_call_through_the_gateway_holds_resumes_and_ends_with_media_both_ways_and_the_pbx_sees_only_the_gateway()
 {
    let rig = rig().await;
    let mut a = side("a", &rig).await;
    let mut b = side("b", &rig).await;
    let _a_out = pump(&a, 1000, 5000);
    let _b_out = pump(&b, -2000, 9000);

    let (a_call, b_call) = video_call(&mut a, &mut b).await;
    wait_for("media both ways", || {
        b.heard_near(1000) >= 800
            && a.heard_near(-2000) >= 800
            && b.newest_counter() >= Some(5000)
            && a.newest_counter() >= Some(9000)
    })
    .await;

    a.phone.hold(a_call).unwrap();
    a.until(|e| matches!(e, PhoneEvent::Held { .. })).await;
    b.until(|e| matches!(e, PhoneEvent::RemoteHold { .. }))
        .await;
    a.phone.resume(a_call).unwrap();
    a.until(|e| matches!(e, PhoneEvent::Resumed { .. })).await;
    b.until(|e| matches!(e, PhoneEvent::RemoteResume { .. }))
        .await;
    let (heard, pictures) = (a.heard_near(-2000), a.pictures());
    wait_for("media after the resume", || {
        a.heard_near(-2000) >= heard + 400 && a.pictures() >= pictures + 3
    })
    .await;

    b.phone.hang_up(b_call).unwrap();
    let PhoneEvent::Ended { end: b_end, .. } =
        b.until(|e| matches!(e, PhoneEvent::Ended { .. })).await
    else {
        unreachable!()
    };
    let PhoneEvent::Ended { end: a_end, .. } =
        a.until(|e| matches!(e, PhoneEvent::Ended { .. })).await
    else {
        unreachable!()
    };
    assert_eq!(
        (a_end, b_end),
        (CallEnd::RemoteHangup, CallEnd::LocalHangup)
    );
    assert_eq!(
        names(&a),
        ["calling", "ringing", "answered", "held", "resumed", "ended"]
    );
    assert_eq!(
        names(&b),
        [
            "incoming",
            "answered",
            "remote_hold",
            "remote_resume",
            "ended"
        ]
    );

    // The PBX got every request from the gateway: the gateway's Via on top and its own address
    // as the Contact, never a phone's address.
    let gateway = rig.gateway.sip_addr().to_string();
    let seen = rig.pbx.received();
    assert!(seen.iter().any(|r| r.starts_with("INVITE ")), "{seen:?}");
    for request in &seen {
        let top = request
            .lines()
            .find(|l| l.to_ascii_lowercase().starts_with("via:"))
            .unwrap_or_else(|| panic!("no Via in {request}"));
        assert!(
            top.contains(&format!("UDP {gateway}")),
            "top Via is not the gateway's: {top}"
        );
        for line in request
            .lines()
            .filter(|l| l.to_ascii_lowercase().starts_with("contact:"))
        {
            assert!(
                line.contains(&gateway),
                "Contact is not the gateway's: {line}"
            );
            for phone in [a.addr, b.addr] {
                assert!(
                    !line.contains(&phone.to_string()),
                    "a phone's address leaked: {line}"
                );
            }
        }
    }
}

#[tokio::test]
async fn a_caller_who_hangs_up_while_it_rings_makes_the_callee_miss_it_and_a_decline_ends_the_callers_call_as_declined()
 {
    let rig = rig().await;
    let mut a = side("a", &rig).await;
    let mut b = side("b", &rig).await;

    let a_call = a.phone.dial("b", false).unwrap();
    a.until(|e| matches!(e, PhoneEvent::Ringing { .. })).await;
    b.until(|e| matches!(e, PhoneEvent::Incoming { .. })).await;
    a.phone.hang_up(a_call).unwrap();
    let PhoneEvent::Ended { end, .. } = b.until(|e| matches!(e, PhoneEvent::Ended { .. })).await
    else {
        unreachable!()
    };
    assert_eq!(end, CallEnd::Missed);
    a.until(|e| matches!(e, PhoneEvent::Ended { .. })).await;

    a.phone.dial("b", false).unwrap();
    let b_call = incoming_id(b.until(|e| matches!(e, PhoneEvent::Incoming { .. })).await);
    b.phone.decline(b_call).unwrap();
    let PhoneEvent::Ended { end, status, .. } =
        a.until(|e| matches!(e, PhoneEvent::Ended { .. })).await
    else {
        unreachable!()
    };
    assert_eq!((end, status), (CallEnd::Declined, Some(603)));
}

#[tokio::test]
async fn with_one_packet_in_three_dropped_hold_resume_and_hang_up_still_complete_within_ten_seconds()
 {
    let rig = rig().await;
    let mut a = side("a", &rig).await;
    let mut b = side("b", &rig).await;
    let (a_call, _) = video_call(&mut a, &mut b).await;

    // The ACK of the first INVITE has crossed the gateway: a re-INVITE before it is answered
    // 500 by the Core (RFC 3261 section 14.2), and a dropped ACK would make that happen.
    tokio::time::sleep(Duration::from_millis(300)).await;
    rig.gateway.set_drop_every(3);
    // Time for a dropped ACK to be sent again: the Core answers a re-INVITE 500 while the ACK
    // of its last 2xx is missing. Counted into the ten seconds.
    let settle = Duration::from_millis(400);
    let started = Instant::now();
    a.phone.hold(a_call).unwrap();
    a.until(|e| matches!(e, PhoneEvent::Held { .. })).await;
    b.until(|e| matches!(e, PhoneEvent::RemoteHold { .. }))
        .await;
    tokio::time::sleep(settle).await;
    a.phone.resume(a_call).unwrap();
    a.until(|e| matches!(e, PhoneEvent::Resumed { .. })).await;
    b.until(|e| matches!(e, PhoneEvent::RemoteResume { .. }))
        .await;
    tokio::time::sleep(settle).await;
    a.phone.hang_up(a_call).unwrap();
    a.until(|e| matches!(e, PhoneEvent::Ended { .. })).await;
    b.until(|e| matches!(e, PhoneEvent::Ended { .. })).await;
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "took {:?}",
        started.elapsed()
    );
}
