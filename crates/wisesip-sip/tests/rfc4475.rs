//! RFC 4475 (SIP torture tests) against `wisesip_sip::parse`.
//!
//! The 50 files under `tests/vectors/rfc4475/` are the RFC's own Appendix A archive, unmodified.
//! Every expectation below is read from the RFC's text for that message ("Message Details : <file>"
//! in section 3), not from what the parser does.
//!
//! Classes:
//! - `Valid`: the RFC says the message is well formed, or that a parser must accept it. It must
//!   parse; method or status, Call-ID and CSeq must match the RFC text. The table notes the
//!   messages that are valid but semantically odd (an element rejects or ignores them later).
//! - `Syntax`: the RFC says the message is malformed and should be rejected (400, or dropped);
//!   `parse` must return `ParseError`.
//! - `LaterLayer`: the RFC says the parser must not break, and the message is rejected at the
//!   transaction or application layer, or its fault sits inside one header value. `parse` must
//!   not panic. Where the RFC calls a header value syntactically invalid, `header` names the typed
//!   accessor that must refuse it.
//! - `Either`: the RFC explicitly lets an element be liberal and accept, or reject; only no panic.
//! - `Unlisted`: a file in the archive that the RFC text never discusses; only no panic.

use std::collections::BTreeSet;
use std::path::PathBuf;

use wisesip_sip::{SipMessage, parse};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Class {
    Valid,
    Syntax,
    LaterLayer,
    Either,
    Unlisted,
}

#[derive(Clone, Copy, Debug)]
enum Header {
    Via,
    CSeq,
    To,
    Contact,
}

/// What a valid message must look like: start line identity, Call-ID, CSeq.
struct Identity {
    /// Request method, or the status code of a response.
    start: Start,
    call_id: &'static str,
    cseq: u32,
    cseq_method: &'static str,
}

