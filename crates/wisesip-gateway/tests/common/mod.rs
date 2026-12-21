//! The phones and the gateway of the tests.

#![allow(dead_code)]

use std::{
    net::SocketAddr,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{sync::mpsc, task::JoinHandle};
use wisesip_core::{
    Account, AudioFeed, AudioTap, CallId, Client, Driver, Phone, PhoneConfig, PhoneEvent,
    PhoneHandle, PhoneMedia, Transport, UdpTransport, VideoFeed, VideoTap,
};
use wisesip_gateway::{Gateway, GatewayConfig, digest::ha1};
use wisesip_sip::timers::Timers;
use wisesip_testproxy::TestProxy;
use wisesip_video::{Camera, Frame, read_counter};

pub const WAIT: Duration = Duration::from_secs(10);
pub const REALM: &str = "wisesip.test";

/// A gateway in front of a `TestProxy` that routes users `a` and `b` to it.
pub struct Rig {
    pub pbx: TestProxy,
    pub gateway: Gateway,
}

pub async fn rig() -> Rig {
    let pbx = TestProxy::start(0).unwrap();
    let gateway = Gateway::start(GatewayConfig {
        listen: "127.0.0.1:0".parse().unwrap(),
        public_host: "127.0.0.1".into(),
        pbx: pbx.addr().to_string(),
        state_dir: std::env::temp_dir(),
        http_listen: "127.0.0.1:0".parse().unwrap(),
        push_url: None,
        wake_timeout: 25,
        trusted_proxies: None,
    })
    .await
    .unwrap();
    for user in ["a", "b"] {
        gateway.add_user(user, REALM, &ha1(user, REALM, "secret"));
        pbx.add_route(user, gateway.sip_addr());
    }
    Rig { pbx, gateway }
}

pub fn fast_timers() -> Timers {
    Timers {
        t1: Duration::from_millis(20),
        t2: Duration::from_millis(80),
        t4: Duration::from_millis(40),
    }
}

pub struct Side {
    pub phone: PhoneHandle,
    pub events: mpsc::UnboundedReceiver<PhoneEvent>,
    pub log: Vec<PhoneEvent>,
    pub audio: AudioFeed,
    pub video: VideoFeed,
    pub heard: Arc<Mutex<Vec<i16>>>,
    pub seen: Arc<Mutex<Vec<Option<u32>>>>,
    /// The address of the phone's signalling socket.
    pub addr: SocketAddr,
}

/// A phone whose outbound proxy is the gateway and whose domain is the PBX's.
pub async fn unregistered(user: &str, password: &str, rig: &Rig) -> Side {
    unregistered_at(
        user,
        password,
        rig.gateway.sip_addr(),
        rig.pbx.addr().port(),
    )
    .await
}

/// A phone whose outbound proxy is the gateway at `gateway` and whose domain is the PBX's at
/// 127.0.0.1:`pbx_port`.
pub async fn unregistered_at(
    user: &str,
    password: &str,
    gateway: SocketAddr,
    pbx_port: u16,
) -> Side {
    phone_at(user, password, Some(gateway), pbx_port).await
}

/// A phone of the PBX at 127.0.0.1:`pbx_port`, behind the proxy `outbound` when there is one.
pub async fn phone_at(
    user: &str,
    password: &str,
    outbound: Option<SocketAddr>,
    pbx_port: u16,
) -> Side {
    let t = UdpTransport::bind("127.0.0.1:0".parse().unwrap())
        .await
        .unwrap();
    let addr = t.local_addr().unwrap();
    let client = Client::new(Driver::start_with_timers(t, fast_timers()));
    let heard: Arc<Mutex<Vec<i16>>> = Arc::default();
    let seen: Arc<Mutex<Vec<Option<u32>>>> = Arc::default();
    let (store, counters) = (heard.clone(), seen.clone());
    let audio_tap: AudioTap = Arc::new(move |frame| store.lock().unwrap().extend_from_slice(frame));
    let video_tap: VideoTap = Arc::new(move |frame: &Frame| {
        counters.lock().unwrap().push(read_counter(frame));
    });
    let media = PhoneMedia {
        audio_feed: AudioFeed::new(),
        audio_tap: Some(audio_tap),
        video_feed: VideoFeed::new(),
        video_tap: Some(video_tap),
    };
    let (audio, video) = (media.audio_feed.clone(), media.video_feed.clone());
    let (phone, events) = Phone::start(
        client,
        PhoneConfig {
            account: Account {
                outbound_proxy: outbound.map(|a| a.to_string()),
                user: user.into(),
                password: password.into(),
                domain: "127.0.0.1".into(),
                port: pbx_port,
                transport: Transport::Udp,
            },
            media_timeout: wisesip_core::DEFAULT_MEDIA_TIMEOUT,
            answer_timeout: wisesip_core::DEFAULT_ANSWER_TIMEOUT,
            session_expires: None,
            message_types: wisesip_core::default_message_types(),
        },
        media,
    );
    Side {
        phone,
        events,
        log: Vec::new(),
        audio,
        video,
        heard,
        seen,
        addr,
    }
}

pub async fn side(user: &str, rig: &Rig) -> Side {
    let mut side = unregistered(user, "secret", rig).await;
    side.until(|e| matches!(e, PhoneEvent::Registered { .. }))
        .await;
    side
}

impl Side {
    pub async fn until(&mut self, done: impl Fn(&PhoneEvent) -> bool) -> PhoneEvent {
        loop {
            let event = tokio::time::timeout(WAIT, self.events.recv())
                .await
                .unwrap_or_else(|_| panic!("timed out; saw {:?}", self.log))
                .unwrap_or_else(|| panic!("closed; saw {:?}", self.log));
            self.log.push(event.clone());
            if done(&event) {
                return event;
            }
        }
    }

    pub fn heard_near(&self, level: i16) -> usize {
        let heard = self.heard.lock().unwrap();
        heard
            .iter()
            .filter(|s| (i32::from(**s) - i32::from(level)).abs() < 150)
            .count()
    }

    pub fn pictures(&self) -> usize {
        self.seen.lock().unwrap().len()
    }

    pub fn newest_counter(&self) -> Option<u32> {
        self.seen.lock().unwrap().iter().flatten().max().copied()
    }
}

pub async fn wait_for(what: &str, condition: impl Fn() -> bool) {
    let deadline = tokio::time::Instant::now() + WAIT;
    while !condition() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for {what}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// A microphone and a camera for a phone; stops when dropped.
pub struct Pump(Vec<JoinHandle<()>>);

impl Drop for Pump {
    fn drop(&mut self) {
        self.0.iter().for_each(JoinHandle::abort);
    }
}

pub fn pump(side: &Side, level: i16, first: u32) -> Pump {
    let audio = side.audio.clone();
    let video = side.video.clone();
    Pump(vec![
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_millis(20));
            loop {
                tick.tick().await;
                audio.push(&[level; 160]);
            }
        }),
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_micros(66_667));
            for counter in first..=u32::MAX {
                tick.tick().await;
                video.push(Camera::frame(counter));
            }
        }),
    ])
}

