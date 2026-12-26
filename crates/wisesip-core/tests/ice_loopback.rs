//! ICE for the audio of a call: a real `Client` against a scripted far end whose description
//! names an address that hears everything and answers nothing, and whose candidates have a second
//! one that works.

mod scripted;

use scripted::far::{Far, Heard, ice_in, port};
use scripted::*;
use std::{net::SocketAddr, time::Duration};
use tokio::{net::UdpSocket, sync::mpsc};
use wisesip_core::{CallProgress, Ice, IcePair, ListenProgress, MediaEncryption};
use wisesip_ice::Role;
use wisesip_sdp::IceDescription;
use wisesip_sip::Method;

/// How many datagrams came to the silent address: ICE's own, and others.
fn at_the_silent(socket: &UdpSocket) -> (u32, u32) {
    let (mut checks, mut others) = (0, 0);
    let mut buf = [0u8; 2048];
    while let Ok((n, _)) = socket.try_recv_from(&mut buf) {
        *(if buf[..n][0] < 4 {
            &mut checks
        } else {
            &mut others
        }) += 1;
    }
    (checks, others)
}

fn secured(mut lines: Vec<String>, key: Option<u8>) -> Vec<String> {
    if let Some(key) = key {
        lines[0] = lines[0].replace("AVP", "SAVP");
        lines.push(crypto(key));
    }
    lines
}

fn encryption(key: Option<u8>) -> MediaEncryption {
    match key {
        Some(_) => MediaEncryption::Required,
        None => MediaEncryption::Off,
    }
}

fn is_media(heard: &Heard) -> bool {
    heard.rtp > 10 && heard.early == 0
}

#[tokio::test]
async fn a_call_we_make_takes_the_pair_that_works() {
    our_call(true, None).await;
}

#[tokio::test]
async fn rtcp_on_its_own_port_gets_its_own_pair() {
    our_call(false, None).await;
}

#[tokio::test]
async fn an_encrypted_call_takes_the_pair_too() {
    our_call(true, Some(9)).await;
}

/// It lasts longer than the 5 s between two reports.
async fn our_call(muxed: bool, key: Option<u8>) {
    let far = Far::new(muxed).await;
    let lines = secured(far.lines("farend", true), key);
    let server = server_that(Some(Box::new(move |_| (200, lines.clone()))), None).await;
    let client = server
        .client_with(encryption(key))
        .await
        .0
        .with_ice(Ice::On);
    let (progress, mut steps) = mpsc::unbounded_channel();
    let options = wisesip_core::CallOptions {
        duration: Duration::from_secs(7),
        ..call_options()
    };
    let stranger = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let script = async {
        let to = server.answered_offer("audio").await;
        for sequence in 0..20 {
            stranger
                .send_to(&audio_packet(sequence, key), to)
                .await
                .unwrap();
        }
        let offer = server.requests(Method::Invite).remove(0).body;
        let time = Duration::from_millis(6500);
        (
            to,
            far.talk(Role::Controlled, ice_in(&offer), key, time).await,
        )
    };
    let (report, (to, heard)) =
        both(client.call(server.account(), options, progress), script).await;
    let report = report.unwrap();
    assert!(is_media(&heard) && heard.rtcp > 0, "{muxed} {heard:?}");
    assert!(report.stats.received > 10, "{report:?}");
    assert_eq!(report.rtp_foreign, 20, "the stranger's: {report:?}");
    let (checks, others) = at_the_silent(&server.media);
    assert!(checks > 0 && others == 0, "{checks} {others}");
    assert_eq!(at_the_silent(&server.reports), (0, 0));
    let mut pairs = Vec::new();
    while let Ok(step) = steps.try_recv() {
        if let CallProgress::IceConnected(pair) = step {
            pairs.push(pair);
        }
    }
    let remote = far.rtp.local_addr().unwrap();
    assert_eq!(pairs, [IcePair { local: to, remote }]);
}

