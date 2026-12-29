//! Account-level operations on top of the [`Driver`]: REGISTER here, calls in `call.rs`.

use crate::driver::{Driver, TxError};
use crate::dtls::DtlsProvider;
use crate::follow::{Connection, Follow, LIMIT, PAUSE};
use crate::gather::{Gathering, IceServers, TurnServer, TurnTls, gather};
use crate::ice::Ice;
use crate::line::Patience;
use crate::media::MediaSession;
use crate::network::{Family, Network};
use crate::srtp::{KeyExchange, MediaEncryption, MediaEncryptionError, Srtp, SrtpProvider};
use crate::tls::TlsProvider;
use crate::video::{VideoOptions, VideoSession};
use std::{
    collections::hash_map::RandomState,
    fmt,
    hash::{BuildHasher, Hash, Hasher},
    io,
    net::SocketAddr,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::sync::{mpsc, oneshot, watch};
use wisesip_sdp::{IceDescription, LocalDtls, LocalKey, LocalVideo};
use wisesip_sip::digest::has_control_char;
use wisesip_sip::registration::{Registration, RegistrationConfig, RegistrationEvent};
use wisesip_sip::{Request, Response};

/// Lifetime requested in REGISTER, in seconds.
const REQUESTED_EXPIRES: u32 = 3600;

/// How often a UDP registration sends its keep-alive datagram.
const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(15);

/// How the account reaches its registrar. It has to be the transport of the driver the
/// account is used on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transport {
    Udp,
    Tcp,
    Tls,
}

#[derive(Clone)]
pub struct Account {
    pub user: String,
    pub password: String,
    pub domain: String,
    pub port: u16,
    pub transport: Transport,
    /// Where every request goes instead of `domain` and `port`: `"host:port"`, or `"host"`
    /// for port 5060 (5061 over TLS). `None` sends them to `domain`.
    pub outbound_proxy: Option<String>,
}

impl Account {
    /// The host and port requests are sent to.
    pub fn server(&self) -> (String, u16) {
        let default_port = if self.transport == Transport::Tls {
            5061
        } else {
            5060
        };
        match &self.outbound_proxy {
            None if self.port == 0 && self.transport == Transport::Tls => {
                (self.domain.clone(), default_port)
            }
            None => (self.domain.clone(), self.port),
            Some(proxy) => {
                // Not a form we know: the whole string is the host, so resolving it fails.
                let whole = || (proxy.clone(), default_port);
                let port = |p: &str| p.parse::<u16>().ok().filter(|&p| p != 0);
                // An IPv6 address has colons of its own: with a port it comes in brackets.
                if let Some(inner) = proxy.strip_prefix('[') {
                    let Some((host, rest)) = inner.split_once(']') else {
                        return whole();
                    };
                    if host.parse::<std::net::Ipv6Addr>().is_err() {
                        return whole();
                    }
                    return match rest {
                        "" => (host.to_string(), default_port),
                        _ => match rest.strip_prefix(':').and_then(port) {
                            Some(p) => (host.to_string(), p),
                            None => whole(),
                        },
                    };
                }
                if proxy.parse::<std::net::Ipv6Addr>().is_ok() {
                    return whole();
                }
                match proxy.rsplit_once(':') {
                    None => whole(),
                    Some((host, p)) => match port(p) {
                        Some(p) if !host.is_empty() => (host.to_string(), p),
                        _ => whole(),
                    },
                }
            }
        }
    }
}

/// The password stays out of logs and error output.
impl std::fmt::Debug for Account {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Account")
            .field("user", &self.user)
            .field("password", &"<hidden>")
            .field("domain", &self.domain)
            .field("port", &self.port)
            .field("transport", &self.transport)
            .field("outbound_proxy", &self.outbound_proxy)
            .finish()
    }
}

/// What an offer says of where the far end is.
#[derive(Clone, Copy)]
pub(crate) struct FarPlace<'a> {
    pub(crate) remote: SocketAddr,
    pub(crate) ice: Option<&'a IceDescription>,
}

impl FarPlace<'_> {
    fn has_ipv6_only(&self) -> bool {
        let candidates = self.ice.map_or(&[][..], |ice| &ice.candidates);
        let mut all = candidates.iter().map(|c| c.address).chain([self.remote]);
        all.all(|at| at.is_ipv6())
    }
}

/// A successful registration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Registered {
    pub expires: u32,
}

#[derive(Debug)]
pub enum RegisterError {
    /// The registrar refused with a final status other than an authentication failure.
    Rejected {
        status: u16,
        reason: String,
    },
    /// Credentials were refused (401, 403 or 407 after one authenticated attempt).
    AuthFailed {
        status: u16,
    },
    Timeout,
    Transport(io::Error),
    /// The account cannot be put on the wire (for example a control character in a field).
    InvalidAccount(String),
}

impl fmt::Display for RegisterError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RegisterError::Rejected { status, reason } => write!(f, "{status} {reason}"),
            RegisterError::AuthFailed { status } => {
                write!(f, "{status} authentication failed")
            }
            RegisterError::Timeout => f.write_str("registration timed out"),
            RegisterError::Transport(e) => write!(f, "transport error: {e}"),
            RegisterError::InvalidAccount(why) => write!(f, "invalid account: {why}"),
        }
    }
}

impl std::error::Error for RegisterError {}

impl From<TxError> for RegisterError {
    fn from(e: TxError) -> Self {
        match e {
            TxError::Timeout => RegisterError::Timeout,
            TxError::Transport(e) => RegisterError::Transport(e),
        }
    }
}