pub fn incoming_id(event: PhoneEvent) -> CallId {
    let PhoneEvent::Incoming { call, .. } = event else {
        panic!("not an Incoming: {event:?}");
    };
    call
}

// ---- The PBX of the enrolment tests -------------------------------------------------------

pub const PBX_REALM: &str = "pbx.test";

struct PbxState {
    /// user -> HA1
    users: std::collections::HashMap<String, String>,
    nonces: std::collections::HashSet<String>,
    /// user -> (Contact URI, when it lapses)
    contacts: std::collections::HashMap<String, (String, std::time::Instant)>,
    grant: Option<u32>,
    /// user -> REGISTERs that carried the right digest
    registers: std::collections::HashMap<String, u32>,
}

/// A small registrar that challenges with digest, keeps a contact table and can grant a short
/// lifetime (the `TestProxy` has no digest check, no contact table and caps expiry at 300).
pub struct StandIn {
    pub addr: SocketAddr,
    state: Arc<Mutex<PbxState>>,
    task: JoinHandle<()>,
}

impl StandIn {
    pub async fn start(users: &[(&str, &str)]) -> StandIn {
        let sock = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let addr = sock.local_addr().unwrap();
        let state = Arc::new(Mutex::new(PbxState {
            users: users
                .iter()
                .map(|(u, p)| ((*u).to_string(), ha1(u, PBX_REALM, p)))
                .collect(),
            nonces: Default::default(),
            contacts: Default::default(),
            grant: None,
            registers: Default::default(),
        }));
        let shared = state.clone();
        let task = tokio::spawn(async move {
            let mut buf = vec![0u8; 65535];
            loop {
                let Ok((n, from)) = sock.recv_from(&mut buf).await else {
                    continue;
                };
                let Ok(wisesip_sip::SipMessage::Request(req)) = wisesip_sip::parse(&buf[..n])
                else {
                    continue;
                };
                if req.method != wisesip_sip::Method::Register {
                    continue;
                }
                let reply = Self::answer(&shared, &req);
                let _ = sock.send_to(&reply, from).await;
            }
        });
        StandIn { addr, state, task }
    }