/// A listener with `ice` that has answered the offer of `lines`, and what `script` gives with it.
async fn answered<T>(
    lines: &[String],
    script: impl AsyncFnOnce(
        &Server,
        wisesip_sip::Response,
        &mut mpsc::UnboundedReceiver<ListenProgress>,
    ) -> T,
) -> T {
    answered_by(listen_options(), lines, script).await
}

/// The far end takes whatever the listener offers later with `lines` too.
async fn answered_by<T>(
    options: wisesip_core::ListenOptions,
    lines: &[String],
    script: impl AsyncFnOnce(
        &Server,
        wisesip_sip::Response,
        &mut mpsc::UnboundedReceiver<ListenProgress>,
    ) -> T,
) -> T {
    let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
    let server = server_that(
        Some(taking(lines.iter().map(ToString::to_string).collect())),
        Some(&lines),
    )
    .await;
    let client = server
        .client_with(MediaEncryption::Off)
        .await
        .0
        .with_ice(Ice::On);
    let (progress, mut steps) = mpsc::unbounded_channel();
    let script = async {
        let ok = server.final_response().await;
        let to = ok.headers.get("To").unwrap().to_string();
        let ack = request(server.port, Method::Ack, 1, &to, "");
        server.send.send(ack).unwrap();
        script(&server, ok, &mut steps).await
    };
    listen_by(options, &server, client, progress, script).await
}

/// Answers of `lines` to every offer, held where the offer holds.
fn taking(lines: Vec<String>) -> Answer {
    Box::new(move |offer| {
        let mut lines = lines.clone();
        if offer.contains("a=sendonly") {
            lines.push("a=recvonly".to_string());
        }
        (200, lines)
    })
}

/// Our hold and our resume repeat what we said of ICE, and the media stays on the pair, not on the
/// address in the far end's description, which hears nothing.
async fn stays_on_the_pair(server: &Server, far: &Far, ours: &IceDescription, reoffers: usize) {
    let all = server.requests(Method::Invite);
    let reoffers = &all[all.len() - reoffers..];
    for (offer, direction) in reoffers.iter().zip(["a=sendonly", "a=sendrecv"]) {
        assert!(String::from_utf8_lossy(&offer.body).contains(direction));
        assert_eq!(&ice_in(&offer.body), ours);
    }
    at_the_silent(&far.rtp);
    let (kind, _) = next_media(&far.rtp).await;
    assert_eq!(kind, 0, "RTP goes on to the pair");
    assert_eq!(at_the_silent(&server.media).1, 0);
}

const HOLD_AT: Option<Duration> = Some(Duration::from_millis(1200));
const HOLD_FOR: Duration = Duration::from_millis(300);

#[tokio::test]
async fn our_hold_of_a_call_we_made_keeps_the_pair() {
    let far = Far::new(true).await;
    let server = server_that(Some(taking(far.lines("farend", true))), None).await;
    let client = server
        .client_with(MediaEncryption::Off)
        .await
        .0
        .with_ice(Ice::On);
    let (progress, _steps) = mpsc::unbounded_channel();
    let options = wisesip_core::CallOptions {
        duration: Duration::from_secs(4),
        hold_at: HOLD_AT,
        hold_for: HOLD_FOR,
        ..call_options()
    };
    let script = async {
        server.answered_offer("audio").await;
        let ours = ice_in(&server.requests(Method::Invite)[0].body);
        let time = Duration::from_millis(800);
        let heard = far.talk(Role::Controlled, ours.clone(), None, time).await;
        assert!(is_media(&heard), "{heard:?}");
        reoffered(&server, 3).await;
        stays_on_the_pair(&server, &far, &ours, 2).await;
    };
    let (report, ()) = both(client.call(server.account(), options, progress), script).await;
    assert_eq!(report.unwrap().holds, 1);
}

