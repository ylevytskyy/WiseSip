//! The client of a relay (TURN, RFC 8656), over UDP or a stream.
//!
//! One client asks for one allocation, for one socket of ours: a relayed address of IPv4, and one of
//! IPv6 where the server has any. It keeps them until they are released, and it wraps and unwraps what goes to a peer through it.

use crate::framing::CHANNEL_HEADER;
use crate::stun::attr;
use crate::{Builder, Class, IntegrityError, Message, Timing, TransactionId, long_term_key};
use std::{
    collections::VecDeque,
    fmt,
    net::{IpAddr, SocketAddr},
    time::{Duration, Instant},
};

/// The methods of TURN (RFC 8656 section 17).
pub mod method {
    pub const ALLOCATE: u16 = 3;
    pub const REFRESH: u16 = 4;
    pub const SEND: u16 = 6;
    pub const DATA: u16 = 7;
    pub const CREATE_PERMISSION: u16 = 8;
    pub const CHANNEL_BIND: u16 = 9;
}

/// A permission lasts five minutes (RFC 8656 section 9); a request may take 40 s to be answered.
const PERMISSION_REFRESH: Duration = Duration::from_secs(300 - 60);
/// When to ask again for one that was not renewed.
const PERMISSION_RETRY: Duration = Duration::from_secs(5);
/// A channel lasts ten (section 12).
const CHANNEL_REFRESH: Duration = Duration::from_secs(600 - 60);
/// How long before its end an allocation is refreshed, when it lasts twice that at least.
const ALLOCATION_MARGIN: Duration = Duration::from_secs(60);
/// No lifetime is taken for longer: a server's word must not overflow a clock.
const LONGEST: Duration = Duration::from_secs(3600);
const SHORTEST: Duration = Duration::from_secs(2);
/// The far end's description names the peers: no more addresses than this get a permission.
const MAX_PERMISSIONS: usize = 32;
const MAX_CHANNELS: usize = 16;
/// Datagrams that wait for their permission.
const MAX_HELD: usize = 64;
const FIRST_CHANNEL: u16 = 0x4000;
const UDP: u8 = 17;
const IPV6: u8 = 2;

pub struct TurnConfig {
    /// ASCII, or text that has been through SASLprep already; so is the password.
    pub username: String,
    pub password: String,
    /// Makes a random transaction id for each request.
    pub transactions: Box<dyn FnMut() -> TransactionId + Send>,
    pub timing: Timing,
    /// Ask for an address of IPv6 beside the one of IPv4.
    pub both: bool,
}

/// The addresses of an allocation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Allocation {
    /// Where the relay receives for us: of IPv4, if it gives one.
    pub relayed: SocketAddr,
    /// Where it does too, of IPv6 then.
    pub other: Option<SocketAddr>,
    /// Our address as the server sees it: the public one behind a NAT.
    pub mapped: SocketAddr,
}

/// Why there is no relay, or none any more.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TurnError {
    NoAnswer,
    /// The reason is the server's own words: escape them before showing them.
    Refused {
        code: u16,
        reason: String,
    },
    /// The server answered with something we cannot use.
    Unusable,
    /// The connection to the server has ended.
    Lost(String),
}

impl fmt::Display for TurnError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TurnError::NoAnswer => f.write_str("the TURN server did not answer"),
            TurnError::Refused { code: 401, .. } => {
                f.write_str("the TURN server refused the username or the password")
            }
            TurnError::Refused { code, reason } => {
                write!(f, "the TURN server refused with {code} {reason:?}")
            }
            TurnError::Unusable => f.write_str("the TURN server's answer is not usable"),
            TurnError::Lost(why) => write!(f, "the connection to the TURN server is lost: {why}"),
        }
    }
}

impl std::error::Error for TurnError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TurnState {
    Asking,
    Allocated(Allocation),
    Failed(TurnError),
    Releasing,
    Released,
}

/// What to do now.
#[derive(Debug, PartialEq, Eq)]
pub enum TurnStep {
    /// Send this to the server, and ask again at once.
    Send(Vec<u8>),
    /// Nothing before this time, or at all, unless a datagram arrives.
    Wait(Option<Instant>),
}

