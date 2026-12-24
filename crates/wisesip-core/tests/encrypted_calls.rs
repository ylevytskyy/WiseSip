//! What a client that requires media encryption offers, takes and refuses, against a scripted
//! server.

mod scripted;

use scripted::*;
use std::{net::SocketAddr, sync::Arc, time::Duration};
use tokio::{
    net::{TcpListener, UdpSocket},
    sync::mpsc,
};
use wisesip_core::{
    CallError, CallOptions, Client, Driver, EndReason, KeyExchange, MediaEncryption,
    MediaEncryptionError, TcpTransport, TlsTransport, UdpTransport,
};
use wisesip_sdp::NegotiateError;
use wisesip_sip::Method;

#[tokio::test]
async fn encryption_without_tls_is_refused_at_setup() {
    let udp = || async {
        let any = "127.0.0.1:0".parse().unwrap();
        Client::new(Driver::start(UdpTransport::bind(any).await.unwrap()))
    };
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let tcp = TcpTransport::connect_host("127.0.0.1", port).await.unwrap();
    let tcp = Client::new(Driver::start_tcp(tcp));
    for client in [udp().await, tcp] {
        assert_eq!(
            required(client, KeyExchange::Sdes).unwrap_err(),
            MediaEncryptionError::NeedsTls
        );
    }
    let optional = udp().await.with_media_encryption(
        MediaEncryption::Optional,
        KeyExchange::Sdes,
        Arc::new(FakeSrtp::default()),
        None,
    );
    assert_eq!(optional.unwrap_err(), MediaEncryptionError::NeedsTls);
    // Off is what every client is.
    let off = udp().await.with_media_encryption(
        MediaEncryption::Off,
        KeyExchange::Sdes,
        Arc::new(FakeSrtp::default()),
        None,
    );
    assert!(off.is_ok());
}

#[tokio::test]
async fn dtls_without_an_implementation_is_refused_by_name() {
    let server = server(None, None).await;
    let transport = TlsTransport::connect_host("127.0.0.1", server.port, &Passthrough)
        .await
        .unwrap();
    let error = required(Client::new(Driver::start_tls(transport)), KeyExchange::Dtls).unwrap_err();
    assert_eq!(error.to_string(), "no DTLS provider for DTLS-SRTP");
}

#[tokio::test]
async fn the_offer_encrypts_audio_and_video_with_a_key_each() {
    let crypto = format!("a=crypto:1 AES_CM_128_HMAC_SHA1_80 inline:{PEER_KEY}");
    let answer = ["m=audio PORT RTP/SAVP 0", &crypto, "m=video 0 RTP/SAVP 96"];
    let server = server(Some(&answer), None).await;
    let client = server.client().await;
    let (progress, _kept) = mpsc::unbounded_channel();
    client
        .call_with_video(server.account(), call_options(), camera(), progress)
        .await
        .unwrap();
    let invites = server.requests(Method::Invite);
    let offer = String::from_utf8(invites[0].body.to_vec()).unwrap();
    assert!(offer.contains(" RTP/SAVP "), "{offer}");
    assert!(!offer.contains("RTP/AVP"), "{offer}");
    let (audio, video) = offer.split_once("m=video ").unwrap();
    for (line, key) in [(audio, OUR_KEYS[0]), (video, OUR_KEYS[1])] {
        assert!(line.contains(" RTP/SAVP "), "{offer}");
        assert_eq!(line.matches("a=crypto:").count(), 1, "{offer}");
        assert!(line.contains(&format!("inline:{key}\r\n")), "{offer}");
    }
    assert!(server.heard_media().await);
}

#[tokio::test]
async fn a_plain_answer_ends_the_call_and_nothing_is_sent() {
    let server = server(Some(&["m=audio PORT RTP/AVP 0"]), None).await;
    let client = server.client().await;
    let (progress, _kept) = mpsc::unbounded_channel();
    let result = client
        .call(server.account(), call_options(), progress)
        .await;
    assert!(
        matches!(result, Err(CallError::Media(NegotiateError::NoAudioStream))),
        "{result:?}"
    );
    assert_eq!(server.requests(Method::Bye).len(), 1);
    assert!(!server.heard_media().await);
}

#[tokio::test]
async fn a_plain_offer_is_refused_with_488() {
    let server = server(None, Some(&["m=audio PORT RTP/AVP 0"])).await;
    assert_eq!(listen(&server).await.status, 488);
    assert!(!server.heard_media().await);
}

