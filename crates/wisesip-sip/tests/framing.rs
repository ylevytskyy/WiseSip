//! Cutting a TCP byte stream into SIP messages (RFC 3261 section 18.3: Content-Length marks
//! where each message ends).
use wisesip_sip::framing::{FrameError, StreamFramer};
use wisesip_sip::{SipMessage, parse};

const REGISTER: &str = "REGISTER sip:example.com SIP/2.0\r\n\
    Via: SIP/2.0/TCP 192.0.2.1:5060;branch=z9hG4bKa\r\n\
    CSeq: 1 REGISTER\r\n\
    Content-Length: 0\r\n\
    \r\n";
const INVITE: &str = "INVITE sip:bob@example.com SIP/2.0\r\n\
    Via: SIP/2.0/TCP 192.0.2.1:5060;branch=z9hG4bKb\r\n\
    CSeq: 2 INVITE\r\n\
    Content-Type: application/sdp\r\n\
    Content-Length: 12\r\n\
    \r\n\
    v=0\r\ns=-\r\n\r\n";

fn framer() -> StreamFramer {
    StreamFramer::new(1024 * 1024)
}

fn drain(framer: &mut StreamFramer) -> Vec<Result<Vec<u8>, FrameError>> {
    std::iter::from_fn(|| framer.next_message()).collect()
}

fn messages(framer: &mut StreamFramer) -> Vec<String> {
    drain(framer)
        .into_iter()
        .map(|m| String::from_utf8(m.expect("a whole message")).unwrap())
        .collect()
}

#[test]
fn two_messages_in_one_read_come_out_as_two_messages() {
    let mut f = framer();
    f.push(format!("{REGISTER}{INVITE}").as_bytes());
    assert_eq!(messages(&mut f), [REGISTER, INVITE]);
    assert_eq!(f.next_message(), None);
    // The body may itself end in a blank line; it belongs to the message.
    assert!(matches!(parse(INVITE.as_bytes()), Ok(SipMessage::Request(r)) if r.body.len() == 12));
}

#[test]
fn a_stream_cut_at_any_byte_gives_the_same_messages() {
    let stream = format!("{INVITE}{REGISTER}{INVITE}");
    let bytes = stream.as_bytes();
    for cut in 0..=bytes.len() {
        let mut f = framer();
        let mut got = Vec::new();
        f.push(&bytes[..cut]);
        got.extend(messages(&mut f));
        f.push(&bytes[cut..]);
        got.extend(messages(&mut f));
        assert_eq!(got, [INVITE, REGISTER, INVITE], "cut at {cut}");
    }
    // And byte by byte.
    let mut f = framer();
    let mut got = Vec::new();
    for byte in bytes {
        f.push(std::slice::from_ref(byte));
        got.extend(messages(&mut f));
    }
    assert_eq!(got, [INVITE, REGISTER, INVITE]);
}

#[test]
fn an_incomplete_message_waits_for_the_rest() {
    let mut f = framer();
    f.push(&INVITE.as_bytes()[..INVITE.len() - 1]);
    assert_eq!(f.next_message(), None);
    f.push(&INVITE.as_bytes()[INVITE.len() - 1..]);
    assert_eq!(messages(&mut f), [INVITE]);
}

#[test]
fn content_length_is_found_in_any_case_in_its_compact_form_and_with_spaces() {
    for header in ["content-length:3", "CONTENT-LENGTH :  3 ", "l: 3", "L:3"] {
        let message = format!("OPTIONS sip:a@b SIP/2.0\r\n{header}\r\n\r\nabc");
        let mut f = framer();
        f.push(format!("{message}{REGISTER}").as_bytes());
        assert_eq!(messages(&mut f), [message.as_str(), REGISTER], "{header}");
    }
    // The same words inside another header's folded value are not the header.
    let folded =
        "OPTIONS sip:a@b SIP/2.0\r\nSubject: x\r\n Content-Length: 99\r\nContent-Length: 0\r\n\r\n";
    let mut f = framer();
    f.push(folded.as_bytes());
    assert_eq!(messages(&mut f), [folded]);
}

#[test]
fn keep_alive_line_ends_between_messages_are_skipped() {
    let mut f = framer();
    f.push(format!("\r\n\r\n{REGISTER}\r\n{INVITE}\r\n\r\n").as_bytes());
    assert_eq!(messages(&mut f), [REGISTER, INVITE]);
    // A lone keep-alive is consumed too: nothing is pending afterwards.
    f.push(REGISTER.as_bytes());
    assert_eq!(messages(&mut f), [REGISTER]);
}

