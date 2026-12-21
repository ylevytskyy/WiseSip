//! RFC 3261 section 12 dialogs, checked against the RFC 3665 section 3.2 call flow (Alice calls
//! Bob through two proxies that both Record-Route).
use wisesip_sip::dialog::{Dialog, DialogError};
use wisesip_sip::message::{Method, Request, Response, SipMessage};
use wisesip_sip::parse;

fn vector(name: &str) -> SipMessage {
    let path = format!(
        "{}/tests/vectors/rfc3665/{name}.txt",
        env!("CARGO_MANIFEST_DIR")
    );
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
    parse(text.replace('\n', "\r\n").as_bytes()).unwrap_or_else(|e| panic!("{path}: {e}"))
}

fn request(name: &str) -> Request {
    match vector(name) {
        SipMessage::Request(r) => r,
        SipMessage::Response(_) => panic!("{name} is not a request"),
    }
}

fn response(name: &str) -> Response {
    match vector(name) {
        SipMessage::Response(r) => r,
        SipMessage::Request(_) => panic!("{name} is not a response"),
    }
}

fn alice() -> Dialog {
    Dialog::from_uac(
        &request("f4_invite_alice_to_proxy1"),
        &response("f14_200_proxy1_to_alice"),
    )
    .expect("Alice's dialog")
}

fn bob() -> Dialog {
    Dialog::from_uas(&request("f7_invite_proxy2_to_bob"), "314159").expect("Bob's dialog")
}

const ALICE: &str = "Alice <sip:alice@atlanta.example.com>;tag=9fxced76sl";
const BOB: &str = "Bob <sip:bob@biloxi.example.com>;tag=314159";
const CALL_ID: &str = "3848276298220188511@atlanta.example.com";

fn routes(r: &Request) -> Vec<&str> {
    r.headers.get_all("Route").collect()
}

// The RFC's F15 and F18 print the Request-URI without the Contact's `;transport=tcp`; section
// 12.2.1.1 says the remote target is used whole, so that is what is expected here.

#[test]
fn the_callers_ack_matches_rfc_3665_f15() {
    let ack = alice().ack(2);
    assert_eq!(ack.method, Method::Ack);
    assert_eq!(
        ack.uri.as_str(),
        "sip:bob@client.biloxi.example.com;transport=tcp"
    );
    assert_eq!(
        routes(&ack),
        [
            "<sip:ss1.atlanta.example.com;lr>",
            "<sip:ss2.biloxi.example.com;lr>"
        ]
    );
    assert_eq!(ack.headers.get("From"), Some(ALICE));
    assert_eq!(ack.headers.get("To"), Some(BOB));
    assert_eq!(ack.headers.get("Call-ID"), Some(CALL_ID));
    assert_eq!(ack.headers.get("CSeq"), Some("2 ACK"));
    assert_eq!(ack.headers.get("Max-Forwards"), Some("70"));
    assert_eq!(ack.headers.get("Content-Length"), Some("0"));
}

#[test]
fn the_callees_bye_matches_rfc_3665_f18() {
    let bye = bob().request(Method::Bye);
    assert_eq!(bye.method, Method::Bye);
    assert_eq!(
        bye.uri.as_str(),
        "sip:alice@client.atlanta.example.com;transport=tcp"
    );
    assert_eq!(
        routes(&bye),
        [
            "<sip:ss2.biloxi.example.com;lr>",
            "<sip:ss1.atlanta.example.com;lr>"
        ]
    );
    assert_eq!(bye.headers.get("From"), Some(BOB));
    assert_eq!(bye.headers.get("To"), Some(ALICE));
    assert_eq!(bye.headers.get("Call-ID"), Some(CALL_ID));
    // "Note that the CSeq is NOT 3": each side counts its own requests.
    assert_eq!(bye.headers.get("CSeq"), Some("1 BYE"));
}

#[test]
fn the_callers_requests_count_on_from_the_invite() {
    let mut d = alice();
    assert_eq!(d.request(Method::Bye).headers.get("CSeq"), Some("3 BYE"));
    assert_eq!(
        d.request(Method::Options).headers.get("CSeq"),
        Some("4 OPTIONS")
    );
}

