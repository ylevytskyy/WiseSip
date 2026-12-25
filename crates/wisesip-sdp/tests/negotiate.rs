//! Audio offer/answer (RFC 3264) for G.711, and how the parser treats hostile input.
use std::net::{IpAddr, SocketAddr};
use wisesip_sdp::{
    AudioFormat, Direction, LocalAudio, MediaKind, NegotiateError, SdpError, accept_answer,
    answer_audio, audio_offer, parse,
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

fn sdp(lines: &[&str]) -> wisesip_sdp::SessionDescription {
    let text: String = lines.iter().map(|l| format!("{l}\r\n")).collect();
    parse(text.as_bytes()).unwrap_or_else(|e| panic!("{e}: {text}"))
}

/// What Asterisk offers a callee: opus first, G.711, DTMF events, then a video line.
const ASTERISK_OFFER: &[&str] = &[
    "v=0",
    "o=- 1563 1563 IN IP4 198.51.100.7",
    "s=Asterisk",
    "c=IN IP4 198.51.100.7",
    "t=0 0",
    "m=audio 10104 RTP/AVP 107 0 8 101",
    "a=rtpmap:107 opus/48000/2",
    "a=fmtp:107 useinbandfec=1",
    "a=rtpmap:0 PCMU/8000",
    "a=rtpmap:8 PCMA/8000",
    "a=rtpmap:101 telephone-event/8000",
    "a=fmtp:101 0-16",
    "a=ptime:20",
    "a=sendrecv",
    "m=video 10106 RTP/AVP 99",
    "a=rtpmap:99 H264/90000",
];

#[test]
fn our_offer_is_one_g711_audio_stream_with_pcmu_first() {
    let offer = audio_offer(&local());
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
         a=sendrecv\r\n"
    );
}

#[test]
fn an_asterisk_style_offer_is_answered_with_pcmu_and_the_video_line_declined() {
    let (answer, negotiated) = answer_audio(&sdp(ASTERISK_OFFER), &local()).unwrap();
    assert_eq!(negotiated.format, AudioFormat::Pcmu);
    assert_eq!(negotiated.payload_type, 0);
    assert_eq!(
        negotiated.remote,
        "198.51.100.7:10104".parse::<SocketAddr>().unwrap()
    );
    assert_eq!(negotiated.direction, Direction::SendRecv);
    assert_eq!(
        String::from_utf8(answer.to_bytes()).unwrap(),
        "v=0\r\n\
         o=wisesip 77 77 IN IP4 192.0.2.10\r\n\
         s=-\r\n\
         c=IN IP4 192.0.2.10\r\n\
         t=0 0\r\n\
         m=audio 40000 RTP/AVP 0 101\r\n\
         a=rtpmap:0 PCMU/8000\r\n\
         a=rtpmap:101 telephone-event/8000\r\n\
         a=fmtp:101 0-15\r\n\
         a=ptime:20\r\n\
         a=sendrecv\r\n\
         m=video 0 RTP/AVP 99\r\n"
    );
}

#[test]
fn the_offerers_order_decides_between_two_formats_we_both_support() {
    let offer = sdp(&[
        "v=0",
        "o=- 1 1 IN IP4 198.51.100.7",
        "s=-",
        "c=IN IP4 198.51.100.7",
        "t=0 0",
        "m=audio 5004 RTP/AVP 8 0",
    ]);
    let (answer, negotiated) = answer_audio(&offer, &local()).unwrap();
    assert_eq!(negotiated.format, AudioFormat::Pcma);
    assert_eq!(negotiated.payload_type, 8);
    assert_eq!(answer.media[0].formats, ["8"]);
}

#[test]
fn a_format_we_were_not_configured_with_is_not_picked() {
    let offer = sdp(&[
        "v=0",
        "o=- 1 1 IN IP4 198.51.100.7",
        "s=-",
        "c=IN IP4 198.51.100.7",
        "t=0 0",
        "m=audio 5004 RTP/AVP 8 0",
    ]);
    let mut only_pcmu = local();
    only_pcmu.formats = vec![AudioFormat::Pcmu];
    let (_, negotiated) = answer_audio(&offer, &only_pcmu).unwrap();
    assert_eq!(negotiated.format, AudioFormat::Pcmu);
}

