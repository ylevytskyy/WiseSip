//! Re-offers and direction-limited answers (RFC 3264 sections 6.1, 8 and 8.4).
use std::net::IpAddr;
use wisesip_sdp::{
    AudioFormat, Direction, LocalAudio, LocalVideo, MediaKind, SessionDescription,
    accept_call_answer, agreed_offer, answer_audio_limited, answer_call, answer_call_limited,
    audio_offer, call_offer, parse, reoffer,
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

fn video() -> LocalVideo {
    LocalVideo {
        port: 40002,
        crypto: None,
        ice: None,
    }
}

fn sdp(lines: &[&str]) -> SessionDescription {
    let text: String = lines.iter().map(|l| format!("{l}\r\n")).collect();
    parse(text.as_bytes()).unwrap_or_else(|e| panic!("{e}: {text}"))
}

/// The text of `description` with its direction attributes removed, so that two descriptions
/// can be compared for everything but direction.
fn without_directions(description: &SessionDescription) -> String {
    let text = String::from_utf8(description.to_bytes()).unwrap();
    text.lines()
        .filter(|l| !["a=sendrecv", "a=sendonly", "a=recvonly", "a=inactive"].contains(l))
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn a_hold_offer_for_audio_and_video_is_sendonly_on_both_lines_one_version_up() {
    let first = call_offer(&local(), &video());
    let hold = reoffer(&first, Direction::SendOnly, None);
    assert_eq!(hold.media.len(), 2);
    for line in &hold.media {
        assert_eq!(line.own_direction(), Some(Direction::SendOnly));
    }
    assert_eq!(
        hold.origin.session_version,
        first.origin.session_version + 1
    );
    assert_eq!(hold.origin.session_id, first.origin.session_id);
}

#[test]
fn a_re_offer_for_audio_only_keeps_the_line_and_the_event_payload_type() {
    let first = audio_offer(&local());
    let hold = reoffer(&first, Direction::SendOnly, None);
    assert_eq!(hold.media.len(), 1);
    assert_eq!(hold.media[0].port, 40000);
    assert_eq!(hold.media[0].formats, ["0", "8", "101"]);
    assert_eq!(hold.media[0].own_direction(), Some(Direction::SendOnly));
    let mut same = first.clone();
    same.origin.session_version += 1;
    assert_eq!(without_directions(&hold), without_directions(&same));
}

#[test]
fn a_re_offer_keeps_a_declined_video_line_declined_and_in_place() {
    let offer = sdp(&[
        "v=0",
        "o=- 5 5 IN IP4 198.51.100.7",
        "s=-",
        "c=IN IP4 198.51.100.7",
        "t=0 0",
        "m=audio 5004 RTP/AVP 0",
        "a=sendrecv",
        "m=video 5006 RTP/AVP 31",
        "a=rtpmap:31 H261/90000",
    ]);
    let (answer, _) = answer_call(&offer, &local(), Some(&video())).unwrap();
    assert_eq!(answer.media[1].port, 0);
    let hold = reoffer(&answer, Direction::SendOnly, None);
    assert_eq!(hold.media.len(), 2);
    assert_eq!(hold.media[1].kind, MediaKind::Video);
    assert_eq!(hold.media[1].port, 0);
    assert_eq!(hold.media[1].formats, answer.media[1].formats);
    assert!(hold.media[1].own_direction().is_none());
    assert_eq!(hold.media[0].own_direction(), Some(Direction::SendOnly));
}

#[test]
fn a_re_offer_takes_the_version_the_caller_passes() {
    let first = call_offer(&local(), &video());
    let resume = reoffer(&first, Direction::SendRecv, Some(900));
    assert_eq!(resume.origin.session_version, 900);
    assert_eq!(resume.origin.session_id, 77);
}

#[test]
fn a_re_offer_of_a_re_offer_goes_up_by_one_each_time() {
    let first = audio_offer(&local());
    let hold = reoffer(&first, Direction::SendOnly, None);
    let resume = reoffer(&hold, Direction::SendRecv, None);
    assert_eq!(
        resume.origin.session_version,
        first.origin.session_version + 2
    );
    assert_eq!(resume.media[0].own_direction(), Some(Direction::SendRecv));
    assert!(
        resume.media[0]
            .attributes
            .iter()
            .all(|a| a.name != "sendonly")
    );
}

fn remote_offer(session_lines: &[&str], audio_direction: Option<&str>) -> SessionDescription {
    let mut lines = vec![
        "v=0",
        "o=- 5 5 IN IP4 198.51.100.7",
        "s=-",
        "c=IN IP4 198.51.100.7",
        "t=0 0",
    ];
    lines.extend_from_slice(session_lines);
    lines.extend_from_slice(&[
        "m=audio 5004 RTP/AVP 0 101",
        "a=rtpmap:0 PCMU/8000",
        "a=rtpmap:101 telephone-event/8000",
    ]);
    if let Some(d) = audio_direction {
        lines.push(d);
    }
    sdp(&lines)
}

const SR: Direction = Direction::SendRecv;
const SO: Direction = Direction::SendOnly;
const RO: Direction = Direction::RecvOnly;
const IN: Direction = Direction::Inactive;

/// RFC 3264 section 6.1, written out by hand: (offered, wanted locally, answered).
/// Offered `sendonly` must be answered `recvonly` or `inactive`, offered `recvonly` with
/// `sendonly` or `inactive`, offered `inactive` with `inactive`; offered `sendrecv` may be
/// answered with any. We answer with what we want, cut down to what the offer allows.
const TABLE: [(Direction, Direction, Direction); 16] = [
    (SR, SR, SR),
    (SR, SO, SO),
    (SR, RO, RO),
    (SR, IN, IN),
    (SO, SR, RO),
    (SO, SO, IN),
    (SO, RO, RO),
    (SO, IN, IN),
    (RO, SR, SO),
    (RO, SO, SO),
    (RO, RO, IN),
    (RO, IN, IN),
    (IN, SR, IN),
    (IN, SO, IN),
    (IN, RO, IN),
    (IN, IN, IN),
];

#[test]
fn the_answer_for_each_offered_and_local_direction_matches_rfc_3264_section_6_1() {
    for (offered, wanted, expected) in TABLE {
        let offer = remote_offer(&[], Some(&format!("a={}", offered.as_str())));
        let (answer, negotiated) = answer_audio_limited(&offer, &local(), wanted, None).unwrap();
        assert_eq!(
            answer.media[0].own_direction(),
            Some(expected),
            "offered {offered:?}, local {wanted:?}"
        );
        assert_eq!(negotiated.direction, expected, "{offered:?} {wanted:?}");
    }
}

#[test]
fn we_hold_and_they_offer_sendrecv_so_we_answer_sendonly() {
    let offer = remote_offer(&[], Some("a=sendrecv"));
    let (answer, negotiated) = answer_audio_limited(&offer, &local(), SO, None).unwrap();
    assert_eq!(answer.media[0].own_direction(), Some(SO));
    assert_eq!(negotiated.direction, SO);
}

#[test]
fn both_hold_so_the_audio_and_the_video_lines_are_answered_inactive() {
    let mut offer = remote_offer(&[], Some("a=sendonly"));
    let video_line = sdp(&[
        "v=0",
        "o=- 1 1 IN IP4 198.51.100.7",
        "s=-",
        "t=0 0",
        "m=video 5006 RTP/AVP 97",
        "a=rtpmap:97 H264/90000",
        "a=fmtp:97 profile-level-id=42e01f;packetization-mode=1",
        "a=sendonly",
    ])
    .media
    .remove(0);
    offer.media.push(video_line);
    let (answer, negotiated) =
        answer_call_limited(&offer, &local(), Some(&video()), SO, None).unwrap();
    assert_eq!(answer.media[0].own_direction(), Some(IN));
    assert_eq!(answer.media[1].own_direction(), Some(IN));
    assert_eq!(negotiated.audio.direction, IN);
    assert_eq!(negotiated.video.unwrap().direction, IN);
}

#[test]
fn a_session_level_direction_in_the_offer_is_honoured() {
    let offer = remote_offer(&["a=sendonly"], None);
    let (answer, negotiated) = answer_audio_limited(&offer, &local(), SR, None).unwrap();
    assert_eq!(answer.media[0].own_direction(), Some(RO));
    assert_eq!(negotiated.direction, RO);
    let (answer, _) = answer_audio_limited(&offer, &local(), SO, None).unwrap();
    assert_eq!(answer.media[0].own_direction(), Some(IN));
}

#[test]
fn a_media_direction_beats_the_session_direction_in_the_offer() {
    let offer = remote_offer(&["a=inactive"], Some("a=sendrecv"));
    let (answer, _) = answer_audio_limited(&offer, &local(), SR, None).unwrap();
    assert_eq!(answer.media[0].own_direction(), Some(SR));
}

#[test]
fn the_unlimited_answer_functions_still_answer_the_offer_reversed() {
    let offer = remote_offer(&[], Some("a=sendonly"));
    let (answer, _) = answer_call(&offer, &local(), Some(&video())).unwrap();
    assert_eq!(answer.media[0].own_direction(), Some(RO));
}

#[test]
fn an_answer_without_a_previous_description_has_the_version_of_the_session_id() {
    let offer = remote_offer(&[], Some("a=sendrecv"));
    let (answer, _) = answer_audio_limited(&offer, &local(), SR, None).unwrap();
    assert_eq!(answer.origin.session_version, 77);
}

#[test]
fn an_answer_that_differs_from_the_last_one_sent_has_a_higher_version() {
    let offer = remote_offer(&[], Some("a=sendrecv"));
    let (first, _) = answer_audio_limited(&offer, &local(), SR, None).unwrap();
    let (held, _) = answer_audio_limited(&offer, &local(), SO, Some(&first)).unwrap();
    assert_eq!(
        held.origin.session_version,
        first.origin.session_version + 1
    );
    assert_eq!(held.origin.session_id, first.origin.session_id);
    // And again from the held answer, back to sendrecv.
    let (resumed, _) = answer_audio_limited(&offer, &local(), SR, Some(&held)).unwrap();
    assert_eq!(
        resumed.origin.session_version,
        held.origin.session_version + 1
    );
}

#[test]
fn an_answer_that_repeats_the_last_one_sent_keeps_its_version() {
    let offer = remote_offer(&[], Some("a=sendrecv"));
    let (first, _) = answer_audio_limited(&offer, &local(), SR, None).unwrap();
    let (held, _) = answer_audio_limited(&offer, &local(), SO, Some(&first)).unwrap();
    let (again, _) = answer_audio_limited(&offer, &local(), SO, Some(&held)).unwrap();
    assert_eq!(again, held);
}

#[test]
fn an_answer_whose_port_changed_has_a_higher_version_though_its_direction_did_not() {
    let offer = remote_offer(&[], Some("a=sendrecv"));
    let (first, _) = answer_audio_limited(&offer, &local(), SR, None).unwrap();
    let moved = LocalAudio {
        port: 40010,
        ..local()
    };
    let (second, _) = answer_audio_limited(&offer, &moved, SR, Some(&first)).unwrap();
    assert_eq!(
        second.origin.session_version,
        first.origin.session_version + 1
    );
}

#[test]
fn a_remote_offer_with_a_new_port_is_reported_in_the_result() {
    let offer = remote_offer(&[], Some("a=sendrecv"));
    let (first, before) = answer_audio_limited(&offer, &local(), SR, None).unwrap();
    let mut moved = offer.clone();
    moved.media[0].port = 5010;
    moved.origin.session_version += 1;
    let (_, after) = answer_audio_limited(&moved, &local(), SR, Some(&first)).unwrap();
    assert_eq!(before.remote, "198.51.100.7:5004".parse().unwrap());
    assert_eq!(after.remote, "198.51.100.7:5010".parse().unwrap());
}

#[test]
fn a_remote_offer_with_a_new_address_is_reported_for_video_too() {
    let text = |ip: &str| {
        sdp(&[
            "v=0",
            &format!("o=- 5 5 IN IP4 {ip}"),
            "s=-",
            &format!("c=IN IP4 {ip}"),
            "t=0 0",
            "m=audio 5004 RTP/AVP 0",
            "m=video 5006 RTP/AVP 97",
            "a=rtpmap:97 H264/90000",
            "a=fmtp:97 profile-level-id=42e01f;packetization-mode=1",
        ])
    };
    let (_, old) =
        answer_call_limited(&text("198.51.100.7"), &local(), Some(&video()), SR, None).unwrap();
    let (_, new) =
        answer_call_limited(&text("203.0.113.9"), &local(), Some(&video()), SR, None).unwrap();
    assert_eq!(
        old.video.unwrap().remote,
        "198.51.100.7:5006".parse().unwrap()
    );
    assert_eq!(new.audio.remote, "203.0.113.9:5004".parse().unwrap());
    assert_eq!(
        new.video.unwrap().remote,
        "203.0.113.9:5006".parse().unwrap()
    );
}

#[test]
fn the_answer_to_our_hold_offer_reports_each_line_direction_and_a_moved_port() {
    let first = call_offer(&local(), &video());
    let hold = reoffer(&first, SO, None);
    let mut answer = sdp(&[
        "v=0",
        "o=- 5 6 IN IP4 198.51.100.7",
        "s=-",
        "c=IN IP4 198.51.100.7",
        "t=0 0",
        "m=audio 5020 RTP/AVP 0 101",
        "a=rtpmap:0 PCMU/8000",
        "a=rtpmap:101 telephone-event/8000",
        "a=recvonly",
        "m=video 5022 RTP/AVP 96",
        "a=rtpmap:96 H264/90000",
        "a=fmtp:96 profile-level-id=42e01f;packetization-mode=1",
        "a=inactive",
    ]);
    let negotiated = accept_call_answer(&hold, &answer).unwrap();
    assert_eq!(negotiated.audio.direction, SO);
    assert_eq!(
        negotiated.audio.remote,
        "198.51.100.7:5020".parse().unwrap()
    );
    assert_eq!(negotiated.audio.event_payload_type, Some(101));
    let video = negotiated.video.unwrap();
    assert_eq!(video.direction, IN);
    assert_eq!(video.remote, "198.51.100.7:5022".parse().unwrap());
    answer.media[0].port = 5030;
    let moved = accept_call_answer(&hold, &answer).unwrap();
    assert_eq!(moved.audio.remote.port(), 5030);
}

#[test]
fn an_answer_to_a_re_offer_keeps_the_declined_line_declined() {
    let offer = sdp(&[
        "v=0",
        "o=- 5 5 IN IP4 198.51.100.7",
        "s=-",
        "c=IN IP4 198.51.100.7",
        "t=0 0",
        "m=audio 5004 RTP/AVP 0",
        "m=video 5006 RTP/AVP 31",
        "a=rtpmap:31 H261/90000",
    ]);
    let (first, _) = answer_call_limited(&offer, &local(), Some(&video()), SR, None).unwrap();
    let (held, negotiated) =
        answer_call_limited(&offer, &local(), Some(&video()), SO, Some(&first)).unwrap();
    assert_eq!(held.media.len(), 2);
    assert_eq!(held.media[1].port, 0);
    assert!(negotiated.video.is_none());
    assert_eq!(
        held.origin.session_version,
        first.origin.session_version + 1
    );
}

fn answer_to_call_offer(audio: &[&str], video_line: &[&str]) -> SessionDescription {
    let mut lines = vec![
        "v=0",
        "o=- 5 6 IN IP4 198.51.100.7",
        "s=-",
        "c=IN IP4 198.51.100.7",
        "t=0 0",
    ];
    lines.extend_from_slice(audio);
    lines.extend_from_slice(video_line);
    sdp(&lines)
}

#[test]
fn a_hold_after_an_answer_that_declined_video_and_took_pcma_offers_only_pcma_events_and_a_declined_video_line()
 {
    let offer = call_offer(&local(), &video());
    let answer = answer_to_call_offer(
        &[
            "m=audio 5004 RTP/AVP 8 101",
            "a=rtpmap:8 PCMA/8000",
            "a=rtpmap:101 telephone-event/8000",
            "a=sendrecv",
        ],
        &["m=video 0 RTP/AVP 96"],
    );
    let agreed = accept_call_answer(&offer, &answer).unwrap();
    let session = agreed_offer(&offer, &agreed);
    let hold = reoffer(&session, SO, None);
    assert_eq!(hold.media.len(), 2);
    assert_eq!(hold.media[0].port, 40000);
    assert_eq!(hold.media[0].formats, ["8", "101"]);
    let mapped: Vec<_> = hold.media[0]
        .rtpmaps()
        .map(|m| (m.payload_type, m.encoding))
        .collect();
    assert_eq!(
        mapped,
        [
            (8, "PCMA".to_string()),
            (101, "telephone-event".to_string())
        ]
    );
    assert_eq!(hold.media[0].own_direction(), Some(SO));
    assert_eq!(hold.media[1].kind, MediaKind::Video);
    assert_eq!(hold.media[1].port, 0);
    assert!(hold.media[1].own_direction().is_none());
    assert_eq!(
        hold.origin.session_version,
        offer.origin.session_version + 1
    );
    assert_eq!(hold.origin.session_id, offer.origin.session_id);
}

#[test]
fn a_hold_after_an_answer_without_events_offers_no_event_type() {
    let offer = call_offer(&local(), &video());
    let answer = answer_to_call_offer(
        &["m=audio 5004 RTP/AVP 0", "a=sendrecv"],
        &["m=video 0 RTP/AVP 96"],
    );
    let agreed = accept_call_answer(&offer, &answer).unwrap();
    let hold = reoffer(&agreed_offer(&offer, &agreed), SO, None);
    assert_eq!(hold.media[0].formats, ["0"]);
    assert!(
        hold.media[0]
            .attributes
            .iter()
            .all(|a| a.value.as_deref().is_none_or(|v| !v.starts_with("101")))
    );
}

#[test]
fn a_hold_after_an_answer_that_accepted_video_keeps_the_live_video_line() {
    let offer = call_offer(&local(), &video());
    let answer = answer_to_call_offer(
        &[
            "m=audio 5004 RTP/AVP 0 101",
            "a=rtpmap:101 telephone-event/8000",
        ],
        &[
            "m=video 5006 RTP/AVP 96",
            "a=rtpmap:96 H264/90000",
            "a=fmtp:96 profile-level-id=42e01f;packetization-mode=1",
        ],
    );
    let agreed = accept_call_answer(&offer, &answer).unwrap();
    assert!(agreed.video.is_some());
    let hold = reoffer(&agreed_offer(&offer, &agreed), SO, None);
    assert_eq!(hold.media[0].formats, ["0", "101"]);
    assert_eq!(hold.media[1].port, 40002);
    assert_eq!(hold.media[1].formats, ["96"]);
    assert_eq!(hold.media[1].own_direction(), Some(SO));
}
