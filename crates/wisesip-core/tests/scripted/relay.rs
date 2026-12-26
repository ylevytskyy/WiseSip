//! A TURN server on the loopback interface, for the user `anna` with the password `secret-word`.

use super::within;
use std::{
    collections::{HashMap, HashSet},
    net::{IpAddr, SocketAddr},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU32, Ordering},
    },
    time::Duration,
};
use tokio::{net::UdpSocket, task::JoinHandle};
use wisesip_core::TurnServer;
use wisesip_ice::{
    Builder, Class, Message, TransactionId, long_term_key,
    stun::{BINDING, attr},
    turn::method::*,
};

pub const PASSWORD: &str = "secret-word";
const REALM: &str = "example.org";

struct Allocation {
    socket: Arc<UdpSocket>,
    peers: Arc<Mutex<Peers>>,
    task: JoinHandle<()>,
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
}

pub struct Relay {
    pub port: u16,
    state: Arc<Mutex<State>>,
    /// Seconds that an allocation lasts.
    pub lifetime: Arc<AtomicU32>,
    task: JoinHandle<()>,
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.task.abort();
        for (_, allocation) in self.state.lock().unwrap().open.drain() {
            allocation.task.abort();
        }
    }
}

impl Relay {
    pub async fn new() -> Relay {
        let socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let port = socket.local_addr().unwrap().port();
        let state = Arc::<Mutex<State>>::default();
        let lifetime = Arc::new(AtomicU32::new(600));
        let task = tokio::spawn(serve(socket, state.clone(), lifetime.clone()));
        Relay {
            port,
            state,
            lifetime,
            task,
        }
    }

    pub fn access(&self) -> TurnServer {
        TurnServer {
            host: "127.0.0.1".into(),
            port: self.port,
            username: "anna".into(),
            password: PASSWORD.into(),
        }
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

async fn serve(socket: Arc<UdpSocket>, state: Arc<Mutex<State>>, lifetime: Arc<AtomicU32>) {
    let key = long_term_key("anna", REALM, PASSWORD);
    let mut buf = [0u8; 4096];
    loop {
        let (n, from) = socket.recv_from(&mut buf).await.unwrap();
        let datagram = &buf[..n];
        state.lock().unwrap().datagrams += 1;
        if datagram[0] & 0xC0 == 0x40 {
            let number = u16::from_be_bytes([datagram[0], datagram[1]]);
            let length = usize::from(u16::from_be_bytes([datagram[2], datagram[3]]));
            pass(&state, from, &datagram[4..4 + length], |peers| {
                peers.channels.get(&number).copied()
            });
            continue;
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
                pass(&state, from, data, |peers| {
                    peers.permitted.contains(&peer.ip()).then_some(peer)
                });
            }
            continue;
        }
        let method = message.method();
        let answer = |class| Builder::new(class, method, message.transaction());
        if message.check_integrity(&key).is_err() {
            let no = answer(Class::Error)
                .attribute(attr::ERROR_CODE, &[0, 0, 4, 1, b'N', b'o'])
                .attribute(attr::REALM, REALM.as_bytes())
                .attribute(attr::NONCE, b"nonce")
                .finish(None, false)
                .unwrap();
            socket.send_to(&no, from).await.unwrap();
            continue;
        }
        state.lock().unwrap().asked.push(method);
        let mut yes = answer(Class::Success);
        let lasts = lifetime.load(Ordering::Relaxed).to_be_bytes();
        match method {
            ALLOCATE => {
                let relay = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
                let peers = Arc::<Mutex<Peers>>::default();
                let task = tokio::spawn(hear(relay.clone(), peers.clone(), socket.clone(), from));
                yes = yes
                    .xor_address(attr::XOR_RELAYED_ADDRESS, relay.local_addr().unwrap())
                    .xor_address(attr::XOR_MAPPED_ADDRESS, from)
                    .attribute(attr::LIFETIME, &lasts);
                let mut state = state.lock().unwrap();
                state.allocated += 1;
                let allocation = Allocation {
                    socket: relay,
                    peers,
                    task,
                };
                state.open.insert(from, allocation);
            }
            REFRESH => {
                let ends = message.attribute(attr::LIFETIME) == Some(&[0; 4][..]);
                let mut state = state.lock().unwrap();
                if ends && let Some(allocation) = state.open.remove(&from) {
                    allocation.task.abort();
                    state.released += 1;
                }
                let lasts = if ends { [0; 4] } else { lasts };
                yes = yes.attribute(attr::LIFETIME, &lasts);
            }
            _ => {
                let peer = peer_of(&message).unwrap();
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
        socket.send_to(&yes, from).await.unwrap();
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
    if let Some(to) = to {
        let _ = allocation.socket.try_send_to(data, to);
        state.passed += 1;
    }
}

/// Give the client what comes to its relayed address from those it lets in.
async fn hear(
    relay: Arc<UdpSocket>,
    peers: Arc<Mutex<Peers>>,
    server: Arc<UdpSocket>,
    client: SocketAddr,
) {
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
        let _ = server.send_to(&framed, client).await;
    }
}
