//! What the servers give a call's audio before its description goes out: our public addresses and a
//! relay. One task asks for both and keeps them until the media starts, however long a phone rings.

use crate::client::{Leaving, Transport};
use crate::line::{self, Came, Line, Patience, WAITING};
use crate::lookup::lookup;
use crate::network::{Family, Network};
use crate::socket::MediaSocket;
use crate::stun::random_transaction;
use crate::tls::{TlsProvider, TlsStream};
use std::{
    collections::VecDeque,
    fmt, io,
    net::{IpAddr, SocketAddr},
    pin::{Pin, pin},
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{
    sync::{mpsc, oneshot},
    task::{JoinHandle, JoinSet},
    time::sleep_until,
};
use wisesip_ice::{
    Allocation, Binding, Builder, Class, Received, Step, Timing, Turn, TurnConfig, TurnError,
    TurnState, TurnStep, stun::BINDING,
};

/// How long the servers may hold up an offer or an answer, their names included.
const GATHERING: Duration = Duration::from_secs(1);
/// How long servers are asked over UDP only, and over IPv4 only by a phone that has both families.
/// Audio does better over UDP, and most networks let it out; and an address of IPv4 is what we need.
const HEAD_START: Duration = Duration::from_millis(200);
/// A router forgets a flow that nothing goes through; no usual one does so sooner than 30 s.
const KEPT_ALIVE_EVERY: Duration = Duration::from_secs(15);
/// How long we try to give a relay back. One that is not given back ends by itself.
const LEAVING: Duration = Duration::from_secs(2);
/// Datagrams of the far end that wait for the media to start.
const MAX_EARLY: usize = 128;
/// Any datagram fits: on Windows, one that does not is an error, and anyone can send it.
const LARGEST: usize = 65_535;

/// A TURN server (RFC 8656), which passes audio on where nothing goes directly.
#[derive(Clone, PartialEq, Eq)]
pub struct TurnServer {
    pub host: String,
    pub port: u16,
    /// How we reach it. TLS needs [`Client::with_turn_tls`](crate::Client::with_turn_tls).
    pub transport: Transport,
    pub username: String,
    pub password: String,
}

/// The password stays out of logs and error output.
impl fmt::Debug for TurnServer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TurnServer")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("transport", &self.transport)
            .field("username", &self.username)
            .field("password", &"<hidden>")
            .finish()
    }
}

/// What makes the TLS connections to TURN servers.
#[derive(Clone)]
pub(crate) struct TurnTls(pub(crate) Arc<dyn TlsProvider>);

impl fmt::Debug for TurnTls {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("TurnTls")
    }
}

/// The servers that help the calls of a client through NATs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IceServers {
    /// Host and port of the server that is asked for our public address. Without one the TURN
    /// server tells it, over UDP.
    pub stun: Option<(String, u16)>,
    /// The first that gives a relay has the call. Those over UDP are asked first, and the others
    /// when no answer comes that way.
    pub turn: Vec<TurnServer>,
}

/// Where a datagram goes, and whether the relay takes it there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Way {
    pub(crate) to: SocketAddr,
    pub(crate) relayed: bool,
}

/// The relayed addresses for each of the sockets of a stream: component 1 is RTP, 2 is RTCP.
struct Relay {
    /// The search's number for it.
    number: usize,
    server: SocketAddr,
    turns: [Turn; 2],
    /// Over TCP and TLS, the connection of each that still needs one.
    lines: Option<[Option<Line>; 2]>,
    /// The server has said something.
    heard: bool,
    /// The call does not use it, or not any more.
    given_up: bool,
    /// It was said that the relay is lost.
    told: bool,
}

impl Relay {
    fn new(number: usize, server: SocketAddr, access: &TurnServer, both: bool) -> Relay {
        let now = Instant::now();
        let timing = match access.transport {
            Transport::Udp => Timing::default(),
            Transport::Tcp | Transport::Tls => Timing::reliable(),
        };
        let turn = || {
            let config = TurnConfig {
                username: access.username.clone(),
                password: access.password.clone(),
                transactions: Box::new(random_transaction),
                timing,
                both,
            };
            Turn::new(config, now)
        };
        Relay {
            number,
            server,
            turns: [turn(), turn()],
            lines: None,
            heard: false,
            given_up: false,
            told: false,
        }
    }

    fn turn(&mut self, component: u8) -> &mut Turn {
        &mut self.turns[usize::from(component != 1)]
    }

    fn poll(&mut self, now: Instant) -> Act {
        let mut wait = None;
        for (at, turn) in self.turns.iter_mut().enumerate() {
            loop {
                match (turn.poll(now), &mut self.lines) {
                    (TurnStep::Send(datagram), None) => {
                        return Act::Send(at as u8 + 1, self.server, datagram);
                    }
                    (TurnStep::Send(message), Some(lines)) => {
                        if let Some(line) = &lines[at] {
                            line.send(message);
                        }
                    }
                    (TurnStep::Wait(until), lines) => {
                        wait = wait.into_iter().chain(until).min();
                        if let Some(lines) = lines.as_mut().filter(|_| is_over(turn)) {
                            lines[at] = None;
                        }
                        break;
                    }
                }
            }
        }
        Act::Wait(wait)
    }

    fn allocations(&self) -> Option<[Allocation; 2]> {
        Some([self.turns[0].allocation()?, self.turns[1].allocation()?])
    }

