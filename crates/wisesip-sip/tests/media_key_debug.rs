//! A session description may have an SRTP key in it (`a=crypto`, RFC 4568). No `Debug` output of a
//! message, a call or a transaction shows it, neither as text nor as a list of byte values.
use bytes::Bytes;
use std::fmt::Debug;
use std::time::Instant;
use wisesip_sip::call::{Call, CallConfig, CallEvent, ReinviteEvent};
use wisesip_sip::framing::StreamFramer;
use wisesip_sip::invite_client::InviteClient;
use wisesip_sip::message::{Headers, Method, Request, Response, SipMessage, Uri};
use wisesip_sip::server_tx::{InviteServer, NonInviteServer};
use wisesip_sip::timers::Timers;
use wisesip_sip::transaction::NonInviteClient;
use wisesip_sip::transaction_layer::TransactionLayer;

const KEY: &str = "AQEBAQEBAQEBAQEBAQEBAWVlZWVlZWVlZWVlZWVl";

fn sdp() -> Bytes {
    let line = format!("v=0\r\na=crypto:1 AES_CM_128_HMAC_SHA1_80 inline:{KEY}\r\n");
    Bytes::from(line.into_bytes())
}

#[track_caller]
fn hides_the_key(value: &impl Debug) {
    let as_numbers = format!("{:?}", KEY.as_bytes());
    let as_numbers = as_numbers.trim_matches(['[', ']']);
    let shown = format!("{value:?}");
    assert!(!shown.contains(KEY), "{shown}");
    assert!(!shown.contains(as_numbers), "{shown}");
}

/// A call to 1003 and its INVITE, whose offer has the key.
fn outgoing() -> (Call, Request) {
    let config = CallConfig {
        user: "1001".into(),
        password: "pw".into(),
        domain: "pbx.example.com".into(),
        target: "1003".into(),
        contact: Uri::new("sip:1001@192.0.2.10:40000"),
        call_id: "c1@192.0.2.10".into(),
        from_tag: "ft1".into(),
        cnonce: "cn1".into(),
        session_timer: None,
    };
    Call::outgoing(config, sdp()).unwrap()
}

/// The far end's 200 to `request`, whose answer has the key.
fn ok(request: &Request) -> Response {
    let mut ok = Response::for_request(request, 200, "OK");
    let mut headers = Headers::new();
    for (name, value) in ok.headers.iter() {
        if name == "To" {
            let bare = value.split(";tag=").next().unwrap_or(value);
            headers.push("To", format!("{bare};tag=rt9"));
        } else {
            headers.push(name, value);
        }
    }
    headers.push("Contact", "<sip:1003@198.51.100.7:5070>");
    ok.headers = headers;
    ok.body = sdp();
    ok
}

#[test]
fn messages_hide_the_key_and_show_any_other_body() {
    let (_, invite) = outgoing();
    let ok = ok(&invite);
    hides_the_key(&invite);
    hides_the_key(&ok);
    hides_the_key(&SipMessage::Request(invite.clone()));
    let plain = Request {
        body: Bytes::from_static(b"hello"),
        ..invite
    };
    assert!(format!("{plain:?}").contains("hello"));
}

#[test]
fn a_call_and_its_events_hide_the_key() {
    let (mut call, invite) = outgoing();
    hides_the_key(&call);
    let answered = call.handle_response(&ok(&invite));
    assert!(matches!(answered, CallEvent::Answered { .. }));
    hides_the_key(&answered);

    let ours = call.reinvite(sdp()).unwrap();
    hides_the_key(&call);
    let answered = call.handle_reinvite_response(&ok(&ours), 0);
    assert!(matches!(answered, ReinviteEvent::Answered { .. }));
    hides_the_key(&answered);

    let mut headers = Headers::new();
    headers.push("Via", "SIP/2.0/UDP 198.51.100.7:5070;branch=z9hG4bKpeer");
    headers.push("From", "<sip:1003@pbx.example.com>;tag=rt9");
    headers.push("To", "<sip:1001@pbx.example.com>;tag=ft1");
    headers.push("Call-ID", "c1@192.0.2.10");
    headers.push("CSeq", "1 INVITE");
    headers.push("Contact", "<sip:1003@198.51.100.7:5070>");
    headers.push("Content-Type", "application/sdp");
    let theirs = Request {
        method: Method::Invite,
        uri: Uri::new("sip:1001@192.0.2.10:40000"),
        headers,
        body: sdp(),
    };
    let reply = call.handle_request(&theirs);
    assert!(reply.event.is_some(), "{reply:?}");
    hides_the_key(&reply);
    hides_the_key(&call);
    let ok = call.answer_reinvite(sdp(), Instant::now()).unwrap();
    hides_the_key(&ok);
    hides_the_key(&call);

    let mut incoming = Call::incoming(&invite, "lt1".into(), invite.uri.clone()).unwrap();
    hides_the_key(&incoming);
    hides_the_key(&incoming.answer(sdp(), Instant::now()));
    hides_the_key(&incoming);
}

#[test]
fn transactions_and_the_framer_hide_the_key() {
    let now = Instant::now();
    let (_, invite) = outgoing();
    let ok = ok(&invite);
    let timers = Timers::default();
    hides_the_key(&InviteClient::new(invite.clone(), false, timers, now));
    hides_the_key(&NonInviteClient::new(invite.clone(), false, now));
    let mut server = InviteServer::new(&invite, false, timers, now);
    server.respond(ok.clone(), now);
    hides_the_key(&server);
    let mut server = NonInviteServer::new(&invite, false, timers, now);
    server.respond(ok.clone(), now);
    hides_the_key(&server);

    let mut layer = TransactionLayer::new(timers, false);
    let to = "192.0.2.1:5060".parse().unwrap();
    layer.send_stateless(SipMessage::Request(invite.clone()), to);
    hides_the_key(&layer);
    let transmit = layer.poll_transmit().unwrap();
    assert!(
        transmit
            .bytes
            .windows(KEY.len())
            .any(|w| w == KEY.as_bytes())
    );
    hides_the_key(&transmit);

    let mut framer = StreamFramer::new(65_536);
    framer.push(&transmit.bytes);
    hides_the_key(&framer);
}
