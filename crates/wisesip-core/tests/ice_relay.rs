//! The audio of a call through a TURN server: a real `Client`, a scripted far end, and a TURN server
//! of the test's own.

mod scripted;

use scripted::far::{Far, ice_in};
use scripted::relay::{PASSWORD, Relay};
use scripted::*;
use std::{
    net::SocketAddr,
    sync::{Arc, Mutex, atomic::Ordering},
    time::Duration,
};
use tokio::{net::UdpSocket, sync::mpsc};
use wisesip_core::{
    AudioFeed, CallEnd, CallError, CallOptions, CallProgress, Client, Ice, IceServers, KeyExchange,
    ListenProgress, MediaEncryption, Phone, PhoneConfig, PhoneEvent, PhoneMedia, TlsError,
    TlsErrorKind, TlsProvider, TlsStream, Transport, TurnServer, VideoFeed,
};
use wisesip_ice::{Role, turn::method::*};
use wisesip_sip::Method;

/// The messages that this thread has logged.
#[derive(Clone, Default)]
struct Log(Arc<Mutex<String>>);

impl Log {
    /// Until the guard goes.
    fn start() -> (Log, tracing::subscriber::DefaultGuard) {
        let log = Log::default();
        let guard = tracing::subscriber::set_default(log.clone());
        (log, guard)
    }

    fn text(&self) -> String {
        self.0.lock().unwrap().clone()
    }
}

impl tracing::field::Visit for Log {
    fn record_debug(&mut self, _: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        *self.0.lock().unwrap() += &format!("{value:?}\n");
    }
}

impl tracing::Subscriber for Log {
    fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
        true
    }
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, event: &tracing::Event<'_>) {
        event.record(&mut self.clone());
    }
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}

const PLAIN: [&str; 2] = ["m=audio PORT RTP/AVP 0", "a=sendrecv"];

async fn client(server: &Server, relay: &Relay, ice: Ice) -> Client {
    let client = server.client_with(MediaEncryption::Off).await.0;
    client.with_ice(ice).with_turn_server(relay.access())
}

/// A TLS provider that encrypts nothing, and says what the certificate was worth.
struct Certificate {
    wrong: Option<TlsErrorKind>,
    names: Mutex<Vec<String>>,
}

impl Certificate {
    fn good() -> Arc<Certificate> {
        Certificate::with(None)
    }

    fn with(wrong: Option<TlsErrorKind>) -> Arc<Certificate> {
        let names = Mutex::default();
        Arc::new(Certificate { wrong, names })
    }
}

impl TlsProvider for Certificate {
    fn connect(
        &self,
        server_name: &str,
        tcp: tokio::net::TcpStream,
    ) -> wisesip_core::tls::TlsConnecting {
        self.names.lock().unwrap().push(server_name.to_string());
        let wrong = self.wrong;
        Box::pin(async move {
            match wrong {
                Some(kind) => Err(TlsError {
                    kind,
                    detail: String::new(),
                }),
                None => Ok(Box::new(tcp) as Box<dyn TlsStream>),
            }
        })
    }
}

fn text(body: &[u8]) -> String {
    String::from_utf8(body.to_vec()).unwrap()
}

/// The relay's addresses in a description, RTP first.
fn relayed(description: &[u8]) -> Vec<SocketAddr> {
    let description = text(description);
    let lines = description.lines().filter(|l| l.contains("typ relay"));
    lines
        .map(|l| {
            let fields: Vec<&str> = l.split(' ').collect();
            format!("{}:{}", fields[4], fields[5]).parse().unwrap()
        })
        .collect()
}

/// Everything in the description that is an address is the relay's.
fn names_only_the_relay(description: &[u8], components: usize) {
    let relayed = relayed(description);
    assert_eq!(relayed.len(), components);
    let description = text(description);
    assert_eq!(description.matches("a=candidate").count(), components);
    assert_eq!(port_of(&description, "audio"), relayed[0].port());
    for line in description.lines().filter(|l| l.contains("typ")) {
        assert!(line.ends_with("typ relay raddr 0.0.0.0 rport 9"), "{line}");
    }
    if components == 2 {
        let rtcp = format!("a=rtcp:{}\r\n", relayed[1].port());
        assert!(description.contains(&rtcp), "{description}");
    }
}

fn lasting(seconds: u64) -> CallOptions {
    CallOptions {
        duration: Duration::from_secs(seconds),
        ..call_options()
    }
}

/// A call we make to a far end with ICE that only the relay reaches; long enough for a report.
async fn relayed_call(ice: Ice, muxed: bool) {
    relayed_call_over(Transport::Udp, ice, muxed).await;
}

