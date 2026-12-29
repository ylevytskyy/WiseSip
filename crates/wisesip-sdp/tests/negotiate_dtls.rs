//! DTLS-SRTP in offers and answers (RFC 5763).
use std::net::IpAddr;
use wisesip_sdp::{
    AgreedKeys, AudioFormat, CallNegotiated, Direction, DtlsPeer, InlineKey, LocalAudio, LocalDtls,
    LocalKey, LocalVideo, NegotiateError, SessionDescription, accept_call_answer, agreed_offer,
    answer_call, answer_call_limited, as_offer, call_offer, has_unusable_video_keys, parse,
    reoffer,
};

const SECURE: &str = "UDP/TLS/RTP/SAVP";
const AVP: &str = "RTP/AVP";
const OURS: [u8; 32] = [0xA1; 32];
/// Bytes 33 to 62, as `base64` prints them.
const PEER_KEY: &str = "ISIjJCUmJygpKissLS4vMDEyMzQ1Njc4OTo7PD0+";

fn key(n: u8) -> InlineKey {
    InlineKey {
        master_key: [n; 16],
        master_salt: [n; 14],
    }
}

fn ours(optional: bool, dtls: Option<LocalDtls>) -> (LocalAudio, LocalVideo) {
    let audio = LocalAudio {
        address: "192.0.2.10".parse::<IpAddr>().unwrap(),
        port: 40000,
        session_id: 77,
        formats: vec![AudioFormat::Pcmu, AudioFormat::Pcma],
        crypto: Some(LocalKey {
            key: key(1),
            optional,
            dtls,
        }),
        ice: None,
    };
    let video = LocalVideo {
        port: 40002,
        crypto: Some(key(2)),
        ice: None,
    };
    (audio, video)
}

fn dtls() -> Option<LocalDtls> {
    Some(LocalDtls {
        fingerprint: OURS,
        offered: true,
        active: true,
        video_active: true,
    })
}

/// The values of each attribute that has to do with keys, line by line.
fn key_lines(description: &SessionDescription) -> Vec<Vec<String>> {
    let named = ["crypto", "fingerprint", "setup", "rtcp-mux"];
    let of = |m: &wisesip_sdp::Media| {
        let attributes = m.attributes.iter();
        attributes
            .filter(|a| named.contains(&a.name.as_str()))
            .map(|a| match &a.value {
                Some(value) => format!("{}:{value}", a.name),
                None => a.name.clone(),
            })
            .collect()
    };
    description.media.iter().map(of).collect()
}

#[test]
fn a_dtls_offer_has_the_profile_the_fingerprint_actpass_and_rtcp_mux() {
    let fingerprint = format!("fingerprint:sha-256 {}", ["A1"; 32].join(":"));
    let expected = [fingerprint.as_str(), "setup:actpass", "rtcp-mux"];
    for (optional, profile) in [(false, SECURE), (true, "RTP/AVP")] {
        let (audio, video) = ours(optional, dtls());
        let offer = call_offer(&audio, &video);
        assert_eq!(offer.media.len(), 2);
        assert!(offer.media.iter().all(|m| m.protocol == profile));
        assert_eq!(key_lines(&offer), [expected, expected]);
    }
}

/// The value of their `a=fingerprint`: bytes 0 to 31, the last one in lower case.
fn their_fingerprint() -> String {
    let bytes: Vec<String> = (0..31).map(|b| format!("{b:02X}")).collect();
    format!("SHA-256 {}:1f", bytes.join(":"))
}

fn their_bytes() -> [u8; 32] {
    std::array::from_fn(|i| i as u8)
}

/// Their description: `session` lines, then audio and video, each with `lines`.
fn theirs_at(session: &[&str], profile: &str, lines: &[&str]) -> SessionDescription {
    let mut text = String::from(
        "v=0\r\no=- 5 5 IN IP4 198.51.100.7\r\ns=-\r\nc=IN IP4 198.51.100.7\r\nt=0 0\r\n",
    );
    let video = format!("m=video 5002 {profile} 96");
    let audio = format!("m=audio 5000 {profile} 0");
    let h264 = [
        video.as_str(),
        "a=rtpmap:96 H264/90000",
        "a=fmtp:96 profile-level-id=42C01E;packetization-mode=1",
    ];
    let audio = [audio.as_str()];
    let all = session.iter().chain(&audio).chain(lines);
    for line in all.chain(&h264).chain(lines) {
        text += &format!("{line}\r\n");
    }
    parse(text.as_bytes()).unwrap()
}

