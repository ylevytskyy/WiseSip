//! Encryption that is wanted but not insisted on: keys on an `RTP/AVP` line, and the fallback.
use std::net::IpAddr;
use wisesip_sdp::{
    AudioFormat, CallNegotiated, Direction, InlineKey, LocalAudio, LocalKey, LocalVideo,
    NegotiateError, SessionDescription, accept_call_answer, agreed_offer, answer_call, call_offer,
    parse, reoffer,
};

const S80: &str = "AES_CM_128_HMAC_SHA1_80";
/// Bytes 33 to 62, and 30 bytes of 9, as `base64` prints them.
const PEER: &str = "ISIjJCUmJygpKissLS4vMDEyMzQ1Njc4OTo7PD0+";
const PEER_VIDEO: &str = "CQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJ";

fn key(n: u8) -> InlineKey {
    InlineKey {
        master_key: [n; 16],
        master_salt: [n; 14],
    }
}

/// Our side; `optional` is `None` for a client that does not encrypt.
fn ours(optional: Option<bool>) -> (LocalAudio, LocalVideo) {
    let audio = LocalAudio {
        address: "192.0.2.10".parse::<IpAddr>().unwrap(),
        port: 40000,
        session_id: 77,
        formats: vec![AudioFormat::Pcmu, AudioFormat::Pcma],
        crypto: optional.map(|optional| LocalKey {
            key: key(1),
            optional,
            dtls: None,
        }),
        ice: None,
    };
    let video = LocalVideo {
        port: 40002,
        crypto: optional.map(|_| key(2)),
        ice: None,
    };
    (audio, video)
}

/// Their description: the profile and `a=crypto` value of the audio, and of the video.
fn theirs(audio: (&str, &str), video: (&str, &str)) -> SessionDescription {
    let mut text = String::from(
        "v=0\r\no=- 5 5 IN IP4 198.51.100.7\r\ns=-\r\nc=IN IP4 198.51.100.7\r\nt=0 0\r\n",
    );
    let crypto = |value: &str| match value {
        "" => String::new(),
        value => format!("a=crypto:{value}\r\n"),
    };
    text += &format!("m=audio 5000 {} 0\r\n{}", audio.0, crypto(audio.1));
    text += &format!(
        "m=video 5002 {} 96\r\na=rtpmap:96 H264/90000\r\n\
         a=fmtp:96 profile-level-id=42C01E;packetization-mode=1\r\n{}",
        video.0,
        crypto(video.1)
    );
    parse(text.as_bytes()).unwrap()
}

fn good(key: &str) -> String {
    format!("1 {S80} inline:{key}")
}

/// How many `a=crypto` lines each media line has.
fn keys_in(description: &SessionDescription) -> Vec<usize> {
    let count = |m: &wisesip_sdp::Media| m.attributes.iter().filter(|a| a.name == "crypto").count();
    description.media.iter().map(count).collect()
}

/// Whether the audio is encrypted, and the video if there is any.
fn encrypted(agreed: &CallNegotiated) -> (bool, Option<bool>) {
    (
        agreed.audio.crypto.is_some(),
        agreed.video.as_ref().map(|v| v.crypto.is_some()),
    )
}

#[test]
fn an_optional_offer_is_avp_with_a_key_on_each_line() {
    let (audio, video) = ours(Some(true));
    let offer = call_offer(&audio, &video);
    assert!(offer.media.iter().all(|m| m.protocol == "RTP/AVP"));
    assert_eq!(keys_in(&offer), [1, 1]);
}

#[test]
fn an_optional_offer_takes_keys_or_plain_rtp_and_never_a_mix() {
    let (audio, video) = ours(Some(true));
    let offer = call_offer(&audio, &video);
    let (a, v) = (good(PEER), good(PEER_VIDEO));
    let bad = format!("2 {S80} inline:{PEER}");
    let avp = "RTP/AVP";
    for (answer, expected) in [
        (theirs((avp, &a), (avp, &v)), Ok((true, Some(true)))),
        (theirs((avp, ""), (avp, "")), Ok((false, Some(false)))),
        // Only one of the two is encrypted: there is no video.
        (theirs((avp, &a), (avp, "")), Ok((true, None))),
        (theirs((avp, ""), (avp, &v)), Ok((false, None))),
        // Keys that answer nothing we offered: the far end does not expect plain RTP.
        (
            theirs((avp, &bad), (avp, "")),
            Err(NegotiateError::NoUsableKey),
        ),
        (theirs((avp, &a), (avp, &bad)), Ok((true, None))),
        // The answer keeps the profile of the offer.
        (
            theirs(("RTP/SAVP", &a), (avp, "")),
            Err(NegotiateError::NoAudioStream),
        ),
    ] {
        let agreed = accept_call_answer(&offer, &answer);
        assert_eq!(
            agreed.as_ref().map(encrypted),
            expected.as_ref().copied(),
            "{answer:?}"
        );
        // What the call goes on with says what was agreed.
        if let Ok(agreed) = agreed {
            let session = agreed_offer(&offer, &agreed);
            let (audio, video) = encrypted(&agreed);
            assert_eq!(
                keys_in(&session),
                [usize::from(audio), usize::from(video == Some(true))]
            );
        }
    }
}

