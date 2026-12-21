//! The gateway's registrations at the PBX: one per enrolled user, kept for as long as the
//! device is enrolled, answered from HA1 (the password is not kept).

use std::{
    collections::HashMap,
    io,
    net::SocketAddr,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use tokio::{
    net::UdpSocket,
    sync::{mpsc, oneshot},
    task::JoinHandle,
};
use wisesip_core::{
    Account, RegisterError, RegistrationHandle, Transport, TxError,
    client::{RegisterWire, keep_registered_on},
};
use wisesip_sip::{Headers, Request, Response, SipMessage, parse};

use crate::digest;

/// How long an enrolment waits for the PBX, in all.
pub const ENROL_TIMEOUT: Duration = Duration::from_secs(10);
/// How long a lost registration waits before it is tried again.
const RETRY: Duration = Duration::from_secs(2);

/// What every branch of the gateway's own requests at the PBX starts with, so that the proxy
/// can tell their responses from those of the requests it passes.
pub const WIRE_BRANCH: &str = "z9hG4bKgwu";
/// The first resend of a request, and the longest wait between resends (RFC 3261 T1 and T2).
const T1: Duration = Duration::from_millis(500);
const T2: Duration = Duration::from_secs(4);
/// How long a request is sent again before it counts as lost (64 * T1).
const GIVE_UP: Duration = Duration::from_secs(32);

/// The gateway's registrations at the PBX leave from its SIP socket, so the PBX stores that
/// socket as the user's contact and its calls for the user arrive where the proxy listens. The
/// proxy hands each response that carries a [`WIRE_BRANCH`] to [`deliver`](Self::deliver).
#[derive(Clone)]
pub struct UpstreamWire {
    socket: Arc<UdpSocket>,
    /// `host:port` of the SIP socket as the PBX reaches it: the sent-by of the Via.
    sent_by: String,
    waiting: Arc<Mutex<HashMap<String, oneshot::Sender<Response>>>>,
}

impl UpstreamWire {
    pub fn new(socket: Arc<UdpSocket>, sent_by: String) -> UpstreamWire {
        UpstreamWire {
            socket,
            sent_by,
            waiting: Arc::default(),
        }
    }

    /// A response to one of our requests. Provisional responses change nothing.
    pub fn deliver(&self, response: Response) {
        if response.status < 200 {
            return;
        }
        let branch = response
            .headers
            .via()
            .ok()
            .and_then(|v| v.first().and_then(|v| v.branch().map(str::to_string)));
        if let Some(branch) = branch
            && let Some(waiter) = self.waiting.lock().unwrap().remove(&branch)
        {
            let _ = waiter.send(response);
        }
    }
}

/// Takes the request off the table of those that wait, however the wait ends.
struct Waiter {
    waiting: Arc<Mutex<HashMap<String, oneshot::Sender<Response>>>>,
    branch: String,
}

impl Drop for Waiter {
    fn drop(&mut self) {
        self.waiting.lock().unwrap().remove(&self.branch);
    }
}

impl RegisterWire for UpstreamWire {
    async fn exchange(&self, mut request: Request, to: SocketAddr) -> Result<Response, TxError> {
        let io = |e: io::Error| TxError::Transport(e);
        let branch = format!("{WIRE_BRANCH}{}", &digest::fresh_nonce().map_err(io)?[..20]);
        let mut headers = Headers::new();
        headers.push(
            "Via",
            format!("SIP/2.0/UDP {};branch={branch}", self.sent_by),
        );
        for (name, value) in request.headers.iter() {
            if !name.eq_ignore_ascii_case("Via") && !name.eq_ignore_ascii_case("v") {
                headers.push(name, value);
            }
        }
        request.headers = headers;
        let bytes = SipMessage::Request(request).to_bytes();
        let (answer, mut answered) = oneshot::channel();
        self.waiting.lock().unwrap().insert(branch.clone(), answer);
        let _waiter = Waiter {
            waiting: self.waiting.clone(),
            branch,
        };
        let (started, mut wait) = (Instant::now(), T1);
        loop {
            self.socket.send_to(&bytes, to).await.map_err(io)?;
            match tokio::time::timeout(wait, &mut answered).await {
                Ok(Ok(response)) => return Ok(response),
                Ok(Err(_)) => return Err(TxError::Timeout),
                Err(_) if started.elapsed() >= GIVE_UP => return Err(TxError::Timeout),
                Err(_) => wait = (wait * 2).min(T2),
            }
        }
    }

    fn keepalive(&self, to: SocketAddr) {
        let _ = self.socket.try_send_to(b"\r\n\r\n", to);
    }
}

#[derive(Debug)]
pub enum UpstreamError {
    /// The PBX refused the credentials.
    Refused,
    /// The PBX answered something else than a challenge or a grant.
    Odd(String),
    /// The PBX did not answer in time.
    Silent,
    Local(String),
}

/// Where the PBX is, and what the gateway registers as.
#[derive(Clone)]
pub struct Upstream {
    pub pbx: SocketAddr,
    /// The host of the PBX, which is also the registration's domain.
    pub domain: String,
    /// `host:port` the PBX should send calls to: the gateway's own SIP address.
    pub contact_host: String,
    /// The gateway's SIP socket, which the registrations leave from.
    pub wire: UpstreamWire,
}

fn local_wildcard(pbx: SocketAddr) -> SocketAddr {
    if pbx.is_ipv6() {
        "[::]:0".parse().unwrap()
    } else {
        "0.0.0.0:0".parse().unwrap()
    }
}

impl Upstream {
    /// The realm the PBX challenges `user` with, learned from an unauthenticated REGISTER (so
    /// that HA1 can be made from the password, once).
    pub async fn realm(&self, user: &str) -> Result<String, UpstreamError> {
        let local = |e: std::io::Error| UpstreamError::Local(e.to_string());
        let socket = UdpSocket::bind(local_wildcard(self.pbx))
            .await
            .map_err(local)?;
        socket.connect(self.pbx).await.map_err(local)?;
        let me = socket.local_addr().map_err(local)?;
        let id = digest::fresh_nonce().map_err(local)?;
        let request = format!(
            "REGISTER sip:{domain} SIP/2.0\r\nVia: SIP/2.0/UDP {me};branch=z9hG4bK{id}\r\nMax-Forwards: 70\r\n\
             From: <sip:{user}@{domain}>;tag={tag}\r\nTo: <sip:{user}@{domain}>\r\nCall-ID: {id}@{ip}\r\n\
             CSeq: 1 REGISTER\r\nContact: <sip:{user}@{me}>\r\nExpires: 0\r\nContent-Length: 0\r\n\r\n",
            domain = self.domain,
            tag = &id[..8],
            ip = me.ip(),
        );
        let mut buf = vec![0u8; 65535];
        // UDP: ask again every 500 ms until the caller's overall timeout cuts this short.
        loop {
            socket.send(request.as_bytes()).await.map_err(local)?;
            let Ok(got) =
                tokio::time::timeout(Duration::from_millis(500), socket.recv(&mut buf)).await
            else {
                continue;
            };
            let n = got.map_err(local)?;
            let Ok(SipMessage::Response(response)) = parse(&buf[..n]) else {
                continue;
            };
            return match response.status {
                401 | 407 => {
                    let header = response
                        .headers
                        .get("WWW-Authenticate")
                        .or_else(|| response.headers.get("Proxy-Authenticate"))
                        .ok_or_else(|| UpstreamError::Odd("a challenge without a header".into()))?;
                    wisesip_sip::digest::parse_challenge(header)
                        .map(|c| c.realm)
                        .map_err(|e| UpstreamError::Odd(e.to_string()))
                }
                // No authentication asked: any realm will do, HA1 is never used.
                200..=299 => Ok(self.domain.clone()),
                403 => Err(UpstreamError::Refused),
                other => Err(UpstreamError::Odd(format!("the PBX answered {other}"))),
            };
        }
    }

    /// Register `user` once, from `ha1`, with the gateway's address as Contact.
    pub async fn register(
        &self,
        user: &str,
        ha1: &str,
    ) -> Result<RegistrationHandle, RegisterError> {
        let account = Account {
            user: user.to_string(),
            password: String::new(),
            domain: self.domain.clone(),
            port: self.pbx.port(),
            transport: Transport::Udp,
            outbound_proxy: Some(self.pbx.to_string()),
        };
        keep_registered_on(
            self.wire.clone(),
            account,
            ha1.to_string(),
            self.contact_host.clone(),
            self.pbx,
        )
        .await
    }
}

enum Command {
    /// Remove the registration at the PBX and end.
    Unregister(oneshot::Sender<()>),
}

/// The task that keeps one user registered, trying again when the registration is lost.
pub struct Supervisor {
    commands: mpsc::Sender<Command>,
    task: JoinHandle<()>,
    /// False while the PBX cannot be reached.
    pub reachable: Arc<AtomicBool>,
}

impl Supervisor {
    /// Keep `user` registered. `first` is the registration already made, if any. `rejected` runs
    /// once if the PBX refuses the credentials: the password was changed there.
    pub fn spawn(
        upstream: Upstream,
        user: String,
        ha1: String,
        first: Option<RegistrationHandle>,
        rejected: impl FnOnce() + Send + 'static,
    ) -> Supervisor {
        let (commands, mut inbox) = mpsc::channel(4);
        let reachable = Arc::new(AtomicBool::new(first.is_some()));
        let flag = reachable.clone();
        let task = tokio::spawn(async move {
            let mut current = first;
            loop {
                let Some(mut handle) = current.take() else {
                    flag.store(false, Ordering::SeqCst);
                    let attempt = upstream.register(&user, &ha1);
                    tokio::select! {
                        result = attempt => match result {
                            Ok(handle) => {
                                flag.store(true, Ordering::SeqCst);
                                current = Some(handle);
                            }
                            Err(RegisterError::AuthFailed { .. }) => {
                                rejected();
                                return;
                            }
                            Err(error) => {
                                tracing::warn!(%error, "the PBX did not take the registration; trying again");
                                tokio::select! {
                                    () = tokio::time::sleep(RETRY) => {}
                                    Some(Command::Unregister(done)) = inbox.recv() => { let _ = done.send(()); return; }
                                    else => return,
                                }
                            }
                        },
                        command = inbox.recv() => {
                            if let Some(Command::Unregister(done)) = command {
                                let _ = done.send(());
                            }
                            return;
                        }
                    }
                    continue;
                };
                tokio::select! {
                    error = handle.lost() => {
                        if matches!(error, RegisterError::AuthFailed { .. }) {
                            rejected();
                            return;
                        }
                        tracing::warn!(%error, "the registration at the PBX was lost; registering again");
                    }
                    command = inbox.recv() => {
                        if let Some(Command::Unregister(done)) = command {
                            if let Err(error) = handle.unregister().await {
                                tracing::warn!(%error, "the PBX did not confirm the unregistration");
                            }
                            let _ = done.send(());
                        }
                        return;
                    }
                }
            }
        });
        Supervisor {
            commands,
            task,
            reachable,
        }
    }

    /// Remove the registration at the PBX, and wait until that is done.
    pub async fn unregister(self) {
        let (done, wait) = oneshot::channel();
        if self.commands.send(Command::Unregister(done)).await.is_ok() {
            let _ = tokio::time::timeout(ENROL_TIMEOUT, wait).await;
        }
        self.task.abort();
    }

    pub fn is_reachable(&self) -> bool {
        self.reachable.load(Ordering::SeqCst)
    }
}

/// Dropping a supervisor ends it without unregistering: the registration lapses, or is taken
/// over by a newer one.
impl Drop for Supervisor {
    fn drop(&mut self) {
        self.task.abort();
    }
}