#[tokio::test]
async fn our_hold_of_a_call_we_took_keeps_the_pair() {
    let far = Far::new(true).await;
    let options = wisesip_core::ListenOptions {
        hold_at: HOLD_AT,
        hold_for: HOLD_FOR,
        ..listen_options()
    };
    answered_by(
        options,
        &far.lines("farend", true),
        async |server, ok, _| {
            let ours = ice_in(&ok.body);
            let time = Duration::from_millis(800);
            let heard = far.talk(Role::Controlling, ours.clone(), None, time).await;
            assert!(is_media(&heard), "{heard:?}");
            reoffered(server, 2).await;
            stays_on_the_pair(server, &far, &ours, 2).await;
        },
    )
    .await;
}

/// Wait until the client has made `offers`, and acknowledged the answer to the last.
async fn reoffered(server: &Server, offers: usize) {
    let done = async {
        while server.requests(Method::Invite).len() < offers {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        server.answered_offer("audio").await;
    };
    tokio::time::timeout(Duration::from_secs(5), done)
        .await
        .expect("a hold and a resume");
}

/// Unless it is asked for, there is no ICE: not in our offer, not in our answer, not on the wire.
#[tokio::test]
async fn without_the_setting_there_is_no_ice() {
    let far = Far::new(true).await;
    let lines = far.lines("farend", true);
    let has_none = |body: &[u8]| {
        let body = String::from_utf8_lossy(body);
        assert!(
            !body.contains("ice") && !body.contains("candidate"),
            "{body}"
        );
        assert!(!body.contains("a=rtcp:"), "{body}");
    };
    let borrowed: Vec<&str> = lines.iter().map(String::as_str).collect();
    let server = server_that(Some(taking(lines.clone())), Some(&borrowed)).await;
    let client = server.client_with(MediaEncryption::Off).await.0;
    let (progress, _steps) = mpsc::unbounded_channel();
    listen_with(&server, client, progress, async {
        has_none(&server.final_response().await.body);
        assert_eq!(next_on(&server.media).await.0[..2], [0x80, 0x80]);
    })
    .await;

    let server = server_that(Some(taking(lines)), None).await;
    let client = server.client_with(MediaEncryption::Off).await.0;
    let (progress, _steps) = mpsc::unbounded_channel();
    let call = client.call(server.account(), call_options(), progress);
    let (report, first) = both(call, async { next_on(&server.media).await.0 }).await;
    report.unwrap();
    has_none(&server.requests(Method::Invite)[0].body);
    assert!(first[0] >= 0x80, "{first:?}");
    assert_eq!(at_the_silent(&far.rtp), (0, 0));
}

/// Offer `lines` in the call that `ok` began, and give the answer.
async fn offer_again(
    server: &Server,
    ok: &wisesip_sip::Response,
    cseq: u32,
    lines: &[String],
) -> String {
    let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
    let offer =
        description(port(&server.media), &lines).replace("o=- 5 5", &format!("o=- 5 {}", 5 + cseq));
    let to = ok.headers.get("To").unwrap();
    server
        .send
        .send(request(server.port, Method::Invite, cseq, to, &offer))
        .unwrap();
    let answer = server.final_response_to(cseq).await;
    assert_eq!(answer.status, 200);
    server
        .send
        .send(request(server.port, Method::Ack, cseq, to, ""))
        .unwrap();
    String::from_utf8(answer.body.to_vec()).unwrap()
}

#[tokio::test]
async fn a_call_we_take_follows_the_pair_through_reoffers_until_ice_restarts() {
    let far = Far::new(true).await;
    let lines = far.lines("farend", true);
    answered(&lines, async |server, ok, steps| {
        let client = ice_in(&ok.body);
        let second = Duration::from_secs(1);
        let heard = far
            .talk(Role::Controlling, client.clone(), None, second)
            .await;
        assert!(is_media(&heard), "{heard:?}");
        assert_eq!(at_the_silent(&server.media).1, 0);

        // The same credentials: a refresh, or a hold.
        let answer = offer_again(server, &ok, 2, &lines).await;
        assert!(
            answer.contains(&format!("a=ice-ufrag:{}\r\n", client.ufrag)),
            "{answer}"
        );
        let (heard, _) = next_media(&far.rtp).await;
        assert_eq!(heard, 0, "RTP goes on to the pair");
        assert_eq!(at_the_silent(&server.media).1, 0);

        // Others: ICE begins again, which we do not follow. The call goes on without.
        let anew = far.lines("another", true);
        let answer = offer_again(server, &ok, 3, &anew).await;
        assert!(
            !answer.contains("ice-") && !answer.contains("candidate"),
            "{answer}"
        );
        let (kind, _) = next_media(&server.media).await;
        assert_eq!(kind, 0, "RTP goes to the address in the description");
        let answer = offer_again(server, &ok, 4, &anew).await;
        assert!(!answer.contains("ice-"), "and stays there: {answer}");

        let mut pairs = 0;
        while let Ok(step) = steps.try_recv() {
            pairs += u32::from(matches!(step, ListenProgress::IceConnected(_)));
        }
        assert_eq!(pairs, 1);
    })
    .await;
}

/// The payload type of the next datagram that is not of ICE.
async fn next_media(socket: &UdpSocket) -> (u8, SocketAddr) {
    loop {
        let (datagram, from) = next_on(socket).await;
        if datagram[0] >= 4 {
            return (datagram[1] & 0x7F, from);
        }
    }
}

/// Somebody changed the address of the line, and so stands in the way of the media: ICE would go
/// around them, so there is none, and the media goes where the line says.
#[tokio::test]
async fn a_rewritten_address_is_used_without_ice() {
    let far = Far::new(true).await;
    let lines = far.lines("farend", false);
    answered(&lines, async |server, ok, _| {
        let answer = String::from_utf8(ok.body.to_vec()).unwrap();
        assert!(
            answer.contains("a=ice-mismatch") && !answer.contains("candidate"),
            "{answer}"
        );
        assert_eq!(next_on(&server.media).await.0[..2], [0x80, 0x80]);
    })
    .await;

    let answer = lines.clone();
    let server = server_that(Some(Box::new(move |_| (200, answer.clone()))), None).await;
    let client = server
        .client_with(MediaEncryption::Off)
        .await
        .0
        .with_ice(Ice::On);
    let (progress, _steps) = mpsc::unbounded_channel();
    let script = async { next_on(&server.media).await.0 };
    let (report, first) = both(
        client.call(server.account(), call_options(), progress),
        script,
    )
    .await;
    report.unwrap();
    assert!(first[0] >= 0x80, "{first:?}");
    assert_eq!(at_the_silent(&server.media).0, 0, "no checks");
    assert_eq!(at_the_silent(&far.rtp), (0, 0));
}

/// Nothing of the far end's answers: no audio goes out at all, and the call ends like one that
/// hears nothing.
#[tokio::test]
async fn a_call_that_finds_no_way_ends_by_the_media_timeout() {
    let far = Far::new(true).await;
    let lines = far.lines("farend", true);
    let server = server_that(Some(Box::new(move |_| (200, lines.clone()))), None).await;
    let client = server
        .client_with(MediaEncryption::Off)
        .await
        .0
        .with_ice(Ice::On);
    let options = wisesip_core::CallOptions {
        duration: Duration::from_secs(15),
        media_timeout: Duration::from_secs(1),
        ..call_options()
    };
    let (progress, _steps) = mpsc::unbounded_channel();
    let report = to_its_end(client.call(server.account(), options, progress))
        .await
        .unwrap();
    assert_eq!(
        report.reason,
        wisesip_core::EndReason::MediaTimeout,
        "{report:?}"
    );
    assert_eq!(report.stats.sent, 0, "{report:?}");
    assert_eq!(
        at_the_silent(&server.media).1 + at_the_silent(&far.rtp).1,
        0
    );
}