#[derive(Clone, Copy)]
enum Start {
    Method(&'static str),
    Status(u16),
}

struct Entry {
    file: &'static str,
    class: Class,
    /// RFC section and the reason for the class.
    note: &'static str,
    identity: Option<Identity>,
    header: Option<Header>,
}

fn valid(
    file: &'static str,
    note: &'static str,
    start: Start,
    call_id: &'static str,
    cseq: u32,
    cseq_method: &'static str,
) -> Entry {
    Entry {
        file,
        class: Class::Valid,
        note,
        identity: Some(Identity {
            start,
            call_id,
            cseq,
            cseq_method,
        }),
        header: None,
    }
}

fn other(file: &'static str, class: Class, note: &'static str, header: Option<Header>) -> Entry {
    Entry {
        file,
        class,
        note,
        identity: None,
        header,
    }
}

fn table() -> Vec<Entry> {
    use Class::*;
    use Header as H;
    use Start::{Method as M, Status as S};
    let longreq_call_id: &'static str =
        Box::leak(format!("longreq.one{}longcallid", "really".repeat(20)).into_boxed_str());
    vec![
        // 3.1.1 Valid messages
        valid(
            "wsinv",
            "3.1.1.1 all elements should treat as well-formed",
            M("INVITE"),
            "wsinv.ndaksdj@192.0.2.1",
            9,
            "INVITE",
        ),
        valid(
            "intmeth",
            "3.1.1.2 valid; method is unknown (odd: endpoint answers 501)",
            M("!interesting-Method0123456789_*+`.%indeed'~"),
            r#"intmeth.word%ZK-!.*_+'@word`~)(><:\/"][?}{"#,
            139122385,
            "!interesting-Method0123456789_*+`.%indeed'~",
        ),
        valid(
            "esc01",
            "3.1.1.3 syntactically valid, parser must accept",
            M("INVITE"),
            "esc01.239409asdfakjkn23onasd0-3234",
            234234,
            "INVITE",
        ),
        valid(
            "escnull",
            "3.1.1.4 well formed, parsers must accept (NUL in URIs)",
            M("REGISTER"),
            "escnull.39203ndfvkjdasfkq3w4otrq0adsfdfnavd",
            14398234,
            "REGISTER",
        ),
        valid(
            "esc02",
            "3.1.1.5 well formed; method RE%47IST%45R is unknown (odd: 501)",
            M("RE%47IST%45R"),
            "esc02.asdfnqwo34rq23i34jrjasdcnl23nrlknsdf",
            29344,
            "RE%47IST%45R",
        ),
        valid(
            "lwsdisp",
            "3.1.1.6 grammar bug (no LWS before <); elements should accept",
            M("OPTIONS"),
            "lwsdisp.1234abcd@funky.example.com",
            60,
            "OPTIONS",
        ),
        valid(
            "longreq",
            "3.1.1.7 well-formed, very long values",
            M("INVITE"),
            longreq_call_id,
            3882340,
            "INVITE",
        ),
        valid(
            "dblreq",
            "3.1.1.8 one REGISTER; trailing octets of the datagram are noise (odd)",
            M("REGISTER"),
            "dblreq.0ha0isndaksdj99sdfafnl3lk233412",
            8,
            "REGISTER",
        ),
        valid(
            "semiuri",
            "3.1.1.9 receiving elements accept as well-formed",
            M("OPTIONS"),
            "semiuri.0ha0isndaksdj",
            8,
            "OPTIONS",
        ),
        valid(
            "transports",
            "3.1.1.10 parsers must accept",
            M("OPTIONS"),
            "transports.kijh4akdnaqjkwendsasfdj",
            60,
            "OPTIONS",
        ),
        valid(
            "mpart01",
            "3.1.1.11 parsers must accept; body holds NULs",
            M("MESSAGE"),
            "3d9485ad0c49859b@Zmx1ZmZ5LW1hYy0xNi5sb2NhbA..",
            1,
            "MESSAGE",
        ),
        valid(
            "unreason",
            "3.1.1.12 well formed, parser must accept (odd reason phrase)",
            S(200),
            "unreason.1234ksdfak3j2erwedfsASdf",
            35,
            "INVITE",
        ),
        valid(
            "noreason",
            "3.1.1.13 well-formed, parser must accept (empty reason)",
            S(100),
            "noreason.asndj203insdf99223ndf",
            35,
            "INVITE",
        ),
        // 3.1.2 Invalid messages
        other(
            "badinv01",
            LaterLayer,
            "3.1.2.1 Via and Contact values are syntactically invalid; the header values are where it fails",
            Some(H::Via),
        ),
        other(
            "clerr",
            Syntax,
            "3.1.2.2 Content-Length larger than the datagram: 400",
            None,
        ),
        other(
            "ncl",
            Syntax,
            "3.1.2.3 negative Content-Length: error",
            None,
        ),
        other(
            "scalar02",
            LaterLayer,
            "3.1.2.4 CSeq > 2**32-1 is 400; fault sits in a header value",
            Some(H::CSeq),
        ),
        other(
            "scalarlg",
            LaterLayer,
            "3.1.2.5 response CSeq > 2**32-1; element discards it; header value fault",
            Some(H::CSeq),
        ),
        other(
            "quotbal",
            LaterLayer,
            "3.1.2.6 unterminated quote in To display name: 400; header value fault",
            Some(H::To),
        ),
        other(
            "ltgtruri",
            Syntax,
            "3.1.2.7 Request-URI inside <>: reasonable always to reject",
            None,
        ),
        other(
            "lwsruri",
            Syntax,
            "3.1.2.8 embedded LWS in Request-URI: should respond 400",
            None,
        ),
        other(
            "lwsstart",
            Either,
            "3.1.2.9 multiple SP in request line: acceptable to reject, or ignore the extra SP",
            None,
        ),
        other(
            "trws",
            Either,
            "3.1.2.10 trailing SP on request line: acceptable to reject, or ignore",
            None,
        ),
        other(
            "escruri",
            Either,
            "3.1.2.11 escaped headers in Request-URI: acceptable to reject, or ignore them",
            None,
        ),
        other(
            "baddate",
            Either,
            "3.1.2.12 non-GMT Date zone: acceptable to reject, or be liberal",
            None,
        ),
        other(
            "regbadct",
            LaterLayer,
            "3.1.2.13 Contact URI with escaped header not in <>: 400; header value fault",
            Some(H::Contact),
        ),
        other(
            "badaspec",
            LaterLayer,
            "3.1.2.14 spaces inside addr-spec of To: must not break, reasonable to reject; header value fault",
            Some(H::To),
        ),
        other(
            "baddn",
            LaterLayer,
            "3.1.2.15 non-token display name unquoted: reasonable always to reject; header value fault",
            Some(H::To),
        ),
        other(
            "badvers",
            Syntax,
            "3.1.2.16 SIP/7.0: malformed for an RFC 3261 element (505)",
            None,
        ),
        other(
            "mismatch01",
            LaterLayer,
            "3.1.2.17 start-line method differs from CSeq method: 400 (needs two headers; transaction layer)",
            None,
        ),
        other(
            "mismatch02",
            LaterLayer,
            "3.1.2.18 unknown method with CSeq mismatch: 501 or 400 (transaction layer)",
            None,
        ),
        other(
            "bigcode",
            Syntax,
            "3.1.2.19 status code above 699: drop",
            None,
        ),
        // 3.2 Transaction layer
        other(
            "badbranch",
            LaterLayer,
            "3.2.1 empty branch after z9hG4bK: parser must not break; transaction layer decides",
            None,
        ),
        // 3.3 Application layer
        other(
            "insuf",
            LaterLayer,
            "3.3.1 no Call-ID, From, To: must not break; ideally 400 (application layer)",
            None,
        ),
        valid(
            "unkscm",
            "3.3.2 parser must accept (odd: unknown Request-URI scheme, 416)",
            M("OPTIONS"),
            "unkscm.nasdfasser0q239nwsdfasdkl34",
            3923423,
            "OPTIONS",
        ),
        valid(
            "novelsc",
            "3.3.3 parser must accept (odd: atypical scheme in Request-URI)",
            M("OPTIONS"),
            "novelsc.asdfasser0q239nwsdfasdkl34",
            3923423,
            "OPTIONS",
        ),
        valid(
            "unksm2",
            "3.3.4 syntactically valid, parsers must not fail (odd: registrar answers 400)",
            M("REGISTER"),
            "unksm2.daksdj@hyphenated-host.example.com",
            234902,
            "REGISTER",
        ),
        valid(
            "bext01",
            "3.3.5 well formed (odd: answered 420 Bad Extension)",
            M("OPTIONS"),
            "bext01.0ha0isndaksdj",
            8,
            "OPTIONS",
        ),
        valid(
            "invut",
            "3.3.6 syntactically valid, parser must not fail (odd: 415)",
            M("INVITE"),
            "invut.0ha0isndaksdjadsfij34n23d",
            235448,
            "INVITE",
        ),
        valid(
            "regaut01",
            "3.3.7 well formed, parser must not fail (odd: unknown auth scheme)",
            M("REGISTER"),
            "regaut01.0ha0isndaksdj",
            9338,
            "REGISTER",
        ),
        other(
            "multi01",
            LaterLayer,
            "3.3.8 several Call-ID/To/From/CSeq/Max-Forwards: must not break; 400 later",
            None,
        ),
        other(
            "mcl01",
            Syntax,
            "3.3.9 conflicting Content-Length: framing error, equivalent to an invalid value",
            None,
        ),
        valid(
            "bcast",
            "3.3.10 well formed, parsers must not fail (odd: broadcast Via, endpoint discards)",
            S(200),
            "bcast.0384840201234ksdfak3j2erwedfsASdf",
            35,
            "INVITE",
        ),
        valid(
            "zeromf",
            "3.3.11 legal request (odd: Max-Forwards 0, proxy answers 483)",
            M("OPTIONS"),
            "zeromf.jfasdlfnm2o2l43r5u0asdfas",
            39234321,
            "OPTIONS",
        ),
        valid(
            "cparam01",
            "3.3.12 REGISTER should succeed (Contact param, not URI param)",
            M("REGISTER"),
            "cparam01.70710@saturn.example.com",
            2,
            "REGISTER",
        ),
        valid(
            "cparam02",
            "3.3.13 REGISTER should succeed",
            M("REGISTER"),
            "cparam02.70710@saturn.example.com",
            3,
            "REGISTER",
        ),
        valid(
            "regescrt",
            "3.3.14 REGISTER should succeed",
            M("REGISTER"),
            "regescrt.k345asrl3fdbv@192.0.2.1",
            14398234,
            "REGISTER",
        ),
        other(
            "sdp01",
            LaterLayer,
            "3.3.15 Accept lacks application/sdp: 406 or 400 (application layer)",
            None,
        ),
        // 3.4 Backward compatibility
        valid(
            "inv2543",
            "3.4.1 legal RFC 2543 message RFC 3261 elements should accept (odd: no branch, tag, Content-Length, Max-Forwards)",
            M("INVITE"),
            "inv2543.1717@ift.client.example.com",
            56,
            "INVITE",
        ),
        // Not discussed in the RFC text
        other(
            "test",
            Unlisted,
            "in the Appendix A archive, no section describes it",
            None,
        ),
    ]
}

fn dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/vectors/rfc4475")
}

