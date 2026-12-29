//! The phone and its calls behind the C functions of `include/wisesip.h`.
//!
//! Each phone has a tokio runtime of its own, on which the Core runs, and one thread that
//! delivers its events. Nothing is deferred while the phone is still connecting: a dial is
//! refused as not registered and a command on a call as no such call. Only the switches, the
//! inputs, a new list of ICE servers and another network are kept, and applied once the phone is up.

use crate::{
    bridge::{self, Hub, Membership},
    callback,
    e2e::{Delivery, E2eShared, SaveRequest},
    encryption::Encryption,
    event, ice, in_callback,
    media::{self, Capture, Gate, OnVideo},
    types::*,
};
use std::{
    collections::VecDeque,
    ffi::{CStr, c_char, c_void},
    mem::offset_of,
    sync::{Arc, Mutex, MutexGuard, mpsc as std_mpsc},
    thread::JoinHandle,
    time::Duration,
};
use tokio::{
    runtime::Runtime,
    sync::{Notify, mpsc as tokio_mpsc},
};
#[cfg(feature = "tls")]
use wisesip_core::TlsTransport;
use wisesip_core::{
    Account, AudioFeed, AudioInput, CallId, Client, CommandError, DEFAULT_ANSWER_TIMEOUT,
    DEFAULT_MEDIA_TIMEOUT, Driver, Ice, IceServers, MediaType, Phone, PhoneConfig, PhoneEvent,
    PhoneHandle, PhoneMedia, PhoneState, SecureEvent, SecurePhone, SessionTimerConfig,
    TcpTransport, Transport, UdpTransport, VideoFeed, VideoInput,
};
use wisesip_core::{E2E_MESSAGE_TYPES, E2eEngine, E2eEvent};
#[cfg(feature = "tls")]
use wisesip_tls_rustls::RustlsProvider;

/// The session timer the phone asks for, as the CLI does by default.
const SESSION_EXPIRES: u32 = 1800;
/// How long a TCP connection to the server may take to make.
const CONNECT_WAIT: Duration = Duration::from_secs(10);
/// How long the runtime is given to wind down after the phone has stopped.
const SHUTDOWN_WAIT: Duration = Duration::from_secs(1);

type OnEvent = unsafe extern "C" fn(*mut c_void, *const WsEvent);
type OnAudio = media::OnAudio;

pub(crate) fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// The caller's context and event callback.
struct Sink {
    context: *mut c_void,
    on_event: OnEvent,
}

// The context is the caller's, who is told (in the header) that the callbacks arrive on the
// Core's threads.
unsafe impl Send for Sink {}

/// The Core's phone, once its connection is there.
enum Link {
    /// Connecting.
    Starting,
    Running(PhoneHandle),
    /// The phone never started, or has stopped.
    Gone,
}

struct Inner {
    link: Link,
    /// What the next call sends; given to the Core's phone when it is up.
    inputs: (AudioInput, VideoInput),
    /// The ICE servers that were set while the phone was still connecting.
    servers: Option<IceServers>,
    /// The device changed its network while the phone was still connecting.
    network_changed: bool,
    /// `ws_phone_stop` was called while the phone was still connecting.
    stop_requested: bool,
}

pub struct WsPhone {
    runtime: Runtime,
    inner: Arc<Mutex<Inner>>,
    pub(crate) audio: AudioFeed,
    pub(crate) video: VideoFeed,
    /// The audio the platform pushes, on its way to `audio`.
    pub(crate) capture: Mutex<Capture>,
    /// Told by `ws_phone_stop`, for a phone that is still making its connection.
    stopping: Arc<Notify>,
    /// The thread that delivers the events; it ends after `WS_EVENT_STOPPED`.
    events: Mutex<Option<JoinHandle<()>>>,
    /// The Bridge this phone's audio goes through, when its config named one.
    pub(crate) bridge: Option<Membership>,
    /// The phone goes on in another network.
    follows: bool,
    /// The tone of audio input 1 of ws_phone_set_inputs.
    tone_hz: u32,
    /// What the E2E functions use; `None` for a phone started without a key.
    e2e: Option<Arc<E2eShared>>,
}

fn status_of(error: CommandError) -> WsStatus {
    match error {
        CommandError::InvalidArgument => WS_ERR_INVALID_ARGUMENT,
        CommandError::Stopped => WS_ERR_STOPPED,
        CommandError::NotRegistered => WS_ERR_NOT_REGISTERED,
        CommandError::Busy => WS_ERR_BUSY,
        CommandError::NoSuchCall => WS_ERR_NO_SUCH_CALL,
        CommandError::WrongState => WS_ERR_WRONG_STATE,
    }
}

fn answer(result: Result<(), CommandError>) -> WsStatus {
    result.map_or_else(status_of, |()| WS_OK)
}

impl WsPhone {
    pub(crate) fn e2e(&self) -> Option<&Arc<E2eShared>> {
        self.e2e.as_ref()
    }

    /// The phone is still connecting.
    pub(crate) fn is_starting(&self) -> bool {
        matches!(locked(&self.inner).link, Link::Starting)
    }

    /// The Core's phone, once it is up and until it is gone.
    pub(crate) fn running(&self) -> Option<PhoneHandle> {
        match &locked(&self.inner).link {
            Link::Running(handle) => Some(handle.clone()),
            Link::Starting | Link::Gone => None,
        }
    }

    /// Run `work` on the phone's runtime and wait for what it gives. The caller's thread may be
    /// a thread of another runtime, which a `block_on` here would panic on.
    pub(crate) fn run_and_wait<T: Send + 'static>(
        &self,
        work: impl Future<Output = T> + Send + 'static,
    ) -> Option<T> {
        let (tx, rx) = std_mpsc::channel();
        self.runtime.spawn(async move {
            let _ = tx.send(work.await);
        });
        rx.recv().ok()
    }

    /// What a command on a call is handed to: the Core's phone, which checks it against the
    /// calls it has; while there is none, no call exists.
    fn on_call(&self, command: impl FnOnce(&PhoneHandle) -> Result<(), CommandError>) -> WsStatus {
        let handle = match &locked(&self.inner).link {
            Link::Running(handle) => handle.clone(),
            Link::Starting | Link::Gone => return WS_ERR_NO_SUCH_CALL,
        };
        answer(command(&handle))
    }
}