#[test]
fn a_dynamic_payload_type_mapped_to_pcmu_is_answered_with_the_offerers_number() {
    let offer = sdp(&[
        "v=0",
        "o=- 1 1 IN IP4 198.51.100.7",
        "s=-",
        "t=0 0",
        "m=audio 5004 RTP/AVP 96",
        "c=IN IP4 198.51.100.9",
        "a=rtpmap:96 pcmu/8000",
    ]);
    let (answer, negotiated) = answer_audio(&offer, &local()).unwrap();
    assert_eq!(
        (negotiated.format, negotiated.payload_type),
        (AudioFormat::Pcmu, 96)
    );
    // The media-level connection line wins.
    assert_eq!(negotiated.remote, "198.51.100.9:5004".parse().unwrap());
    assert_eq!(answer.media[0].formats, ["96"]);
    assert_eq!(
        answer.media[0].rtpmap(96).map(|r| r.encoding),
        Some("PCMU".to_string())
    );
}

#[test]
fn the_answer_states_the_stream_direction_from_our_side() {
    let offer = |direction: &str| {
        sdp(&[
            "v=0",
            "o=- 1 1 IN IP4 198.51.100.7",
            "s=-",
            "c=IN IP4 198.51.100.7",
            "t=0 0",
            "m=audio 5004 RTP/AVP 0",
            direction,
        ])
    };
    for (offered, ours) in [
        ("a=sendonly", Direction::RecvOnly),
        ("a=recvonly", Direction::SendOnly),
        ("a=inactive", Direction::Inactive),
        ("a=sendrecv", Direction::SendRecv),
    ] {
        let (answer, negotiated) = answer_audio(&offer(offered), &local()).unwrap();
        assert_eq!(negotiated.direction, ours, "{offered}");
        assert_eq!(answer.direction(&answer.media[0]), ours, "{offered}");
    }
}

#[test]
fn offers_we_cannot_answer_say_why() {
    let with_media = |media: &[&str]| {
        let mut lines = vec![
            "v=0",
            "o=- 1 1 IN IP4 198.51.100.7",
            "s=-",
            "c=IN IP4 198.51.100.7",
            "t=0 0",
        ];
        lines.extend_from_slice(media);
        answer_audio(&sdp(&lines), &local()).map(|(_, n)| n)
    };
    assert_eq!(
        with_media(&["m=audio 5004 RTP/AVP 107", "a=rtpmap:107 opus/48000/2"]),
        Err(NegotiateError::NoCommonFormat)
    );
    assert_eq!(
        with_media(&["m=video 5004 RTP/AVP 99"]),
        Err(NegotiateError::NoAudioStream)
    );
    assert_eq!(with_media(&[]), Err(NegotiateError::NoAudioStream));
    // A declined stream (port 0) and a secure profile are not streams we can take.
    assert_eq!(
        with_media(&["m=audio 0 RTP/AVP 0"]),
        Err(NegotiateError::NoAudioStream)
    );
    assert_eq!(
        with_media(&["m=audio 5004 RTP/SAVP 0"]),
        Err(NegotiateError::NoAudioStream)
    );
    // PCMU at another clock rate is another format.
    assert_eq!(
        with_media(&["m=audio 5004 RTP/AVP 96", "a=rtpmap:96 PCMU/16000"]),
        Err(NegotiateError::NoCommonFormat)
    );
}

#[test]
fn an_offer_whose_address_is_a_host_name_or_missing_is_unusable() {
    let named = sdp(&[
        "v=0",
        "o=alice 1 1 IN IP4 host.atlanta.example.com",
        "s=",
        "c=IN IP4 host.atlanta.example.com",
        "t=0 0",
        "m=audio 49170 RTP/AVP 0",
    ]);
    assert_eq!(
        answer_audio(&named, &local()).map(|(_, n)| n),
        Err(NegotiateError::UnusableAddress)
    );
    let none = sdp(&[
        "v=0",
        "o=- 1 1 IN IP4 198.51.100.7",
        "s=-",
        "t=0 0",
        "m=audio 49170 RTP/AVP 0",
    ]);
    assert_eq!(
        answer_audio(&none, &local()).map(|(_, n)| n),
        Err(NegotiateError::UnusableAddress)
    );
}

