//! Phones with ICE through the C functions, and the Core's scripted TURN server for them.

#![allow(dead_code)]

#[path = "../../../wisesip-core/tests/scripted/relay.rs"]
mod relay;

use crate::common::*;
use std::{
    ffi::{CStr, c_void},
    ptr,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::runtime::Runtime;
use wisesip::types::*;
use wisesip::*;
use wisesip_core::Transport;

pub use relay::Relay;

/// What `future` gives in this time: the scripted server asks for it.
async fn within<T>(time: Duration, future: impl Future<Output = T>) -> Option<T> {
    tokio::time::timeout(time, future).await.ok()
}

/// Where scripted servers live.
pub fn runtime() -> Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap()
}

pub fn relay(runtime: &Runtime, transport: Transport) -> Relay {
    runtime.block_on(Relay::over(transport))
}

pub fn wait_until(what: &str, condition: impl Fn() -> bool) {
    let deadline = Instant::now() + WAIT;
    while !condition() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

pub fn server(kind: i32, host: &CStr, port: u16) -> WsIceServer {
    WsIceServer {
        struct_size: size_of::<WsIceServer>() as u32,
        kind,
        host: host.as_ptr(),
        port,
        reserved: 0,
        username: c"anna".as_ptr(),
        password: c"secret-word".as_ptr(),
    }
}

/// The scripted server as a phone is given it.
pub fn access(relay: &Relay) -> WsIceServer {
    let kind = match relay.transport {
        Transport::Udp => WS_ICE_SERVER_TURN_UDP,
        _ => WS_ICE_SERVER_TURN_TCP,
    };
    server(kind, c"127.0.0.1", relay.port)
}

/// What a phone is started with.
#[derive(Clone, Copy)]
pub struct Given<'a> {
    pub user: &'a CStr,
    pub transport: i32,
    pub port: u16,
    pub ca_file: Option<&'a CStr>,
    pub ice: i32,
    pub servers: &'a [*const WsIceServer],
    pub network_changes: i32,
    pub struct_size: usize,
}

pub const WHOLE: usize = size_of::<WsPhoneConfig>();

impl<'a> Given<'a> {
    /// At a test proxy on this port of the loopback interface.
    pub fn udp(port: u16, ice: i32, servers: &'a [*const WsIceServer]) -> Given<'a> {
        Given {
            user: c"1001",
            transport: WS_TRANSPORT_UDP,
            port,
            ca_file: None,
            ice,
            servers,
            network_changes: WS_NETWORK_CHANGES_OFF,
            struct_size: WHOLE,
        }
    }

    pub fn config(&self) -> WsPhoneConfig {
        WsPhoneConfig {
            struct_size: self.struct_size as u32,
            transport: self.transport,
            user: self.user.as_ptr(),
            password: c"secret".as_ptr(),
            domain: c"127.0.0.1".as_ptr(),
            port: self.port,
            reserved: 0,
            playback_rate: 0,
            outbound_proxy: ptr::null(),
            ca_file: self.ca_file.map_or(ptr::null(), CStr::as_ptr),
            bridge: ptr::null_mut(),
            tone_hz: 0,
            message_types: ptr::null(),
            e2e_key: ptr::null(),
            e2e_state: ptr::null(),
            e2e_state_len: 0,
            media_encryption: 0,
            key_exchange: 0,
            ice: self.ice,
            ice_reserved: 0,
            ice_servers: self.servers.as_ptr(),
            ice_server_count: self.servers.len(),
            network_changes: self.network_changes,
            network_reserved: 0,
        }
    }

    /// The status, and the phone when there is one.
    pub fn start(&self) -> (WsStatus, Option<Side>) {
        start(&self.config())
    }

    /// A phone that has registered, and sends a tone.
    pub fn registered(&self) -> Side {
        let (status, side) = self.start();
        assert_eq!(status, WS_OK);
        let side = side.unwrap();
        side.wait_registered();
        assert_eq!(unsafe { ws_phone_set_inputs(side.phone, 1, 1) }, WS_OK);
        side
    }
}

pub fn start(config: &WsPhoneConfig) -> (WsStatus, Option<Side>) {
    let seen: Arc<Seen> = Arc::default();
    let callbacks = WsCallbacks {
        struct_size: size_of::<WsCallbacks>() as u32,
        reserved: 0,
        context: Arc::as_ptr(&seen) as *mut c_void,
        on_event: Some(on_event),
        on_audio: Some(count_audio),
        on_video: None,
    };
    let mut phone: *mut WsPhone = ptr::null_mut();
    let status = unsafe { ws_phone_start(config, &callbacks, &mut phone) };
    let side = (!phone.is_null()).then_some(Side { phone, seen });
    (status, side)
}
