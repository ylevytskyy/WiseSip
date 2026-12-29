//! The I/O driver: one tokio task owns the socket and pumps the sans-IO transaction layer
//! (bytes in and out, the clock, replies to callers). Callers talk to it through channels.

use crate::client::Transport;
use crate::follow::{Connection, Wire};
use crate::pager::Inbound;
use crate::tls::TlsTransport;
use crate::transport::{Datagrams, MAX_MESSAGE, TcpTransport, UdpTransport};
use std::{
    collections::{HashMap, VecDeque, hash_map::RandomState},
    fmt,
    future::Future,
    hash::{BuildHasher, Hash, Hasher},
    io,
    net::{IpAddr, SocketAddr, UdpSocket},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::sync::{mpsc, oneshot, watch};
use wisesip_sip::{
    Headers, Method, Request, Response, SipMessage,
    call::outside_dialog,
    cancel::cancels,
    parse,
    timers::Timers,
    transaction_layer::{LayerEvent, TransactionLayer, TxId},
};

/// RFC 3261 section 8.1.1.7: every branch starts with this magic cookie.
const MAGIC_COOKIE: &str = "z9hG4bK";

/// Why a request produced no response.
#[derive(Debug)]
pub enum TxError {
    /// Timer F fired: no final response arrived in 64*T1.
    Timeout,
    /// The socket failed, the request was unusable, or the driver stopped.
    Transport(io::Error),
}

impl fmt::Display for TxError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TxError::Timeout => f.write_str("transaction timed out"),
            TxError::Transport(e) => write!(f, "transport error: {e}"),
        }
    }
}

impl std::error::Error for TxError {}

type Reply = oneshot::Sender<Result<Response, TxError>>;

/// Every response of an INVITE: each 1xx, then the final one; after a 2xx, each repeat of it.
type Updates = mpsc::UnboundedSender<Result<Response, TxError>>;

enum Command {
    Request {
        request: Request,
        to: SocketAddr,
        reply: Reply,
        /// Send the request with the Via it has (a CANCEL carries its INVITE's) instead of ours.
        keep_via: bool,
    },
    Invite {
        request: Request,
        to: SocketAddr,
        updates: Updates,
        /// Told the Via the INVITE went out with, when someone asked.
        via: Option<oneshot::Sender<String>>,
    },
    Stateless {
        message: SipMessage,
        to: SocketAddr,
    },
    /// The keep-alive datagram (`\r\n\r\n`), sent on UDP only.
    KeepAlive {
        to: SocketAddr,
    },
    /// Hand incoming requests to this channel from now on.
    Listen(mpsc::UnboundedSender<Incoming>),
    /// Hand the requests `belongs` picks to this channel, and not to the listener.
    Claim(Claim),
    /// The answer to an incoming request.
    Respond {
        tx: TxId,
        response: Response,
    },
    /// Go on with `wire`, from which the server is at `server`.
    Replace {
        wire: Box<Wire>,
        server: SocketAddr,
    },
    /// There will be no other connection than the one that is lost.
    GiveUp,
}

/// Who takes the requests of one call, whoever listens, until it drops its receiver.
struct Claim {
    belongs: Box<dyn Fn(&Request) -> bool + Send + Sync>,
    requests: mpsc::UnboundedSender<Incoming>,
}

/// Something the far end started.
#[derive(Debug)]
pub enum Incoming {
    /// A new request. It must be answered through `tx`.
    Request {
        request: Request,
        from: SocketAddr,
        tx: ServerTx,
    },
    /// The ACK for a 2xx we sent.
    Ack { request: Request, from: SocketAddr },
}

impl Incoming {
    fn request(&self) -> &Request {
        match self {
            Incoming::Request { request, .. } | Incoming::Ack { request, .. } => request,
        }
    }
}

/// The requests that the driver hands to its listener. A phone has one for all its loops, each
/// of which reads on where the last one stopped: what comes while a call is wound down waits for
/// the next loop.
pub(crate) struct Queue {
    pub(crate) channel: mpsc::UnboundedReceiver<Incoming>,
    /// Taken from the channel, and not given out yet: they come before what the channel has.
    pub(crate) ahead: VecDeque<Incoming>,
    /// How long [`registering`](Self::registering) keeps a call.
    pub(crate) kept_for: Duration,
    /// What a MESSAGE gets; without it a MESSAGE is answered as any request outside a dialog.
    pub(crate) messages: Option<Inbound>,
}

/// How many calls [`Queue::registering`] keeps. The phone takes one call at a time: the first
/// rings and the others are busy, so they wait only to take its place if the caller cancels it
/// before it rings. A few are enough; the rest are refused as if nobody read them.
const KEPT_CALLS: usize = 4;

/// How long [`Queue::registering`] keeps a call, in T1: 8 s with the default timers. A REGISTER
/// whose 200 is lost is sent again after 0.5, 1.5, 3.5 and 7.5 s (T1 doubling to T2), so a call
/// that the registrar routed after that 200 still finds the phone by then; a call that is older
/// has been waiting for a registration that is not coming (its own REGISTER ends at 64 T1) and
/// its caller is about to give up.
const KEPT_FOR_T1: u32 = 16;

impl Queue {
    /// Take over the driver's requests, as [`Driver::incoming`] does.
    pub(crate) fn new(driver: &Driver) -> Queue {
        Queue {
            channel: driver.incoming(),
            ahead: VecDeque::new(),
            kept_for: driver.timers().t1 * KEPT_FOR_T1,
            messages: None,
        }
    }

    /// Answer the MESSAGEs that this queue gives out (in any state of the phone) as `inbound` says.
    pub(crate) fn taking_messages(mut self, inbound: Inbound) -> Queue {
        self.messages = Some(inbound);
        self
    }

    /// True when a MESSAGE is answered by [`Queue::message`].
    pub(crate) fn takes_messages(&self) -> bool {
        self.messages.is_some()
    }

    /// Answer a MESSAGE and tell its event.
    pub(crate) fn message(&mut self, request: &Request, from: SocketAddr, tx: &ServerTx) {
        match &mut self.messages {
            Some(inbound) => inbound.receive(request, from, tx),
            None => tx.respond(outside_dialog(request)),
        }
    }

