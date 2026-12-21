//! What the gateway does with each datagram: register apps, and pass SIP between apps and the
//! PBX without keeping transaction state (RFC 3261 section 16.11: a stateless proxy).

use std::{
    collections::{HashMap, VecDeque},
    net::{IpAddr, SocketAddr},
    time::{Duration, Instant},
};

use tokio::sync::mpsc;
use wisesip_sip::{Headers, Method, Request, Response, SipMessage, Via, parse};

use crate::{
    bindings::{Bindings, MAX_EXPIRES},
    config::source_key,
    digest,
    upstream::{UpstreamWire, WIRE_BRANCH},
    wake::{self, Kept, Waiting, WakeEvent, WakeMessage},
};

const NONCE_LIFETIME: Duration = Duration::from_secs(300);
const NONCE_LIMIT: usize = 1024;
/// Challenges one source address may have outstanding; past it the source's own oldest goes.
const NONCES_PER_SOURCE: usize = 16;
const BRANCH_COOKIE: &str = "z9hG4bK";

/// How many INVITEs the gateway keeps for sleeping apps, and how fast new ones may come.
#[derive(Debug, Clone, Copy)]
pub struct KeptLimits {
    pub per_user: usize,
    pub total: usize,
    pub per_window: usize,
    pub window: Duration,
}

impl Default for KeptLimits {
    fn default() -> Self {
        KeptLimits {
            per_user: 3,
            total: 256,
            per_window: 30,
            window: Duration::from_secs(10),
        }
    }
}

/// An app the gateway knows: the realm of its account at the PBX and its HA1.
#[derive(Debug, Clone)]
pub struct User {
    pub realm: String,
    pub ha1: String,
}

/// Datagrams to send: where to, and what.
pub type Out = Vec<(SocketAddr, Vec<u8>)>;

pub struct Core {
    public_host: String,
    port: u16,
    pbx: SocketAddr,
    pub users: HashMap<String, User>,
    pub bindings: Bindings,
    /// Open challenges: when each was issued and to which source address.
    nonces: HashMap<String, (Instant, IpAddr)>,
    /// Calls that wait for a sleeping app, and where the pushes for them are asked for.
    waiting: Waiting,
    wake_events: Option<mpsc::UnboundedSender<WakeMessage>>,
    limits: KeptLimits,
    /// When the PBX's recent new INVITEs for sleeping apps came (the only source that is let in).
    recent_invites: VecDeque<Instant>,
    /// The socket's registrations at the PBX: their responses are not the proxy's.
    wire: Option<UpstreamWire>,
}

/// The user part of a `sip:user@host` URI.
fn user_of(uri: &str) -> &str {
    let rest = uri.split_once(':').map_or(uri, |(_, rest)| rest);
    rest.split('@').next().unwrap_or(rest)
}

/// The text after the `<` that opens the address of a name-addr. A `<` inside a quoted display
/// name (where `\` escapes the next character) is part of the name, which the sender chooses.
fn after_angle(value: &str) -> Option<&str> {
    let (mut quoted, mut escaped) = (false, false);
    for (i, c) in value.char_indices() {
        match c {
            _ if escaped => escaped = false,
            '\\' if quoted => escaped = true,
            '"' => quoted = !quoted,
            '<' if !quoted => return Some(&value[i + 1..]),
            _ => {}
        }
    }
    None
}

fn is_via(name: &str) -> bool {
    name.eq_ignore_ascii_case("Via") || name.eq_ignore_ascii_case("v")
}

fn is_contact(name: &str) -> bool {
    name.eq_ignore_ascii_case("Contact") || name.eq_ignore_ascii_case("m")
}

fn to_vec(headers: &Headers) -> Vec<(String, String)> {
    headers
        .iter()
        .map(|(n, v)| (n.to_string(), v.to_string()))
        .collect()
}

fn from_vec(list: Vec<(String, String)>) -> Headers {
    let mut headers = Headers::new();
    for (name, value) in list {
        headers.push(name, value);
    }
    headers
}

/// Split the first element off a Via header value (elements are separated by commas).
fn split_first(value: &str) -> (&str, Option<&str>) {
    match value.split_once(',') {
        Some((first, rest)) => (first.trim(), Some(rest.trim()).filter(|r| !r.is_empty())),
        None => (value.trim(), None),
    }
}

/// Remove the top Via from `list` and return it.
fn pop_top_via(list: &mut Vec<(String, String)>) -> Option<String> {
    let at = list.iter().position(|(n, _)| is_via(n))?;
    let (first, rest) = {
        let (first, rest) = split_first(&list[at].1);
        (first.to_string(), rest.map(str::to_string))
    };
    match rest {
        Some(rest) => list[at].1 = rest,
        None => {
            list.remove(at);
        }
    }
    Some(first)
}

