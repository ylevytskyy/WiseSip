//! A phone driven through the exported C functions only: start it on an address, keep a copy of
//! every event its callback was given, wait for what the test needs.

#![allow(dead_code)]

pub mod registrar;

use std::{
    ffi::{CStr, CString, c_char, c_void},
    ptr,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicI32, AtomicPtr, AtomicU64, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
use wisesip::types::*;
use wisesip::*;

pub const WAIT: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, PartialEq)]
pub struct Reg {
    pub state: i32,
    pub sip_status: i32,
    pub expires_s: u32,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Call {
    pub direction: i32,
    pub id: u64,
    pub state: i32,
    pub video: i32,
    pub held: i32,
    pub remote_held: i32,
    pub answered: i32,
    pub end: i32,
    pub sip_status: i32,
    pub remote: String,
    pub reason: String,
    pub report: String,
    pub sip_call_id: String,
}

/// One event as the callback saw it, copied.
#[derive(Debug, Clone, PartialEq)]
pub struct Logged {
    pub struct_size: u32,
    pub kind: i32,
    pub change: i32,
    pub registration: Reg,
    /// `None` when the event's `call` is NULL.
    pub call: Option<Call>,
}

/// What the callbacks share with the test.
#[derive(Default)]
pub struct Seen {
    pub log: Mutex<Vec<Logged>>,
    /// The phone, for a callback that calls into it.
    pub phone: AtomicPtr<WsPhone>,
    /// While set, the next event's callback calls `ws_phone_stop` on `phone` and keeps the answer.
    pub stop_in_callback: AtomicBool,
    pub stop_answer: AtomicI32,
    /// Calls of `on_audio` with sound in them and calls of `on_video` so far (only counted by a phone started with media).
    pub audio_frames: AtomicU64,
    pub pictures: AtomicU64,
}

unsafe fn string(pointer: *const c_char) -> String {
    assert!(!pointer.is_null(), "a string of an event is NULL");
    unsafe { CStr::from_ptr(pointer) }
        .to_str()
        .unwrap()
        .to_string()
}

pub unsafe extern "C" fn on_event(context: *mut c_void, event: *const WsEvent) {
    let seen = unsafe { &*(context as *const Seen) };
    let event = unsafe { &*event };
    let registration = unsafe { &*event.registration };
    let call = (!event.call.is_null()).then(|| {
        let call = unsafe { &*event.call };
        Call {
            direction: call.direction,
            id: call.id,
            state: call.state,
            video: call.video,
            held: call.held,
            remote_held: call.remote_held,
            answered: call.answered,
            end: call.end,
            sip_status: call.sip_status,
            remote: unsafe { string(call.remote) },
            reason: unsafe { string(call.reason) },
            report: unsafe { string(call.report) },
            sip_call_id: unsafe { string(call.sip_call_id) },
        }
    });
    let logged = Logged {
        struct_size: event.struct_size,
        kind: event.kind,
        change: event.change,
        registration: Reg {
            state: registration.state,
            sip_status: registration.sip_status,
            expires_s: registration.expires_s,
            reason: unsafe { string(registration.reason) },
        },
        call,
    };
    seen.log.lock().unwrap().push(logged);
    if seen.stop_in_callback.swap(false, Ordering::SeqCst) {
        let phone = seen.phone.load(Ordering::SeqCst);
        let answer = unsafe { ws_phone_stop(phone) };
        seen.stop_answer.store(answer, Ordering::SeqCst);
    }
}

pub unsafe extern "C" fn count_audio(
    context: *mut c_void,
    _call: WsCallId,
    samples: *const i16,
    count: usize,
    _sample_rate: u32,
) {
    let seen = unsafe { &*(context as *const Seen) };
    // The Core plays silence while nothing arrives: only a frame with sound is one received.
    if unsafe { std::slice::from_raw_parts(samples, count) }
        .iter()
        .any(|&sample| sample != 0)
    {
        seen.audio_frames.fetch_add(1, Ordering::SeqCst);
    }
}

unsafe extern "C" fn count_video(context: *mut c_void, _call: WsCallId, _frame: *const WsFrame) {
    let seen = unsafe { &*(context as *const Seen) };
    seen.pictures.fetch_add(1, Ordering::SeqCst);
}

/// What to start a phone with.
pub struct Config<'a> {
    pub user: &'a str,
    pub domain: &'a str,
    pub port: u16,
    pub transport: i32,
    pub outbound_proxy: Option<&'a str>,
    /// The CA file of a TLS phone; `None`: NULL.
    pub ca_file: Option<&'a str>,
    pub media_encryption: i32,
    pub key_exchange: i32,
}

