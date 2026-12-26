//! `telephone-event` (RFC 4733) in the offer and the answer, beside G.711 audio.
use std::net::IpAddr;
use wisesip_sdp::{
    AudioFormat, LocalAudio, LocalVideo, SessionDescription, accept_answer, accept_call_answer,
    answer_audio, answer_call, audio_offer, call_offer, parse,
};

fn local() -> LocalAudio {
    LocalAudio {
        address: "192.0.2.10".parse::<IpAddr>().unwrap(),
        port: 40000,
        session_id: 77,
        formats: vec![AudioFormat::Pcmu, AudioFormat::Pcma],
        crypto: None,
        ice: None,
    }
}

fn sdp(lines: &[&str]) -> SessionDescription {
    let text: String = lines.iter().map(|l| format!("{l}\r\n")).collect();
    parse(text.as_bytes()).unwrap_or_else(|e| panic!("{e}: {text}"))
}

fn text(s: &SessionDescription) -> String {
    String::from_utf8(s.to_bytes()).unwrap()
}

/// A description whose audio line is `m=audio 5004 RTP/AVP <formats>` followed by `attributes`.
fn offer_with(formats: &str, attributes: &[&str]) -> SessionDescription {
    let mut lines = vec![
        "v=0",
        "o=- 1 1 IN IP4 198.51.100.7",
        "s=-",
        "c=IN IP4 198.51.100.7",
        "t=0 0",
    ];
    let media = format!("m=audio 5004 RTP/AVP {formats}");
    lines.push(&media);
    lines.extend_from_slice(attributes);
    sdp(&lines)
}

const AUDIO_WITH_EVENTS: &str = "m=audio 40000 RTP/AVP 0 8 101\r\n\
     a=rtpmap:0 PCMU/8000\r\n\
     a=rtpmap:8 PCMA/8000\r\n\
     a=rtpmap:101 telephone-event/8000\r\n\
     a=fmtp:101 0-15\r\n\
     a=ptime:20\r\n\
     a=sendrecv\r\n";

#[test]
fn audio_offer_lists_payload_type_101_after_the_audio_formats() {
    assert_eq!(
        text(&audio_offer(&local())),
        format!(
            "v=0\r\no=wisesip 77 77 IN IP4 192.0.2.10\r\ns=-\r\nc=IN IP4 192.0.2.10\r\nt=0 0\r\n{AUDIO_WITH_EVENTS}"
        )
    );
}

#[test]
fn call_offer_lists_payload_type_101_after_the_audio_formats() {
    let offer = text(&call_offer(
        &local(),
        &LocalVideo {
            port: 40002,
            crypto: None,
            ice: None,
        },
    ));
    assert!(offer.contains(AUDIO_WITH_EVENTS), "{offer}");
    assert!(offer.contains("m=video 40002 RTP/AVP 96\r\n"), "{offer}");
}

#[test]
fn an_answer_echoes_the_event_payload_type_the_offerer_used() {
    let offer = offer_with(
        "0 97",
        &[
            "a=rtpmap:0 PCMU/8000",
            "a=rtpmap:97 telephone-event/8000",
            "a=fmtp:97 0-15",
        ],
    );
    let (answer, negotiated) = answer_audio(&offer, &local()).unwrap();
    assert_eq!(negotiated.event_payload_type, Some(97));
    let answer = text(&answer);
    assert!(
        answer.contains("m=audio 40000 RTP/AVP 0 97\r\n"),
        "{answer}"
    );
    assert!(
        answer.contains("a=rtpmap:97 telephone-event/8000\r\na=fmtp:97 0-15\r\n"),
        "{answer}"
    );
    assert!(!answer.contains("101"), "{answer}");
}

#[test]
fn an_offer_without_events_gets_an_answer_without_them() {
    let offer = offer_with("0 8", &["a=rtpmap:0 PCMU/8000", "a=rtpmap:8 PCMA/8000"]);
    let (answer, negotiated) = answer_audio(&offer, &local()).unwrap();
    assert_eq!(negotiated.event_payload_type, None);
    let answer = text(&answer);
    assert!(!answer.contains("telephone-event"), "{answer}");
    assert!(answer.contains("m=audio 40000 RTP/AVP 0\r\n"), "{answer}");
}

