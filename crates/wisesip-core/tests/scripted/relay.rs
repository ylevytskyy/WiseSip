//! A TURN server on the loopback interface, for the user `anna` with the password `secret-word`:
//! over UDP, or over TCP, which is also what a TLS provider that does nothing talks to.

use super::within;
use std::{
    collections::{HashMap, HashSet},
    net::{IpAddr, SocketAddr},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream, UdpSocket, tcp::OwnedReadHalf},
    sync::mpsc,
    task::JoinHandle,
};
use wisesip_core::{Transport, TurnServer};
use wisesip_ice::{
    Builder, Class, Message, TransactionId, long_term_key,
    stun::{BINDING, attr},
    turn::method::*,
};

pub const PASSWORD: &str = "secret-word";
const REALM: &str = "example.org";

struct Allocation {
    /// Of IPv4, and perhaps one of IPv6.
    sockets: Vec<Arc<UdpSocket>>,
    peers: Arc<Mutex<Peers>>,
    tasks: Vec<JoinHandle<()>>,
}

impl Drop for Allocation {
    fn drop(&mut self) {
        self.tasks.iter().for_each(JoinHandle::abort);
    }
}

#[derive(Default)]
struct Peers {
    permitted: HashSet<IpAddr>,
    channels: HashMap<u16, SocketAddr>,
}

#[derive(Default)]
struct State {
    open: HashMap<SocketAddr, Allocation>,
    /// The method of every request that had the right password.
    asked: Vec<u16>,
    datagrams: usize,
    /// Binding indications: what keeps a router's mapping.
    kept_alive: HashSet<SocketAddr>,
    allocated: usize,
    released: usize,
    /// What it passed on to a peer.
    passed: usize,
    /// Those that were ever made, and the task of each.
    connections: Vec<JoinHandle<()>>,
}

/// How the server reaches its clients.
#[derive(Clone)]
enum Door {
    Udp(Arc<UdpSocket>),
    Stream(mpsc::UnboundedSender<Vec<u8>>),
}

impl Door {
    async fn send(&self, message: &[u8], to: SocketAddr) {
        match self {
            Door::Udp(socket) => {
                let _ = socket.send_to(message, to).await;
            }
            Door::Stream(out) => {
                let mut message = message.to_vec();
                message.resize(message.len().next_multiple_of(4), 0);
                let _ = out.send(message);
            }
        }
    }
}

/// What the requests are answered by.
#[derive(Clone)]
struct Server {
    state: Arc<Mutex<State>>,
    lifetime: Arc<AtomicU32>,
    delay: Arc<AtomicU32>,
    most: Arc<AtomicU32>,
    of_ipv6: Arc<AtomicU32>,
    ipv6_for: Arc<AtomicU32>,
    of_nowhere: Arc<AtomicBool>,
    refuses_both: Arc<AtomicU32>,
    out_of_ipv4: Arc<AtomicBool>,
}

pub struct Relay {
    /// Where the client asks it. What it relays from is `127.0.0.1`, and `::1` for [`Relay::of_ipv6`].
    pub at: IpAddr,
    pub port: u16,
    pub transport: Transport,
    state: Arc<Mutex<State>>,
    /// Seconds that an allocation lasts.
    pub lifetime: Arc<AtomicU32>,
    /// Milliseconds that it takes for an answer.
    pub delay: Arc<AtomicU32>,
    /// How many allocations it gives before it is full.
    pub most: Arc<AtomicU32>,
    /// How many addresses of IPv6 it has to give. Without any it is a server that does not know the
    /// question.
    pub of_ipv6: Arc<AtomicU32>,
    /// Whose sockets get them: 0 is anyone's, 1 those of RTP alone, which have even ports, 2 those of
    /// RTCP alone.
    pub ipv6_for: Arc<AtomicU32>,
    /// The address of IPv6 that it names is a link-local one of its own.
    pub of_nowhere: Arc<AtomicBool>,
    /// The code by which it refuses to give both, if that is not 0.
    pub refuses_both: Arc<AtomicU32>,
    /// It has no address of IPv4 left, and says so to whoever asks for both.
    pub out_of_ipv4: Arc<AtomicBool>,
    task: JoinHandle<()>,
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.task.abort();
        self.cut();
    }
}

impl Relay {
    pub async fn new() -> Relay {
        Relay::over(Transport::Udp).await
    }

    pub async fn over(transport: Transport) -> Relay {
        Relay::at(([127, 0, 0, 1], 0).into(), transport).await
    }

