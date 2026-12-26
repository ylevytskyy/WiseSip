//! DTLS keys and ICE: the handshake waits for the way that ICE finds, and takes it.

mod scripted;

use scripted::far::{Far, Heard, Shake, ice_in};
use scripted::*;
use std::time::Duration;
use tokio::{net::UdpSocket, sync::mpsc};
use wisesip_core::{Ice, KeyExchange, MediaEncryption};
use wisesip_ice::Role;
use wisesip_sip::Method;

/// What came to an address that answers nothing, but ICE's own checks.
fn others_at(socket: &UdpSocket) -> u32 {
    let mut buf = [0u8; 2048];
    let mut others = 0;
    while let Ok((n, _)) = socket.try_recv_from(&mut buf) {
        others += u32::from(buf[..n][0] >= 4);
    }
    others
}

const DEAF: Duration = Duration::from_millis(600);

async fn our_call(shake: Shake) -> Heard {
    let far = Far {
        shake: Some(shake),
        deaf: Duration::ZERO..DEAF,
        ..Far::new(true).await
    };
    let lines = far.dtls_lines("farend");
    let server = server_that(Some(Box::new(move |_| (200, lines.clone()))), None).await;
    let (client, _) = server
        .dtls_client(MediaEncryption::Required, KeyExchange::Dtls)
        .await;
    let client = client.with_ice(Ice::On);
    let (progress, _steps) = mpsc::unbounded_channel();
    let options = wisesip_core::CallOptions {
        duration: Duration::from_millis(2500),
        ..call_options()
    };
    let script = async {
        server.answered_offer("audio").await;
        let offer = server.requests(Method::Invite).remove(0).body;
        let time = Duration::from_millis(2000);
        far.talk(Role::Controlled, ice_in(&offer), None, time).await
    };
    let (report, heard) = both(client.call(server.account(), options, progress), script).await;
    let report = report.unwrap();
    let stray = others_at(&server.media);
    assert_eq!(
        stray, 0,
        "sent to an address that ICE has not found: {heard:?}"
    );
    assert!(report.stats.received > 10, "{report:?} {heard:?}");
    assert!(heard.rtp > 10, "{heard:?}");
    heard
}

#[tokio::test]
async fn no_dtls_leaves_before_ice_has_a_way() {
    let heard = our_call(Shake::Server).await;
    assert_eq!(heard.early, 0, "before there was a pair: {heard:?}");
    assert_eq!(heard.shaken.unwrap().0, 1);
}

/// It may find its way before we find ours. Its hello is not said twice here.
#[tokio::test]
async fn a_hello_that_comes_before_our_way_is_answered_once_there_is_one() {
    let heard = our_call(Shake::Client { early: true }).await;
    let (n, after) = heard.shaken.unwrap();
    assert_eq!((heard.early, n), (0, 5));
    assert!(after >= DEAF, "{after:?}");
}

/// A server changed the address in our answer, so that the caller goes without ICE. It waits for our
/// hello and says nothing itself.
#[tokio::test]
async fn a_caller_that_got_our_answer_rewritten_gets_our_hello_where_it_says() {
    let far = Far {
        shake: Some(Shake::Server),
        ..Far::new(true).await
    };
    let lines = far.dtls_lines("farend");
    let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
    let server = server_that(None, Some(&lines)).await;
    let (client, _) = server
        .dtls_client(MediaEncryption::Required, KeyExchange::Dtls)
        .await;
    let (progress, _steps) = mpsc::unbounded_channel();
    let script = async {
        let ok = server.final_response().await;
        let to = ok.headers.get("To").unwrap().to_string();
        let ack = request(server.port, Method::Ack, 1, &to, "");
        server.send.send(ack).unwrap();
        let mut buf = [0u8; 2048];
        let hello = within(Duration::from_secs(5), async {
            loop {
                let (_, from) = server.media.recv_from(&mut buf).await.unwrap();
                if buf[0] == 22 {
                    return from;
                }
            }
        });
        let ours = ice_in(&ok.body).candidates[0].address;
        assert_eq!(hello.await, Some(ours));
        shake_as_server(&server.media).await
    };
    let client = client.with_ice(Ice::On);
    let (_, from) = listen_with(&server, client, progress, script).await;
    assert_eq!(from.ip().to_string(), "127.0.0.1");
}

/// Nothing of the far end's answers. Nothing else ends this call: there is no media timeout. It takes
/// the 40 s that ICE does to give up.
#[tokio::test]
async fn a_call_that_finds_no_way_has_no_keys() {
    let far = Far {
        shake: Some(Shake::Server),
        ..Far::new(true).await
    };
    let lines = far.dtls_lines("farend");
    let server = server_that(Some(Box::new(move |_| (200, lines.clone()))), None).await;
    let (client, _) = server
        .dtls_client(MediaEncryption::Required, KeyExchange::Dtls)
        .await;
    let options = wisesip_core::CallOptions {
        duration: Duration::from_secs(60),
        media_timeout: Duration::ZERO,
        ..call_options()
    };
    let (progress, _steps) = mpsc::unbounded_channel();
    let client = client.with_ice(Ice::On);
    let call = client.call(server.account(), options, progress);
    let report = within(Duration::from_secs(90), call).await;
    let report = report.expect("the call did not end").unwrap();
    assert_eq!(
        report.reason,
        wisesip_core::EndReason::NoMediaKeys,
        "{report:?}"
    );
    assert_eq!(report.stats.sent, 0, "{report:?}");
    assert_eq!(others_at(&server.media) + others_at(&far.rtp), 0);
}