    fn relayed(&self) -> Option<Relayed> {
        let both = self.allocations()?;
        let of = |found: Allocation, family| {
            let all = [Some(found.relayed), found.other].into_iter().flatten();
            all.filter(|at| Family::of(at.ip()) == family)
                .find(|at| is_usable(at) && !leads_nowhere(at, &self.server))
        };
        let pair = |family| Some([of(both[0], family)?, of(both[1], family)?]);
        let pairs = [Family::V4, Family::V6].into_iter().filter_map(pair);
        Some(Relayed {
            addresses: pairs.collect(),
            mapped: both.map(|found| found.mapped),
        })
    }

    /// How long it took to learn that the server does not give both addresses.
    fn lost(&self) -> Duration {
        let [rtp, rtcp] = &self.turns;
        rtp.lost().max(rtcp.lost())
    }

    fn failure(&self) -> Option<&TurnError> {
        self.turns.iter().find_map(|turn| match turn.state() {
            TurnState::Failed(why) => Some(why),
            _ => None,
        })
    }

    fn release(&mut self, now: Instant) {
        self.given_up = true;
        for turn in &mut self.turns {
            turn.release(now);
        }
    }

    fn is_over(&self) -> bool {
        self.turns.iter().all(is_over)
    }
}

/// Whether this one needs the server no more.
fn is_over(turn: &Turn) -> bool {
    matches!(turn.state(), TurnState::Released | TurnState::Failed(_))
}

/// What came before the media started.
pub(crate) struct Early {
    pub(crate) component: u8,
    pub(crate) relayed: bool,
    pub(crate) from: SocketAddr,
    pub(crate) datagram: Vec<u8>,
}

/// What has to go on as long as the call does: packets that keep the routers' mappings, and the
/// relay. It has no sockets: whoever reads them drives it.
pub(crate) struct Kept {
    /// Whether a relay is asked for an address of IPv6 beside the one of IPv4.
    both: bool,
    /// The servers that get a packet now and then.
    alive: Vec<SocketAddr>,
    next: Option<Instant>,
    due: VecDeque<(u8, SocketAddr, Vec<u8>)>,
    /// The call's.
    relay: Option<Relay>,
    /// Those that may become the call's, and those that have to be given back.
    others: Vec<Relay>,
    /// What comes over connections, for [`take`](Self::take).
    pub(crate) came: mpsc::Receiver<Came>,
    to_came: mpsc::Sender<Came>,
    early: VecDeque<Early>,
    /// A phone that stops waits for this: the relay may have to be given back.
    _leaving: Option<Leaving>,
}

impl Default for Kept {
    fn default() -> Kept {
        let (to_came, came) = mpsc::channel(WAITING);
        Kept {
            both: false,
            alive: Vec::new(),
            next: None,
            due: VecDeque::new(),
            relay: None,
            others: Vec::new(),
            came,
            to_came,
            early: VecDeque::new(),
            _leaving: None,
        }
    }
}

/// How a packet goes out.
pub(crate) enum Out {
    /// As this datagram, from the socket of the component.
    Datagram(SocketAddr, Vec<u8>),
    /// Over the relay's connection, which has it already.
    Taken,
}

/// What to do now.
pub(crate) enum Act {
    /// Send this from the socket of the component, and ask again at once.
    Send(u8, SocketAddr, Vec<u8>),
    Wait(Option<Instant>),
}

impl Kept {
    /// What the search has lost to refusals, with a relay that may still come.
    fn lost(&self) -> Duration {
        let asked = self.others.iter().filter(|relay| !relay.given_up);
        asked.map(Relay::lost).max().unwrap_or_default()
    }

    pub(crate) fn poll(&mut self, now: Instant) -> Act {
        if self.next.is_some_and(|next| next <= now) {
            self.next = Some(now + KEPT_ALIVE_EVERY);
            for server in &self.alive {
                for component in [1, 2] {
                    let indication = Builder::new(Class::Indication, BINDING, random_transaction());
                    if let Ok(indication) = indication.finish(None, true) {
                        self.due.push_back((component, *server, indication));
                    }
                }
            }
        }
        if let Some((component, to, datagram)) = self.due.pop_front() {
            return Act::Send(component, to, datagram);
        }
        let mut wait = self.next;
        for relay in self.relay.iter_mut().chain(&mut self.others) {
            match relay.poll(now) {
                Act::Wait(until) => wait = wait.into_iter().chain(until).min(),
                send => return send,
            }
        }
        self.others
            .retain(|relay| !(relay.given_up && relay.is_over()));
        if let Some(relay) = self.relay.as_mut().filter(|relay| !relay.told)
            && let Some(why) = relay.failure()
        {
            tracing::warn!("the relay of this call is lost: {why}");
            relay.told = true;
        }
        Act::Wait(wait)
    }

    /// Ask a server that was reached for a relay.
    fn ask(&mut self, number: usize, access: &TurnServer, reached: Reached) {
        let mut relay = Relay::new(number, reached.server, access, self.both);
        relay.lines = reached.streams.map(|[rtp, rtcp]| {
            let line = |stream, component| {
                let to = self.to_came.clone();
                Some(Line::new(stream, (number, component), to, reached.patience))
            };
            [line(rtp, 1), line(rtcp, 2)]
        });
        self.others.push(relay);
    }