#[derive(Debug)]
pub struct Client {
    pub(crate) driver: Driver,
    keepalive_interval: Duration,
    /// With it, calls are SRTP: or refused, or plain when `plain_will_do`.
    pub(crate) srtp: Option<Srtp>,
    key_exchange: KeyExchange,
    /// `MediaEncryption::Optional`.
    plain_will_do: bool,
    pub(crate) ice: Ice,
    /// Who is asked for the public address of a call's audio, and for a relay.
    servers: Mutex<IceServers>,
    turn_tls: Option<TurnTls>,
    network: Network,
    /// The client goes on when the device moves to another network.
    pub(crate) follow: Option<Follow>,
    /// How many calls are over for us and still have to send their BYE, or to get its answer.
    leaving: watch::Sender<usize>,
    /// Keeps the lookup for a call open until it is told (test hook).
    #[cfg(test)]
    pub(crate) lookup_gate: Option<std::sync::Arc<Checkpoint>>,
    /// Keeps a phone from listening, once registered, until it is told (test hook).
    #[cfg(test)]
    pub(crate) listen_gate: Option<std::sync::Arc<Checkpoint>>,
}

/// A place where a task waits in a test until it is let go, and says that it is there. A release
/// is for the next task that has come or comes to wait and has not been released; one that was
/// given up (its future dropped) has used it.
#[cfg(test)]
#[derive(Debug, Default)]
pub(crate) struct Checkpoint {
    pub(crate) reached: tokio::sync::Notify,
    arrivals: std::sync::atomic::AtomicUsize,
    released: std::sync::atomic::AtomicUsize,
    changed: tokio::sync::Notify,
}

#[cfg(test)]
impl Checkpoint {
    pub(crate) async fn wait(&self) {
        use std::sync::atomic::Ordering::SeqCst;
        let ticket = self.arrivals.fetch_add(1, SeqCst);
        self.reached.notify_one();
        loop {
            let changed = self.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            if self.released.load(SeqCst) > ticket {
                return;
            }
            changed.await;
        }
    }

    pub(crate) fn release(&self) {
        self.released
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.changed.notify_waiters();
    }
}

/// One of the calls that [`Client::all_left`] waits for, until it is dropped.
pub(crate) struct Leaving(pub(crate) watch::Sender<usize>);

impl Drop for Leaving {
    fn drop(&mut self) {
        self.0.send_modify(|calls| *calls -= 1);
    }
}

impl Client {
    pub fn new(driver: Driver) -> Client {
        Client {
            driver,
            keepalive_interval: KEEPALIVE_INTERVAL,
            srtp: None,
            key_exchange: KeyExchange::default(),
            plain_will_do: false,
            ice: Ice::Off,
            servers: Mutex::default(),
            turn_tls: None,
            network: Network::default(),
            follow: None,
            leaving: watch::Sender::new(0),
            #[cfg(test)]
            lookup_gate: None,
            #[cfg(test)]
            listen_gate: None,
        }
    }

    pub(crate) fn leaving(&self) -> Leaving {
        self.leaving.send_modify(|calls| *calls += 1);
        Leaving(self.leaving.clone())
    }

    /// Wait until no call is leaving.
    pub(crate) async fn all_left(&self) {
        let _ = self.leaving.subscribe().wait_for(|calls| *calls == 0).await;
    }

    /// Send the keep-alive of a UDP registration this often instead of every 15 s.
    pub fn with_keepalive_interval(mut self, interval: Duration) -> Client {
        self.keepalive_interval = interval;
        self
    }

    /// Look for a way to the far end of every call with ICE.
    pub fn with_ice(mut self, ice: Ice) -> Client {
        self.ice = ice;
        self
    }

    /// Ask the STUN server at `host` and `port` for the public address of every call's audio
    /// and video, and offer that too. Only with ICE.
    pub fn with_stun_server(self, host: impl Into<String>, port: u16) -> Client {
        self.locked_servers().stun = Some((host.into(), port));
        self
    }

    /// Have `server` pass the audio of a call on when nothing goes directly. Only with ICE. Give
    /// the same server over UDP, TCP and TLS for networks that block some of them.
    pub fn with_turn_server(self, server: TurnServer) -> Client {
        self.locked_servers().turn.push(server);
        self
    }

    /// What connects to a TURN server over TLS. The certificate has to be for the server's host.
    pub fn with_turn_tls(mut self, provider: Arc<dyn TlsProvider>) -> Client {
        self.turn_tls = Some(TurnTls(provider));
        self
    }

    /// Go by `network`, and not only by what the system says.
    #[doc(hidden)]
    pub fn with_network(mut self, network: Network) -> Client {
        self.network = network;
        self
    }

    /// Use `servers`, and no other, for the calls that begin from now on: the password of a TURN
    /// server may end while the client lives. A call that rings or runs keeps what it has.
    pub fn set_ice_servers(&self, servers: IceServers) {
        *self.locked_servers() = servers;
    }

    /// Have a phone go on when the device moves to another network, which the app tells it of with
    /// [`PhoneHandle::network_changed`](crate::PhoneHandle::network_changed): it connects from there,
    /// registers again and takes a running call along. A phone that has lost its connection waits for
    /// that for 30 s; without this, or when they are over, it stops. `tls` makes the new connection of
    /// an account over TLS.
    pub fn with_network_changes(mut self, tls: Option<Arc<dyn TlsProvider>>) -> Client {
        self.driver.may_follow();
        self.follow = Some(Follow {
            tls: tls.map(TurnTls),
            limit: LIMIT,
            towards: crate::network::towards,
        });
        self
    }

    /// Wait for another network for `limit` instead of 30 s.
    #[doc(hidden)]
    pub fn with_network_limit(mut self, limit: Duration) -> Client {
        if let Some(follow) = &mut self.follow {
            follow.limit = limit;
        }
        self
    }