impl<'a> Config<'a> {
    /// A phone that registers at `127.0.0.1:port` over UDP.
    pub fn udp(user: &'a str, port: u16) -> Config<'a> {
        Config {
            user,
            domain: "127.0.0.1",
            port,
            transport: WS_TRANSPORT_UDP,
            outbound_proxy: None,
            ca_file: None,
            media_encryption: WS_MEDIA_ENCRYPTION_OFF,
            key_exchange: WS_KEY_EXCHANGE_SDES,
        }
    }
}

pub struct Side {
    pub phone: *mut WsPhone,
    pub seen: Arc<Seen>,
}

// The pointer is the phone of the C ABI, which any thread may use.
unsafe impl Send for Side {}
unsafe impl Sync for Side {}

impl Side {
    pub fn start(user: &str, port: u16) -> Side {
        Side::start_with(&Config::udp(user, port))
    }

    pub fn start_with(config: &Config) -> Side {
        Side::start_full(config, "secret", false)
    }

    /// A phone with a password of its own; with `media` its `on_audio` and `on_video` count what
    /// arrives (`Seen::audio_frames`, `Seen::pictures`).
    pub fn start_full(config: &Config, password: &str, media: bool) -> Side {
        let seen: Arc<Seen> = Arc::default();
        let (user, password, domain) = (
            CString::new(config.user).unwrap(),
            CString::new(password).unwrap(),
            CString::new(config.domain).unwrap(),
        );
        let proxy = config.outbound_proxy.map(|p| CString::new(p).unwrap());
        let ca_file = config.ca_file.map(|p| CString::new(p).unwrap());
        let phone_config = WsPhoneConfig {
            struct_size: size_of::<WsPhoneConfig>() as u32,
            transport: config.transport,
            user: user.as_ptr(),
            password: password.as_ptr(),
            domain: domain.as_ptr(),
            port: config.port,
            reserved: 0,
            playback_rate: 0,
            outbound_proxy: proxy.as_ref().map_or(ptr::null(), |p| p.as_ptr()),
            ca_file: ca_file.as_ref().map_or(ptr::null(), |p| p.as_ptr()),
            bridge: ptr::null_mut(),
            tone_hz: 0,
            message_types: std::ptr::null(),
            e2e_key: std::ptr::null(),
            e2e_state: std::ptr::null(),
            e2e_state_len: 0,
            media_encryption: config.media_encryption,
            key_exchange: config.key_exchange,
            ice: 0,
            ice_reserved: 0,
            ice_servers: std::ptr::null(),
            ice_server_count: 0,
            network_changes: 0,
            network_reserved: 0,
        };
        let callbacks = WsCallbacks {
            struct_size: size_of::<WsCallbacks>() as u32,
            reserved: 0,
            context: Arc::as_ptr(&seen) as *mut c_void,
            on_event: Some(on_event),
            on_audio: media.then_some(count_audio as _),
            on_video: media.then_some(count_video as _),
        };
        let mut phone: *mut WsPhone = ptr::null_mut();
        let status = unsafe { ws_phone_start(&phone_config, &callbacks, &mut phone) };
        assert_eq!(status, WS_OK, "ws_phone_start refused a good config");
        assert!(!phone.is_null());
        seen.phone.store(phone, Ordering::SeqCst);
        Side { phone, seen }
    }

    pub fn log(&self) -> Vec<Logged> {
        self.seen.log.lock().unwrap().clone()
    }

    /// The events of calls, in order.
    pub fn call_events(&self) -> Vec<Logged> {
        self.log()
            .into_iter()
            .filter(|e| e.kind == WS_EVENT_CALL)
            .collect()
    }

    /// The `change` of each event of a call, in order.
    pub fn changes(&self) -> Vec<i32> {
        self.call_events().iter().map(|e| e.change).collect()
    }

    pub fn wait_for(&self, what: &str, condition: impl Fn(&[Logged]) -> bool) {
        let deadline = Instant::now() + WAIT;
        while !condition(&self.log()) {
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {what}; events: {:#?}",
                self.log()
            );
            thread::sleep(Duration::from_millis(10));
        }
    }