    /// Run `registration` while the queue reads what comes, because the registrar can route a
    /// call as soon as it has accepted the REGISTER, before the phone listens. Every request
    /// is answered at once, as with a phone that has no call: OPTIONS 200, BYE and CANCEL 481,
    /// an INVITE of a dialog that is not there 481. An INVITE (its 100 Trying is the
    /// transaction's, its repeats are the transaction's too) is kept, up to [`KEPT_CALLS`]
    /// and for [`KEPT_FOR_T1`] T1; the rest are refused (480). A CANCEL of a kept INVITE ends it
    /// (200, 487). When the registration is made the kept calls go ahead of everything else
    /// that this queue gives out; when it fails, or this is dropped, or the connection is
    /// lost, they are refused (480) and none is kept: nothing rings on a phone that is not
    /// registered.
    pub(crate) async fn registering<T, E>(
        &mut self,
        registration: impl Future<Output = Result<T, E>>,
    ) -> Result<T, E> {
        tokio::pin!(registration);
        let mut kept: VecDeque<(tokio::time::Instant, Incoming)> = VecDeque::new();
        let mut open = true;
        let result = loop {
            let due = kept.front().map(|(at, _)| *at + self.kept_for);
            tokio::select! {
                result = &mut registration => break result,
                item = self.channel.recv(), if open => match item {
                    Some(item) => keep_or_answer(&mut kept, self.messages.as_mut(), item),
                    // The connection is gone, and with it whoever sent what is kept.
                    None => {
                        open = false;
                        kept.clear();
                    }
                },
                // The oldest is too old: dropped, it is refused.
                () = sleep_until(due) => drop(kept.pop_front()),
            }
        };
        if result.is_ok() {
            self.ahead.extend(kept.into_iter().map(|(_, call)| call));
        }
        result
    }

    /// The driver has let go of the listener: its connection is gone, and with it whoever sent
    /// what is still in here.
    pub(crate) fn is_lost(&self) -> bool {
        self.channel.is_closed()
    }

    /// Run `work` (our BYE `ours`, awaited) while a BYE of its dialog from the far end is
    /// answered 200 as it comes: the BYEs have crossed, and each side waits for the answer to its
    /// own (RFC 3261 section 15.1.2). Everything else keeps its place for the next read.
    pub(crate) async fn answering_crossed_bye<T>(
        &mut self,
        ours: &OurBye,
        work: impl Future<Output = T>,
    ) -> T {
        tokio::pin!(work);
        let waiting = std::mem::take(&mut self.ahead);
        self.ahead = waiting
            .into_iter()
            .filter_map(|item| answer_crossed_bye(ours, item))
            .collect();
        loop {
            tokio::select! {
                // What has come goes first: a BYE that reached us before the answer to ours
                // crossed it.
                biased;
                item = self.channel.recv() => match item {
                    Some(item) => {
                        if let Some(item) = answer_crossed_bye(ours, item) {
                            self.ahead.push_back(item);
                        }
                    }
                    None => return work.await,
                },
                out = &mut work => return out,
            }
        }
    }

    /// The next request; `None` when the driver has let go of the listener.
    pub(crate) async fn next(&mut self) -> Option<Incoming> {
        loop {
            let item = match self.ahead.pop_front() {
                Some(item) => item,
                None => self.channel.recv().await?,
            };
            if let Some(item) = self.screened(item) {
                return Some(item);
            }
        }
    }

    /// `item` as it goes on to the reader, or `None` when it was a MESSAGE, which is answered
    /// here: a phone that dials reads its requests in other places than the listener does.
    pub(crate) fn screened(&mut self, item: Incoming) -> Option<Incoming> {
        match item {
            Incoming::Request { request, from, tx }
                if request.method == Method::Message && self.takes_messages() =>
            {
                self.message(&request, from, &tx);
                None
            }
            other => Some(other),
        }
    }
}

/// The dialog of a BYE we sent: its Call-ID, our tag (its From) and the far end's (its To).
pub(crate) struct OurBye {
    call_id: String,
    local_tag: Option<String>,
    remote_tag: Option<String>,
}

impl OurBye {
    pub(crate) fn of(bye: &Request) -> OurBye {
        let h = &bye.headers;
        OurBye {
            call_id: h.call_id().unwrap_or_default().to_string(),
            local_tag: h.from().ok().and_then(|a| a.tag().map(str::to_string)),
            remote_tag: h.to().ok().and_then(|a| a.tag().map(str::to_string)),
        }
    }

    /// The far end's BYE of the same dialog: its From tag is the far end's, its To tag ours
    /// (RFC 3261 section 12.2.2).
    fn crossed_by(&self, request: &Request) -> bool {
        let h = &request.headers;
        let from = h.from().ok().and_then(|a| a.tag().map(str::to_string));
        let to = h.to().ok().and_then(|a| a.tag().map(str::to_string));
        request.method == Method::Bye
            && h.call_id() == Some(self.call_id.as_str())
            && self.remote_tag.is_some()
            && from == self.remote_tag
            && to == self.local_tag
    }
}

/// Answer `item` 200 when it is the far end's BYE of the dialog of `ours`; any other is given
/// back.
pub(crate) fn answer_crossed_bye(ours: &OurBye, item: Incoming) -> Option<Incoming> {
    match item {
        Incoming::Request { request, tx, .. } if ours.crossed_by(&request) => {
            tx.respond(Response::for_request(&request, 200, "OK"));
            None
        }
        other => Some(other),
    }
}

/// One request that came while the phone registers: answered, or kept (an INVITE).
fn keep_or_answer(
    kept: &mut VecDeque<(tokio::time::Instant, Incoming)>,
    messages: Option<&mut Inbound>,
    item: Incoming,
) {
    let Incoming::Request { request, from, tx } = item else {
        // The ACK of a 2xx that we have not sent.
        return;
    };
    match request.method {
        Method::Message if messages.is_some() => {
            if let Some(inbound) = messages {
                inbound.receive(&request, from, &tx);
            }
        }
        // An INVITE inside a dialog that this phone does not have (RFC 3261 section 12.2.2).
        Method::Invite if request.headers.to().is_ok_and(|to| to.tag().is_some()) => {
            tx.respond(Response::for_request(
                &request,
                481,
                "Call/Transaction Does Not Exist",
            ));
        }
        Method::Invite if kept.len() < KEPT_CALLS => {
            let call = Incoming::Request { request, from, tx };
            kept.push_back((tokio::time::Instant::now(), call));
        }
        // Dropped: refused as when nobody reads it.
        Method::Invite => drop(tx),
        Method::Cancel => {
            let at = kept
                .iter()
                .position(|(_, call)| cancels(&request, call.request()));
            match at.and_then(|at| kept.remove(at)) {
                Some((
                    _,
                    Incoming::Request {
                        request: invite,
                        tx: invite_tx,
                        ..
                    },
                )) => {
                    tx.respond(Response::for_request(&request, 200, "OK"));
                    invite_tx.respond(Response::for_request(&invite, 487, "Request Terminated"));
                }
                _ => tx.respond(outside_dialog(&request)),
            }
        }
        _ => tx.respond(outside_dialog(&request)),
    }
}