    fn answer(state: &Mutex<PbxState>, req: &wisesip_sip::Request) -> Vec<u8> {
        use wisesip_gateway::digest::{challenge, fresh_nonce, parse_authorization, verify};
        let mut state = state.lock().unwrap();
        let user = req
            .headers
            .get("From")
            .and_then(|f| f.split("sip:").nth(1))
            .and_then(|f| f.split(['@', '>', ';']).next())
            .unwrap_or("")
            .to_string();
        let ha1 = state.users.get(&user).cloned();
        let auth = req
            .headers
            .get("Authorization")
            .and_then(parse_authorization);
        let right = match (&ha1, &auth) {
            (Some(ha1), Some(auth)) => {
                auth.username == user
                    && state.nonces.contains(&auth.nonce)
                    && verify(auth, "REGISTER", ha1)
            }
            _ => false,
        };
        let mut h = wisesip_sip::Headers::new();
        for via in req.headers.get_all("Via") {
            h.push("Via", via);
        }
        for name in ["From", "Call-ID", "CSeq"] {
            h.push(name, req.headers.get(name).unwrap_or(""));
        }
        h.push(
            "To",
            format!("{};tag=pbx", req.headers.get("To").unwrap_or("")),
        );
        h.push("Content-Length", "0");
        let (status, reason) = if right {
            let asked: u32 = req
                .headers
                .get("Expires")
                .and_then(|e| e.trim().parse().ok())
                .unwrap_or(3600);
            let contact = req
                .headers
                .get("Contact")
                .unwrap_or("")
                .trim_start_matches('<')
                .split('>')
                .next()
                .unwrap_or("")
                .to_string();
            let granted = if asked == 0 {
                0
            } else {
                state.grant.unwrap_or(asked)
            };
            if granted == 0 {
                state.contacts.remove(&user);
            } else {
                let lapses = std::time::Instant::now() + Duration::from_secs(u64::from(granted));
                state.contacts.insert(user.clone(), (contact, lapses));
                *state.registers.entry(user).or_default() += 1;
            }
            h.push("Expires", granted.to_string());
            (200, "OK")
        } else {
            let nonce = fresh_nonce().unwrap();
            state.nonces.insert(nonce.clone());
            h.push("WWW-Authenticate", challenge(PBX_REALM, &nonce));
            (401, "Unauthorized")
        };
        wisesip_sip::SipMessage::Response(wisesip_sip::Response {
            status,
            reason: reason.into(),
            headers: h,
            body: bytes::Bytes::new(),
        })
        .to_bytes()
        .to_vec()
    }