async fn relayed_call_over(transport: Transport, ice: Ice, muxed: bool) {
    let mut far = Far::new(muxed).await;
    let lines = far.lines("farend", true);
    let server = server_that(Some(Box::new(move |_| (200, lines.clone()))), None).await;
    let relay = Relay::over(transport).await;
    let tls = Certificate::good();
    let client = client(&server, &relay, ice)
        .await
        .with_turn_tls(tls.clone());
    let (progress, mut steps) = mpsc::unbounded_channel();
    let script = async {
        server.answered_offer("audio").await;
        let offer = server.requests(Method::Invite).remove(0).body;
        far.hears_only = relayed(&offer);
        assert_eq!(far.hears_only.len(), 2, "{}", text(&offer));
        let time = Duration::from_millis(6500);
        let heard = far.talk(Role::Controlled, ice_in(&offer), None, time).await;
        (offer, heard)
    };
    let (report, (offer, heard)) =
        both(client.call(server.account(), lasting(7), progress), script).await;
    let report = report.unwrap();
    assert!(heard.rtp > 100 && heard.rtcp > 0, "{heard:?}");
    assert!(report.stats.received > 100, "{report:?}");
    let mut pairs = Vec::new();
    while let Ok(step) = steps.try_recv() {
        if let CallProgress::IceConnected(pair) = step {
            pairs.push(pair);
        }
    }
    assert_eq!(pairs.last().unwrap().remote, far.rtp.local_addr().unwrap());
    relay.gives_back(2).await;
    assert!(relay.count(CHANNEL_BIND) >= if muxed { 1 } else { 2 });
    match ice {
        Ice::RelayOnly => {
            names_only_the_relay(&offer, 2);
            assert_eq!(heard.blocked, 0, "something went past the relay");
        }
        _ => {
            let port = port_of(&text(&offer), "audio");
            assert_ne!(port, far.hears_only[0].port(), "the relay is no default");
            assert!(heard.blocked > 0, "nobody tried the direct way");
        }
    }
    let streams = if transport == Transport::Udp { 0 } else { 2 };
    assert_eq!(relay.connections(), streams);
    let names = if transport == Transport::Tls { 2 } else { 0 };
    assert_eq!(*tls.names.lock().unwrap(), vec!["127.0.0.1"; names]);
}

#[tokio::test]
async fn audio_goes_through_the_relay_when_nothing_direct_does() {
    relayed_call(Ice::On, true).await;
}

#[tokio::test]
async fn rtcp_on_its_own_port_goes_through_the_relay_too() {
    relayed_call(Ice::On, false).await;
}

#[tokio::test]
async fn relay_only_names_the_relay_and_uses_nothing_else() {
    relayed_call(Ice::RelayOnly, true).await;
}

#[tokio::test]
async fn relay_only_has_rtcp_on_its_own_port() {
    relayed_call(Ice::RelayOnly, false).await;
}

/// The direct way is there, so the audio takes it.
#[tokio::test]
async fn a_direct_way_is_preferred() {
    let far = Far::new(true).await;
    let lines = far.lines("farend", true);
    let server = server_that(Some(Box::new(move |_| (200, lines.clone()))), None).await;
    let relay = Relay::new().await;
    let client = client(&server, &relay, Ice::On).await;
    let (progress, _steps) = mpsc::unbounded_channel();
    let script = async {
        server.answered_offer("audio").await;
        let offer = server.requests(Method::Invite).remove(0).body;
        let time = Duration::from_millis(1500);
        far.talk(Role::Controlled, ice_in(&offer), None, time).await;
        relay.count(CHANNEL_BIND)
    };
    let (report, bound) = both(client.call(server.account(), lasting(2), progress), script).await;
    assert!(report.unwrap().stats.received > 10);
    assert_eq!(bound, 0, "the relay carried audio");
    relay.gives_back(2).await;
}

/// Talk to the client at `to` like a phone without ICE, for a second: how much audio came, and all
/// of it from `to`.
async fn plain_talk(media: &UdpSocket, to: SocketAddr) -> u32 {
    let (mut buf, mut heard) = ([0u8; 2048], 0);
    for sequence in 0..100 {
        media
            .send_to(&audio_packet(sequence, None), to)
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(10)).await;
        while let Ok((n, from)) = media.try_recv_from(&mut buf) {
            assert!(n > 12 && buf[0] >= 0x80, "{:?}", &buf[..n]);
            assert_eq!(from, to, "past the relay");
            heard += 1;
        }
    }
    heard
}

#[tokio::test]
async fn relay_only_reaches_a_far_end_without_ice() {
    for transport in [Transport::Udp, Transport::Tcp] {
        reaches_a_far_end_without_ice(transport).await;
    }
}

