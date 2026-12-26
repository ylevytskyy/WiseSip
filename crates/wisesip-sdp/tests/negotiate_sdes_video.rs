//! SDES keys on the video line (RFC 4568): its own key, and never plain video beside encrypted
//! audio or the other way round.
use wisesip_sdp::{
    AgreedKeys, AudioFormat, CryptoSuite, Direction, InlineKey, LocalAudio, LocalKey, LocalVideo,
    NegotiatedCrypto, SessionDescription, accept_call_answer, agreed_offer, answer_call,
    answer_call_limited, call_offer, parse, reoffer,
};

const AUDIO: &str = "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwd";
const PEER_AUDIO: &str = "ISIjJCUmJygpKissLS4vMDEyMzQ1Njc4OTo7PD0+";
/// 30 bytes of 1 and 30 of 2, as `base64` prints them.
const VIDEO: &str = "AQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEB";
const PEER_VIDEO: &str = "AgICAgICAgICAgICAgICAgICAgICAgICAgICAgIC";
const S80: &str = "AES_CM_128_HMAC_SHA1_80";
const S32: &str = "AES_CM_128_HMAC_SHA1_32";

fn counting(first: u8) -> InlineKey {
    InlineKey {
        master_key: std::array::from_fn(|i| first + i as u8),
        master_salt: std::array::from_fn(|i| first + 16 + i as u8),
    }
}

fn filled(byte: u8) -> InlineKey {
    InlineKey {
        master_key: [byte; 16],
        master_salt: [byte; 14],
    }
}

fn audio(crypto: Option<InlineKey>) -> LocalAudio {
    LocalAudio {
        address: "192.0.2.10".parse().unwrap(),
        port: 40000,
        session_id: 77,
        formats: vec![AudioFormat::Pcmu],
        crypto: crypto.map(|key| LocalKey {
            key,
            optional: false,
            dtls: None,
        }),
        ice: None,
    }
}

fn video(crypto: Option<InlineKey>) -> LocalVideo {
    LocalVideo {
        port: 40002,
        crypto,
        ice: None,
    }
}

fn secure() -> (LocalAudio, LocalVideo) {
    (audio(Some(counting(0))), video(Some(filled(1))))
}

/// Their description: an audio line and a video line, each with the attributes given.
fn theirs(
    audio: (&str, Option<String>),
    video: (&str, Option<String>),
    more: &[&str],
) -> SessionDescription {
    let mut text = String::from(
        "v=0\r\no=- 5 5 IN IP4 198.51.100.7\r\ns=-\r\nc=IN IP4 198.51.100.7\r\nt=0 0\r\n",
    );
    text.push_str(&format!("m=audio 10104 {} 0\r\n", audio.0));
    text.extend(audio.1.map(|line| line + "\r\n"));
    text.push_str(&format!("m=video 10106 {} 96\r\n", video.0));
    text.push_str("a=rtpmap:96 H264/90000\r\n");
    text.push_str("a=fmtp:96 profile-level-id=42C01E;packetization-mode=1\r\n");
    text.extend(video.1.map(|line| line + "\r\n"));
    for line in more {
        text.push_str(&format!("{line}\r\n"));
    }
    parse(text.as_bytes()).unwrap()
}

fn crypto(tag: u32, suite: &str, key: &str) -> Option<String> {
    Some(format!("a=crypto:{tag} {suite} inline:{key}"))
}

fn good_audio() -> (&'static str, Option<String>) {
    ("RTP/SAVP", crypto(1, S80, PEER_AUDIO))
}

fn crypto_of(description: &SessionDescription, line: usize) -> Vec<String> {
    let attributes = &description.media[line].attributes;
    attributes
        .iter()
        .filter(|a| a.name == "crypto")
        .map(|a| a.value.clone().unwrap())
        .collect()
}

#[test]
fn the_video_line_of_an_encrypted_offer_has_a_key_of_its_own() {
    let (audio, video) = secure();
    let offer = call_offer(&audio, &video);
    assert_eq!(offer.media.len(), 2);
    assert!(offer.media.iter().all(|m| m.protocol == "RTP/SAVP"));
    assert_eq!(crypto_of(&offer, 0), [format!("1 {S80} inline:{AUDIO}")]);
    assert_eq!(crypto_of(&offer, 1), [format!("1 {S80} inline:{VIDEO}")]);
}

#[test]
fn without_keys_the_offer_is_plain_as_before() {
    let offer = call_offer(&audio(None), &video(None));
    assert_eq!(offer.media.len(), 2);
    assert!(offer.media.iter().all(|m| m.protocol == "RTP/AVP"));
    assert!(crypto_of(&offer, 0).is_empty() && crypto_of(&offer, 1).is_empty());
}

/// One stream encrypted and the other not is never offered: the call is audio only.
#[test]
fn a_key_for_one_stream_only_leaves_the_video_out() {
    for (a, v) in [(Some(counting(0)), None), (None, Some(filled(1)))] {
        let offer = call_offer(&audio(a.clone()), &video(v.clone()));
        assert_eq!(offer.media.len(), 1, "{a:?} {v:?}");
    }
}

