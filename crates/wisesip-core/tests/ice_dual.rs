//! ICE on a phone with an address of each family, and on one that has IPv6 only.

mod scripted;

use scripted::far::{Far, Heard, ice_in};
use scripted::log::Log;
use scripted::relay::{PASSWORD, Relay};
use scripted::*;
use std::{
    collections::HashSet,
    io::ErrorKind,
    net::{IpAddr, Ipv6Addr, SocketAddr},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::{
    net::{TcpListener, TcpSocket, TcpStream, UdpSocket},
    sync::mpsc,
    task::JoinHandle,
};
use wisesip_core::{
    Account, CallOptions, CallProgress, CallReport, Client, Driver, Ice, IcePair, ListenProgress,
    Transport, TurnServer, UdpTransport,
};
use wisesip_ice::{Builder, Class, Message, Role, stun::attr, turn::method::ALLOCATE};
use wisesip_sip::{Method, Response, SipMessage, parse};

/// Any port there.
const IPV6: SocketAddr = SocketAddr::new(IpAddr::V6(Ipv6Addr::LOCALHOST), 0);

/// A line that takes the client's audio at the address described, and no ICE.
const PLAIN: [&str; 2] = ["m=audio PORT RTP/AVP 0", "a=sendrecv"];

fn text(body: &[u8]) -> String {
    String::from_utf8(body.to_vec()).unwrap()
}

/// The candidates of a description: component, priority, address, kind.
fn candidates(description: &str) -> Vec<(u8, u32, SocketAddr, String)> {
    let lines = description.lines().filter(|l| l.starts_with("a=candidate"));
    lines
        .map(|line| {
            let fields: Vec<&str> = line.split(' ').collect();
            let address = SocketAddr::new(fields[4].parse().unwrap(), fields[5].parse().unwrap());
            let [component, priority] = [fields[1], fields[3]].map(|n| n.parse::<u32>().unwrap());
            (component as u8, priority, address, fields[7].to_string())
        })
        .collect()
}

/// Where the description says that it receives audio.
fn described(description: &str) -> SocketAddr {
    let line = description.lines().find(|l| l.starts_with("c=IN IP"));
    let address = line.unwrap().split(' ').nth(2).unwrap();
    SocketAddr::new(address.parse().unwrap(), port_of(description, "audio"))
}

/// A STUN server at one address.
struct Stun {
    at: SocketAddr,
    asked: Arc<AtomicUsize>,
    task: JoinHandle<()>,
}

impl Stun {
    /// `told` is what it says to a client at this address. Without it, it says nothing.
    async fn at(at: SocketAddr, told: Option<fn(SocketAddr) -> SocketAddr>) -> Stun {
        Stun::after(Duration::ZERO, at, told).await
    }

    /// One that takes this long for each answer.
    async fn after(
        time: Duration,
        at: SocketAddr,
        told: Option<fn(SocketAddr) -> SocketAddr>,
    ) -> Stun {
        // Another one here may only just be going.
        let free = async {
            loop {
                match UdpSocket::bind(at).await {
                    Ok(socket) => return socket,
                    Err(_) => tokio::time::sleep(Duration::from_millis(5)).await,
                }
            }
        };
        let socket = Arc::new(to_its_end(free).await);
        let at = socket.local_addr().unwrap();
        let asked: Arc<AtomicUsize> = Arc::default();
        let count = asked.clone();
        let task = tokio::spawn(async move {
            let mut buf = [0u8; 1500];
            loop {
                let (n, from) = socket.recv_from(&mut buf).await.unwrap();
                let message = Message::parse(&buf[..n]).unwrap();
                if message.class() != Class::Request {
                    continue;
                }
                count.fetch_add(1, Ordering::Relaxed);
                let Some(told) = told else { continue };
                let answer = Builder::new(Class::Success, 1, message.transaction())
                    .xor_address(attr::XOR_MAPPED_ADDRESS, told(from))
                    .finish(None, true)
                    .unwrap();
                let socket = socket.clone();
                tokio::spawn(async move {
                    tokio::time::sleep(time).await;
                    let _ = socket.send_to(&answer, from).await;
                });
            }
        });
        Stun { at, asked, task }
    }

    /// How many requests came.
    fn asked(&self) -> usize {
        self.asked.load(Ordering::Relaxed)
    }
}

impl Drop for Stun {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// The outside of a router, of the same port.
fn public(inside: SocketAddr) -> SocketAddr {
    let outside = match inside {
        SocketAddr::V4(_) => "203.0.113.5",
        SocketAddr::V6(_) => "2001:db8::5",
    };
    SocketAddr::new(outside.parse().unwrap(), inside.port())
}

/// The two addresses of `localhost`, with a port that is free at both.
fn both_addresses() -> [SocketAddr; 2] {
    let four = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    loop {
        let six = std::net::UdpSocket::bind("[::1]:0").unwrap();
        let port = six.local_addr().unwrap().port();
        let at = SocketAddr::from(([127, 0, 0, 1], port));
        let is_free =
            std::net::UdpSocket::bind(at).is_ok() && std::net::TcpListener::bind(at).is_ok();
        if is_free && port != four.local_addr().unwrap().port() {
            return [at, six.local_addr().unwrap()];
        }
    }
}

/// What the client offers, and how long after the start of the call.
async fn offer_of(server: &Server, client: Client) -> (String, Duration) {
    let (progress, _steps) = mpsc::unbounded_channel();
    let start = Instant::now();
    let came = async {
        while server.requests(Method::Invite).is_empty() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        start.elapsed()
    };
    let call = client.call(server.account(), call_options(), progress);
    let (_, came) = both(call, came).await;
    (text(&server.requests(Method::Invite)[0].body), came)
}

fn answering(lines: &[&str]) -> Option<Answer> {
    let lines: Vec<String> = lines.iter().map(|l| l.to_string()).collect();
    Some(Box::new(move |_| (200, lines.clone())))
}

/// `description` has a host candidate of each family for both components, those of IPv6 first in
/// priority, and names the one of SIP's family.
fn names_both(description: &str, sip: Way) {
    let all = candidates(description);
    let named = all
        .iter()
        .map(|(n, _, at, kind)| (*n, at.ip().to_string(), &kind[..]));
    let mut named: Vec<_> = named.collect();
    named.sort();
    let (one, other) = ("127.0.0.1".to_string(), "::1".to_string());
    let both = [
        (1, one.clone(), "host"),
        (1, other.clone(), "host"),
        (2, one, "host"),
        (2, other, "host"),
    ];
    assert_eq!(named, both, "{description}");
    let of = |v6: bool| {
        let those = all.iter().filter(move |c| c.2.is_ipv6() == v6);
        those.map(|c| c.1).collect::<Vec<_>>()
    };
    assert!(of(true).iter().min() > of(false).iter().max(), "{all:?}");
    // Those of one family can fail together, and say nothing of the other's (RFC 8445 section 5.1.1.3).
    let lines = description.lines().filter(|l| l.starts_with("a=candidate"));
    let foundations = |v6: bool| {
        let of_family = lines.clone().filter(move |l| l.contains(" ::1 ") == v6);
        of_family
            .map(|l| l.split(' ').next())
            .collect::<HashSet<_>>()
    };
    assert_eq!((foundations(true).len(), foundations(false).len()), (1, 1));
    assert!(foundations(true).is_disjoint(&foundations(false)));
    let first = all
        .iter()
        .find(|c| c.0 == 1 && c.2.is_ipv6() == (sip == Way::Ipv4BesideIpv6));
    assert_eq!(described(description), first.unwrap().2, "{description}");
}

#[tokio::test]
async fn an_offer_names_an_address_of_each_family() {
    for way in [Way::Ipv6, Way::Ipv4BesideIpv6] {
        let server = server_on(way, answering(&PLAIN), None).await;
        let client = server.plain_client().await.with_ice(Ice::On);
        names_both(&offer_of(&server, client).await.0, way);
    }
}

#[tokio::test]
async fn an_answer_names_an_address_of_each_family() {
    for way in [Way::Ipv6, Way::Ipv4BesideIpv6] {
        let far = Far::on(way, false).await;
        let lines = far.lines("farend", true);
        let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
        let server = server_on(way, None, Some(&lines)).await;
        let client = server.plain_client().await.with_ice(Ice::On);
        let (progress, mut steps) = mpsc::unbounded_channel();
        let script = async {
            let ok = server.final_response().await;
            let to = ok.headers.get("To").unwrap().to_string();
            let ack = request(server.port, Method::Ack, 1, &to, "");
            server.send.send(ack).unwrap();
            let time = Duration::from_millis(1500);
            let heard = far.talk(Role::Controlling, ice_in(&ok.body), None, time);
            (text(&ok.body), heard.await)
        };
        let (answer, heard) = to_its_end(listen_with(&server, client, progress, script)).await;
        names_both(&answer, way);
        assert!(heard.rtp > 30, "{way:?} {heard:?}");
        let mut pair = None;
        while let Ok(step) = steps.try_recv() {
            if let ListenProgress::IceConnected(found) = step {
                pair = Some(found);
            }
        }
        assert_eq!(pair.expect("no pair").remote, far.rtp.local_addr().unwrap());
    }
}

fn lasting(milliseconds: u64) -> CallOptions {
    CallOptions {
        duration: Duration::from_millis(milliseconds),
        ..call_options()
    }
}

/// The pair that the call told of.
fn pair_in(steps: &mut mpsc::UnboundedReceiver<CallProgress>) -> Option<IcePair> {
    let mut pair = None;
    while let Ok(step) = steps.try_recv() {
        if let CallProgress::IceConnected(found) = step {
            pair = Some(found);
        }
    }
    pair
}

/// A call of `client` to `far`, which does ICE and is all that answers. The offer, the pair, and what
/// each side heard.
async fn call_to(
    server: &Server,
    client: Client,
    far: &Far,
) -> (String, Option<IcePair>, Heard, CallReport) {
    let (progress, mut steps) = mpsc::unbounded_channel();
    let script = async {
        server.answered_offer("audio").await;
        let offer = server.requests(Method::Invite).remove(0).body;
        // Longer than the 5 s between two reports.
        let time = Duration::from_millis(6000);
        let heard = far.talk(Role::Controlled, ice_in(&offer), None, time).await;
        (text(&offer), heard)
    };
    let call = client.call(server.account(), lasting(6500), progress);
    let (report, (offer, heard)) = both(call, script).await;
    (offer, pair_in(&mut steps), heard, report.unwrap())
}

fn both_heard(way: Way, heard: &Heard, report: &CallReport) {
    assert!(heard.rtp > 100 && heard.rtcp > 0, "{way:?} {heard:?}");
    assert!(report.stats.received > 100, "{way:?} {report:?}");
}

/// Whichever family is cut, and whichever SIP goes over.
#[tokio::test]
async fn a_call_takes_the_family_that_works() {
    let one = async |way, muxed| {
        let far = Far::on(way, muxed).await;
        let server = server_on(way, answering_as(&far), None).await;
        let client = server.plain_client().await.with_ice(Ice::On);
        let (_, pair, heard, report) = call_to(&server, client, &far).await;
        both_heard(way, &heard, &report);
        let pair = pair.expect("no pair");
        assert_eq!(pair.remote, far.rtp.local_addr().unwrap());
        assert_eq!(pair.local.ip(), way.works());
    };
    tokio::join!(
        one(Way::Ipv6, true),
        one(Way::Ipv6, false),
        one(Way::Ipv4BesideIpv6, true),
        one(Way::Ipv4BesideIpv6, false),
    );
}

fn answering_as(far: &Far) -> Option<Answer> {
    let lines = far.lines("farend", true);
    Some(Box::new(move |_| (200, lines.clone())))
}

/// The far end is at both addresses, and has no wish of its own.
#[tokio::test]
async fn when_both_work_it_takes_ipv6() {
    let (four, six) = (
        Far::on(Way::Ipv4, true).await,
        Far::on(Way::Ipv6, true).await,
    );
    let mut lines = four.lines("farend", true);
    let of_six = six.lines("farend", false);
    lines.extend(of_six.into_iter().filter(|l| l.contains("candidate")));
    let server = server_on(
        Way::Ipv6,
        Some(Box::new(move |_| (200, lines.clone()))),
        None,
    )
    .await;
    let client = server.plain_client().await.with_ice(Ice::On);
    let (progress, mut steps) = mpsc::unbounded_channel();
    let script = async {
        server.answered_offer("audio").await;
        let ours = ice_in(&server.requests(Method::Invite).remove(0).body);
        let time = Duration::from_millis(2500);
        tokio::join!(
            four.talk(Role::Controlled, ours.clone(), None, time),
            six.talk(Role::Controlled, ours, None, time),
        )
    };
    let call = client.call(server.account(), lasting(3000), progress);
    let (report, (by_four, by_six)) = both(call, script).await;
    report.unwrap();
    let pair = pair_in(&mut steps).expect("no pair");
    assert_eq!(pair.remote, six.rtp.local_addr().unwrap());
    assert!(
        by_six.rtp > 30 && by_four.rtp == 0,
        "{by_six:?} {by_four:?}"
    );
}

/// Talk to the client at `to` like a phone without ICE, for a second: how much audio came from there.
async fn plain_talk(media: &UdpSocket, to: SocketAddr) -> u32 {
    let (mut buf, mut heard) = ([0u8; 2048], 0);
    for sequence in 0..100 {
        let packet = audio_packet(sequence, None);
        media.send_to(&packet, to).await.unwrap();
        tokio::time::sleep(Duration::from_millis(10)).await;
        while let Ok((n, from)) = media.try_recv_from(&mut buf) {
            assert!(n > 12 && buf[0] >= 0x80, "{:?}", &buf[..n]);
            assert_eq!(from, to);
            heard += 1;
        }
    }
    heard
}

/// A call to a far end without ICE, which hears and is heard at the address of the offer: that one,
/// and the offer.
async fn plain_call(server: &Server, client: Client) -> (SocketAddr, String) {
    let (progress, _steps) = mpsc::unbounded_channel();
    let script = async {
        server.answered_offer("audio").await;
        let offer = text(&server.requests(Method::Invite).remove(0).body);
        let at = described(&offer);
        (plain_talk(&server.media, at).await, at, offer)
    };
    let call = client.call(server.account(), lasting(2000), progress);
    let (report, (heard, at, offer)) = both(call, script).await;
    let report = report.unwrap();
    assert!(
        heard > 20 && report.stats.received > 50,
        "{heard} {report:?}"
    );
    (at, offer)
}

/// What is left of the ways when neither the network nor the phone gets to IPv4.
fn no_nat64() -> wisesip_core::Network {
    only_ipv6(Duration::ZERO, &[])
}

/// The relay is at an IPv6 address, and what it relays from is one of IPv4.
async fn relayed(transport: Transport, ice: Ice) {
    let far = Far::on(Way::Nat64, true).await;
    let relay = Relay::at(IPV6, transport).await;
    let with = [answering_as(&far), answering(&PLAIN)];
    for (n, answer) in with.into_iter().enumerate() {
        let mut server = server_on(Way::Nat64, answer, None).await;
        server.network = no_nat64();
        let client = server.plain_client().await.with_ice(ice);
        let client = client.with_turn_server(relay.access());
        let (at, offer) = if n == 0 {
            let (offer, pair, heard, report) = call_to(&server, client, &far).await;
            both_heard(Way::Nat64, &heard, &report);
            let at = described(&offer);
            assert_eq!(pair.expect("no pair").local, at);
            (at, offer)
        } else {
            plain_call(&server, client).await
        };
        let all = candidates(&offer);
        let by_relay = all.iter().find(|c| c.0 == 1 && c.3 == "relay");
        assert_eq!(by_relay.expect("no relay").2, at, "{offer}");
        let hosts = all.iter().filter(|c| c.3 == "host");
        let hosts: Vec<_> = hosts.map(|c| c.2.ip().to_string()).collect();
        match ice {
            Ice::On => assert_eq!(hosts, ["::1", "::1"], "{offer}"),
            _ => assert!(!offer.contains("::1"), "{offer}"),
        }
    }
    relay.gives_back(4).await;
}

#[tokio::test]
async fn without_ipv4_the_relay_is_the_address() {
    tokio::join!(
        relayed(Transport::Udp, Ice::On),
        relayed(Transport::Tcp, Ice::On),
        relayed(Transport::Udp, Ice::RelayOnly),
    );
}

/// The far end calls, and has no ICE.
#[tokio::test]
async fn without_ipv4_an_answer_to_a_phone_without_ice_names_the_relay() {
    tokio::join!(plain_caller(Transport::Udp), plain_caller(Transport::Tcp));
}

async fn plain_caller(transport: Transport) {
    let relay = Relay::at(IPV6, transport).await;
    let mut server = server_on(Way::Nat64, None, Some(&PLAIN)).await;
    server.network = no_nat64();
    let client = server.plain_client().await.with_ice(Ice::On);
    let client = client.with_turn_server(relay.access());
    let (progress, _steps) = mpsc::unbounded_channel();
    let script = async {
        let ok = server.final_response().await;
        let to = ok.headers.get("To").unwrap().to_string();
        let ack = request(server.port, Method::Ack, 1, &to, "");
        server.send.send(ack).unwrap();
        let at = described(&text(&ok.body));
        assert_eq!(at.ip(), Way::Nat64.works(), "{}", text(&ok.body));
        plain_talk(&server.media, at).await
    };
    let heard = to_its_end(listen_with(&server, client, progress, script)).await;
    assert!(heard > 20, "{heard}");
}

/// The relay's candidates in a description, by family: those of IPv4, then those of IPv6.
fn relays_in(description: &str) -> [Vec<(u8, u32, SocketAddr)>; 2] {
    let all = candidates(description);
    let relays = all.into_iter().filter(|c| c.3 == "relay");
    let (four, six) = relays
        .map(|(n, priority, at, _)| (n, priority, at))
        .partition(|c: &(u8, u32, SocketAddr)| c.2.is_ipv4());
    [four, six]
}

/// The phone has IPv4 only and the far end IPv6 only, so that nothing but the relay is between them.
async fn relayed_to_ipv6(transport: Transport, ice: Ice, muxed: bool) {
    let far = Far::on(Way::Ipv4ToIpv6, muxed).await;
    let relay = Relay::over(transport).await;
    relay.of_ipv6.store(2, Ordering::Relaxed);
    let server = server_on(Way::Ipv4ToIpv6, answering_as(&far), None).await;
    let client = server.plain_client().await.with_ice(ice);
    let client = client.with_turn_server(relay.access());
    let (offer, pair, heard, report) = call_to(&server, client, &far).await;
    both_heard(Way::Ipv4ToIpv6, &heard, &report);
    let [four, six] = relays_in(&offer);
    let components = |of: &[(u8, u32, SocketAddr)]| of.iter().map(|c| c.0).collect::<Vec<_>>();
    assert_eq!(components(&four), [1, 2], "{offer}");
    assert_eq!(components(&six), [1, 2], "{offer}");
    // No two have the same, and IPv6 comes first, as among the phone's own.
    assert!(six[0].1 > four[0].1 && six[1].1 > four[1].1, "{offer}");
    let pair = pair.expect("no pair");
    assert_eq!(pair.local, six[0].2);
    assert_eq!(pair.remote, far.rtp.local_addr().unwrap());
    // A far end without ICE goes by an address of IPv4 all the same.
    let at = described(&offer);
    assert!(at.is_ipv4(), "{offer}");
    assert_eq!(at == four[0].2, ice == Ice::RelayOnly, "{offer}");
    relay.gives_back(2).await;
}

#[tokio::test]
async fn a_relay_leads_from_ipv4_to_ipv6() {
    tokio::join!(
        relayed_to_ipv6(Transport::Udp, Ice::On, true),
        relayed_to_ipv6(Transport::Udp, Ice::On, false),
        relayed_to_ipv6(Transport::Tcp, Ice::On, true),
        relayed_to_ipv6(Transport::Udp, Ice::RelayOnly, true),
    );
}

/// A far end of IPv6 without ICE calls a phone of IPv4, which has nothing of its own to name.
#[tokio::test]
async fn an_answer_to_ipv6_without_ice_names_the_relay() {
    let one = async |ice, over| {
        let relay = Relay::over(over).await;
        relay.of_ipv6.store(2, Ordering::Relaxed);
        let server = server_on(Way::Ipv4ToIpv6, None, Some(&PLAIN)).await;
        let client = server.plain_client().await.with_ice(ice);
        let client = client.with_turn_server(relay.access());
        let (progress, _steps) = mpsc::unbounded_channel();
        let script = async {
            let ok = server.final_response().await;
            let to = ok.headers.get("To").unwrap().to_string();
            let ack = request(server.port, Method::Ack, 1, &to, "");
            server.send.send(ack).unwrap();
            let at = described(&text(&ok.body));
            assert!(at.is_ipv6(), "{ice:?} {over:?} {}", text(&ok.body));
            plain_talk(&server.media, at).await
        };
        let heard = to_its_end(listen_with(&server, client, progress, script)).await;
        assert!(heard > 20, "{ice:?} {over:?} {heard}");
    };
    tokio::join!(
        one(Ice::On, Transport::Udp),
        one(Ice::On, Transport::Tcp),
        one(Ice::RelayOnly, Transport::Udp),
    );
}

/// How many addresses of the relay the phone names over UDP, of IPv4 and of IPv6: in its INVITE, or
/// in its answer to one with `offer`.
async fn relays_named_over_udp(way: Way, ice: Ice, offer: Option<&[&str]>) -> [usize; 2] {
    let relay = Relay::at((way.sip(), 0).into(), Transport::Udp).await;
    relay.of_ipv6.store(2, Ordering::Relaxed);
    let server = UdpSocket::bind((way.sip(), 0)).await.unwrap();
    let ours = UdpTransport::bind((way.sip(), 0).into()).await.unwrap();
    let client = Client::new(Driver::start(ours)).with_network(way.network());
    let client = client.with_ice(ice).with_turn_server(relay.access());
    let account = Account {
        outbound_proxy: None,
        user: "1001".into(),
        password: "pw".into(),
        domain: way.sip().to_string(),
        port: server.local_addr().unwrap().port(),
        transport: Transport::Udp,
    };
    let port = account.port;
    let offer = offer.map(|lines| description_at(way.described(), 4000, lines));
    let described = async {
        let mut buffer = vec![0; 4096];
        loop {
            let (size, from) = server.recv_from(&mut buffer).await.unwrap();
            let asked = match parse(&buffer[..size]) {
                Ok(SipMessage::Request(request)) => request,
                Ok(SipMessage::Response(r)) if r.status == 200 => return text(&r.body),
                _ => continue,
            };
            if asked.method == Method::Invite {
                return text(&asked.body);
            }
            let mut ok = Response::for_request(&asked, 200, "OK");
            ok.headers.push("Expires", "60");
            let ok = SipMessage::Response(ok).to_bytes();
            server.send_to(&ok, from).await.unwrap();
            if let Some(offer) = &offer {
                server.send_to(&invite(port, offer), from).await.unwrap();
            }
        }
    };
    let phone = async {
        if offer.is_some() {
            let (progress, _steps) = mpsc::unbounded_channel();
            let ended = client
                .listen(account, listen_options(), std::future::pending(), progress)
                .await;
            panic!("{ended:?}");
        }
        let (progress, _steps) = mpsc::unbounded_channel();
        let ended = client.call(account, call_options(), progress).await;
        panic!("{ended:?}");
    };
    let described: String = tokio::select! {
        () = phone => unreachable!(),
        described = described => described,
    };
    relays_in(&described).map(|of_family| of_family.len())
}

/// Each address makes the INVITE longer, and over UDP it has to fit in one packet where it can: some
/// networks drop fragments. Over a connection the length does not matter.
#[tokio::test]
async fn an_offer_names_an_address_of_ipv6_of_the_relay_only_over_a_connection() {
    let over_udp = |way| relays_named_over_udp(way, Ice::On, None);
    let (ipv4, both, ipv6) = tokio::join!(
        over_udp(Way::Ipv4),
        over_udp(Way::Ipv4BesideIpv6),
        over_udp(Way::Nat64),
    );
    assert_eq!((ipv4, both, ipv6), ([2, 0], [2, 0], [2, 0]));
    // The relay alone leaves room for both.
    let relay_only = relays_named_over_udp(Way::Ipv4BesideIpv6, Ice::RelayOnly, None).await;
    assert_eq!(relay_only, [2, 2]);
    let relay = Relay::new().await;
    relay.of_ipv6.store(2, Ordering::Relaxed);
    let server = server_on(Way::Ipv4BesideIpv6, answering(&PLAIN), None).await;
    let client = server.plain_client().await.with_ice(Ice::On);
    let (offer, _) = offer_of(&server, client.with_turn_server(relay.access())).await;
    assert_eq!(relays_in(&offer).map(|r| r.len()), [2, 2], "{offer}");
}

/// The relay's addresses of each family in our answer to `far`, and how many allocations were asked.
async fn relays_answered(way: Way, more: &[&str]) -> [usize; 2] {
    let far = Far::on(way, true).await;
    let lines = far.lines("farend", true);
    let lines: Vec<&str> = lines
        .iter()
        .map(|l| &l[..])
        .chain(more.iter().copied())
        .collect();
    let relay = Relay::new().await;
    relay.of_ipv6.store(2, Ordering::Relaxed);
    let server = server_on(way, None, Some(&lines)).await;
    let client = server.plain_client().await.with_ice(Ice::On);
    let client = client.with_turn_server(relay.access());
    let (progress, _steps) = mpsc::unbounded_channel();
    let script = async { text(&server.final_response().await.body) };
    let answer = to_its_end(listen_with(&server, client, progress, script)).await;
    relays_in(&answer).map(|of_family| of_family.len())
}

/// Whoever answers knows where the far end is.
#[tokio::test]
async fn an_answer_names_an_address_of_ipv6_of_the_relay_only_if_the_far_end_has_no_ipv4() {
    let public = ["a=candidate:3 1 UDP 500 192.0.2.7 4000 typ srflx raddr ::1 rport 9"];
    let (ipv4, ipv6, ipv6_and_public) = tokio::join!(
        relays_answered(Way::Ipv4, &[]),
        relays_answered(Way::Ipv4ToIpv6, &[]),
        relays_answered(Way::Ipv4ToIpv6, &public),
    );
    assert_eq!((ipv4, ipv6, ipv6_and_public), ([1, 0], [1, 1], [1, 0]));
    // Over UDP a phone with IPv6 of its own keeps the answer short.
    let far = Far::on(Way::Ipv4ToIpv6, true).await;
    let lines = far.lines("farend", true);
    let lines: Vec<&str> = lines.iter().map(|l| &l[..]).collect();
    let over_udp = |way, ice| relays_named_over_udp(way, ice, Some(&lines));
    let (ipv4, both, relay_only) = tokio::join!(
        over_udp(Way::Ipv4ToIpv6, Ice::On),
        over_udp(Way::Ipv4BesideIpv6, Ice::On),
        over_udp(Way::Ipv4BesideIpv6, Ice::RelayOnly),
    );
    // With the relay alone that IPv6 is not told, and the relay's is the only way.
    assert_eq!((ipv4, both, relay_only), ([1, 1], [1, 0], [1, 1]));
}

/// A server that refuses to give both needs a round trip more, and the call must not lose the relay by
/// that: here two of them fit in the time that there is, and three do not.
#[tokio::test]
async fn a_slow_refusal_of_both_costs_no_relay() {
    let relay = Relay::over(Transport::Tcp).await;
    relay.refuses_both.store(508, Ordering::Relaxed);
    relay.delay.store(400, Ordering::Relaxed);
    let server = server_on(Way::Ipv4, answering(&PLAIN), None).await;
    let client = server.plain_client().await.with_ice(Ice::On);
    let (offer, after) = offer_of(&server, client.with_turn_server(relay.access())).await;
    assert_eq!(
        relays_in(&offer).map(|r| r.len()),
        [2, 0],
        "{after:?} {offer}"
    );
    // The search goes on for as long as the refusal took, and no longer: here nothing comes after it.
    let server = server_on(Way::Ipv4, answering(&PLAIN), None).await;
    let client = server.plain_client().await.with_ice(Ice::On);
    let had = relay.datagrams();
    let refused = async {
        // Two sockets, each without a password first. What comes later waits for longer.
        while relay.datagrams() < had + 4 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        relay.delay.store(5000, Ordering::Relaxed);
    };
    let offer = offer_of(&server, client.with_turn_server(relay.access()));
    let ((_, after), ()) = tokio::join!(offer, refused);
    let end = GATHERING + Duration::from_millis(400);
    assert!(end <= after && after < end + SLACK, "{after:?}");
}

/// A server that has run out of IPv4 gives only its address of IPv6: another one is better, and it is
/// better than nothing.
#[tokio::test]
async fn a_relay_of_ipv6_alone_is_the_last_choice() {
    let one = async |other: Option<u32>| {
        let relay = Relay::new().await;
        relay.of_ipv6.store(2, Ordering::Relaxed);
        relay.out_of_ipv4.store(true, Ordering::Relaxed);
        let server = server_on(Way::Ipv4, answering(&PLAIN), None).await;
        let client = server.plain_client().await.with_ice(Ice::On);
        let mut client = client.with_turn_server(relay.access());
        let second = Relay::over(Transport::Tcp).await;
        if let Some(delay) = other {
            second.delay.store(delay, Ordering::Relaxed);
            client = client.with_turn_server(second.access());
        }
        let (offer, after) = offer_of(&server, client).await;
        relay.gives_back(2).await;
        (relays_in(&offer).map(|r| r.len()), after)
    };
    let (alone, beside, beside_silent) = tokio::join!(one(None), one(Some(0)), one(Some(5000)));
    assert_eq!(
        (alone.0, beside.0, beside_silent.0),
        ([0, 2], [2, 0], [0, 2])
    );
    assert!(alone.1 < SLACK && beside.1 < SLACK, "{alone:?} {beside:?}");
}

/// Servers that have no IPv6 to give, or for one of the two sockets only, or one that leads nowhere,
/// or that refuse the question.
#[tokio::test]
async fn a_relay_of_ipv4_alone_is_taken_as_before() {
    let one = async |of_ipv6, whose, nowhere, refuses, asked| {
        let relay = Relay::new().await;
        relay.of_ipv6.store(of_ipv6, Ordering::Relaxed);
        relay.ipv6_for.store(whose, Ordering::Relaxed);
        relay.of_nowhere.store(nowhere, Ordering::Relaxed);
        relay.refuses_both.store(refuses, Ordering::Relaxed);
        let server = server_on(Way::Ipv4, answering(&PLAIN), None).await;
        let client = server.plain_client().await.with_ice(Ice::On);
        let client = client.with_turn_server(relay.access());
        let (offer, _) = offer_of(&server, client).await;
        let [four, six] = relays_in(&offer);
        assert_eq!((four.len(), six.len()), (2, 0), "{offer}");
        assert_eq!(relay.count(ALLOCATE), asked);
        relay.gives_back(2).await;
    };
    tokio::join!(
        one(0, 0, false, 0, 2),
        one(1, 1, false, 0, 2),
        one(1, 2, false, 0, 2),
        one(2, 0, true, 0, 2),
        one(2, 0, false, 508, 4),
    );
}

/// The far end does ICE, or gets the address that a STUN server saw behind the NAT64.
#[tokio::test]
async fn a_nat64_leads_to_ipv4_without_a_relay() {
    let one = async |muxed| {
        let far = Far::on(Way::Nat64, muxed).await;
        let server = server_on(Way::Nat64, answering_as(&far), None).await;
        let client = server.plain_client().await.with_ice(Ice::On);
        let (offer, pair, heard, report) = call_to(&server, client, &far).await;
        both_heard(Way::Nat64, &heard, &report);
        let pair = pair.expect("no pair");
        assert_eq!(pair.remote, far.rtp.local_addr().unwrap());
        assert_eq!(pair.local.ip(), Way::Nat64.works());
        // Nobody has an address like the one that stands for ours of IPv4.
        assert!(!offer.contains("192.0.0."), "{offer}");
    };
    let plain = async {
        let stun = Stun::at(([127, 0, 0, 1], 0).into(), Some(|from| from)).await;
        let server = server_on(Way::Nat64, answering(&PLAIN), None).await;
        let client = server.plain_client().await.with_ice(Ice::On);
        let client = client.with_stun_server("127.0.0.1", stun.at.port());
        let (at, offer) = plain_call(&server, client).await;
        assert_eq!(at.ip(), Way::Nat64.works(), "{offer}");
    };
    tokio::join!(one(true), one(false), plain);
}

/// The kinds and addresses for RTP other than the hosts', in the order of the offer.
fn found(offer: &str) -> Vec<(String, String)> {
    let all = candidates(offer).into_iter();
    all.filter(|c| c.0 == 1 && c.3 != "host")
        .map(|c| (c.3, c.2.ip().to_string()))
        .collect()
}

fn one(kind: &str, address: &str) -> Vec<(String, String)> {
    vec![(kind.to_string(), address.to_string())]
}

/// Keeps a port that a server had, with nobody at it: the other tests would get it, and with it what
/// this one still sends there. Both sockets have a peer, so whoever else comes is refused.
async fn nobody_at(at: SocketAddr) -> (UdpSocket, TcpListener, TcpStream) {
    let peer = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let free = async {
        loop {
            let tcp = TcpSocket::new_v4().unwrap();
            tcp.set_reuseaddr(true).unwrap();
            if let (Ok(udp), Ok(())) = (UdpSocket::bind(at).await, tcp.bind(at)) {
                return (udp, tcp);
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    let (udp, tcp) = to_its_end(free).await;
    udp.connect(at).await.unwrap();
    let tcp = tcp.connect(peer.local_addr().unwrap()).await.unwrap();
    let other = TcpStream::connect(at).await;
    assert_eq!(other.unwrap_err().kind(), ErrorKind::ConnectionRefused);
    (udp, peer, tcp)
}

/// How long a server gets before others are asked too, all of them together, and what a busy machine
/// adds.
const HEAD_START: Duration = Duration::from_millis(200);
const GATHERING: Duration = Duration::from_secs(1);
const SLACK: Duration = Duration::from_millis(600);

/// What a client of the server offers with `localhost` as its STUN server.
async fn offer_by_stun(way: Way, port: u16) -> (Vec<(String, String)>, Duration, String) {
    let mut server = server_on(way, answering(&PLAIN), None).await;
    if way == Way::Nat64 {
        server.network = no_nat64();
    }
    let client = server.plain_client().await.with_ice(Ice::On);
    let client = client.with_stun_server("localhost", port);
    let (offer, after) = offer_of(&server, client).await;
    (found(&offer), after, offer)
}

#[tokio::test]
async fn a_stun_server_is_asked_over_ipv6_when_ipv4_gives_nothing() {
    // Both answer: that one is enough.
    let at = both_addresses();
    let four = Stun::at(at[0], Some(public)).await;
    let six = Stun::at(at[1], Some(public)).await;
    let (given, after, offer) = offer_by_stun(Way::Ipv6, at[0].port()).await;
    assert_eq!(given, one("srflx", "203.0.113.5"));
    assert_eq!(described(&offer).ip().to_string(), "203.0.113.5");
    assert!(after < SLACK, "{after:?}");
    assert!(four.asked() >= 2 && six.asked() == 0);
    drop(four);

    // There is nobody at the first one, or somebody who says nothing. It has all the time, since a PBX
    // may want an address of IPv4.
    for is_there in [false, true] {
        let (silent, _nobody) = match is_there {
            true => (Some(Stun::at(at[0], None).await), None),
            false => (None, Some(nobody_at(at[0]).await)),
        };
        let (given, after, offer) = offer_by_stun(Way::Ipv6, at[0].port()).await;
        assert_eq!(given, one("srflx", "2001:db8::5"));
        assert_eq!(described(&offer).ip().to_string(), "127.0.0.1");
        assert!(after >= GATHERING && after < GATHERING + SLACK, "{after:?}");
        assert!(silent.is_none_or(|silent| silent.asked() > 0));
    }

    // A phone without IPv6 waits for the first alone.
    let _nobody = nobody_at(at[0]).await;
    let before = six.asked();
    let (given, after, _) = offer_by_stun(Way::Ipv4, at[0].port()).await;
    assert_eq!(given, []);
    assert!(after >= GATHERING && after < GATHERING + SLACK, "{after:?}");
    assert_eq!(six.asked(), before);

    // One without IPv4 has no first one to wait for.
    let (given, after, offer) = offer_by_stun(Way::Nat64, at[0].port()).await;
    assert_eq!(given, one("srflx", "2001:db8::5"));
    assert_eq!(described(&offer).ip().to_string(), "2001:db8::5");
    assert!(after < SLACK, "{after:?}");
}

/// A phone whose SIP goes over IPv6 names its public address of that family, as without IPv4 beside it.
/// The far end may still have IPv4 only.
#[tokio::test]
async fn with_sip_over_ipv6_a_stun_server_is_asked_over_both() {
    let at = both_addresses();
    // Later than the other: it is waited for.
    let six = Stun::after(HEAD_START * 2, at[1], Some(public)).await;
    let ours = ("srflx".to_string(), "2001:db8::5".to_string());
    for four_says in [Some(public as fn(SocketAddr) -> SocketAddr), None] {
        let _four = Stun::at(at[0], four_says).await;
        let (given, after, offer) = offer_by_stun(Way::Ipv4BesideIpv6, at[0].port()).await;
        assert!(given.contains(&ours), "{given:?}");
        assert_eq!(described(&offer).ip().to_string(), "2001:db8::5");
        let other = one("srflx", "203.0.113.5");
        assert_eq!(given.contains(&other[0]), four_says.is_some(), "{given:?}");
        // The other has its head start only.
        assert!(after < GATHERING, "{after:?}");
    }
    drop(six);
    let _six = Stun::at(at[1], Some(public)).await;
    let _four = Stun::after(HEAD_START / 2, at[0], Some(public)).await;
    let (given, ..) = offer_by_stun(Way::Ipv4BesideIpv6, at[0].port()).await;
    assert_eq!(given.len(), 2, "{given:?}");
}

#[tokio::test]
async fn a_turn_server_is_asked_over_ipv6_when_ipv4_gives_nothing() {
    for transport in [Transport::Udp, Transport::Tcp] {
        let at = both_addresses();
        let (log, _logging) = Log::start();
        let four = Relay::at(at[0], transport).await;
        let access = four.access();
        let six = Relay::at(at[1], transport).await;
        let offer = async |way| {
            let mut server = server_on(way, answering(&PLAIN), None).await;
            if way == Way::Nat64 {
                server.network = no_nat64();
            }
            let client = server.plain_client().await.with_ice(Ice::On);
            let client = client.with_turn_server(TurnServer {
                host: "localhost".into(),
                ..access.clone()
            });
            let (offer, after) = offer_of(&server, client).await;
            let relays = candidates(&offer).iter().filter(|c| c.3 == "relay").count();
            (relays, after)
        };
        let (relays, after) = offer(Way::Ipv6).await;
        assert_eq!(relays, 2);
        assert!(after < HEAD_START + SLACK, "{transport:?} {after:?}");
        assert_eq!(
            (four.allocations().0, six.allocations().0),
            (2, 0),
            "{transport:?}"
        );

        let (relays, after) = offer(Way::Nat64).await;
        assert_eq!(relays, 2);
        assert!(after < HEAD_START + SLACK, "{transport:?} {after:?}");
        assert_eq!(six.allocations().0, 2, "{transport:?}");

        // With SIP over IPv6 it is asked there first, although there is IPv4 too.
        let (relays, after) = offer(Way::Ipv4BesideIpv6).await;
        assert_eq!(relays, 2);
        assert!(after < HEAD_START + SLACK, "{transport:?} {after:?}");
        assert_eq!(
            (four.allocations().0, six.allocations().0),
            (2, 4),
            "{transport:?}"
        );

        drop(four);
        let nobody = nobody_at(at[0]).await;
        let (relays, after) = offer(Way::Ipv6).await;
        assert_eq!(relays, 2, "{transport:?}");
        assert!(after < 2 * HEAD_START + SLACK, "{transport:?} {after:?}");
        assert_eq!(six.allocations().0, 6, "{transport:?}");
        let (relays, _) = offer(Way::Ipv4).await;
        assert_eq!((relays, six.allocations().0), (0, 6), "{transport:?}");
        drop(nobody);
        // What went wrong is there, and the password is not.
        let log = log.text();
        assert!(
            log.contains("localhost") && !log.contains(PASSWORD),
            "{log}"
        );
    }
}

/// The DNS does not say whether there is a NAT64, and the servers say nothing.
#[tokio::test]
async fn without_ipv4_an_offer_waits_one_second_more_at_most() {
    let stun = Stun::at(IPV6, None).await;
    let offer = async |ice| {
        let mut server = server_on(Way::Nat64, answering(&PLAIN), None).await;
        server.network = only_ipv6(Duration::from_secs(60), &["::ffff:192.0.0.170"]);
        let client = server.plain_client().await.with_ice(ice);
        let client = client.with_stun_server("::1", stun.at.port());
        offer_of(&server, client).await
    };
    let (_, after) = offer(Ice::On).await;
    let most = 2 * GATHERING;
    assert!(after >= most && after < most + SLACK, "{after:?}");

    // Without ICE nobody is asked.
    let before = stun.asked();
    let (offer, after) = offer(Ice::Off).await;
    assert!(after < SLACK, "{after:?}");
    assert!(!offer.contains("a=candidate"), "{offer}");
    assert_eq!(stun.asked(), before);
}