async fn reaches_a_far_end_without_ice(transport: Transport) {
    let server = server(Some(&PLAIN), None).await;
    let relay = Relay::over(transport).await;
    let client = client(&server, &relay, Ice::RelayOnly).await;
    let (progress, _steps) = mpsc::unbounded_channel();
    let stranger = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let script = async {
        server.answered_offer("audio").await;
        let offer = server.requests(Method::Invite).remove(0).body;
        names_only_the_relay(&offer, 2);
        if transport == Transport::Udp {
            for port in relay.clients() {
                let datagram = audio_packet(1, None);
                stranger.send_to(&datagram, port).await.unwrap();
            }
        }
        plain_talk(&server.media, relayed(&offer)[0]).await
    };
    let (report, heard) = both(client.call(server.account(), lasting(2), progress), script).await;
    let report = report.unwrap();
    assert!(
        heard > 20 && report.stats.received > 50,
        "{heard} {report:?}"
    );
    let strays = if transport == Transport::Udp { 2 } else { 0 };
    assert_eq!(report.rtp_foreign, strays, "past the relay: {report:?}");
    relay.gives_back(2).await;
}

#[tokio::test]
async fn relay_only_answers_a_far_end_without_ice() {
    let (server, relay) = (server(None, Some(&PLAIN)).await, Relay::new().await);
    let client = client(&server, &relay, Ice::RelayOnly).await;
    let (progress, _steps) = mpsc::unbounded_channel();
    let script = async {
        let ok = server.final_response().await;
        let answer = text(&ok.body);
        assert!(!answer.contains("candidate"), "{answer}");
        let to = SocketAddr::from(([127, 0, 0, 1], port_of(&answer, "audio")));
        assert!(!relay.clients().contains(&to), "our own address: {answer}");
        assert!(plain_talk(&server.media, to).await > 20);
    };
    listen_with(&server, client, progress, script).await;
    relay.gives_back(2).await;
}

#[tokio::test]
async fn relay_only_answers_with_the_relay_alone() {
    let mut far = Far::new(true).await;
    let lines = far.lines("farend", true);
    let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
    let (server, relay) = (server(None, Some(&lines)).await, Relay::new().await);
    let client = client(&server, &relay, Ice::RelayOnly).await;
    let (progress, _steps) = mpsc::unbounded_channel();
    let script = async {
        let ok = server.final_response().await;
        let to = ok.headers.get("To").unwrap();
        let ack = request(server.port, Method::Ack, 1, to, "");
        server.send.send(ack).unwrap();
        names_only_the_relay(&ok.body, 1);
        far.hears_only = relayed(&ok.body);
        let time = Duration::from_millis(900);
        let heard = far
            .talk(Role::Controlling, ice_in(&ok.body), None, time)
            .await;
        assert!(heard.rtp > 10 && heard.blocked == 0, "{heard:?}");
    };
    listen_with(&server, client, progress, script).await;
    relay.gives_back(2).await;
}

/// Not one call goes out past a relay that is not there: not without a server, with a silent one, or
/// with a wrong password.
#[tokio::test]
async fn relay_only_makes_no_call_without_a_relay() {
    let relay = Relay::new().await;
    let silent = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let mut wrong = relay.access();
    wrong.password = "another-word".into();
    let mut nobody = relay.access();
    nobody.port = silent.local_addr().unwrap().port();
    for turn in [vec![], vec![nobody], vec![wrong]] {
        let server = server(Some(&PLAIN), None).await;
        let client = client(&server, &relay, Ice::RelayOnly).await;
        client.set_ice_servers(IceServers { stun: None, turn });
        let (progress, _steps) = mpsc::unbounded_channel();
        let call = client.call(server.account(), call_options(), progress);
        let error = to_its_end(call).await.unwrap_err();
        assert!(matches!(error, CallError::Relay(_)), "{error:?}");
        assert!(!format!("{error} {error:?}").contains("-word"));
        assert!(server.requests(Method::Invite).is_empty());
    }
    assert_eq!(relay.allocations(), (0, 0));
}

#[tokio::test]
async fn relay_only_takes_no_call_without_a_relay() {
    let server = server(None, Some(&PLAIN)).await;
    let client = server.client_with(MediaEncryption::Off).await.0;
    let client = client.with_ice(Ice::RelayOnly);
    let (progress, mut steps) = mpsc::unbounded_channel();
    let refusal = listen_with(&server, client, progress, server.final_response()).await;
    assert_eq!(refusal.status, 480);
    let refused = std::iter::from_fn(|| steps.try_recv().ok())
        .any(|step| matches!(step, ListenProgress::Rejected { status: 480, .. }));
    assert!(refused);
}