    pub fn wait_registered(&self) {
        self.wait_for("the registration", |log| {
            log.iter()
                .any(|e| e.registration.state == WS_REG_REGISTERED)
        });
    }

    /// Wait for an event of call changes `change` and give the first such event.
    pub fn wait_change(&self, change: i32) -> Logged {
        self.wait_for(&format!("change {change}"), |log| {
            log.iter()
                .any(|e| e.kind == WS_EVENT_CALL && e.change == change)
        });
        self.call_events()
            .into_iter()
            .find(|e| e.change == change)
            .unwrap()
    }

    pub fn wait_stopped(&self) {
        self.wait_for("WS_EVENT_STOPPED", |log| {
            log.iter().any(|e| e.kind == WS_EVENT_STOPPED)
        });
    }

    pub fn dial(&self, target: &str, video: bool) -> (WsStatus, WsCallId) {
        let target = CString::new(target).unwrap();
        let mut id: WsCallId = 77;
        let status = unsafe { ws_phone_dial(self.phone, target.as_ptr(), video, &mut id) };
        (status, id)
    }

    pub fn dtmf(&self, call: WsCallId, digits: &str) -> WsStatus {
        let digits = CString::new(digits).unwrap();
        unsafe { ws_call_send_dtmf(self.phone, call, digits.as_ptr()) }
    }

    pub fn stop(&mut self) -> WsStatus {
        let phone = std::mem::replace(&mut self.phone, ptr::null_mut());
        unsafe { ws_phone_stop(phone) }
    }
}

impl Drop for Side {
    fn drop(&mut self) {
        if !self.phone.is_null() {
            unsafe { ws_phone_stop(self.phone) };
        }
    }
}

/// A registrar over TCP that answers every REGISTER with 200 and keeps what it was sent.
pub struct TcpRegistrar {
    pub addr: std::net::SocketAddr,
    pub received: Arc<Mutex<Vec<String>>>,
}

impl TcpRegistrar {
    /// Listen on `bind` (`127.0.0.1:0`, `[::1]:0`); `None` when the machine cannot.
    pub fn start(bind: &str) -> Option<TcpRegistrar> {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind(bind).ok()?;
        let addr = listener.local_addr().ok()?;
        let received: Arc<Mutex<Vec<String>>> = Arc::default();
        let log = received.clone();
        thread::spawn(move || {
            let Ok((mut stream, _)) = listener.accept() else {
                return;
            };
            let mut pending = Vec::new();
            let mut buf = [0u8; 4096];
            while let Ok(n) = stream.read(&mut buf) {
                if n == 0 {
                    return;
                }
                pending.extend_from_slice(&buf[..n]);
                while let Some(end) = pending.windows(4).position(|w| w == b"\r\n\r\n") {
                    let request: Vec<u8> = pending.drain(..end + 4).collect();
                    let request = String::from_utf8_lossy(&request).into_owned();
                    log.lock().unwrap().push(request.clone());
                    let answer = ok_to(&request);
                    if stream.write_all(answer.as_bytes()).is_err() {
                        return;
                    }
                }
            }
        });
        Some(TcpRegistrar { addr, received })
    }
}

/// The registrar's 200 to this REGISTER.
fn ok_to(request: &str) -> String {
    let mut answer = String::from("SIP/2.0 200 OK\r\n");
    for line in request.lines().skip(1) {
        let name = line.split(':').next().unwrap_or("").to_ascii_lowercase();
        let tag = match name.as_str() {
            "to" if !line.contains("tag=") => ";tag=registrar",
            "via" | "from" | "call-id" | "cseq" | "contact" | "to" => "",
            _ => continue,
        };
        answer.push_str(&format!("{line}{tag}\r\n"));
    }
    answer + "Expires: 60\r\nContent-Length: 0\r\n\r\n"
}

/// The same over UDP, for as long as the tests run: the address that it listens on, or `None` when the machine cannot.
pub fn udp_registrar(bind: &str) -> Option<std::net::SocketAddr> {
    let socket = std::net::UdpSocket::bind(bind).ok()?;
    let addr = socket.local_addr().ok()?;
    thread::spawn(move || {
        let mut buf = [0u8; 4096];
        while let Ok((n, from)) = socket.recv_from(&mut buf) {
            let answer = ok_to(&String::from_utf8_lossy(&buf[..n]));
            let _ = socket.send_to(answer.as_bytes(), from);
        }
    });
    Some(addr)
}