/// The server transaction of one incoming request: the way to answer it. Dropped without a final
/// response, wherever that is (in a channel that nobody reads any more, too), it refuses the
/// request as the driver does when nobody listens: no request is left without an answer.
#[derive(Debug)]
pub struct ServerTx {
    id: TxId,
    /// Of which connection of the driver it is, counted as [`Connection::moves`].
    of: u64,
    commands: mpsc::UnboundedSender<Command>,
    refusal: Box<Response>,
    answered: AtomicBool,
}

impl Drop for ServerTx {
    fn drop(&mut self) {
        if !self.answered.load(Ordering::Relaxed) {
            self.respond((*self.refusal).clone());
        }
    }
}

impl ServerTx {
    /// Send `response`. A provisional response may be followed by more; the first final one
    /// ends the exchange (retransmissions are the transaction's job).
    pub fn respond(&self, response: Response) {
        if response.status >= 200 {
            self.answered.store(true, Ordering::Relaxed);
        }
        let _ = self.commands.send(Command::Respond {
            tx: self.id,
            response,
        });
    }
}

impl fmt::Debug for Command {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Command")
    }
}

/// Who is waiting for a client transaction.
enum Waiter {
    Final {
        reply: Reply,
        /// A BYE that is sent again when the driver goes on with another connection.
        again: Option<Box<(Request, SocketAddr)>>,
        lasting: bool,
    },
    Invite {
        updates: Updates,
        branch: String,
        lasting: bool,
    },
}

impl Waiter {
    /// Whether a datagram that could not be sent counts as one that was lost on the way: it is sent
    /// again, and by then there may be another network.
    fn is_lasting(&self) -> bool {
        match self {
            Waiter::Final { lasting, .. } | Waiter::Invite { lasting, .. } => *lasting,
        }
    }

    fn fail(self, error: TxError) {
        match self {
            Waiter::Final { reply, .. } => {
                let _ = reply.send(Err(error));
            }
            Waiter::Invite { updates, .. } => {
                let _ = updates.send(Err(error));
            }
        }
    }
}

/// Calls whose INVITE got a 2xx: its transaction is over, but the peer repeats the 2xx until
/// it sees our ACK, and each repeat must reach the call. Keyed by the INVITE's branch.
type Answered = HashMap<String, (Updates, Instant)>;

/// An INVITE that was sent: its responses, and the Via it carried.
#[derive(Debug)]
pub struct SentInvite {
    /// As from [`Driver::send_invite`].
    pub responses: mpsc::UnboundedReceiver<Result<Response, TxError>>,
    /// The top Via of the INVITE on the wire (`SIP/2.0/UDP host:port;branch=...`).
    pub via: String,
}

/// Where the driver is, and what it does when it is to be somewhere else.
#[derive(Debug)]
struct Place {
    local_addr: Mutex<SocketAddr>,
    /// It may go on with another connection one day.
    follows: AtomicBool,
    /// A lost connection is not the end: another one may take its place.
    waits: AtomicBool,
    /// The registrar has granted a registration.
    registered: AtomicBool,
}