fn read(file: &str) -> Vec<u8> {
    std::fs::read(dir().join(format!("{file}.dat"))).unwrap_or_else(|e| panic!("{file}: {e}"))
}

fn of_class(class: Class) -> Vec<Entry> {
    table().into_iter().filter(|e| e.class == class).collect()
}

fn check_identity(e: &Entry, msg: &SipMessage) -> Vec<String> {
    let id = e.identity.as_ref().expect("valid entry has identity");
    let mut bad = Vec::new();
    match (id.start, msg) {
        (Start::Method(m), SipMessage::Request(r)) => {
            if r.method.as_str() != m {
                bad.push(format!("{}: method {:?} != {m:?}", e.file, r.method));
            }
        }
        (Start::Status(s), SipMessage::Response(r)) => {
            if r.status != s {
                bad.push(format!("{}: status {} != {s}", e.file, r.status));
            }
        }
        _ => bad.push(format!("{}: request/response kind differs", e.file)),
    }
    let h = msg.headers();
    if h.call_id() != Some(id.call_id) {
        bad.push(format!(
            "{}: call-id {:?} != {:?}",
            e.file,
            h.call_id(),
            id.call_id
        ));
    }
    match h.cseq() {
        Ok(c) if c.seq == id.cseq && c.method.as_str() == id.cseq_method => {}
        other => bad.push(format!(
            "{}: cseq {other:?} != {} {}",
            e.file, id.cseq, id.cseq_method
        )),
    }
    for (name, r) in [
        ("via", h.via().map(|_| ())),
        ("from", h.from().map(|_| ())),
        ("to", h.to().map(|_| ())),
    ] {
        if let Err(err) = r {
            bad.push(format!("{}: {name} accessor: {err}", e.file));
        }
    }
    if h.get("Contact").is_some()
        && let Err(err) = h.contact()
    {
        bad.push(format!("{}: contact accessor: {err}", e.file));
    }
    bad
}

