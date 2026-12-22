//! SDES keys in offers and answers (RFC 4568) for audio, and what is refused under them.
use std::net::IpAddr;
use wisesip_sdp::{
    AudioFormat, CallNegotiated, CryptoSuite, Direction, InlineKey, LocalAudio, LocalVideo,
    NegotiateError, SessionDescription, accept_answer, accept_call_answer, agreed_offer,
    answer_audio, answer_call, answer_call_limited, audio_offer, call_offer, parse, reoffer,
};

/// Bytes 0 to 29; the text is what `base64` prints for them.
const KEY_TEXT: &str = "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwd";
const PEER_TEXT: &str = "ISIjJCUmJygpKissLS4vMDEyMzQ1Njc4OTo7PD0+";

fn key(first: u8) -> InlineKey {
    InlineKey {
        master_key: std::array::from_fn(|i| first + i as u8),
        master_salt: std::array::from_fn(|i| first + 16 + i as u8),
    }
}

fn local(crypto: Option<InlineKey>) -> LocalAudio {
    LocalAudio {
        address: "192.0.2.10".parse::<IpAddr>().unwrap(),
        port: 40000,
        session_id: 77,
        formats: vec![AudioFormat::Pcmu, AudioFormat::Pcma],
        crypto,
    }
}

fn sdp(media: &[&str]) -> SessionDescription {
    let mut text = String::from(
        "v=0\r\no=- 5 5 IN IP4 198.51.100.7\r\ns=-\r\nc=IN IP4 198.51.100.7\r\nt=0 0\r\n",
    );
    for line in media {
        text.push_str(line);
        text.push_str("\r\n");
    }
    parse(text.as_bytes()).unwrap()
}

fn crypto_lines(description: &SessionDescription) -> Vec<String> {
    description
        .media
        .iter()
        .flat_map(|m| &m.attributes)
        .filter(|a| a.name == "crypto")
        .map(|a| a.value.clone().unwrap())
        .collect()
}

#[test]
fn an_sdes_offer_is_savp_with_one_crypto_line() {
    let offer = audio_offer(&local(Some(key(0))));
    assert_eq!(offer.media.len(), 1);
    assert_eq!(offer.media[0].protocol, "RTP/SAVP");
    assert_eq!(
        crypto_lines(&offer),
        [format!("1 AES_CM_128_HMAC_SHA1_80 inline:{KEY_TEXT}")]
    );
    assert_eq!(KEY_TEXT.len(), 40);
}

#[test]
fn without_a_key_the_offer_is_plain_as_before() {
    let offer = audio_offer(&local(None));
    assert_eq!(offer.media[0].protocol, "RTP/AVP");
    assert!(crypto_lines(&offer).is_empty());
}

#[test]
fn the_answer_repeats_tag_and_suite_with_our_own_key() {
    let offer = sdp(&[
        "m=audio 10104 RTP/SAVP 0",
        "a=crypto:1 AEAD_AES_256_GCM inline:AAAA",
        &format!("a=crypto:7 AES_CM_128_HMAC_SHA1_32 inline:{PEER_TEXT}"),
        &format!("a=crypto:8 AES_CM_128_HMAC_SHA1_80 inline:{PEER_TEXT}"),
    ]);
    let (answer, agreed) = answer_audio(&offer, &local(Some(key(0)))).unwrap();
    assert_eq!(answer.media[0].protocol, "RTP/SAVP");
    assert_eq!(
        crypto_lines(&answer),
        [format!("7 AES_CM_128_HMAC_SHA1_32 inline:{KEY_TEXT}")]
    );
    let crypto = agreed.crypto.unwrap();
    assert_eq!(crypto.suite, CryptoSuite::AesCm128HmacSha1_32);
    assert_eq!((crypto.local, crypto.remote), (key(0), key(33)));
}

