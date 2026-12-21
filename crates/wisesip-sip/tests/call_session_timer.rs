//! The session timer of a call (RFC 4028 sections 4 and 7 to 10), as caller and as callee: the
//! headers we send, the interval and the refresher each side settles on, when a refresh is due and
//! when the session has expired. Every instant is passed in; nothing here waits.
use bytes::Bytes;
use std::time::{Duration, Instant};
use wisesip_sip::call::{Call, CallConfig, CallEvent, ReinviteEvent};
use wisesip_sip::message::{Headers, Method, Request, Response, Uri};
use wisesip_sip::session_timer::{RefreshBy, SessionTimerConfig};
use wisesip_sip::timers::Timers;

const OFFER: &[u8] = b"v=0\r\no=- 11 22 IN IP4 192.0.2.10\r\ns=-\r\n";

fn caller_config(timer: Option<SessionTimerConfig>) -> CallConfig {
    CallConfig {
        user: "1001".into(),
        password: "pw".into(),
        domain: "pbx.example.com".into(),
        target: "1003".into(),
        contact: Uri::new("sip:1001@192.0.2.10:40000"),
        call_id: "c1@192.0.2.10".into(),
        from_tag: "ft1".into(),
        cnonce: "cn1".into(),
        session_timer: timer,
    }
}

fn outgoing(timer: Option<SessionTimerConfig>) -> (Call, Request) {
    Call::outgoing(caller_config(timer), Bytes::from_static(OFFER)).unwrap()
}

/// A response to `invite` as a server would build it, with the far end's tag and `extra`.
fn response(invite: &Request, status: u16, extra: &[(&str, &str)]) -> Response {
    let mut headers = Headers::new();
    headers.push("From", invite.headers.get("From").unwrap());
    let to = invite.headers.get("To").unwrap();
    headers.push(
        "To",
        if to.contains(";tag=") {
            to.to_string()
        } else {
            format!("{to};tag=rt9")
        },
    );
    headers.push("Call-ID", invite.headers.get("Call-ID").unwrap());
    headers.push("CSeq", invite.headers.get("CSeq").unwrap());
    if status == 200 {
        headers.push("Contact", "<sip:1003@198.51.100.7:5070>");
    }
    for (name, value) in extra {
        headers.push(*name, *value);
    }
    headers.push("Content-Length", "0");
    Response {
        status,
        reason: "Reason".into(),
        headers,
        body: Bytes::new(),
    }
}

const CHALLENGE: (&str, &str) = (
    "WWW-Authenticate",
    r#"Digest realm="asterisk", nonce="n0nce", algorithm=MD5, qop="auth""#,
);

/// A caller whose INVITE was answered at `now` with a 200 that carries `extra`.
fn answered(timer: Option<SessionTimerConfig>, extra: &[(&str, &str)], now: Instant) -> Call {
    let (mut call, invite) = outgoing(timer);
    let event = call.handle_response_at(&response(&invite, 200, extra), now);
    assert!(matches!(event, CallEvent::Answered { .. }), "{event:?}");
    call
}

fn secs(n: u64) -> Duration {
    Duration::from_secs(n)
}

#[test]
fn a_2xx_that_names_us_as_refresher_makes_a_refresh_due_at_half_the_interval() {
    let t0 = Instant::now();
    let mut call = answered(
        Some(SessionTimerConfig::new(1800)),
        &[
            ("Session-Expires", "90;refresher=uac"),
            ("Require", "timer"),
        ],
        t0,
    );
    assert!(!call.session_refresh_due(t0));
    assert!(!call.session_refresh_due(t0 + Duration::from_millis(44_999)));
    assert!(call.session_refresh_due(t0 + secs(45)));
}

/// A row of the caller's table: its name, our setting, the 2xx's timer headers, the interval and
/// the refresher the call reports.
type CallerRow = (
    &'static str,
    Option<SessionTimerConfig>,
    Vec<(&'static str, &'static str)>,
    u32,
    RefreshBy,
);

/// RFC 4028 section 7.2, row by row: what the 2xx to our INVITE settles. `ours` is the timer we
/// asked for, `headers` the 2xx's timer fields, then the interval and the refresher the call
/// reports.
fn caller_table() -> Vec<CallerRow> {
    let ours = Some(SessionTimerConfig::new(1800));
    vec![
        (
            "no Session-Expires in the 2xx",
            ours,
            vec![],
            0,
            RefreshBy::None,
        ),
        (
            "refresher=uac: we refresh",
            ours,
            vec![
                ("Session-Expires", "1800;refresher=uac"),
                ("Require", "timer"),
            ],
            1800,
            RefreshBy::Local,
        ),
        (
            "refresher=uas: the far end refreshes",
            ours,
            vec![
                ("Session-Expires", "1800;refresher=uas"),
                ("Require", "timer"),
            ],
            1800,
            RefreshBy::Remote,
        ),
        (
            "an interval below ours is the one that counts",
            ours,
            vec![("Session-Expires", "100;refresher=uas")],
            100,
            RefreshBy::Remote,
        ),
        (
            "the compact form x",
            ours,
            vec![("x", "120;refresher=uac")],
            120,
            RefreshBy::Local,
        ),
        (
            "the parameter in capitals and with spaces",
            ours,
            vec![("Session-Expires", "300 ; Refresher = UAS")],
            300,
            RefreshBy::Remote,
        ),
        (
            "no refresher named: we do the refreshing nobody else offers",
            ours,
            vec![("Session-Expires", "1800")],
            1800,
            RefreshBy::Local,
        ),
        (
            "an interval of 0 is no timer",
            ours,
            vec![("Session-Expires", "0;refresher=uac")],
            0,
            RefreshBy::None,
        ),
        (
            "an interval that is not a number is no timer",
            ours,
            vec![("Session-Expires", "soon;refresher=uac")],
            0,
            RefreshBy::None,
        ),
        (
            "a timer we did not ask for is not taken up",
            None,
            vec![("Session-Expires", "1800;refresher=uac")],
            0,
            RefreshBy::None,
        ),
        (
            "an interval of 0 asked for is no timer either",
            Some(SessionTimerConfig::new(0)),
            vec![("Session-Expires", "1800;refresher=uac")],
            0,
            RefreshBy::None,
        ),
    ]
}

#[test]
fn the_2xx_settles_the_interval_and_the_refresher_row_by_row() {
    let t0 = Instant::now();
    for (name, ours, headers, interval, refresher) in caller_table() {
        let call = answered(ours, &headers, t0);
        assert_eq!(call.session_interval(), interval, "{name}: interval");
        assert_eq!(call.session_refresher(), refresher, "{name}: refresher");
    }
}

#[test]
fn only_the_side_that_refreshes_ever_has_a_refresh_due() {
    let t0 = Instant::now();
    for (name, ours, headers, interval, refresher) in caller_table() {
        let mut call = answered(ours, &headers, t0);
        let long_after = t0 + secs(u64::from(interval) * 10 + 10);
        let due = call.session_refresh_due(long_after);
        assert_eq!(due, refresher == RefreshBy::Local, "{name}");
    }
}