/// What a datagram from the server was.
#[derive(Debug, PartialEq, Eq)]
pub enum Received<'a> {
    /// A peer's, through the relay.
    Data { peer: SocketAddr, data: &'a [u8] },
    /// For this client only, or of no use to anybody.
    Handled,
    /// Not TURN: such as the answer to a Binding request to the same server.
    Other,
}

struct Auth {
    realm: String,
    nonce: Vec<u8>,
    key: [u8; 16],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ask {
    /// With `both` for an address of each family, and else for whichever the server gives unasked.
    Allocate {
        both: bool,
    },
    Refresh,
    Release,
    Permit(IpAddr),
    Bind(u16),
}

struct Pending {
    ask: Ask,
    since: Instant,
    id: TransactionId,
    request: Vec<u8>,
    signed: bool,
    /// It was sent again for a new nonce: not a second time.
    renewed: bool,
    sent: u32,
    wait: Duration,
    due: Instant,
}

struct Permission {
    ip: IpAddr,
    granted: bool,
    refused: bool,
    refresh: Option<Instant>,
}

struct Channel {
    number: u16,
    peer: SocketAddr,
    bound: bool,
    refresh: Option<Instant>,
}

pub struct Turn {
    config: TurnConfig,
    auth: Option<Auth>,
    state: TurnState,
    pending: Vec<Pending>,
    refresh: Option<Instant>,
    permissions: Vec<Permission>,
    channels: Vec<Channel>,
    held: VecDeque<(SocketAddr, Vec<u8>)>,
    outgoing: VecDeque<Vec<u8>>,
    lost: Duration,
}

/// What a server may say for a family that it has no address of.
fn is_nowhere(address: &SocketAddr) -> bool {
    address.ip().is_unspecified() || address.port() == 0
}

fn plain(address: SocketAddr) -> SocketAddr {
    SocketAddr::new(address.ip(), address.port())
}

impl Turn {
    /// Begins to ask for the relayed addresses.
    pub fn new(config: TurnConfig, now: Instant) -> Turn {
        let both = config.both;
        let mut turn = Turn {
            config,
            auth: None,
            state: TurnState::Asking,
            pending: Vec::new(),
            refresh: None,
            permissions: Vec::new(),
            channels: Vec::new(),
            held: VecDeque::new(),
            outgoing: VecDeque::new(),
            lost: Duration::ZERO,
        };
        turn.ask(Ask::Allocate { both }, false, now);
        turn
    }

    pub fn state(&self) -> &TurnState {
        &self.state
    }

    /// How long the server took to say that it does not give both addresses.
    pub fn lost(&self) -> Duration {
        self.lost
    }

    pub fn allocation(&self) -> Option<Allocation> {
        match self.state {
            TurnState::Allocated(allocation) => Some(allocation),
            _ => None,
        }
    }

    pub fn poll(&mut self, now: Instant) -> TurnStep {
        if let Some(datagram) = self.outgoing.pop_front() {
            return TurnStep::Send(datagram);
        }
        self.renew(now);
        if let Some(request) = self.repeat(now) {
            return TurnStep::Send(request);
        }
        let refreshes = self
            .permissions
            .iter()
            .map(|permission| permission.refresh)
            .chain(self.channels.iter().map(|channel| channel.refresh))
            .chain([self.refresh])
            .flatten();
        TurnStep::Wait(self.pending.iter().map(|p| p.due).chain(refreshes).min())
    }

    /// Let `ip` send to us through the relay. Without this, or something sent to it, the server
    /// drops what comes from there.
    pub fn permit(&mut self, ip: IpAddr, now: Instant) {
        let is_like = |ours: SocketAddr| ours.is_ipv4() == ip.is_ipv4();
        let usable = |a: Allocation| is_like(a.relayed) || a.other.is_some_and(is_like);
        if !self.allocation().is_some_and(usable)
            || self.permission(ip).is_some()
            || self.permissions.len() >= MAX_PERMISSIONS
        {
            return;
        }
        self.permissions.push(Permission {
            ip,
            granted: false,
            refused: false,
            refresh: None,
        });
        self.ask(Ask::Permit(ip), false, now);
    }