    fn locked_servers(&self) -> MutexGuard<'_, IceServers> {
        self.servers.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Wait until the calls that are over have sent their last: a BYE whose answer is due, or the
    /// end of a relay. Two seconds at most. For a program that ends after its calls.
    pub async fn settled(&self) {
        let _ = tokio::time::timeout(crate::call::SILENT_BYE_WAIT, self.all_left()).await;
    }

    /// Our side of ICE for the stream on the sockets of `media`, which the far end finds at
    /// `address`. `None` when it is off.
    pub(crate) fn describe_ice(
        &self,
        media: &MediaSession,
        address: std::net::IpAddr,
    ) -> io::Result<Option<IceDescription>> {
        let mut ours = (self.ice != Ice::Off)
            .then(|| crate::ice::describe(&media.hosts(address)))
            .transpose()?;
        if let Some(ours) = ours.as_mut().filter(|_| self.ice == Ice::RelayOnly) {
            ours.candidates.clear();
        }
        Ok(ours)
    }

    /// Asks the servers for what `media`'s sockets need, for a stream of this `patience`, and the
    /// network for a way to IPv4 if they have none. `None` when nobody is to be asked. `far` is known
    /// when we answer. Without ICE it is not told of a relay, unless we have no address of its
    /// family, or there is nothing else: then a TURN server is only asked for the public address,
    /// which it does not see over a connection.
    pub(crate) fn gather(
        &self,
        media: &MediaSession,
        patience: Patience,
        far: Option<FarPlace>,
    ) -> Option<Gathering> {
        let plain = far.filter(|far| far.ice.is_none());
        let mut servers = self.locked_servers().clone();
        match self.ice {
            Ice::Off => return None,
            Ice::On if plain.is_some_and(|far| media.has(Family::of(far.remote.ip()))) => servers
                .turn
                .retain(|turn| servers.stun.is_none() && turn.transport == Transport::Udp),
            Ice::On => {}
            Ice::RelayOnly => servers.stun = None,
        }
        let nobody = servers == IceServers::default() && !media.lacks_ipv4();
        // An address of IPv6 of the relay is for a far end that has nothing else. A call that we make
        // may go to one. But over UDP some networks lose what does not fit in one packet, so there we
        // do without it beside addresses of our own, unless we answer and none of those is of IPv6.
        let short = self.driver.transport() == Transport::Udp && self.ice != Ice::RelayOnly;
        let both = match far {
            Some(far) => far.has_ipv6_only() && !(short && media.has(Family::V6)),
            None => !short,
        };
        (!nobody || self.ice == Ice::RelayOnly).then(|| {
            gather(
                media.sockets(),
                self.network.clone(),
                servers,
                both,
                self.turn_tls.clone(),
                patience,
                self.leaving(),
            )
        })
    }

    /// Encrypt the media of every call as `encryption` says, with SRTP from `srtp` and keys of its
    /// own for each stream. `key_exchange` is what our offers ask for. With `dtls` an offer that
    /// asks for the other is answered too; without it DTLS cannot be asked for. Refused unless the
    /// client's signalling goes over TLS.
    pub fn with_media_encryption(
        mut self,
        encryption: MediaEncryption,
        key_exchange: KeyExchange,
        srtp: Arc<dyn SrtpProvider>,
        dtls: Option<Arc<dyn DtlsProvider>>,
    ) -> Result<Client, MediaEncryptionError> {
        self.srtp = match (encryption, key_exchange) {
            (MediaEncryption::Off, _) => None,
            _ if self.driver.transport() != Transport::Tls => {
                return Err(MediaEncryptionError::NeedsTls);
            }
            (_, KeyExchange::Dtls) if dtls.is_none() => {
                return Err(MediaEncryptionError::NoDtls);
            }
            _ => Some(Srtp { srtp, dtls }),
        };
        self.key_exchange = key_exchange;
        self.plain_will_do = encryption == MediaEncryption::Optional;
        Ok(self)
    }

    /// The sockets of a stream of a call in which `ours` is our address. ICE has use for one of the
    /// other family too.
    pub(crate) async fn bind_media(&self, ours: std::net::IpAddr) -> io::Result<MediaSession> {
        let mut media = MediaSession::bind(self.media_bind_address()).await?;
        media.may_move = self.follow.is_some();
        let beside = (self.ice != Ice::Off).then(|| self.network.beside(ours));
        Ok(media.beside(beside.flatten()))
    }

    /// The sockets of a call's audio, and our key for it when calls are encrypted.
    pub(crate) async fn bind_audio(
        &self,
        ours: std::net::IpAddr,
    ) -> io::Result<(MediaSession, Option<LocalKey>)> {
        let media = self.bind_media(ours).await?;
        Ok(match &self.srtp {
            Some(srtp) => {
                let key = LocalKey {
                    key: srtp.inline_key()?,
                    optional: self.plain_will_do,
                    dtls: srtp.dtls.as_ref().map(|dtls| LocalDtls {
                        fingerprint: dtls.fingerprint(),
                        offered: self.key_exchange == KeyExchange::Dtls,
                        // Media can flow sooner than if we waited for the far end to begin.
                        active: true,
                        video_active: true,
                    }),
                };
                (media.with_plugins(srtp.clone()), Some(key))
            }
            None => (media, None),
        })
    }

    /// The sockets of a call's video, never the audio's, and our side of it for the session
    /// description, with a key of its own when calls are encrypted. `None` when `video` is off.
    pub(crate) async fn bind_video(
        &self,
        video: &VideoOptions,
        ours: std::net::IpAddr,
    ) -> io::Result<Option<(VideoSession, LocalVideo)>> {
        if !video.enabled() {
            return Ok(None);
        }
        let session = VideoSession::of(self.bind_media(ours).await?);
        let (session, crypto) = match &self.srtp {
            Some(srtp) => (session.with_plugins(srtp.clone()), Some(srtp.inline_key()?)),
            None => (session, None),
        };
        let local = LocalVideo {
            port: session.local_port(),
            crypto,
            ice: None,
        };
        Ok(Some((session, local)))
    }