/// A caller whose 2xx says the far end refreshes a session of `interval` seconds.
fn answered_far_end_refreshes(interval: u32, now: Instant) -> Call {
    answered(
        Some(SessionTimerConfig::new(1800)),
        &[
            ("Session-Expires", &format!("{interval};refresher=uas")),
            ("Require", "timer"),
        ],
        now,
    )
}

#[test]
fn the_side_that_does_not_refresh_gives_up_at_the_interval_less_the_smaller_of_32_s_and_a_third() {
    // (interval, seconds after the 2xx at which the session counts as expired), worked out from
    // RFC 4028 section 10: 90 - min(32, 30), 96 - min(32, 32), 99 - min(32, 33), 1800 - 32.
    let t0 = Instant::now();
    for (interval, expiry) in [(90, 60), (96, 64), (99, 67), (1800, 1768)] {
        let mut call = answered_far_end_refreshes(interval, t0);
        let just_before = t0 + secs(expiry) - Duration::from_millis(1);
        assert!(call.session_expired(just_before).is_none(), "{interval} s");
        assert!(call.may_reinvite(), "{interval} s: still up");
        let bye = call
            .session_expired(t0 + secs(expiry))
            .unwrap_or_else(|| panic!("{interval} s: no BYE at {expiry} s"));
        assert_eq!(bye.method, Method::Bye);
        assert!(!call.may_reinvite(), "{interval} s: the call is over");
        assert!(call.bye().is_none(), "{interval} s: the BYE goes out once");
        assert!(call.session_expired(t0 + secs(5000)).is_none());
    }
}

#[test]
fn the_side_that_refreshes_never_ends_the_call_for_want_of_a_refresh() {
    let t0 = Instant::now();
    let mut call = answered(
        Some(SessionTimerConfig::new(1800)),
        &[("Session-Expires", "90;refresher=uac")],
        t0,
    );
    assert!(call.session_expired(t0 + secs(100_000)).is_none());
    assert!(call.may_reinvite());
}

#[test]
fn a_call_without_a_timer_never_expires() {
    let t0 = Instant::now();
    let mut call = answered(Some(SessionTimerConfig::new(1800)), &[], t0);
    assert!(call.session_expired(t0 + secs(100_000)).is_none());
}

fn too_small(invite: &Request, min_se: &str) -> Response {
    response(invite, 422, &[("Min-SE", min_se)])
}

fn send_of(event: CallEvent) -> Request {
    match event {
        CallEvent::Send(request) => request,
        other => panic!("expected a new INVITE, got {other:?}"),
    }
}

#[test]
fn a_422_is_answered_by_one_new_invite_with_the_interval_it_names_and_a_second_422_fails_the_call()
{
    let (mut call, invite) = outgoing(Some(SessionTimerConfig::new(1800)));
    let retry = send_of(call.handle_response(&too_small(&invite, "120")));
    assert_eq!(retry.method, Method::Invite);
    assert_eq!(retry.headers.get("Session-Expires"), Some("120"));
    assert_eq!(retry.headers.get("Min-SE"), Some("120"));
    assert_eq!(retry.headers.get("Supported"), Some("timer"));
    assert_eq!(retry.headers.get("Call-ID"), invite.headers.get("Call-ID"));
    assert_eq!(retry.headers.get("From"), invite.headers.get("From"));
    assert_eq!(retry.headers.get("CSeq"), Some("2 INVITE"));
    assert_eq!(retry.body, invite.body);

    let event = call.handle_response(&too_small(&retry, "300"));
    assert!(
        matches!(&event, CallEvent::Failed { status: 422, .. }),
        "{event:?}"
    );
}

#[test]
fn a_422_without_a_usable_min_se_fails_the_call() {
    for min_se in [None, Some("soon"), Some("0")] {
        let (mut call, invite) = outgoing(Some(SessionTimerConfig::new(1800)));
        let extra: Vec<(&str, &str)> = min_se.map(|v| ("Min-SE", v)).into_iter().collect();
        let event = call.handle_response(&response(&invite, 422, &extra));
        assert!(
            matches!(&event, CallEvent::Failed { status: 422, .. }),
            "{min_se:?}: {event:?}"
        );
    }
}

#[test]
fn a_422_is_final_when_we_asked_for_no_timer() {
    let (mut call, invite) = outgoing(None);
    let event = call.handle_response(&too_small(&invite, "120"));
    assert!(
        matches!(&event, CallEvent::Failed { status: 422, .. }),
        "{event:?}"
    );
}

#[test]
fn a_422_after_the_credentials_asks_again_and_the_new_challenge_is_answered() {
    let (mut call, invite) = outgoing(Some(SessionTimerConfig::new(1800)));
    let with_credentials = send_of(call.handle_response(&response(&invite, 401, &[CHALLENGE])));
    let retry = send_of(call.handle_response(&too_small(&with_credentials, "120")));
    assert_eq!(retry.headers.get("Session-Expires"), Some("120"));
    assert_eq!(retry.headers.get("CSeq"), Some("3 INVITE"));
    // A server that wants credentials on every INVITE challenges this one too.
    let again = send_of(call.handle_response(&response(&retry, 401, &[CHALLENGE])));
    assert!(again.headers.get("Authorization").is_some());
    assert_eq!(again.headers.get("Session-Expires"), Some("120"));
    assert_eq!(again.headers.get("CSeq"), Some("4 INVITE"));
}

fn incoming_invite(extra: &[(&str, &str)]) -> Request {
    let mut h = Headers::new();
    h.push("Via", "SIP/2.0/UDP 198.51.100.7:5070;branch=z9hG4bKinv");
    h.push("From", "<sip:1003@pbx.example.com>;tag=rt9");
    h.push("To", "<sip:1001@192.0.2.10:40000>");
    h.push("Call-ID", "c2@198.51.100.7");
    h.push("CSeq", "102 INVITE");
    h.push("Contact", "<sip:1003@198.51.100.7:5070>");
    for (name, value) in extra {
        h.push(*name, *value);
    }
    h.push("Content-Length", "0");
    Request {
        method: Method::Invite,
        uri: Uri::new("sip:1001@192.0.2.10:40000"),
        headers: h,
        body: Bytes::new(),
    }
}

fn take_call(extra: &[(&str, &str)], ours: Option<SessionTimerConfig>) -> Result<Call, Response> {
    Call::incoming_with_session_timer(
        &incoming_invite(extra),
        "lt1".into(),
        Uri::new("sip:1001@192.0.2.10:40000"),
        Timers::default(),
        false,
        ours,
    )
}