#[test]
fn the_video_answer_repeats_tag_and_suite_with_our_video_key() {
    let (audio, video) = secure();
    for (suite, name) in [
        (CryptoSuite::AesCm128HmacSha1_80, S80),
        (CryptoSuite::AesCm128HmacSha1_32, S32),
    ] {
        let offer = theirs(good_audio(), ("RTP/SAVP", crypto(7, name, PEER_VIDEO)), &[]);
        let (answer, agreed) = answer_call(&offer, &audio, Some(&video)).unwrap();
        assert_eq!(answer.media[1].protocol, "RTP/SAVP");
        assert_eq!(answer.media[1].port, 40002);
        assert_eq!(crypto_of(&answer, 0), [format!("1 {S80} inline:{AUDIO}")]);
        assert_eq!(crypto_of(&answer, 1), [format!("7 {name} inline:{VIDEO}")]);
        let expected = NegotiatedCrypto {
            suite,
            local: filled(1),
            remote: filled(2),
        };
        assert_eq!(
            agreed.video.unwrap().crypto,
            Some(AgreedKeys::Sdes(expected))
        );
        let Some(AgreedKeys::Sdes(audio)) = agreed.audio.crypto else {
            panic!("no SDES keys");
        };
        assert_eq!(audio.local, counting(0));
    }
}

#[test]
fn a_video_line_that_cannot_be_encrypted_is_declined() {
    let (audio, video) = secure();
    for line in [
        ("RTP/AVP", None),
        ("RTP/AVP", crypto(1, "AES_CM_256_HMAC_SHA1_80", PEER_VIDEO)),
        ("RTP/SAVP", None),
        ("RTP/SAVP", crypto(1, "AES_CM_256_HMAC_SHA1_80", PEER_VIDEO)),
        ("RTP/SAVP", crypto(1, S80, &format!("{PEER_VIDEO}|2^20"))),
    ] {
        let offer = theirs(good_audio(), line.clone(), &[]);
        let (answer, agreed) = answer_call(&offer, &audio, Some(&video)).unwrap();
        assert_eq!(answer.media[1].port, 0, "{line:?}");
        assert!(crypto_of(&answer, 1).is_empty(), "{line:?}");
        assert_eq!(agreed.video, None, "{line:?}");
    }
}

/// Encrypted video beside plain audio: we have no keys then, and take the audio alone.
#[test]
fn encrypted_video_beside_plain_audio_is_declined() {
    let offer = theirs(
        ("RTP/AVP", None),
        ("RTP/SAVP", crypto(1, S80, PEER_VIDEO)),
        &[],
    );
    for ours in [video(None), video(Some(filled(1)))] {
        let (answer, agreed) = answer_call(&offer, &audio(None), Some(&ours)).unwrap();
        assert_eq!(answer.media[1].port, 0);
        assert_eq!(agreed.video, None);
    }
}

#[test]
fn the_answer_to_our_offer_gives_the_video_keys_or_no_video() {
    let (audio, video) = secure();
    let offer = call_offer(&audio, &video);
    let good = theirs(good_audio(), ("RTP/SAVP", crypto(1, S80, PEER_VIDEO)), &[]);
    let agreed = accept_call_answer(&offer, &good).unwrap();
    let Some(AgreedKeys::Sdes(keys)) = agreed.video.unwrap().crypto else {
        panic!("no SDES keys");
    };
    assert_eq!((keys.local, keys.remote), (filled(1), filled(2)));

    for line in [
        ("RTP/AVP", None),
        ("RTP/AVP", crypto(1, S80, PEER_VIDEO)),
        ("RTP/SAVP", None),
        ("RTP/SAVP", crypto(2, S80, PEER_VIDEO)),
        ("RTP/SAVP", crypto(1, S32, PEER_VIDEO)),
    ] {
        let agreed = accept_call_answer(&offer, &theirs(good_audio(), line.clone(), &[])).unwrap();
        assert_eq!(agreed.video, None, "{line:?}");
        assert!(agreed.audio.crypto.is_some());
    }
    // And a plain offer takes no encrypted video.
    let plain = call_offer(&self::audio(None), &self::video(None));
    let answer = theirs(
        ("RTP/AVP", None),
        ("RTP/SAVP", crypto(1, S80, PEER_VIDEO)),
        &[],
    );
    assert_eq!(accept_call_answer(&plain, &answer).unwrap().video, None);
}

#[test]
fn a_hold_keeps_the_video_key_both_ways() {
    let (audio, video) = secure();
    let offer = call_offer(&audio, &video);
    let good = theirs(good_audio(), ("RTP/SAVP", crypto(1, S80, PEER_VIDEO)), &[]);
    let agreed = accept_call_answer(&offer, &good).unwrap();
    let hold = reoffer(&agreed_offer(&offer, &agreed), Direction::SendOnly, None);
    assert_eq!(hold.media[1].protocol, "RTP/SAVP");
    assert_eq!(crypto_of(&hold, 1), crypto_of(&offer, 1));

    let held = theirs(
        good_audio(),
        ("RTP/SAVP", crypto(1, S80, PEER_VIDEO)),
        &["a=sendonly"],
    );
    let (answer, again) = answer_call_limited(
        &held,
        &audio,
        Some(&video),
        Direction::SendRecv,
        Some(&offer),
    )
    .unwrap();
    assert_eq!(crypto_of(&answer, 1), crypto_of(&offer, 1));
    assert_eq!(again.video.unwrap().crypto, agreed.video.unwrap().crypto);
}

#[test]
fn debug_output_shows_no_video_key() {
    let (audio, video) = secure();
    let theirs = theirs(good_audio(), ("RTP/SAVP", crypto(1, S80, PEER_VIDEO)), &[]);
    let answered = answer_call(&theirs, &audio, Some(&video)).unwrap();
    let offer = call_offer(&audio, &video);
    let shown = format!("{video:?} {offer:?} {theirs:?} {answered:?}");
    for key in [AUDIO, PEER_AUDIO, VIDEO, PEER_VIDEO] {
        assert!(!shown.contains(key), "{shown}");
    }
    assert!(!shown.contains("1, 1, 1, 1") && !shown.contains("2, 2, 2, 2"));
}