    pub async fn at(address: SocketAddr, transport: Transport) -> Relay {
        let server = Server {
            state: Arc::default(),
            lifetime: Arc::new(AtomicU32::new(600)),
            delay: Arc::default(),
            most: Arc::new(AtomicU32::new(u32::MAX)),
            of_ipv6: Arc::default(),
            ipv6_for: Arc::default(),
            of_nowhere: Arc::default(),
            refuses_both: Arc::default(),
            out_of_ipv4: Arc::default(),
        };
        let (state, lifetime) = (server.state.clone(), server.lifetime.clone());
        let (delay, most) = (server.delay.clone(), server.most.clone());
        let (of_ipv6, refuses_both) = (server.of_ipv6.clone(), server.refuses_both.clone());
        let out_of_ipv4 = server.out_of_ipv4.clone();
        let (ipv6_for, of_nowhere) = (server.ipv6_for.clone(), server.of_nowhere.clone());
        let (port, task) = if transport == Transport::Udp {
            let socket = UdpSocket::bind(address).await.unwrap();
            let port = socket.local_addr().unwrap().port();
            (port, tokio::spawn(serve(Arc::new(socket), server)))
        } else {
            let listener = TcpListener::bind(address).await.unwrap();
            let port = listener.local_addr().unwrap().port();
            (port, tokio::spawn(accept(listener, server)))
        };
        Relay {
            at: address.ip(),
            port,
            transport,
            state,
            lifetime,
            delay,
            most,
            of_ipv6,
            ipv6_for,
            of_nowhere,
            refuses_both,
            out_of_ipv4,
            task,
        }
    }

    pub fn access(&self) -> TurnServer {
        TurnServer {
            host: self.at.to_string(),
            port: self.port,
            transport: self.transport,
            username: "anna".into(),
            password: PASSWORD.into(),
        }
    }

    /// How many connections there ever were.
    pub fn connections(&self) -> usize {
        self.state.lock().unwrap().connections.len()
    }

    /// How many of them are open.
    pub fn open_connections(&self) -> usize {
        let state = self.state.lock().unwrap();
        let open = state.connections.iter().filter(|c| !c.is_finished());
        open.count()
    }

    /// Close every connection, and with it what it had.
    pub fn cut(&self) {
        let mut state = self.state.lock().unwrap();
        for connection in &state.connections {
            connection.abort();
        }
        state.open.clear();
    }

    pub fn count(&self, method: u16) -> usize {
        let state = self.state.lock().unwrap();
        state.asked.iter().filter(|m| **m == method).count()
    }

    /// How many allocations there were, and how many the client gave back.
    pub fn allocations(&self) -> (usize, usize) {
        let state = self.state.lock().unwrap();
        (state.allocated, state.released)
    }

    /// Where the client's own sockets are.
    pub fn clients(&self) -> Vec<SocketAddr> {
        self.state.lock().unwrap().open.keys().copied().collect()
    }

    pub fn datagrams(&self) -> usize {
        self.state.lock().unwrap().datagrams
    }

    /// The sockets whose mapping was kept.
    pub fn kept_alive(&self) -> usize {
        self.state.lock().unwrap().kept_alive.len()
    }

    pub fn passed(&self) -> usize {
        self.state.lock().unwrap().passed
    }