/// What the callee's answer to a request comes to.
#[derive(Debug, PartialEq)]
enum Verdict {
    /// 200 with no timer headers.
    NoTimer,
    /// 200 with this `Session-Expires` and `Require: timer`.
    Timer(&'static str, RefreshBy),
    /// 422 with this `Min-SE`.
    TooSmall(&'static str),
}

/// A row of the callee's table: its name, the request's headers, our setting, the answer.
type CalleeRow = (
    &'static str,
    Vec<(&'static str, &'static str)>,
    Option<SessionTimerConfig>,
    Verdict,
);

/// RFC 4028 section 9 and Table 2, row by row: the request's headers, the timer we offer, and what
/// the call answers.
fn callee_table() -> Vec<CalleeRow> {
    let ours = Some(SessionTimerConfig::new(1800));
    vec![
        (
            "no Supported: timer",
            vec![("Session-Expires", "1800")],
            ours,
            Verdict::NoTimer,
        ),
        (
            "a refresher named without Supported: timer is not a request for a timer",
            vec![("Session-Expires", "1800;refresher=uac")],
            ours,
            Verdict::NoTimer,
        ),
        (
            "Supported: timer without Session-Expires asks for none",
            vec![("Supported", "timer")],
            ours,
            Verdict::NoTimer,
        ),
        (
            "no refresher named: the caller refreshes",
            vec![("Supported", "timer"), ("Session-Expires", "1800")],
            ours,
            Verdict::Timer("1800;refresher=uac", RefreshBy::Remote),
        ),
        (
            "refresher=uac: the caller refreshes",
            vec![
                ("Supported", "timer"),
                ("Session-Expires", "1800;refresher=uac"),
            ],
            ours,
            Verdict::Timer("1800;refresher=uac", RefreshBy::Remote),
        ),
        (
            "refresher=uas: we refresh",
            vec![
                ("Supported", "timer"),
                ("Session-Expires", "1800;refresher=uas"),
            ],
            ours,
            Verdict::Timer("1800;refresher=uas", RefreshBy::Local),
        ),
        (
            "an interval above ours is lowered to ours",
            vec![
                ("Supported", "timer"),
                ("Session-Expires", "7200;refresher=uas"),
            ],
            ours,
            Verdict::Timer("1800;refresher=uas", RefreshBy::Local),
        ),
        (
            "an interval above ours is lowered to ours, with the caller refreshing",
            vec![("Supported", "timer"), ("Session-Expires", "1800")],
            Some(SessionTimerConfig::new(90)),
            Verdict::Timer("90;refresher=uac", RefreshBy::Remote),
        ),
        (
            "ours is lower and the request's Min-SE equals it: ours",
            vec![
                ("Supported", "timer"),
                ("Session-Expires", "1800;refresher=uas"),
                ("Min-SE", "90"),
            ],
            Some(SessionTimerConfig::new(90)),
            Verdict::Timer("90;refresher=uas", RefreshBy::Local),
        ),
        (
            "ours is lower but the request's Min-SE is higher: not below that Min-SE",
            vec![
                ("Supported", "timer"),
                ("Session-Expires", "1800;refresher=uac"),
                ("Min-SE", "120"),
            ],
            Some(SessionTimerConfig::new(90)),
            Verdict::Timer("120;refresher=uac", RefreshBy::Remote),
        ),
        (
            "an interval above our own Min-SE floor is lowered no further than that floor",
            vec![("Supported", "timer"), ("Session-Expires", "1800")],
            Some(SessionTimerConfig {
                interval: 60,
                min_se: 100,
            }),
            Verdict::Timer("100;refresher=uac", RefreshBy::Remote),
        ),
        (
            "the request's interval below the floor is refused although ours is lower still",
            vec![("Supported", "timer"), ("Session-Expires", "60")],
            Some(SessionTimerConfig::new(90)),
            Verdict::TooSmall("90"),
        ),
        (
            "ours is higher: the request's interval is never raised",
            vec![("Supported", "timer"), ("Session-Expires", "90")],
            Some(SessionTimerConfig::new(1800)),
            Verdict::Timer("90;refresher=uac", RefreshBy::Remote),
        ),
        (
            "an interval below ours is accepted as it is",
            vec![("Supported", "timer"), ("Session-Expires", "120")],
            ours,
            Verdict::Timer("120;refresher=uac", RefreshBy::Remote),
        ),
        (
            "90 is the smallest interval",
            vec![("Supported", "timer"), ("Session-Expires", "90")],
            ours,
            Verdict::Timer("90;refresher=uac", RefreshBy::Remote),
        ),
        (
            "89 is under 90: 422 with our Min-SE",
            vec![
                ("Supported", "timer"),
                ("Session-Expires", "89;refresher=uac"),
            ],
            ours,
            Verdict::TooSmall("90"),
        ),
        (
            "an interval of 0 is under 90",
            vec![("Supported", "timer"), ("Session-Expires", "0")],
            ours,
            Verdict::TooSmall("90"),
        ),
        (
            "an interval under the request's own Min-SE cannot be answered",
            vec![
                ("Supported", "timer"),
                ("Session-Expires", "150"),
                ("Min-SE", "200"),
            ],
            ours,
            Verdict::TooSmall("200"),
        ),
        (
            "the compact forms k and x, and timer among other tags",
            vec![("k", "100rel, timer"), ("x", "600;refresher=uas")],
            ours,
            Verdict::Timer("600;refresher=uas", RefreshBy::Local),
        ),
        (
            "we ask for no timer: the request's is not taken up",
            vec![
                ("Supported", "timer"),
                ("Session-Expires", "1800;refresher=uac"),
            ],
            None,
            Verdict::NoTimer,
        ),
        (
            "an interval of 0 asked for is no timer either",
            vec![
                ("Supported", "timer"),
                ("Session-Expires", "1800;refresher=uac"),
            ],
            Some(SessionTimerConfig::new(0)),
            Verdict::NoTimer,
        ),
        (
            "we ask for no timer: a small interval is no cause for a 422",
            vec![("Supported", "timer"), ("Session-Expires", "30")],
            None,
            Verdict::NoTimer,
        ),
    ]
}

#[test]
fn the_callee_answers_each_request_for_a_timer_as_rfc_4028_section_9_says() {
    for (name, headers, ours, verdict) in callee_table() {
        let result = take_call(&headers, ours);
        if let Verdict::TooSmall(min_se) = verdict {
            let refusal = result.expect_err(name);
            assert_eq!(refusal.status, 422, "{name}");
            assert_eq!(refusal.headers.get("Min-SE"), Some(min_se), "{name}");
            assert_eq!(refusal.headers.get("Session-Expires"), None, "{name}");
            continue;
        }
        let mut call = result.unwrap_or_else(|r| panic!("{name}: refused with {}", r.status));
        let ok = call.answer(Bytes::from_static(OFFER), Instant::now());
        assert_eq!(ok.status, 200, "{name}");
        assert_eq!(
            ok.headers.get("Min-SE"),
            None,
            "{name}: Min-SE only in a 422"
        );
        match verdict {
            Verdict::NoTimer => {
                assert_eq!(ok.headers.get("Session-Expires"), None, "{name}");
                assert_eq!(ok.headers.get("Require"), None, "{name}");
                assert_eq!(call.session_interval(), 0, "{name}");
                assert_eq!(call.session_refresher(), RefreshBy::None, "{name}");
            }
            Verdict::Timer(value, refresher) => {
                assert_eq!(ok.headers.get("Session-Expires"), Some(value), "{name}");
                assert_eq!(ok.headers.get("Require"), Some("timer"), "{name}");
                assert_eq!(call.session_refresher(), refresher, "{name}");
                let interval: u32 = value.split(';').next().unwrap().parse().unwrap();
                assert_eq!(call.session_interval(), interval, "{name}");
            }
            Verdict::TooSmall(_) => unreachable!(),
        }
    }
}

/// The ACK for the callee's first INVITE (CSeq 102).
fn first_ack() -> Request {
    let mut h = Headers::new();
    h.push("From", "<sip:1003@pbx.example.com>;tag=rt9");
    h.push("To", "<sip:1001@192.0.2.10:40000>;tag=lt1");
    h.push("Call-ID", "c2@198.51.100.7");
    h.push("CSeq", "102 ACK");
    Request {
        method: Method::Ack,
        uri: Uri::new("sip:1001@192.0.2.10:40000"),
        headers: h,
        body: Bytes::new(),
    }
}

/// A callee whose 2xx went out at `now` and whose ACK has come.
fn callee_established(
    extra: &[(&str, &str)],
    ours: Option<SessionTimerConfig>,
    now: Instant,
) -> Call {
    let mut call = take_call(extra, ours).expect("the INVITE is taken");
    call.answer(Bytes::from_static(OFFER), now);
    call.handle_ack(&first_ack());
    call
}

#[test]
fn a_callee_that_must_refresh_has_a_refresh_due_at_half_the_interval_from_its_2xx() {
    let t0 = Instant::now();
    let mut call = callee_established(
        &[
            ("Supported", "timer"),
            ("Session-Expires", "90;refresher=uas"),
        ],
        Some(SessionTimerConfig::new(1800)),
        t0,
    );
    assert!(!call.session_refresh_due(t0 + Duration::from_millis(44_999)));
    assert!(call.session_refresh_due(t0 + secs(45)));
    assert!(call.session_expired(t0 + secs(100_000)).is_none());
}

#[test]
fn a_callee_that_the_caller_refreshes_for_gives_up_when_no_refresh_comes() {
    let t0 = Instant::now();
    let mut call = callee_established(
        &[("Supported", "timer"), ("Session-Expires", "90")],
        Some(SessionTimerConfig::new(1800)),
        t0,
    );
    assert!(!call.session_refresh_due(t0 + secs(100_000)));
    assert!(
        call.session_expired(t0 + Duration::from_millis(59_999))
            .is_none()
    );
    let bye = call.session_expired(t0 + secs(60)).expect("expired");
    assert_eq!(bye.method, Method::Bye);
}

/// An established call on either side with the session `interval` and `refresher` settled, and
/// the instant its interval started.
fn established_with(side: Side, interval: u32, refresher: RefreshBy, t0: Instant) -> Call {
    let ours = Some(SessionTimerConfig::new(1800));
    match (side, refresher) {
        (Side::Caller, RefreshBy::Local) => answered(
            ours,
            &[("Session-Expires", &format!("{interval};refresher=uac"))],
            t0,
        ),
        (Side::Caller, RefreshBy::Remote) => answered(
            ours,
            &[("Session-Expires", &format!("{interval};refresher=uas"))],
            t0,
        ),
        (Side::Callee, RefreshBy::Local) => callee_established(
            &[
                ("Supported", "timer"),
                ("Session-Expires", &format!("{interval};refresher=uas")),
            ],
            ours,
            t0,
        ),
        (Side::Callee, RefreshBy::Remote) => callee_established(
            &[
                ("Supported", "timer"),
                ("Session-Expires", &format!("{interval};refresher=uac")),
            ],
            ours,
            t0,
        ),
        (_, RefreshBy::None) => unreachable!("no timer: use answered or take_call"),
    }
}

#[derive(Clone, Copy, Debug)]
enum Side {
    Caller,
    Callee,
}

#[test]
fn our_re_invite_states_the_interval_and_who_refreshes_as_seen_from_the_request() {
    let t0 = Instant::now();
    // We are the request's UAC, so a refresher of ours is `uac` on either side of the call.
    for (side, refresher, wanted) in [
        (Side::Caller, RefreshBy::Local, "300;refresher=uac"),
        (Side::Caller, RefreshBy::Remote, "300;refresher=uas"),
        (Side::Callee, RefreshBy::Local, "300;refresher=uac"),
        (Side::Callee, RefreshBy::Remote, "300;refresher=uas"),
    ] {
        let mut call = established_with(side, 300, refresher, t0);
        let request = call.reinvite(Bytes::from_static(OFFER)).unwrap();
        let name = format!("{side:?} {refresher:?}");
        assert_eq!(request.headers.get("Supported"), Some("timer"), "{name}");
        assert_eq!(
            request.headers.get("Session-Expires"),
            Some(wanted),
            "{name}"
        );
        assert_eq!(request.headers.get("Min-SE"), Some("90"), "{name}");
    }
}

#[test]
fn our_re_invite_repeats_the_session_description_it_is_given_byte_for_byte() {
    let t0 = Instant::now();
    let mut call = established_with(Side::Caller, 90, RefreshBy::Local, t0);
    let request = call.reinvite(Bytes::from_static(OFFER)).unwrap();
    assert_eq!(&request.body[..], OFFER);
    assert!(String::from_utf8_lossy(&request.body).contains("o=- 11 22 IN IP4 192.0.2.10"));
}

#[test]
fn our_re_invite_without_a_timer_says_only_that_we_support_one_or_nothing() {
    let t0 = Instant::now();
    // We ask for a timer and the far end runs none: we still say we support it (section 7.1).
    let mut call = answered(Some(SessionTimerConfig::new(1800)), &[], t0);
    let request = call.reinvite(Bytes::from_static(OFFER)).unwrap();
    assert_eq!(request.headers.get("Supported"), Some("timer"));
    assert_eq!(request.headers.get("Session-Expires"), None);
    assert_eq!(request.headers.get("Min-SE"), None);
    // We ask for none: no timer header at all.
    for ours in [None, Some(SessionTimerConfig::new(0))] {
        let mut call = answered(ours, &[], t0);
        let request = call.reinvite(Bytes::from_static(OFFER)).unwrap();
        for name in ["Supported", "Session-Expires", "Min-SE"] {
            assert_eq!(request.headers.get(name), None, "{name} with {ours:?}");
        }
    }
}

/// Our re-INVITE at `sent`, answered at `answered_at` with `extra` in the 2xx.
fn refresh_answered(
    call: &mut Call,
    extra: &[(&str, &str)],
    answered_at: Instant,
) -> ReinviteEvent {
    let request = call.reinvite(Bytes::from_static(OFFER)).unwrap();
    let event = call.handle_reinvite_response_at(&response(&request, 200, extra), 0, answered_at);
    assert!(matches!(event, ReinviteEvent::Answered { .. }), "{event:?}");
    event
}

#[test]
fn the_2xx_to_our_re_invite_restarts_the_interval() {
    let t0 = Instant::now();
    let mut call = established_with(Side::Caller, 90, RefreshBy::Local, t0);
    assert!(call.session_refresh_due(t0 + secs(45)));
    refresh_answered(
        &mut call,
        &[("Session-Expires", "90;refresher=uac")],
        t0 + secs(46),
    );
    assert!(!call.session_refresh_due(t0 + secs(46) + Duration::from_millis(44_999)));
    assert!(call.session_refresh_due(t0 + secs(46 + 45)));
}

#[test]
fn the_2xx_to_our_re_invite_may_change_the_interval() {
    let t0 = Instant::now();
    let mut call = established_with(Side::Caller, 90, RefreshBy::Local, t0);
    refresh_answered(
        &mut call,
        &[("Session-Expires", "120;refresher=uac")],
        t0 + secs(45),
    );
    assert_eq!(call.session_interval(), 120);
    assert!(!call.session_refresh_due(t0 + secs(45 + 59)));
    assert!(call.session_refresh_due(t0 + secs(45 + 60)));
}

#[test]
fn the_2xx_to_our_re_invite_may_hand_the_refreshing_to_the_far_end_and_back() {
    let t0 = Instant::now();
    let mut call = established_with(Side::Caller, 90, RefreshBy::Local, t0);
    refresh_answered(
        &mut call,
        &[("Session-Expires", "90;refresher=uas")],
        t0 + secs(45),
    );
    assert_eq!(call.session_refresher(), RefreshBy::Remote);
    assert!(!call.session_refresh_due(t0 + secs(1000)));
    // The far end now owes the refresh: its silence ends the call 60 s after the 2xx.
    assert!(call.session_expired(t0 + secs(45 + 59)).is_none());
    assert!(call.session_expired(t0 + secs(45 + 60)).is_some());

    let mut call = established_with(Side::Caller, 90, RefreshBy::Remote, t0);
    refresh_answered(
        &mut call,
        &[("Session-Expires", "90;refresher=uac")],
        t0 + secs(30),
    );
    assert_eq!(call.session_refresher(), RefreshBy::Local);
    assert!(call.session_expired(t0 + secs(1000)).is_none());
    assert!(call.session_refresh_due(t0 + secs(30 + 45)));
}

#[test]
fn a_2xx_to_our_re_invite_without_session_expires_turns_the_timer_off() {
    let t0 = Instant::now();
    let mut call = established_with(Side::Caller, 90, RefreshBy::Local, t0);
    refresh_answered(&mut call, &[], t0 + secs(45));
    assert_eq!(call.session_interval(), 0);
    assert_eq!(call.session_refresher(), RefreshBy::None);
    assert!(!call.session_refresh_due(t0 + secs(100_000)));
}

#[test]
fn a_hold_and_a_resume_each_restart_the_interval() {
    let t0 = Instant::now();
    let mut call = established_with(Side::Caller, 90, RefreshBy::Local, t0);
    // The hold: 30 s in, answered at 31 s.
    refresh_answered(
        &mut call,
        &[("Session-Expires", "90;refresher=uac")],
        t0 + secs(31),
    );
    assert!(!call.session_refresh_due(t0 + secs(31 + 44)));
    // The resume, at 70 s: the refresh of the hold's interval would have been due at 76 s.
    refresh_answered(
        &mut call,
        &[("Session-Expires", "90;refresher=uac")],
        t0 + secs(70),
    );
    assert!(!call.session_refresh_due(t0 + secs(70 + 44)));
    assert!(call.session_refresh_due(t0 + secs(70 + 45)));
}

#[test]
fn only_a_2xx_restarts_the_interval() {
    let t0 = Instant::now();
    let mut call = established_with(Side::Caller, 90, RefreshBy::Remote, t0);
    let request = call.reinvite(Bytes::from_static(OFFER)).unwrap();
    for status in [180, 500] {
        let event = call.handle_reinvite_response_at(
            &response(
                &request,
                status,
                &[("Session-Expires", "120;refresher=uas")],
            ),
            0,
            t0 + secs(40),
        );
        assert!(!matches!(event, ReinviteEvent::Answered { .. }), "{status}");
    }
    assert_eq!(call.session_interval(), 90);
    // The expiry of the original interval, 60 s after its start, not of the failed response.
    assert!(
        call.session_expired(t0 + Duration::from_millis(59_999))
            .is_none()
    );
    assert!(call.session_expired(t0 + secs(60)).is_some());
}

/// A re-INVITE from the far end of an established call on `side`, with `extra` headers.
fn peer_reinvite(side: Side, extra: &[(&str, &str)]) -> Request {
    let (call_id, from, to, cseq) = match side {
        Side::Caller => (
            "c1@192.0.2.10",
            "<sip:1003@pbx.example.com>;tag=rt9",
            "<sip:1001@pbx.example.com>;tag=ft1",
            "7 INVITE",
        ),
        Side::Callee => (
            "c2@198.51.100.7",
            "<sip:1003@pbx.example.com>;tag=rt9",
            "<sip:1001@192.0.2.10:40000>;tag=lt1",
            "103 INVITE",
        ),
    };
    let mut h = Headers::new();
    h.push("Via", "SIP/2.0/UDP 198.51.100.7:5070;branch=z9hG4bKpeer");
    h.push("From", from);
    h.push("To", to);
    h.push("Call-ID", call_id);
    h.push("CSeq", cseq);
    h.push("Contact", "<sip:1003@198.51.100.7:5070>");
    h.push("Content-Type", "application/sdp");
    for (name, value) in extra {
        h.push(*name, *value);
    }
    h.push("Content-Length", OFFER.len().to_string());
    Request {
        method: Method::Invite,
        uri: Uri::new("sip:1001@192.0.2.10:40000"),
        headers: h,
        body: Bytes::from_static(OFFER),
    }
}

#[test]
fn the_far_ends_re_invite_is_answered_with_the_timer_headers_and_restarts_the_interval() {
    let t0 = Instant::now();
    for side in [Side::Caller, Side::Callee] {
        let mut call = established_with(side, 90, RefreshBy::Remote, t0);
        let invite = peer_reinvite(
            side,
            &[
                ("Supported", "timer"),
                ("Session-Expires", "120;refresher=uac"),
            ],
        );
        let reply = call.handle_request(&invite);
        assert!(reply.event.is_some(), "{side:?}: handed up");
        // Answered at 41 s: the far end's silence now counts from there, for the new interval.
        let ok = call
            .answer_reinvite_with(Bytes::from_static(OFFER), &[("X-Own", "1")], t0 + secs(41))
            .unwrap();
        assert_eq!(
            ok.headers.get("Session-Expires"),
            Some("120;refresher=uac"),
            "{side:?}"
        );
        assert_eq!(ok.headers.get("Require"), Some("timer"), "{side:?}");
        assert_eq!(
            ok.headers.get("X-Own"),
            Some("1"),
            "{side:?}: the caller's own header"
        );
        assert_eq!(ok.headers.get("Min-SE"), None, "{side:?}");
        assert_eq!(call.session_interval(), 120, "{side:?}");
        assert_eq!(call.session_refresher(), RefreshBy::Remote, "{side:?}");
        // Expiry of 120 s is 120 - 32 = 88 s after the 2xx, not 60 s after the first one.
        let ack = peer_ack(side, &invite);
        call.handle_ack(&ack);
        assert!(
            call.session_expired(t0 + secs(41 + 87)).is_none(),
            "{side:?}"
        );
        assert!(
            call.session_expired(t0 + secs(41 + 88)).is_some(),
            "{side:?}"
        );
    }
}

/// The ACK for the 2xx to `invite`.
fn peer_ack(_side: Side, invite: &Request) -> Request {
    let mut h = Headers::new();
    for name in ["From", "To", "Call-ID"] {
        h.push(name, invite.headers.get(name).unwrap());
    }
    let seq = invite.headers.cseq().unwrap().seq;
    h.push("CSeq", format!("{seq} ACK"));
    Request {
        method: Method::Ack,
        uri: invite.uri.clone(),
        headers: h,
        body: Bytes::new(),
    }
}

#[test]
fn the_far_ends_re_invite_picks_the_refresher_like_the_first_request_does() {
    let t0 = Instant::now();
    for (headers, refresher, wanted) in [
        // Named by the far end, which is the UAC of this request.
        (
            vec![("Session-Expires", "90;refresher=uac")],
            RefreshBy::Remote,
            "90;refresher=uac",
        ),
        (
            vec![("Session-Expires", "90;refresher=uas")],
            RefreshBy::Local,
            "90;refresher=uas",
        ),
        // Not named: the sender refreshes.
        (
            vec![("Session-Expires", "90")],
            RefreshBy::Remote,
            "90;refresher=uac",
        ),
    ] {
        let mut call = established_with(Side::Callee, 300, RefreshBy::Remote, t0);
        let mut all = vec![("Supported", "timer")];
        all.extend(headers);
        let reply = call.handle_request(&peer_reinvite(Side::Callee, &all));
        assert!(reply.event.is_some());
        let ok = call
            .answer_reinvite_with(Bytes::from_static(OFFER), &[], t0 + secs(10))
            .unwrap();
        assert_eq!(ok.headers.get("Session-Expires"), Some(wanted));
        assert_eq!(call.session_refresher(), refresher, "{wanted}");
    }
}

#[test]
fn a_re_invite_that_asks_for_no_timer_turns_the_timer_off_and_its_2xx_says_nothing_of_one() {
    let t0 = Instant::now();
    for headers in [
        vec![],
        vec![("Supported", "timer")],
        vec![("Session-Expires", "90;refresher=uac")],
    ] {
        let mut call = established_with(Side::Callee, 90, RefreshBy::Remote, t0);
        let reply = call.handle_request(&peer_reinvite(Side::Callee, &headers));
        assert!(reply.event.is_some());
        let ok = call
            .answer_reinvite_with(Bytes::from_static(OFFER), &[], t0 + secs(10))
            .unwrap();
        assert_eq!(ok.headers.get("Session-Expires"), None, "{headers:?}");
        assert_eq!(ok.headers.get("Require"), None, "{headers:?}");
        assert_eq!(call.session_interval(), 0, "{headers:?}");
        assert!(call.session_expired(t0 + secs(100_000)).is_none());
    }
}

#[test]
fn a_re_invite_with_an_interval_under_90_is_refused_with_422_and_leaves_the_call_as_it_was() {
    let t0 = Instant::now();
    let mut call = established_with(Side::Callee, 300, RefreshBy::Remote, t0);
    let reply = call.handle_request(&peer_reinvite(
        Side::Callee,
        &[
            ("Supported", "timer"),
            ("Session-Expires", "60;refresher=uac"),
        ],
    ));
    assert_eq!(reply.response.status, 422);
    assert_eq!(reply.response.headers.get("Min-SE"), Some("90"));
    assert!(reply.event.is_none(), "nothing is handed up");
    assert!(!reply.ended);
    assert!(
        call.may_reinvite(),
        "no re-INVITE of the far end is unfinished"
    );
    assert_eq!(call.session_interval(), 300);
}

#[test]
fn a_re_invite_is_not_given_timer_headers_by_a_call_that_asks_for_no_timer() {
    let t0 = Instant::now();
    let mut call = answered(None, &[], t0);
    let reply = call.handle_request(&peer_reinvite(
        Side::Caller,
        &[
            ("Supported", "timer"),
            ("Session-Expires", "30;refresher=uac"),
        ],
    ));
    assert_eq!(
        reply.response.status, 100,
        "no 422 from a call without a timer"
    );
    let ok = call
        .answer_reinvite_with(Bytes::from_static(OFFER), &[], t0)
        .unwrap();
    assert_eq!(ok.headers.get("Session-Expires"), None);
    assert_eq!(ok.headers.get("Require"), None);
}

#[test]
fn no_refresh_is_due_while_our_own_re_invite_is_unanswered_and_it_is_due_again_after_a_491() {
    let t0 = Instant::now();
    let mut call = established_with(Side::Caller, 90, RefreshBy::Local, t0);
    let request = call.reinvite(Bytes::from_static(OFFER)).unwrap();
    assert!(
        !call.session_refresh_due(t0 + secs(45)),
        "ours is in progress"
    );
    assert!(
        !call.session_refresh_due(t0 + secs(500)),
        "still in progress"
    );
    let event = call.handle_reinvite_response_at(&response(&request, 491, &[]), 0, t0 + secs(60));
    assert!(matches!(event, ReinviteEvent::Glare { .. }), "{event:?}");
    assert!(
        call.session_refresh_due(t0 + secs(60)),
        "due the moment it may be sent"
    );
}

#[test]
fn no_refresh_is_due_while_the_far_ends_re_invite_is_unfinished_and_it_is_due_again_when_it_is_refused()
 {
    let t0 = Instant::now();
    let mut call = established_with(Side::Callee, 90, RefreshBy::Local, t0);
    let reply = call.handle_request(&peer_reinvite(Side::Callee, &[]));
    assert!(reply.event.is_some());
    assert!(
        !call.session_refresh_due(t0 + secs(46)),
        "the far end's offer waits for us"
    );
    call.refuse_reinvite(488, "Not Acceptable Here").unwrap();
    assert!(call.session_refresh_due(t0 + secs(47)));
}

#[test]
fn no_refresh_is_due_before_the_first_ack_and_it_is_due_when_the_ack_comes() {
    let t0 = Instant::now();
    let mut call = take_call(
        &[
            ("Supported", "timer"),
            ("Session-Expires", "90;refresher=uas"),
        ],
        Some(SessionTimerConfig::new(1800)),
    )
    .unwrap();
    call.answer(Bytes::from_static(OFFER), t0);
    assert!(
        !call.session_refresh_due(t0 + secs(45)),
        "the 2xx has no ACK yet"
    );
    call.handle_ack(&first_ack());
    assert!(call.session_refresh_due(t0 + secs(50)));
}

/// What one side reports must be what the other expects of it: if one refreshes the other waits,
/// and with no timer neither does anything.
fn assert_complementary(caller: &Call, callee: &Call, step: &str) {
    assert_eq!(
        caller.session_interval(),
        callee.session_interval(),
        "{step}: interval"
    );
    let pair = (caller.session_refresher(), callee.session_refresher());
    assert!(
        matches!(
            pair,
            (RefreshBy::Local, RefreshBy::Remote)
                | (RefreshBy::Remote, RefreshBy::Local)
                | (RefreshBy::None, RefreshBy::None)
        ),
        "{step}: caller {:?}, callee {:?}",
        pair.0,
        pair.1
    );
}

#[test]
fn a_caller_and_a_callee_never_both_refresh_and_never_both_wait() {
    let t0 = Instant::now();
    let on = Some(SessionTimerConfig::new(1800));
    let off = [None, Some(SessionTimerConfig::new(0))];
    let mut configs = vec![(on, on)];
    for o in off {
        configs.push((on, o));
        configs.push((o, on));
        configs.push((o, o));
    }
    for (ours, theirs) in configs {
        let name = format!("caller {ours:?}, callee {theirs:?}");
        let (mut caller, invite) = outgoing(ours);
        let mut callee = Call::incoming_with_session_timer(
            &invite,
            "lt1".into(),
            Uri::new("sip:1003@198.51.100.7:5070"),
            Timers::default(),
            false,
            theirs,
        )
        .unwrap_or_else(|r| panic!("{name}: refused with {}", r.status));
        let ok = callee.answer(Bytes::from_static(OFFER), t0);
        let CallEvent::Answered { ack, .. } = caller.handle_response_at(&ok, t0) else {
            panic!("{name}: not answered");
        };
        callee.handle_ack(&ack);
        assert_complementary(&caller, &callee, &format!("{name}: first INVITE"));

        // The caller's re-INVITE, then the callee's.
        let request = caller.reinvite(Bytes::from_static(OFFER)).unwrap();
        assert!(callee.handle_request(&request).event.is_some(), "{name}");
        let ok = callee
            .answer_reinvite_with(Bytes::from_static(OFFER), &[], t0 + secs(10))
            .unwrap();
        let ReinviteEvent::Answered { ack, .. } =
            caller.handle_reinvite_response_at(&ok, 0, t0 + secs(10))
        else {
            panic!("{name}: re-INVITE not answered");
        };
        callee.handle_ack(&ack);
        assert_complementary(&caller, &callee, &format!("{name}: caller's re-INVITE"));

        let request = callee.reinvite(Bytes::from_static(OFFER)).unwrap();
        assert!(caller.handle_request(&request).event.is_some(), "{name}");
        let ok = caller
            .answer_reinvite_with(Bytes::from_static(OFFER), &[], t0 + secs(20))
            .unwrap();
        let ReinviteEvent::Answered { ack, .. } =
            callee.handle_reinvite_response_at(&ok, 0, t0 + secs(20))
        else {
            panic!("{name}: re-INVITE not answered");
        };
        caller.handle_ack(&ack);
        assert_complementary(&caller, &callee, &format!("{name}: callee's re-INVITE"));
    }
}

#[test]
fn the_min_se_of_a_request_from_the_far_end_is_repeated_in_our_next_re_invite() {
    let t0 = Instant::now();
    let mut call = established_with(Side::Callee, 300, RefreshBy::Local, t0);
    let reply = call.handle_request(&peer_reinvite(
        Side::Callee,
        &[
            ("Supported", "timer"),
            ("Session-Expires", "300;refresher=uas"),
            ("Min-SE", "120"),
        ],
    ));
    assert!(reply.event.is_some());
    call.answer_reinvite_with(Bytes::from_static(OFFER), &[], t0 + secs(10))
        .unwrap();
    call.handle_ack(&peer_ack(Side::Callee, &peer_reinvite(Side::Callee, &[])));
    let request = call.reinvite(Bytes::from_static(OFFER)).unwrap();
    assert_eq!(request.headers.get("Min-SE"), Some("120"));
    assert_eq!(
        request.headers.get("Session-Expires"),
        Some("300;refresher=uac")
    );
}

#[test]
fn a_422_to_our_refresh_raises_the_interval_and_min_se_of_the_next_one() {
    let t0 = Instant::now();
    let mut call = established_with(Side::Caller, 100, RefreshBy::Local, t0);
    let request = call.reinvite(Bytes::from_static(OFFER)).unwrap();
    let event = call.handle_reinvite_response_at(
        &response(&request, 422, &[("Min-SE", "200")]),
        0,
        t0 + secs(50),
    );
    assert!(
        matches!(&event, ReinviteEvent::Rejected { status: 422, .. }),
        "{event:?}"
    );
    // Section 10: the session still ends at the old expiry; the next try asks for more.
    assert_eq!(call.session_interval(), 100);
    let next = call.reinvite(Bytes::from_static(OFFER)).unwrap();
    assert_eq!(next.headers.get("Min-SE"), Some("200"));
    assert_eq!(
        next.headers.get("Session-Expires"),
        Some("200;refresher=uac")
    );
}

#[test]
fn a_refresh_that_fails_is_tried_again_halfway_to_when_the_far_end_gives_up_not_at_once() {
    let t0 = Instant::now();
    let mut call = established_with(Side::Caller, 90, RefreshBy::Local, t0);
    let request = call.reinvite(Bytes::from_static(OFFER)).unwrap();
    let event = call.handle_reinvite_response_at(&response(&request, 500, &[]), 0, t0 + secs(46));
    assert!(
        matches!(event, ReinviteEvent::Rejected { status: 500, .. }),
        "{event:?}"
    );
    // 46 s in; the far end gives up at 60 s (90 less a third, RFC 4028 section 10), 14 s on:
    // the next try is 7 s on, before it does.
    assert!(!call.session_refresh_due(t0 + secs(46)));
    assert!(!call.session_refresh_due(t0 + Duration::from_millis(52_999)));
    assert!(call.session_refresh_due(t0 + secs(53)));

    // Past the expiry the far end may hang up any time: try every second.
    let request = call.reinvite(Bytes::from_static(OFFER)).unwrap();
    call.handle_reinvite_response_at(&response(&request, 500, &[]), 0, t0 + secs(95));
    assert!(!call.session_refresh_due(t0 + secs(95)));
    assert!(call.session_refresh_due(t0 + secs(96)));
}

#[test]
fn a_refresh_answered_with_481_or_408_or_not_at_all_ends_the_call_with_a_bye() {
    let t0 = Instant::now();
    for status in [481, 408] {
        let mut call = established_with(Side::Caller, 90, RefreshBy::Local, t0);
        let request = call.reinvite(Bytes::from_static(OFFER)).unwrap();
        let event =
            call.handle_reinvite_response_at(&response(&request, status, &[]), 0, t0 + secs(46));
        let ReinviteEvent::Ended { bye, .. } = event else {
            panic!("{status}: {event:?}");
        };
        assert_eq!(bye.method, Method::Bye);
        assert!(!call.may_reinvite());
        assert!(
            !call.session_refresh_due(t0 + secs(100_000)),
            "{status}: over"
        );
    }
    let mut call = established_with(Side::Caller, 90, RefreshBy::Local, t0);
    call.reinvite(Bytes::from_static(OFFER)).unwrap();
    let event = call.reinvite_timed_out();
    assert!(
        matches!(event, ReinviteEvent::Ended { status: 408, .. }),
        "{event:?}"
    );
    assert!(!call.session_refresh_due(t0 + secs(100_000)));
}

#[test]
fn the_polled_timer_names_the_refresh_for_the_refresher_and_the_expiry_for_the_other_side() {
    let t0 = Instant::now();
    let mut refresher = established_with(Side::Caller, 90, RefreshBy::Local, t0);
    assert_eq!(refresher.next_timeout(), Some(t0 + secs(45)));
    // While our re-INVITE is out there is nothing to wake for: its response comes by itself.
    refresher.reinvite(Bytes::from_static(OFFER)).unwrap();
    assert_eq!(refresher.next_timeout(), None);

    let mut waiting = established_with(Side::Callee, 90, RefreshBy::Remote, t0);
    assert_eq!(waiting.next_timeout(), Some(t0 + secs(60)));
    assert!(
        waiting
            .handle_timeout(t0 + Duration::from_millis(59_999))
            .is_none()
    );
    let bye = waiting.handle_timeout(t0 + secs(60)).expect("expired");
    assert_eq!(bye.method, Method::Bye);
    assert_eq!(waiting.next_timeout(), None);

    let none = answered(Some(SessionTimerConfig::new(1800)), &[], t0);
    assert_eq!(none.next_timeout(), None);
}

#[test]
fn a_2xx_handled_without_a_clock_starts_its_interval_at_the_first_instant_the_call_is_given() {
    let (mut call, invite) = outgoing(Some(SessionTimerConfig::new(1800)));
    let ok = response(&invite, 200, &[("Session-Expires", "90;refresher=uac")]);
    assert!(matches!(
        call.handle_response(&ok),
        CallEvent::Answered { .. }
    ));
    assert_eq!(call.session_interval(), 90);
    assert_eq!(call.next_timeout(), None, "no instant to count from yet");

    let t0 = Instant::now();
    assert!(
        !call.session_refresh_due(t0),
        "this call starts the interval"
    );
    assert_eq!(call.next_timeout(), Some(t0 + secs(45)));
    assert!(!call.session_refresh_due(t0 + Duration::from_millis(44_999)));
    assert!(call.session_refresh_due(t0 + secs(45)));
}

#[test]
fn the_invite_with_credentials_asks_for_the_timer_as_well() {
    let (mut call, invite) = outgoing(Some(SessionTimerConfig::new(1800)));
    let CallEvent::Send(retry) = call.handle_response(&response(&invite, 401, &[CHALLENGE])) else {
        panic!("expected the retry with credentials");
    };
    assert!(retry.headers.get("Authorization").is_some());
    assert_eq!(retry.headers.get("Supported"), Some("timer"));
    assert_eq!(retry.headers.get("Session-Expires"), Some("1800"));
    assert_eq!(retry.headers.get("Min-SE"), Some("90"));
}

#[test]
fn our_invite_asks_for_a_timer_with_supported_session_expires_and_min_se() {
    let (_call, invite) = outgoing(Some(SessionTimerConfig::new(1800)));
    assert_eq!(invite.headers.get("Supported"), Some("timer"));
    assert_eq!(invite.headers.get("Session-Expires"), Some("1800"));
    assert_eq!(invite.headers.get("Min-SE"), Some("90"));
}

#[test]
fn without_a_timer_our_invite_carries_no_timer_header_at_all() {
    for timer in [None, Some(SessionTimerConfig::new(0))] {
        let (_call, invite) = outgoing(timer);
        for name in ["Supported", "Session-Expires", "Min-SE", "Require"] {
            assert_eq!(invite.headers.get(name), None, "{name} with {timer:?}");
        }
    }
}

#[test]
fn a_callee_that_lowered_the_interval_gives_up_and_refreshes_by_the_lowered_one() {
    let t0 = Instant::now();
    let ours = Some(SessionTimerConfig::new(90));
    // The caller refreshes: the call expires 90 - 30 s after the 2xx, not 1800 - 32 s.
    let mut call = callee_established(
        &[
            ("Supported", "timer"),
            ("Session-Expires", "1800;refresher=uac"),
            ("Min-SE", "90"),
        ],
        ours,
        t0,
    );
    assert_eq!(call.session_interval(), 90);
    assert!(
        call.session_expired(t0 + Duration::from_millis(59_999))
            .is_none()
    );
    assert!(call.session_expired(t0 + secs(60)).is_some());
    // We refresh: a refresh is due at half of the lowered interval.
    let mut call = callee_established(
        &[
            ("Supported", "timer"),
            ("Session-Expires", "1800;refresher=uas"),
            ("Min-SE", "90"),
        ],
        ours,
        t0,
    );
    assert_eq!(call.session_interval(), 90);
    assert!(!call.session_refresh_due(t0 + Duration::from_millis(44_999)));
    assert!(call.session_refresh_due(t0 + secs(45)));
}

#[test]
fn a_re_invite_that_asks_for_1800_again_is_answered_with_our_90_again() {
    let t0 = Instant::now();
    let ours = Some(SessionTimerConfig::new(90));
    let mut call = callee_established(
        &[
            ("Supported", "timer"),
            ("Session-Expires", "1800;refresher=uac"),
            ("Min-SE", "90"),
        ],
        ours,
        t0,
    );
    let invite = peer_reinvite(
        Side::Callee,
        &[
            ("Supported", "timer"),
            ("Session-Expires", "1800;refresher=uac"),
            ("Min-SE", "90"),
        ],
    );
    let reply = call.handle_request(&invite);
    assert!(reply.event.is_some(), "handed up");
    let ok = call
        .answer_reinvite(Bytes::from_static(OFFER), t0 + secs(20))
        .unwrap();
    assert_eq!(ok.headers.get("Session-Expires"), Some("90;refresher=uac"));
    assert_eq!(call.session_interval(), 90);
    call.handle_ack(&peer_ack(Side::Callee, &invite));
    assert!(
        call.session_expired(t0 + secs(20 + 59)).is_none(),
        "the interval restarted at the 2xx"
    );
    assert!(call.session_expired(t0 + secs(20 + 60)).is_some());
}