/// Neither can use the relay yet, and must not go without it.
#[tokio::test]
async fn relay_only_has_no_video_and_no_dtls() {
    let relay = Relay::new().await;
    for dtls in [false, true] {
        let server = server(Some(&PLAIN), None).await;
        let client = match dtls {
            true => {
                let (required, dtls) = (MediaEncryption::Required, KeyExchange::Dtls);
                server.dtls_client(required, dtls).await.0
            }
            false => server.client_with(MediaEncryption::Off).await.0,
        };
        let client = client
            .with_ice(Ice::RelayOnly)
            .with_turn_server(relay.access());
        let video = if dtls { Default::default() } else { camera() };
        let (progress, _steps) = mpsc::unbounded_channel();
        let call = client.call_with_video(server.account(), call_options(), video, progress);
        let error = to_its_end(call).await.unwrap_err();
        assert!(matches!(error, CallError::Relay(_)), "{error:?}");
        assert!(server.requests(Method::Invite).is_empty());
    }

    let video = [&PLAIN[..], &["m=video PORT RTP/AVP 96", H264[0], H264[1]]].concat();
    let server = server(None, Some(&video)).await;
    let client = client(&server, &relay, Ice::RelayOnly).await;
    let (progress, _steps) = mpsc::unbounded_channel();
    let ok = listen_with(&server, client, progress, server.final_response()).await;
    assert_eq!(ok.status, 200);
    assert_eq!(port_of(&text(&ok.body), "video"), 0);
    relay.gives_back(2).await;

    let mut lines = vec!["m=audio PORT UDP/TLS/RTP/SAVP 0".to_string()];
    lines.extend(dtls_lines("actpass", THEIR_PRINT));
    let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
    let server = self::server(None, Some(&lines)).await;
    let (required, dtls) = (MediaEncryption::Required, KeyExchange::Dtls);
    let client = server.dtls_client(required, dtls).await.0;
    let client = client
        .with_ice(Ice::RelayOnly)
        .with_turn_server(relay.access());
    let (progress, _steps) = mpsc::unbounded_channel();
    let refusal = listen_with(&server, client, progress, server.final_response()).await;
    assert_eq!(refusal.status, 488);
}

/// A far end without ICE is not told of the relay, and what we got is given back at once.
#[tokio::test]
async fn a_far_end_without_ice_does_not_get_the_relay() {
    let (server, relay) = (server(None, Some(&PLAIN)).await, Relay::new().await);
    let client = client(&server, &relay, Ice::On).await;
    let (progress, _steps) = mpsc::unbounded_channel();
    let script = async {
        let ok = server.final_response().await;
        assert!(!text(&ok.body).contains("candidate"));
        let to = ok.headers.get("To").unwrap();
        let ack = request(server.port, Method::Ack, 1, to, "");
        server.send.send(ack).unwrap();
        let (_, from) = next_on(&server.media).await;
        assert!(relay.clients().contains(&from) || relay.allocations().1 > 0);
        assert_eq!(port_of(&text(&ok.body), "audio"), from.port());
        relay.gives_back(2).await;
    };
    listen_with(&server, client, progress, script).await;
    assert_eq!(relay.passed(), 0);
}

/// A far end may send as soon as it answers, and its audio may overtake the answer.
#[tokio::test]
async fn audio_that_overtakes_the_answer_is_played() {
    let early = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let port = early.local_addr().unwrap().port();
    let answer: Answer = Box::new(move |invite| {
        let to = port_of(invite, "audio");
        for sequence in 1..=5 {
            let packet = audio_packet(sequence, None);
            early.send_to(&packet, ("127.0.0.1", to)).unwrap();
        }
        let line = PLAIN[0].replace("PORT", &port.to_string());
        (200, vec![line])
    });
    let (server, relay) = (server_that(Some(answer), None).await, Relay::new().await);
    let client = client(&server, &relay, Ice::On).await;
    let (progress, _steps) = mpsc::unbounded_channel();
    let call = client.call(server.account(), call_options(), progress);
    let report = to_its_end(call).await.unwrap();
    assert_eq!(report.stats.received, 5, "{report:?}");
}

/// Where a STUN server is there to tell the public address, nobody asks for a relay in vain.
#[tokio::test]
async fn a_far_end_without_ice_costs_no_relay() {
    let (server, relay) = (server(None, Some(&PLAIN)).await, Relay::new().await);
    let silent = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let port = silent.local_addr().unwrap().port();
    let client = client(&server, &relay, Ice::On).await;
    let client = client.with_stun_server("127.0.0.1", port);
    let (progress, _steps) = mpsc::unbounded_channel();
    let ok = listen_with(&server, client, progress, server.final_response()).await;
    assert_eq!(ok.status, 200);
    assert_eq!(relay.datagrams(), 0);
}

/// A call that is refused, and one whose caller gives up before there is an answer.
#[tokio::test]
async fn a_call_that_does_not_come_about_gives_the_relay_back() {
    for refused in [true, false] {
        let answer: Answer = Box::new(|_| (486, Vec::new()));
        let (server, relay) = (server_that(Some(answer), None).await, Relay::new().await);
        if !refused {
            server.waits.store(0, Ordering::Relaxed);
        }
        let client = client(&server, &relay, Ice::On).await;
        let (progress, _steps) = mpsc::unbounded_channel();
        let options = CallOptions {
            cancel_after: (!refused).then_some(Duration::from_millis(300)),
            ..call_options()
        };
        let call = client.call(server.account(), options, progress);
        let ended = within(Duration::from_secs(1), call).await;
        assert!(!matches!(ended, Some(Ok(_))));
        relay.gives_back(2).await;
    }
}