    /// Wait until the client has given back all there were, which must be `count`.
    pub async fn gives_back(&self, count: usize) {
        let back = async {
            while self.allocations() != (count, count) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        let back = within(Duration::from_secs(3), back).await;
        back.unwrap_or_else(|| panic!("allocated, released: {:?}", self.allocations()));
    }
}

fn peer_of(message: &Message) -> Option<SocketAddr> {
    message.xor_address(attr::XOR_PEER_ADDRESS)
}

async fn serve(socket: Arc<UdpSocket>, server: Server) {
    let mut buf = [0u8; 4096];
    loop {
        let (n, from) = socket.recv_from(&mut buf).await.unwrap();
        server
            .take(&buf[..n], from, &Door::Udp(socket.clone()))
            .await;
    }
}

async fn accept(listener: TcpListener, server: Server) {
    loop {
        let (stream, from) = listener.accept().await.unwrap();
        let connection = tokio::spawn(connected(stream, from, server.clone()));
        server.state.lock().unwrap().connections.push(connection);
    }
}

async fn connected(stream: TcpStream, from: SocketAddr, server: Server) {
    let (mut reader, mut writer) = stream.into_split();
    let (out, mut outgoing) = mpsc::unbounded_channel::<Vec<u8>>();
    let door = Door::Stream(out);
    let read = async {
        while let Some(message) = next_message(&mut reader).await {
            server.take(&message, from, &door).await;
        }
    };
    let write = async {
        while let Some(message) = outgoing.recv().await {
            if writer.write_all(&message).await.is_err() {
                return;
            }
        }
    };
    tokio::select! {
        () = read => {}
        () = write => {}
    }
}

/// Cut by the standard, not by the code under test.
async fn next_message(stream: &mut OwnedReadHalf) -> Option<Vec<u8>> {
    let mut message = vec![0; 4];
    stream.read_exact(&mut message).await.ok()?;
    let length = usize::from(u16::from_be_bytes([message[2], message[3]]));
    let (whole, padded) = match message[0] >> 6 {
        1 => (4 + length, 4 + length.next_multiple_of(4)),
        _ => (20 + length, 20 + length),
    };
    message.resize(padded, 0);
    stream.read_exact(&mut message[4..]).await.ok()?;
    message.truncate(whole);
    Some(message)
}

impl Server {
    async fn take(&self, datagram: &[u8], from: SocketAddr, door: &Door) {
        let state = &self.state;
        state.lock().unwrap().datagrams += 1;
        if datagram[0] & 0xC0 == 0x40 {
            let number = u16::from_be_bytes([datagram[0], datagram[1]]);
            let length = usize::from(u16::from_be_bytes([datagram[2], datagram[3]]));
            pass(state, from, &datagram[4..4 + length], |peers| {
                peers.channels.get(&number).copied()
            });
            return;
        }
        let message = Message::parse(datagram).unwrap();
        if message.class() == Class::Indication {
            if message.method() == BINDING {
                state.lock().unwrap().kept_alive.insert(from);
            }
            if let (SEND, Some(peer), Some(data)) = (
                message.method(),
                peer_of(&message),
                message.attribute(attr::DATA),
            ) {
                pass(state, from, data, |peers| {
                    peers.permitted.contains(&peer.ip()).then_some(peer)
                });
            }
            return;
        }
        let delay = self.delay.load(Ordering::Relaxed);
        if delay == 0 {
            return self.answer(&message, from, door).await;
        }
        let (server, datagram, door) = (self.clone(), datagram.to_vec(), door.clone());
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(delay.into())).await;
            let message = Message::parse(&datagram).unwrap();
            server.answer(&message, from, &door).await;
        });
    }

    async fn answer(&self, message: &Message<'_>, from: SocketAddr, door: &Door) {
        let Server {
            state, lifetime, ..
        } = self;
        let key = long_term_key("anna", REALM, PASSWORD);
        let method = message.method();
        let answer = |class| Builder::new(class, method, message.transaction());
        if message.check_integrity(&key).is_err() {
            let no = answer(Class::Error)
                .attribute(attr::ERROR_CODE, &[0, 0, 4, 1, b'N', b'o'])
                .attribute(attr::REALM, REALM.as_bytes())
                .attribute(attr::NONCE, b"nonce")
                .finish(None, false)
                .unwrap();
            door.send(&no, from).await;
            return;
        }
        state.lock().unwrap().asked.push(method);
        let full = {
            let given = state.lock().unwrap().allocated;
            method == ALLOCATE && given >= self.most.load(Ordering::Relaxed) as usize
        };
        if full {
            let no = answer(Class::Error)
                .attribute(attr::ERROR_CODE, &[0, 0, 4, 86, b'N', b'o'])
                .finish(Some(&key), false)
                .unwrap();
            door.send(&no, from).await;
            return;
        }
        let both = method == ALLOCATE
            && message.attribute(attr::ADDITIONAL_ADDRESS_FAMILY) == Some(&[2, 0, 0, 0]);
        let refused = self.refuses_both.load(Ordering::Relaxed);
        if both && refused != 0 {
            let code = [0, 0, (refused / 100) as u8, (refused % 100) as u8];
            let no = answer(Class::Error)
                .attribute(attr::ERROR_CODE, &code)
                .finish(Some(&key), false)
                .unwrap();
            door.send(&no, from).await;
            return;
        }
        let mut yes = answer(Class::Success);
        let lasts = lifetime.load(Ordering::Relaxed).to_be_bytes();
        match method {
            ALLOCATE => {
                let left = self.of_ipv6.load(Ordering::Relaxed);
                let mut at = vec!["127.0.0.1:0"];
                if both && self.out_of_ipv4.load(Ordering::Relaxed) {
                    at.clear();
                    yes = yes.attribute(0x8001, &[1, 0, 5, 8]);
                }
                let whose = self.ipv6_for.load(Ordering::Relaxed);
                let is_theirs = whose == 0 || whose == 1 + u32::from(from.port() % 2);
                if both && left > 0 && is_theirs {
                    self.of_ipv6.store(left - 1, Ordering::Relaxed);
                    at.push("[::1]:0");
                }
                let peers = Arc::<Mutex<Peers>>::default();
                let (mut sockets, mut tasks) = (Vec::new(), Vec::new());
                for at in at {
                    let relay = Arc::new(UdpSocket::bind(at).await.unwrap());
                    let hears = hear(relay.clone(), peers.clone(), door.clone(), from);
                    tasks.push(tokio::spawn(hears));
                    let mut named = relay.local_addr().unwrap();
                    if named.is_ipv6() && self.of_nowhere.load(Ordering::Relaxed) {
                        named.set_ip("fe80::1".parse().unwrap());
                    }
                    yes = yes.xor_address(attr::XOR_RELAYED_ADDRESS, named);
                    sockets.push(relay);
                }
                yes = yes
                    .xor_address(attr::XOR_MAPPED_ADDRESS, from)
                    .attribute(attr::LIFETIME, &lasts);
                let mut state = state.lock().unwrap();
                state.allocated += 1;
                let allocation = Allocation {
                    sockets,
                    peers,
                    tasks,
                };
                state.open.insert(from, allocation);
            }
            REFRESH => {
                let ends = message.attribute(attr::LIFETIME) == Some(&[0; 4][..]);
                let mut state = state.lock().unwrap();
                if ends && state.open.remove(&from).is_some() {
                    state.released += 1;
                }
                let lasts = if ends { [0; 4] } else { lasts };
                yes = yes.attribute(attr::LIFETIME, &lasts);
            }
            _ => {
                let peer = peer_of(message).unwrap();
                let state = state.lock().unwrap();
                if let Some(allocation) = state.open.get(&from) {
                    let mut peers = allocation.peers.lock().unwrap();
                    peers.permitted.insert(peer.ip());
                    if let Some(number) = message.attribute(attr::CHANNEL_NUMBER) {
                        let number = u16::from_be_bytes([number[0], number[1]]);
                        peers.channels.insert(number, peer);
                    }
                }
            }
        }
        let yes = yes.finish(Some(&key), false).unwrap();
        door.send(&yes, from).await;
    }
}