#[test]
fn table_names_exactly_the_files_in_the_archive() {
    let mut on_disk = BTreeSet::new();
    for f in std::fs::read_dir(dir()).unwrap() {
        let name = f.unwrap().file_name().into_string().unwrap();
        on_disk.insert(
            name.strip_suffix(".dat")
                .expect("only .dat files")
                .to_string(),
        );
    }
    let listed: Vec<_> = table().iter().map(|e| e.file.to_string()).collect();
    let unique: BTreeSet<_> = listed.iter().cloned().collect();
    assert_eq!(listed.len(), unique.len(), "a file is listed twice");
    assert_eq!(unique, on_disk);
    assert_eq!(on_disk.len(), 50);
}

#[test]
fn every_valid_rfc4475_message_parses_with_the_expected_identity() {
    let mut bad = Vec::new();
    for e in of_class(Class::Valid) {
        match parse(&read(e.file)) {
            Ok(msg) => bad.extend(check_identity(&e, &msg)),
            Err(err) => bad.push(format!("{} ({}): {err}", e.file, e.note)),
        }
    }
    assert!(bad.is_empty(), "{bad:#?}");
}

#[test]
fn every_syntax_error_message_is_rejected() {
    let mut bad = Vec::new();
    for e in of_class(Class::Syntax) {
        if let Ok(msg) = parse(&read(e.file)) {
            bad.push(format!("{} ({}) parsed as {msg:?}", e.file, e.note));
        }
    }
    assert!(bad.is_empty(), "{bad:#?}");
}