type Events = mpsc::UnboundedReceiver<PhoneEvent>;

fn phone(server: &Server, client: Client) -> (wisesip_core::PhoneHandle, Events) {
    let config = PhoneConfig {
        account: server.account(),
        media_timeout: Duration::ZERO,
        answer_timeout: wisesip_core::DEFAULT_ANSWER_TIMEOUT,
        session_expires: None,
        message_types: wisesip_core::default_message_types(),
    };
    let media = PhoneMedia {
        audio_feed: AudioFeed::new(),
        audio_tap: None,
        video_feed: VideoFeed::new(),
        video_tap: None,
    };
    Phone::start(client, config, media)
}

async fn until_event<T>(events: &mut Events, wanted: impl Fn(PhoneEvent) -> Option<T>) -> T {
    let come = async {
        loop {
            if let Some(found) = wanted(events.recv().await.expect("the phone has stopped")) {
                return found;
            }
        }
    };
    let come = within(Duration::from_secs(10), come).await;
    come.expect("the event did not come")
}

/// The allocations of this server last 4 s, and the phone rings for longer.
#[tokio::test]
async fn the_relay_is_kept_while_the_phone_rings() {
    kept_while_the_phone_rings(Transport::Udp).await;
}

#[tokio::test]
async fn the_relay_is_kept_over_a_connection_while_the_phone_rings() {
    kept_while_the_phone_rings(Transport::Tcp).await;
}

async fn kept_while_the_phone_rings(transport: Transport) {
    let mut far = Far::new(true).await;
    let lines = far.lines("farend", true);
    let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
    let server = server(None, Some(&lines)).await;
    let relay = Relay::over(transport).await;
    relay.lifetime.store(4, Ordering::Relaxed);
    let client = client(&server, &relay, Ice::RelayOnly).await;
    let (phone, mut events) = phone(&server, client);
    let call = until_event(&mut events, |event| match event {
        PhoneEvent::Incoming { call, .. } => Some(call),
        _ => None,
    })
    .await;
    tokio::time::sleep(Duration::from_millis(5000)).await;
    assert!(relay.count(REFRESH) >= 4, "{}", relay.count(REFRESH));
    phone.answer(call, false).unwrap();
    let ok = server.final_response().await;
    let ack = request(
        server.port,
        Method::Ack,
        1,
        ok.headers.get("To").unwrap(),
        "",
    );
    server.send.send(ack).unwrap();
    far.hears_only = relayed(&ok.body);
    let time = Duration::from_secs(1);
    let heard = far
        .talk(Role::Controlling, ice_in(&ok.body), None, time)
        .await;
    assert!(heard.rtp > 10, "{heard:?}");
    let told = phone.snapshot(call).await.unwrap();
    assert!(told.audio_rtp_sent >= heard.rtp.into(), "{told:?}");
    phone.stop();
    until_event(&mut events, |e| {
        matches!(e, PhoneEvent::Stopped).then_some(())
    })
    .await;
    assert_eq!(
        relay.allocations(),
        (2, 2),
        "stopped before it gave them back"
    );
}

/// The router in front of the phone must not forget the way back from the relay either.
#[tokio::test]
async fn the_way_to_the_relay_is_kept_while_the_phone_rings() {
    let lines = Far::new(true).await.lines("farend", true);
    let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
    let (server, relay) = (server(None, Some(&lines)).await, Relay::new().await);
    let client = client(&server, &relay, Ice::On).await;
    let (_phone, mut events) = phone(&server, client);
    until_event(&mut events, |event| {
        matches!(event, PhoneEvent::Incoming { .. }).then_some(())
    })
    .await;
    assert_eq!(relay.kept_alive(), 0);
    tokio::time::sleep(Duration::from_millis(17_000)).await;
    assert_eq!(relay.kept_alive(), 2);
}

/// The app is told that the relay was missing, not that somebody declined.
#[tokio::test]
async fn a_phone_says_that_a_call_had_no_relay() {
    let server = server(None, Some(&PLAIN)).await;
    let client = server.client_with(MediaEncryption::Off).await.0;
    let (_phone, mut events) = phone(&server, client.with_ice(Ice::RelayOnly));
    let ended = until_event(&mut events, |event| match event {
        PhoneEvent::Ended {
            end,
            status,
            reason,
            ..
        } => Some((end, status, reason)),
        _ => None,
    })
    .await;
    assert_eq!((ended.0, ended.1), (CallEnd::Media, Some(480)));
    assert!(ended.2.contains("relay"), "{}", ended.2);
}