/// The phone behind a pointer the caller got from `ws_phone_start`.
unsafe fn phone<'a>(phone: *mut WsPhone) -> Option<&'a WsPhone> {
    unsafe { phone.as_ref() }
}

/// The text a C string holds: `None` for NULL and for what is not UTF-8.
pub(crate) unsafe fn text(pointer: *const c_char) -> Option<String> {
    if pointer.is_null() {
        return None;
    }
    unsafe { CStr::from_ptr(pointer) }
        .to_str()
        .ok()
        .map(str::to_string)
}

/// The field of type `T` at `offset` of the struct `base` points to, when the caller's struct
/// (`size` bytes, from its `struct_size`) reaches it.
pub(crate) unsafe fn read_within<T: Copy>(base: *const u8, size: u32, offset: usize) -> Option<T> {
    (size as usize >= offset + size_of::<T>())
        .then(|| unsafe { base.add(offset).cast::<T>().read_unaligned() })
}

/// The allowlist of a comma-separated list of media types ("application/json, text/plain"):
/// type and subtype lowercased, parameters ("name=value", after a ';') kept with the name
/// lowercased; they are ignored when a MESSAGE is matched. `None` when an entry is not
/// type/subtype made of token characters or is over 256 bytes.
fn parse_media_types(list: &str) -> Option<Vec<MediaType>> {
    let token = |s: &str| {
        !s.is_empty()
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
    };
    list.split(',')
        .map(|entry| {
            let entry = entry.trim();
            let mut parts = entry.split(';');
            let (kind, subtype) = parts.next()?.trim().split_once('/')?;
            let params = parts
                .map(|p| {
                    let (name, value) = p.split_once('=')?;
                    let name = name.trim();
                    (token(name)
                        && !value.trim().is_empty()
                        && !value.chars().any(char::is_control))
                    .then(|| (name.to_ascii_lowercase(), value.trim().to_string()))
                })
                .collect::<Option<Vec<_>>>()?;
            (entry.len() <= 256 && token(kind) && token(subtype)).then(|| MediaType {
                type_: kind.to_ascii_lowercase(),
                subtype: subtype.to_ascii_lowercase(),
                params,
            })
        })
        .collect()
}

/// The port the caller named; 0 is the SIP default of the transport: 5061 for TLS, else 5060.
fn port_or_default(port: u16, transport: Transport) -> u16 {
    match (port, transport) {
        (0, Transport::Tls) => 5061,
        (0, _) => 5060,
        (port, _) => port,
    }
}

/// What verifies servers: by the OS roots, and by the CA in the PEM file `ca_file` if there is one.
#[cfg(feature = "tls")]
pub(crate) fn tls_provider(
    ca_file: Option<&str>,
) -> Result<RustlsProvider, wisesip_core::TlsError> {
    match ca_file {
        Some(path) => RustlsProvider::with_ca_file(std::path::Path::new(path)),
        None => RustlsProvider::system(),
    }
}

/// A client on the account's transport: a fresh UDP socket for the server, or a TCP connection to it
/// (the outbound proxy when the account has one, else the registrar), with TLS on it for
/// `Transport::Tls`, where `ca_file` is the PEM file of a CA trusted besides the OS roots.
async fn connect(account: &Account, ca_file: Option<&str>) -> std::io::Result<Client> {
    let driver = match account.transport {
        Transport::Udp => {
            let (host, port) = account.server();
            Driver::start(UdpTransport::bind_toward(&host, port).await?)
        }
        Transport::Tcp => {
            let (host, port) = account.server();
            Driver::start_tcp(TcpTransport::connect_host(&host, port).await?)
        }
        #[cfg(feature = "tls")]
        Transport::Tls => {
            let provider = tls_provider(ca_file)?;
            let (host, port) = account.server();
            Driver::start_tls(TlsTransport::connect_host(&host, port, &provider).await?)
        }
        #[cfg(not(feature = "tls"))]
        Transport::Tls => {
            let _ = ca_file;
            return Err(std::io::Error::other("no TLS provider in this build"));
        }
    };
    Ok(Client::new(driver))
}

/// `client`, which goes on when the device changes its network. Its new connections over TLS are
/// verified as the first was.
fn following(
    client: Client,
    transport: Transport,
    ca_file: Option<&str>,
) -> Result<Client, String> {
    #[cfg(feature = "tls")]
    if transport == Transport::Tls {
        let provider = tls_provider(ca_file).map_err(|e| e.to_string())?;
        return Ok(client.with_network_changes(Some(Arc::new(provider))));
    }
    let _ = (transport, ca_file);
    Ok(client.with_network_changes(None))
}

/// Where the phone's events come from: the Core's phone, or its `SecurePhone`.
enum Source {
    Plain(tokio_mpsc::UnboundedReceiver<PhoneEvent>),
    Secure(SecureSource),
}

/// The events of a `SecurePhone`, and the saves its engine asks for. A save is told to the app
/// as the `StateChanged` event it stands for: after every event the engine made before it, and
/// before every one after it (the engine's own `StateChanged` is left out).
struct SecureSource {
    events: tokio_mpsc::UnboundedReceiver<SecureEvent>,
    saves: tokio_mpsc::UnboundedReceiver<SaveRequest>,
    shared: Arc<E2eShared>,
    /// What is next to be handed on, in order.
    backlog: VecDeque<Delivery>,
}