    /// REGISTER `account`, answering one digest challenge. Each request is sent once per
    /// challenge: a second 401/403 is final. The registration is left to expire by itself.
    pub async fn register(&self, account: Account) -> Result<Registered, RegisterError> {
        let (_, _, expires) = self.start_registration(account).await?;
        Ok(Registered { expires })
    }

    /// Register `account` and keep it registered: a background task refreshes the registration
    /// at 90% of its lifetime until the handle is dropped or
    /// [`unregister`](RegistrationHandle::unregister) is called.
    pub async fn keep_registered(
        &self,
        account: Account,
    ) -> Result<RegistrationHandle, RegisterError> {
        let (registration, target, expires) = self.start_registration(account).await?;
        Ok(self.keep(registration, target, expires))
    }

    /// Hand a registered `registration` to the task that refreshes it.
    fn keep(
        &self,
        registration: Registration,
        target: SocketAddr,
        expires: u32,
    ) -> RegistrationHandle {
        keep_on(
            self.driver.clone(),
            registration,
            target,
            expires,
            self.keepalive_interval,
            self.follow.as_ref().map(|follow| Following {
                driver: self.driver.clone(),
                connection: self.driver.connection(),
                parameters: self.contact_parameters(),
                limit: follow.limit,
            }),
        )
    }

    /// Like [`keep_registered`](Self::keep_registered), answering the challenge from `ha1`
    /// (the MD5 of `user:realm:password`, lower-case hex) instead of `account.password`, which is
    /// not used. `contact_host` (`host:port`) is put in Contact instead of this client's own
    /// socket address, for a proxy that registers on behalf of a user at a socket of its own.
    pub async fn keep_registered_with_ha1(
        &self,
        account: Account,
        ha1: String,
        contact_host: Option<String>,
    ) -> Result<RegistrationHandle, RegisterError> {
        let (registration, target, expires) = self
            .start_registration_as(account, Some(ha1), contact_host)
            .await?;
        Ok(self.keep(registration, target, expires))
    }

    /// What follows `host:port` in our Contact URIs: the transport, when it is not UDP.
    pub(crate) fn contact_parameters(&self) -> &'static str {
        match self.driver.transport() {
            Transport::Udp => "",
            Transport::Tcp => ";transport=tcp",
            Transport::Tls => ";transport=tls",
        }
    }

    /// Where a call's media sockets bind: every interface of the signalling socket's address
    /// family. (Over TCP the signalling socket has one local address, which may be loopback;
    /// the far end's media address need not be reachable from there.)
    pub(crate) fn media_bind_address(&self) -> std::net::IpAddr {
        match self.driver.local_addr() {
            SocketAddr::V4(_) => std::net::Ipv4Addr::UNSPECIFIED.into(),
            SocketAddr::V6(_) => std::net::Ipv6Addr::UNSPECIFIED.into(),
        }
    }

    /// Build the registration and run its first REGISTER cycle.
    async fn start_registration(
        &self,
        account: Account,
    ) -> Result<(Registration, SocketAddr, u32), RegisterError> {
        self.start_registration_as(account, None, None).await
    }

    /// [`start_registration`](Self::start_registration), optionally from HA1 and with a Contact
    /// `host:port` of the caller's choice.
    async fn start_registration_as(
        &self,
        account: Account,
        ha1: Option<String>,
        contact_host: Option<String>,
    ) -> Result<(Registration, SocketAddr, u32), RegisterError> {
        if account.transport != self.driver.transport() {
            return Err(RegisterError::InvalidAccount(format!(
                "the account's transport is {:?}, which is not this connection's",
                account.transport
            )));
        }
        for (name, value) in [("user", &account.user), ("domain", &account.domain)] {
            if has_control_char(value) {
                return Err(RegisterError::InvalidAccount(format!(
                    "{name} contains a control character"
                )));
            }
        }
        let (host, port) = account.server();
        let target = resolve(&host, port, self.driver.local_addr())
            .await
            .map_err(RegisterError::Transport)?;
        let contact = self.driver.contact_addr(target);
        let ids = Ids::new();
        let mut registration = Registration::new(RegistrationConfig {
            user: account.user,
            password: account.password,
            domain: account.domain,
            contact_host: contact_host
                .unwrap_or_else(|| format!("{contact}{}", self.contact_parameters())),
            call_id: format!("{}@{}", ids.next(), contact.ip()),
            from_tag: ids.next(),
            cnonce: ids.next(),
            expires: REQUESTED_EXPIRES,
        })
        .map_err(|e| RegisterError::InvalidAccount(e.to_string()))?;
        if let Some(ha1) = ha1 {
            registration = registration.with_ha1(ha1);
        }
        let request = registration.register(Instant::now());
        let expires = cycle(&self.driver, &mut registration, request, target).await?;
        self.driver.registration_granted();
        Ok((registration, target, expires))
    }
}

/// How the requests of a registration reach the registrar. The [`Driver`] is one wire (its own
/// socket); a proxy that registers for its users from a socket of its own supplies another, so
/// that the registrar's idea of the Contact's address is that socket.
pub trait RegisterWire: Clone + Send + Sync + 'static {
    /// Send `request` to `to` (the wire puts its own Via on it, and sends it again when UDP
    /// loses it) and resolve to its final response.
    fn exchange(
        &self,
        request: Request,
        to: SocketAddr,
    ) -> impl Future<Output = Result<Response, TxError>> + Send;

    /// Send the keep-alive datagram to `to`.
    fn keepalive(&self, to: SocketAddr);
}

impl RegisterWire for Driver {
    fn exchange(
        &self,
        request: Request,
        to: SocketAddr,
    ) -> impl Future<Output = Result<Response, TxError>> + Send {
        self.send_request(request, to)
    }