fn answer_with(media: &[&str]) -> wisesip_sdp::SessionDescription {
    let mut lines = vec![
        "v=0",
        "o=- 9 9 IN IP4 198.51.100.7",
        "s=-",
        "c=IN IP4 198.51.100.7",
        "t=0 0",
    ];
    lines.extend_from_slice(media);
    sdp(&lines)
}

#[test]
fn an_answer_to_our_offer_gives_the_format_and_where_to_send() {
    let offer = audio_offer(&local());
    let negotiated = accept_answer(
        &offer,
        &answer_with(&["m=audio 10104 RTP/AVP 8", "a=sendrecv"]),
    )
    .unwrap();
    assert_eq!(negotiated.format, AudioFormat::Pcma);
    assert_eq!(negotiated.payload_type, 8);
    assert_eq!(negotiated.remote, "198.51.100.7:10104".parse().unwrap());
    assert_eq!(negotiated.direction, Direction::SendRecv);

    // Several formats accepted: the answerer's first one that we offered is used.
    let both = accept_answer(&offer, &answer_with(&["m=audio 10104 RTP/AVP 0 8 101"])).unwrap();
    assert_eq!(both.format, AudioFormat::Pcmu);
    // The answerer's `recvonly` means we only send.
    let hold = accept_answer(
        &offer,
        &answer_with(&["m=audio 10104 RTP/AVP 0", "a=recvonly"]),
    );
    assert_eq!(hold.unwrap().direction, Direction::SendOnly);
}

#[test]
fn answers_we_cannot_use_say_why() {
    let offer = audio_offer(&local());
    let accept = |media: &[&str]| accept_answer(&offer, &answer_with(media));
    assert_eq!(
        accept(&["m=audio 0 RTP/AVP 0"]),
        Err(NegotiateError::StreamRejected)
    );
    // A format the offer did not list.
    assert_eq!(
        accept(&["m=audio 10104 RTP/AVP 107", "a=rtpmap:107 opus/48000/2"]),
        Err(NegotiateError::NoCommonFormat)
    );
    assert_eq!(accept(&[]), Err(NegotiateError::NoAudioStream));
    assert_eq!(
        accept(&["m=video 10104 RTP/AVP 99"]),
        Err(NegotiateError::NoAudioStream)
    );
    let mut only_pcmu = local();
    only_pcmu.formats = vec![AudioFormat::Pcmu];
    assert_eq!(
        accept_answer(
            &audio_offer(&only_pcmu),
            &answer_with(&["m=audio 10104 RTP/AVP 8"])
        ),
        Err(NegotiateError::NoCommonFormat)
    );
}

#[test]
fn two_of_our_endpoints_agree_with_each_other() {
    let caller = local();
    let callee = LocalAudio {
        address: "192.0.2.20".parse().unwrap(),
        port: 40010,
        session_id: 5,
        formats: vec![AudioFormat::Pcmu, AudioFormat::Pcma],
        crypto: None,
        ice: None,
    };
    let offer = audio_offer(&caller);
    let (answer, at_callee) = answer_audio(&parse(&offer.to_bytes()).unwrap(), &callee).unwrap();
    let at_caller = accept_answer(&offer, &parse(&answer.to_bytes()).unwrap()).unwrap();
    assert_eq!(at_callee.remote, "192.0.2.10:40000".parse().unwrap());
    assert_eq!(at_caller.remote, "192.0.2.20:40010".parse().unwrap());
    assert_eq!(at_callee.format, at_caller.format);
    assert_eq!(answer.media[0].kind, MediaKind::Audio);
}

