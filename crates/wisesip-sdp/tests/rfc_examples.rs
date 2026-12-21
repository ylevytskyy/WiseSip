//! The session descriptions printed in RFC 4566 section 5 and RFC 4317 sections 2.1, 2.2 and
//! 2.4, each checked field by field against the RFC text.
use wisesip_sdp::{Direction, MediaKind, SessionDescription, parse};

fn load(name: &str) -> SessionDescription {
    let path = format!("{}/tests/vectors/{name}.sdp", env!("CARGO_MANIFEST_DIR"));
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
    parse(text.replace('\n', "\r\n").as_bytes()).unwrap_or_else(|e| panic!("{path}: {e}"))
}

/// (kind, port, formats) of every media line.
fn media(s: &SessionDescription) -> Vec<(MediaKind, u16, Vec<&str>)> {
    s.media
        .iter()
        .map(|m| {
            (
                m.kind.clone(),
                m.port,
                m.formats.iter().map(String::as_str).collect(),
            )
        })
        .collect()
}

fn rtpmap(s: &SessionDescription, index: usize, pt: u8) -> Option<(String, u32)> {
    s.media[index]
        .rtpmap(pt)
        .map(|r| (r.encoding, r.clock_rate))
}

#[test]
fn rfc_4566_section_5_example() {
    let s = load("rfc4566_5");
    assert_eq!(s.origin.username, "jdoe");
    assert_eq!(s.origin.session_id, 2890844526);
    assert_eq!(s.origin.session_version, 2890842807);
    assert_eq!(s.origin.address_type, "IP4");
    assert_eq!(s.origin.address, "10.47.16.5");
    assert_eq!(s.session_name, "SDP Seminar");
    let c = s.connection.as_ref().expect("session-level connection");
    assert_eq!(
        (c.address_type.as_str(), c.address.as_str()),
        ("IP4", "224.2.17.12/127")
    );
    assert_eq!(
        c.ip(),
        None,
        "a multicast address with a TTL is not a plain address"
    );
    assert_eq!(s.timing, (2873397496, 2873404696));
    assert_eq!(
        media(&s),
        [
            (MediaKind::Audio, 49170, vec!["0"]),
            (MediaKind::Video, 51372, vec!["99"]),
        ]
    );
    assert_eq!(s.media[0].protocol, "RTP/AVP");
    // Payload type 0 is static: PCMU/8000 without an rtpmap line.
    assert_eq!(rtpmap(&s, 0, 0), Some(("PCMU".into(), 8000)));
    assert_eq!(rtpmap(&s, 1, 99), Some(("h263-1998".into(), 90000)));
    assert_eq!(rtpmap(&s, 1, 98), None);
    // `a=recvonly` is at session level and applies to both streams.
    assert_eq!(s.direction(&s.media[0]), Direction::RecvOnly);
    assert_eq!(s.direction(&s.media[1]), Direction::RecvOnly);
}

#[test]
fn rfc_4317_section_2_1_offer_and_answer() {
    let offer = load("rfc4317_2_1_offer");
    assert_eq!(offer.origin.username, "alice");
    assert_eq!(offer.origin.session_id, 2890844526);
    assert_eq!(offer.origin.session_version, 2890844526);
    assert_eq!(offer.origin.address, "host.atlanta.example.com");
    assert_eq!(offer.session_name, "");
    assert_eq!(
        offer.connection.as_ref().map(|c| c.address.as_str()),
        Some("host.atlanta.example.com")
    );
    assert_eq!(offer.timing, (0, 0));
    assert_eq!(
        media(&offer),
        [
            (MediaKind::Audio, 49170, vec!["0", "8", "97"]),
            (MediaKind::Video, 51372, vec!["31", "32"]),
        ]
    );
    assert_eq!(rtpmap(&offer, 0, 8), Some(("PCMA".into(), 8000)));
    assert_eq!(rtpmap(&offer, 0, 97), Some(("iLBC".into(), 8000)));
    assert_eq!(rtpmap(&offer, 1, 32), Some(("MPV".into(), 90000)));
    assert_eq!(offer.direction(&offer.media[0]), Direction::SendRecv);

    let answer = load("rfc4317_2_1_answer");
    assert_eq!(answer.origin.username, "bob");
    assert_eq!(answer.origin.session_id, 2808844564);
    assert_eq!(
        media(&answer),
        [
            (MediaKind::Audio, 49174, vec!["0"]),
            (MediaKind::Video, 49170, vec!["32"]),
        ]
    );
}

#[test]
fn rfc_4317_section_2_2_declined_video_and_the_second_exchange() {
    let answer = load("rfc4317_2_2_answer");
    assert_eq!(
        media(&answer),
        [
            (MediaKind::Audio, 49172, vec!["0", "8"]),
            (MediaKind::Video, 0, vec!["31"]),
        ]
    );
    let second_offer = load("rfc4317_2_2_second_offer");
    assert_eq!(second_offer.origin.session_id, 2890844526);
    assert_eq!(second_offer.origin.session_version, 2890844527);
    assert_eq!(
        media(&second_offer),
        [
            (MediaKind::Audio, 51372, vec!["0"]),
            (MediaKind::Video, 0, vec!["31"]),
        ]
    );
    let second_answer = load("rfc4317_2_2_second_answer");
    assert_eq!(second_answer.origin.session_version, 2808844565);
    assert_eq!(load("rfc4317_2_2_offer").media.len(), 2);
}

#[test]
fn rfc_4317_section_2_4_two_audio_streams_with_directions() {
    let offer = load("rfc4317_2_4_offer");
    assert_eq!(
        media(&offer),
        [
            (MediaKind::Audio, 49170, vec!["0", "97"]),
            (MediaKind::Audio, 49172, vec!["98"]),
        ]
    );
    assert_eq!(
        rtpmap(&offer, 1, 98),
        Some(("telephone-event".into(), 8000))
    );
    assert_eq!(offer.direction(&offer.media[0]), Direction::SendRecv);
    assert_eq!(offer.direction(&offer.media[1]), Direction::SendOnly);
    let answer = load("rfc4317_2_4_answer");
    assert_eq!(answer.direction(&answer.media[1]), Direction::RecvOnly);
}

#[test]
fn every_example_survives_serialize_then_parse() {
    for name in [
        "rfc4566_5",
        "rfc4317_2_1_offer",
        "rfc4317_2_1_answer",
        "rfc4317_2_2_offer",
        "rfc4317_2_2_answer",
        "rfc4317_2_2_second_offer",
        "rfc4317_2_2_second_answer",
        "rfc4317_2_4_offer",
        "rfc4317_2_4_answer",
    ] {
        let first = load(name);
        let second = parse(&first.to_bytes()).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(first, second, "{name}");
    }
}

#[test]
fn a_bare_newline_ends_a_line_as_well_as_crlf() {
    let s = parse(b"v=0\no=- 1 2 IN IP4 192.0.2.1\ns=-\nt=0 0\nm=audio 4000 RTP/AVP 8\n").unwrap();
    assert_eq!(media(&s), [(MediaKind::Audio, 4000, vec!["8"])]);
}