#[test]
fn an_answer_takes_usable_keys_on_either_profile_and_falls_back_only_when_optional() {
    let (a, v) = (good(PEER), good(PEER_VIDEO));
    let other = format!("1 AES_256_CM_HMAC_SHA1_80 inline:{PEER}");
    let (avp, savp) = ("RTP/AVP", "RTP/SAVP");
    let (on, off) = (Some((true, Some(true))), Some((false, Some(false))));
    // The offer, then what Off, Optional and Required make of it.
    for (offer, expected) in [
        (theirs((avp, ""), (avp, "")), [off, off, None]),
        (theirs((avp, &a), (avp, &v)), [off, on, on]),
        (theirs((savp, &a), (savp, &v)), [None, on, on]),
        // Keys of a kind we do not take, where plain RTP will do and where it will not.
        (theirs((avp, &other), (avp, &other)), [off, off, None]),
        (theirs((savp, &other), (savp, &other)), [None, None, None]),
        // The video follows the audio, or is declined.
        (
            theirs((avp, &a), (avp, "")),
            [off, Some((true, None)), Some((true, None))],
        ),
        (theirs((avp, ""), (avp, &v)), [off, off, None]),
        (
            theirs((avp, ""), (savp, &v)),
            [Some((false, None)), Some((false, None)), None],
        ),
    ] {
        for (policy, expected) in [None, Some(true), Some(false)].into_iter().zip(expected) {
            let (audio, video) = ours(policy);
            let answered = answer_call(&offer, &audio, Some(&video)).ok();
            let got = answered.as_ref().map(|(_, agreed)| encrypted(agreed));
            assert_eq!(got, expected, "{policy:?} {offer:?}");
            let Some((answer, agreed)) = answered else {
                continue;
            };
            // Each accepted line keeps the offered profile, and has our key exactly when agreed.
            let (audio, video) = encrypted(&agreed);
            assert_eq!(
                keys_in(&answer),
                [usize::from(audio), usize::from(video == Some(true))]
            );
            for (ours, theirs) in answer.media.iter().zip(&offer.media) {
                assert_eq!(ours.protocol, theirs.protocol);
            }
        }
    }
}

/// An offer with an encrypted and a plain line for the same audio: the encrypted one is taken,
/// wherever it stands.
#[test]
fn the_encrypted_audio_line_is_preferred() {
    let text = format!(
        "v=0\r\no=- 5 5 IN IP4 198.51.100.7\r\ns=-\r\nc=IN IP4 198.51.100.7\r\nt=0 0\r\n\
         m=audio 5000 RTP/AVP 0\r\nm=audio 5004 RTP/SAVP 0\r\na=crypto:{}\r\n",
        good(PEER)
    );
    let offer = parse(text.as_bytes()).unwrap();
    for (policy, port) in [(None, 5000), (Some(true), 5004), (Some(false), 5004)] {
        let (audio, _) = ours(policy);
        let (answer, agreed) = answer_call(&offer, &audio, None).unwrap();
        assert_eq!(agreed.audio.remote.port(), port, "{policy:?}");
        assert_eq!(agreed.audio.crypto.is_some(), port == 5004);
        let declined = answer.media.iter().filter(|m| m.port == 0).count();
        assert_eq!(declined, 1);
    }
}

/// A hold, a resume or a refresh of ours repeats the keys it began with.
#[test]
fn srtp_reinvite_of_ours_carries_the_same_keys() {
    for optional in [true, false] {
        let (audio, video) = ours(Some(optional));
        let offer = call_offer(&audio, &video);
        let profile = offer.media[0].protocol.clone();
        let (a, v) = (good(PEER), good(PEER_VIDEO));
        let answer = theirs((&profile, &a), (&profile, &v));
        let agreed = accept_call_answer(&offer, &answer).unwrap();
        let session = agreed_offer(&offer, &agreed);
        for direction in [Direction::SendOnly, Direction::SendRecv] {
            let again = reoffer(&session, direction, None);
            for (line, first) in again.media.iter().zip(&offer.media) {
                let of = |m: &wisesip_sdp::Media| {
                    let crypto = m.attributes.iter().find(|a| a.name == "crypto");
                    (m.protocol.clone(), crypto.unwrap().value.clone())
                };
                assert_eq!(of(line), of(first));
            }
        }
    }
}