/// The top Via of `list`, replaced by `new`.
fn replace_top_via(list: &mut [(String, String)], new: &str) {
    if let Some(entry) = list.iter_mut().find(|(n, _)| is_via(n)) {
        let rest = split_first(&entry.1).1.map(str::to_string);
        entry.1 = match rest {
            Some(rest) => format!("{new}, {rest}"),
            None => new.to_string(),
        };
    }
}

fn parse_via(element: &str) -> Option<Via> {
    let mut headers = Headers::new();
    headers.push("Via", element);
    headers.via().ok()?.into_iter().next()
}

/// 64-bit FNV-1a in hex: a branch that depends only on the branch it answers.
fn fnv(text: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in text.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{hash:016x}")
}

fn socket_addr(host: &str, port: u16) -> Option<SocketAddr> {
    // IP literals only: a name would need a blocking lookup on the receive path.
    let host = host.trim_start_matches('[').trim_end_matches(']');
    host.parse::<IpAddr>()
        .ok()
        .map(|ip| SocketAddr::new(ip, port))
}

/// Where a response goes: the `received` and `rport` of a Via when it has them, else its sent-by.
fn via_target(via: &Via) -> Option<SocketAddr> {
    let param = |name: &str| {
        via.params
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .and_then(|(_, v)| v.clone())
    };
    let host = param("received").unwrap_or_else(|| via.host.clone());
    let port = param("rport")
        .and_then(|p| p.parse().ok())
        .or(via.port)
        .unwrap_or(5060);
    socket_addr(&host, port)
}

impl Core {
    pub fn new(public_host: String, port: u16, pbx: SocketAddr) -> Core {
        Core {
            public_host,
            port,
            pbx,
            users: HashMap::new(),
            bindings: Bindings::default(),
            nonces: HashMap::new(),
            waiting: Waiting::default(),
            wake_events: None,
            limits: KeptLimits::default(),
            recent_invites: VecDeque::new(),
            wire: None,
        }
    }

    /// From now on a call for an enrolled user with no live binding is kept, and `events` is told
    /// to push.
    pub fn set_wake(&mut self, events: mpsc::UnboundedSender<WakeMessage>) {
        self.wake_events = Some(events);
    }

    /// The wire of the gateway's own registrations at the PBX.
    pub fn set_kept_limits(&mut self, limits: KeptLimits) {
        self.limits = limits;
    }

    pub fn set_wire(&mut self, wire: UpstreamWire) {
        self.wire = Some(wire);
    }

    /// The call is refused with 480 unless it was taken meanwhile (the app registered, the
    /// caller cancelled): then nothing is sent.
    pub fn refuse_wake(&mut self, call_id: &str) -> Out {
        let Some(kept) = self.waiting.take_call(call_id) else {
            return Vec::new();
        };
        Self::reply(&kept.request, kept.src, 480, "Temporarily Unavailable")
    }

    /// Pass the calls that waited for `user` to the app that has registered since.
    pub fn deliver_kept(&mut self, user: &str, now: Instant) -> Out {
        let mut out = Vec::new();
        for kept in self.waiting.take_user(user) {
            out.extend(self.request(kept.request, kept.src, now));
        }
        out
    }

    /// A request of the PBX for an enrolled user whose app has no binding (RFC 3261 sections 9.2
    /// and 16.2 for the 100 and the CANCEL).
    fn keep_for_wake(
        &mut self,
        request: Request,
        src: SocketAddr,
        user: &str,
        now: Instant,
    ) -> Out {
        let call_id = request.headers.call_id().unwrap_or("").to_string();
        match request.method {
            Method::Invite if call_id.is_empty() => Self::reply(&request, src, 400, "Bad Request"),
            Method::Invite if self.waiting.has(&call_id) => {
                // A retransmission: the first 100 may be lost.
                Self::reply(&request, src, 100, "Trying")
            }
            Method::Invite if !self.admit_new_invite(user, now) => {
                tracing::warn!(user, "INVITE refused: too many kept calls or too fast");
                Self::reply(&request, src, 503, "Service Unavailable")
            }
            Method::Invite => {
                let (caller, caller_name, video) = wake::describe(&request);
                let answer = Self::reply(&request, src, 100, "Trying");
                let event = WakeEvent {
                    user: user.to_string(),
                    call_id: call_id.clone(),
                    caller,
                    caller_name,
                    video,
                };
                self.waiting.add(Kept {
                    request,
                    src,
                    user: user.to_string(),
                    call_id,
                });
                if let Some(events) = &self.wake_events {
                    let _ = events.send(WakeMessage::Call(event));
                }
                answer
            }
            Method::Cancel => match self.waiting.take_call(&call_id) {
                Some(kept) => {
                    let mut out = Self::reply(&request, src, 200, "OK");
                    out.extend(Self::reply(
                        &kept.request,
                        kept.src,
                        487,
                        "Request Terminated",
                    ));
                    out
                }
                None => Self::reply(&request, src, 481, "Call/Transaction Does Not Exist"),
            },
            Method::Ack => Vec::new(),
            _ => Self::reply(&request, src, 480, "Temporarily Unavailable"),
        }
    }