/// Their description as Asterisk writes it.
fn theirs(profile: &str, setup: &str) -> SessionDescription {
    let (setup, fingerprint) = (
        format!("a=setup:{setup}"),
        format!("a=fingerprint:{}", their_fingerprint()),
    );
    let lines = ["a=connection:new", &setup, &fingerprint, "a=rtcp-mux"];
    theirs_at(&[], profile, &lines)
}

fn peer(active: bool) -> Option<AgreedKeys> {
    Some(AgreedKeys::Dtls(DtlsPeer {
        active,
        fingerprint: their_bytes(),
    }))
}

fn keys_of(agreed: CallNegotiated) -> [Option<AgreedKeys>; 2] {
    [agreed.audio.crypto, agreed.video.unwrap().crypto]
}

#[test]
fn a_dtls_offer_is_answered_with_the_role_that_it_leaves_us() {
    for optional in [false, true] {
        for profile in [SECURE, AVP] {
            for (setup, active, answered) in [
                ("actpass", true, "setup:active"),
                ("passive", true, "setup:active"),
                ("active", false, "setup:passive"),
            ] {
                let (audio, video) = ours(optional, dtls());
                let offer = theirs(profile, setup);
                let (answer, agreed) = answer_call(&offer, &audio, Some(&video)).unwrap();
                assert!(answer.media.iter().all(|m| m.protocol == profile));
                for lines in key_lines(&answer) {
                    assert_eq!(lines[1..], [answered, "rtcp-mux"]);
                    assert!(lines[0].starts_with("fingerprint:sha-256 A1:A1:"));
                }
                assert_eq!(keys_of(agreed), [peer(active), peer(active)]);
            }
        }
    }
}

/// Any of these missing or of another kind makes the line none that we can encrypt: refused with
/// the secure profile, plain on `RTP/AVP` if that will do.
#[test]
fn a_dtls_offer_that_lacks_what_we_need_is_not_taken_as_dtls() {
    let good = format!("a=fingerprint:{}", their_fingerprint());
    let short = good.trim_end_matches(":1f").to_string();
    let long = format!("{good}:20");
    let not_hex = good.replace(":1f", ":+f");
    let sha1 = format!("a=fingerprint:sha-1 {}", ["AB"; 20].join(":"));
    // As long as ours, under another hash.
    let other = good.replace("SHA-256", "SHA-512/256");
    let (setup, mux) = ("a=setup:actpass", "a=rtcp-mux");
    for lines in [
        vec![setup, mux],
        vec![&good, mux],
        vec![&good, setup],
        vec![&good, "a=setup:holdconn", mux],
        vec![&short, setup, mux],
        vec![&long, setup, mux],
        vec![&not_hex, setup, mux],
        vec![&sha1, setup, mux],
        vec![&other, setup, mux],
    ] {
        for optional in [false, true] {
            let (audio, video) = ours(optional, dtls());
            let secure = answer_call(&theirs_at(&[], SECURE, &lines), &audio, Some(&video));
            assert_eq!(
                secure.unwrap_err(),
                NegotiateError::NoUsableKey,
                "{lines:?}"
            );
            let plain = answer_call(&theirs_at(&[], AVP, &lines), &audio, Some(&video));
            match plain {
                Ok((answer, agreed)) => {
                    assert!(optional, "{lines:?}");
                    assert_eq!(key_lines(&answer), [[""; 0]; 2]);
                    assert_eq!(keys_of(agreed), [None, None]);
                }
                Err(_) => assert!(!optional, "{lines:?}"),
            }
        }
    }
    // Another kind of fingerprint beside the one we take does no harm.
    let (audio, video) = ours(false, dtls());
    let both = theirs_at(&[], SECURE, &[&sha1, &good, setup, mux]);
    let (_, agreed) = answer_call(&both, &audio, Some(&video)).unwrap();
    assert_eq!(keys_of(agreed), [peer(true), peer(true)]);
}

#[test]
fn what_the_session_says_holds_for_a_line_that_says_nothing() {
    let (audio, video) = ours(false, dtls());
    let fingerprint = format!("a=fingerprint:{}", their_fingerprint());
    let session = [fingerprint.as_str(), "a=setup:active"];
    let offer = theirs_at(&session, SECURE, &["a=rtcp-mux"]);
    let (_, agreed) = answer_call(&offer, &audio, Some(&video)).unwrap();
    assert_eq!(keys_of(agreed), [peer(false), peer(false)]);
    let offer = theirs_at(&session, SECURE, &["a=setup:passive", "a=rtcp-mux"]);
    let (_, agreed) = answer_call(&offer, &audio, Some(&video)).unwrap();
    assert_eq!(keys_of(agreed), [peer(true), peer(true)]);
}