    fn keepalive(&self, to: SocketAddr) {
        self.send_keepalive(to);
    }
}

/// What the task of a registration needs to follow the client to another network.
struct Following {
    driver: Driver,
    connection: watch::Receiver<Connection>,
    /// See [`Client::contact_parameters`].
    parameters: &'static str,
    /// How long it tries while nothing goes out.
    limit: Duration,
}

impl Following {
    /// The next change of the connection. Never ready without one to follow.
    async fn changed(following: &mut Option<Following>) -> Connection {
        if let Some(following) = following
            && following.connection.changed().await.is_ok()
        {
            return *following.connection.borrow_and_update();
        }
        std::future::pending().await
    }
}

/// Hand a registered `registration` to the task that refreshes it over `wire`.
fn keep_on<W: RegisterWire>(
    wire: W,
    registration: Registration,
    target: SocketAddr,
    expires: u32,
    keepalive_every: Duration,
    following: Option<Following>,
) -> RegistrationHandle {
    let (unregister, unregister_rx) = mpsc::channel(1);
    let (lost_tx, lost) = oneshot::channel();
    let loss: Arc<Loss> = Arc::default();
    let (again_tx, again) = mpsc::unbounded_channel();
    let task = tokio::spawn(keep_alive(
        wire,
        registration,
        target,
        unregister_rx,
        (loss.clone(), lost_tx),
        keepalive_every,
        (following, again_tx),
    ));
    RegistrationHandle {
        expires,
        unregister,
        lost: Some(lost),
        loss,
        again: Some(again),
        task,
    }
}

/// Register `account` at `target` over `wire`, answering the challenge from `ha1`, with
/// `contact_host` (`host:port`) in Contact, and keep it registered like
/// [`Client::keep_registered_with_ha1`] does on the driver's own socket.
pub async fn keep_registered_on<W: RegisterWire>(
    wire: W,
    account: Account,
    ha1: String,
    contact_host: String,
    target: SocketAddr,
) -> Result<RegistrationHandle, RegisterError> {
    for (name, value) in [("user", &account.user), ("domain", &account.domain)] {
        if has_control_char(value) {
            return Err(RegisterError::InvalidAccount(format!(
                "{name} contains a control character"
            )));
        }
    }
    let ids = Ids::new();
    let host = contact_host
        .rsplit_once(':')
        .map_or(contact_host.as_str(), |(host, _)| host)
        .trim_matches(['[', ']'])
        .to_string();
    let mut registration = Registration::new(RegistrationConfig {
        user: account.user,
        password: account.password,
        domain: account.domain,
        contact_host,
        call_id: format!("{}@{host}", ids.next()),
        from_tag: ids.next(),
        cnonce: ids.next(),
        expires: REQUESTED_EXPIRES,
    })
    .map_err(|e| RegisterError::InvalidAccount(e.to_string()))?
    .with_ha1(ha1);
    let request = registration.register(Instant::now());
    let expires = cycle(&wire, &mut registration, request, target).await?;
    Ok(keep_on(
        wire,
        registration,
        target,
        expires,
        KEEPALIVE_INTERVAL,
        None,
    ))
}

/// Send `request` and whatever the registration asks for next, until it is granted or refused.
/// Returns the granted lifetime in seconds (0 for an unregister).
async fn cycle<W: RegisterWire>(
    wire: &W,
    registration: &mut Registration,
    mut request: Request,
    target: SocketAddr,
) -> Result<u32, RegisterError> {
    loop {
        let response = wire.exchange(request, target).await?;
        match registration.handle_response(&response, Instant::now()) {
            RegistrationEvent::Send(next) => request = next,
            RegistrationEvent::Registered { expires } => return Ok(expires),
            RegistrationEvent::Failed { status, reason } => {
                return Err(match status {
                    401 | 403 | 407 => RegisterError::AuthFailed { status },
                    _ => RegisterError::Rejected { status, reason },
                });
            }
        }
    }
}

/// What is to be done as soon as a registration is lost, before anyone is told, who may be busy.
#[derive(Default)]
struct Loss(Mutex<LossState>);

#[derive(Default)]
struct LossState {
    happened: bool,
    then: Option<Box<dyn FnOnce() + Send>>,
}

impl Loss {
    fn state(&self) -> MutexGuard<'_, LossState> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Do `then` when it happens: now, if it has.
    fn then(&self, then: impl FnOnce() + Send + 'static) {
        let mut state = self.state();
        if !state.happened {
            state.then = Some(Box::new(then));
            return;
        }
        drop(state);
        then();
    }

    fn happens(&self) {
        let then = {
            let mut state = self.state();
            state.happened = true;
            state.then.take()
        };
        if let Some(then) = then {
            then();
        }
    }
}

impl fmt::Debug for Loss {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Loss").finish_non_exhaustive()
    }
}

/// A registration that a background task keeps alive. Dropping it stops the refreshes and
/// leaves the registration to expire; [`unregister`](Self::unregister) removes it.
#[derive(Debug)]
pub struct RegistrationHandle {
    expires: u32,
    unregister: mpsc::Sender<oneshot::Sender<Result<(), RegisterError>>>,
    /// `None` once the channel has ended: a oneshot receiver panics when polled after it
    /// completed.
    lost: Option<oneshot::Receiver<RegisterError>>,
    loss: Arc<Loss>,
    again: Option<mpsc::UnboundedReceiver<u32>>,
    task: tokio::task::JoinHandle<()>,
}

impl RegistrationHandle {
    /// The lifetime the registrar granted at first, in seconds.
    pub fn expires(&self) -> u32 {
        self.expires
    }