    /// Grant this many seconds to every registration from now on.
    pub fn set_grant(&self, seconds: u32) {
        self.state.lock().unwrap().grant = Some(seconds);
    }

    /// The user changes the password at the PBX.
    pub fn change_password(&self, user: &str, password: &str) {
        self.state
            .lock()
            .unwrap()
            .users
            .insert(user.into(), ha1(user, PBX_REALM, password));
    }

    pub fn registers(&self, user: &str) -> u32 {
        self.state
            .lock()
            .unwrap()
            .registers
            .get(user)
            .copied()
            .unwrap_or(0)
    }
}

impl Drop for StandIn {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// The PBX a test runs against: the Docker Asterisk when `WISESIP_TEST_SERVER_KIND=pbx`, else
/// a `StandIn` that knows the account.
pub enum Kind {
    Stand(StandIn),
    Real(SocketAddr),
}

/// The tests of one process share the real PBX's account: they run one at a time there, and
/// the contacts they leave are cleared when each ends.
static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

pub struct Pbx {
    kind: Kind,
    _serial: Option<tokio::sync::MutexGuard<'static, ()>>,
}

impl Drop for Pbx {
    fn drop(&mut self) {
        if self.is_real() {
            self.clear_contacts();
        }
    }
}

pub const ASTERISK: &str = "wisesip-asterisk";

/// The account the enrolment tests use: from `WISESIP_TEST_USERS` (`1071:test1071,...`) in PBX
/// mode, else 1071 with its usual password.
pub fn account() -> (String, String) {
    std::env::var("WISESIP_TEST_USERS")
        .ok()
        .and_then(|list| {
            list.split(',')
                .find_map(|p| p.split_once(':').filter(|(u, _)| *u == "1071"))
                .map(|(u, p)| (u.to_string(), p.to_string()))
        })
        .unwrap_or(("1071".into(), "test1071".into()))
}

pub async fn pbx() -> Pbx {
    if std::env::var("WISESIP_TEST_SERVER_KIND").as_deref() == Ok("pbx") {
        let server = std::env::var("WISESIP_TEST_SERVER").expect("WISESIP_TEST_SERVER");
        let addr = tokio::net::lookup_host(&server)
            .await
            .unwrap()
            .next()
            .unwrap();
        let pbx = Pbx {
            kind: Kind::Real(addr),
            _serial: Some(SERIAL.lock().await),
        };
        pbx.clear_contacts();
        pbx
    } else {
        let (user, password) = account();
        let stand = StandIn::start(&[(&user, &password)]).await;
        Pbx {
            kind: Kind::Stand(stand),
            _serial: None,
        }
    }
}

impl Pbx {
    pub fn addr(&self) -> SocketAddr {
        match &self.kind {
            Kind::Stand(s) => s.addr,
            Kind::Real(a) => *a,
        }
    }

    pub fn is_real(&self) -> bool {
        matches!(self.kind, Kind::Real(_))
    }

    /// The stand-in, when the test runs on one.
    pub fn stand(&self) -> Option<&StandIn> {
        match &self.kind {
            Kind::Stand(s) => Some(s),
            Kind::Real(_) => None,
        }
    }

    /// The contact the PBX holds for `user` (its URI), if any.
    pub fn contact(&self, user: &str) -> Option<String> {
        match &self.kind {
            Kind::Stand(s) => {
                let state = s.state.lock().unwrap();
                state
                    .contacts
                    .get(user)
                    .filter(|(_, lapses)| *lapses > std::time::Instant::now())
                    .map(|(c, _)| c.clone())
            }
            Kind::Real(_) => {
                let out = std::process::Command::new("docker")
                    .args([
                        "exec",
                        ASTERISK,
                        "asterisk",
                        "-rx",
                        "database show registrar/contact",
                    ])
                    .output()
                    .expect("docker exec");
                // The listing of `pjsip show contacts` cuts the URI short, and Asterisk rewrites
                // the host and port of a Contact to the packet's source, keeping what the
                // registrant sent as `x-ast-orig-host`.
                String::from_utf8_lossy(&out.stdout)
                    .lines()
                    .find(|l| l.contains(&format!("\"endpoint\":\"{user}\"")))
                    .map(|l| l.to_string())
            }
        }
    }