    /// Take what came over a connection. What a peer sent through the call's relay is given back,
    /// with its component and the peer.
    pub(crate) fn take(&mut self, came: Came) -> Option<(u8, SocketAddr, Vec<u8>)> {
        let mut relays = self.relay.iter_mut().chain(&mut self.others);
        let relay = relays.find(|relay| relay.number == came.relay)?;
        relay.heard = true;
        let turn = relay.turn(came.component);
        match came.what {
            Ok(message) => match turn.receive(&message, Instant::now()) {
                Received::Data { peer, data } => Some((came.component, peer, data.to_vec())),
                Received::Handled | Received::Other => None,
            },
            Err(why) => {
                turn.lose(why);
                None
            }
        }
    }

    /// Take a datagram that came to the socket of `component`, if it is from the relay.
    pub(crate) fn receive<'a>(
        &mut self,
        component: u8,
        from: SocketAddr,
        datagram: &'a [u8],
    ) -> Received<'a> {
        // Of a connection nothing comes to our sockets, whoever says so.
        let over_udp = |relay: &&mut Relay| relay.lines.is_none() && relay.server == from;
        let relays = self.relay.iter_mut().chain(&mut self.others);
        for relay in relays.filter(over_udp) {
            let received = relay.turn(component).receive(datagram, Instant::now());
            if received != Received::Other {
                relay.heard = true;
                return received;
            }
        }
        Received::Other
    }

    /// How `packet` goes `way` from the socket of `component`. None when it needs the relay, and that
    /// would not take it there, or not yet.
    pub(crate) fn frame(&mut self, component: u8, way: Way, packet: Vec<u8>) -> Option<Out> {
        if !way.relayed {
            return Some(Out::Datagram(way.to, packet));
        }
        let relay = self.relay.as_mut()?;
        let framed = relay.turn(component).wrap(way.to, &packet)?;
        let Some(lines) = &relay.lines else {
            return Some(Out::Datagram(relay.server, framed));
        };
        lines[usize::from(component != 1)].as_ref()?.send(framed);
        Some(Out::Taken)
    }

    /// Send `datagram` to `to` through the relay as soon as it will take it.
    pub(crate) fn send(&mut self, component: u8, to: SocketAddr, datagram: &[u8]) {
        if let Some(relay) = &mut self.relay {
            relay.turn(component).send(to, datagram, Instant::now());
        }
    }

    /// Let `from` send to us through the relay.
    pub(crate) fn permit(&mut self, component: u8, from: SocketAddr) {
        if let Some(relay) = &mut self.relay {
            relay.turn(component).permit(from.ip(), Instant::now());
        }
    }

    /// Exchange media with `far` through the relay.
    pub(crate) fn bind(&mut self, component: u8, far: SocketAddr) {
        self.permit(component, far);
        if let Some(relay) = &mut self.relay {
            relay.turn(component).bind(far, Instant::now());
        }
    }

    /// Whether the relay takes datagrams to `to` by now.
    pub(crate) fn reaches(&self, component: u8, to: SocketAddr) -> bool {
        self.relay
            .as_ref()
            .is_some_and(|relay| relay.turns[usize::from(component != 1)].is_permitted(to.ip()))
    }

    /// Give back what the relay has for `component`.
    pub(crate) fn release(&mut self, component: u8) {
        if let Some(relay) = &mut self.relay {
            relay.turn(component).release(Instant::now());
        }
    }

    fn keep_early(&mut self, component: u8, relayed: bool, from: SocketAddr, datagram: Vec<u8>) {
        if self.early.len() < MAX_EARLY {
            self.early.push_back(Early {
                component,
                relayed,
                from,
                datagram,
            });
        }
    }

    pub(crate) fn take_early(&mut self) -> VecDeque<Early> {
        std::mem::take(&mut self.early)
    }

    /// The call is over: give the relay back. Done when the server has said yes, or soon.
    pub(crate) async fn leave(mut self, sockets: [MediaSocket; 2]) {
        let end = Instant::now() + LEAVING;
        self.next = None;
        self.due.clear();
        for relay in self.relay.iter_mut().chain(&mut self.others) {
            relay.release(Instant::now());
        }
        let mut buffers = [vec![0; LARGEST], vec![0; LARGEST]];
        loop {
            let wake = self.send_due(&sockets).await.map_or(end, |at| at.min(end));
            if self.has_left() || Instant::now() >= end {
                return;
            }
            tokio::select! {
                came = arrival(&sockets, &mut buffers, wake) => {
                    let Some((component, len, from)) = came else { continue };
                    let datagram = &buffers[usize::from(component - 1)][..len];
                    let _ = self.receive(component, from, datagram);
                }
                Some(came) = self.came.recv() => {
                    let _ = self.take(came);
                }
            }
        }
    }

    fn has_left(&self) -> bool {
        self.relay.iter().chain(&self.others).all(Relay::is_over)
    }

    /// Send all there is to send now. When to come back?
    async fn send_due(&mut self, sockets: &[MediaSocket; 2]) -> Option<Instant> {
        loop {
            match self.poll(Instant::now()) {
                Act::Send(component, to, datagram) => {
                    let socket = &sockets[usize::from(component - 1)];
                    let _ = socket.send_to(&datagram, to).await;
                }
                Act::Wait(until) => return until,
            }
        }
    }
}