    /// Have `then` done as soon as a refresh has failed, by the task that refreshes and before
    /// [`lost`](Self::lost) resolves: whoever waits for that may be busy. It must not block. One
    /// that has failed already has it done now.
    pub(crate) fn when_lost(&self, then: impl FnOnce() + Send + 'static) {
        self.loss.then(then);
    }

    /// Tells the lifetime that was granted each time the client has registered from another network.
    pub(crate) fn registered_again(&mut self) -> Option<mpsc::UnboundedReceiver<u32>> {
        self.again.take()
    }

    /// Resolves when a refresh failed: the registrar refused it or stopped answering. Never
    /// resolves while the registration is healthy.
    pub async fn lost(&mut self) -> RegisterError {
        if let Some(receiver) = &mut self.lost {
            let ended = receiver.await;
            self.lost = None;
            if let Ok(error) = ended {
                return error;
            }
        }
        // The task ended without an error to report (it was told to unregister), or the error
        // was handed out already: nothing more will come.
        std::future::pending().await
    }

    /// Remove the registration (`Expires: 0`) and wait for the registrar's answer.
    pub async fn unregister(self) -> Result<(), RegisterError> {
        let (done, result) = oneshot::channel();
        let gone = || {
            RegisterError::Transport(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "the registration has already ended",
            ))
        };
        self.unregister.send(done).await.map_err(|_| gone())?;
        result.await.map_err(|_| gone())?
    }
}

impl Drop for RegistrationHandle {
    fn drop(&mut self) {
        // After an unregister the task has already returned and this does nothing.
        if !self.unregister.is_closed() {
            self.task.abort();
        }
    }
}

/// The task behind a [`RegistrationHandle`]: refresh when due, unregister when asked.
async fn keep_alive<W: RegisterWire>(
    wire: W,
    mut registration: Registration,
    mut target: SocketAddr,
    mut unregister: mpsc::Receiver<oneshot::Sender<Result<(), RegisterError>>>,
    (loss, lost): (Arc<Loss>, oneshot::Sender<RegisterError>),
    keepalive_every: Duration,
    (mut following, again): (Option<Following>, mpsc::UnboundedSender<u32>),
) {
    // A registration that is due besides the refreshes, and since when it has not gone out.
    let mut retry: Option<tokio::time::Instant> = None;
    let mut failing: Option<tokio::time::Instant> = None;
    // The moves there were, and those after which the registrar has the new address.
    let (mut moves, mut again_due) = (0, 0);
    // The first keep-alive is due one interval after the registration was granted.
    let mut keepalive = tokio::time::interval_at(
        tokio::time::Instant::now() + keepalive_every,
        keepalive_every,
    );
    keepalive.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        let refresh_at = registration
            .next_refresh()
            .map(tokio::time::Instant::from_std);
        tokio::select! {
            _ = keepalive.tick() => wire.keepalive(target),
            asked = unregister.recv() => {
                // `None`: the handle was dropped; the registration is left to expire.
                let Some(done) = asked else { return };
                let request = registration.unregister(Instant::now());
                let result = cycle(&wire, &mut registration, request, target).await;
                let _ = done.send(result.map(|_| ()));
                return;
            }
            now = Following::changed(&mut following) => {
                // Whoever listens is told that there is no connection, and ends the registration.
                if now.given_up {
                    return;
                }
                let (Some(following), Some(server)) = (&following, now.server) else {
                    continue;
                };
                if now.lost || now.moves == moves {
                    continue;
                }
                moves = now.moves;
                target = server;
                let contact = following.driver.contact_addr(server);
                if registration.move_to(format!("{contact}{}", following.parameters)).is_ok() {
                    retry = Some(tokio::time::Instant::now());
                }
            }
            () = sleep_until(earlier(refresh_at, retry)) => {
                let request = match retry.take() {
                    Some(_) => registration.register(Instant::now()),
                    None => match registration.poll_refresh(Instant::now()) {
                        Some(request) => request,
                        None => continue,
                    },
                };
                match cycle(&wire, &mut registration, request, target).await {
                    Ok(expires) => {
                        failing = None;
                        if again_due != moves {
                            again_due = moves;
                            let _ = again.send(expires);
                        }
                    }
                    Err(RegisterError::Transport(e))
                        if following.as_ref().is_some_and(|it| {
                            let since = failing.get_or_insert_with(tokio::time::Instant::now);
                            since.elapsed() < it.limit
                        }) =>
                    {
                        // Without a connection the next one is waited for, and whoever waits for it
                        // knows for how long.
                        let lost = following.as_ref().is_some_and(|it| it.connection.borrow().lost);
                        tracing::info!("cannot register now: {e}");
                        if lost {
                            failing = None;
                        } else {
                            retry = Some(tokio::time::Instant::now() + PAUSE);
                        }
                    }
                    Err(e) => {
                        loss.happens();
                        let _ = lost.send(e);
                        return;
                    }
                }
            }
        }
    }
}

fn earlier(
    one: Option<tokio::time::Instant>,
    other: Option<tokio::time::Instant>,
) -> Option<tokio::time::Instant> {
    one.into_iter().chain(other).min()
}

pub(crate) async fn sleep_until(at: Option<tokio::time::Instant>) {
    match at {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending().await,
    }
}

/// Resolve `domain` to an address of the same family as the bound socket `local`.
pub(crate) async fn resolve(domain: &str, port: u16, local: SocketAddr) -> io::Result<SocketAddr> {
    let found = crate::lookup::lookup(domain, port).await?;
    pick_family(&found, local, domain)
}

fn pick_family(found: &[SocketAddr], local: SocketAddr, domain: &str) -> io::Result<SocketAddr> {
    if found.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("cannot resolve {domain}"),
        ));
    }
    found
        .iter()
        .copied()
        .find(|a| a.is_ipv4() == local.is_ipv4())
        .ok_or_else(|| {
            let family = if local.is_ipv4() { "IPv4" } else { "IPv6" };
            io::Error::new(
                io::ErrorKind::NotFound,
                format!("{domain} has no {family} address, but the local socket is {family}"),
            )
        })
}