/// The call that rings keeps what it has; the next one goes by the new server.
#[tokio::test]
async fn the_servers_are_replaced_while_the_phone_runs() {
    let far = Far::new(true).await;
    let lines = far.lines("farend", true);
    let taken = lines.clone();
    let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
    let answer: Answer = Box::new(move |_| (200, taken.clone()));
    let server = server_that(Some(answer), Some(&lines)).await;
    let (old, new) = (Relay::new().await, Relay::new().await);
    let client = client(&server, &old, Ice::On).await;
    let (phone, mut events) = phone(&server, client);
    let call = until_event(&mut events, |event| match event {
        PhoneEvent::Incoming { call, .. } => Some(call),
        _ => None,
    })
    .await;
    let settled = within(Duration::from_secs(2), async {
        while old.allocations().0 < 2 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    });
    settled.await.expect("no relay");
    let turn = vec![new.access()];
    phone
        .set_ice_servers(IceServers { stun: None, turn })
        .unwrap();
    assert_eq!(old.allocations(), (2, 0));
    phone.decline(call).unwrap();
    old.gives_back(2).await;
    assert_eq!(new.datagrams(), 0);
    phone.dial("1003", false).unwrap();
    server.answered_offer("audio").await;
    assert_eq!((old.allocations().0, new.allocations().0), (2, 2));
    phone.stop();
    until_event(&mut events, |e| {
        matches!(e, PhoneEvent::Stopped).then_some(())
    })
    .await;
    new.gives_back(2).await;
}

#[tokio::test]
async fn debug_output_has_no_password() {
    let (server, relay) = (server(Some(&PLAIN), None).await, Relay::new().await);
    let client = client(&server, &relay, Ice::On).await;
    let servers = IceServers {
        stun: None,
        turn: vec![relay.access()],
    };
    let output = format!("{client:?} {servers:?}");
    assert!(
        output.contains("anna") && !output.contains(PASSWORD),
        "{output}"
    );
}

/// A silent STUN server costs its second, but not the relay.
#[tokio::test]
async fn a_silent_stun_server_does_not_cost_the_relay() {
    let (server, relay) = (server(Some(&PLAIN), None).await, Relay::new().await);
    let silent = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let port = silent.local_addr().unwrap().port();
    let client = client(&server, &relay, Ice::On).await;
    let client = client.with_stun_server("127.0.0.1", port);
    let (progress, _steps) = mpsc::unbounded_channel();
    let call = client.call(server.account(), call_options(), progress);
    to_its_end(call).await.unwrap();
    let offer = server.requests(Method::Invite).remove(0).body;
    assert_eq!(relayed(&offer).len(), 2);
    relay.gives_back(2).await;
}

/// A hold and a resume say what the first offer said, and the audio stays on the relay, with ICE and
/// without.
#[tokio::test]
async fn relay_only_holds_and_resumes_on_the_relay() {
    for with_ice in [true, false] {
        let mut far = Far::new(true).await;
        let lines = match with_ice {
            true => far.lines("farend", true),
            false => PLAIN.map(String::from).to_vec(),
        };
        let answer: Answer = Box::new(move |offer| {
            let mut lines = lines.clone();
            if offer.contains("a=sendonly") {
                lines.retain(|l| l != "a=sendrecv");
                lines.push("a=recvonly".to_string());
            }
            (200, lines)
        });
        let server = server_that(Some(answer), None).await;
        let relay = Relay::new().await;
        let client = client(&server, &relay, Ice::RelayOnly).await;
        let (progress, _steps) = mpsc::unbounded_channel();
        let options = CallOptions {
            hold_at: Some(Duration::from_millis(1500)),
            hold_for: Duration::from_millis(300),
            ..lasting(4)
        };
        let script = async {
            server.answered_offer("audio").await;
            let first = server.requests(Method::Invite).remove(0).body;
            far.hears_only = relayed(&first);
            if with_ice {
                let time = Duration::from_millis(1000);
                let heard = far.talk(Role::Controlled, ice_in(&first), None, time).await;
                assert!(heard.rtp > 10, "{heard:?}");
            }
            while server.requests(Method::Invite).len() < 3 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            server.answered_offer("audio").await;
            let media = if with_ice { &far.rtp } else { &*server.media };
            let mut buf = [0u8; 2048];
            while media.try_recv_from(&mut buf).is_ok() {}
            let mut heard = 0;
            while heard < 10 {
                let (datagram, from) = next_on(media).await;
                assert!(far.hears_only.contains(&from), "past the relay");
                heard += u32::from(datagram[0] >= 0x80);
            }
            far.hears_only.clone()
        };
        let (report, ours) = both(client.call(server.account(), options, progress), script).await;
        assert_eq!(report.unwrap().holds, 1);
        let offers = server.requests(Method::Invite);
        assert_eq!(offers.len(), 3);
        for offer in &offers[..] {
            assert_eq!(port_of(&text(&offer.body), "audio"), ours[0].port());
            assert!(!text(&offer.body).contains("typ host"));
        }
        relay.gives_back(2).await;
    }
}