impl SecureSource {
    /// What an event of the `SecurePhone` turns into; `None` for its `StateChanged`.
    fn admit(&self, event: SecureEvent) -> Option<Delivery> {
        match event {
            SecureEvent::E2e(E2eEvent::StateChanged) => None,
            SecureEvent::E2e(event) => {
                self.shared.note(&event);
                Some(Delivery::Event(SecureEvent::E2e(event)))
            }
            event => Some(Delivery::Event(event)),
        }
    }

    async fn next(&mut self) -> Option<Delivery> {
        loop {
            if let Some(next) = self.backlog.pop_front() {
                return Some(next);
            }
            tokio::select! {
                event = self.events.recv() => {
                    if let Some(next) = self.admit(event?) {
                        return Some(next);
                    }
                }
                Some(request) = self.saves.recv() => {
                    // The engine told its events before it asked for the save, and tells
                    // nothing more until the save has returned: what is there now comes first.
                    while let Ok(event) = self.events.try_recv() {
                        if let Some(next) = self.admit(event) {
                            self.backlog.push_back(next);
                        }
                    }
                    self.backlog.push_back(Delivery::State {
                        blob: request.blob,
                        done: request.done,
                    });
                }
            }
        }
    }
}

impl Source {
    async fn recv(&mut self) -> Option<Delivery> {
        match self {
            Source::Plain(events) => events
                .recv()
                .await
                .map(|event| Delivery::Event(SecureEvent::Phone(event))),
            Source::Secure(source) => source.next().await,
        }
    }
}

/// The engine's save, called on a worker of the phone's runtime: hands the state to the task that
/// passes the phone's events on, and waits until the app's callback that tells it has returned
/// (or can no longer be told).
fn wait_for_save(saves: &tokio_mpsc::UnboundedSender<SaveRequest>, blob: Vec<u8>) {
    let (done, told) = std_mpsc::channel();
    if saves.send(SaveRequest { blob, done }).is_ok() {
        // The task that is woken by the send sits in this worker's own queue, where no other
        // worker takes it from: waiting here as it is would keep it from ever running. The
        // runtime gives the queue to another worker for as long as this one waits.
        let on_worker = tokio::runtime::Handle::try_current().is_ok_and(|runtime| {
            runtime.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread
        });
        if on_worker {
            tokio::task::block_in_place(|| {
                let _ = told.recv();
            });
        } else {
            let _ = told.recv();
        }
    }
}

/// The phone's life on its runtime: connect, start the Core's phone, hand it what was set
/// meanwhile, and pass its events on until `Stopped`. With an engine, the phone's events go
/// through a `SecurePhone`, which keeps the E2E traffic back and adds the engine's events.
#[allow(clippy::too_many_arguments)]
async fn run(
    config: PhoneConfig,
    ca_file: Option<String>,
    encryption: Encryption,
    (ice, servers): (Ice, IceServers),
    follows: bool,
    media: PhoneMedia,
    bridge: Option<Membership>,
    inner: Arc<Mutex<Inner>>,
    stopping: Arc<Notify>,
    events: std_mpsc::Sender<Delivery>,
    e2e: Option<(E2eEngine, Arc<E2eShared>)>,
) {
    let unreachable = |why: &dyn std::fmt::Display| Some(format!("cannot reach the server: {why}"));
    let connected = match encryption.check(config.account.transport) {
        Err(why) => Err(Some(why)),
        // A connection that takes its time is not waited for by a stop, nor for ever.
        Ok(()) => tokio::select! {
            connected = tokio::time::timeout(CONNECT_WAIT, connect(&config.account, ca_file.as_deref())) => match connected {
                Ok(Ok(client)) => encryption
                    .apply(client)
                    .and_then(|client| ice::apply(client, ice, servers, ca_file.as_deref()))
                    .and_then(|client| match follows {
                        true => following(client, config.account.transport, ca_file.as_deref()),
                        false => Ok(client),
                    })
                    .map_err(Some),
                Ok(Err(e)) => Err(unreachable(&e)),
                Err(_) => Err(unreachable(&"the connection timed out")),
            },
            () = stopping.notified() => Err(None),
        },
    };
    let client = match connected {
        Ok(client) => client,
        Err(why) => {
            locked(&inner).link = Link::Gone;
            if let Some(reason) = why {
                let _ = events.send(Delivery::Event(SecureEvent::Phone(
                    PhoneEvent::RegistrationFailed {
                        status: None,
                        reason,
                    },
                )));
            }
            let _ = events.send(Delivery::Event(SecureEvent::Phone(PhoneEvent::Stopped)));
            return;
        }
    };
    let (handle, from_phone) = Phone::start(client, config, media);
    if let Some(Membership { hub, leg }) = &bridge {
        hub.attach(*leg, handle.clone());
    }
    let mut source = match e2e {
        None => Source::Plain(from_phone),
        Some((engine, shared)) => {
            // The engine's state is sealed with the app's key at every change and told to the app
            // in a StateChanged event; the engine's next output waits until that event's
            // callback has returned. The wait ends too when the event can no longer be told
            // (the phone has stopped, or its events thread is gone).
            let (save_tx, saves) = tokio_mpsc::unbounded_channel();
            let key = shared.key;
            let save = Box::new(move |engine: &E2eEngine| {
                wait_for_save(&save_tx, engine.export(&key));
            });
            match SecurePhone::start(handle.clone(), from_phone, engine, save).ok() {
                Some((secure, secure_events)) => {
                    *locked(&shared.secure) = Some(Arc::new(secure));
                    Source::Secure(SecureSource {
                        events: secure_events,
                        saves,
                        shared,
                        backlog: VecDeque::new(),
                    })
                }
                None => {
                    // The allowlist always holds the E2E types: not reached.
                    handle.stop();
                    locked(&inner).link = Link::Gone;
                    let _ = events.send(Delivery::Event(SecureEvent::Phone(PhoneEvent::Stopped)));
                    return;
                }
            }
        }
    };
    {
        let mut inner = locked(&inner);
        handle.set_inputs(inner.inputs.0, inner.inputs.1);
        if let Some(servers) = inner.servers.take() {
            // It is refused only by a phone that has stopped.
            let _ = handle.set_ice_servers(servers);
        }
        if inner.network_changed {
            let _ = handle.network_changed();
        }
        if inner.stop_requested {
            handle.stop();
        }
        inner.link = Link::Running(handle);
    }
    while let Some(event) = source.recv().await {
        let last = matches!(
            &event,
            Delivery::Event(SecureEvent::Phone(PhoneEvent::Stopped))
        );
        // The Bridge routes before the phone's caller is told.
        if let (Some(Membership { hub, leg }), Delivery::Event(SecureEvent::Phone(event))) =
            (&bridge, &event)
        {
            Hub::phone_event(hub, *leg, event);
        }
        if events.send(event).is_err() || last {
            break;
        }
    }
    if let Source::Secure(source) = &source {
        *locked(&source.shared.secure) = None;
    }
}