    /// Forget every contact (the PBX forgets the gateway's registration), as the stages'
    /// `check_pbx` advises for stale ones.
    pub fn clear_contacts(&self) {
        match &self.kind {
            Kind::Stand(s) => s.state.lock().unwrap().contacts.clear(),
            Kind::Real(_) => {
                let _ = std::process::Command::new("docker")
                    .args([
                        "exec",
                        ASTERISK,
                        "asterisk",
                        "-rx",
                        "database deltree registrar/contact",
                    ])
                    .output();
            }
        }
    }
}

/// A directory for `state_dir`, removed when dropped.
pub struct TempDir(pub std::path::PathBuf);

impl TempDir {
    pub fn new() -> TempDir {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        static COUNT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let count = COUNT.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        TempDir(
            std::env::temp_dir().join(format!("wisesip-gw-{}-{nanos}-{count}", std::process::id())),
        )
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub async fn gateway_for(pbx: &Pbx, state_dir: &TempDir) -> Gateway {
    Gateway::start(GatewayConfig {
        listen: "127.0.0.1:0".parse().unwrap(),
        public_host: "127.0.0.1".into(),
        pbx: pbx.addr().to_string(),
        state_dir: state_dir.0.clone(),
        http_listen: "127.0.0.1:0".parse().unwrap(),
        push_url: None,
        wake_timeout: 25,
        trusted_proxies: None,
    })
    .await
    .unwrap()
}

/// One HTTP/1.1 request; the status and the body of the answer.
pub async fn http(
    addr: SocketAddr,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: &str,
) -> (u16, String) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
    let mut request = format!(
        "{method} {path} HTTP/1.1\r\nHost: gateway\r\nConnection: close\r\nContent-Length: {}\r\n",
        body.len()
    );
    for (name, value) in headers {
        request.push_str(&format!("{name}: {value}\r\n"));
    }
    request.push_str(&format!("\r\n{body}"));
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut answer = String::new();
    tokio::time::timeout(Duration::from_secs(20), stream.read_to_string(&mut answer))
        .await
        .expect("the gateway answers")
        .unwrap();
    let status = answer
        .split(' ')
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap();
    let body = answer
        .split_once("\r\n\r\n")
        .map(|(_, b)| b.to_string())
        .unwrap_or_default();
    (status, body)
}

// ---- The webhook and the rig of the wake tests ---------------------------------------------

/// A listener that takes the gateway's push POSTs and answers each with the next status of
/// `answers` (200 once they are used up).
pub struct Webhook {
    pub url: String,
    pushes: Arc<Mutex<Vec<serde_json::Value>>>,
    task: JoinHandle<()>,
}

impl Webhook {
    #[allow(clippy::unnecessary_to_owned)] // the task outlives the borrowed slice
    pub async fn start(answers: &[u16]) -> Webhook {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/push", listener.local_addr().unwrap());
        let pushes: Arc<Mutex<Vec<serde_json::Value>>> = Arc::default();
        let (store, mut answers) = (pushes.clone(), answers.to_vec().into_iter());
        let task = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    continue;
                };
                let mut raw = Vec::new();
                let mut chunk = [0u8; 4096];
                let body = loop {
                    let Ok(n) = stream.read(&mut chunk).await else {
                        break None;
                    };
                    if n == 0 {
                        break None;
                    }
                    raw.extend_from_slice(&chunk[..n]);
                    let text = String::from_utf8_lossy(&raw).into_owned();
                    let Some((head, rest)) = text.split_once("\r\n\r\n") else {
                        continue;
                    };
                    let length = head
                        .lines()
                        .find_map(|l| {
                            l.to_ascii_lowercase()
                                .strip_prefix("content-length:")
                                .map(|v| v.trim().parse::<usize>().unwrap_or(0))
                        })
                        .unwrap_or(0);
                    if rest.len() >= length {
                        break Some(rest[..length].to_string());
                    }
                };
                let Some(body) = body else { continue };
                if let Ok(push) = serde_json::from_str(&body) {
                    store.lock().unwrap().push(push);
                }
                let status = answers.next().unwrap_or(200);
                let _ = stream
                    .write_all(
                        format!("HTTP/1.1 {status} Whatever\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                            .as_bytes(),
                    )
                    .await;
            }
        });
        Webhook { url, pushes, task }
    }

    /// Every push received so far.
    pub fn pushes(&self) -> Vec<serde_json::Value> {
        self.pushes.lock().unwrap().clone()
    }

    /// The first push, waited for.
    pub async fn first(&self) -> serde_json::Value {
        wait_for("a push", || !self.pushes().is_empty()).await;
        self.pushes()[0].clone()
    }
}