#[tokio::test]
async fn audio_goes_through_a_relay_over_tcp() {
    relayed_call_over(Transport::Tcp, Ice::On, true).await;
}

#[tokio::test]
async fn audio_goes_through_a_relay_over_tls_with_rtcp_on_its_own_port() {
    relayed_call_over(Transport::Tls, Ice::On, false).await;
}

#[tokio::test]
async fn relay_only_uses_nothing_but_the_connection() {
    relayed_call_over(Transport::Tls, Ice::RelayOnly, true).await;
}

/// A call to a far end without ICE, with these servers: how long it took to send the offer, and it.
async fn offer_with(turn: Vec<TurnServer>, ice: Ice) -> (Duration, String) {
    let server = server(Some(&PLAIN), None).await;
    let client = server.client_with(MediaEncryption::Off).await.0;
    let client = client.with_ice(ice).with_turn_tls(Certificate::good());
    client.set_ice_servers(IceServers { stun: None, turn });
    let (progress, _steps) = mpsc::unbounded_channel();
    let start = std::time::Instant::now();
    let script = async {
        server.answered_offer("audio").await;
        start.elapsed()
    };
    let call = client.call(server.account(), call_options(), progress);
    let (report, took) = both(call, script).await;
    report.unwrap();
    client.settled().await;
    let offer = server.requests(Method::Invite).remove(0).body;
    (took, text(&offer))
}

#[tokio::test]
async fn nobody_is_connected_to_while_udp_answers() {
    let (udp, tcp) = (Relay::new().await, Relay::over(Transport::Tcp).await);
    // The order in which they are given says nothing.
    let (_, offer) = offer_with(vec![tcp.access(), udp.access()], Ice::On).await;
    assert_eq!(relayed(offer.as_bytes()).len(), 2);
    udp.gives_back(2).await;
    assert_eq!(tcp.connections(), 0);

    // It answers, each time after a little, and that is why it takes longer than the head start.
    udp.delay.store(130, Ordering::Relaxed);
    let (took, offer) = offer_with(vec![tcp.access(), udp.access()], Ice::On).await;
    assert!(took > Duration::from_millis(250), "{took:?}");
    assert_eq!(relayed(offer.as_bytes()).len(), 2);
    udp.gives_back(4).await;
    assert_eq!(tcp.connections(), 0);
}

#[tokio::test]
async fn a_connection_is_made_when_udp_is_silent() {
    let silent = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let tcp = Relay::over(Transport::Tcp).await;
    let mut udp = tcp.access();
    (udp.transport, udp.port) = (Transport::Udp, silent.local_addr().unwrap().port());
    let (took, offer) = offer_with(vec![udp, tcp.access()], Ice::On).await;
    assert_eq!(relayed(offer.as_bytes()).len(), 2);
    assert!(took >= Duration::from_millis(200), "{took:?}");
    assert!(took < Duration::from_millis(700), "{took:?}");
    tcp.gives_back(2).await;
    assert_eq!(tcp.connections(), 2);
}

/// A server that has said no over UDP is not waited for.
#[tokio::test]
async fn a_connection_is_made_at_once_when_udp_has_failed() {
    let (udp, tcp) = (Relay::new().await, Relay::over(Transport::Tcp).await);
    let mut wrong = udp.access();
    wrong.password = "another-word".into();
    for turn in [vec![wrong, tcp.access()], vec![tcp.access()]] {
        // One of them can be slow because the machine is busy.
        let mut fastest = Duration::MAX;
        for _ in 0..3 {
            let (took, offer) = offer_with(turn.clone(), Ice::On).await;
            assert_eq!(relayed(offer.as_bytes()).len(), 2);
            fastest = fastest.min(took);
        }
        assert!(fastest < Duration::from_millis(190), "{fastest:?}");
    }
    tcp.gives_back(12).await;
}

/// Of two that both give a relay the call has one, and the other gets its own back at once.
#[tokio::test]
async fn the_relay_that_comes_second_is_given_back() {
    let (udp, tcp) = (Relay::new().await, Relay::over(Transport::Tcp).await);
    // The head start is over at 200 ms. UDP has its relay at 600; the other is asked for with the
    // password at 450, and there at 700.
    udp.delay.store(300, Ordering::Relaxed);
    tcp.delay.store(250, Ordering::Relaxed);
    let server = server(Some(&PLAIN), None).await;
    let client = client(&server, &udp, Ice::RelayOnly).await;
    let client = client.with_turn_server(tcp.access());
    let (progress, _steps) = mpsc::unbounded_channel();
    let script = async {
        server.answered_offer("audio").await;
        let offer = server.requests(Method::Invite).remove(0).body;
        assert_eq!(relayed(&offer).len(), 2);
        assert_eq!(udp.allocations(), (2, 0));
        tcp.gives_back(2).await;
        assert_eq!(udp.allocations(), (2, 0));
    };
    let (report, ()) = both(client.call(server.account(), lasting(4), progress), script).await;
    report.unwrap();
    udp.gives_back(2).await;
}