#[test]
fn a_request_belongs_to_the_dialog_only_with_its_call_id_and_both_tags() {
    let alice = alice();
    let mut bye = bob().request(Method::Bye);
    assert!(alice.matches(&bye));

    let rebuild = |from: &str, to: &str, call_id: &str| {
        let mut h = wisesip_sip::Headers::new();
        h.push("From", from);
        h.push("To", to);
        h.push("Call-ID", call_id);
        h.push("CSeq", "1 BYE");
        h
    };
    bye.headers = rebuild(BOB, ALICE, "other@atlanta.example.com");
    assert!(!alice.matches(&bye));
    bye.headers = rebuild("Bob <sip:bob@biloxi.example.com>;tag=zzz", ALICE, CALL_ID);
    assert!(!alice.matches(&bye));
    bye.headers = rebuild(
        BOB,
        "Alice <sip:alice@atlanta.example.com>;tag=zzz",
        CALL_ID,
    );
    assert!(!alice.matches(&bye));
}

#[test]
fn a_remote_request_must_carry_a_higher_cseq_than_the_last_one() {
    let mut alice = alice();
    let mut bob = bob();
    let first = bob.request(Method::Options);
    let second = bob.request(Method::Bye);
    assert!(alice.accept_remote_cseq(&second));
    assert!(!alice.accept_remote_cseq(&first));
    assert!(!alice.accept_remote_cseq(&second));
}

#[test]
fn a_strict_router_at_the_head_of_the_route_set_takes_the_request_uri() {
    // Section 12.2.1.1: without `lr` the first route becomes the Request-URI and the remote
    // target goes last in Route.
    let mut ok = response("f14_200_proxy1_to_alice");
    let mut h = wisesip_sip::Headers::new();
    for (name, value) in ok.headers.iter() {
        if !name.eq_ignore_ascii_case("Record-Route") {
            h.push(name, value);
        }
    }
    h.push(
        "Record-Route",
        "<sip:ss2.biloxi.example.com;lr>, <sip:ss1.atlanta.example.com>",
    );
    ok.headers = h;
    let mut d = Dialog::from_uac(&request("f4_invite_alice_to_proxy1"), &ok).unwrap();
    let bye = d.request(Method::Bye);
    assert_eq!(bye.uri.as_str(), "sip:ss1.atlanta.example.com");
    assert_eq!(
        routes(&bye),
        [
            "<sip:ss2.biloxi.example.com;lr>",
            "<sip:bob@client.biloxi.example.com;transport=tcp>"
        ]
    );
}

#[test]
fn an_address_written_in_a_routes_quoted_name_is_not_the_route() {
    let mut invite = request("f7_invite_proxy2_to_bob");
    let mut h = wisesip_sip::Headers::new();
    for (name, value) in invite.headers.iter() {
        if !name.eq_ignore_ascii_case("Record-Route") {
            h.push(name, value);
        }
    }
    h.push(
        "Record-Route",
        r#""x \" <sip:other.example.com;lr>" <sip:ss1.atlanta.example.com>"#,
    );
    invite.headers = h;
    let bye = Dialog::from_uas(&invite, "314159")
        .unwrap()
        .request(Method::Bye);
    // No `lr` on the route itself: a strict router, which takes the Request-URI.
    assert_eq!(bye.uri.as_str(), "sip:ss1.atlanta.example.com");
}

#[test]
fn a_200_without_a_contact_or_a_to_tag_makes_no_dialog() {
    let invite = request("f4_invite_alice_to_proxy1");
    let strip = |drop: &str, to: Option<&str>| {
        let mut ok = response("f14_200_proxy1_to_alice");
        let mut h = wisesip_sip::Headers::new();
        for (name, value) in ok.headers.iter() {
            if name.eq_ignore_ascii_case(drop) {
                continue;
            }
            match (name.eq_ignore_ascii_case("To"), to) {
                (true, Some(v)) => h.push("To", v),
                _ => h.push(name, value),
            }
        }
        ok.headers = h;
        ok
    };
    assert_eq!(
        Dialog::from_uac(&invite, &strip("Contact", None)).unwrap_err(),
        DialogError::Missing("Contact")
    );
    assert_eq!(
        Dialog::from_uac(
            &invite,
            &strip("-", Some("Bob <sip:bob@biloxi.example.com>"))
        )
        .unwrap_err(),
        DialogError::Missing("remote tag")
    );
}
