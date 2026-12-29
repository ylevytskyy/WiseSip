//! The transaction layer (RFC 3261 section 17): owns every live transaction, routes incoming
//! messages to them, and collects what they want sent and what the transaction user must know.
//!
//! Sans-IO: the caller moves bytes between [`TransactionLayer::poll_transmit`] and the socket,
//! feeds received messages and the clock, and wakes the layer at
//! [`TransactionLayer::next_timeout`].

use crate::invite_client::InviteClient;
use crate::message::{Method, Request, Response, SipMessage};
use crate::server_tx::{InviteServer, NonInviteServer, ServerEvent};
use crate::timers::Timers;
use crate::transaction::{NonInviteClient, TxEvent};
use std::collections::{HashMap, VecDeque};
use std::net::SocketAddr;
use std::time::Instant;

/// Names one transaction for the life of the layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TxId(u64);

/// Bytes to put on the wire. `tx` is the transaction they belong to, so a failed send can be
/// reported to its owner; `None` for stateless sends.
#[derive(Clone, PartialEq, Eq)]
pub struct Transmit {
    pub to: SocketAddr,
    pub bytes: Vec<u8>,
    pub tx: Option<TxId>,
}

/// Messages only by their size: a session description may have a media key in it.
impl std::fmt::Debug for Transmit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Transmit")
            .field("to", &self.to)
            .field("bytes", &self.bytes.len())
            .field("tx", &self.tx)
            .finish()
    }
}

/// What the transaction user is told.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LayerEvent {
    /// A response for a client transaction: every provisional one, then the final one, once.
    Response { tx: TxId, response: Response },
    /// A client transaction got no (final) response in 64*T1.
    ClientTimeout { tx: TxId },
    /// A new request: a server transaction now waits for `send_response`.
    Request {
        tx: TxId,
        request: Request,
        from: SocketAddr,
    },
    /// An ACK that belongs to no transaction: the ACK for a 2xx, which is the call's.
    Ack { request: Request, from: SocketAddr },
    /// Our 300-699 response to an INVITE was never acknowledged.
    ServerTimeout { tx: TxId },
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LayerError {
    /// An ACK is never a transaction of its own: use `send_stateless`.
    #[error("an ACK is sent statelessly, not as a transaction")]
    AckIsStateless,
    #[error("the request has no top Via with a branch")]
    MissingBranch,
    #[error("the request has no valid CSeq")]
    MissingCSeq,
    #[error("a live transaction already uses this branch")]
    DuplicateBranch,
    #[error("no such server transaction (it has ended)")]
    NoSuchTransaction,
}

#[derive(Debug)]
enum Server {
    Invite(InviteServer),
    NonInvite(NonInviteServer),
}

impl Server {
    fn poll_transmit(&mut self) -> Option<Vec<u8>> {
        match self {
            Server::Invite(t) => t.poll_transmit(),
            Server::NonInvite(t) => t.poll_transmit(),
        }
    }

    fn respond(&mut self, response: Response, now: Instant) {
        match self {
            Server::Invite(t) => t.respond(response, now),
            Server::NonInvite(t) => t.respond(response, now),
        }
    }

    fn handle_retransmit(&mut self, now: Instant) {
        match self {
            Server::Invite(t) => t.handle_retransmit(now),
            Server::NonInvite(t) => t.handle_retransmit(now),
        }
    }

    fn handle_timeout(&mut self, now: Instant) -> Option<ServerEvent> {
        match self {
            Server::Invite(t) => t.handle_timeout(now),
            Server::NonInvite(t) => t.handle_timeout(now),
        }
    }

    fn next_timeout(&self) -> Option<Instant> {
        match self {
            Server::Invite(t) => t.next_timeout(),
            Server::NonInvite(t) => t.next_timeout(),
        }
    }

    fn is_terminated(&self) -> bool {
        match self {
            Server::Invite(t) => t.is_terminated(),
            Server::NonInvite(t) => t.is_terminated(),
        }
    }
}

#[derive(Debug)]
struct LiveServer {
    id: TxId,
    /// Where the request came from, and so where responses go.
    from: SocketAddr,
    server: Server,
}

/// RFC 3261 section 17.2.3: a request matches the server transaction with the same top Via
/// branch, the same sent-by and the same method (an ACK matches its INVITE).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct ServerKey {
    branch: String,
    sent_by: String,
    method: String,
}

/// RFC 3261 section 8.1.1.7: every branch made by a compliant client starts with this.
const MAGIC_COOKIE: &str = "z9hG4bK";

#[derive(Debug)]
enum Client {
    Invite(InviteClient),
    NonInvite(NonInviteClient),
}

impl Client {
    fn poll_transmit(&mut self) -> Option<Vec<u8>> {
        match self {
            Client::Invite(t) => t.poll_transmit(),
            Client::NonInvite(t) => t.poll_transmit(),
        }
    }