    /// Send `data` to `peer` through the relay, as soon as the server lets us.
    pub fn send(&mut self, peer: SocketAddr, data: &[u8], now: Instant) {
        self.permit(peer.ip(), now);
        if let Some(datagram) = self.wrap(peer, data) {
            self.outgoing.push_back(datagram);
        } else if self.permission(peer.ip()).is_some_and(|p| !p.refused)
            && self.held.len() < MAX_HELD
        {
            self.held.push_back((plain(peer), data.to_vec()));
        }
    }

    /// What to send to the server at once, for it to pass `data` on to `peer`. None when it would
    /// not: there is no permission, or not yet.
    pub fn wrap(&mut self, peer: SocketAddr, data: &[u8]) -> Option<Vec<u8>> {
        let peer = plain(peer);
        self.allocation()?;
        if let Some(channel) = self.channels.iter().find(|c| c.peer == peer && c.bound) {
            let mut datagram = Vec::with_capacity(CHANNEL_HEADER + data.len());
            datagram.extend(channel.number.to_be_bytes());
            datagram.extend(u16::try_from(data.len()).ok()?.to_be_bytes());
            datagram.extend(data);
            return Some(datagram);
        }
        self.permission(peer.ip()).filter(|p| p.granted)?;
        let id = (self.config.transactions)();
        Builder::new(Class::Indication, method::SEND, id)
            .xor_address(attr::XOR_PEER_ADDRESS, peer)
            .attribute(attr::DATA, data)
            .finish(None, false)
            .ok()
    }

    /// Use a channel for `peer`: four bytes more for each datagram instead of 36.
    pub fn bind(&mut self, peer: SocketAddr, now: Instant) {
        let peer = plain(peer);
        if self.allocation().is_none()
            || self.channels.len() >= MAX_CHANNELS
            || self.channels.iter().any(|channel| channel.peer == peer)
        {
            return;
        }
        let number = FIRST_CHANNEL + self.channels.len() as u16;
        self.channels.push(Channel {
            number,
            peer,
            bound: false,
            refresh: None,
        });
        self.ask(Ask::Bind(number), false, now);
    }

    /// Give the relayed addresses back: a request that names no family is for both (RFC 8656 section 8.1).
    pub fn release(&mut self, now: Instant) {
        if matches!(self.state, TurnState::Releasing | TurnState::Released) {
            return;
        }
        // An answer to an Allocate may be on its way: the address is there, and we do not know it.
        let may_exist = self.allocation().is_some()
            || self
                .pending
                .iter()
                .any(|pending| matches!(pending.ask, Ask::Allocate { .. }) && pending.signed);
        self.pending.clear();
        self.permissions.clear();
        self.channels.clear();
        self.held.clear();
        self.outgoing.clear();
        self.refresh = None;
        self.state = TurnState::Released;
        if may_exist {
            self.state = TurnState::Releasing;
            self.ask(Ask::Release, false, now);
        }
    }

    /// The connection to the server has ended: over a stream, the relayed address ends with it.
    pub fn lose(&mut self, why: String) {
        match self.state {
            TurnState::Releasing | TurnState::Released => {
                self.pending.clear();
                self.state = TurnState::Released;
            }
            TurnState::Failed(_) => {}
            TurnState::Asking | TurnState::Allocated(_) => self.fail(TurnError::Lost(why)),
        }
    }

    /// Whether the server has said that it passes on what we send to `ip`. If it does not renew that, it drops
    /// what we send in the meantime.
    pub fn is_permitted(&self, ip: IpAddr) -> bool {
        self.permission(ip).is_some_and(|p| p.granted)
    }

    fn permission(&self, ip: IpAddr) -> Option<&Permission> {
        self.permissions.iter().find(|p| p.ip == ip)
    }