/// Without a certificate that counts, the server gets nothing: no name, no password, no request.
#[tokio::test]
async fn a_server_with_a_wrong_certificate_gets_nothing() {
    use TlsErrorKind::*;
    for (wrong, why) in [
        (Some(UnknownIssuer), "comes from an unknown issuer"),
        (Some(WrongName), "is for another name"),
        (None, "the app has no TLS for it"),
    ] {
        let (log, _logging) = Log::start();
        let relay = Relay::over(Transport::Tls).await;
        let server = server(Some(&PLAIN), None).await;
        let client = client(&server, &relay, Ice::RelayOnly).await;
        let client = match wrong {
            Some(_) => client.with_turn_tls(Certificate::with(wrong)),
            // An app that has not said what makes TLS connections.
            None => client,
        };
        let (progress, _steps) = mpsc::unbounded_channel();
        let call = client.call(server.account(), call_options(), progress);
        let error = to_its_end(call).await.unwrap_err();
        assert!(matches!(error, CallError::Relay(_)), "{error:?}");
        assert!(server.requests(Method::Invite).is_empty());
        // One for each socket at most: the first that is refused ends the other.
        let most = if wrong.is_some() { 2 } else { 0 };
        assert!(relay.connections() <= most, "{}", relay.connections());
        assert_eq!((relay.datagrams(), relay.allocations()), (0, (0, 0)));
        let log = log.text();
        assert!(log.contains("no relay for this call: "), "{log}");
        assert!(log.contains(why) && !log.contains(PASSWORD), "{log}");
    }
}

/// What the server sees of a connection is no address for audio, and a connection needs no packets
/// that keep it.
#[tokio::test]
async fn the_address_of_a_connection_is_not_offered() {
    let tcp = Relay::over(Transport::Tcp).await;
    let (_, offer) = offer_with(vec![tcp.access()], Ice::On).await;
    assert_eq!(relayed(offer.as_bytes()).len(), 2);
    assert!(!offer.contains("srflx"), "{offer}");
    let host = offer.lines().find(|l| l.contains("typ host")).unwrap();
    let port = port_of(&offer, "audio");
    assert!(host.contains(&format!(" {port} typ host")), "{offer}");

    // A far end without ICE is not told of the relay, and there is nothing else to ask this one.
    let server = server(None, Some(&PLAIN)).await;
    let client = client(&server, &tcp, Ice::On).await;
    let (progress, _steps) = mpsc::unbounded_channel();
    let before = tcp.connections();
    let ok = listen_with(&server, client, progress, server.final_response()).await;
    assert_eq!((ok.status, tcp.connections()), (200, before));
}

/// The connections end in the middle of the call. With a direct way nobody hears of it, and without
/// one the call goes on in silence.
#[tokio::test]
async fn a_lost_connection_does_not_end_the_call() {
    for direct in [true, false] {
        let (log, _logging) = Log::start();
        let mut far = Far::new(true).await;
        let lines = far.lines("farend", true);
        let server = server_that(Some(Box::new(move |_| (200, lines.clone()))), None).await;
        let relay = Relay::over(Transport::Tcp).await;
        let client = client(&server, &relay, Ice::On).await;
        let (progress, _steps) = mpsc::unbounded_channel();
        let script = async {
            server.answered_offer("audio").await;
            let offer = server.requests(Method::Invite).remove(0).body;
            if !direct {
                far.hears_only = relayed(&offer);
            }
            let time = Duration::from_millis(1500);
            let ice = ice_in(&offer);
            let before = far.talk(Role::Controlled, ice.clone(), None, time).await;
            assert_eq!(relay.open_connections(), 1, "RTCP needs none of its own");
            relay.cut();
            let after = far.talk(Role::Controlled, ice, None, time).await;
            (before.rtp, after.rtp)
        };
        let call = client.call(server.account(), lasting(4), progress);
        let (report, (before, after)) = both(call, script).await;
        report.unwrap();
        assert!(before > 10, "{before}");
        assert_eq!(after > 10, direct, "{after}");
        assert_eq!(relay.connections(), 2, "a new one was made");
        let lost = log.text().matches("the relay of this call is lost").count();
        assert_eq!(lost, 1, "{}", log.text());
    }
}