/// The next datagram before `wake`: the component it came to, its length and its source.
async fn arrival(
    sockets: &[MediaSocket; 2],
    buffers: &mut [Vec<u8>; 2],
    wake: Instant,
) -> Option<(u8, usize, SocketAddr)> {
    let [rtp, rtcp] = buffers;
    tokio::select! {
        got = sockets[0].recv_from(rtp) => got.ok().map(|(len, from)| (1, len, from)),
        got = sockets[1].recv_from(rtcp) => got.ok().map(|(len, from)| (2, len, from)),
        () = sleep_until(wake.into()) => None,
    }
}

/// What a relay gave for the two sockets of a stream, RTP first.
#[derive(Debug)]
pub(crate) struct Relayed {
    /// One pair for each family that it gave both an address of, IPv4 first.
    pub(crate) addresses: Vec<[SocketAddr; 2]>,
    /// The sockets' own as the server sees them.
    pub(crate) mapped: [SocketAddr; 2],
}

/// What the servers gave, RTP first.
pub(crate) struct Gathered {
    /// One pair for each family that we know them of.
    pub(crate) public: Vec<[SocketAddr; 2]>,
    pub(crate) relayed: Option<Relayed>,
    pub(crate) keeper: Keeper,
}

/// The task that keeps what was gathered. Dropped, it gives the relay back.
pub(crate) struct Keeper {
    stop: Option<oneshot::Sender<()>>,
    task: Option<JoinHandle<Option<Kept>>>,
}

impl fmt::Debug for Keeper {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Keeper")
    }
}

impl Keeper {
    /// End the task, and go on with what it kept.
    pub(crate) async fn hand_over(mut self) -> Kept {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        match self.task.take() {
            Some(task) => task.await.ok().flatten().unwrap_or_default(),
            None => Kept::default(),
        }
    }
}

/// The search for what the servers give.
pub(crate) type Gathering = Pin<Box<dyn Future<Output = Gathered> + Send>>;

/// What the servers gave for each stream of a call that they were asked for.
pub(crate) struct CallGathered {
    pub(crate) audio: Option<Gathered>,
    pub(crate) video: Option<Gathered>,
}

pub(crate) type CallGathering = Pin<Box<dyn Future<Output = CallGathered> + Send>>;

/// Both at the same time: two streams take no longer than one. `None` when there is nothing to ask.
pub(crate) fn together(
    audio: Option<Gathering>,
    video: Option<Gathering>,
) -> Option<CallGathering> {
    async fn one(gathering: Option<Gathering>) -> Option<Gathered> {
        Some(gathering?.await)
    }
    (audio.is_some() || video.is_some()).then(|| {
        Box::pin(async move {
            let (audio, video) = tokio::join!(one(audio), one(video));
            CallGathered { audio, video }
        }) as CallGathering
    })
}

/// Ask `servers` for the public addresses of `sockets` and for a relay. What one of the sockets does
/// not get in time is left out for both: a far end could not be told of only one. Before that,
/// `network` is asked for a way to IPv4, if `sockets` have none. A relay is asked for
/// `both` addresses, or for the one of IPv4.
pub(crate) fn gather(
    sockets: [MediaSocket; 2],
    network: Network,
    servers: IceServers,
    both: bool,
    tls: Option<TurnTls>,
    patience: Patience,
    leaving: Leaving,
) -> Gathering {
    let (stop, stopped) = oneshot::channel();
    let (ready, found) = oneshot::channel();
    let task = tokio::spawn(keep(
        sockets, network, servers, both, tls, patience, leaving, ready, stopped,
    ));
    let keeper = Keeper {
        stop: Some(stop),
        task: Some(task),
    };
    Box::pin(async move {
        let (public, relayed) = found.await.unwrap_or_default();
        Gathered {
            public,
            relayed,
            keeper,
        }
    })
}

type Found = (Vec<[SocketAddr; 2]>, Option<Relayed>);

/// The questions to the STUN server at one address, one from each socket.
struct Questions {
    server: SocketAddr,
    open: [Option<Binding>; 2],
    public: [Option<SocketAddr>; 2],
}

impl Questions {
    fn new(server: SocketAddr, now: Instant) -> Questions {
        let ask = || Binding::new(server, random_transaction(), Timing::default(), now);
        Questions {
            server,
            open: [Some(ask()), Some(ask())],
            public: [None; 2],
        }
    }

    /// Send what is due, and say when more is.
    async fn send_due(&mut self, sockets: &[MediaSocket; 2]) -> Result<Option<Instant>, String> {
        let mut wake = None;
        for (binding, socket) in self.open.iter_mut().zip(sockets) {
            let Some(binding) = binding else { continue };
            loop {
                match binding.poll(Instant::now()) {
                    Step::Send(request) => {
                        let sent = socket.send_to(request, self.server).await;
                        sent.map_err(|e| e.to_string())?;
                    }
                    Step::Wait(until) => {
                        wake = wake.into_iter().chain([until]).min();
                        break;
                    }
                    Step::TimedOut => return Err("the STUN server did not answer".to_string()),
                }
            }
        }
        Ok(wake)
    }

