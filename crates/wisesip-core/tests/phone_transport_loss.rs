//! A phone whose stream connection to the registrar is lost: the listener ends with a
//! transport error, which is not a lost registration, and the phone says so (a network end for
//! the call, a failed registration with the transport's words) instead of `RegistrationLost`.

use bytes::Bytes;
use std::time::Duration;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};
use wisesip_core::{
    Account, AudioFeed, CallEnd, Client, Driver, Phone, PhoneConfig, PhoneEvent, PhoneMedia,
    TcpTransport, Transport, VideoFeed,
};
use wisesip_sip::{Headers, Response, SipMessage, parse};

const WAIT: Duration = Duration::from_secs(10);
const BLANK_LINE: &[u8] = b"\r\n\r\n";

async fn read_message(conn: &mut tokio::net::TcpStream, got: &mut Vec<u8>) -> SipMessage {
    let mut buf = vec![0u8; 8192];
    loop {
        if let Some(end) = got.windows(4).position(|w| w == BLANK_LINE).map(|i| i + 4) {
            let head = String::from_utf8_lossy(&got[..end]).to_string();
            let body_len = head
                .lines()
                .find_map(|l| l.strip_prefix("Content-Length:"))
                .and_then(|v| v.trim().parse::<usize>().ok())
                .unwrap_or(0);
            if got.len() >= end + body_len {
                let message = parse(&got[..end + body_len]).expect("a SIP message");
                got.drain(..end + body_len);
                return message;
            }
        }
        let n = conn.read(&mut buf).await.expect("read");
        assert!(n > 0, "closed by the phone");
        got.extend_from_slice(&buf[..n]);
    }
}

fn ok_to(req: &wisesip_sip::Request) -> SipMessage {
    let mut h = Headers::new();
    for name in ["Via", "From", "Call-ID", "CSeq"] {
        h.push(name, req.headers.get(name).unwrap());
    }
    h.push("To", format!("{};tag=reg", req.headers.get("To").unwrap()));
    h.push("Expires", "3600");
    h.push("Content-Length", "0");
    SipMessage::Response(Response {
        status: 200,
        reason: "OK".into(),
        headers: h,
        body: Bytes::new(),
    })
}

fn invite(port: u16) -> Vec<u8> {
    let sdp = "v=0\r\no=- 1 1 IN IP4 127.0.0.1\r\ns=-\r\nc=IN IP4 127.0.0.1\r\nt=0 0\r\n\
               m=audio 40000 RTP/AVP 0\r\na=rtpmap:0 PCMU/8000\r\n";
    format!(
        "INVITE sip:1001@127.0.0.1:{port};transport=tcp SIP/2.0\r\n\
         Via: SIP/2.0/TCP 127.0.0.1:5070;branch=z9hG4bKloss1\r\n\
         From: <sip:1003@127.0.0.1>;tag=caller1\r\nTo: <sip:1001@127.0.0.1>\r\n\
         Call-ID: loss1@test\r\nCSeq: 1 INVITE\r\nMax-Forwards: 70\r\n\
         Contact: <sip:1003@127.0.0.1:5070;transport=tcp>\r\n\
         Content-Type: application/sdp\r\nContent-Length: {}\r\n\r\n{sdp}",
        sdp.len()
    )
    .into_bytes()
}

async fn next(events: &mut tokio::sync::mpsc::UnboundedReceiver<PhoneEvent>) -> PhoneEvent {
    tokio::time::timeout(WAIT, events.recv())
        .await
        .expect("an event")
        .expect("the phone is still there")
}

/// The registrar rings the phone over the connection of its registration and then drops it.
#[tokio::test]
async fn a_lost_connection_while_a_call_rings_ends_it_as_network_and_does_not_report_a_lost_registration()
 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let registrar = tokio::spawn(async move {
        let (mut conn, _) = listener.accept().await.unwrap();
        let mut got = Vec::new();
        let SipMessage::Request(register) = read_message(&mut conn, &mut got).await else {
            panic!("not a request");
        };
        conn.write_all(&ok_to(&register).to_bytes()).await.unwrap();
        conn.write_all(&invite(port)).await.unwrap();
        // The phone rings: 100 and 180 come back.
        for _ in 0..2 {
            let SipMessage::Response(_) = read_message(&mut conn, &mut got).await else {
                panic!("not a response");
            };
        }
        // Dropped: the connection is gone.
    });
    let t = TcpTransport::connect(format!("127.0.0.1:{port}").parse().unwrap())
        .await
        .unwrap();
    let client = Client::new(Driver::start_tcp(t));
    let (_phone, mut events) = Phone::start(
        client,
        PhoneConfig {
            account: Account {
                outbound_proxy: None,
                user: "1001".into(),
                password: "secret".into(),
                domain: "127.0.0.1".into(),
                port,
                transport: Transport::Tcp,
            },
            media_timeout: wisesip_core::DEFAULT_MEDIA_TIMEOUT,
            answer_timeout: wisesip_core::DEFAULT_ANSWER_TIMEOUT,
            session_expires: None,
            message_types: wisesip_core::default_message_types(),
        },
        PhoneMedia {
            audio_feed: AudioFeed::new(),
            audio_tap: None,
            video_feed: VideoFeed::new(),
            video_tap: None,
        },
    );
    let mut told = Vec::new();
    while !matches!(told.last(), Some(PhoneEvent::Stopped)) {
        told.push(next(&mut events).await);
    }
    registrar.await.unwrap();
    let [
        PhoneEvent::Registered { .. },
        PhoneEvent::Incoming { .. },
        PhoneEvent::Ended { end, .. },
        PhoneEvent::RegistrationFailed {
            status: None,
            reason,
        },
        PhoneEvent::Stopped,
    ] = &told[..]
    else {
        panic!("{told:?}");
    };
    assert_eq!(*end, CallEnd::Network, "{told:?}");
    assert!(reason.contains("transport"), "{reason}");
}