#[test]
fn a_message_without_content_length_is_an_error() {
    let mut f = framer();
    f.push(b"OPTIONS sip:a@b SIP/2.0\r\nCSeq: 1 OPTIONS\r\n\r\n");
    assert_eq!(drain(&mut f), [Err(FrameError::MissingContentLength)]);
}

#[test]
fn a_content_length_that_is_not_one_number_is_an_error() {
    for header in [
        "Content-Length: abc",
        "Content-Length: -1",
        "Content-Length: 1\r\nl: 2",
    ] {
        let mut f = framer();
        f.push(format!("OPTIONS sip:a@b SIP/2.0\r\n{header}\r\n\r\nab").as_bytes());
        assert_eq!(
            drain(&mut f),
            [Err(FrameError::BadContentLength)],
            "{header}"
        );
    }
    // The same value twice is one number.
    let twice = "OPTIONS sip:a@b SIP/2.0\r\nContent-Length: 2\r\nl: 2\r\n\r\nab";
    let mut f = framer();
    f.push(twice.as_bytes());
    assert_eq!(messages(&mut f), [twice]);
}

#[test]
fn oversized_headers_and_bodies_are_errors_before_they_are_buffered_whole() {
    // 64 KB of header with no end in sight.
    let mut f = framer();
    f.push(b"OPTIONS sip:a@b SIP/2.0\r\n");
    f.push("X: y\r\n".repeat(11_000).as_bytes());
    assert_eq!(drain(&mut f), [Err(FrameError::HeaderTooLarge)]);

    // A body announced as larger than the limit: refused on the header alone.
    let mut f = StreamFramer::new(1000);
    f.push(b"OPTIONS sip:a@b SIP/2.0\r\nContent-Length: 1001\r\n\r\n");
    assert_eq!(drain(&mut f), [Err(FrameError::BodyTooLarge)]);
    let mut f = StreamFramer::new(1000);
    f.push(b"OPTIONS sip:a@b SIP/2.0\r\nContent-Length: 99999999999999999999\r\n\r\n");
    assert_eq!(drain(&mut f), [Err(FrameError::BadContentLength)]);
}

#[test]
fn after_an_error_the_stream_is_dead() {
    let mut f = framer();
    f.push(b"OPTIONS sip:a@b SIP/2.0\r\n\r\n");
    assert_eq!(
        f.next_message(),
        Some(Err(FrameError::MissingContentLength))
    );
    // There is no way to find the next message boundary: everything after is dropped.
    f.push(REGISTER.as_bytes());
    assert_eq!(f.next_message(), None);
}

#[test]
fn a_signed_content_length_is_an_error_as_it_is_for_the_parser() {
    let text =
        "REGISTER sip:example.com SIP/2.0\r\nCSeq: 1 REGISTER\r\nContent-Length: +5\r\n\r\nhello";
    let mut f = framer();
    f.push(text.as_bytes());
    assert_eq!(drain(&mut f), [Err(FrameError::BadContentLength)]);
    // The framer and the parser agree: neither takes "+5" for a length.
    assert!(parse(text.as_bytes()).is_err());
}

#[test]
fn a_body_length_that_overflows_the_message_length_is_an_error() {
    let mut f = StreamFramer::new(usize::MAX);
    f.push(
        format!(
            "REGISTER sip:example.com SIP/2.0\r\nCSeq: 1 REGISTER\r\nContent-Length: {}\r\n\r\n",
            usize::MAX
        )
        .as_bytes(),
    );
    assert_eq!(drain(&mut f), [Err(FrameError::BodyTooLarge)]);
}

#[test]
fn a_message_that_arrives_one_byte_at_a_time_is_not_scanned_again_for_every_byte() {
    // 32 kB of headers and 16 kB of body, one byte per read. Scanning the whole buffer on
    // every read is quadratic (minutes here); scanning each byte once takes milliseconds.
    let filler = format!("X-Filler: {}\r\n", "a".repeat(1000)).repeat(32);
    let body = "b".repeat(16 * 1024);
    let text = format!(
        "REGISTER sip:example.com SIP/2.0\r\nCSeq: 1 REGISTER\r\n{filler}Content-Length: {}\r\n\r\n{body}",
        body.len()
    );
    let mut f = framer();
    let mut out = Vec::new();
    let started = std::time::Instant::now();
    for byte in text.as_bytes() {
        f.push(std::slice::from_ref(byte));
        out.extend(std::iter::from_fn(|| f.next_message()));
    }
    let elapsed = started.elapsed();
    assert_eq!(out, [Ok(text.clone().into_bytes())]);
    assert!(
        elapsed < std::time::Duration::from_secs(2),
        "took {elapsed:?}"
    );
}