    /// Whether a new INVITE for `user` may be kept: under the caps and the rate. An admitted
    /// INVITE counts against the rate.
    fn admit_new_invite(&mut self, user: &str, now: Instant) -> bool {
        while self
            .recent_invites
            .front()
            .is_some_and(|t| now.duration_since(*t) >= self.limits.window)
        {
            self.recent_invites.pop_front();
        }
        if self.recent_invites.len() >= self.limits.per_window
            || self.waiting.len() >= self.limits.total
            || self.waiting.count_user(user) >= self.limits.per_user
        {
            return false;
        }
        self.recent_invites.push_back(now);
        true
    }

    pub fn handle(&mut self, datagram: &[u8], src: SocketAddr, now: Instant) -> Out {
        match parse(datagram) {
            Ok(SipMessage::Request(request)) => self.request(request, src, now),
            Ok(SipMessage::Response(response)) => self.response(response, src, now),
            Err(error) => {
                tracing::debug!(%src, %error, "datagram dropped: not SIP");
                Vec::new()
            }
        }
    }

    fn reply(request: &Request, src: SocketAddr, status: u16, reason: &str) -> Out {
        if request.method == Method::Ack {
            return Vec::new();
        }
        let response = Response::for_request(request, status, reason);
        vec![(src, SipMessage::Response(response).to_bytes())]
    }

    fn host_port(&self) -> String {
        let host = &self.public_host;
        if host.contains(':') && !host.starts_with('[') {
            format!("[{host}]:{}", self.port)
        } else {
            format!("{host}:{}", self.port)
        }
    }

    fn own_via(&self, direction: char, incoming_top: &str) -> String {
        let seen = parse_via(incoming_top)
            .and_then(|v| v.branch().map(str::to_string))
            .unwrap_or_default();
        format!(
            "SIP/2.0/UDP {};branch={BRANCH_COOKIE}gw{direction}{}",
            self.host_port(),
            fnv(&format!("{direction}{seen}"))
        )
    }

    fn contact_for(&self, user: &str, binding_id: u64) -> String {
        format!("sip:{user}@{};wsb={binding_id}", self.host_port())
    }

    /// Put `uri` in place of the URI of the first Contact header.
    fn replace_contact(list: &mut [(String, String)], uri: &str) {
        let Some(entry) = list.iter_mut().find(|(n, _)| is_contact(n)) else {
            return;
        };
        let mut one = Headers::new();
        one.push("Contact", entry.1.clone());
        let Some(old) = one.contact().ok().and_then(|c| c.into_iter().next()) else {
            return;
        };
        let old = old.uri.as_str();
        entry.1 = match after_angle(&entry.1) {
            // The first contact has no `<>`; the `<` belongs to a later one.
            Some(_) if entry.1.trim_start().starts_with(old) => entry.1.replacen(old, uri, 1),
            // The quoted name before the address may hold the same text: it stays as it is.
            Some(rest) => {
                let before = &entry.1[..entry.1.len() - rest.len()];
                format!("{before}{}", rest.replacen(old, uri, 1))
            }
            None => format!("<{uri}>"),
        };
    }

