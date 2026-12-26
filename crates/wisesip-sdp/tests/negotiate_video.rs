//! Audio-plus-video offer/answer (RFC 3264) for G.711 and H.264 packetization mode 1.
use std::net::IpAddr;
use wisesip_sdp::{
    AudioFormat, Direction, LocalAudio, LocalVideo, MediaKind, NegotiateError, SessionDescription,
    accept_call_answer, answer_call, call_offer, parse,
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

#[test]
fn our_offer_is_g711_audio_then_h264_video_on_payload_type_96() {
    let offer = call_offer(&local(), &video());
    assert_eq!(
        String::from_utf8(offer.to_bytes()).unwrap(),
        "v=0\r\n\
         o=wisesip 77 77 IN IP4 192.0.2.10\r\n\
         s=-\r\n\
         c=IN IP4 192.0.2.10\r\n\
         t=0 0\r\n\
         m=audio 40000 RTP/AVP 0 8 101\r\n\
         a=rtpmap:0 PCMU/8000\r\n\
         a=rtpmap:8 PCMA/8000\r\n\
         a=rtpmap:101 telephone-event/8000\r\n\
         a=fmtp:101 0-15\r\n\
         a=ptime:20\r\n\
         a=sendrecv\r\n\
         m=video 40002 RTP/AVP 96\r\n\
         a=rtpmap:96 H264/90000\r\n\
         a=fmtp:96 profile-level-id=42C01E;packetization-mode=1\r\n\
         a=sendrecv\r\n"
    );
}

const REMOTE_HEAD: &[&str] = &[
    "v=0",
    "o=- 1 1 IN IP4 198.51.100.7",
    "s=-",
    "c=IN IP4 198.51.100.7",
    "t=0 0",
    "m=audio 10104 RTP/AVP 0 8",
    "a=rtpmap:0 PCMU/8000",
    "a=rtpmap:8 PCMA/8000",
    "a=sendrecv",
];

/// A remote description: audio, then `video_lines` (starting with the `m=video` line).
fn remote(video_lines: &[&str]) -> SessionDescription {
    let mut lines = REMOTE_HEAD.to_vec();
    lines.extend_from_slice(video_lines);
    sdp(&lines)
}

const GOOD_VIDEO: &[&str] = &[
    "m=video 10106 RTP/AVP 102",
    "a=rtpmap:102 H264/90000",
    "a=fmtp:102 profile-level-id=42C01E;packetization-mode=1",
    "a=sendrecv",
];

fn video_of(sdp: &SessionDescription) -> &wisesip_sdp::Media {
    sdp.media
        .iter()
        .find(|m| m.kind == MediaKind::Video)
        .expect("a video line")
}

#[test]
fn the_answer_to_our_own_offer_accepts_video_on_payload_type_96() {
    let ours = call_offer(&local(), &video());
    let (answer, call) = answer_call(&ours, &local(), Some(&video())).unwrap();
    let v = call.video.expect("video negotiated");
    assert_eq!(v.payload_type, 96);
    assert_eq!(v.packetization_mode, 1);
    assert_eq!(v.remote, "192.0.2.10:40002".parse().unwrap());
    assert_eq!(v.direction, Direction::SendRecv);
    assert_eq!(call.audio.payload_type, 0);
    assert_eq!(answer.media.len(), 2);
}

#[test]
fn an_answer_echoes_the_offerers_payload_type_not_ours() {
    let offer = remote(GOOD_VIDEO);
    let (answer, call) = answer_call(&offer, &local(), Some(&video())).unwrap();
    assert_eq!(call.video.unwrap().payload_type, 102);
    let line = video_of(&answer);
    assert_eq!(line.port, 40002);
    assert_eq!(line.formats, ["102"]);
    let text = String::from_utf8(answer.to_bytes()).unwrap();
    assert!(text.contains("a=rtpmap:102 H264/90000\r\n"), "{text}");
    assert!(
        text.contains("a=fmtp:102 profile-level-id=42C01E;packetization-mode=1\r\n"),
        "{text}"
    );
    assert!(!text.contains("96"), "{text}");
}

#[test]
fn the_video_remote_is_the_offers_video_address() {
    let offer = remote(&[
        "m=video 10106 RTP/AVP 102",
        "c=IN IP4 203.0.113.9",
        "a=rtpmap:102 H264/90000",
        "a=fmtp:102 profile-level-id=42C01E;packetization-mode=1",
    ]);
    let (_, call) = answer_call(&offer, &local(), Some(&video())).unwrap();
    assert_eq!(
        call.video.unwrap().remote,
        "203.0.113.9:10106".parse().unwrap()
    );
    assert_eq!(call.audio.remote, "198.51.100.7:10104".parse().unwrap());
}

/// How a remote H.264 line is treated: the `fmtp` value on payload type 102 (`None`: no
/// `fmtp` line), and whether we accept the stream (otherwise we decline it with port 0).
#[test]
fn the_fmtp_decides_whether_video_is_accepted_or_declined() {
    let table: &[(&str, Option<&str>, bool)] = &[
        (
            "mode 1, our profile",
            Some("profile-level-id=42C01E;packetization-mode=1"),
            true,
        ),
        (
            "mode 1, other level",
            Some("profile-level-id=42C028;packetization-mode=1"),
            true,
        ),
        (
            "mode 1, constraint flag off",
            Some("profile-level-id=42001E;packetization-mode=1"),
            true,
        ),
        (
            "mode 1, parameters reordered",
            Some("packetization-mode=1; profile-level-id=42C01E"),
            true,
        ),
        (
            "mode 1, no profile-level-id",
            Some("packetization-mode=1"),
            true,
        ),
        (
            "mode 0",
            Some("profile-level-id=42C01E;packetization-mode=0"),
            false,
        ),
        ("mode absent", Some("profile-level-id=42C01E"), false),
        (
            "mode 2",
            Some("profile-level-id=42C01E;packetization-mode=2"),
            false,
        ),
        (
            "high profile",
            Some("profile-level-id=64001F;packetization-mode=1"),
            false,
        ),
        (
            "main profile",
            Some("profile-level-id=4D001F;packetization-mode=1"),
            false,
        ),
        ("no fmtp line", None, false),
    ];
    for (name, fmtp, accepted) in table {
        let fmtp_line = fmtp.map(|f| format!("a=fmtp:102 {f}"));
        let mut lines = vec!["m=video 10106 RTP/AVP 102", "a=rtpmap:102 H264/90000"];
        if let Some(l) = &fmtp_line {
            lines.push(l);
        }
        let (answer, call) = answer_call(&remote(&lines), &local(), Some(&video())).unwrap();
        assert_eq!(call.video.is_some(), *accepted, "{name}");
        assert_eq!(
            video_of(&answer).port == 0,
            !*accepted,
            "{name}: answer port"
        );
        assert_eq!(answer.media.len(), 2, "{name}: lines kept");
        assert_eq!(call.audio.payload_type, 0, "{name}: audio unaffected");
    }
}

#[test]
fn a_video_line_that_is_not_plain_h264_is_declined() {
    let lines: &[&[&str]] = &[
        &["m=video 10106 RTP/AVP 98", "a=rtpmap:98 VP8/90000"],
        &[
            "m=video 10106 RTP/AVP 102",
            "a=rtpmap:102 H264/48000",
            "a=fmtp:102 packetization-mode=1",
        ],
        &[
            "m=video 10106 RTP/SAVP 102",
            "a=rtpmap:102 H264/90000",
            "a=fmtp:102 packetization-mode=1",
        ],
        &["m=video 10106 RTP/AVP 102"],
    ];
    for lines in lines {
        let (answer, call) = answer_call(&remote(lines), &local(), Some(&video())).unwrap();
        assert!(call.video.is_none(), "{lines:?}");
        assert_eq!(video_of(&answer).port, 0, "{lines:?}");
    }
}

#[test]
fn the_first_acceptable_h264_payload_type_in_the_offerers_order_is_chosen() {
    let offer = remote(&[
        "m=video 10106 RTP/AVP 97 98 99",
        "a=rtpmap:97 H264/90000",
        "a=fmtp:97 profile-level-id=42C01E;packetization-mode=0",
        "a=rtpmap:98 H264/90000",
        "a=fmtp:98 profile-level-id=42C01E;packetization-mode=1",
        "a=rtpmap:99 H264/90000",
        "a=fmtp:99 profile-level-id=42C01E;packetization-mode=1",
    ]);
    let (answer, call) = answer_call(&offer, &local(), Some(&video())).unwrap();
    assert_eq!(call.video.unwrap().payload_type, 98);
    assert_eq!(video_of(&answer).formats, ["98"]);
}

#[test]
fn each_remote_video_direction_gets_its_rfc_3264_answer_and_is_reported() {
    // (the remote offers, our answer states, the result says from our side)
    let table = [
        ("sendrecv", Direction::SendRecv, Direction::SendRecv),
        ("sendonly", Direction::RecvOnly, Direction::RecvOnly),
        ("recvonly", Direction::SendOnly, Direction::SendOnly),
        ("inactive", Direction::Inactive, Direction::Inactive),
    ];
    for (offered, answered, ours) in table {
        let attr = format!("a={offered}");
        let offer = remote(&[
            "m=video 10106 RTP/AVP 102",
            "a=rtpmap:102 H264/90000",
            "a=fmtp:102 profile-level-id=42C01E;packetization-mode=1",
            &attr,
        ]);
        let (answer, call) = answer_call(&offer, &local(), Some(&video())).unwrap();
        assert_eq!(
            answer.direction(video_of(&answer)),
            answered,
            "{offered}: answer"
        );
        assert_eq!(call.video.unwrap().direction, ours, "{offered}: result");
    }
}

#[test]
fn a_video_line_without_a_direction_is_sendrecv() {
    let offer = remote(&[
        "m=video 10106 RTP/AVP 102",
        "a=rtpmap:102 H264/90000",
        "a=fmtp:102 profile-level-id=42C01E;packetization-mode=1",
    ]);
    let (answer, call) = answer_call(&offer, &local(), Some(&video())).unwrap();
    assert_eq!(call.video.unwrap().direction, Direction::SendRecv);
    assert_eq!(answer.direction(video_of(&answer)), Direction::SendRecv);
}

#[test]
fn a_rejected_video_line_gives_an_audio_only_result() {
    let offer = remote(&["m=video 0 RTP/AVP 102", "a=rtpmap:102 H264/90000"]);
    let (answer, call) = answer_call(&offer, &local(), Some(&video())).unwrap();
    assert!(call.video.is_none());
    assert_eq!(call.audio.payload_type, 0);
    assert_eq!(video_of(&answer).port, 0);
}

#[test]
fn an_offer_with_audio_only_gets_an_audio_only_answer() {
    let (answer, call) = answer_call(&sdp(REMOTE_HEAD), &local(), Some(&video())).unwrap();
    assert!(call.video.is_none());
    assert_eq!(answer.media.len(), 1);
}

#[test]
fn without_local_video_the_remote_video_line_is_declined() {
    let (answer, call) = answer_call(&remote(GOOD_VIDEO), &local(), None).unwrap();
    assert!(call.video.is_none());
    assert_eq!(video_of(&answer).port, 0);
}

#[test]
fn an_unusable_video_address_declines_video_and_keeps_audio() {
    let offer = remote(&[
        "m=video 10106 RTP/AVP 102",
        "c=IN IP4 media.example.com",
        "a=rtpmap:102 H264/90000",
        "a=fmtp:102 profile-level-id=42C01E;packetization-mode=1",
    ]);
    let (answer, call) = answer_call(&offer, &local(), Some(&video())).unwrap();
    assert!(call.video.is_none());
    assert_eq!(call.audio.payload_type, 0);
    assert_eq!(video_of(&answer).port, 0);
}

#[test]
fn video_listed_before_audio_is_answered_in_the_same_order() {
    let offer = sdp(&[
        "v=0",
        "o=- 1 1 IN IP4 198.51.100.7",
        "s=-",
        "c=IN IP4 198.51.100.7",
        "t=0 0",
        "m=video 10106 RTP/AVP 102",
        "a=rtpmap:102 H264/90000",
        "a=fmtp:102 profile-level-id=42C01E;packetization-mode=1",
        "m=audio 10104 RTP/AVP 8",
    ]);
    let (answer, call) = answer_call(&offer, &local(), Some(&video())).unwrap();
    assert_eq!(answer.media[0].kind, MediaKind::Video);
    assert_eq!(answer.media[0].port, 40002);
    assert_eq!(answer.media[1].kind, MediaKind::Audio);
    assert_eq!(answer.media[1].port, 40000);
    assert_eq!(call.audio.payload_type, 8);
    assert_eq!(call.video.unwrap().payload_type, 102);
}

#[test]
fn an_offer_without_usable_audio_is_still_an_error() {
    let offer = sdp(&[
        "v=0",
        "o=- 1 1 IN IP4 198.51.100.7",
        "s=-",
        "c=IN IP4 198.51.100.7",
        "t=0 0",
        "m=video 10106 RTP/AVP 102",
        "a=rtpmap:102 H264/90000",
        "a=fmtp:102 profile-level-id=42C01E;packetization-mode=1",
    ]);
    assert_eq!(
        answer_call(&offer, &local(), Some(&video())).unwrap_err(),
        NegotiateError::NoAudioStream
    );
}

#[test]
fn we_accept_a_video_answer_to_our_offer() {
    let ours = call_offer(&local(), &video());
    let answer = remote(&[
        "m=video 10106 RTP/AVP 96",
        "a=rtpmap:96 H264/90000",
        "a=fmtp:96 profile-level-id=42C01E;packetization-mode=1",
        "a=sendrecv",
    ]);
    let call = accept_call_answer(&ours, &answer).unwrap();
    let v = call.video.unwrap();
    assert_eq!(v.payload_type, 96);
    assert_eq!(v.packetization_mode, 1);
    assert_eq!(v.remote, "198.51.100.7:10106".parse().unwrap());
    assert_eq!(v.direction, Direction::SendRecv);
    assert_eq!(call.audio.payload_type, 0);
    assert_eq!(call.audio.remote, "198.51.100.7:10104".parse().unwrap());
}

#[test]
fn an_answer_with_a_payload_type_we_did_not_offer_gives_audio_only() {
    // RFC 3264 section 6: the answer's formats are a subset of the offer's.
    let ours = call_offer(&local(), &video());
    let call = accept_call_answer(&ours, &remote(GOOD_VIDEO)).unwrap();
    assert!(call.video.is_none());
}

#[test]
fn each_answer_direction_is_reported_from_our_side() {
    let table = [
        ("sendrecv", Direction::SendRecv),
        ("sendonly", Direction::RecvOnly),
        ("recvonly", Direction::SendOnly),
        ("inactive", Direction::Inactive),
    ];
    for (answered, ours) in table {
        let attr = format!("a={answered}");
        let answer = remote(&[
            "m=video 10106 RTP/AVP 96",
            "a=rtpmap:96 H264/90000",
            "a=fmtp:96 profile-level-id=42C01E;packetization-mode=1",
            &attr,
        ]);
        let call = accept_call_answer(&call_offer(&local(), &video()), &answer).unwrap();
        assert_eq!(call.video.unwrap().direction, ours, "{answered}");
    }
}

#[test]
fn a_declined_or_unusable_video_answer_gives_an_audio_only_result() {
    let ours = call_offer(&local(), &video());
    let answers: &[&[&str]] = &[
        &["m=video 0 RTP/AVP 96"],
        &[
            "m=video 10106 RTP/AVP 96",
            "a=rtpmap:96 H264/90000",
            "a=fmtp:96 profile-level-id=42C01E;packetization-mode=0",
        ],
        &["m=video 10106 RTP/AVP 96", "a=rtpmap:96 H264/90000"],
        &["m=video 10106 RTP/AVP 98", "a=rtpmap:98 VP8/90000"],
        &[
            "m=video 10106 RTP/SAVP 96",
            "a=rtpmap:96 H264/90000",
            "a=fmtp:96 packetization-mode=1",
        ],
        &["m=audio 10108 RTP/AVP 0"],
    ];
    for lines in answers {
        let call = accept_call_answer(&ours, &remote(lines)).unwrap();
        assert!(call.video.is_none(), "{lines:?}");
        assert_eq!(call.audio.payload_type, 0, "{lines:?}");
    }
    // An answer that leaves the video line out altogether.
    let call = accept_call_answer(&ours, &sdp(REMOTE_HEAD)).unwrap();
    assert!(call.video.is_none());
}

#[test]
fn an_answer_that_rejects_audio_is_still_an_error() {
    let ours = call_offer(&local(), &video());
    let answer = sdp(&[
        "v=0",
        "o=- 1 1 IN IP4 198.51.100.7",
        "s=-",
        "c=IN IP4 198.51.100.7",
        "t=0 0",
        "m=audio 0 RTP/AVP 0",
        "m=video 10106 RTP/AVP 96",
        "a=rtpmap:96 H264/90000",
        "a=fmtp:96 profile-level-id=42C01E;packetization-mode=1",
    ]);
    assert_eq!(
        accept_call_answer(&ours, &answer).unwrap_err(),
        NegotiateError::StreamRejected
    );
}

#[test]
fn the_audio_only_function_still_declines_video_with_port_zero() {
    let (answer, _) = wisesip_sdp::answer_audio(&remote(GOOD_VIDEO), &local()).unwrap();
    assert_eq!(video_of(&answer).port, 0);
}