#[test]
fn an_event_format_at_another_clock_rate_is_not_accepted() {
    let offer = offer_with(
        "0 101",
        &["a=rtpmap:0 PCMU/8000", "a=rtpmap:101 telephone-event/16000"],
    );
    let (answer, negotiated) = answer_audio(&offer, &local()).unwrap();
    assert_eq!(negotiated.event_payload_type, None);
    assert!(!text(&answer).contains("telephone-event"));
}

#[test]
fn the_chosen_audio_codec_is_never_the_event_format() {
    let offer = offer_with(
        "101 8 0",
        &[
            "a=rtpmap:101 telephone-event/8000",
            "a=rtpmap:8 PCMA/8000",
            "a=rtpmap:0 PCMU/8000",
        ],
    );
    let (_, negotiated) = answer_audio(&offer, &local()).unwrap();
    assert_eq!(negotiated.format, AudioFormat::Pcma);
    assert_eq!(negotiated.payload_type, 8);
    assert_eq!(negotiated.event_payload_type, Some(101));
}

#[test]
fn an_asterisk_style_offer_with_events_to_16_is_accepted() {
    let offer = offer_with(
        "107 0 101",
        &[
            "a=rtpmap:107 opus/48000/2",
            "a=rtpmap:0 PCMU/8000",
            "a=rtpmap:101 telephone-event/8000",
            "a=fmtp:101 0-16",
        ],
    );
    let (_, negotiated) = answer_audio(&offer, &local()).unwrap();
    assert_eq!(negotiated.payload_type, 0);
    assert_eq!(negotiated.event_payload_type, Some(101));
}

#[test]
fn the_answer_call_result_carries_the_event_payload_type() {
    let offer = offer_with(
        "0 96",
        &["a=rtpmap:0 PCMU/8000", "a=rtpmap:96 telephone-event/8000"],
    );
    let (_, negotiated) = answer_call(&offer, &local(), None).unwrap();
    assert_eq!(negotiated.audio.event_payload_type, Some(96));
}

#[test]
fn an_answer_that_keeps_the_event_format_gives_its_payload_type() {
    let offer = audio_offer(&local());
    let answer = offer_with(
        "0 101",
        &[
            "a=rtpmap:0 PCMU/8000",
            "a=rtpmap:101 telephone-event/8000",
            "a=fmtp:101 0-15",
        ],
    );
    assert_eq!(
        accept_answer(&offer, &answer).unwrap().event_payload_type,
        Some(101)
    );
    let call = call_offer(
        &local(),
        &LocalVideo {
            port: 40002,
            crypto: None,
            ice: None,
        },
    );
    let answer = offer_with(
        "0 101",
        &["a=rtpmap:0 PCMU/8000", "a=rtpmap:101 telephone-event/8000"],
    );
    assert_eq!(
        accept_call_answer(&call, &answer)
            .unwrap()
            .audio
            .event_payload_type,
        Some(101)
    );
}

#[test]
fn an_answer_without_the_event_format_says_no_events() {
    let answer = offer_with("0", &["a=rtpmap:0 PCMU/8000"]);
    assert_eq!(
        accept_answer(&audio_offer(&local()), &answer)
            .unwrap()
            .event_payload_type,
        None
    );
}

#[test]
fn an_answer_with_events_on_a_type_we_did_not_offer_says_no_events() {
    let answer = offer_with(
        "0 102",
        &["a=rtpmap:0 PCMU/8000", "a=rtpmap:102 telephone-event/8000"],
    );
    assert_eq!(
        accept_answer(&audio_offer(&local()), &answer)
            .unwrap()
            .event_payload_type,
        None
    );
}

#[test]
fn an_answer_with_events_at_another_clock_rate_says_no_events() {
    let answer = offer_with(
        "0 101",
        &["a=rtpmap:0 PCMU/8000", "a=rtpmap:101 telephone-event/16000"],
    );
    assert_eq!(
        accept_answer(&audio_offer(&local()), &answer)
            .unwrap()
            .event_payload_type,
        None
    );
}
