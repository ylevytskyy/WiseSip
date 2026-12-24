//! RTP and RTCP on one port in a plain call (RFC 5761). An Optional offer that asks for DTLS has
//! `a=rtcp-mux`, and a far end without DTLS may still take that.

mod scripted;

use scripted::*;
use std::{net::SocketAddr, time::Duration};
use tokio::{net::UdpSocket, sync::mpsc};
use wisesip_core::{CallOptions, Client, KeyExchange, MediaEncryption};
use wisesip_sip::Method;

const MUX: &str = "a=rtcp-mux";

/// Plain audio at the server's own port and plain video at `video`, each with `a=rtcp-mux` or not.
fn lines(mux: [bool; 2], video: u16) -> Vec<String> {
    let mut lines = vec!["m=audio PORT RTP/AVP 0".to_string()];
    lines.extend(mux[0].then(|| MUX.to_string()));
    lines.push(format!("m=video {video} RTP/AVP 96"));
    lines.extend(H264.map(String::from));
    lines.extend(mux[1].then(|| MUX.to_string()));
    lines
}

async fn optional(server: &Server) -> Client {
    let (client, _) = server
        .dtls_client(MediaEncryption::Optional, KeyExchange::Dtls)
        .await;
    client
}

/// How many reports come on `socket` in `time`. All else there must be RTP.
async fn reports_on(socket: &UdpSocket, time: Duration) -> usize {
    let mut buf = [0u8; 2048];
    let mut reports = 0;
    let until = tokio::time::Instant::now() + time;
    while let Ok(Ok((n, _))) = tokio::time::timeout_at(until, socket.recv_from(&mut buf)).await {
        assert!(n >= 8 && buf[0] >> 6 == 2, "{:?}", &buf[..n.min(8)]);
        reports += usize::from((192..=223).contains(&buf[1]));
    }
    reports
}

/// Whether the reports of a stream came on the port of its RTP: they must all be on one of the two.
async fn on_the_rtp_port(rtp: &UdpSocket, rtcp: &UdpSocket, time: Duration) -> bool {
    let (same, above) = tokio::join!(reports_on(rtp, time), reports_on(rtcp, time));
    assert!((same == 0) != (above == 0), "{same} and {above}");
    same > 0
}

fn above(to: SocketAddr) -> SocketAddr {
    SocketAddr::new(to.ip(), to.port() + 1)
}