#[tokio::test]
async fn an_encrypted_offer_is_answered_with_our_key_and_its_plain_video_declined() {
    let crypto = format!("a=crypto:3 AES_CM_128_HMAC_SHA1_80 inline:{PEER_KEY}");
    let server = server(
        None,
        Some(&[
            "m=audio PORT RTP/SAVP 0",
            &crypto,
            "m=video PORT RTP/AVP 99",
            "a=rtpmap:99 H264/90000",
            "a=fmtp:99 profile-level-id=42C01E;packetization-mode=1",
        ]),
    )
    .await;
    let response = listen(&server).await;
    assert_eq!(response.status, 200);
    let answer = String::from_utf8(response.body.to_vec()).unwrap();
    assert!(answer.contains(" RTP/SAVP "), "{answer}");
    assert!(
        answer.contains("a=crypto:3 AES_CM_128_HMAC_SHA1_80 inline:"),
        "{answer}"
    );
    assert!(
        answer.contains(&format!("inline:{}\r\n", OUR_KEYS[0])),
        "{answer}"
    );
    assert!(answer.contains("m=video 0 "), "{answer}");
}

/// Every call has a key of its own, and a message shown by `Debug` has none.
#[tokio::test]
async fn the_next_call_has_another_key_and_debug_shows_neither() {
    let crypto = format!("a=crypto:1 AES_CM_128_HMAC_SHA1_80 inline:{PEER_KEY}");
    let server = server(Some(&["m=audio PORT RTP/SAVP 0", &crypto]), None).await;
    let client = server.client().await;
    for _ in 0..2 {
        let (progress, _kept) = mpsc::unbounded_channel();
        client
            .call(server.account(), call_options(), progress)
            .await
            .unwrap();
    }
    let invites = server.requests(Method::Invite);
    let shown = format!("{invites:?}");
    assert_eq!(invites.len(), 2);
    for (invite, key) in invites.iter().zip(OUR_KEYS) {
        let offer = String::from_utf8(invite.body.to_vec()).unwrap();
        assert!(offer.contains(key), "{offer}");
        assert!(!shown.contains(key), "{shown}");
    }
}

/// A re-INVITE in an encrypted call: the same keys get ours again and new ones a new one of
/// ours. Plain RTP, and the old key in another suite, are refused, which leaves the call as it was.
#[tokio::test]
async fn srtp_reinvite_with_keys_is_taken_and_a_plain_one_is_refused() {
    let line = |suite: &str, key: &str| format!("a=crypto:1 {suite} inline:{key}");
    let (s80, s32) = ("AES_CM_128_HMAC_SHA1_80", "AES_CM_128_HMAC_SHA1_32");
    let same = line(s80, PEER_KEY);
    let server = server(None, Some(&["m=audio PORT RTP/SAVP 0", &same])).await;
    let port = server.media.local_addr().unwrap().port();
    let script = async {
        let answered = server.final_response().await;
        let to = answered.headers.get("To").unwrap().to_string();
        let send = |method, cseq, body: &str| {
            let bytes = request(server.port, method, cseq, &to, body);
            server.send.send(bytes).unwrap();
        };
        send(Method::Ack, 1, "");
        let new = key(9);
        // The last field is which key of ours is in the answer; the second is the video's.
        let offers: [(&[&str], u16, u8); 8] = [
            (&["m=audio PORT RTP/AVP 0"], 488, 0),
            (&["m=audio PORT RTP/SAVP 0", &line(s32, PEER_KEY)], 488, 0),
            (&["m=audio PORT RTP/SAVP 0", &same, "a=sendonly"], 200, 1),
            (&["m=audio PORT RTP/SAVP 0", &same], 200, 1),
            (&["m=audio PORT RTP/SAVP 0", &line(s80, &new)], 200, 3),
            (&["m=audio PORT RTP/SAVP 0", &line(s80, &new)], 200, 3),
            (&["m=audio PORT RTP/SAVP 0", &line(s32, &new)], 488, 0),
            (&["m=audio PORT RTP/SAVP 0", &line(s32, PEER_KEY)], 200, 4),
        ];
        for (cseq, (offer, status, ours)) in (2..).zip(offers) {
            send(Method::Invite, cseq, &description(port, offer));
            let response = server.final_response_to(cseq).await;
            assert_eq!(response.status, status, "{offer:?}");
            send(Method::Ack, cseq, "");
            if status == 200 {
                let answer = String::from_utf8(response.body.to_vec()).unwrap();
                assert!(answer.contains(" RTP/SAVP "), "{answer}");
                let ours = format!("inline:{}", our_key(ours));
                assert!(answer.contains(&ours), "{offer:?}: {answer}");
            }
        }
    };
    listen_while(&server, script).await;
}