/// Unique-enough tokens for Call-ID, tag and cnonce (uniqueness, not secrecy, is required).
pub(crate) struct Ids {
    state: RandomState,
    /// Atomic so that a future holding `&Ids` across an await stays `Send`.
    counter: AtomicU64,
}

impl Ids {
    pub(crate) fn new() -> Self {
        Ids {
            state: RandomState::new(),
            counter: AtomicU64::new(0),
        }
    }

    pub(crate) fn next(&self) -> String {
        let n = self.counter.fetch_add(1, Ordering::Relaxed) + 1;
        let mut h = self.state.build_hasher();
        n.hash(&mut h);
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or_default()
            .hash(&mut h);
        format!("{:016x}", h.finish())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;

    /// Whoever hears of the loss finds that what is to be done for it has been done, also when
    /// that was said only after it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn what_is_to_be_done_for_a_loss_is_done_before_anyone_is_told() {
        /// It grants 1 s, and refuses the refresh after it.
        #[derive(Clone, Default)]
        struct Wire(Arc<AtomicBool>);
        impl RegisterWire for Wire {
            async fn exchange(&self, request: Request, _: SocketAddr) -> Result<Response, TxError> {
                if self.0.swap(true, Ordering::SeqCst) {
                    return Ok(Response::for_request(&request, 503, "Service Unavailable"));
                }
                let mut ok = Response::for_request(&request, 200, "OK");
                ok.headers.push("Expires", "1");
                Ok(ok)
            }

            fn keepalive(&self, _: SocketAddr) {}
        }
        let account = Account {
            outbound_proxy: None,
            user: "1001".into(),
            password: String::new(),
            domain: "127.0.0.1".into(),
            port: 5060,
            transport: Transport::Udp,
        };
        let to = "127.0.0.1:5060".parse().unwrap();
        let (ha1, host) = (String::new(), "127.0.0.1:5070".to_string());
        let kept = keep_registered_on(Wire::default(), account, ha1, host, to).await;
        let mut registration = kept.unwrap();
        let done = Arc::new(AtomicBool::new(false));
        let doing = done.clone();
        registration.when_lost(move || {
            std::thread::sleep(Duration::from_millis(100));
            doing.store(true, Ordering::SeqCst);
        });
        assert!(!done.load(Ordering::SeqCst), "nothing is lost yet");
        let lost = tokio::time::timeout(Duration::from_secs(10), registration.lost());
        assert!(matches!(
            lost.await,
            Ok(RegisterError::Rejected { status: 503, .. })
        ));
        assert!(done.load(Ordering::SeqCst), "told before it was done");
        let late = Arc::new(AtomicBool::new(false));
        let doing = late.clone();
        registration.when_lost(move || doing.store(true, Ordering::SeqCst));
        assert!(late.load(Ordering::SeqCst), "it is lost already");
    }

    /// Without ICE nothing has a use for a socket of the other family.
    #[tokio::test]
    async fn only_ice_binds_sockets_of_both_families() {
        let v4 = std::net::IpAddr::from([127, 0, 0, 1]);
        for (ice, families) in [(Ice::Off, 1), (Ice::On, 2), (Ice::RelayOnly, 2)] {
            let sip = crate::UdpTransport::bind((v4, 0).into()).await.unwrap();
            let client = Client::new(Driver::start(sip)).with_ice(ice);
            // Both the audio's and the video's come from here.
            let hosts = client.bind_media(v4).await.unwrap().hosts(v4);
            assert_eq!(hosts.len(), families, "{ice:?}: {hosts:?}");
            assert!(hosts[0].iter().all(|host| host.ip() == v4));
        }
    }

    /// A wire that grants the registration for an hour and has nothing else to say.
    #[derive(Clone)]
    struct Granting;
    impl RegisterWire for Granting {
        async fn exchange(&self, request: Request, _: SocketAddr) -> Result<Response, TxError> {
            let mut ok = Response::for_request(&request, 200, "OK");
            ok.headers.push("Expires", "3600");
            Ok(ok)
        }

        fn keepalive(&self, _: SocketAddr) {}
    }