    /// Ask the server for something: what goes out is in `pending`, due now.
    fn ask(&mut self, ask: Ask, renewed: bool, now: Instant) {
        let id = (self.config.transactions)();
        let new = |method| Builder::new(Class::Request, method, id);
        let request = match ask {
            Ask::Allocate { both } => {
                let new = new(method::ALLOCATE);
                let new = new.attribute(attr::REQUESTED_TRANSPORT, &[UDP, 0, 0, 0]);
                match both {
                    true => new.attribute(attr::ADDITIONAL_ADDRESS_FAMILY, &[IPV6, 0, 0, 0]),
                    false => new,
                }
            }
            Ask::Refresh => new(method::REFRESH),
            Ask::Release => new(method::REFRESH).attribute(attr::LIFETIME, &[0; 4]),
            // The port says nothing here.
            Ask::Permit(ip) => new(method::CREATE_PERMISSION)
                .xor_address(attr::XOR_PEER_ADDRESS, SocketAddr::new(ip, 0)),
            Ask::Bind(number) => {
                let Some(channel) = self.channels.iter().find(|c| c.number == number) else {
                    return;
                };
                let [high, low] = number.to_be_bytes();
                new(method::CHANNEL_BIND)
                    .attribute(attr::CHANNEL_NUMBER, &[high, low, 0, 0])
                    .xor_address(attr::XOR_PEER_ADDRESS, channel.peer)
            }
        };
        let request = match &self.auth {
            Some(auth) => request
                .attribute(attr::USERNAME, self.config.username.as_bytes())
                .attribute(attr::REALM, auth.realm.as_bytes())
                .attribute(attr::NONCE, &auth.nonce)
                .finish(Some(&auth.key), false),
            None => request.finish(None, false),
        };
        // Only a user name of nearly 64 KiB is too long.
        let Ok(request) = request else {
            self.fail(TurnError::Unusable);
            return;
        };
        self.pending.push(Pending {
            ask,
            since: now,
            id,
            request,
            signed: self.auth.is_some(),
            renewed,
            sent: 0,
            wait: self.config.timing.first_wait,
            due: now,
        });
    }

    /// Ask again for what would end soon.
    fn renew(&mut self, now: Instant) {
        let due = |at: &mut Option<Instant>| at.take_if(|at| *at <= now).is_some();
        let mut asks = Vec::new();
        if due(&mut self.refresh) {
            asks.push(Ask::Refresh);
        }
        for permission in &mut self.permissions {
            if due(&mut permission.refresh) {
                asks.push(Ask::Permit(permission.ip));
            }
        }
        for channel in &mut self.channels {
            if due(&mut channel.refresh) {
                asks.push(Ask::Bind(channel.number));
            }
        }
        for ask in asks {
            self.ask(ask, false, now);
        }
    }

    /// The next request to send (again); what was sent often enough is given up.
    fn repeat(&mut self, now: Instant) -> Option<Vec<u8>> {
        let timing = self.config.timing;
        while let Some(at) = self.pending.iter().position(|p| p.due <= now) {
            let pending = &mut self.pending[at];
            if pending.sent < timing.requests {
                pending.sent += 1;
                let wait = if pending.sent == timing.requests {
                    timing.first_wait.saturating_mul(timing.last_wait)
                } else {
                    pending.wait
                };
                pending.wait = pending.wait.saturating_mul(2);
                pending.due = now + wait.min(LONGEST);
                return Some(pending.request.clone());
            }
            let given_up = self.pending.swap_remove(at);
            self.refused(given_up.ask, TurnError::NoAnswer, now);
        }
        None
    }

    fn fail(&mut self, why: TurnError) {
        self.pending.clear();
        self.permissions.clear();
        self.channels.clear();
        self.held.clear();
        self.outgoing.clear();
        self.refresh = None;
        self.state = TurnState::Failed(why);
    }