#[test]
fn without_dtls_a_dtls_offer_is_no_offer_for_us() {
    for optional in [false, true] {
        let (audio, video) = ours(optional, None);
        let refused = answer_call(&theirs(SECURE, "actpass"), &audio, Some(&video));
        assert_eq!(refused.unwrap_err(), NegotiateError::NoAudioStream);
        let plain = answer_call(&theirs(AVP, "actpass"), &audio, Some(&video));
        assert_eq!(plain.is_ok(), optional);
    }
}

/// Both ways of agreeing on keys are answered, whichever we offer; offered both, we take ours.
#[test]
fn a_client_with_dtls_answers_sdes_and_dtls_offers() {
    let crypto = format!("a=crypto:1 AES_CM_128_HMAC_SHA1_80 inline:{PEER_KEY}");
    let fingerprint = format!("a=fingerprint:{}", their_fingerprint());
    let dtls_lines = [fingerprint.as_str(), "a=setup:actpass", "a=rtcp-mux"];
    let both = [&dtls_lines[..], &[&crypto]].concat();
    for offered in [false, true] {
        let local = dtls().map(|dtls| LocalDtls { offered, ..dtls });
        let (audio, video) = ours(false, local);
        let is_dtls = |offer: SessionDescription| {
            let (_, agreed) = answer_call(&offer, &audio, Some(&video)).unwrap();
            keys_of(agreed).map(|keys| matches!(keys, Some(AgreedKeys::Dtls(_))))
        };
        assert_eq!(is_dtls(theirs_at(&[], SECURE, &dtls_lines)), [true; 2]);
        assert_eq!(is_dtls(theirs_at(&[], "RTP/SAVP", &[&crypto])), [false; 2]);
        assert_eq!(is_dtls(theirs_at(&[], AVP, &both)), [offered; 2]);
        // The profile says which is meant.
        assert_eq!(is_dtls(theirs_at(&[], SECURE, &both)), [true; 2]);
        assert_eq!(is_dtls(theirs_at(&[], "RTP/SAVP", &both)), [false; 2]);
        let offer = call_offer(&audio, &video);
        let first = if offered { "fingerprint" } else { "crypto" };
        assert!(key_lines(&offer).iter().all(|l| l[0].starts_with(first)));
    }
}

#[test]
fn an_answer_gives_us_the_other_role_or_no_call() {
    for (optional, profile) in [(false, SECURE), (true, AVP)] {
        let (audio, video) = ours(optional, dtls());
        let offer = call_offer(&audio, &video);
        for (setup, active) in [("active", false), ("passive", true)] {
            let agreed = accept_call_answer(&offer, &theirs(profile, setup)).unwrap();
            // What the call goes on with has the lines still, to be offered again.
            let session = agreed_offer(&offer, &agreed);
            assert_eq!(key_lines(&session), key_lines(&offer));
            assert_eq!(keys_of(agreed), [peer(active), peer(active)]);
        }
        for setup in ["actpass", "holdconn", ""] {
            let agreed = accept_call_answer(&offer, &theirs(profile, setup));
            assert_eq!(agreed.unwrap_err(), NegotiateError::NoUsableKey);
        }
        let fingerprint = format!("a=fingerprint:{}", their_fingerprint());
        let no_mux = theirs_at(&[], profile, &[&fingerprint, "a=setup:active"]);
        let agreed = accept_call_answer(&offer, &no_mux);
        assert_eq!(agreed.unwrap_err(), NegotiateError::NoUsableKey);
        // Without a word on DTLS: plain if we said so.
        let silent = accept_call_answer(&offer, &theirs_at(&[], profile, &[]));
        match silent {
            Ok(agreed) => {
                assert!(optional);
                assert_eq!(key_lines(&agreed_offer(&offer, &agreed)), [[""; 0]; 2]);
                assert_eq!(keys_of(agreed), [None, None]);
            }
            Err(e) => assert_eq!((e, optional), (NegotiateError::NoUsableKey, false)),
        }
    }
}