fn pass(
    state: &Mutex<State>,
    from: SocketAddr,
    data: &[u8],
    to: impl FnOnce(&Peers) -> Option<SocketAddr>,
) {
    let mut state = state.lock().unwrap();
    let Some(allocation) = state.open.get(&from) else {
        return;
    };
    let to = to(&allocation.peers.lock().unwrap());
    let Some(to) = to else { return };
    let mut sockets = allocation.sockets.iter();
    let of_family = |s: &&Arc<UdpSocket>| s.local_addr().unwrap().is_ipv4() == to.is_ipv4();
    if let Some(socket) = sockets.find(of_family) {
        let _ = socket.try_send_to(data, to);
        state.passed += 1;
    }
}

/// Give the client what comes to its relayed address from those it lets in.
async fn hear(relay: Arc<UdpSocket>, peers: Arc<Mutex<Peers>>, door: Door, client: SocketAddr) {
    let mut buf = [0u8; 4096];
    loop {
        let Ok((n, from)) = relay.recv_from(&mut buf).await else {
            continue;
        };
        let channel = {
            let peers = peers.lock().unwrap();
            if !peers.permitted.contains(&from.ip()) {
                continue;
            }
            let mut channels = peers.channels.iter();
            channels.find(|(_, peer)| **peer == from).map(|(n, _)| *n)
        };
        let framed = match channel {
            Some(number) => {
                let length = (n as u16).to_be_bytes();
                [&number.to_be_bytes()[..], &length, &buf[..n]].concat()
            }
            None => Builder::new(Class::Indication, DATA, TransactionId([7; 12]))
                .xor_address(attr::XOR_PEER_ADDRESS, from)
                .attribute(attr::DATA, &buf[..n])
                .finish(None, false)
                .unwrap(),
        };
        door.send(&framed, client).await;
    }
}