#[test]
fn later_layer_messages_do_not_panic_and_header_faults_surface_in_the_accessor() {
    let mut bad = Vec::new();
    for e in of_class(Class::LaterLayer) {
        let parsed = parse(&read(e.file));
        let Some(h) = e.header else { continue };
        let Ok(msg) = parsed else {
            bad.push(format!(
                "{}: header-level fault must not fail parse()",
                e.file
            ));
            continue;
        };
        let hs = msg.headers();
        let refused = match h {
            Header::Via => hs.via().is_err(),
            Header::CSeq => hs.cseq().is_err(),
            Header::To => hs.to().is_err(),
            Header::Contact => hs.contact().is_err(),
        };
        if !refused {
            bad.push(format!(
                "{} ({}): {h:?} accessor accepted it",
                e.file, e.note
            ));
        }
    }
    assert!(bad.is_empty(), "{bad:#?}");
}

#[test]
fn liberal_and_unlisted_messages_do_not_panic() {
    for e in of_class(Class::Either)
        .into_iter()
        .chain(of_class(Class::Unlisted))
    {
        let _ = parse(&read(e.file));
    }
}

#[test]
fn trailing_octets_after_the_body_of_a_datagram_are_ignored() {
    // 3.1.1.8: the INVITE-looking octets after the empty body of the REGISTER are noise.
    let msg = parse(&read("dblreq")).unwrap();
    assert!(msg.body().is_empty());
    assert_eq!(msg.headers().content_length(), Ok(Some(0)));
}

#[test]
fn a_binary_body_is_framed_by_content_length() {
    // 3.1.1.11: Content-Length 553, second part contains NULs.
    let msg = parse(&read("mpart01")).unwrap();
    assert_eq!(msg.body().len(), 553);
    assert!(msg.body().contains(&0));
    assert!(msg.body().starts_with(b"--7a9cbec02ceef655\r\n"));
    assert!(msg.body().ends_with(b"--7a9cbec02ceef655--\r\n"));
}

#[test]
fn without_content_length_the_body_is_the_rest_of_the_datagram() {
    // 3.4.1: "no explicit Content-Length; the body is all octets after the null-line".
    let raw = read("inv2543");
    let msg = parse(&raw).unwrap();
    assert!(msg.body().starts_with(b"v=0\r\n"));
    assert!(raw.ends_with(msg.body()));
}

#[test]
fn every_message_that_parses_survives_serialize_and_parse() {
    let mut bad = Vec::new();
    let mut parsed_count = 0;
    for e in table() {
        if let Ok(first) = parse(&read(e.file)) {
            parsed_count += 1;
            match parse(&first.to_bytes()) {
                Ok(second) if second == first => {}
                other => bad.push(format!("{}: reparse differs: {other:?}", e.file)),
            }
        }
    }
    assert!(parsed_count >= 25, "only {parsed_count} messages parsed");
    assert!(bad.is_empty(), "{bad:#?}");
}