impl Place {
    fn local_addr(&self) -> SocketAddr {
        *self.local_addr.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// Handle to the driver task. Dropping the last clone stops the task and abandons pending
/// requests.
#[derive(Debug, Clone)]
pub struct Driver {
    commands: mpsc::UnboundedSender<Command>,
    place: Arc<Place>,
    connection: watch::Receiver<Connection>,
    timers: Timers,
    transport: Transport,
    /// Where the last REGISTER went: the registrar, the only address that MESSAGEs are taken from.
    registrar: Arc<Mutex<Option<SocketAddr>>>,
}

impl Driver {
    /// Start the driver on UDP with RFC 3261 default timers. Must be called inside a tokio
    /// runtime.
    pub fn start(transport: UdpTransport) -> Driver {
        Self::start_with_timers(transport, Timers::default())
    }

    /// As [`start`](Self::start) with explicit timer values.
    pub fn start_with_timers(transport: UdpTransport, timers: Timers) -> Driver {
        Self::spawn(Wire::Udp(transport), timers, Transport::Udp)
    }

    /// Start the driver on a TCP connection with RFC 3261 default timers. Every message goes
    /// over that connection, and nothing is retransmitted.
    pub fn start_tcp(transport: TcpTransport) -> Driver {
        Self::start_tcp_with_timers(transport, Timers::default())
    }

    /// As [`start_tcp`](Self::start_tcp) with explicit timer values.
    pub fn start_tcp_with_timers(transport: TcpTransport, timers: Timers) -> Driver {
        Self::spawn(Wire::Tcp(transport), timers, Transport::Tcp)
    }

    /// Start the driver on a TLS connection with RFC 3261 default timers.
    pub fn start_tls(transport: TlsTransport) -> Driver {
        Self::start_tls_with_timers(transport, Timers::default())
    }

    /// As [`start_tls`](Self::start_tls) with explicit timer values.
    pub fn start_tls_with_timers(transport: TlsTransport, timers: Timers) -> Driver {
        Self::spawn(Wire::Tls(transport), timers, Transport::Tls)
    }

    fn spawn(wire: Wire, timers: Timers, transport: Transport) -> Driver {
        let local_addr = wire.local_addr();
        let place = Arc::new(Place {
            local_addr: Mutex::new(
                local_addr.unwrap_or_else(|_| SocketAddr::from(([0, 0, 0, 0], 0))),
            ),
            follows: AtomicBool::new(false),
            waits: AtomicBool::new(false),
            registered: AtomicBool::new(false),
        });
        let (commands, rx) = mpsc::unbounded_channel();
        let (told, connection) = watch::channel(Connection::default());
        let registrar = Arc::default();
        let setup = Setup {
            timers,
            own_commands: commands.downgrade(),
            place: place.clone(),
            reliable: transport != Transport::Udp,
            protocol: match transport {
                Transport::Udp => "UDP",
                Transport::Tcp => "TCP",
                Transport::Tls => "TLS",
            },
            connection: told,
            registrar: Arc::clone(&registrar),
        };
        tokio::spawn(run(wire, rx, setup));
        Driver {
            commands,
            place,
            connection,
            timers,
            transport,
            registrar,
        }
    }

    /// How the connection does, now and from now on.
    pub(crate) fn connection(&self) -> watch::Receiver<Connection> {
        self.connection.clone()
    }

    /// It may be that another connection takes the place of this one.
    pub(crate) fn may_follow(&self) {
        self.place.follows.store(true, Ordering::Relaxed);
    }

    /// The registrar has granted a registration: the next REGISTER goes on with it.
    pub(crate) fn registration_granted(&self) {
        self.place.registered.store(true, Ordering::Relaxed);
    }

    pub(crate) fn follows(&self) -> bool {
        self.place.follows.load(Ordering::Relaxed)
    }

    /// Whether whoever sent the request of `tx` can be answered: the connection is still there.
    pub(crate) fn reaches(&self, tx: &ServerTx) -> bool {
        let now = *self.connection.borrow();
        !now.lost && now.moves == tx.of
    }

    /// Whether `error` only says that the connection is gone which another one replaces, or has
    /// replaced.
    pub(crate) fn is_between(&self, error: &TxError) -> bool {
        match error {
            TxError::Timeout => false,
            TxError::Transport(e) => {
                let waits = self.is_reliable() && self.place.waits.load(Ordering::Relaxed);
                self.follows() && (waits || e.kind() == io::ErrorKind::ConnectionAborted)
            }
        }
    }

    /// From now on a lost connection is not told to whoever listens: another one takes its place,
    /// or somebody [gives it up](Self::give_up).
    pub(crate) fn wait_for_another(&self) {
        self.place.waits.store(true, Ordering::Relaxed);
    }

    /// Go on with `wire`, from which the server is at `server`. Whoever listens goes on too. What
    /// waits for an answer over the old one has failed on the return, but for a BYE: that is sent
    /// again.
    pub(crate) async fn replace(&self, wire: Wire, server: SocketAddr) {
        let mut connection = self.connection();
        let before = connection.borrow().moves;
        let wire = Box::new(wire);
        let _ = self.commands.send(Command::Replace { wire, server });
        let _ = connection.wait_for(|now| now.moves > before).await;
    }

    /// No other connection takes the place of the lost one.
    pub(crate) fn give_up(&self) {
        let _ = self.commands.send(Command::GiveUp);
    }

    /// Where this driver's last REGISTER was sent (filled in as it goes out).
    pub(crate) fn registrar(&self) -> Arc<Mutex<Option<SocketAddr>>> {
        self.registrar.clone()
    }

    /// True on a stream transport (TCP or TLS): no retransmissions, and a `;transport=`
    /// parameter in Contact.
    pub fn is_reliable(&self) -> bool {
        self.transport != Transport::Udp
    }

    /// The transport this driver sends on; an account used on it has to name the same one.
    pub fn transport(&self) -> Transport {
        self.transport
    }

    /// The transaction timer values this driver runs with.
    pub fn timers(&self) -> Timers {
        self.timers
    }

    /// The local socket address (with the real port when bound to port 0).
    pub fn local_addr(&self) -> SocketAddr {
        self.place.local_addr()
    }

    /// The address peers can reach us at when we talk to `to`: the bound address, or for a
    /// wildcard bind the local interface address the OS routes to `to`, with our port.
    pub fn contact_addr(&self, to: SocketAddr) -> SocketAddr {
        sent_by(self.local_addr(), to)
    }

    /// Send `request` to `to` as a non-INVITE client transaction and resolve to its final
    /// response. The driver replaces the request's Via with one carrying our `sent-by` and a
    /// fresh branch. The request is queued when this is called, not when the future is first
    /// polled.
    pub fn send_request(
        &self,
        request: Request,
        to: SocketAddr,
    ) -> impl Future<Output = Result<Response, TxError>> + use<> {
        if request.method == Method::Register {
            *self.registrar.lock().unwrap_or_else(|e| e.into_inner()) = Some(to);
        }
        let (reply, rx) = oneshot::channel();
        let queued = self.commands.send(Command::Request {
            request,
            to,
            reply,
            keep_via: false,
        });
        async move {
            if queued.is_err() {
                return Err(stopped());
            }
            rx.await.unwrap_or_else(|_| Err(stopped()))
        }
    }
}

impl Driver {
    /// Send an INVITE to `to` as a client transaction. The channel yields every provisional
    /// response, then the final one. After a 2xx it stays open for 64*T1 and yields each
    /// repeat of that 2xx, which the caller answers with the ACK again.
    pub fn send_invite(
        &self,
        request: Request,
        to: SocketAddr,
    ) -> mpsc::UnboundedReceiver<Result<Response, TxError>> {
        let (updates, rx) = mpsc::unbounded_channel();
        let fallback = updates.clone();
        if self
            .commands
            .send(Command::Invite {
                request,
                to,
                updates,
                via: None,
            })
            .is_err()
        {
            let _ = fallback.send(Err(stopped()));
        }
        rx
    }

    /// As [`send_invite`](Self::send_invite), and also say which top Via the INVITE went out with
    /// (RFC 3261 section 9.1: the CANCEL for it carries exactly that Via, see
    /// [`send_cancel`](Self::send_cancel)).
    pub async fn send_invite_with_via(
        &self,
        request: Request,
        to: SocketAddr,
    ) -> Result<SentInvite, TxError> {
        let (updates, mut responses) = mpsc::unbounded_channel();
        let (via, sent_via) = oneshot::channel();
        let queued = self.commands.send(Command::Invite {
            request,
            to,
            updates,
            via: Some(via),
        });
        if queued.is_err() {
            return Err(stopped());
        }
        match sent_via.await {
            Ok(via) => Ok(SentInvite { responses, via }),
            // The driver could not send it: the reason is the first thing on the channel.
            Err(_) => match responses.recv().await {
                Some(Err(e)) => Err(e),
                _ => Err(stopped()),
            },
        }
    }

    /// Send a CANCEL as its own non-INVITE client transaction and resolve to its final response.
    /// Unlike [`send_request`](Self::send_request) the request keeps its Via: it must be the one
    /// the INVITE went out with (RFC 3261 section 9.1), so the far end can match the two.
    pub fn send_cancel(
        &self,
        cancel: Request,
        to: SocketAddr,
    ) -> impl Future<Output = Result<Response, TxError>> + use<> {
        let (reply, rx) = oneshot::channel();
        let queued = self.commands.send(Command::Request {
            request: cancel,
            to,
            reply,
            keep_via: true,
        });
        async move {
            if queued.is_err() {
                return Err(stopped());
            }
            rx.await.unwrap_or_else(|_| Err(stopped()))
        }
    }

    /// Take over incoming requests: from now on each one arrives on the returned channel and
    /// must be answered there. While nobody holds a channel (or after it is dropped), the driver
    /// refuses requests itself, as for a client that is not in a call.
    pub fn incoming(&self) -> mpsc::UnboundedReceiver<Incoming> {
        let (listener, rx) = mpsc::unbounded_channel();
        let _ = self.commands.send(Command::Listen(listener));
        rx
    }

    /// Take over the incoming requests that `belongs` picks: they arrive on the returned channel,
    /// not on the one of [`incoming`](Self::incoming), though another takes that over. Once the
    /// channel is closed or dropped they go to the listener again.
    pub(crate) fn claim(
        &self,
        belongs: impl Fn(&Request) -> bool + Send + Sync + 'static,
    ) -> mpsc::UnboundedReceiver<Incoming> {
        let (requests, rx) = mpsc::unbounded_channel();
        let _ = self.commands.send(Command::Claim(Claim {
            belongs: Box::new(belongs),
            requests,
        }));
        rx
    }

    /// Send a message outside any transaction (the ACK for a 2xx). A request gets our Via with
    /// a fresh branch.
    pub fn send_stateless(&self, message: SipMessage, to: SocketAddr) {
        let _ = self.commands.send(Command::Stateless { message, to });
    }
}

/// The datagram that keeps a NAT mapping open (RFC 5626 section 3.5.1).
const KEEP_ALIVE: &[u8] = b"\r\n\r\n";

impl Driver {
    /// Send the keep-alive datagram to `to`. Does nothing over a stream transport.
    pub(crate) fn send_keepalive(&self, to: SocketAddr) {
        let _ = self.commands.send(Command::KeepAlive { to });
    }
}

fn stopped() -> TxError {
    TxError::Transport(io::Error::new(io::ErrorKind::BrokenPipe, "driver stopped"))
}

/// What the driver's task is given besides its first connection.
struct Setup {
    timers: Timers,
    /// For the `ServerTx` handles given out; weak, so the task still ends with its `Driver`.
    own_commands: mpsc::WeakUnboundedSender<Command>,
    place: Arc<Place>,
    reliable: bool,
    /// The Via protocol: "UDP", "TCP" or "TLS".
    protocol: &'static str,
    connection: watch::Sender<Connection>,
    registrar: Arc<Mutex<Option<SocketAddr>>>,
}

/// A BYE without a connection to go over, and who waits for its answer.
type Parked = (Request, SocketAddr, Reply);

async fn run(mut transport: Wire, mut commands: mpsc::UnboundedReceiver<Command>, setup: Setup) {
    let Setup {
        timers,
        own_commands,
        place,
        reliable,
        protocol,
        connection,
        registrar,
    } = setup;
    let waits = || place.waits.load(Ordering::Relaxed);
    let mut branches = BranchGen::new(protocol);
    let mut layer = TransactionLayer::new(timers, reliable);
    let mut parked: Vec<Parked> = Vec::new();
    // Set when a stream transport failed: the connection is gone and so is this driver.
    let mut dead: Option<(io::ErrorKind, String)> = None;
    // Callers still waiting on their transaction.
    let mut waiters: HashMap<TxId, Waiter> = HashMap::new();
    let mut answered: Answered = HashMap::new();
    let mut listener: Option<mpsc::UnboundedSender<Incoming>> = None;
    let mut claims: Vec<Claim> = Vec::new();
    let mut buf = vec![0u8; MAX_MESSAGE];
    let mut backoff = Backoff::new();
    // While set, receiving is paused after a failure; commands and timers keep running.
    let mut resume_recv: Option<tokio::time::Instant> = None;
    loop {
        let wake = layer.next_timeout().map(tokio::time::Instant::from_std);
        tokio::select! {
            cmd = commands.recv() => {
                let Some(cmd) = cmd else { return };
                match cmd {
                    // On a finished connection nothing can arrive: the new listener is
                    // dropped, which ends its stream of requests.
                    Command::Listen(new) => {
                        if dead.is_none() || waits() {
                            listener = Some(new);
                        }
                    }
                    Command::Claim(new) => {
                        if dead.is_none() || waits() {
                            claims.push(new);
                        }
                    }
                    // Over a stream the connection itself is the keep-alive.
                    Command::KeepAlive { to } => {
                        if dead.is_none() && !reliable {
                            let _ = transport.send_to(KEEP_ALIVE, to).await;
                        }
                    }
                    Command::Respond { tx, response } => {
                        // The transaction may have ended meanwhile; then there is nobody to tell.
                        let _ = layer.send_response(tx, response, Instant::now());
                    }
                    Command::Replace { wire, server } => {
                        transport = *wire;
                        if let Ok(here) = transport.local_addr() {
                            *place.local_addr.lock().unwrap_or_else(|e| e.into_inner()) = here;
                        }
                        (dead, resume_recv) = (None, None);
                        backoff.reset();
                        layer.forget();
                        answered.clear();
                        let before = {
                            let mut registrar = registrar.lock().unwrap_or_else(|e| e.into_inner());
                            let before = *registrar;
                            *registrar = before.map(|_| server);
                            before
                        };
                        // First, so that whoever is told of it below finds the new one.
                        connection.send_modify(|now| {
                            now.lost = false;
                            now.moves += 1;
                            now.server = Some(server);
                        });
                        let gone = io::ErrorKind::ConnectionAborted;
                        fail_all(&mut waiters, &mut parked, gone, "the network changed", true);
                        for (request, to, reply) in parked.drain(..) {
                            let to = if Some(to) == before { server } else { to };
                            let bye = Command::Request { request, to, reply, keep_via: false };
                            on_command(&mut layer, &place, &mut branches, &mut waiters, bye);
                        }
                    }
                    Command::GiveUp => {
                        place.waits.store(false, Ordering::Relaxed);
                        if let Some((kind, why)) = &dead {
                            listener = None;
                            claims.clear();
                            connection.send_modify(|now| now.given_up = true);
                            for (_, _, reply) in parked.drain(..) {
                                let gone = io::Error::new(*kind, why.clone());
                                let _ = reply.send(Err(TxError::Transport(gone)));
                            }
                        }
                    }
                    cmd => match (&dead, cmd) {
                        (Some(_), Command::Request { request, to, reply, .. })
                            if request.method == Method::Bye && waits() =>
                        {
                            parked.push((request, to, reply));
                        }
                        (Some((kind, why)), Command::Request { reply, .. }) => {
                            let _ = reply.send(Err(TxError::Transport(io::Error::new(*kind, why.clone()))));
                        }
                        (Some((kind, why)), Command::Invite { updates, .. }) => {
                            let _ = updates.send(Err(TxError::Transport(io::Error::new(*kind, why.clone()))));
                        }
                        (Some(_), _) => {}
                        (None, cmd) => {
                            on_command(&mut layer, &place, &mut branches, &mut waiters, cmd);
                        }
                    },
                }
            }
            got = recv_unless_paused(&transport, &mut buf, resume_recv), if dead.is_none() => match got {
                Ok((n, from)) => {
                    backoff.reset();
                    resume_recv = None;
                    on_datagram(&mut layer, &mut answered, &buf[..n], from);
                }
                // A stream that fails is finished: everyone waiting is told, and so is whoever
                // asks later.
                Err(e) if reliable => {
                    tracing::warn!("connection lost: {e}");
                    let (kind, why) = (e.kind(), e.to_string());
                    let waits = waits();
                    // First, so that whoever is told of it below finds these gone.
                    if !waits {
                        listener = None;
                        claims.clear();
                    }
                    connection.send_modify(|now| now.lost = true);
                    // The answers of the old connection have nowhere to go.
                    layer.forget();
                    fail_all(&mut waiters, &mut parked, kind, &why, waits);
                    answered.clear();
                    dead = Some((kind, why));
                }
                // ICMP errors surface here on some platforms; the transactions' own timers decide.
                Err(e) => {
                    let delay = backoff.next_delay();
                    tracing::warn!("udp receive failed: {e}; retrying in {delay:?}");
                    resume_recv = Some(tokio::time::Instant::now() + delay);
                }
            },
            () = sleep_until(wake) => layer.handle_timeout(Instant::now()),
        }
        let mut io = Pump {
            waiters: &mut waiters,
            answered: &mut answered,
            listener: &mut listener,
            claims: &claims,
            own_commands: &own_commands,
            moves: connection.borrow().moves,
            timers,
        };
        io.run(&transport, &mut layer).await;
        let now = Instant::now();
        answered.retain(|_, (updates, until)| *until > now && !updates.is_closed());
        claims.retain(|claim| !claim.requests.is_closed());
    }
}

/// Tell all `waiters` that the connection is gone, but for those of a BYE that is `kept` for the next.
fn fail_all(
    waiters: &mut HashMap<TxId, Waiter>,
    parked: &mut Vec<Parked>,
    kind: io::ErrorKind,
    why: &str,
    kept: bool,
) {
    for (_, waiter) in waiters.drain() {
        match waiter {
            Waiter::Final {
                reply,
                again: Some(bye),
                ..
            } if kept => parked.push((bye.0, bye.1, reply)),
            waiter => waiter.fail(TxError::Transport(io::Error::new(kind, why.to_string()))),
        }
    }
}

/// Delay between receive retries after consecutive errors: 10 ms, doubling to a 1 s cap.
struct Backoff {
    next: Duration,
}

impl Backoff {
    const START: Duration = Duration::from_millis(10);
    const CAP: Duration = Duration::from_secs(1);

    fn new() -> Self {
        Backoff { next: Self::START }
    }

    fn next_delay(&mut self) -> Duration {
        let now = self.next;
        self.next = (now * 2).min(Self::CAP);
        now
    }

    fn reset(&mut self) {
        self.next = Self::START;
    }
}

async fn recv_unless_paused(
    transport: &Wire,
    buf: &mut [u8],
    resume: Option<tokio::time::Instant>,
) -> io::Result<(usize, SocketAddr)> {
    if let Some(at) = resume {
        tokio::time::sleep_until(at).await;
    }
    transport.recv_from(buf).await
}

async fn sleep_until(at: Option<tokio::time::Instant>) {
    match at {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending().await,
    }
}

fn on_command(
    layer: &mut TransactionLayer,
    place: &Place,
    branches: &mut BranchGen,
    waiters: &mut HashMap<TxId, Waiter>,
    cmd: Command,
) {
    let over_udp = branches.protocol == "UDP";
    let invalid = |e: wisesip_sip::transaction_layer::LayerError| {
        TxError::Transport(io::Error::new(io::ErrorKind::InvalidInput, e.to_string()))
    };
    // What begins something new fails at once without a way there. What the phone or a call goes on
    // with waits, on a phone that another network may come for.
    let lasting = |request: &Request| {
        let goes_on = match request.method {
            Method::Register => place.registered.load(Ordering::Relaxed),
            Method::Bye => true,
            Method::Invite => request.headers.to().is_ok_and(|to| to.tag().is_some()),
            _ => false,
        };
        goes_on && over_udp && place.follows.load(Ordering::Relaxed)
    };
    match cmd {
        Command::Request {
            request,
            to,
            reply,
            keep_via,
        } => {
            let lasting = lasting(&request);
            let kept = request.method == Method::Bye && place.follows.load(Ordering::Relaxed);
            let again = kept.then(|| Box::new((request.clone(), to)));
            let request = if keep_via {
                request
            } else {
                with_our_via(request, place, to, branches).0
            };
            match layer.send_request(request, to, Instant::now()) {
                Ok(tx) => {
                    waiters.insert(
                        tx,
                        Waiter::Final {
                            reply,
                            again,
                            lasting,
                        },
                    );
                }
                Err(e) => {
                    let _ = reply.send(Err(invalid(e)));
                }
            }
        }
        Command::Invite {
            request,
            to,
            updates,
            via,
        } => {
            let lasting = lasting(&request);
            let (request, branch) = with_our_via(request, place, to, branches);
            if let Some(via) = via {
                let _ = via.send(request.headers.get("Via").unwrap_or_default().to_string());
            }
            match layer.send_request(request, to, Instant::now()) {
                Ok(tx) => {
                    waiters.insert(
                        tx,
                        Waiter::Invite {
                            updates,
                            branch,
                            lasting,
                        },
                    );
                }
                Err(e) => {
                    let _ = updates.send(Err(invalid(e)));
                }
            }
        }
        Command::Stateless { message, to } => {
            let message = match message {
                SipMessage::Request(request) => {
                    SipMessage::Request(with_our_via(request, place, to, branches).0)
                }
                response => response,
            };
            layer.send_stateless(message, to);
        }
        // Handled by the caller.
        Command::Listen(_)
        | Command::Claim(_)
        | Command::Respond { .. }
        | Command::KeepAlive { .. }
        | Command::Replace { .. }
        | Command::GiveUp => {}
    }
}

/// Replace the request's Via with ours: our `sent-by` and a fresh branch, which is returned.
fn with_our_via(
    mut request: Request,
    place: &Place,
    to: SocketAddr,
    branches: &mut BranchGen,
) -> (Request, String) {
    let sent_by = sent_by(place.local_addr(), to);
    let branch = branches.next();
    // Behind a NAT that address is not where the response has to go (RFC 3581). Over a connection it
    // is asked for by who has to take the address that the registrar saw back one day.
    let rport = if branches.protocol == "UDP" || place.follows.load(Ordering::Relaxed) {
        ";rport"
    } else {
        ""
    };
    let mut headers = Headers::new();
    headers.push(
        "Via",
        format!(
            "SIP/2.0/{} {sent_by}{rport};branch={branch}",
            branches.protocol
        ),
    );
    for (name, value) in request.headers.iter() {
        if !is_via(name) {
            headers.push(name, value);
        }
    }
    request.headers = headers;
    (request, branch)
}

/// Via may appear as `Via` or its compact form `v`.
fn is_via(name: &str) -> bool {
    name.eq_ignore_ascii_case("Via") || name.eq_ignore_ascii_case("v")
}

/// Our `sent-by`. A socket bound to the unspecified address has no usable IP, so ask the OS
/// which local address routes to `to` (a connected UDP socket sends nothing).
fn sent_by(local: SocketAddr, to: SocketAddr) -> SocketAddr {
    if !local.ip().is_unspecified() {
        return local;
    }
    let bind: SocketAddr = match to {
        SocketAddr::V4(_) => ([0, 0, 0, 0], 0).into(),
        SocketAddr::V6(_) => (IpAddr::V6(std::net::Ipv6Addr::UNSPECIFIED), 0).into(),
    };
    let ip = UdpSocket::bind(bind)
        .and_then(|s| s.connect(to).map(|()| s))
        .and_then(|s| s.local_addr())
        .map(|a| a.ip())
        .unwrap_or(local.ip());
    SocketAddr::new(ip, local.port())
}

fn on_datagram(
    layer: &mut TransactionLayer,
    answered: &mut Answered,
    bytes: &[u8],
    from: SocketAddr,
) {
    // A far end's keep-alive (`\r\n\r\n`, or a lone `\r\n` pong) says nothing to answer.
    if !bytes.is_empty() && bytes.iter().all(|b| matches!(b, b'\r' | b'\n')) {
        return;
    }
    let message = match parse(bytes) {
        Ok(message) => message,
        Err(e) => {
            tracing::warn!(%from, "dropping unparseable datagram: {e}");
            return;
        }
    };
    match layer.handle_message(message, from, Instant::now()) {
        None => {}
        // A repeated 2xx to an INVITE goes to the call that owns it.
        Some(SipMessage::Response(response)) if is_invite_2xx(&response) => {
            let branch = response
                .headers
                .via()
                .ok()
                .and_then(|v| v.first().and_then(|v| v.branch().map(str::to_string)));
            match branch.and_then(|b| answered.get(&b)) {
                Some((updates, _)) => {
                    let _ = updates.send(Ok(response));
                }
                None => tracing::warn!(%from, "dropping a 2xx that matches no call"),
            }
        }
        Some(SipMessage::Response(response)) => {
            tracing::warn!(%from, status = response.status,
                "dropping a response that matches no transaction");
        }
        // The layer consumes every request.
        Some(SipMessage::Request(_)) => {}
    }
}

fn is_invite_2xx(response: &Response) -> bool {
    (200..300).contains(&response.status)
        && response
            .headers
            .cseq()
            .is_ok_and(|c| c.method == Method::Invite)
}

/// What one pass of the driver needs besides the socket and the layer.
struct Pump<'a> {
    waiters: &'a mut HashMap<TxId, Waiter>,
    answered: &'a mut Answered,
    listener: &'a mut Option<mpsc::UnboundedSender<Incoming>>,
    claims: &'a [Claim],
    own_commands: &'a mpsc::WeakUnboundedSender<Command>,
    moves: u64,
    timers: Timers,
}

impl Pump<'_> {
    /// Put on the wire what the layer queued, and tell callers what it reported; again, until
    /// the layer is quiet, because answering an event can queue more to send.
    async fn run(&mut self, transport: &Wire, layer: &mut TransactionLayer) {
        loop {
            let mut worked = false;
            // A failed send fails that transaction's caller once, unless it is a lasting one; the
            // transaction's own timers still end it.
            while let Some(transmit) = layer.poll_transmit() {
                worked = true;
                let Err(e) = transport.send_to(&transmit.bytes, transmit.to).await else {
                    continue;
                };
                let of = transmit
                    .tx
                    .filter(|tx| self.waiters.get(tx).is_some_and(|w| !w.is_lasting()));
                if let Some(waiter) = of.and_then(|tx| self.waiters.remove(&tx)) {
                    waiter.fail(TxError::Transport(e));
                } else {
                    tracing::debug!("not sent: {e}");
                }
            }
            while let Some(event) = layer.poll_event() {
                worked = true;
                self.on_event(layer, event);
            }
            if !worked {
                return;
            }
        }
    }