/// A re-offer leaves the roles to the far end again, with the same fingerprint, whether we last
/// offered or answered; the answer to one of theirs keeps the role that we have.
#[test]
fn srtp_reinvite_keeps_the_fingerprint_and_the_role() {
    let (mut audio, video) = ours(false, dtls());
    let (answer, _) = answer_call(&theirs(SECURE, "passive"), &audio, Some(&video)).unwrap();
    let first = key_lines(&call_offer(&audio, &video));
    for last in [call_offer(&audio, &video), answer.clone()] {
        let hold = reoffer(&last, Direction::SendOnly, None);
        assert_eq!(key_lines(&hold), first);
        let mut refresh = last.clone();
        as_offer(&mut refresh);
        assert_eq!(key_lines(&refresh), first);
    }
    // Each line has a role of its own.
    for active in [[true; 2], [false; 2], [true, false], [false, true]] {
        let ours = audio.crypto.as_mut().unwrap().dtls.as_mut().unwrap();
        [ours.active, ours.video_active] = active;
        let (answer, agreed) = answer_call_limited(
            &theirs(SECURE, "actpass"),
            &audio,
            Some(&video),
            Direction::SendRecv,
            Some(&answer),
        )
        .unwrap();
        let setups: Vec<_> = key_lines(&answer).iter().map(|l| l[1].clone()).collect();
        let setup = |active| {
            if active {
                "setup:active"
            } else {
                "setup:passive"
            }
        };
        assert_eq!(setups, active.map(setup));
        assert_eq!(keys_of(agreed), active.map(peer));
    }
}

#[test]
fn video_whose_dtls_we_cannot_do_is_told_from_video_that_is_plain() {
    let (audio, video) = ours(false, dtls());
    let fingerprint = format!("a=fingerprint:{}", their_fingerprint());
    let no_mux = theirs_at(&[], SECURE, &[&fingerprint, "a=setup:actpass"]);
    assert!(has_unusable_video_keys(&no_mux, &audio, &video));
    let good = theirs(SECURE, "actpass");
    assert!(!has_unusable_video_keys(&good, &audio, &video));
    let plain = theirs_at(&[], AVP, &[]);
    assert!(!has_unusable_video_keys(&plain, &audio, &video));
}

/// Audio and video of theirs on `RTP/AVP` without a word on DTLS, each with `a=rtcp-mux` or not.
fn plain(mux: [bool; 2]) -> SessionDescription {
    let mut theirs = theirs_at(&[], AVP, &["a=rtcp-mux"]);
    for (media, mux) in theirs.media.iter_mut().zip(mux) {
        media.attributes.retain(|a| mux || a.name != "rtcp-mux");
    }
    theirs
}

fn mux_of(agreed: &CallNegotiated) -> [bool; 2] {
    [
        agreed.audio.rtcp_mux,
        agreed.video.as_ref().unwrap().rtcp_mux,
    ]
}

/// We offer `a=rtcp-mux` for DTLS, and a far end that wants no DTLS may take it all the same, for
/// each line. What we offer again has it where it was agreed.
#[test]
fn a_plain_answer_may_take_rtcp_mux_for_each_line() {
    let (audio, video) = ours(true, dtls());
    let offer = call_offer(&audio, &video);
    for mux in [[true, true], [true, false], [false, true], [false, false]] {
        let agreed = accept_call_answer(&offer, &plain(mux)).unwrap();
        assert_eq!(mux_of(&agreed), mux);
        let session = agreed_offer(&offer, &agreed);
        let left = mux.map(|mux| vec!["rtcp-mux"; usize::from(mux)]);
        assert_eq!(key_lines(&session), left);
        let hold = reoffer(&session, Direction::SendOnly, None);
        assert_eq!(key_lines(&hold), left);
        let agreed = accept_call_answer(&hold, &plain([true, true])).unwrap();
        assert_eq!(mux_of(&agreed), mux);
    }
}

#[test]
fn rtcp_mux_is_agreed_only_if_both_sides_have_it() {
    let (audio, video) = ours(true, dtls());
    // With DTLS always.
    let offer = call_offer(&audio, &video);
    let agreed = accept_call_answer(&offer, &theirs(AVP, "active")).unwrap();
    assert_eq!(mux_of(&agreed), [true; 2]);
    let (_, agreed) = answer_call(&theirs(AVP, "actpass"), &audio, Some(&video)).unwrap();
    assert_eq!(mux_of(&agreed), [true; 2]);
    // Our plain answer does not take it.
    let (answer, agreed) = answer_call(&plain([true, true]), &audio, Some(&video)).unwrap();
    assert_eq!(key_lines(&answer), [[""; 0]; 2]);
    assert_eq!(mux_of(&agreed), [false; 2]);
    // Nor did we ask for it when we offered keys in the description.
    let (audio, video) = ours(true, None);
    let offer = call_offer(&audio, &video);
    let agreed = accept_call_answer(&offer, &plain([true, true])).unwrap();
    assert_eq!(mux_of(&agreed), [false; 2]);
}