#[test]
fn a_plain_offer_is_refused_when_we_require_keys() {
    for media in [
        &["m=audio 10104 RTP/AVP 0"][..],
        // Keys under the plain profile: what an "optional" caller sends. Not taken before S4.
        &[
            "m=audio 10104 RTP/AVP 0",
            "a=crypto:1 AES_CM_128_HMAC_SHA1_80 inline:ISIjJCUmJygpKissLS4vMDEyMzQ1Njc4OTo7PD0+",
        ],
    ] {
        assert_eq!(
            answer_audio(&sdp(media), &local(Some(key(0)))).unwrap_err(),
            NegotiateError::NoAudioStream
        );
    }
}

#[test]
fn an_encrypted_offer_is_refused_without_a_key_of_ours() {
    let line = format!("a=crypto:1 AES_CM_128_HMAC_SHA1_80 inline:{PEER_TEXT}");
    assert_eq!(
        answer_audio(&sdp(&["m=audio 10104 RTP/SAVP 0", &line]), &local(None)).unwrap_err(),
        NegotiateError::NoAudioStream
    );
}

#[test]
fn a_crypto_line_we_cannot_honour_in_full_is_not_used() {
    let bad = [
        format!("1 AES_CM_128_HMAC_SHA1_80 inline:{PEER_TEXT}|2^31"),
        format!("1 AES_CM_128_HMAC_SHA1_80 inline:{PEER_TEXT}|1:4"),
        format!("1 AES_CM_128_HMAC_SHA1_80 inline:{PEER_TEXT};inline:{KEY_TEXT}"),
        format!("1 AES_CM_128_HMAC_SHA1_80 inline:{PEER_TEXT} UNENCRYPTED_SRTP"),
        format!("1 AES_CM_128_HMAC_SHA1_80 inline:{PEER_TEXT} KDR=1"),
        format!("1 F8_128_HMAC_SHA1_80 inline:{PEER_TEXT}"),
        format!("1 AES_CM_128_HMAC_SHA1_80 inline:{}", &PEER_TEXT[..39]),
        format!("1 AES_CM_128_HMAC_SHA1_80 inline:{}=", &PEER_TEXT[..39]),
        format!("1 AES_CM_128_HMAC_SHA1_80 inline:{PEER_TEXT}AAAA"),
        format!("1 AES_CM_128_HMAC_SHA1_80 {PEER_TEXT}"),
        format!("x AES_CM_128_HMAC_SHA1_80 inline:{PEER_TEXT}"),
        "1 AES_CM_128_HMAC_SHA1_80".to_string(),
        String::new(),
    ];
    for value in bad {
        let offer = sdp(&["m=audio 10104 RTP/SAVP 0", &format!("a=crypto:{value}")]);
        assert_eq!(
            answer_audio(&offer, &local(Some(key(0)))).unwrap_err(),
            NegotiateError::NoUsableKey,
            "{value}"
        );
    }
    // A parameter marked optional may be passed over (RFC 4568 section 6.3.7).
    let line = format!("a=crypto:1 AES_CM_128_HMAC_SHA1_80 inline:{PEER_TEXT} -FUTURE=1");
    let offer = sdp(&["m=audio 10104 RTP/SAVP 0", &line]);
    assert!(answer_audio(&offer, &local(Some(key(0)))).is_ok());
}

#[test]
fn the_answer_to_our_offer_gives_both_keys() {
    let offer = audio_offer(&local(Some(key(0))));
    let line = format!("a=crypto:1 AES_CM_128_HMAC_SHA1_80 inline:{PEER_TEXT}");
    let agreed = accept_answer(&offer, &sdp(&["m=audio 10104 RTP/SAVP 0", &line])).unwrap();
    let crypto = agreed.crypto.unwrap();
    assert_eq!(crypto.suite, CryptoSuite::AesCm128HmacSha1_80);
    assert_eq!((crypto.local, crypto.remote), (key(0), key(33)));
}

