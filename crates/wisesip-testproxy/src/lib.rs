//! A registrar and proxy over UDP, on a thread of its own.

use std::{
    collections::HashMap,
    net::{SocketAddr, UdpSocket},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::JoinHandle,
    time::Duration,
};
use wisesip_sip::{Method, Response, SipMessage, Via, parse};

/// A MESSAGE the proxy passed on to a registered user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelayedMessage {
    /// The user its Request-URI names, the one it was passed to.
    pub to: String,
    /// Its `Content-Type` header as sent, empty when there is none.
    pub content_type: String,
    pub body: Vec<u8>,
}

pub struct TestProxy {
    addr: SocketAddr,
    received: Arc<Mutex<Vec<String>>>,
    relayed: Arc<Mutex<Vec<RelayedMessage>>>,
    deaf: Arc<AtomicBool>,
    users: Arc<Mutex<HashMap<String, SocketAddr>>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

/// The user part of a `sip:user@host` URI.
fn user_of(uri: &str) -> &str {
    let rest = uri.split_once(':').map_or(uri, |(_, rest)| rest);
    rest.split('@').next().unwrap_or(rest)
}

fn branch_of(via: &Via) -> Option<String> {
    let (_, branch) = via.params.iter().find(|(name, _)| name == "branch")?;
    branch.clone()
}

impl TestProxy {
    pub fn start(port: u16) -> std::io::Result<TestProxy> {
        let socket = UdpSocket::bind(("0.0.0.0", port))?;
        socket.set_read_timeout(Some(Duration::from_millis(50)))?;
        let addr = SocketAddr::from(([127, 0, 0, 1], socket.local_addr()?.port()));
        let received: Arc<Mutex<Vec<String>>> = Arc::default();
        let stop = Arc::new(AtomicBool::new(false));
        let deaf = Arc::new(AtomicBool::new(false));
        let users: Arc<Mutex<HashMap<String, SocketAddr>>> = Arc::default();
        let relayed: Arc<Mutex<Vec<RelayedMessage>>> = Arc::default();
        let (log, halt, is_deaf, routes, copies) = (
            received.clone(),
            stop.clone(),
            deaf.clone(),
            users.clone(),
            relayed.clone(),
        );
        let thread = std::thread::spawn(move || {
            let mut buf = vec![0u8; 65535];
            // Where the requests with `rport` came from, by the branch of their Via (RFC 3581).
            let mut sources: HashMap<String, SocketAddr> = HashMap::new();
            while !halt.load(Ordering::SeqCst) {
                let Ok((n, from)) = socket.recv_from(&mut buf) else {
                    continue;
                };
                if is_deaf.load(Ordering::SeqCst) {
                    continue;
                }
                let Ok(message) = parse(&buf[..n]) else {
                    continue;
                };
                match message {
                    SipMessage::Request(req) => {
                        let via = req.headers.via().unwrap_or_default();
                        if let Some(via) = via.first()
                            && via.params.iter().any(|(name, _)| name == "rport")
                            && let Some(branch) = branch_of(via)
                        {
                            sources.insert(branch, from);
                        }
                        log.lock()
                            .unwrap()
                            .push(String::from_utf8_lossy(&buf[..n]).into_owned());
                        if req.method == Method::Register {
                            let Ok(to) = req.headers.to() else {
                                continue;
                            };
                            let user = user_of(to.uri.as_str()).to_string();
                            let answer = if user.starts_with('9') {
                                Response::for_request(&req, 403, "Forbidden")
                            } else {
                                let asked = req
                                    .headers
                                    .get("Expires")
                                    .and_then(|v| v.trim().parse::<u32>().ok())
                                    .unwrap_or(300)
                                    .min(300);
                                if asked == 0 {
                                    routes.lock().unwrap().remove(&user);
                                } else {
                                    routes.lock().unwrap().insert(user, from);
                                }
                                let mut ok = Response::for_request(&req, 200, "OK");
                                ok.headers.push("Expires", asked.to_string());
                                ok
                            };
                            let _ = socket.send_to(&SipMessage::Response(answer).to_bytes(), from);
                        } else if let Some(to) = routes
                            .lock()
                            .unwrap()
                            .get(user_of(req.uri.as_str()))
                            .copied()
                        {
                            if req.method == Method::Message {
                                copies.lock().unwrap().push(RelayedMessage {
                                    to: user_of(req.uri.as_str()).to_string(),
                                    content_type: req
                                        .headers
                                        .get("Content-Type")
                                        .unwrap_or_default()
                                        .to_string(),
                                    body: req.body.to_vec(),
                                });
                            }
                            let _ = socket.send_to(&buf[..n], to);
                        } else if req.method != Method::Ack {
                            let no = Response::for_request(&req, 404, "Not Found");
                            let _ = socket.send_to(&SipMessage::Response(no).to_bytes(), from);
                        }
                    }
                    SipMessage::Response(response) => {
                        let Some(via) = response
                            .headers
                            .via()
                            .ok()
                            .and_then(|v| v.into_iter().next())
                        else {
                            continue;
                        };
                        let source = branch_of(&via).and_then(|b| sources.get(&b));
                        if let Some(source) = source {
                            let _ = socket.send_to(&buf[..n], source);
                        } else if let Ok(to) = format!("{}:{}", via.host, via.port.unwrap_or(5060))
                            .parse::<SocketAddr>()
                        {
                            let _ = socket.send_to(&buf[..n], to);
                        }
                    }
                }
            }
        });
        Ok(TestProxy {
            addr,
            received,
            relayed,
            deaf,
            users,
            stop,
            thread: Some(thread),
        })
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// Route requests for `user` to `addr`, as a REGISTER from there would.
    pub fn add_route(&self, user: &str, addr: SocketAddr) {
        self.users.lock().unwrap().insert(user.to_string(), addr);
    }

    pub fn set_deaf(&self, deaf: bool) {
        self.deaf.store(deaf, Ordering::SeqCst);
    }

    pub fn received(&self) -> Vec<String> {
        self.received.lock().unwrap().clone()
    }

    /// The MESSAGEs passed on to a registered user so far, in the order they came.
    pub fn relayed_messages(&self) -> Vec<RelayedMessage> {
        self.relayed.lock().unwrap().clone()
    }
}

impl Drop for TestProxy {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