    fn request(&mut self, mut request: Request, src: SocketAddr, now: Instant) -> Out {
        if request.method == Method::Register {
            return self.register(&request, src, now);
        }
        let from_app = self.bindings.user_at(src, now).map(str::to_string);
        let from_pbx = from_app.is_none() && src == self.pbx;
        if from_app.is_none() && !from_pbx {
            return Self::reply(&request, src, 403, "Forbidden");
        }
        if from_pbx {
            let user = user_of(request.uri.as_str()).to_string();
            // A call that is kept stays in this path (its CANCEL, its retransmissions) until it
            // is passed on, even if its app has registered meanwhile.
            let kept = request
                .headers
                .call_id()
                .is_some_and(|c| self.waiting.has(c));
            if self.wake_events.is_some()
                && self.users.contains_key(&user)
                && (kept || !self.bindings.is_live(&user, now))
            {
                return self.keep_for_wake(request, src, &user, now);
            }
        }
        let mut list = to_vec(&request.headers);
        // Max-Forwards (RFC 3261 section 16.6, step 3).
        let hops = list
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case("Max-Forwards"))
            .and_then(|(_, v)| v.trim().parse::<u32>().ok());
        match hops {
            Some(0) => return Self::reply(&request, src, 483, "Too Many Hops"),
            Some(n) => {
                if let Some(entry) = list
                    .iter_mut()
                    .find(|(n, _)| n.eq_ignore_ascii_case("Max-Forwards"))
                {
                    entry.1 = (n - 1).to_string();
                }
            }
            None => list.push(("Max-Forwards".into(), "69".into())),
        }
        let Some(top) = list
            .iter()
            .find(|(n, _)| is_via(n))
            .map(|(_, v)| split_first(v).0.to_string())
        else {
            return Vec::new();
        };
        let target = if let Some(user) = &from_app {
            // The app's own Via learns where the request really came from (RFC 3581), so the
            // responses find it behind a NAT; the Contact is hidden from the PBX.
            let kept: Vec<&str> = top
                .split(';')
                .filter(|p| {
                    let name = p.split('=').next().unwrap_or("").trim();
                    !name.eq_ignore_ascii_case("received") && !name.eq_ignore_ascii_case("rport")
                })
                .collect();
            let marked = format!(
                "{};received={};rport={}",
                kept.join(";"),
                src.ip(),
                src.port()
            );
            replace_top_via(&mut list, &marked);
            if let Some(binding) = self.bindings.get(user, now) {
                let hidden = self.contact_for(user, binding.id);
                Self::replace_contact(&mut list, &hidden);
            }
            list.insert(0, ("Via".into(), self.own_via('a', &top)));
            self.pbx
        } else {
            let user = user_of(request.uri.as_str()).to_string();
            let Some(binding) = self.bindings.get(&user, now) else {
                return Self::reply(&request, src, 480, "Temporarily Unavailable");
            };
            request.uri = wisesip_sip::Uri::new(binding.contact.clone());
            let addr = binding.addr;
            list.insert(0, ("Via".into(), self.own_via('p', &top)));
            addr
        };
        request.headers = from_vec(list);
        vec![(target, SipMessage::Request(request).to_bytes())]
    }

    /// The gateway's own socket: a stateless hop can address a response to itself (a PBX that
    /// adds no Via of its own hands the gateway's Via back to it).
    fn is_self(&self, src: SocketAddr) -> bool {
        src.port() == self.port
            && (src.ip().is_loopback()
                || self
                    .public_host
                    .parse::<IpAddr>()
                    .is_ok_and(|ip| ip == src.ip()))
    }

    fn response(&self, mut response: Response, src: SocketAddr, now: Instant) -> Out {
        // Only the PBX and the apps bound here answer: a response from anyone else is never relayed.
        if src != self.pbx && !self.is_self(src) && self.bindings.user_at(src, now).is_none() {
            tracing::debug!(%src, "response dropped: neither the PBX nor a bound app");
            return Vec::new();
        }
        if let Some(wire) = &self.wire
            && response
                .headers
                .via()
                .ok()
                .and_then(|v| v.first().and_then(|v| v.branch().map(str::to_string)))
                .is_some_and(|b| b.starts_with(WIRE_BRANCH))
        {
            wire.deliver(response);
            return Vec::new();
        }
        let mut list = to_vec(&response.headers);
        let Some(top) = pop_top_via(&mut list) else {
            return Vec::new();
        };
        let ours = parse_via(&top)
            .is_some_and(|v| v.host == self.public_host && v.port == Some(self.port));
        if !ours {
            tracing::debug!(%src, "response dropped: its top Via is not the gateway's");
            return Vec::new();
        }
        let from_app = self.bindings.user_at(src, now).map(str::to_string);
        if let Some(user) = from_app.clone()
            && let Some(binding) = self.bindings.get(&user, now)
        {
            let hidden = self.contact_for(&user, binding.id);
            Self::replace_contact(&mut list, &hidden);
        }
        let Some(next) = list
            .iter()
            .find(|(n, _)| is_via(n))
            .and_then(|(_, v)| parse_via(split_first(v).0))
            .map(|v| via_target(&v))
        else {
            return Vec::new();
        };
        // A next Via that is not an IP literal is never looked up. The request that made it came
        // from the PBX, so the answer of a bound app goes back there.
        let Some(next) = next.or(from_app.map(|_| self.pbx)) else {
            return Vec::new();
        };
        response.headers = from_vec(list);
        vec![(next, SipMessage::Response(response).to_bytes())]
    }

    /// A source that asks for more challenges than NONCES_PER_SOURCE loses its own oldest, so one
    /// address cannot push the challenges of others out of the table. Residual: the source is the
    /// datagram's address and UDP source addresses can be spoofed, so a flood from many spoofed
    /// addresses still reaches the global cap, where the oldest challenge is dropped.
    fn issue_nonce(&mut self, src: IpAddr, now: Instant) -> Option<String> {
        self.nonces
            .retain(|_, (issued, _)| now.duration_since(*issued) < NONCE_LIFETIME);
        let mine: Vec<(&String, Instant)> = self
            .nonces
            .iter()
            .filter(|(_, (_, from))| *from == src)
            .map(|(n, (t, _))| (n, *t))
            .collect();
        if mine.len() >= NONCES_PER_SOURCE {
            let oldest = mine
                .iter()
                .min_by_key(|(_, t)| *t)
                .map(|(n, _)| (*n).clone())?;
            self.nonces.remove(&oldest);
        }
        if self.nonces.len() >= NONCE_LIMIT {
            let oldest = self
                .nonces
                .iter()
                .min_by_key(|(_, (t, _))| *t)
                .map(|(n, _)| n.clone())?;
            self.nonces.remove(&oldest);
        }
        let nonce = digest::fresh_nonce().ok()?;
        self.nonces.insert(nonce.clone(), (now, src));
        Some(nonce)
    }

    fn register(&mut self, request: &Request, src: SocketAddr, now: Instant) -> Out {
        let Ok(to) = request.headers.to() else {
            return Vec::new();
        };
        let user = user_of(to.uri.as_str()).to_string();
        let Some(known) = self.users.get(&user).cloned() else {
            return Self::reply(request, src, 403, "Forbidden");
        };
        let authorized = request
            .headers
            .get("Authorization")
            .and_then(digest::parse_authorization)
            .filter(|a| a.username == user && a.realm == known.realm)
            .filter(|a| {
                self.nonces
                    .get(&a.nonce)
                    .is_some_and(|(issued, _)| now.duration_since(*issued) < NONCE_LIFETIME)
            })
            .is_some_and(|a| {
                digest::verify(&a, "REGISTER", &known.ha1) && {
                    // One answer per challenge.
                    self.nonces.remove(&a.nonce);
                    true
                }
            });
        if !authorized {
            let Some(nonce) = self.issue_nonce(source_key(src.ip()), now) else {
                return Self::reply(request, src, 500, "Server Error");
            };
            let mut response = Response::for_request(request, 401, "Unauthorized");
            response
                .headers
                .push("WWW-Authenticate", digest::challenge(&known.realm, &nonce));
            return vec![(src, SipMessage::Response(response).to_bytes())];
        }
        let raw_contact = request.headers.get("Contact").map(str::trim);
        let header_expires = request
            .headers
            .get("Expires")
            .and_then(|v| v.trim().parse::<u32>().ok());
        let mut response = Response::for_request(request, 200, "OK");
        if raw_contact == Some("*") {
            if header_expires != Some(0) {
                return Self::reply(request, src, 400, "Bad Request");
            }
            self.bindings.remove(&user);
            response.headers.push("Expires", "0");
            return vec![(src, SipMessage::Response(response).to_bytes())];
        }
        let Some(contact) = request
            .headers
            .contact()
            .ok()
            .and_then(|c| c.into_iter().next())
        else {
            return Self::reply(request, src, 400, "Bad Request");
        };
        let asked = contact
            .params
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case("expires"))
            .and_then(|(_, v)| v.as_deref()?.trim().parse().ok())
            .or(header_expires)
            .unwrap_or(MAX_EXPIRES);
        let granted = if asked == 0 {
            self.bindings.remove(&user);
            0
        } else {
            self.bindings
                .set(&user, src, contact.uri.as_str(), asked, now)
                .1
        };
        response.headers.push(
            "Contact",
            format!("<{}>;expires={granted}", contact.uri.as_str()),
        );
        response.headers.push("Expires", granted.to_string());
        let out = vec![(src, SipMessage::Response(response).to_bytes())];
        if granted > 0
            && self.waiting.has_user(&user)
            && let Some(events) = &self.wake_events
        {
            // The app is awake: the calls that waited for it go on their way in a moment.
            let _ = events.send(WakeMessage::Registered(user));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pbx() -> SocketAddr {
        "127.0.0.1:5070".parse().unwrap()
    }

    fn request(method: &str, branch: &str, extra: &str) -> Vec<u8> {
        format!(
            "{method} sip:b@127.0.0.1:5090 SIP/2.0\r\nVia: SIP/2.0/UDP 127.0.0.1:5070;branch=z9hG4bK{branch}\r\n\
             Max-Forwards: 70\r\nFrom: \"Ann\" <sip:a@pbx>;tag=1\r\nTo: <sip:b@pbx>\r\nCall-ID: call-1\r\n\
             CSeq: 1 {method}\r\nContent-Length: 0\r\n{extra}\r\n"
        )
        .into_bytes()
    }

    fn statuses(out: &Out) -> Vec<u16> {
        out.iter()
            .filter_map(|(_, bytes)| match parse(bytes) {
                Ok(SipMessage::Response(r)) => Some(r.status),
                _ => None,
            })
            .collect()
    }

    fn core(enrolled: bool) -> (Core, mpsc::UnboundedReceiver<WakeMessage>) {
        let mut core = Core::new("127.0.0.1".into(), 5090, pbx());
        if enrolled {
            core.users.insert(
                "b".into(),
                User {
                    realm: "r".into(),
                    ha1: "h".into(),
                },
            );
        }
        let (events, inbox) = mpsc::unbounded_channel();
        core.set_wake(events);
        (core, inbox)
    }

    #[test]
    fn the_hidden_contact_replaces_the_address_and_not_the_text_of_the_quoted_name() {
        let hidden = |contact: &str| {
            let mut list = vec![("Contact".to_string(), contact.to_string())];
            Core::replace_contact(&mut list, "sip:gw");
            list.remove(0).1
        };
        assert_eq!(
            hidden(r#""x \" <sip:b@app>" <sip:b@app>;expires=60"#),
            r#""x \" <sip:b@app>" <sip:gw>;expires=60"#
        );
        assert_eq!(hidden("Bob <sip:b@app;ob>;q=1"), "Bob <sip:gw>;q=1");
        assert_eq!(hidden("sip:b@app"), "<sip:gw>");
        assert_eq!(hidden("sip:b@app, <sip:b@app2>"), "sip:gw, <sip:b@app2>");
    }

    #[test]
    fn a_kept_invite_is_answered_100_once_pushed_once_and_a_cancel_ends_it_with_200_and_487() {
        let (mut core, mut inbox) = core(true);
        let now = Instant::now();
        let first = core.handle(&request("INVITE", "one", ""), pbx(), now);
        let again = core.handle(&request("INVITE", "one", ""), pbx(), now);
        assert_eq!((statuses(&first), statuses(&again)), (vec![100], vec![100]));
        let Ok(WakeMessage::Call(call)) = inbox.try_recv() else {
            panic!("no push was asked for");
        };
        assert_eq!(
            (
                call.user.as_str(),
                call.caller.as_str(),
                call.caller_name.as_str(),
                call.video
            ),
            ("b", "a", "Ann", false)
        );
        assert!(
            inbox.try_recv().is_err(),
            "a retransmission asked for a second push"
        );

        let cancelled = core.handle(&request("CANCEL", "one", ""), pbx(), now);
        assert_eq!(statuses(&cancelled), vec![200, 487]);
        assert!(
            core.refuse_wake("call-1").is_empty(),
            "nothing left to refuse"
        );
        let late = core.handle(&request("CANCEL", "one", ""), pbx(), now);
        assert_eq!(statuses(&late), vec![481]);
    }

    #[test]
    fn a_kept_invite_is_refused_with_480_once_and_a_user_who_is_not_enrolled_gets_480_at_once() {
        let (mut core, _inbox) = core(true);
        let now = Instant::now();
        core.handle(&request("INVITE", "one", ""), pbx(), now);
        assert!(
            core.handle(&request("ACK", "one", ""), pbx(), now)
                .is_empty()
        );
        assert_eq!(statuses(&core.refuse_wake("call-1")), vec![480]);
        assert!(core.refuse_wake("call-1").is_empty());

        let (mut stranger, mut inbox) = self::core(false);
        let out = stranger.handle(&request("INVITE", "two", ""), pbx(), now);
        assert_eq!(statuses(&out), vec![480]);
        assert!(inbox.try_recv().is_err());
    }

    #[test]
    fn an_offer_with_an_m_video_line_asks_for_a_video_push() {
        let (mut core, mut inbox) = core(true);
        let body = "v=0\r\nm=audio 4000 RTP/AVP 0\r\nm=video 4002 RTP/AVP 96\r\n";
        let mut message = request("INVITE", "v", "Content-Type: application/sdp\r\n");
        message.truncate(message.len() - 2);
        message
            .extend_from_slice(format!("Content-Length: {}\r\n\r\n{body}", body.len()).as_bytes());
        let message = String::from_utf8(message)
            .unwrap()
            .replacen("Content-Length: 0\r\n", "", 1);
        core.handle(message.as_bytes(), pbx(), Instant::now());
        let Ok(WakeMessage::Call(call)) = inbox.try_recv() else {
            panic!("no push was asked for");
        };
        assert!(call.video);
    }

    fn answer(second_via: &str) -> Vec<u8> {
        format!(
            "SIP/2.0 200 OK\r\nVia: SIP/2.0/UDP 127.0.0.1:5090;branch=z9hG4bKgwpabc\r\n\
             Via: SIP/2.0/UDP {second_via};branch=z9hG4bKx\r\nFrom: <sip:a@pbx>;tag=1\r\n\
             To: <sip:b@pbx>;tag=2\r\nCall-ID: call-1\r\nCSeq: 1 INVITE\r\nContent-Length: 0\r\n\r\n"
        )
        .into_bytes()
    }

    #[test]
    fn a_response_from_the_pbx_goes_to_its_next_via_and_one_from_a_stranger_is_dropped() {
        let (mut core, _inbox) = core(true);
        let now = Instant::now();
        let from_pbx = core.handle(&answer("192.0.2.9:5060"), pbx(), now);
        assert_eq!(from_pbx.len(), 1, "the control case: the PBX is answered");
        assert_eq!(from_pbx[0].0, "192.0.2.9:5060".parse().unwrap());
        let stranger: SocketAddr = "198.51.100.7:4000".parse().unwrap();
        let out = core.handle(&answer("192.0.2.9:5060"), stranger, now);
        assert!(
            out.is_empty(),
            "a response from a foreign source was relayed"
        );
    }

    #[test]
    fn a_next_via_that_is_a_name_is_never_resolved_and_the_pbx_gets_the_answer_of_a_bound_app() {
        let (mut core, _inbox) = core(true);
        let now = Instant::now();
        let app: SocketAddr = "127.0.0.1:6001".parse().unwrap();
        core.bindings.set("b", app, "sip:b@127.0.0.1:6001", 60, now);
        // The request that made this Via came from the PBX: the answer goes back there.
        // "localhost" resolves at once on every host: it would show up as the target if looked up.
        let out = core.handle(&answer("localhost:5060"), app, now);
        assert_eq!(out.len(), 1, "the PBX got no answer: {out:?}");
        assert_eq!(out[0].0, pbx());
        // From anyone else (the PBX itself included) a name is still dropped, never resolved.
        let out = core.handle(&answer("localhost:5060"), pbx(), now);
        assert!(out.is_empty(), "a host name in a Via was resolved: {out:?}");
    }

    /// An INVITE of the PBX for `user` with Call-ID `call`.
    fn invite_for(user: &str, call: &str) -> Vec<u8> {
        format!(
            "INVITE sip:{user}@127.0.0.1:5090 SIP/2.0\r\nVia: SIP/2.0/UDP 127.0.0.1:5070;branch=z9hG4bK{call}\r\n\
             Max-Forwards: 70\r\nFrom: \"Ann\" <sip:a@pbx>;tag=1\r\nTo: <sip:{user}@pbx>\r\nCall-ID: {call}\r\n\
             CSeq: 1 INVITE\r\nContent-Length: 0\r\n\r\n"
        )
        .into_bytes()
    }

    #[test]
    fn the_invite_past_the_cap_of_kept_calls_for_a_user_is_refused_and_asks_for_no_push() {
        let (mut core, mut inbox) = core(true);
        core.set_kept_limits(KeptLimits {
            per_user: 2,
            total: 100,
            per_window: 100,
            window: Duration::from_secs(10),
        });
        let now = Instant::now();
        for call in ["c1", "c2"] {
            let out = core.handle(&invite_for("b", call), pbx(), now);
            assert_eq!(statuses(&out), vec![100]);
            assert!(matches!(inbox.try_recv(), Ok(WakeMessage::Call(_))));
        }
        let third = core.handle(&invite_for("b", "c3"), pbx(), now);
        assert_eq!(statuses(&third), vec![503]);
        assert!(
            inbox.try_recv().is_err(),
            "a push was asked for the refused call"
        );
        // A retransmission of a kept call is not a new call.
        let again = core.handle(&invite_for("b", "c1"), pbx(), now);
        assert_eq!(statuses(&again), vec![100]);
    }

    #[test]
    fn the_invite_past_the_total_cap_is_refused_for_any_user_and_a_freed_place_is_taken_again() {
        let (mut core, mut inbox) = core(true);
        for user in ["x", "y"] {
            core.users.insert(
                user.into(),
                User {
                    realm: "r".into(),
                    ha1: "h".into(),
                },
            );
        }
        core.set_kept_limits(KeptLimits {
            per_user: 5,
            total: 2,
            per_window: 100,
            window: Duration::from_secs(10),
        });
        let now = Instant::now();
        assert_eq!(
            statuses(&core.handle(&invite_for("b", "c1"), pbx(), now)),
            vec![100]
        );
        assert_eq!(
            statuses(&core.handle(&invite_for("x", "c2"), pbx(), now)),
            vec![100]
        );
        assert_eq!(
            statuses(&core.handle(&invite_for("y", "c3"), pbx(), now)),
            vec![503]
        );
        while inbox.try_recv().is_ok() {}
        core.refuse_wake("c1");
        assert_eq!(
            statuses(&core.handle(&invite_for("y", "c4"), pbx(), now)),
            vec![100]
        );
    }

    #[test]
    fn more_new_invites_than_the_rate_allows_in_the_window_are_refused_until_it_has_passed() {
        let (mut core, mut inbox) = core(true);
        core.set_kept_limits(KeptLimits {
            per_user: 100,
            total: 100,
            per_window: 3,
            window: Duration::from_secs(10),
        });
        let now = Instant::now();
        for n in 0..3 {
            let out = core.handle(&invite_for("b", &format!("r{n}")), pbx(), now);
            assert_eq!(statuses(&out), vec![100]);
        }
        let fourth = core.handle(&invite_for("b", "r3"), pbx(), now);
        assert_eq!(statuses(&fourth), vec![503]);
        let later = now + Duration::from_secs(11);
        let fifth = core.handle(&invite_for("b", "r4"), pbx(), later);
        assert_eq!(statuses(&fifth), vec![100]);
        let pushes = std::iter::from_fn(|| inbox.try_recv().ok()).count();
        assert_eq!(pushes, 4);
    }

    fn register_from(call: &str, extra: &str) -> Vec<u8> {
        format!(
            "REGISTER sip:gw SIP/2.0\r\nVia: SIP/2.0/UDP 10.0.0.9:5060;branch=z9hG4bK{call}\r\n\
             Max-Forwards: 70\r\nFrom: <sip:b@pbx>;tag=1\r\nTo: <sip:b@pbx>\r\nCall-ID: {call}\r\n\
             CSeq: 1 REGISTER\r\nContact: <sip:b@10.0.0.9:5060>\r\nExpires: 60\r\n\
             {extra}Content-Length: 0\r\n\r\n"
        )
        .into_bytes()
    }

    fn challenge_of(out: &Out) -> String {
        let Ok(SipMessage::Response(r)) = parse(&out[0].1) else {
            panic!("no response");
        };
        assert_eq!(r.status, 401);
        r.headers.get("WWW-Authenticate").unwrap().to_string()
    }

    fn answer_to(challenge: &str, call: &str) -> Vec<u8> {
        use wisesip_sip::digest::{Credentials, authorize_raw, parse_challenge};
        let parsed = parse_challenge(challenge).unwrap();
        let creds = Credentials {
            username: "b".into(),
            password: "pw".into(),
        };
        let header = authorize_raw(&parsed, &creds, "REGISTER", "sip:gw", "cn", 1).unwrap();
        register_from(call, &format!("Authorization: {header}\r\n"))
    }

    #[test]
    fn a_source_that_floods_challenges_cannot_push_out_the_challenge_of_another_source() {
        let (mut core, _inbox) = core(false);
        core.users.insert(
            "b".into(),
            User {
                realm: "r".into(),
                ha1: digest::ha1("b", "r", "pw"),
            },
        );
        let now = Instant::now();
        let phone: SocketAddr = "10.0.0.2:5060".parse().unwrap();
        let attacker: SocketAddr = "10.0.0.66:5060".parse().unwrap();
        let first = challenge_of(&core.handle(&register_from("phone1", ""), phone, now));
        for n in 0..(NONCE_LIMIT * 2) {
            core.handle(&register_from(&format!("flood{n}"), ""), attacker, now);
        }
        let done = core.handle(&answer_to(&first, "phone2"), phone, now);
        assert_eq!(statuses(&done), vec![200]);
    }

    #[test]
    fn an_ipv4_mapped_source_and_its_ipv4_address_share_one_allowance_of_challenges() {
        let (mut core, _inbox) = core(false);
        core.users.insert(
            "b".into(),
            User {
                realm: "r".into(),
                ha1: digest::ha1("b", "r", "pw"),
            },
        );
        let now = Instant::now();
        let at = |n: u64| now + Duration::from_millis(n);
        let plain: SocketAddr = "198.51.100.7:5060".parse().unwrap();
        let mapped: SocketAddr = "[::ffff:198.51.100.7]:5060".parse().unwrap();
        let first = challenge_of(&core.handle(&register_from("first", ""), plain, at(0)));
        for n in 0..NONCES_PER_SOURCE {
            core.handle(
                &register_from(&format!("more{n}"), ""),
                mapped,
                at(1 + n as u64),
            );
        }
        let late = core.handle(&answer_to(&first, "first2"), plain, at(100));
        assert_eq!(
            statuses(&late),
            vec![401],
            "the mapped source had its own allowance"
        );
    }

    #[test]
    fn the_addresses_of_one_ipv6_slash_64_share_one_allowance_of_challenges() {
        let (mut core, _inbox) = core(false);
        core.users.insert(
            "b".into(),
            User {
                realm: "r".into(),
                ha1: digest::ha1("b", "r", "pw"),
            },
        );
        let now = Instant::now();
        let at = |n: u64| now + Duration::from_millis(n);
        let from =
            |host: u32| -> SocketAddr { format!("[2001:db8:1:2::{host:x}]:5060").parse().unwrap() };
        let first = challenge_of(&core.handle(&register_from("first", ""), from(1), at(0)));
        // One more challenge than the allowance, each from another address of the same /64.
        for n in 0..NONCES_PER_SOURCE {
            let host = 2 + u32::try_from(n).unwrap();
            core.handle(
                &register_from(&format!("more{n}"), ""),
                from(host),
                at(1 + n as u64),
            );
        }
        let late = core.handle(&answer_to(&first, "first2"), from(1), at(100));
        assert_eq!(
            statuses(&late),
            vec![401],
            "the oldest challenge of the /64 survived"
        );
        // Another /64 is another source: its challenge is not touched by the first one's flood.
        let other: SocketAddr = "[2001:db8:1:3::1]:5060".parse().unwrap();
        let kept = challenge_of(&core.handle(&register_from("other", ""), other, at(200)));
        let done = core.handle(&answer_to(&kept, "other2"), other, at(201));
        assert_eq!(statuses(&done), vec![200]);
    }
}