    fn handle_response(&mut self, response: Response, now: Instant) -> Option<TxEvent> {
        match self {
            Client::Invite(t) => t.handle_response(response, now),
            Client::NonInvite(t) => t.handle_response(response, now),
        }
    }

    fn handle_timeout(&mut self, now: Instant) -> Option<TxEvent> {
        match self {
            Client::Invite(t) => t.handle_timeout(now),
            Client::NonInvite(t) => t.handle_timeout(now),
        }
    }

    fn next_timeout(&self) -> Option<Instant> {
        match self {
            Client::Invite(t) => t.next_timeout(),
            Client::NonInvite(t) => t.next_timeout(),
        }
    }

    fn is_terminated(&self) -> bool {
        match self {
            Client::Invite(t) => t.is_terminated(),
            Client::NonInvite(t) => t.is_terminated(),
        }
    }
}

#[derive(Debug)]
struct Live {
    id: TxId,
    to: SocketAddr,
    client: Client,
}

/// RFC 3261 section 17.1.3: a response matches the client transaction with the same top Via
/// branch and the same CSeq method.
type ClientKey = (String, String);

#[derive(Debug)]
pub struct TransactionLayer {
    timers: Timers,
    reliable: bool,
    next_id: u64,
    clients: HashMap<ClientKey, Live>,
    servers: HashMap<ServerKey, LiveServer>,
    outbox: VecDeque<Transmit>,
    events: VecDeque<LayerEvent>,
}

impl TransactionLayer {
    /// `reliable` says whether the transport under this layer retransmits by itself (TCP).
    pub fn new(timers: Timers, reliable: bool) -> Self {
        TransactionLayer {
            timers,
            reliable,
            next_id: 0,
            clients: HashMap::new(),
            servers: HashMap::new(),
            outbox: VecDeque::new(),
            events: VecDeque::new(),
        }
    }

    /// Forget every transaction, and what was still to be sent and told: the transport under this
    /// layer is another one now. The ids go on, so that an old one never names a new transaction.
    pub fn forget(&mut self) {
        self.clients.clear();
        self.servers.clear();
        self.outbox.clear();
        self.events.clear();
    }

    /// Start a client transaction for `request`, which must already carry its top Via with a
    /// unique branch. An INVITE gets an INVITE transaction; anything else but ACK a non-INVITE
    /// one.
    pub fn send_request(
        &mut self,
        request: Request,
        to: SocketAddr,
        now: Instant,
    ) -> Result<TxId, LayerError> {
        if request.method == Method::Ack {
            return Err(LayerError::AckIsStateless);
        }
        let branch = top_branch(&request.headers).ok_or(LayerError::MissingBranch)?;
        if request.headers.cseq().is_err() {
            return Err(LayerError::MissingCSeq);
        }
        let key = (branch, request.method.as_str().to_string());
        if self.clients.contains_key(&key) {
            return Err(LayerError::DuplicateBranch);
        }
        self.next_id += 1;
        let id = TxId(self.next_id);
        let client = if request.method == Method::Invite {
            Client::Invite(InviteClient::new(request, self.reliable, self.timers, now))
        } else {
            Client::NonInvite(NonInviteClient::with_timers(
                request,
                self.reliable,
                self.timers,
                now,
            ))
        };
        self.clients.insert(key, Live { id, to, client });
        self.collect();
        Ok(id)
    }

    /// Answer the request of server transaction `tx`. A final response to a non-INVITE request
    /// or a 300-699 to an INVITE is retransmitted by the transaction as needed.
    pub fn send_response(
        &mut self,
        tx: TxId,
        response: Response,
        now: Instant,
    ) -> Result<(), LayerError> {
        let live = self
            .servers
            .values_mut()
            .find(|l| l.id == tx)
            .ok_or(LayerError::NoSuchTransaction)?;
        live.server.respond(response, now);
        self.collect();
        Ok(())
    }

    /// Send a message outside any transaction: the ACK for a 2xx.
    pub fn send_stateless(&mut self, message: SipMessage, to: SocketAddr) {
        self.outbox.push_back(Transmit {
            to,
            bytes: message.to_bytes(),
            tx: None,
        });
    }

    /// Feed a message received from `from`. A response that matches no transaction is handed
    /// back: the caller owns what happens to it (a repeated 2xx to an INVITE, whose transaction
    /// ended with the first one, goes to the call; anything else is logged and dropped).
    /// Requests are always consumed.
    pub fn handle_message(
        &mut self,
        message: SipMessage,
        from: SocketAddr,
        now: Instant,
    ) -> Option<SipMessage> {
        let unmatched = match message {
            SipMessage::Response(response) => {
                self.on_response(response, now).map(SipMessage::Response)
            }
            SipMessage::Request(request) => {
                self.on_request(request, from, now);
                None
            }
        };
        self.collect();
        unmatched
    }