    /// Whether the datagram was an answer; an error is the server's no.
    fn receive(
        &mut self,
        component: u8,
        from: SocketAddr,
        datagram: &[u8],
    ) -> Result<bool, String> {
        let at = usize::from(component - 1);
        let answer = self.open[at]
            .as_mut()
            .and_then(|binding| binding.receive(from, datagram));
        let Some(answer) = answer else {
            return Ok(false);
        };
        self.open[at] = None;
        self.public[at] = Some(answer.map_err(|e| e.to_string())?);
        match self.addresses() {
            Some(both) if !both.iter().all(is_usable) => {
                Err(format!("the STUN server gave {both:?}"))
            }
            _ => Ok(true),
        }
    }

    fn addresses(&self) -> Option<[SocketAddr; 2]> {
        Some([self.public[0]?, self.public[1]?])
    }
}

/// In a description, others would mean a call on hold or a stream that is refused.
fn is_usable(address: &SocketAddr) -> bool {
    !address.ip().is_unspecified() && !address.ip().is_multicast() && address.port() != 0
}

/// A server may give an address of a family that it does not have: coturn takes the one of loopback
/// then. Nobody but the server's own host gets there.
fn leads_nowhere(relayed: &SocketAddr, server: &SocketAddr) -> bool {
    let is_of_a_link = matches!(relayed.ip(), IpAddr::V6(ip) if ip.is_unicast_link_local());
    is_of_a_link || relayed.ip().is_loopback() && !server.ip().is_loopback()
}

/// Where `sockets` can reach the server: at one address of each family at most, IPv4 first. A phone
/// whose SIP goes over IPv6 asks there first, as if it had nothing else.
async fn ways_to(host: &str, port: u16, sockets: &MediaSocket) -> io::Result<Vec<SocketAddr>> {
    let found = lookup(host, port).await?;
    let found: Vec<_> = found.into_iter().map(|at| sockets.plain(at)).collect();
    let of = |family| {
        let is_it = move |at: &SocketAddr| Family::of(at.ip()) == family;
        let known = found.iter().copied().find(is_it);
        known.filter(|_| sockets.reaches(family))
    };
    let mut ways: Vec<_> = [of(Family::V4), of(Family::V6)]
        .into_iter()
        .flatten()
        .collect();
    if sockets.has_ipv4_beside() {
        ways.reverse();
    }
    if ways.is_empty() {
        let why = "no address of a family that we have";
        return Err(io::Error::new(io::ErrorKind::NotFound, why));
    }
    Ok(ways)
}

/// The search for our public addresses: at the STUN server's first address, and at its second when
/// that gives nothing.
#[derive(Default)]
struct Mirror {
    /// The server is not found yet.
    is_sought: bool,
    /// It is asked at both at once, and both answers count.
    takes_both: bool,
    /// Until when the second then holds up the offer.
    second_until: Option<Instant>,
    /// Those that were asked and have not failed.
    asked: Vec<Questions>,
    /// Where it is too, and when it is asked there.
    other: Option<(SocketAddr, Instant)>,
    /// Why there is no public address.
    failed: Vec<String>,
}

impl Mirror {
    fn found(&mut self, ways: io::Result<Vec<SocketAddr>>, now: Instant) {
        self.is_sought = false;
        match ways {
            Ok(ways) => {
                self.second_until = self.takes_both.then(|| now + HEAD_START);
                let mut ways = ways.into_iter();
                let first = ways.next().map(|server| Questions::new(server, now));
                self.asked.extend(first);
                let head_start = if self.takes_both {
                    Duration::ZERO
                } else {
                    HEAD_START
                };
                self.other = ways.next().map(|server| (server, now + head_start));
            }
            Err(e) => self.failed.push(e.to_string()),
        }
    }

    /// Go on. When again, if nothing comes before?
    async fn send_due(&mut self, sockets: &[MediaSocket; 2]) -> Option<Instant> {
        loop {
            let mut wake = None;
            let mut going = Vec::new();
            for mut asked in std::mem::take(&mut self.asked) {
                match asked.send_due(sockets).await {
                    Ok(until) => wake = wake.into_iter().chain(until).min(),
                    Err(why) => {
                        self.failed.push(why);
                        continue;
                    }
                }
                going.push(asked);
            }
            self.asked = going;
            let now = Instant::now();
            match self.other.filter(|_| !self.has_answer()) {
                Some((server, at)) if now >= at || self.asked.is_empty() => {
                    self.other = None;
                    self.asked.push(Questions::new(server, now));
                }
                other => {
                    let second = self.second_until.filter(|until| now < *until);
                    let others = other.map(|(_, at)| at).into_iter().chain(second);
                    return wake.into_iter().chain(others).min();
                }
            }
        }
    }

    /// Whether the datagram was an answer to one of the questions.
    fn receive(&mut self, component: u8, from: SocketAddr, datagram: &[u8]) -> bool {
        for at in 0..self.asked.len() {
            match self.asked[at].receive(component, from, datagram) {
                Ok(false) => {}
                Ok(true) => return true,
                Err(why) => {
                    self.asked.remove(at);
                    self.failed.push(why);
                    return true;
                }
            }
        }
        false
    }

    /// The first that was asked has answered, of those that did not fail, and the second if it still
    /// holds up the offer.
    fn has_answer(&self) -> bool {
        let mut answers = self.asked.iter().map(|asked| asked.addresses().is_some());
        let first = answers.next().unwrap_or(false);
        let waits = self
            .second_until
            .is_some_and(|until| Instant::now() < until);
        first && (!waits || (self.other.is_none() && answers.all(|has| has)))
    }