#[test]
fn hostile_input_is_an_error_and_never_a_panic() {
    let base = "v=0\r\no=- 1 1 IN IP4 198.51.100.7\r\ns=-\r\nt=0 0\r\n";
    let with = |extra: &str| parse(format!("{base}{extra}").as_bytes());

    assert_eq!(with("garbage\r\n"), Err(SdpError::MalformedLine(5)));
    assert_eq!(with("=x\r\n"), Err(SdpError::MalformedLine(5)));
    assert!(matches!(
        with("m=audio 70000 RTP/AVP 0\r\n"),
        Err(SdpError::Malformed { line: 5, kind: 'm' })
    ));
    assert!(matches!(
        with("m=audio 5004 RTP/AVP\r\n"),
        Err(SdpError::Malformed { kind: 'm', .. })
    ));
    assert!(matches!(
        with("c=IN IP9 1.2.3.4\r\n"),
        Err(SdpError::Malformed { kind: 'c', .. })
    ));
    assert_eq!(
        with(&"m=audio 5004 RTP/AVP 0\r\n".repeat(10_000)),
        Err(SdpError::TooLarge)
    );
    assert_eq!(
        with(&"m=a 1 x 0\r\n".repeat(33)),
        Err(SdpError::TooManyMedia)
    );
    assert_eq!(
        with(&"a=x\r\n".repeat(1025)),
        Err(SdpError::TooManyAttributes)
    );
    assert_eq!(parse(b"v=0\r\no=\xff\r\n"), Err(SdpError::NotUtf8));
    assert_eq!(parse(b""), Err(SdpError::BadVersion));
    assert_eq!(parse(b"v=1\r\n"), Err(SdpError::BadVersion));
    assert_eq!(parse(b"o=- 1 1 IN IP4 h\r\n"), Err(SdpError::BadVersion));
    assert_eq!(parse(b"v=0\r\ns=-\r\n"), Err(SdpError::Missing('o')));
    assert_eq!(
        parse(b"v=0\r\no=- 1 1 IN IP4 h\r\n"),
        Err(SdpError::Missing('s'))
    );
    assert!(matches!(
        parse(b"v=0\r\no=- x 1 IN IP4 h\r\ns=-\r\n"),
        Err(SdpError::Malformed { line: 2, kind: 'o' })
    ));
    // An rtpmap that says nothing sensible is ignored, not fatal.
    let odd = with("m=audio 5004 RTP/AVP 96\r\na=rtpmap:96\r\na=rtpmap:zz PCMU/8000\r\n").unwrap();
    assert_eq!(odd.media[0].rtpmap(96), None);
}

#[test]
fn an_answer_in_another_profile_than_we_offered_is_not_usable() {
    // Our offer is plain RTP; an answer that says SRTP cannot be played as plain RTP.
    let offer = audio_offer(&local());
    assert_eq!(
        accept_answer(&offer, &answer_with(&["m=audio 10104 RTP/SAVP 0"])),
        Err(NegotiateError::NoAudioStream)
    );
}

#[test]
fn many_formats_and_many_rtpmap_lines_are_read_once_not_once_per_format() {
    // The largest description the parser lets through: 14,000 formats and 1,000 rtpmap
    // lines. Reading every rtpmap line again for each format takes seconds; once is instant.
    let formats = "96 ".repeat(14_000);
    let mut text = format!(
        "v=0\r\no=- 1 1 IN IP4 198.51.100.7\r\ns=-\r\nc=IN IP4 198.51.100.7\r\nt=0 0\r\n\
         m=audio 10104 RTP/AVP {}\r\n",
        formats.trim_end()
    );
    text.push_str(&"a=rtpmap:97 x/1\r\n".repeat(1000));
    let hostile = parse(text.as_bytes()).expect("within the parser's limits");

    let started = std::time::Instant::now();
    assert_eq!(
        answer_audio(&hostile, &local()).map(|_| ()),
        Err(NegotiateError::NoCommonFormat)
    );
    assert_eq!(
        accept_answer(&audio_offer(&local()), &hostile),
        Err(NegotiateError::NoCommonFormat)
    );
    let elapsed = started.elapsed();
    assert!(
        elapsed < std::time::Duration::from_millis(500),
        "took {elapsed:?}"
    );
}