    /// Fire every timer due at `now`.
    pub fn handle_timeout(&mut self, now: Instant) {
        for live in self.clients.values_mut() {
            if let Some(event) = live.client.handle_timeout(now) {
                push_event(&mut self.events, live.id, event);
            }
        }
        for live in self.servers.values_mut() {
            if live.server.handle_timeout(now) == Some(ServerEvent::AckTimeout) {
                self.events
                    .push_back(LayerEvent::ServerTimeout { tx: live.id });
            }
        }
        self.collect();
    }

    /// The earliest timer of any transaction.
    pub fn next_timeout(&self) -> Option<Instant> {
        let clients = self
            .clients
            .values()
            .filter_map(|l| l.client.next_timeout());
        let servers = self
            .servers
            .values()
            .filter_map(|l| l.server.next_timeout());
        clients.chain(servers).min()
    }

    pub fn poll_transmit(&mut self) -> Option<Transmit> {
        self.outbox.pop_front()
    }

    pub fn poll_event(&mut self) -> Option<LayerEvent> {
        self.events.pop_front()
    }

    /// How many transactions are alive.
    pub fn live(&self) -> usize {
        self.clients.len() + self.servers.len()
    }

    fn on_request(&mut self, request: Request, from: SocketAddr, now: Instant) {
        let is_ack = request.method == Method::Ack;
        let Some(key) = server_key(&request) else {
            // No RFC 3261 branch: not a client we can match retransmissions for.
            if !is_ack {
                self.send_stateless(
                    SipMessage::Response(Response::for_request(&request, 400, "Bad Request")),
                    from,
                );
            }
            return;
        };
        match self.servers.get_mut(&key) {
            Some(live) => match (&mut live.server, is_ack) {
                (Server::Invite(invite), true) => invite.handle_ack(now),
                (server, _) => server.handle_retransmit(now),
            },
            None if is_ack => self.events.push_back(LayerEvent::Ack { request, from }),
            None => {
                self.next_id += 1;
                let id = TxId(self.next_id);
                let server = if request.method == Method::Invite {
                    Server::Invite(InviteServer::new(&request, self.reliable, self.timers, now))
                } else {
                    Server::NonInvite(NonInviteServer::new(
                        &request,
                        self.reliable,
                        self.timers,
                        now,
                    ))
                };
                self.servers.insert(key, LiveServer { id, from, server });
                self.events.push_back(LayerEvent::Request {
                    tx: id,
                    request,
                    from,
                });
            }
        }
    }

    /// `Some(response)` when it matches no client transaction.
    fn on_response(&mut self, response: Response, now: Instant) -> Option<Response> {
        let Some(branch) = top_branch(&response.headers) else {
            return Some(response);
        };
        let Ok(cseq) = response.headers.cseq() else {
            return Some(response);
        };
        let key = (branch, cseq.method.as_str().to_string());
        let Some(live) = self.clients.get_mut(&key) else {
            return Some(response);
        };
        if let Some(event) = live.client.handle_response(response, now) {
            push_event(&mut self.events, live.id, event);
        }
        None
    }

    /// Move what the transactions queued into the outbox and drop the finished ones.
    fn collect(&mut self) {
        for live in self.clients.values_mut() {
            while let Some(bytes) = live.client.poll_transmit() {
                self.outbox.push_back(Transmit {
                    to: live.to,
                    bytes,
                    tx: Some(live.id),
                });
            }
        }
        self.clients.retain(|_, l| !l.client.is_terminated());
        for live in self.servers.values_mut() {
            while let Some(bytes) = live.server.poll_transmit() {
                self.outbox.push_back(Transmit {
                    to: live.from,
                    bytes,
                    tx: Some(live.id),
                });
            }
        }
        self.servers.retain(|_, l| !l.server.is_terminated());
    }
}

fn push_event(events: &mut VecDeque<LayerEvent>, tx: TxId, event: TxEvent) {
    match event {
        TxEvent::Provisional(response) | TxEvent::Final(response) => {
            events.push_back(LayerEvent::Response { tx, response });
        }
        TxEvent::Timeout => events.push_back(LayerEvent::ClientTimeout { tx }),
        TxEvent::Terminated => {}
    }
}

fn top_branch(headers: &crate::Headers) -> Option<String> {
    let via = headers.via().ok()?;
    via.first()?.branch().map(str::to_string)
}

/// The server-transaction key of `request`, when its top Via has an RFC 3261 branch.
fn server_key(request: &Request) -> Option<ServerKey> {
    let via = request.headers.via().ok()?;
    let top = via.first()?;
    let branch = top.branch().filter(|b| b.starts_with(MAGIC_COOKIE))?;
    let method = match &request.method {
        Method::Ack => Method::Invite.as_str(),
        other => other.as_str(),
    };
    Some(ServerKey {
        branch: branch.to_string(),
        sent_by: match top.port {
            Some(port) => format!("{}:{port}", top.host.to_ascii_lowercase()),
            None => top.host.to_ascii_lowercase(),
        },
        method: method.to_string(),
    })
}