    /// Whether there is nothing to wait for.
    fn is_over(&self) -> bool {
        let gives_nothing = self.asked.is_empty() && self.other.is_none();
        !self.is_sought && (gives_nothing || self.has_answer())
    }

    /// The time is over.
    fn end(&mut self) {
        let is_open = |asked: &Questions| asked.addresses().is_none();
        if self.is_sought || self.asked.iter().any(is_open) {
            self.failed
                .push("the STUN server took too long".to_string());
        }
        self.is_sought = false;
        self.other = None;
        self.asked.retain(|asked| !is_open(asked));
    }
}

/// A TURN server that can be asked: over TCP and TLS by its connections, RTP's first.
struct Reached {
    server: SocketAddr,
    streams: Option<[Box<dyn TlsStream>; 2]>,
    patience: Patience,
}

/// Which of its addresses a TURN server over UDP is asked at. Over TCP and TLS that is settled while
/// we connect.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum At {
    First,
    /// `reach` gives `None` when there is none.
    Second,
}

async fn reach(
    access: TurnServer,
    tls: Option<TurnTls>,
    sockets: MediaSocket,
    at: At,
    patience: Patience,
) -> io::Result<Option<Reached>> {
    let provider = match (access.transport, &tls) {
        (Transport::Udp | Transport::Tcp, _) => None,
        (Transport::Tls, Some(TurnTls(provider))) => Some((&access.host[..], &**provider)),
        (Transport::Tls, None) => return Err(io::Error::other("the app has no TLS for it")),
    };
    let ways = ways_to(&access.host, access.port, &sockets).await?;
    let (first, second) = (ways[0], ways.get(1).copied());
    let reached = |server, streams| Reached {
        server,
        streams,
        patience,
    };
    if access.transport == Transport::Udp {
        let server = match at {
            At::First => Some(first),
            At::Second => second,
        };
        return Ok(server.map(|server| reached(server, None)));
    }
    let connect = async |server| {
        let one = || line::connect(sockets.written(server), provider, patience);
        let (rtp, rtcp) = tokio::try_join!(one(), one())?;
        Ok(reached(server, Some([rtp, rtcp])))
    };
    let Some(second) = second else {
        return connect(first).await.map(Some);
    };
    // The one that has the start is not given up when the other begins (RFC 8305).
    let mut early = pin!(connect(first));
    let mut late = pin!(connect(second));
    let begun = tokio::time::timeout(HEAD_START, &mut early).await;
    let connected = match begun {
        Ok(Ok(connected)) => Ok(connected),
        Ok(Err(why)) => late.await.map_err(|_| why),
        Err(_) => tokio::select! {
            connected = &mut early => match connected {
                Err(why) => late.await.map_err(|_| why),
                connected => connected,
            },
            connected = &mut late => match connected {
                Err(_) => early.await,
                connected => connected,
            },
        },
    };
    connected.map(Some)
}

/// The search for a relay: among the servers over UDP first, at their first address.
struct Search {
    servers: Vec<TurnServer>,
    tls: Option<TurnTls>,
    sockets: MediaSocket,
    patience: Patience,
    reaching: JoinSet<(usize, io::Result<Option<Reached>>)>,
    /// Which server each question was for. Its place here is the question's number.
    asked: Vec<usize>,
    /// The questions that may still give one, by their number.
    open: Vec<usize>,
    /// When all others are asked, unless they are already.
    go_on_at: Option<Instant>,
    failed: Vec<String>,
}

impl Search {
    fn new(
        servers: Vec<TurnServer>,
        tls: Option<TurnTls>,
        sockets: MediaSocket,
        patience: Patience,
    ) -> Search {
        let is_other = |server: &TurnServer| server.transport != Transport::Udp;
        let has_both = [Family::V4, Family::V6]
            .into_iter()
            .all(|family| sockets.reaches(family));
        let has_more = servers.iter().any(|server| has_both || is_other(server));
        let mut search = Search {
            servers,
            tls,
            sockets,
            patience,
            reaching: JoinSet::new(),
            asked: Vec::new(),
            open: Vec::new(),
            go_on_at: has_more.then(|| Instant::now() + HEAD_START),
            failed: Vec::new(),
        };
        search.begin(At::First);
        search
    }

    /// Reach for all servers over UDP at their first address, or for all that is left: those at
    /// their second, and all others.
    fn begin(&mut self, at: At) {
        for (server, access) in self.servers.iter().enumerate() {
            if access.transport != Transport::Udp && at == At::First {
                continue;
            }
            let (access, tls) = (access.clone(), self.tls.clone());
            let reached = reach(access, tls, self.sockets.clone(), at, self.patience);
            let number = self.asked.len();
            self.asked.push(server);
            self.reaching.spawn(async move { (number, reached.await) });
            self.open.push(number);
        }
    }

    fn reached(&mut self, number: usize, reached: io::Result<Option<Reached>>, kept: &mut Kept) {
        match reached {
            Ok(Some(reached)) => kept.ask(number, &self.servers[self.asked[number]], reached),
            Ok(None) => self.open.retain(|open| *open != number),
            Err(e) => self.fail(number, &e.to_string()),
        }
    }