/// The far end asks for a new picture and sends a report of its audio, each to the port that was
/// agreed. Where both share one, a report to the port above is nobody's.
async fn reports_go_where_the_answer_says(mux: [bool; 2]) {
    let (video, video_above) = pair().await;
    let port = video.local_addr().unwrap().port();
    let server = server_that(Some(Box::new(move |_: &str| (200, lines(mux, port)))), None).await;
    let client = optional(&server).await;
    let (progress, _kept) = mpsc::unbounded_channel();
    let options = CallOptions {
        duration: Duration::from_millis(3500),
        ..call_options()
    };
    let call = client.call_with_video(server.account(), options, camera(), progress);
    let far = async {
        let (_, audio_to) = next_on(&server.media).await;
        let (picture, video_to) = next_on(&video).await;
        for seq in 0..5 {
            let packet = audio_packet(seq, None);
            server.media.send_to(&packet, audio_to).await.unwrap();
        }
        let mut wanted = vec![0x81, 206, 0, 2, 9, 9, 9, 9];
        wanted.extend(&picture[8..12]);
        let streams = [
            (
                mux[0],
                &*server.media,
                &server.reports,
                audio_to,
                report_packet(None),
            ),
            (mux[1], &video, &video_above, video_to, wanted),
        ];
        for (muxed, rtp, rtcp, to, report) in streams {
            if muxed {
                rtp.send_to(&report, to).await.unwrap();
            }
            rtcp.send_to(&report, above(to)).await.unwrap();
        }
        let time = Duration::from_millis(3000);
        let (audio, pictures) = tokio::join!(
            on_the_rtp_port(&server.media, &server.reports, time),
            on_the_rtp_port(&video, &video_above, time),
        );
        assert_eq!([audio, pictures], mux);
    };
    let (report, ()) = tokio::join!(call, far);
    let report = report.unwrap();
    assert_eq!((report.stats.received, report.stats.rtcp_received), (5, 1));
    assert_eq!(report.video.unwrap().stats.pli_received, 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_plain_answer_with_rtcp_mux_puts_the_reports_on_the_rtp_port() {
    reports_go_where_the_answer_says([true, true]).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_plain_answer_without_rtcp_mux_keeps_a_port_each() {
    reports_go_where_the_answer_says([false, false]).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn each_line_has_an_rtcp_mux_of_its_own() {
    tokio::join!(
        reports_go_where_the_answer_says([true, false]),
        reports_go_where_the_answer_says([false, true]),
    );
}

/// Our hold and resume offer again what was agreed, and what is answered to them counts.
async fn after_a_hold_of_ours(still: bool) {
    let (video, video_above) = pair().await;
    let port = video.local_addr().unwrap().port();
    let mut mux = true;
    let answer = move |_: &str| (200, lines([std::mem::replace(&mut mux, still); 2], port));
    let server = server_that(Some(Box::new(answer)), None).await;
    let client = optional(&server).await;
    let (progress, _kept) = mpsc::unbounded_channel();
    let options = CallOptions {
        duration: Duration::from_millis(3800),
        hold_at: Some(Duration::from_millis(200)),
        hold_for: Duration::from_millis(200),
        ..call_options()
    };
    let call = client.call_with_video(server.account(), options, camera(), progress);
    let far = async {
        while server.requests(Method::Ack).len() < 3 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let time = Duration::from_millis(3000);
        let (audio, pictures) = tokio::join!(
            on_the_rtp_port(&server.media, &server.reports, time),
            on_the_rtp_port(&video, &video_above, time),
        );
        assert_eq!([audio, pictures], [still; 2]);
    };
    let (report, ()) = tokio::join!(call, far);
    assert_eq!(report.unwrap().holds, 1);
    let offers = server.requests(Method::Invite);
    let counts = offers.iter().map(|invite| {
        let offer = String::from_utf8_lossy(&invite.body).into_owned();
        let count = |what| offer.matches(what).count();
        [count(MUX), count("a=fingerprint"), count("a=setup")]
    });
    assert_eq!(
        counts.collect::<Vec<_>>(),
        [[2, 2, 2], [2, 0, 0], [2, 0, 0]]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_hold_of_ours_keeps_one_port_or_gives_it_up_as_answered() {
    tokio::join!(after_a_hold_of_ours(true), after_a_hold_of_ours(false));
}

/// We answer a plain offer without `a=rtcp-mux`, and from then on there is a port for each. The far
/// end's reports may then come from any port, as from behind a NAT.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reinvite_that_we_answer_without_rtcp_mux_ends_the_sharing() {
    let (video, video_above) = pair().await;
    let video_port = video.local_addr().unwrap().port();
    let answer = move |_: &str| (200, lines([true; 2], video_port));
    let server = server_that(Some(Box::new(answer)), None).await;
    let client = optional(&server).await;
    let port = server.media.local_addr().unwrap().port();
    let (progress, _kept) = mpsc::unbounded_channel();
    let options = CallOptions {
        duration: Duration::from_millis(3500),
        ..call_options()
    };
    let call = client.call_with_video(server.account(), options, camera(), progress);
    let far = async {
        let (_, audio_to) = next_on(&server.media).await;
        let (_, video_to) = next_on(&video).await;
        let report = report_packet(None);
        server.media.send_to(&report, audio_to).await.unwrap();
        video.send_to(&report, video_to).await.unwrap();
        // Time to take them, before the re-INVITE changes what they would be taken as.
        tokio::time::sleep(Duration::from_millis(300)).await;
        let ack = server.requests(Method::Ack).remove(0);
        let of = |name| ack.headers.get(name).unwrap().to_string();
        let send = |method, body: &str| {
            let bytes = request(server.port, method, 7, &of("From"), body);
            let bytes = String::from_utf8(bytes)
                .unwrap()
                .replace("<sip:1003@example.com>;tag=abc", &of("To"))
                .replace("invite-1@test", &of("Call-ID"));
            server.send.send(bytes.into_bytes()).unwrap();
        };
        let lines = lines([true; 2], video_port);
        let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
        let offer = description(port, &lines);
        send(Method::Invite, &offer.replace("o=- 5 5", "o=- 5 6"));
        let response = server.final_response_to(7).await;
        assert_eq!(response.status, 200);
        assert!(!String::from_utf8_lossy(&response.body).contains(MUX));
        send(Method::Ack, "");
        for to in [audio_to, video_to] {
            let elsewhere = UdpSocket::bind("127.0.0.1:0").await.unwrap();
            elsewhere.send_to(&report, above(to)).await.unwrap();
        }
        let time = Duration::from_millis(3000);
        let (audio, pictures) = tokio::join!(
            on_the_rtp_port(&server.media, &server.reports, time),
            on_the_rtp_port(&video, &video_above, time),
        );
        assert_eq!([audio, pictures], [false; 2]);
    };
    let (report, ()) = tokio::join!(call, far);
    let report = report.unwrap();
    assert_eq!(report.stats.rtcp_received, 2);
    assert_eq!(report.video.unwrap().stats.rtcp_received, 2);
}