/// The thread that delivers the phone's events, in order, until `Stopped`. It also tells the
/// media callbacks which call they belong to, and shuts them off before `Stopped` is told; and
/// the Bridge that an event has been delivered, which a mode may wait for.
fn deliver_all(
    events: std_mpsc::Receiver<Delivery>,
    sink: Sink,
    gate: Arc<Gate>,
    bridge: Option<Membership>,
) {
    let mut state = PhoneState::new();
    let mut tell = |event: Delivery| {
        let event = match event {
            Delivery::Event(SecureEvent::Phone(event)) => event,
            // The engine's events are not the phone's: no call, no gate, no Bridge.
            Delivery::Event(SecureEvent::E2e(event)) => {
                crate::e2e::deliver(&state, &event, &[], |event| {
                    callback(|| unsafe { (sink.on_event)(sink.context, event) });
                });
                return;
            }
            // The engine waits for this one: it is told that the callback has returned.
            Delivery::State { blob, done } => {
                crate::e2e::deliver(&state, &E2eEvent::StateChanged, &blob, |event| {
                    callback(|| unsafe { (sink.on_event)(sink.context, event) });
                });
                let _ = done.send(());
                return;
            }
        };
        // A call's media may run only between its CREATED callback and its ENDED one: the call
        // goes into the gate after the first has returned, and comes out of it, which waits for
        // the media callbacks that run, before the second is delivered.
        let created = match &event {
            PhoneEvent::Calling { call, .. } | PhoneEvent::Incoming { call, .. } => Some(call.0),
            _ => None,
        };
        if let (PhoneEvent::Ended { call, .. }, Some(Membership { hub, leg })) = (&event, &bridge) {
            hub.call_ending(*leg, *call);
        }
        match &event {
            PhoneEvent::Ended { call, .. } => gate.ended(call.0),
            PhoneEvent::Stopped => gate.close(),
            _ => {}
        }
        event::deliver(&mut state, event, |event| {
            callback(|| unsafe { (sink.on_event)(sink.context, event) });
        });
        if let Some(call) = created {
            gate.created(call);
        }
        if let Some(Membership { hub, leg }) = &bridge {
            hub.event_delivered(*leg);
        }
    };
    while let Ok(event) = events.recv() {
        let last = matches!(
            &event,
            Delivery::Event(SecureEvent::Phone(PhoneEvent::Stopped))
        );
        tell(event);
        if last {
            return;
        }
    }
    // The phone's task went without a word; the caller is still told the end.
    tracing::warn!("the phone ended without Stopped");
    tell(Delivery::Event(SecureEvent::Phone(PhoneEvent::Stopped)));
}

/// A new engine, or the one a blob of `ws_e2e_export` holds. A wrong key, a damaged or an empty
/// state is `WS_ERR_INVALID_ARGUMENT`.
#[cfg(feature = "e2e")]
fn make_engine(
    key: &[u8; 32],
    state: Option<Option<Vec<u8>>>,
    domain: &str,
) -> Result<E2eEngine, WsStatus> {
    use wisesip_e2e_vodozemac::VodozemacCipher;
    match state {
        None => Ok(E2eEngine::new(Box::new(VodozemacCipher::new()), domain)),
        Some(None) => Err(WS_ERR_INVALID_ARGUMENT),
        Some(Some(blob)) => {
            let (cipher, extra) =
                VodozemacCipher::import(&blob, key).map_err(|_| WS_ERR_INVALID_ARGUMENT)?;
            E2eEngine::import(Box::new(cipher), &extra, domain).map_err(|_| WS_ERR_INVALID_ARGUMENT)
        }
    }
}

#[cfg(not(feature = "e2e"))]
fn make_engine(
    _key: &[u8; 32],
    _state: Option<Option<Vec<u8>>>,
    _domain: &str,
) -> Result<E2eEngine, WsStatus> {
    Err(WS_ERR_UNSUPPORTED)
}