/// Packets that do not authenticate do not keep a dead call alive.
#[tokio::test]
async fn unauthentic_packets_are_not_a_sign_of_life() {
    let crypto = format!("a=crypto:1 AES_CM_128_HMAC_SHA1_80 inline:{PEER_KEY}");
    let server = server(Some(&["m=audio PORT RTP/SAVP 0", &crypto]), None).await;
    let client = server.client().await;
    let options = CallOptions {
        duration: Duration::from_secs(5),
        media_timeout: Duration::from_millis(500),
        ..call_options()
    };
    let (progress, _kept) = mpsc::unbounded_channel();
    let call = client.call(server.account(), options, progress);
    let junk = async {
        let mut buf = [0u8; 2048];
        let (_, rtp) = server.media.recv_from(&mut buf).await.unwrap();
        let rtcp = SocketAddr::new(rtp.ip(), rtp.port() + 1);
        let mut packet = vec![0x80, 0, 0, 1, 0, 0, 0, 1, 9, 9, 9, 9];
        packet.resize(182, 0x55);
        loop {
            server.media.send_to(&packet, rtp).await.unwrap();
            let report = [0x80, 201, 0, 1, 9, 9, 9, 9];
            server.media.send_to(&report, rtcp).await.unwrap();
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    let report = tokio::select! {
        report = call => report.unwrap(),
        () = junk => unreachable!(),
    };
    assert_eq!(report.reason, EndReason::MediaTimeout);
}

/// Encrypted video is taken with our second key, and a re-INVITE keeps the video's keys too.
/// Keys of a kind we do not take, for the video alone, are refused, and the call goes on as it was.
#[tokio::test]
async fn srtp_reinvite_keeps_encrypted_video_or_is_refused() {
    let line = |suite: &str, key: &str| format!("a=crypto:1 {suite} inline:{key}");
    let (s80, s32) = ("AES_CM_128_HMAC_SHA1_80", "AES_CM_128_HMAC_SHA1_32");
    let (s256, lifetime) = ("AES_256_CM_HMAC_SHA1_80", format!("{PEER_KEY}|2^20"));
    let audio = line(s80, PEER_KEY);
    let with_video = |video: &str, more: &[&'static str]| -> Vec<String> {
        let lines = [
            "m=audio PORT RTP/SAVP 0",
            &audio,
            "m=video PORT RTP/SAVP 96",
            H264[0],
            H264[1],
            video,
        ];
        let lines = lines.iter().chain(more);
        lines.map(|line| line.to_string()).collect()
    };
    let same = with_video(&line(s80, PEER_VIDEO_KEY), &[]);
    let same: Vec<&str> = same.iter().map(String::as_str).collect();
    let server = server(None, Some(&same)).await;
    let port = server.media.local_addr().unwrap().port();
    let script = async {
        let answered = server.final_response().await;
        assert_eq!(answered.status, 200);
        let answer = String::from_utf8(answered.body.to_vec()).unwrap();
        let (_, video) = answer.split_once("m=video ").unwrap();
        assert!(!video.starts_with("0 "), "{answer}");
        assert!(video.contains(" RTP/SAVP "), "{answer}");
        assert!(video.contains(&line(s80, OUR_KEYS[1])), "{answer}");

        let to = answered.headers.get("To").unwrap().to_string();
        let send = |method, cseq, body: &str| {
            let bytes = request(server.port, method, cseq, &to, body);
            server.send.send(bytes).unwrap();
        };
        send(Method::Ack, 1, "");
        let offers = [
            (with_video(&line(s32, PEER_VIDEO_KEY), &[]), 488),
            (with_video(&line(s256, PEER_VIDEO_KEY), &[]), 488),
            (with_video(&line(s80, &lifetime), &[]), 488),
            (with_video(&line(s80, PEER_VIDEO_KEY), &["a=sendonly"]), 200),
            (with_video(&line(s80, PEER_VIDEO_KEY), &[]), 200),
        ];
        for (cseq, (offer, status)) in (2..).zip(offers) {
            let offer: Vec<&str> = offer.iter().map(String::as_str).collect();
            send(Method::Invite, cseq, &description(port, &offer));
            let response = server.final_response_to(cseq).await;
            assert_eq!(response.status, status, "{offer:?}");
            send(Method::Ack, cseq, "");
            if status == 200 {
                let answer = String::from_utf8(response.body.to_vec()).unwrap();
                let (_, video) = answer.split_once("m=video ").unwrap();
                assert!(video.contains(OUR_KEYS[1]), "{answer}");
            }
        }
        // Plain video is declined and the encrypted audio stays; video may come back after it.
        let good = with_video(&line(s80, PEER_VIDEO_KEY), &[]);
        let plain: Vec<String> = good
            .iter()
            .filter(|l| !l.contains(PEER_VIDEO_KEY))
            .map(|l| l.replace("m=video PORT RTP/SAVP", "m=video PORT RTP/AVP"))
            .collect();
        for (cseq, offer, has_video) in [(20, &plain, false), (21, &good, true)] {
            let offer: Vec<&str> = offer.iter().map(String::as_str).collect();
            send(Method::Invite, cseq, &description(port, &offer));
            let response = server.final_response_to(cseq).await;
            assert_eq!(response.status, 200);
            send(Method::Ack, cseq, "");
            let answer = String::from_utf8(response.body.to_vec()).unwrap();
            let (audio, video) = answer.split_once("m=video ").unwrap();
            assert!(audio.contains(OUR_KEYS[0]), "{answer}");
            assert_eq!(!video.starts_with("0 "), has_video, "{answer}");
            assert_eq!(video.contains(OUR_KEYS[1]), has_video, "{answer}");
        }
    };
    listen_while(&server, script).await;
}

/// A plain or keyless answer for the video leaves an encrypted audio call, and nothing but its
/// audio goes out.
#[tokio::test]
async fn a_video_answer_without_keys_gives_no_video() {
    let audio = format!("a=crypto:1 AES_CM_128_HMAC_SHA1_80 inline:{PEER_KEY}");
    for profile in ["RTP/AVP", "RTP/SAVP"] {
        let pictures = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let port = pictures.local_addr().unwrap().port();
        let video = format!("m=video {port} {profile} 96");
        let answer = ["m=audio PORT RTP/SAVP 0", &audio, &video, H264[0], H264[1]];
        let server = server(Some(&answer), None).await;
        let client = server.client().await;
        let (progress, _kept) = mpsc::unbounded_channel();
        // Long enough for a debug build to encode a picture.
        let options = CallOptions {
            duration: Duration::from_secs(2),
            ..call_options()
        };
        client
            .call_with_video(server.account(), options, camera(), progress)
            .await
            .unwrap();
        assert!(server.heard_media().await, "{profile}");
        let mut buf = [0u8; 2048];
        let heard = pictures.recv_from(&mut buf);
        let heard = tokio::time::timeout(Duration::from_millis(300), heard).await;
        assert!(heard.is_err(), "{profile}: a video packet went out");
    }
}

/// The encrypted video goes out, and packets on its ports that do not authenticate do not keep a
/// dead call alive.
#[tokio::test]
async fn unauthentic_video_is_not_a_sign_of_life() {
    let line = |key: &str| format!("a=crypto:1 AES_CM_128_HMAC_SHA1_80 inline:{key}");
    let (audio, keys) = (line(PEER_KEY), line(PEER_VIDEO_KEY));
    let pictures = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let port = pictures.local_addr().unwrap().port();
    let video = format!("m=video {port} RTP/SAVP 96");
    let answer = [
        "m=audio PORT RTP/SAVP 0",
        &audio,
        &video,
        H264[0],
        H264[1],
        &keys,
    ];
    let server = server(Some(&answer), None).await;
    let client = server.client().await;
    let options = CallOptions {
        duration: Duration::from_secs(8),
        media_timeout: Duration::from_secs(2),
        ..call_options()
    };
    let (progress, _kept) = mpsc::unbounded_channel();
    let call = client.call_with_video(server.account(), options, camera(), progress);
    let mut video_heard = false;
    let junk = async {
        let mut buf = [0u8; 2048];
        let (n, rtp) = pictures.recv_from(&mut buf).await.unwrap();
        video_heard = n > 12 && buf[1] & 0x7F == 96;
        let rtcp = SocketAddr::new(rtp.ip(), rtp.port() + 1);
        let mut packet = vec![0x80, 96, 0, 1, 0, 0, 0, 1, 9, 9, 9, 9];
        packet.resize(182, 0x55);
        loop {
            pictures.send_to(&packet, rtp).await.unwrap();
            let report = [0x80, 201, 0, 1, 9, 9, 9, 9];
            pictures.send_to(&report, rtcp).await.unwrap();
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    let report = tokio::select! {
        report = call => report.unwrap(),
        () = junk => unreachable!(),
    };
    assert!(video_heard, "no video packet went out");
    assert_eq!(report.reason, EndReason::MediaTimeout);
}