    /// `ask` came to nothing.
    fn refused(&mut self, ask: Ask, why: TurnError, now: Instant) {
        match ask {
            Ask::Allocate { .. } | Ask::Refresh => self.fail(why),
            Ask::Release => self.state = TurnState::Released,
            // Another peer may still be allowed. One that was allowed may only have met a bad moment
            // of the server's; any other, or one it forbids now, is not asked for again.
            Ask::Permit(ip) => {
                let forbidden = matches!(why, TurnError::Refused { code: 403, .. });
                let had = |p: &&mut Permission| p.ip == ip && p.granted && !forbidden;
                if let Some(permission) = self.permissions.iter_mut().find(had) {
                    permission.refresh = Some(now + PERMISSION_RETRY);
                    return;
                }
                if let Some(permission) = self.permissions.iter_mut().find(|p| p.ip == ip) {
                    (permission.granted, permission.refused) = (false, true);
                }
                self.held.retain(|(peer, _)| peer.ip() != ip);
            }
            // The permission still carries what goes to this peer. Its number stays taken.
            Ask::Bind(number) => {
                if let Some(channel) = self.channels.iter_mut().find(|c| c.number == number) {
                    channel.bound = false;
                }
            }
        }
    }

    /// Take a datagram that came from the server.
    pub fn receive<'a>(&mut self, datagram: &'a [u8], now: Instant) -> Received<'a> {
        if let [0x40..=0x4f, _, _, _, ..] = datagram {
            return self.channel_data(datagram);
        }
        let Ok(message) = Message::parse(datagram) else {
            return Received::Other;
        };
        match (message.method(), message.class()) {
            (method::DATA, Class::Indication) => self.data(&message),
            (_, Class::Success | Class::Error) => {
                let Some(at) = (self.pending.iter())
                    .position(|p| p.id == message.transaction() && p.method() == message.method())
                else {
                    return match message.method() {
                        method::ALLOCATE..=method::CHANNEL_BIND => Received::Handled,
                        _ => Received::Other,
                    };
                };
                self.answer(at, &message, now);
                Received::Handled
            }
            _ => Received::Other,
        }
    }

    fn channel_data<'a>(&self, datagram: &'a [u8]) -> Received<'a> {
        let (head, rest) = datagram.split_at(CHANNEL_HEADER);
        let number = u16::from_be_bytes([head[0], head[1]]);
        let length = usize::from(u16::from_be_bytes([head[2], head[3]]));
        // It may come before the answer that says the channel is there.
        let channel = self.channels.iter().find(|c| c.number == number);
        match (channel, rest.get(..length)) {
            (Some(channel), Some(data)) => Received::Data {
                peer: channel.peer,
                data,
            },
            _ => Received::Handled,
        }
    }

    fn data<'a>(&self, message: &Message<'a>) -> Received<'a> {
        let peer = message.xor_address(attr::XOR_PEER_ADDRESS);
        match (peer, message.attribute(attr::DATA)) {
            (Some(peer), Some(data)) if self.permission(peer.ip()).is_some() => {
                Received::Data { peer, data }
            }
            _ => Received::Handled,
        }
    }

    /// The answer to the pending request at `at`.
    fn answer(&mut self, at: usize, message: &Message, now: Instant) {
        let signed = self.pending[at].signed;
        let integrity = self
            .auth
            .as_ref()
            .filter(|_| signed)
            .map(|auth| message.check_integrity(&auth.key));
        let code = message.error_code();
        match (integrity, message.class()) {
            (Some(Err(IntegrityError::Wrong)), _) => return,
            // An error may come from a server that has forgotten the key.
            (Some(Err(IntegrityError::Missing)), Class::Success) => return,
            _ => {}
        }
        let pending = self.pending.swap_remove(at);
        if message.class() == Class::Success {
            return match message.unknown_required(&KNOWN).is_empty() {
                true => self.granted(pending.ask, message, now),
                false => self.refused(pending.ask, TurnError::Unusable, now),
            };
        }
        let Some((code, reason)) = code else {
            return self.refused(pending.ask, TurnError::Unusable, now);
        };
        let again = match code {
            401 => !pending.signed,
            438 => pending.signed && !pending.renewed,
            _ => false,
        };
        if again && self.learn(message) {
            return self.ask(pending.ask, code == 438, now);
        }
        // It cannot give both, or does not know the question: coturn says 508 when it has an
        // `external-ip`.
        if pending.ask == (Ask::Allocate { both: true }) && matches!(code, 400 | 420 | 440 | 508) {
            self.lost = now.saturating_duration_since(pending.since);
            return self.ask(Ask::Allocate { both: false }, false, now);
        }
        self.refused(pending.ask, TurnError::Refused { code, reason }, now);
    }

    /// Take the realm and the nonce that the server wants.
    fn learn(&mut self, message: &Message) -> bool {
        let realm = message
            .attribute(attr::REALM)
            .and_then(|realm| std::str::from_utf8(realm).ok())
            .or(self.auth.as_ref().map(|auth| auth.realm.as_str()));
        let (Some(realm), Some(nonce)) = (realm, message.attribute(attr::NONCE)) else {
            return false;
        };
        self.auth = Some(Auth {
            key: long_term_key(&self.config.username, realm, &self.config.password),
            realm: realm.to_string(),
            nonce: nonce.to_vec(),
        });
        true
    }

    fn granted(&mut self, ask: Ask, message: &Message, now: Instant) {
        match ask {
            Ask::Allocate { .. } => {
                let given: Vec<_> = message.xor_addresses(attr::XOR_RELAYED_ADDRESS).collect();
                let of = |ipv4| {
                    let is_it = |at: &&SocketAddr| at.is_ipv4() == ipv4 && !is_nowhere(at);
                    given.iter().find(is_it).copied()
                };
                let (ipv4, ipv6) = (of(true), of(false));
                let (Some(relayed), Some(mapped)) = (ipv4.or(ipv6), message.xor_mapped_address())
                else {
                    return self.fail(TurnError::Unusable);
                };
                self.state = TurnState::Allocated(Allocation {
                    relayed,
                    other: ipv6.filter(|_| ipv4.is_some()),
                    mapped,
                });
                self.refresh = Some(now + refresh_after(message));
            }
            Ask::Refresh => self.refresh = Some(now + refresh_after(message)),
            Ask::Release => self.state = TurnState::Released,
            Ask::Permit(ip) => {
                if let Some(permission) = self.permissions.iter_mut().find(|p| p.ip == ip) {
                    permission.granted = true;
                    permission.refresh = Some(now + PERMISSION_REFRESH);
                }
                for (peer, data) in std::mem::take(&mut self.held) {
                    match self.wrap(peer, &data) {
                        Some(datagram) => self.outgoing.push_back(datagram),
                        None => self.held.push_back((peer, data)),
                    }
                }
            }
            Ask::Bind(number) => {
                if let Some(channel) = self.channels.iter_mut().find(|c| c.number == number) {
                    channel.bound = true;
                    channel.refresh = Some(now + CHANNEL_REFRESH);
                }
            }
        }
    }
}