unsafe fn build(
    config: *const WsPhoneConfig,
    callbacks: *const WsCallbacks,
) -> Result<WsPhone, WsStatus> {
    if config.is_null() || callbacks.is_null() {
        return Err(WS_ERR_INVALID_ARGUMENT);
    }
    let (config, given) = (config.cast::<u8>(), callbacks.cast::<u8>());
    let size = |base| unsafe { read_within::<u32>(base, u32::MAX, 0) }.unwrap_or(0);
    let (config_size, callbacks_size) = (size(config), size(given));
    let too_small = WS_ERR_INVALID_ARGUMENT;

    // The fields up to `playback_rate` are the ones the Core needs; `outbound_proxy` is read
    // only when the caller's struct reaches it.
    if (config_size as usize) < offset_of!(WsPhoneConfig, outbound_proxy) {
        return Err(too_small);
    }
    let get = |offset| unsafe { read_within::<*const c_char>(config, config_size, offset) };
    let transport =
        unsafe { read_within::<i32>(config, config_size, offset_of!(WsPhoneConfig, transport)) }
            .ok_or(too_small)?;
    let (user, password, domain) = (
        get(offset_of!(WsPhoneConfig, user)),
        get(offset_of!(WsPhoneConfig, password)),
        get(offset_of!(WsPhoneConfig, domain)),
    );
    let port = unsafe { read_within::<u16>(config, config_size, offset_of!(WsPhoneConfig, port)) }
        .ok_or(too_small)?;
    let strings = unsafe {
        (
            user.and_then(|p| text(p)),
            password.and_then(|p| text(p)),
            domain.and_then(|p| text(p)),
        )
    };
    let (Some(user), Some(password), Some(domain)) = strings else {
        return Err(WS_ERR_INVALID_ARGUMENT);
    };
    let outbound_proxy = match get(offset_of!(WsPhoneConfig, outbound_proxy)) {
        Some(pointer) if !pointer.is_null() => {
            Some(unsafe { text(pointer) }.ok_or(WS_ERR_INVALID_ARGUMENT)?)
        }
        _ => None,
    }
    .filter(|proxy| !proxy.is_empty());
    // Read only when the caller's struct reaches it; NULL and "" mean the OS roots alone.
    let ca_file = match get(offset_of!(WsPhoneConfig, ca_file)) {
        Some(pointer) if !pointer.is_null() => {
            Some(unsafe { text(pointer) }.ok_or(WS_ERR_INVALID_ARGUMENT)?)
        }
        _ => None,
    }
    .filter(|path| !path.is_empty());
    let playback_rate = unsafe {
        read_within::<u32>(
            config,
            config_size,
            offset_of!(WsPhoneConfig, playback_rate),
        )
    }
    .ok_or(too_small)?;
    let playback_rate = match playback_rate {
        0 => 8_000,
        8_000 | 16_000 | 48_000 => playback_rate,
        _ => return Err(WS_ERR_UNSUPPORTED),
    };
    // Read only when the caller's struct reaches them: NULL is no bridge, 0 is 440 Hz.
    let bridge_pointer = unsafe {
        read_within::<*mut WsBridge>(config, config_size, offset_of!(WsPhoneConfig, bridge))
    }
    .unwrap_or(std::ptr::null_mut());
    let tone_hz =
        unsafe { read_within::<u32>(config, config_size, offset_of!(WsPhoneConfig, tone_hz)) }
            .filter(|hz| *hz != 0)
            .unwrap_or(440);
    // A struct that does not reach the field is a caller of an older header, which never shows a
    // message: it accepts none (an empty allowlist). When it reaches the field, NULL and "" are
    // the default, text/plain.
    let message_types = match get(offset_of!(WsPhoneConfig, message_types)) {
        None => Vec::new(),
        Some(pointer) => {
            let list = if pointer.is_null() {
                None
            } else {
                Some(unsafe { text(pointer) }.ok_or(WS_ERR_INVALID_ARGUMENT)?)
            }
            .filter(|list| !list.is_empty());
            match list {
                Some(list) => parse_media_types(&list).ok_or(WS_ERR_INVALID_ARGUMENT)?,
                None => wisesip_core::default_message_types(),
            }
        }
    };
    // Read only when the caller's struct reaches them: a caller of an older header has none.
    let setting = |offset| unsafe { read_within::<i32>(config, config_size, offset) }.unwrap_or(0);
    let encryption = Encryption::new(
        setting(offset_of!(WsPhoneConfig, media_encryption)),
        setting(offset_of!(WsPhoneConfig, key_exchange)),
    )?;
    let ice = ice::setting(setting(offset_of!(WsPhoneConfig, ice)))?;
    let follows = match setting(offset_of!(WsPhoneConfig, network_changes)) {
        WS_NETWORK_CHANGES_OFF => false,
        WS_NETWORK_CHANGES_ON => true,
        _ => return Err(WS_ERR_UNSUPPORTED),
    };
    let servers = unsafe {
        read_within(config, config_size, offset_of!(WsPhoneConfig, ice_servers)).zip(read_within(
            config,
            config_size,
            offset_of!(WsPhoneConfig, ice_server_count),
        ))
    };
    let servers = match servers {
        Some((list, count)) => unsafe { ice::servers(list, count) }?,
        None => IceServers::default(),
    };
    // Read only when the caller's struct reaches them: a NULL key is no E2E. The key and the
    // state are copied here.
    let e2e_key = unsafe {
        read_within::<*const u8>(config, config_size, offset_of!(WsPhoneConfig, e2e_key))
    }
    .filter(|key| !key.is_null())
    .map(|key| {
        let mut copy = [0u8; 32];
        copy.copy_from_slice(unsafe { std::slice::from_raw_parts(key, 32) });
        copy
    });
    let e2e_state = unsafe {
        read_within::<*const u8>(config, config_size, offset_of!(WsPhoneConfig, e2e_state)).zip(
            read_within::<usize>(
                config,
                config_size,
                offset_of!(WsPhoneConfig, e2e_state_len),
            ),
        )
    }
    .filter(|(state, _)| !state.is_null())
    .map(|(state, len)| match len {
        0 => None,
        len => Some(unsafe { std::slice::from_raw_parts(state, len) }.to_vec()),
    });
    let transport = match transport {
        WS_TRANSPORT_UDP => Transport::Udp,
        WS_TRANSPORT_TCP => Transport::Tcp,
        WS_TRANSPORT_TLS => Transport::Tls,
        _ => return Err(WS_ERR_UNSUPPORTED),
    };

    let on_event_end = offset_of!(WsCallbacks, on_event) + size_of::<Option<OnEvent>>();
    if (callbacks_size as usize) < on_event_end {
        return Err(too_small);
    }
    let on_event = unsafe {
        read_within::<Option<OnEvent>>(given, callbacks_size, offset_of!(WsCallbacks, on_event))
    }
    .flatten()
    .ok_or(WS_ERR_INVALID_ARGUMENT)?;
    let context = unsafe {
        read_within::<*mut c_void>(given, callbacks_size, offset_of!(WsCallbacks, context))
    }
    .ok_or(too_small)?;

    // The audio callback is read only when the caller's struct reaches it.
    let on_audio = unsafe {
        read_within::<Option<OnAudio>>(given, callbacks_size, offset_of!(WsCallbacks, on_audio))
    }
    .flatten();
    let on_video = unsafe {
        read_within::<Option<OnVideo>>(given, callbacks_size, offset_of!(WsCallbacks, on_video))
    }
    .flatten();

    // The engine is made before anything starts: a wrong key or a damaged state is refused here.
    let e2e = match e2e_key {
        None => None,
        Some(key) => {
            let engine = make_engine(&key, e2e_state, &domain)?;
            Some((engine, Arc::new(E2eShared::new(key, domain.clone()))))
        }
    };
    let e2e_shared = e2e.as_ref().map(|(_, shared)| shared.clone());
    let message_types = if e2e.is_some() {
        let mut types = message_types;
        // The two E2E types are taken besides the app's own.
        let added = parse_media_types(&E2E_MESSAGE_TYPES.join(",")).unwrap_or_default();
        for kind in added {
            if !types.iter().any(|t| t.essence() == kind.essence()) {
                types.push(kind);
            }
        }
        types
    } else {
        message_types
    };
    let account = Account {
        user,
        password,
        domain,
        port: port_or_default(port, transport),
        transport,
        outbound_proxy,
    };
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("wisesip")
        .enable_all()
        .build()
        .map_err(|_| WS_ERR_UNSUPPORTED)?;
    let gate = Gate::new();
    // A bridged phone's audio goes through its leg, and on_audio is not called for it.
    let audio_tap = match on_audio.filter(|_| bridge_pointer.is_null()) {
        Some(on_audio) => Some(
            media::audio_tap(&gate, context, on_audio, playback_rate).ok_or(WS_ERR_UNSUPPORTED)?,
        ),
        None => None,
    };
    let video_tap = on_video.map(|on_video| media::video_tap(&gate, context, on_video));
    let (membership, audio_feed, audio_tap) = if bridge_pointer.is_null() {
        (None, AudioFeed::new(), audio_tap)
    } else {
        let (membership, leg) = unsafe { bridge::join(bridge_pointer) }?;
        (Some(membership), leg.feed, Some(leg.tap))
    };
    let media = PhoneMedia {
        audio_feed,
        audio_tap,
        video_feed: VideoFeed::new(),
        video_tap,
    };
    let (audio, video) = (media.audio_feed.clone(), media.video_feed.clone());
    let inner = Arc::new(Mutex::new(Inner {
        link: Link::Starting,
        inputs: (AudioInput::Feed, VideoInput::Feed),
        servers: None,
        network_changed: false,
        stop_requested: false,
    }));
    let (events_tx, events_rx) = std_mpsc::channel();
    let sink = Sink { context, on_event };
    let (events_gate, events_bridge) = (gate.clone(), membership.clone());
    let events = std::thread::Builder::new()
        .name("wisesip-events".into())
        .spawn(move || deliver_all(events_rx, sink, events_gate, events_bridge))
        .map_err(|_| {
            if let Some(Membership { hub, leg }) = &membership {
                hub.leave(*leg);
            }
            WS_ERR_UNSUPPORTED
        })?;
    let stopping = Arc::new(Notify::new());
    let config = PhoneConfig {
        account,
        media_timeout: DEFAULT_MEDIA_TIMEOUT,
        answer_timeout: DEFAULT_ANSWER_TIMEOUT,
        session_expires: Some(SessionTimerConfig::new(SESSION_EXPIRES)),
        message_types,
    };
    runtime.spawn(run(
        config,
        ca_file,
        encryption,
        (ice, servers),
        follows,
        media,
        membership.clone(),
        inner.clone(),
        stopping.clone(),
        events_tx,
        e2e,
    ));
    Ok(WsPhone {
        runtime,
        inner,
        audio,
        capture: Mutex::default(),
        video,
        stopping,
        events: Mutex::new(Some(events)),
        bridge: membership,
        follows,
        tone_hz,
        e2e: e2e_shared,
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ws_phone_start(
    config: *const WsPhoneConfig,
    callbacks: *const WsCallbacks,
    out: *mut *mut WsPhone,
) -> WsStatus {
    if out.is_null() {
        return WS_ERR_INVALID_ARGUMENT;
    }
    unsafe { *out = std::ptr::null_mut() };
    match unsafe { build(config, callbacks) } {
        Ok(phone) => {
            let pointer = Box::into_raw(Box::new(phone));
            if let Some(Membership { hub, leg }) = unsafe { &(*pointer).bridge } {
                hub.register(*leg, pointer);
            }
            unsafe { *out = pointer };
            WS_OK
        }
        Err(status) => status,
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ws_phone_stop(phone: *mut WsPhone) -> WsStatus {
    if phone.is_null() {
        return WS_ERR_INVALID_ARGUMENT;
    }
    if in_callback() {
        return WS_ERR_IN_CALLBACK;
    }
    // Callback threads of the caller may still use the phone through a shared reference until
    // the events thread has ended; the box is taken back after that.
    let shared = unsafe { &*phone };
    {
        let mut inner = locked(&shared.inner);
        inner.stop_requested = true;
        if let Link::Running(handle) = &inner.link {
            handle.stop();
        }
    }
    shared.stopping.notify_one();
    let events = locked(&shared.events).take();
    if let Some(events) = events {
        let _ = events.join();
    }
    locked(&shared.inner).link = Link::Gone;
    // Out of the Bridge before the phone is freed: no on_mode names it from here on.
    if let Some(Membership { hub, leg }) = &shared.bridge {
        hub.leave(*leg);
    }
    let WsPhone { runtime, .. } = *unsafe { Box::from_raw(phone) };
    // The caller's thread may belong to a runtime, which may not drop another one: a thread of
    // its own does it.
    let _ = std::thread::Builder::new()
        .name("wisesip-shutdown".into())
        .spawn(move || runtime.shutdown_timeout(SHUTDOWN_WAIT))
        .map(JoinHandle::join);
    WS_OK
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ws_phone_dial(
    phone_ptr: *mut WsPhone,
    target: *const c_char,
    video: bool,
    out_call: *mut WsCallId,
) -> WsStatus {
    if out_call.is_null() {
        return WS_ERR_INVALID_ARGUMENT;
    }
    unsafe { *out_call = 0 };
    let (Some(phone), Some(target)) = (unsafe { (phone(phone_ptr), text(target)) }) else {
        return WS_ERR_INVALID_ARGUMENT;
    };
    let handle = match &locked(&phone.inner).link {
        Link::Running(handle) => handle.clone(),
        Link::Starting => return WS_ERR_NOT_REGISTERED,
        Link::Gone => return WS_ERR_STOPPED,
    };
    match handle.dial(&target, video) {
        Ok(CallId(id)) => {
            unsafe { *out_call = id };
            WS_OK
        }
        Err(error) => status_of(error),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ws_phone_set_muted(phone_ptr: *mut WsPhone, muted: bool) -> WsStatus {
    let Some(phone) = (unsafe { phone(phone_ptr) }) else {
        return WS_ERR_INVALID_ARGUMENT;
    };
    // On a bridged phone the feed carries the whole conference mix: only the microphone is left
    // out, by the Bridge.
    match &phone.bridge {
        Some(Membership { hub, leg }) => hub.set_microphone_muted(*leg, muted),
        None => phone.audio.set_muted(muted),
    }
    WS_OK
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ws_phone_set_camera_enabled(
    phone_ptr: *mut WsPhone,
    enabled: bool,
) -> WsStatus {
    let Some(phone) = (unsafe { phone(phone_ptr) }) else {
        return WS_ERR_INVALID_ARGUMENT;
    };
    // The feed alone knows it: a push asks the feed.
    phone.video.set_enabled(enabled);
    WS_OK
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ws_phone_set_ice_servers(
    phone_ptr: *mut WsPhone,
    servers: *const *const WsIceServer,
    count: usize,
) -> WsStatus {
    let Some(phone) = (unsafe { phone(phone_ptr) }) else {
        return WS_ERR_INVALID_ARGUMENT;
    };
    let servers = match unsafe { ice::servers(servers, count) } {
        Ok(servers) => servers,
        Err(status) => return status,
    };
    let mut inner = locked(&phone.inner);
    match &inner.link {
        Link::Starting => {
            inner.servers = Some(servers);
            WS_OK
        }
        Link::Running(handle) => answer(handle.set_ice_servers(servers)),
        Link::Gone => WS_ERR_STOPPED,
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ws_phone_network_changed(phone_ptr: *mut WsPhone) -> WsStatus {
    let Some(phone) = (unsafe { phone(phone_ptr) }) else {
        return WS_ERR_INVALID_ARGUMENT;
    };
    let mut inner = locked(&phone.inner);
    match &inner.link {
        Link::Gone => WS_ERR_STOPPED,
        Link::Starting if !phone.follows => WS_ERR_WRONG_STATE,
        Link::Starting => {
            inner.network_changed = true;
            WS_OK
        }
        Link::Running(handle) => answer(handle.network_changed()),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ws_phone_set_inputs(
    phone_ptr: *mut WsPhone,
    audio: i32,
    video: i32,
) -> WsStatus {
    let Some(phone) = (unsafe { phone(phone_ptr) }) else {
        return WS_ERR_INVALID_ARGUMENT;
    };
    let audio = match audio {
        0 => AudioInput::Feed,
        1 => AudioInput::Tone(phone.tone_hz),
        2 => AudioInput::Silence,
        _ => return WS_ERR_INVALID_ARGUMENT,
    };
    // The audio of a bridged phone is its leg's: the choice is ignored.
    let audio = if phone.bridge.is_some() {
        AudioInput::Feed
    } else {
        audio
    };
    let video = match video {
        0 => VideoInput::Feed,
        1 => VideoInput::Synthetic,
        _ => return WS_ERR_INVALID_ARGUMENT,
    };
    let mut inner = locked(&phone.inner);
    inner.inputs = (audio, video);
    if let Link::Running(handle) = &inner.link {
        handle.set_inputs(audio, video);
    }
    WS_OK
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ws_call_answer(
    phone_ptr: *mut WsPhone,
    call: WsCallId,
    video: bool,
) -> WsStatus {
    let Some(phone) = (unsafe { phone(phone_ptr) }) else {
        return WS_ERR_INVALID_ARGUMENT;
    };
    phone.on_call(|handle| handle.answer(CallId(call), video))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ws_call_decline(phone_ptr: *mut WsPhone, call: WsCallId) -> WsStatus {
    let Some(phone) = (unsafe { phone(phone_ptr) }) else {
        return WS_ERR_INVALID_ARGUMENT;
    };
    phone.on_call(|handle| handle.decline(CallId(call)))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ws_call_hang_up(phone_ptr: *mut WsPhone, call: WsCallId) -> WsStatus {
    let Some(phone) = (unsafe { phone(phone_ptr) }) else {
        return WS_ERR_INVALID_ARGUMENT;
    };
    phone.on_call(|handle| handle.hang_up(CallId(call)))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ws_call_hold(phone_ptr: *mut WsPhone, call: WsCallId) -> WsStatus {
    let Some(phone) = (unsafe { phone(phone_ptr) }) else {
        return WS_ERR_INVALID_ARGUMENT;
    };
    // The SIP hold of a bridged phone follows its leg: set alone, the Bridge would undo it.
    match &phone.bridge {
        Some(Membership { hub, leg }) => hub.hold_call(*leg, CallId(call)),
        None => phone.on_call(|handle| handle.hold(CallId(call))),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ws_call_resume(phone_ptr: *mut WsPhone, call: WsCallId) -> WsStatus {
    let Some(phone) = (unsafe { phone(phone_ptr) }) else {
        return WS_ERR_INVALID_ARGUMENT;
    };
    match &phone.bridge {
        Some(Membership { hub, leg }) => hub.resume_call(*leg, CallId(call)),
        None => phone.on_call(|handle| handle.resume(CallId(call))),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ws_call_send_dtmf(
    phone_ptr: *mut WsPhone,
    call: WsCallId,
    digits: *const c_char,
) -> WsStatus {
    let (Some(phone), Some(digits)) = (unsafe { (phone(phone_ptr), text(digits)) }) else {
        return WS_ERR_INVALID_ARGUMENT;
    };
    phone.on_call(|handle| handle.dtmf(CallId(call), &digits))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ws_phone_send_message(
    phone_ptr: *mut WsPhone,
    target: *const c_char,
    content_type: *const c_char,
    body: *const u8,
    body_len: usize,
    out_message_id: *mut u64,
) -> WsStatus {
    if out_message_id.is_null() {
        return WS_ERR_INVALID_ARGUMENT;
    }
    unsafe { *out_message_id = 0 };
    let (Some(phone), Some(target), Some(content_type)) =
        (unsafe { (phone(phone_ptr), text(target), text(content_type)) })
    else {
        return WS_ERR_INVALID_ARGUMENT;
    };
    if body.is_null() || body_len == 0 {
        return WS_ERR_INVALID_ARGUMENT;
    }
    let body = unsafe { std::slice::from_raw_parts(body, body_len) };
    let handle = match &locked(&phone.inner).link {
        Link::Running(handle) => handle.clone(),
        Link::Starting => return WS_ERR_NOT_REGISTERED,
        Link::Gone => return WS_ERR_STOPPED,
    };
    match handle.send_message(&target, &content_type, body) {
        Ok(id) => {
            unsafe { *out_message_id = id.0 };
            WS_OK
        }
        Err(error) => status_of(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The save waits on a worker of the phone's runtime for the task that tells it, which is
    /// woken from that same worker: that worker must not keep the task from running.
    #[test]
    fn a_save_waited_for_on_a_worker_is_told_by_the_task_it_woke() {
        for _ in 0..20 {
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .unwrap();
            let (saves, mut requests) = tokio_mpsc::unbounded_channel::<SaveRequest>();
            runtime.spawn(async move {
                while let Some(request) = requests.recv().await {
                    let _ = request.done.send(());
                }
            });
            let (returned, returns) = std_mpsc::channel();
            runtime.spawn(async move {
                // The telling task is parked by now.
                tokio::time::sleep(Duration::from_millis(20)).await;
                wait_for_save(&saves, vec![1]);
                let _ = returned.send(());
            });
            let returned = returns.recv_timeout(Duration::from_secs(5));
            // A save that never returns would keep the runtime from dropping.
            runtime.shutdown_background();
            assert!(returned.is_ok(), "the save waited for ever");
        }
    }

    #[test]
    fn port_zero_is_the_sip_default_of_the_transport() {
        assert_eq!(port_or_default(0, Transport::Udp), 5060);
        assert_eq!(port_or_default(0, Transport::Tcp), 5060);
        assert_eq!(port_or_default(0, Transport::Tls), 5061);
        assert_eq!(port_or_default(5071, Transport::Tls), 5071);
    }

    /// Without the `tls` feature a TLS phone says why it cannot register.
    #[cfg(not(feature = "tls"))]
    #[test]
    fn a_tls_phone_in_a_build_without_the_tls_feature_fails_the_registration_with_the_reason() {
        unsafe extern "C" fn on_event(context: *mut c_void, event: *const WsEvent) {
            let reasons = unsafe { &*(context as *const Mutex<Vec<String>>) };
            let registration = unsafe { &*(*event).registration };
            if unsafe { (*event).kind } == WS_EVENT_REGISTRATION
                && registration.state == WS_REG_FAILED
            {
                let reason = unsafe { CStr::from_ptr(registration.reason) };
                locked(reasons).push(reason.to_str().unwrap().to_string());
            }
        }
        let reasons: Mutex<Vec<String>> = Mutex::default();
        let (user, password, domain) = (c"1001", c"secret", c"127.0.0.1");
        let config = WsPhoneConfig {
            struct_size: size_of::<WsPhoneConfig>() as u32,
            transport: WS_TRANSPORT_TLS,
            user: user.as_ptr(),
            password: password.as_ptr(),
            domain: domain.as_ptr(),
            port: 5061,
            reserved: 0,
            playback_rate: 0,
            outbound_proxy: std::ptr::null(),
            ca_file: std::ptr::null(),
            bridge: std::ptr::null_mut(),
            tone_hz: 0,
            message_types: std::ptr::null(),
            e2e_key: std::ptr::null(),
            e2e_state: std::ptr::null(),
            e2e_state_len: 0,
            media_encryption: 0,
            key_exchange: 0,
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
            context: &reasons as *const _ as *mut c_void,
            on_event: Some(on_event),
            on_audio: None,
            on_video: None,
        };
        let mut phone = std::ptr::null_mut();
        assert_eq!(
            unsafe { crate::ws_phone_start(&config, &callbacks, &mut phone) },
            WS_OK
        );
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while locked(&reasons).is_empty() && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(unsafe { crate::ws_phone_stop(phone) }, WS_OK);
        assert_eq!(
            *locked(&reasons),
            ["cannot reach the server: no TLS provider in this build"]
        );
    }
}