    async fn granted() -> RegistrationHandle {
        let account = Account {
            outbound_proxy: None,
            user: "1001".into(),
            password: String::new(),
            domain: "127.0.0.1".into(),
            port: 5060,
            transport: Transport::Udp,
        };
        let to = "127.0.0.1:5060".parse().unwrap();
        keep_registered_on(
            Granting,
            account,
            String::new(),
            "127.0.0.1:5070".into(),
            to,
        )
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn lost_asked_again_after_the_task_ended_without_an_error_waits_on_and_does_not_panic() {
        let mut registration = granted().await;
        // The task ends with nothing to report: its end of the channel is dropped unsent.
        registration.task.abort();
        let first = tokio::time::timeout(Duration::from_millis(200), registration.lost()).await;
        assert!(first.is_err(), "no loss to report: {first:?}");
        let second = tokio::time::timeout(Duration::from_millis(200), registration.lost()).await;
        assert!(second.is_err(), "no loss to report: {second:?}");
    }

    #[test]
    fn an_account_printed_for_debugging_does_not_show_its_password() {
        let account = super::Account {
            outbound_proxy: None,
            user: "1001".into(),
            password: "s3cret-pw".into(),
            domain: "example.com".into(),
            port: 5060,
            transport: super::Transport::Udp,
        };
        let printed = format!("{account:?}");
        assert!(!printed.contains("s3cret-pw"), "{printed}");
        assert!(
            printed.contains("1001") && printed.contains("example.com"),
            "{printed}"
        );
    }

    #[test]
    fn the_server_of_an_account_is_its_outbound_proxy_or_else_its_domain_and_port() {
        let with = |proxy: Option<&str>| Account {
            user: "1001".into(),
            password: "pw".into(),
            domain: "pbx.example".into(),
            port: 5061,
            transport: Transport::Udp,
            outbound_proxy: proxy.map(Into::into),
        };
        assert_eq!(with(Some("10.0.0.1")).server(), ("10.0.0.1".into(), 5060));
        assert_eq!(
            with(Some("10.0.0.1:5080")).server(),
            ("10.0.0.1".into(), 5080)
        );
        assert_eq!(with(None).server(), ("pbx.example".into(), 5061));
        // An IPv6 address has colons of its own: bare it is all host, with a port it is bracketed.
        assert_eq!(with(Some("::1")).server(), ("::1".into(), 5060));
        assert_eq!(
            with(Some("2001:db8::7")).server(),
            ("2001:db8::7".into(), 5060)
        );
        assert_eq!(with(Some("[::1]")).server(), ("::1".into(), 5060));
        assert_eq!(with(Some("[::1]:5080")).server(), ("::1".into(), 5080));
        assert_eq!(
            with(Some("proxy.example:5080")).server(),
            ("proxy.example".into(), 5080)
        );
        // Anything else comes back whole with port 5060, so that resolving it fails.
        for bad in ["[::1]:x", "[::1]:", "[::1]junk", "[::1", "10.0.0.1:0"] {
            assert_eq!(with(Some(bad)).server(), (bad.into(), 5060), "{bad}");
        }
    }

    const V4: &str = "0.0.0.0:0";

    #[tokio::test]
    async fn localhost_resolves_to_an_ipv4_address_for_an_ipv4_socket() {
        // It uses the lookups of the whole process, which the other tests count.
        let _serial = crate::lookup::hooks::SERIAL.lock().await;
        let got = resolve("localhost", 5070, V4.parse().unwrap())
            .await
            .expect("resolve");
        assert!(got.is_ipv4(), "got {got}");
    }

    #[test]
    fn the_first_address_of_the_socket_family_wins_over_an_earlier_other_family() {
        let found: Vec<SocketAddr> = vec![
            "[::1]:5070".parse().unwrap(),
            "127.0.0.1:5070".parse().unwrap(),
        ];
        let got = pick_family(&found, V4.parse().unwrap(), "h").unwrap();
        assert_eq!(got, "127.0.0.1:5070".parse().unwrap());
    }

    #[test]
    fn no_address_of_the_socket_family_is_a_clear_error() {
        let found: Vec<SocketAddr> = vec!["[::1]:5070".parse().unwrap()];
        let err = pick_family(&found, V4.parse().unwrap(), "h").unwrap_err();
        assert_eq!(
            err.to_string(),
            "h has no IPv4 address, but the local socket is IPv4"
        );
    }

    async fn client() -> Client {
        let t = crate::UdpTransport::bind(V4.parse().unwrap())
            .await
            .unwrap();
        Client::new(Driver::start(t))
    }

    fn account(user: &str, domain: &str) -> Account {
        Account {
            outbound_proxy: None,
            user: user.into(),
            password: "pw".into(),
            domain: domain.into(),
            port: 9,
            transport: Transport::Udp,
        }
    }

    /// Only a phone that is registered can wait for the next network with it.
    #[tokio::test]
    async fn without_a_route_a_first_registration_fails_at_once_and_a_later_one_waits() {
        use crate::follow::Wire;
        let registrar = tokio::net::UdpSocket::bind(V4).await.unwrap();
        let at = registrar.local_addr().unwrap();
        let account = || Account {
            port: at.port(),
            ..account("1001", "127.0.0.1")
        };
        let client = client().await.with_network_changes(None);
        client.driver.replace(Wire::NoRoute, at).await;
        let soon = Duration::from_millis(500);
        let first = tokio::time::timeout(soon, client.register(account())).await;
        assert!(
            matches!(&first, Ok(Err(RegisterError::Transport(e))) if e.kind() == io::ErrorKind::NetworkUnreachable),
            "{first:?}"
        );

        let wire = crate::UdpTransport::bind(V4.parse().unwrap()).await;
        client.driver.replace(Wire::Udp(wire.unwrap()), at).await;
        let answering = async {
            let mut buf = [0u8; 4096];
            let (n, from) = registrar.recv_from(&mut buf).await.unwrap();
            let Ok(wisesip_sip::SipMessage::Request(register)) = wisesip_sip::parse(&buf[..n])
            else {
                panic!("not a request");
            };
            let mut ok = Response::for_request(&register, 200, "OK");
            ok.headers.push("Expires", "300");
            let ok = wisesip_sip::SipMessage::Response(ok).to_bytes();
            registrar.send_to(&ok, from).await.unwrap();
        };
        let (granted, ()) = tokio::join!(client.register(account()), answering);
        granted.unwrap();
        client.driver.replace(Wire::NoRoute, at).await;
        let later = tokio::time::timeout(soon, client.register(account())).await;
        assert!(later.is_err(), "{later:?}");
    }

    #[tokio::test]
    async fn an_account_user_with_a_line_break_is_refused_before_anything_is_sent() {
        let err = client()
            .await
            .register(account("a\r\nX: 1", "localhost"))
            .await;
        assert!(
            matches!(&err, Err(RegisterError::InvalidAccount(m)) if m == "user contains a control character"),
            "{err:?}"
        );
    }

    #[tokio::test]
    async fn an_account_domain_with_a_line_break_is_refused_before_anything_is_sent() {
        let err = client()
            .await
            .register(account("1001", "localhost\r\nX: 1"))
            .await;
        assert!(
            matches!(&err, Err(RegisterError::InvalidAccount(m)) if m.starts_with("domain")),
            "{err:?}"
        );
    }
}