    fn fail(&mut self, number: usize, why: &str) {
        let TurnServer {
            host,
            port,
            transport,
            ..
        } = &self.servers[self.asked[number]];
        let why = format!("{host}:{port} over {transport:?}: {why}");
        // The same at both of its addresses is said once.
        if !self.failed.contains(&why) {
            self.failed.push(why);
        }
        self.open.retain(|open| *open != number);
    }

    fn is_over(&self) -> bool {
        self.open.is_empty() && self.go_on_at.is_none()
    }

    /// Look at what has come of it, and go on. When to look again, if nothing comes before?
    fn step(&mut self, kept: &mut Kept, now: Instant) -> Option<Instant> {
        let mut won = None;
        let both = kept.both;
        // Has an address of IPv6 only, as the server has no other left.
        let mut spare = None;
        let mut spares = 0;
        let mut heard = false;
        for (at, relay) in kept.others.iter_mut().enumerate() {
            if !self.open.contains(&relay.number) {
                continue;
            }
            let why = match (relay.failure(), relay.relayed()) {
                (Some(why), _) => why.to_string(),
                (None, Some(relayed)) if !relayed.addresses.is_empty() => {
                    if both && relayed.addresses.iter().all(|pair| pair[0].is_ipv6()) {
                        spare = spare.or(Some(at));
                        spares += 1;
                    } else {
                        won = won.or(Some(at));
                    }
                    continue;
                }
                (None, Some(_)) => format!("the TURN server gave {:?}", relay.allocations()),
                (None, None) => {
                    heard |= relay.heard;
                    continue;
                }
            };
            heard |= relay.heard;
            relay.release(now);
            self.fail(relay.number, &why);
        }
        let may_come = self.open.len() > spares;
        if !may_come && self.go_on_at.is_none() {
            won = won.or(spare);
        }
        if let Some(at) = won {
            kept.relay = Some(kept.others.remove(at));
            self.stop(kept, now);
        }
        let at = self.go_on_at?;
        if !may_come || (now >= at && !heard) {
            self.go_on_at = None;
            self.begin(At::Second);
            return None;
        }
        // One that has answered is waited for, unless it fails.
        (!heard).then_some(at)
    }

    /// The call has a relay, or goes without.
    fn stop(&mut self, kept: &mut Kept, now: Instant) {
        self.open.clear();
        self.go_on_at = None;
        self.reaching = JoinSet::new();
        for relay in &mut kept.others {
            relay.release(now);
        }
    }