    /// Hand `incoming` to the call it belongs to, else to the listener. Returns it when nobody
    /// takes it.
    fn deliver(&self, mut incoming: Incoming) -> Option<Incoming> {
        for claim in self.claims {
            if (claim.belongs)(incoming.request()) {
                match claim.requests.send(incoming) {
                    Ok(()) => return None,
                    Err(e) => incoming = e.0,
                }
            }
        }
        match self.listener.as_ref() {
            Some(listener) => listener.send(incoming).err().map(|e| e.0),
            None => Some(incoming),
        }
    }

    fn on_event(&mut self, layer: &mut TransactionLayer, event: LayerEvent) {
        match event {
            LayerEvent::Response { tx, response } => {
                let is_final = response.status >= 200;
                match self.waiters.get(&tx) {
                    Some(Waiter::Invite { updates, .. }) => {
                        let _ = updates.send(Ok(response.clone()));
                    }
                    Some(Waiter::Final { .. }) if !is_final => {
                        tracing::debug!(status = response.status, "provisional response");
                    }
                    _ => {}
                }
                if !is_final {
                    return;
                }
                match self.waiters.remove(&tx) {
                    Some(Waiter::Final { reply, .. }) => {
                        let _ = reply.send(Ok(response));
                    }
                    Some(Waiter::Invite {
                        updates, branch, ..
                    }) if response.status < 300 => {
                        let until = Instant::now() + self.timers.t1 * 64;
                        self.answered.insert(branch, (updates, until));
                    }
                    _ => {}
                }
            }
            LayerEvent::ClientTimeout { tx } => {
                if let Some(waiter) = self.waiters.remove(&tx) {
                    waiter.fail(TxError::Timeout);
                }
            }
            LayerEvent::Request { tx, request, from } => {
                // Answered so when nobody takes it: as a client that is not in a call.
                let refusal = outside_dialog(&request);
                let Some(commands) = self.own_commands.upgrade() else {
                    let _ = layer.send_response(tx, refusal, Instant::now());
                    return;
                };
                let tx = ServerTx {
                    id: tx,
                    of: self.moves,
                    commands,
                    refusal: Box::new(refusal),
                    answered: AtomicBool::new(false),
                };
                if let Some(refused) = self.deliver(Incoming::Request { request, from, tx }) {
                    *self.listener = None;
                    let method = &refused.request().method;
                    tracing::debug!(%from, %method, "refusing request");
                    // Dropping it sends the refusal.
                }
            }
            LayerEvent::Ack { request, from } => {
                let _ = self.deliver(Incoming::Ack { request, from });
            }
            // The call that sent the rejection has already let go of it.
            LayerEvent::ServerTimeout { .. } => {}
        }
    }
}