impl Pending {
    fn method(&self) -> u16 {
        match self.ask {
            Ask::Allocate { .. } => method::ALLOCATE,
            Ask::Refresh | Ask::Release => method::REFRESH,
            Ask::Permit(_) => method::CREATE_PERMISSION,
            Ask::Bind(_) => method::CHANNEL_BIND,
        }
    }
}

/// When to refresh an allocation, by the lifetime that the server gives it: 10 minutes if it does
/// not say.
fn refresh_after(message: &Message) -> Duration {
    let seconds = message
        .attribute(attr::LIFETIME)
        .and_then(|value| <[u8; 4]>::try_from(value).ok())
        .map_or(600, u32::from_be_bytes);
    let lifetime = Duration::from_secs(seconds.into()).clamp(SHORTEST, LONGEST);
    lifetime.saturating_sub(ALLOCATION_MARGIN).max(lifetime / 2)
}

/// The attributes that an answer may carry without spoiling it.
const KNOWN: [u16; 9] = [
    attr::MAPPED_ADDRESS,
    attr::USERNAME,
    attr::ERROR_CODE,
    attr::CHANNEL_NUMBER,
    attr::LIFETIME,
    attr::REALM,
    attr::NONCE,
    attr::XOR_RELAYED_ADDRESS,
    attr::XOR_MAPPED_ADDRESS,
];