#[test]
fn an_answer_that_leaves_the_encryption_out_is_refused() {
    let offer = audio_offer(&local(Some(key(0))));
    let line = |tag: u32, suite: &str| format!("a=crypto:{tag} {suite} inline:{PEER_TEXT}");
    let good = line(1, "AES_CM_128_HMAC_SHA1_80");
    let cases: [(&[&str], NegotiateError); 5] = [
        (&["m=audio 10104 RTP/AVP 0"], NegotiateError::NoAudioStream),
        (
            &["m=audio 10104 RTP/AVP 0", &good],
            NegotiateError::NoAudioStream,
        ),
        (&["m=audio 10104 RTP/SAVP 0"], NegotiateError::NoUsableKey),
        // Not the line we offered: another tag, another suite.
        (
            &[
                "m=audio 10104 RTP/SAVP 0",
                &line(2, "AES_CM_128_HMAC_SHA1_80"),
            ],
            NegotiateError::NoUsableKey,
        ),
        (
            &[
                "m=audio 10104 RTP/SAVP 0",
                &line(1, "AES_CM_128_HMAC_SHA1_32"),
            ],
            NegotiateError::NoUsableKey,
        ),
    ];
    for (answer, error) in cases {
        assert_eq!(
            accept_answer(&offer, &sdp(answer)).unwrap_err(),
            error,
            "{answer:?}"
        );
    }
    // And a plain offer takes no encrypted answer.
    let plain = audio_offer(&local(None));
    assert_eq!(
        accept_answer(&plain, &sdp(&["m=audio 10104 RTP/SAVP 0", &good])).unwrap_err(),
        NegotiateError::NoAudioStream
    );
}

/// Video without a key is never offered or taken beside encrypted audio.
#[test]
fn no_plain_video_beside_encrypted_audio() {
    let video = LocalVideo {
        port: 40002,
        crypto: None,
    };
    let offer = call_offer(&local(Some(key(0))), &video);
    assert_eq!(offer.media.len(), 1);

    let line = format!("a=crypto:1 AES_CM_128_HMAC_SHA1_80 inline:{PEER_TEXT}");
    let theirs = sdp(&[
        "m=audio 10104 RTP/SAVP 0",
        &line,
        "m=video 10106 RTP/AVP 99",
        "a=rtpmap:99 H264/90000",
        "a=fmtp:99 profile-level-id=42C01E;packetization-mode=1",
    ]);
    let (answer, agreed) = answer_call(&theirs, &local(Some(key(0))), Some(&video)).unwrap();
    assert_eq!(answer.media[1].port, 0);
    assert!(agreed.video.is_none());
    assert!(agreed.audio.crypto.is_some());
}

#[test]
fn a_hold_keeps_the_key_and_a_plain_reoffer_is_refused() {
    let ours = local(Some(key(0)));
    let offer = audio_offer(&ours);
    let line = format!("a=crypto:1 AES_CM_128_HMAC_SHA1_80 inline:{PEER_TEXT}");
    let agreed: CallNegotiated =
        accept_call_answer(&offer, &sdp(&["m=audio 10104 RTP/SAVP 0", &line])).unwrap();
    let session = agreed_offer(&offer, &agreed);
    assert_eq!(session.media[0].port, 40000);
    let hold = reoffer(&session, Direction::SendOnly, None);
    assert_eq!(hold.media[0].protocol, "RTP/SAVP");
    assert_eq!(crypto_lines(&hold), crypto_lines(&offer));

    let plain = sdp(&["m=audio 10104 RTP/AVP 0"]);
    assert_eq!(
        answer_call_limited(&plain, &ours, None, Direction::SendRecv, Some(&session)).unwrap_err(),
        NegotiateError::NoAudioStream
    );
}

#[test]
fn debug_output_shows_no_key() {
    let ours = local(Some(key(0)));
    let offer = audio_offer(&ours);
    let line = format!("a=crypto:1 AES_CM_128_HMAC_SHA1_80 inline:{PEER_TEXT}");
    let answer = sdp(&["m=audio 10104 RTP/SAVP 0", &line]);
    let agreed = accept_answer(&offer, &answer).unwrap();
    let shown = format!("{ours:?} {offer:?} {answer:?} {agreed:?}");
    assert!(!shown.contains(KEY_TEXT) && !shown.contains(PEER_TEXT));
    assert!(!shown.contains("0, 1, 2, 3"), "{shown}");
}