/// Branch generator. The suffix is NOT cryptographically random and need not be (RFC 3261
/// 8.1.1.7 asks only for uniqueness): a per-driver `RandomState` (randomly keyed by std) hashes a
/// counter and the clock. The counter is also written out verbatim, so two branches from one
/// driver can never collide.
struct BranchGen {
    state: RandomState,
    counter: u64,
    /// The transport name that goes into Via with each branch: `UDP`, `TCP` or `TLS`.
    protocol: &'static str,
}

impl BranchGen {
    fn new(protocol: &'static str) -> Self {
        BranchGen {
            state: RandomState::new(),
            counter: 0,
            protocol,
        }
    }

    fn next(&mut self) -> String {
        self.counter += 1;
        let mut h = self.state.build_hasher();
        self.counter.hash(&mut h);
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or_default()
            .hash(&mut h);
        format!("{MAGIC_COOKIE}{:016x}{:x}", h.finish(), self.counter)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_persistently_failing_receive_is_retried_with_backoff_not_in_a_hot_loop() {
        let calls = Arc::new(AtomicUsize::new(0));
        let failing = Wire::Failing(calls.clone());
        let driver = Driver::spawn(failing, Timers::default(), Transport::Udp);
        tokio::time::sleep(Duration::from_millis(300)).await;
        drop(driver);
        // 10 ms doubling: attempts at about 0, 10, 30, 70, 150 and 310 ms.
        let n = calls.load(Ordering::SeqCst);
        assert!((2..=8).contains(&n), "{n} receive attempts in 300 ms");
    }

    fn asking(method: &str, to: &str) -> Request {
        let text = format!(
            "{method} sip:1002@127.0.0.1 SIP/2.0\r\nVia: SIP/2.0/UDP x;branch=z9hG4bKx\r\n\
             Max-Forwards: 70\r\nFrom: <sip:1001@127.0.0.1>;tag=us\r\nTo: {to}\r\n\
             Call-ID: one\r\nCSeq: 2 {method}\r\nContent-Length: 0\r\n\r\n"
        );
        match parse(text.as_bytes()).unwrap() {
            SipMessage::Request(request) => request,
            SipMessage::Response(_) => unreachable!(),
        }
    }

    #[tokio::test]
    async fn without_a_route_what_belongs_to_the_phone_or_a_call_waits_for_the_next_network() {
        let far = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let at = far.local_addr().unwrap();
        let there = "<sip:1002@127.0.0.1>;tag=far";
        let nobody = "<sip:1002@127.0.0.1>";
        let quiet = Duration::from_millis(200);
        let failed = |e: &TxError| matches!(e, TxError::Transport(e) if e.kind() == io::ErrorKind::NetworkUnreachable);

        // One that does not follow the device says so at once.
        let driver = Driver::spawn(Wire::NoRoute, Timers::default(), Transport::Udp);
        let bye = driver.send_request(asking("BYE", there), at).await;
        assert!(failed(&bye.unwrap_err()));

        let driver = Driver::spawn(Wire::NoRoute, Timers::default(), Transport::Udp);
        driver.may_follow();
        // What begins something new fails.
        let message = driver.send_request(asking("MESSAGE", nobody), at).await;
        assert!(failed(&message.unwrap_err()));
        let dialled = driver
            .send_invite(asking("INVITE", nobody), at)
            .recv()
            .await;
        assert!(failed(&dialled.unwrap().unwrap_err()));
        let first = driver.send_request(asking("REGISTER", nobody), at).await;
        assert!(failed(&first.unwrap_err()));
        driver.registration_granted();

        let mut register = Box::pin(driver.send_request(asking("REGISTER", nobody), at));
        let mut reinvite = driver.send_invite(asking("INVITE", there), at);
        let mut bye = Box::pin(driver.send_request(asking("BYE", there), at));
        assert!(tokio::time::timeout(quiet, &mut register).await.is_err());
        assert!(tokio::time::timeout(quiet, reinvite.recv()).await.is_err());
        assert!(tokio::time::timeout(quiet, &mut bye).await.is_err());

        let wire = crate::UdpTransport::bind("127.0.0.1:0".parse().unwrap())
            .await
            .unwrap();
        driver.replace(Wire::Udp(wire), at).await;
        assert!(driver.is_between(&register.await.unwrap_err()));
        assert!(driver.is_between(&reinvite.recv().await.unwrap().unwrap_err()));
        let mut buf = [0u8; 2048];
        let got = tokio::time::timeout(Duration::from_secs(5), far.recv_from(&mut buf)).await;
        let (n, _) = got.expect("the BYE").unwrap();
        assert!(buf[..n].starts_with(b"BYE "));
    }

    /// Counts the events logged at warn level or above.
    struct Warnings(Arc<AtomicUsize>);

    impl tracing::Subscriber for Warnings {
        fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
            true
        }
        fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
            tracing::span::Id::from_u64(1)
        }
        fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
        fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
        fn event(&self, event: &tracing::Event<'_>) {
            if *event.metadata().level() <= tracing::Level::WARN {
                self.0.fetch_add(1, Ordering::SeqCst);
            }
        }
        fn enter(&self, _: &tracing::span::Id) {}
        fn exit(&self, _: &tracing::span::Id) {}
    }

    fn warnings_from(datagram: &[u8]) -> usize {
        let count = Arc::new(AtomicUsize::new(0));
        let mut layer = TransactionLayer::new(Timers::default(), false);
        let mut answered = Answered::new();
        let from = SocketAddr::from(([127, 0, 0, 1], 5060));
        tracing::subscriber::with_default(Warnings(count.clone()), || {
            on_datagram(&mut layer, &mut answered, datagram, from);
        });
        count.load(Ordering::SeqCst)
    }

    #[test]
    fn a_datagram_of_only_line_ends_is_dropped_without_a_warning() {
        // Control: garbage is reported, so the count can see a warning.
        assert_eq!(warnings_from(b"garbage"), 1);
        assert_eq!(warnings_from(b"\r\n\r\n"), 0);
        assert_eq!(warnings_from(b"\r\n"), 0);
    }

    #[test]
    fn backoff_doubles_from_10ms_to_a_1s_cap_and_resets_on_success() {
        let mut b = Backoff::new();
        let steps: Vec<u128> = (0..9).map(|_| b.next_delay().as_millis()).collect();
        assert_eq!(steps, [10, 20, 40, 80, 160, 320, 640, 1000, 1000]);
        b.reset();
        assert_eq!(b.next_delay().as_millis(), 10);
    }
}