impl Drop for Webhook {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// User `a` (a phone that registers at the gateway) and user `b`, enrolled over HTTP with no
/// phone running, both behind a `TestProxy` as the PBX.
pub struct WakeRig {
    pub pbx: TestProxy,
    pub gateway: Gateway,
    pub hook: Webhook,
    pub device_id: String,
    pub secret: String,
    _dir: TempDir,
}

pub async fn wake_rig(answers: &[u16], wake_timeout: u64) -> WakeRig {
    let pbx = TestProxy::start(0).unwrap();
    let hook = Webhook::start(answers).await;
    let dir = TempDir::new();
    let gateway = Gateway::start(GatewayConfig {
        listen: "127.0.0.1:0".parse().unwrap(),
        public_host: "127.0.0.1".into(),
        pbx: pbx.addr().to_string(),
        state_dir: dir.0.clone(),
        http_listen: "127.0.0.1:0".parse().unwrap(),
        push_url: Some(hook.url.clone()),
        wake_timeout,
        trusted_proxies: None,
    })
    .await
    .unwrap();
    gateway.add_user("a", REALM, &ha1("a", REALM, "secret"));
    pbx.add_route("a", gateway.sip_addr());
    let (status, body) = http(
        gateway.http_addr(),
        "POST",
        "/v1/devices",
        &[],
        r#"{"user":"b","password":"secret","platform":"webhook","token":"token-b"}"#,
    )
    .await;
    assert_eq!(status, 201, "{body}");
    let made: serde_json::Value = serde_json::from_str(&body).unwrap();
    WakeRig {
        pbx,
        gateway,
        hook,
        device_id: made["device_id"].as_str().unwrap().to_string(),
        secret: made["secret"].as_str().unwrap().to_string(),
        _dir: dir,
    }
}

impl WakeRig {
    /// `a`'s phone, registered at the gateway.
    pub async fn caller(&self) -> Side {
        let mut a = unregistered_at(
            "a",
            "secret",
            self.gateway.sip_addr(),
            self.pbx.addr().port(),
        )
        .await;
        a.until(|e| matches!(e, PhoneEvent::Registered { .. }))
            .await;
        a
    }

    /// `b`'s phone, started now.
    pub async fn wake_b(&self) -> Side {
        unregistered_at(
            "b",
            "secret",
            self.gateway.sip_addr(),
            self.pbx.addr().port(),
        )
        .await
    }

    pub async fn healthz(&self) -> serde_json::Value {
        let (status, body) = http(self.gateway.http_addr(), "GET", "/status", &[], "").await;
        assert_eq!(status, 200, "{body}");
        serde_json::from_str(&body).unwrap()
    }
}