    /// The time is over.
    fn end(&mut self, kept: &mut Kept) {
        // One with an address of IPv6 only, that others were waited for.
        let is_spare = |relay: &Relay| {
            let given = relay.relayed().filter(|_| relay.failure().is_none());
            self.open.contains(&relay.number) && given.is_some_and(|by| !by.addresses.is_empty())
        };
        if let Some(at) = kept.others.iter().position(is_spare) {
            let relay = kept.others.remove(at);
            self.open.retain(|open| *open != relay.number);
            kept.relay = Some(relay);
        }
        for number in std::mem::take(&mut self.open) {
            self.fail(number, "it took too long");
        }
        self.stop(kept, Instant::now());
        if kept.relay.is_none() && !self.servers.is_empty() {
            tracing::warn!("no relay for this call: {}", self.failed.join("; "));
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn keep(
    sockets: [MediaSocket; 2],
    network: Network,
    servers: IceServers,
    both: bool,
    tls: Option<TurnTls>,
    patience: Patience,
    leaving: Leaving,
    ready: oneshot::Sender<Found>,
    mut stopped: oneshot::Receiver<()>,
) -> Option<Kept> {
    if sockets[0].lacks_ipv4() {
        tokio::select! {
            nat64 = network.nat64(GATHERING) => match nat64 {
                Some(nat64) => sockets[0].translate(nat64),
                None => tracing::info!("we have no IPv4, and the network has no NAT64"),
            },
            _ = &mut stopped => return None,
        }
    }
    let deadline = Instant::now() + GATHERING;
    let mut kept = Kept {
        both,
        _leaving: Some(leaving),
        ..Kept::default()
    };
    let mut ready = Some(ready);
    let mut search = Search::new(servers.turn, tls, sockets[0].clone(), patience);
    let mut mirror = Mirror {
        is_sought: servers.stun.is_some(),
        // The description names the address of SIP's family, and the far end may have IPv4 only.
        takes_both: sockets[0].has_ipv4_beside(),
        ..Mirror::default()
    };
    let mut stun = pin!(async {
        match &servers.stun {
            Some((host, port)) => ways_to(host, *port, &sockets[0]).await,
            None => std::future::pending().await,
        }
    });
    let mut buffers = [vec![0; LARGEST], vec![0; LARGEST]];
    loop {
        let look = search.step(&mut kept, Instant::now());
        let mut wake = kept.send_due(&sockets).await.into_iter().chain(look).min();
        if ready.is_some() {
            let until = mirror.send_due(&sockets).await;
            wake = wake.into_iter().chain(until).min();
            let settled = mirror.is_over() && search.is_over();
            // The call must not lose its relay by a question that the server refuses.
            let deadline = deadline + kept.lost();
            if settled || Instant::now() >= deadline {
                mirror.end();
                search.end(&mut kept);
                let found = conclude(&mut kept, &mut mirror);
                if let Some(ready) = ready.take() {
                    let _ = ready.send(found);
                }
                continue;
            }
            wake = Some(wake.map_or(deadline, |at| at.min(deadline)));
        }
        // Without anything to do it sleeps until something comes.
        let wake = wake.unwrap_or_else(|| Instant::now() + KEPT_ALIVE_EVERY);
        tokio::select! {
            stop = &mut stopped => {
                return match stop {
                    Ok(()) => Some(kept),
                    Err(_) => {
                        kept.leave(sockets.clone()).await;
                        None
                    }
                };
            }
            found = &mut stun, if mirror.is_sought => mirror.found(found, Instant::now()),
            Some(Ok((number, reached))) = search.reaching.join_next() => {
                search.reached(number, reached, &mut kept);
            }
            Some(came) = kept.came.recv() => {
                if let Some((component, from, datagram)) = kept.take(came) {
                    kept.keep_early(component, true, from, datagram);
                }
            }
            came = arrival(&sockets, &mut buffers, wake) => {
                let Some((component, len, from)) = came else { continue };
                let datagram = &buffers[usize::from(component - 1)][..len];
                if mirror.receive(component, from, datagram) {
                    continue;
                }
                let (relayed, from, datagram) = match kept.receive(component, from, datagram) {
                    Received::Data { peer, data } => (true, peer, data),
                    Received::Handled => continue,
                    Received::Other => (false, from, datagram),
                };
                kept.keep_early(component, relayed, from, datagram.to_vec());
            }
        }
    }
}

/// The time to gather is over: what there is, and only that is kept.
fn conclude(kept: &mut Kept, mirror: &mut Mirror) -> Found {
    let relayed = kept.relay.as_ref().and_then(Relay::relayed);
    // Of a connection the server sees another address than of our sockets, and no router needs
    // packets to keep it.
    let over_udp = kept.relay.as_ref().filter(|relay| relay.lines.is_none());
    let mut by_stun = std::mem::take(&mut mirror.asked);
    by_stun.retain(|asked| asked.addresses().is_some());
    let mut public: Vec<_> = by_stun.iter().filter_map(Questions::addresses).collect();
    if public.is_empty() {
        let by_turn = over_udp.and_then(Relay::relayed).map(|by| by.mapped);
        public.extend(by_turn.filter(|both| both.iter().all(is_usable)));
    }
    if public.is_empty() && !mirror.failed.is_empty() {
        let why = mirror.failed.join("; ");
        tracing::warn!("no public address for this call: {why}");
    }
    kept.alive.extend(by_stun.iter().map(|asked| asked.server));
    if let Some(relay) = over_udp
        && !kept.alive.contains(&relay.server)
    {
        kept.alive.push(relay.server);
    }
    if !kept.alive.is_empty() {
        kept.next = Some(Instant::now() + KEPT_ALIVE_EVERY);
    }
    (public, relayed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::UdpSocket;

    #[test]
    fn a_relay_on_the_servers_loopback_leads_nowhere_unless_we_are_there_too() {
        let server = |at: &str| SocketAddr::new(at.parse().unwrap(), 3478);
        let is_lost = |relayed, of| leads_nowhere(&server(relayed), &server(of));
        assert!(is_lost("::1", "192.0.2.1") && is_lost("::1", "2001:db8::1"));
        assert!(is_lost("fe80::1", "192.0.2.1") && is_lost("fe80::1", "127.0.0.1"));
        assert!(!is_lost("::1", "127.0.0.1") && !is_lost("::1", "::1"));
        assert!(is_lost("127.0.0.1", "2001:db8::1") && !is_lost("127.0.0.1", "::1"));
        assert!(!is_lost("2001:db8::1", "192.0.2.1") && !is_lost("fd00::1", "192.0.2.1"));
        assert!(!is_lost("10.0.0.1", "192.0.2.1") && !is_lost("169.254.0.1", "192.0.2.1"));
    }

    /// What comes to the sockets before the media starts is there when it does, in its order.
    #[tokio::test]
    async fn what_comes_early_is_kept_up_to_a_limit() {
        let far = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let (sockets, _waiting) = MediaSocket::bind([127, 0, 0, 1].into()).unwrap();
        let at = |socket: &MediaSocket| SocketAddr::from(([127, 0, 0, 1], socket.port()));
        let [rtp, rtcp] = [at(&sockets[0]), at(&sockets[1])];
        let calls = tokio::sync::watch::Sender::new(1);
        let leaving = Leaving(calls);
        let found = gather(
            sockets,
            Network::default(),
            IceServers::default(),
            false,
            None,
            Patience::AUDIO,
            leaving,
        )
        .await;
        assert!(found.public.is_empty() && found.relayed.is_none());
        far.send_to(b"reports", rtcp).await.unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;
        for n in 0..=MAX_EARLY as u8 {
            far.send_to(&[n], rtp).await.unwrap();
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        let early = found.keeper.hand_over().await.take_early();
        assert_eq!(early.len(), MAX_EARLY);
        assert_eq!(
            (early[0].component, &early[0].datagram[..]),
            (2, &b"reports"[..])
        );
        for (n, early) in (0..).zip(early.iter().skip(1)) {
            assert_eq!((early.component, &early.datagram[..]), (1, &[n][..]));
            assert_eq!(
                (early.from, early.relayed),
                (far.local_addr().unwrap(), false)
            );
        }
    }
}
