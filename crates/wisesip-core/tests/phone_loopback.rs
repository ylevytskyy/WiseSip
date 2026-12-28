//! Two or three `Phone`s over real loopback sockets, with an in-test registrar that is also a
//! proxy: the phones register once and then call each other on command, with audio and
//! pictures pushed into their feeds and read from their taps. Nothing here touches the call
//! loops except through `Phone`.

use std::{
    collections::{HashMap, HashSet},
    net::SocketAddr,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::{net::UdpSocket, sync::mpsc, task::JoinHandle};
use wisesip_core::{
    Account, AudioFeed, AudioInput, AudioTap, CallEnd, CallId, CallState, Client, CommandError,
    Driver, Phone, PhoneConfig, PhoneEvent, PhoneHandle, PhoneMedia, PhoneState, Transport,
    UdpTransport, VideoFeed, VideoInput, VideoTap,
};
use wisesip_sip::{Method, Request, Response, SipMessage, parse, timers::Timers};
use wisesip_video::{Camera, Frame, read_counter};

const LOOPBACK: &str = "127.0.0.1:0";
/// How long a test waits for something it has told a phone to do.
const WAIT: Duration = Duration::from_secs(10);

fn fast_timers() -> Timers {
    Timers {
        t1: Duration::from_millis(20),
        t2: Duration::from_millis(80),
        t4: Duration::from_millis(40),
    }
}

// ---- the registrar and proxy ---------------------------------------------------------------

type Phones = Arc<Mutex<HashSet<SocketAddr>>>;

struct Proxy {
    addr: SocketAddr,
    /// The phones started for it, by their addresses. It hears no other: ports are used again, and
    /// a phone of another test that is still leaving may write to this one.
    phones: Phones,
    /// While set, the proxy passes nothing on: the far end has vanished.
    deaf: Arc<AtomicBool>,
    /// The user whose later REGISTERs the proxy refuses with 403 (set by `refuse_registers_of`).
    refused: Arc<Mutex<Option<String>>>,
}

impl Proxy {
    /// From now on every REGISTER of `user` (a refresh, once it registered) gets a 403.
    fn refuse_registers_of(&self, user: &str) {
        *self.refused.lock().unwrap() = Some(user.to_string());
    }
}

/// The user part of a `sip:user@host` URI.
fn user_of(uri: &str) -> &str {
    let rest = uri.split_once(':').map_or(uri, |(_, rest)| rest);
    rest.split('@').next().unwrap_or(rest)
}

/// A registrar that is also a proxy: it answers REGISTER itself (or refuses it with 403 when
/// `refuse` is set), sends each request to the user its Request-URI names, and each response to
/// the address in its top Via, which is whoever sent the request.
async fn proxy(refuse: bool) -> Proxy {
    proxy_granting(refuse, None).await
}

/// [`proxy`], granting `expires` seconds to every registration when it is given (else what the
/// phone asks for, at most 300).
async fn proxy_granting(refuse: bool, expires: Option<u32>) -> Proxy {
    let sock = UdpSocket::bind(LOOPBACK).await.unwrap();
    let addr = sock.local_addr().unwrap();
    let deaf = Arc::new(AtomicBool::new(false));
    let is_deaf = deaf.clone();
    let phones = Phones::default();
    let known = phones.clone();
    let refused: Arc<Mutex<Option<String>>> = Arc::default();
    let refused_users = refused.clone();
    tokio::spawn(async move {
        let mut users: HashMap<String, SocketAddr> = HashMap::new();
        let mut buf = vec![0u8; 65535];
        loop {
            let (n, from) = sock.recv_from(&mut buf).await.unwrap();
            if is_deaf.load(Ordering::SeqCst) || !known.lock().unwrap().contains(&from) {
                continue;
            }
            let Ok(message) = parse(&buf[..n]) else {
                continue;
            };
            match message {
                SipMessage::Request(req) if req.method == Method::Register => {
                    let to = req.headers.to().unwrap();
                    let user = user_of(to.uri.as_str()).to_string();
                    let refused_now =
                        refused_users.lock().unwrap().as_deref() == Some(user.as_str());
                    if refuse || refused_now {
                        let no = Response::for_request(&req, 403, "Forbidden");
                        sock.send_to(&SipMessage::Response(no).to_bytes(), from)
                            .await
                            .unwrap();
                        continue;
                    }
                    users.insert(user, from);
                    let mut ok = Response::for_request(&req, 200, "OK");
                    let asked = req.headers.get("Expires").unwrap_or("300");
                    match expires {
                        Some(seconds) => ok.headers.push("Expires", seconds.to_string()),
                        None => ok.headers.push("Expires", asked.min("300")),
                    }
                    sock.send_to(&SipMessage::Response(ok).to_bytes(), from)
                        .await
                        .unwrap();
                }
                SipMessage::Request(req) => {
                    if let Some(to) = users.get(user_of(req.uri.as_str())) {
                        sock.send_to(&buf[..n], to).await.unwrap();
                    } else if req.method == Method::Invite {
                        let no = Response::for_request(&req, 404, "Not Found");
                        sock.send_to(&SipMessage::Response(no).to_bytes(), from)
                            .await
                            .unwrap();
                    }
                }
                SipMessage::Response(response) => {
                    let via = &response.headers.via().unwrap()[0];
                    let to: SocketAddr = format!("{}:{}", via.host, via.port.unwrap_or(5060))
                        .parse()
                        .unwrap();
                    sock.send_to(&buf[..n], to).await.unwrap();
                }
            }
        }
    });
    Proxy {
        addr,
        phones,
        deaf,
        refused,
    }
}

// ---- a phone and what its test sees of it --------------------------------------------------

struct Side {
    phone: PhoneHandle,
    events: mpsc::UnboundedReceiver<PhoneEvent>,
    /// Every event taken so far, in order.
    log: Vec<PhoneEvent>,
    audio: AudioFeed,
    video: VideoFeed,
    /// Every sample the audio tap was given.
    heard: Arc<Mutex<Vec<i16>>>,
    /// The counter read from every picture the video tap was given.
    seen: Arc<Mutex<Vec<Option<u32>>>>,
}

/// Start a phone for `user` and wait until it is registered.
async fn side(user: &str, password: &str, proxy: &Proxy) -> Side {
    let mut side = unregistered(user, password, proxy).await;
    side.until(|e| matches!(e, PhoneEvent::Registered { .. }))
        .await;
    side
}

/// [`side`] for a call that carries pictures, with SIP's own timers. An answer to a re-INVITE waits
/// for the video to stop or start, which takes as long as the machine needs for a picture; with
/// the T1 of [`fast_timers`] the other phone gives up on it (64*T1) after 1.28 s instead of 32 s.
async fn media_side(user: &str, password: &str, proxy: &Proxy) -> Side {
    let mut side = unregistered_with(user, password, proxy, Timers::default()).await;
    side.until(|e| matches!(e, PhoneEvent::Registered { .. }))
        .await;
    side
}

async fn unregistered(user: &str, password: &str, proxy: &Proxy) -> Side {
    unregistered_with(user, password, proxy, fast_timers()).await
}

async fn unregistered_with(user: &str, password: &str, proxy: &Proxy, timers: Timers) -> Side {
    unregistered_answering(
        user,
        password,
        proxy,
        timers,
        wisesip_core::DEFAULT_ANSWER_TIMEOUT,
    )
    .await
}

/// [`unregistered_with`], giving a call up (as unanswered) after `answer_timeout`.
async fn unregistered_answering(
    user: &str,
    password: &str,
    proxy: &Proxy,
    timers: Timers,
    answer_timeout: Duration,
) -> Side {
    let t = UdpTransport::bind(LOOPBACK.parse().unwrap()).await.unwrap();
    let phone_addr = t.local_addr().unwrap();
    proxy.phones.lock().unwrap().insert(phone_addr);
    let client = Client::new(Driver::start_with_timers(t, timers));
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
                outbound_proxy: None,
                user: user.into(),
                password: password.into(),
                domain: "127.0.0.1".into(),
                port: proxy.addr.port(),
                transport: Transport::Udp,
            },
            media_timeout: wisesip_core::DEFAULT_MEDIA_TIMEOUT,
            answer_timeout,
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
    }
}

impl Side {
    /// Take events until one satisfies `done`, and return it.
    async fn until(&mut self, done: impl Fn(&PhoneEvent) -> bool) -> PhoneEvent {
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

    /// Samples at the tap within 150 of `level`.
    fn heard_near(&self, level: i16) -> usize {
        let heard = self.heard.lock().unwrap();
        heard
            .iter()
            .filter(|s| (i32::from(**s) - i32::from(level)).abs() < 150)
            .count()
    }

    fn pictures(&self) -> usize {
        self.seen.lock().unwrap().len()
    }

    /// The counters read from the pictures at the tap.
    fn counters(&self) -> Vec<u32> {
        self.seen
            .lock()
            .unwrap()
            .iter()
            .flatten()
            .copied()
            .collect()
    }

    /// The highest counter read from a picture at the tap.
    fn newest_counter(&self) -> Option<u32> {
        self.seen.lock().unwrap().iter().flatten().max().copied()
    }

    /// What the events taken so far make of a new phone's state.
    fn replayed(&self) -> PhoneState {
        let mut state = PhoneState::new();
        self.log.iter().for_each(|e| state.apply(e));
        state
    }

    /// The events of calls (not of the registration), in order.
    fn call_events(&self) -> Vec<&PhoneEvent> {
        self.log.iter().filter(|e| call_of(e).is_some()).collect()
    }

    /// Stop the phone, read events until `Stopped` (it may be in the log already), then check
    /// that the channel is closed after it and that the call invariant holds.
    async fn finish(mut self) {
        self.phone.stop();
        if !self.log.iter().any(|e| matches!(e, PhoneEvent::Stopped)) {
            self.until(|e| matches!(e, PhoneEvent::Stopped)).await;
        }
        let after = tokio::time::timeout(WAIT, self.events.recv()).await;
        assert!(
            matches!(after, Ok(None)),
            "something came after Stopped: {after:?}; saw {:?}",
            self.log
        );
        assert_call_invariant(&self.log);
    }

    /// The last events of the log are `Ended` with `end`, `RegistrationLost`, `Stopped`.
    fn assert_lost_in_call(&self, end: CallEnd) {
        let n = self.log.len();
        assert!(n >= 3, "too few events: {:?}", self.log);
        assert!(
            matches!(&self.log[n - 3], PhoneEvent::Ended { end: e, .. } if *e == end)
                && matches!(self.log[n - 2], PhoneEvent::RegistrationLost { .. })
                && matches!(self.log[n - 1], PhoneEvent::Stopped),
            "expected Ended {{ end: {end:?} }}, RegistrationLost, Stopped at the end; saw {:?}",
            self.log
        );
    }

    fn registrations(&self) -> usize {
        self.log
            .iter()
            .filter(|e| matches!(e, PhoneEvent::Registered { .. }))
            .count()
    }
}

/// The call an event is about; `None` for the registration's and the phone's.
fn call_of(event: &PhoneEvent) -> Option<CallId> {
    match event {
        PhoneEvent::Calling { call, .. }
        | PhoneEvent::Ringing { call }
        | PhoneEvent::Incoming { call, .. }
        | PhoneEvent::Answered { call, .. }
        | PhoneEvent::Held { call }
        | PhoneEvent::Resumed { call }
        | PhoneEvent::RemoteHold { call }
        | PhoneEvent::RemoteResume { call }
        | PhoneEvent::HoldFailed { call, .. }
        | PhoneEvent::IceInterrupted { call, .. }
        | PhoneEvent::IceFailed { call, .. }
        | PhoneEvent::IceRestored { call, .. }
        | PhoneEvent::Ended { call, .. } => Some(*call),
        PhoneEvent::Registered { .. }
        | PhoneEvent::RegistrationFailed { .. }
        | PhoneEvent::RegistrationLost { .. }
        | PhoneEvent::MessageReceived { .. }
        | PhoneEvent::MessageSent { .. }
        | PhoneEvent::MessageFailed { .. }
        | PhoneEvent::Stopped => None,
    }
}

/// Every id that appears has exactly one `Ended`, nothing follows it for that id, and nothing
/// follows `Stopped`.
fn assert_call_invariant(log: &[PhoneEvent]) {
    let mut ended: Vec<CallId> = Vec::new();
    let mut stopped = false;
    for event in log {
        assert!(!stopped, "an event after Stopped: {event:?}; saw {log:?}");
        if let Some(call) = call_of(event) {
            assert!(
                !ended.contains(&call),
                "an event for {call:?} after its Ended: {event:?}; saw {log:?}"
            );
            if matches!(event, PhoneEvent::Ended { .. }) {
                ended.push(call);
            }
        }
        stopped |= matches!(event, PhoneEvent::Stopped);
    }
    let mut ids: Vec<CallId> = log.iter().filter_map(call_of).collect();
    ids.dedup();
    for id in ids {
        assert!(ended.contains(&id), "{id:?} never ended; saw {log:?}");
    }
}

/// Wait until `condition` holds, for at most `WAIT`.
async fn wait_for(what: &str, condition: impl Fn() -> bool) {
    let deadline = tokio::time::Instant::now() + WAIT;
    while !condition() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for {what}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// A microphone and a camera: every 20 ms a frame of `level`, and at 15 per second the
/// synthetic picture numbered from `first`. Stops when dropped.
struct Pump(Vec<JoinHandle<()>>);

impl Drop for Pump {
    fn drop(&mut self) {
        self.0.iter().for_each(JoinHandle::abort);
    }
}

fn pump(side: &Side, level: i16, first: u32) -> Pump {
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

/// The id of the call an `Incoming` event announces.
fn incoming_id(event: PhoneEvent) -> CallId {
    let PhoneEvent::Incoming { call, .. } = event else {
        panic!("not an Incoming: {event:?}");
    };
    call
}

/// A calls B (`1002`) with video and B answers with video; both are in the call when this
/// returns, with the ids A and B give it.
async fn video_call(a: &mut Side, b: &mut Side) -> (CallId, CallId) {
    let a_call = a.phone.dial("1002", true).unwrap();
    let b_call = incoming_id(b.until(|e| matches!(e, PhoneEvent::Incoming { .. })).await);
    b.phone.answer(b_call, true).unwrap();
    a.until(|e| matches!(e, PhoneEvent::Answered { .. })).await;
    b.until(|e| matches!(e, PhoneEvent::Answered { .. })).await;
    (a_call, b_call)
}

// ---- (a) the whole call ----------------------------------------------------------------------

#[tokio::test]
async fn a_video_call_carries_pushed_audio_and_pictures_both_ways_stops_on_hold_restarts_on_resume_delivers_digits_and_ends_on_hang_up()
 {
    let proxy = proxy(false).await;
    let mut a = media_side("1001", "secret", &proxy).await;
    let mut b = media_side("1002", "secret", &proxy).await;
    // A speaks at +1000 and shows pictures numbered from 5000; B at -2000 and from 9000.
    let _a_out = pump(&a, 1000, 5000);
    let _b_out = pump(&b, -2000, 9000);

    let a_call = a.phone.dial("1002", true).unwrap();
    let calling = a.until(|e| matches!(e, PhoneEvent::Calling { .. })).await;
    assert!(
        matches!(&calling, PhoneEvent::Calling { call, target, video: true, .. }
            if *call == a_call && target == "1002"),
        "{calling:?}"
    );
    a.until(|e| matches!(e, PhoneEvent::Ringing { .. })).await;
    let PhoneEvent::Incoming {
        call: b_call,
        from,
        video,
        ..
    } = b.until(|e| matches!(e, PhoneEvent::Incoming { .. })).await
    else {
        unreachable!()
    };
    assert!(from.contains("1001"), "{from}");
    assert!(video, "the offer has video");
    // The call rings until B says so.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(
        !b.log
            .iter()
            .any(|e| matches!(e, PhoneEvent::Answered { .. })),
        "answered by itself"
    );
    b.phone.answer(b_call, true).unwrap();
    assert_eq!(
        a.until(|e| matches!(e, PhoneEvent::Answered { .. })).await,
        PhoneEvent::Answered {
            call: a_call,
            video: true
        }
    );
    assert_eq!(
        b.until(|e| matches!(e, PhoneEvent::Answered { .. })).await,
        PhoneEvent::Answered {
            call: b_call,
            video: true
        }
    );

    // What each side pushed arrives at the other, and not at itself.
    wait_for("A's audio and pictures at B, and B's at A", || {
        b.heard_near(1000) >= 800
            && a.heard_near(-2000) >= 800
            && b.newest_counter() >= Some(5000)
            && a.newest_counter() >= Some(9000)
    })
    .await;
    assert_eq!(a.heard_near(1000), 0, "A heard its own voice");
    assert_eq!(b.heard_near(-2000), 0, "B heard its own voice");
    assert!(
        a.counters().iter().all(|c| *c >= 9000),
        "A saw its own pictures"
    );
    assert!(
        b.counters().iter().all(|c| (5000..9000).contains(c)),
        "B saw pictures that A did not send"
    );

    let snapshot = a.phone.snapshot(a_call).await.expect("A is in a call");
    assert!(snapshot.audio.received > 0, "{snapshot:?}");
    assert!(
        snapshot.video.is_some_and(|v| v.frames_decoded > 0),
        "{snapshot:?}"
    );
    assert!(!snapshot.held && !snapshot.remote_held, "{snapshot:?}");

    // Hold stops audio and pictures both ways.
    a.phone.hold(a_call).unwrap();
    a.until(|e| matches!(e, PhoneEvent::Held { .. })).await;
    b.until(|e| matches!(e, PhoneEvent::RemoteHold { .. }))
        .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let held_at = (
        a.heard_near(-2000),
        b.heard_near(1000),
        a.pictures(),
        b.pictures(),
    );
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert_eq!(
        held_at,
        (
            a.heard_near(-2000),
            b.heard_near(1000),
            a.pictures(),
            b.pictures()
        ),
        "media flowed while held"
    );
    assert!(a.phone.snapshot(a_call).await.is_ok_and(|s| s.held));

    // Resume restarts them.
    a.phone.resume(a_call).unwrap();
    a.until(|e| matches!(e, PhoneEvent::Resumed { .. })).await;
    b.until(|e| matches!(e, PhoneEvent::RemoteResume { .. }))
        .await;
    wait_for("audio and pictures after the resume", || {
        a.heard_near(-2000) >= held_at.0 + 800
            && b.heard_near(1000) >= held_at.1 + 800
            && a.pictures() >= held_at.2 + 3
            && b.pictures() >= held_at.3 + 3
    })
    .await;

    // Digits, then A hangs up.
    a.phone.dtmf(a_call, "123#").unwrap();
    // The digits and the gaps after them take 60 packets of the stream, however long those take to
    // go out, and arrive before the sound that follows them.
    let sent = a.phone.snapshot(a_call).await.unwrap().audio_rtp_sent;
    let deadline = tokio::time::Instant::now() + WAIT;
    while a.phone.snapshot(a_call).await.unwrap().audio_rtp_sent < sent + 60 {
        assert!(tokio::time::Instant::now() < deadline, "A's sound stopped");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let heard = b.heard_near(1000);
    wait_for("A's sound after the digits", || {
        b.heard_near(1000) >= heard + 1600
    })
    .await;
    a.phone.hang_up(a_call).unwrap();
    let PhoneEvent::Ended {
        end,
        report: Some(report),
        ..
    } = a.until(|e| matches!(e, PhoneEvent::Ended { .. })).await
    else {
        unreachable!()
    };
    assert_eq!(end, CallEnd::LocalHangup);
    assert_eq!(report.dtmf_sent, "123#");
    assert_eq!((report.holds, report.remote_holds), (1, 0), "{report:?}");
    assert_eq!(report.hold_rtp_sent, 0, "{report:?}");
    let PhoneEvent::Ended {
        end,
        report: Some(report),
        ..
    } = b.until(|e| matches!(e, PhoneEvent::Ended { .. })).await
    else {
        unreachable!()
    };
    assert_eq!(end, CallEnd::RemoteHangup);
    assert_eq!(report.dtmf_received, "123#");
    assert_eq!((report.holds, report.remote_holds), (0, 1), "{report:?}");
    assert_eq!(report.remote_hold_rtp_sent, 0, "{report:?}");
    assert!(report.video.is_some(), "{report:?}");
    // No call any more: nothing to count.
    assert_eq!(
        a.phone.snapshot(a_call).await.unwrap_err(),
        CommandError::NoSuchCall
    );
    a.finish().await;
    b.finish().await;
}

// ---- (b) reject, (c) cancel, (d) busy ---------------------------------------------------------

#[tokio::test]
async fn a_call_that_the_callee_rejects_fails_for_the_caller_with_603() {
    let proxy = proxy(false).await;
    let mut a = side("1001", "secret", &proxy).await;
    let mut b = side("1002", "secret", &proxy).await;

    a.phone.dial("1002", false).unwrap();
    let PhoneEvent::Incoming { call, video, .. } =
        b.until(|e| matches!(e, PhoneEvent::Incoming { .. })).await
    else {
        unreachable!()
    };
    assert!(!video, "an audio-only offer");
    b.phone.decline(call).unwrap();
    let PhoneEvent::Ended {
        end,
        status,
        reason,
        ..
    } = a.until(|e| matches!(e, PhoneEvent::Ended { .. })).await
    else {
        unreachable!()
    };
    assert_eq!((end, status), (CallEnd::Declined, Some(603)), "{reason}");
    assert!(
        !a.log
            .iter()
            .any(|e| matches!(e, PhoneEvent::Answered { .. })),
        "{:?}",
        a.log
    );
    a.finish().await;
    b.finish().await;
}

#[tokio::test]
async fn a_hang_up_while_a_call_rings_declines_it_for_the_caller() {
    let proxy = proxy(false).await;
    let mut a = side("1001", "secret", &proxy).await;
    let mut b = side("1002", "secret", &proxy).await;

    a.phone.dial("1002", false).unwrap();
    let call = incoming_id(b.until(|e| matches!(e, PhoneEvent::Incoming { .. })).await);
    b.phone.hang_up(call).unwrap();
    let PhoneEvent::Ended { end, status, .. } =
        a.until(|e| matches!(e, PhoneEvent::Ended { .. })).await
    else {
        unreachable!()
    };
    assert_eq!((end, status), (CallEnd::Declined, Some(603)));
    a.finish().await;
    b.finish().await;
}

#[tokio::test]
async fn a_hang_up_while_the_call_rings_out_cancels_it_and_the_callee_sees_cancelled() {
    let proxy = proxy(false).await;
    let mut a = side("1001", "secret", &proxy).await;
    let mut b = side("1002", "secret", &proxy).await;

    let a_call = a.phone.dial("1002", true).unwrap();
    a.until(|e| matches!(e, PhoneEvent::Ringing { .. })).await;
    let b_call = incoming_id(b.until(|e| matches!(e, PhoneEvent::Incoming { .. })).await);
    a.phone.hang_up(a_call).unwrap();
    let PhoneEvent::Ended { call, end, .. } =
        b.until(|e| matches!(e, PhoneEvent::Ended { .. })).await
    else {
        unreachable!()
    };
    assert_eq!((call, end), (b_call, CallEnd::Missed));
    let PhoneEvent::Ended {
        call, end, status, ..
    } = a.until(|e| matches!(e, PhoneEvent::Ended { .. })).await
    else {
        unreachable!()
    };
    assert_eq!((call, end, status), (a_call, CallEnd::Cancelled, None));
    a.finish().await;
    b.finish().await;
}

#[tokio::test]
async fn a_second_caller_gets_486_while_the_callee_is_in_a_call_and_that_call_goes_on() {
    let proxy = proxy(false).await;
    let a = side("1001", "secret", &proxy).await;
    let mut b = side("1002", "secret", &proxy).await;
    let mut c = side("1003", "secret", &proxy).await;
    let a_call = a.phone.dial("1002", false).unwrap();
    let b_call = incoming_id(b.until(|e| matches!(e, PhoneEvent::Incoming { .. })).await);
    b.phone.answer(b_call, false).unwrap();
    b.until(|e| matches!(e, PhoneEvent::Answered { .. })).await;

    c.phone.dial("1002", false).unwrap();
    let PhoneEvent::Ended { end, status, .. } =
        c.until(|e| matches!(e, PhoneEvent::Ended { .. })).await
    else {
        unreachable!()
    };
    assert_eq!((end, status), (CallEnd::Busy, Some(486)));
    assert!(
        !b.log.iter().any(|e| matches!(
            e,
            PhoneEvent::Incoming { from, .. } if from.contains("1003")
        )),
        "the second call rang: {:?}",
        b.log
    );
    assert!(a.phone.snapshot(a_call).await.is_ok(), "the call went on");
    a.finish().await;
    b.finish().await;
    c.finish().await;
}

// ---- (e) the other direction on the same registrations -----------------------------------------

#[tokio::test]
async fn after_a_call_ends_the_same_phones_call_again_the_other_way_without_registering_again() {
    let proxy = proxy(false).await;
    let mut a = media_side("1001", "secret", &proxy).await;
    let mut b = media_side("1002", "secret", &proxy).await;
    let _a_out = pump(&a, 1000, 5000);
    let _b_out = pump(&b, -2000, 9000);

    let (first, _) = video_call(&mut a, &mut b).await;
    a.phone.hang_up(first).unwrap();
    a.until(|e| matches!(e, PhoneEvent::Ended { .. })).await;
    b.until(|e| matches!(e, PhoneEvent::Ended { .. })).await;
    let (heard_a, heard_b) = (a.heard_near(-2000), b.heard_near(1000));

    let b_call = b.phone.dial("1001", true).unwrap();
    let a_call = incoming_id(
        a.until(|e| matches!(e, PhoneEvent::Incoming { video: true, .. }))
            .await,
    );
    a.phone.answer(a_call, true).unwrap();
    assert_eq!(
        a.until(|e| matches!(e, PhoneEvent::Answered { .. })).await,
        PhoneEvent::Answered {
            call: a_call,
            video: true
        }
    );
    assert_eq!(
        b.until(|e| matches!(e, PhoneEvent::Answered { .. })).await,
        PhoneEvent::Answered {
            call: b_call,
            video: true
        }
    );
    wait_for("media in the second call", || {
        a.heard_near(-2000) >= heard_a + 800 && b.heard_near(1000) >= heard_b + 800
    })
    .await;
    // The callee ends this one.
    a.phone.hang_up(a_call).unwrap();
    let PhoneEvent::Ended { end, .. } = a.until(|e| matches!(e, PhoneEvent::Ended { .. })).await
    else {
        unreachable!()
    };
    assert_eq!(end, CallEnd::LocalHangup);
    let PhoneEvent::Ended { end, .. } = b.until(|e| matches!(e, PhoneEvent::Ended { .. })).await
    else {
        unreachable!()
    };
    assert_eq!(end, CallEnd::RemoteHangup);
    assert_eq!((a.registrations(), b.registrations()), (1, 1));
    a.finish().await;
    b.finish().await;
}

// ---- (f) a registration that is refused ------------------------------------------------------------

#[tokio::test]
async fn a_registrar_that_refuses_the_credentials_gives_registration_failed_then_stopped_and_nothing_after()
 {
    let proxy = proxy(true).await;
    let mut a = unregistered("1001", "wrong", &proxy).await;
    a.until(|e| matches!(e, PhoneEvent::Stopped)).await;
    assert!(
        matches!(a.log.as_slice(), [PhoneEvent::RegistrationFailed { status: Some(403), reason }, PhoneEvent::Stopped] if !reason.is_empty()),
        "{:?}",
        a.log
    );
    let after = tokio::time::timeout(WAIT, a.events.recv()).await;
    assert!(matches!(after, Ok(None)), "{after:?}");
    a.finish().await;
}

// ---- the rest of the handle -----------------------------------------------------------------------

/// With the timers of RFC 3261 a BYE that nobody answers is given up only after 32 s. A person
/// who hangs up, on either side of the call, is not kept waiting for that.
#[tokio::test]
async fn a_hang_up_when_the_far_end_has_vanished_ends_the_call_within_seconds_for_caller_and_callee()
 {
    for caller_hangs_up in [true, false] {
        let proxy = proxy(false).await;
        let mut a = unregistered_with("1001", "secret", &proxy, Timers::default()).await;
        let mut b = unregistered_with("1002", "secret", &proxy, Timers::default()).await;
        a.until(|e| matches!(e, PhoneEvent::Registered { .. }))
            .await;
        b.until(|e| matches!(e, PhoneEvent::Registered { .. }))
            .await;
        let a_call = a.phone.dial("1002", false).unwrap();
        let b_call = incoming_id(b.until(|e| matches!(e, PhoneEvent::Incoming { .. })).await);
        b.phone.answer(b_call, false).unwrap();
        a.until(|e| matches!(e, PhoneEvent::Answered { .. })).await;
        b.until(|e| matches!(e, PhoneEvent::Answered { .. })).await;
        tokio::time::sleep(Duration::from_millis(700)).await;

        proxy.deaf.store(true, Ordering::SeqCst);
        let (side, call) = if caller_hangs_up {
            (&mut a, a_call)
        } else {
            (&mut b, b_call)
        };
        let started = tokio::time::Instant::now();
        side.phone.hang_up(call).unwrap();
        let ended = side.until(|e| matches!(e, PhoneEvent::Ended { .. })).await;
        assert!(
            matches!(
                ended,
                PhoneEvent::Ended {
                    end: CallEnd::LocalHangup,
                    ..
                }
            ),
            "{ended:?}"
        );
        assert!(
            started.elapsed() < Duration::from_secs(4),
            "{:?}",
            started.elapsed()
        );
        // And the phone takes commands again at once.
        let started = tokio::time::Instant::now();
        assert_eq!(
            side.phone.snapshot(call).await.unwrap_err(),
            CommandError::NoSuchCall
        );
        assert!(started.elapsed() < Duration::from_secs(1));
        a.finish().await;
        b.finish().await;
    }
}

#[tokio::test]
async fn a_stop_while_the_registrar_is_silent_stops_at_once_without_waiting_for_the_register() {
    // A registrar that never answers: the REGISTER would time out only after 64 x T1.
    let silent = UdpSocket::bind(LOOPBACK).await.unwrap();
    let proxy = Proxy {
        addr: silent.local_addr().unwrap(),
        phones: Phones::default(),
        deaf: Arc::default(),
        refused: Arc::default(),
    };
    let mut a = unregistered("1001", "secret", &proxy).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    // Commands that come while it registers are not kept for later.
    assert_eq!(a.phone.dial("1002", true), Err(CommandError::NotRegistered));
    assert_eq!(
        a.phone.snapshot(CallId(1)).await.unwrap_err(),
        CommandError::NoSuchCall
    );
    let started = tokio::time::Instant::now();
    a.phone.stop();
    a.until(|e| matches!(e, PhoneEvent::Stopped)).await;
    assert!(started.elapsed() < Duration::from_millis(300));
    assert_eq!(a.log, [PhoneEvent::Stopped]);
    a.finish().await;
}

#[tokio::test]
async fn a_snapshot_with_no_call_answers_none_and_a_stop_unregisters_and_ends_with_stopped() {
    let proxy = proxy(false).await;
    let mut a = side("1001", "secret", &proxy).await;
    let started = tokio::time::Instant::now();
    assert_eq!(
        a.phone.snapshot(CallId(1)).await.unwrap_err(),
        CommandError::NoSuchCall
    );
    assert!(started.elapsed() < Duration::from_secs(3));

    a.phone.stop();
    a.until(|e| matches!(e, PhoneEvent::Stopped)).await;
    assert!(matches!(a.log.first(), Some(PhoneEvent::Registered { .. })));
    let after = tokio::time::timeout(WAIT, a.events.recv()).await;
    assert!(matches!(after, Ok(None)), "{after:?}");
    // A stopped phone refuses commands, and says why.
    assert_eq!(a.phone.dial("1002", true), Err(CommandError::Stopped));
    assert_eq!(
        a.phone.snapshot(CallId(1)).await.unwrap_err(),
        CommandError::NoSuchCall
    );
    a.finish().await;
}

#[tokio::test]
async fn a_stop_in_a_call_hangs_it_up_and_both_report_ended_before_the_phone_stops() {
    let proxy = proxy(false).await;
    let mut a = media_side("1001", "secret", &proxy).await;
    let mut b = media_side("1002", "secret", &proxy).await;
    video_call(&mut a, &mut b).await;

    a.phone.stop();
    a.until(|e| matches!(e, PhoneEvent::Stopped)).await;
    let ended = a
        .log
        .iter()
        .position(|e| matches!(e, PhoneEvent::Ended { .. }));
    assert_eq!(ended, Some(a.log.len() - 2), "{:?}", a.log);
    let PhoneEvent::Ended { end, .. } = b.until(|e| matches!(e, PhoneEvent::Ended { .. })).await
    else {
        unreachable!()
    };
    assert_eq!(end, CallEnd::RemoteHangup);
    a.finish().await;
    b.finish().await;
}

#[tokio::test]
async fn dropping_every_handle_stops_the_phone() {
    let proxy = proxy(false).await;
    let a = side("1001", "secret", &proxy).await;
    let Side {
        phone, mut events, ..
    } = a;
    drop(phone);
    let mut log = Vec::new();
    loop {
        let event = tokio::time::timeout(WAIT, events.recv())
            .await
            .expect("the phone stops");
        match event {
            Some(PhoneEvent::Stopped) | None => break,
            Some(event) => log.push(event),
        }
    }
    assert_call_invariant(&log);
}

#[tokio::test]
async fn inputs_set_before_a_call_send_a_tone_and_the_synthetic_camera_instead_of_the_feeds() {
    let proxy = proxy(false).await;
    let mut a = media_side("1001", "secret", &proxy).await;
    let mut b = media_side("1002", "secret", &proxy).await;
    // A's feeds hold something else than what its inputs now say.
    let _a_out = pump(&a, 20_000, 5000);
    a.phone
        .set_inputs(AudioInput::Tone(440), VideoInput::Synthetic);
    b.phone
        .set_inputs(AudioInput::Silence, VideoInput::Synthetic);
    video_call(&mut a, &mut b).await;

    // The tone has an amplitude of 8000 and the feed pushes 20000: that level never reaches B.
    wait_for("the tone and the synthetic pictures at B", || {
        b.heard.lock().unwrap().iter().any(|s| s.abs() > 4000) && b.pictures() >= 5
    })
    .await;
    assert!(
        b.heard.lock().unwrap().iter().all(|s| s.abs() < 12_000),
        "the feed was sent"
    );
    assert!(b.newest_counter() < Some(5000), "{:?}", b.newest_counter());
    // B sends silence and its synthetic camera: A hears nothing loud, and sees pictures.
    wait_for("B's synthetic pictures at A", || a.pictures() >= 5).await;
    assert!(a.heard.lock().unwrap().iter().all(|s| s.abs() < 200));
    a.finish().await;
    b.finish().await;
}

// ---- the call model: ids, state, ends and answers to commands --------------------------------------

#[tokio::test]
async fn every_event_of_a_call_carries_its_id_and_both_sides_see_the_same_call_id_header() {
    let proxy = proxy(false).await;
    let mut a = side("1001", "secret", &proxy).await;
    let mut b = side("1002", "secret", &proxy).await;

    let a1 = a.phone.dial("1002", true).unwrap();
    let b1 = incoming_id(b.until(|e| matches!(e, PhoneEvent::Incoming { .. })).await);
    b.phone.answer(b1, true).unwrap();
    a.until(|e| matches!(e, PhoneEvent::Answered { .. })).await;
    b.until(|e| matches!(e, PhoneEvent::Answered { .. })).await;
    a.phone.hang_up(a1).unwrap();
    a.until(|e| matches!(e, PhoneEvent::Ended { .. })).await;
    b.until(|e| matches!(e, PhoneEvent::Ended { .. })).await;
    assert_eq!((a1, b1), (CallId(1), CallId(1)));
    let sip_ids = |side: &Side| -> Vec<String> {
        side.log
            .iter()
            .filter_map(|e| match e {
                PhoneEvent::Calling { sip_call_id, .. }
                | PhoneEvent::Incoming { sip_call_id, .. } => Some(sip_call_id.clone()),
                _ => None,
            })
            .collect()
    };
    let (a_sip, b_sip) = (sip_ids(&a), sip_ids(&b));
    assert_eq!(a_sip.last(), b_sip.last(), "{a_sip:?} {b_sip:?}");
    let first_sip = a_sip.last().unwrap().clone();
    assert!(first_sip.contains('@'), "{a_sip:?}");

    // The second call between them is the second call of each phone.
    let a2 = a.phone.dial("1002", false).unwrap();
    let b2 = incoming_id(b.until(|e| matches!(e, PhoneEvent::Incoming { .. })).await);
    b.phone.decline(b2).unwrap();
    a.until(|e| matches!(e, PhoneEvent::Ended { call, .. } if *call == a2))
        .await;
    b.until(|e| matches!(e, PhoneEvent::Ended { call, .. } if *call == b2))
        .await;
    assert_eq!((a2, b2), (CallId(2), CallId(2)));
    assert_ne!(sip_ids(&a).last(), Some(&first_sip));

    for (side, ids) in [(&a, [a1, a2]), (&b, [b1, b2])] {
        let events = side.call_events();
        assert!(!events.is_empty());
        for event in events {
            let call = call_of(event).unwrap();
            assert!(ids.contains(&call), "{event:?}");
        }
        // Everything of the first call comes before anything of the second.
        let calls: Vec<CallId> = side.call_events().into_iter().filter_map(call_of).collect();
        assert!(calls.is_sorted(), "{calls:?}");
    }
    a.finish().await;
    b.finish().await;
}

#[tokio::test]
async fn the_state_of_the_phone_is_what_the_events_taken_so_far_make_of_a_new_phone() {
    let proxy = proxy(false).await;
    let mut a = side("1001", "secret", &proxy).await;
    let mut b = side("1002", "secret", &proxy).await;
    assert_eq!(a.phone.state(), a.replayed());
    assert!(a.phone.state().calls.is_empty());

    // Ringing: the call is there on both sides.
    let a_call = a.phone.dial("1002", true).unwrap();
    a.until(|e| matches!(e, PhoneEvent::Ringing { .. })).await;
    let b_call = incoming_id(b.until(|e| matches!(e, PhoneEvent::Incoming { .. })).await);
    let (a_state, b_state) = (a.phone.state(), b.phone.state());
    assert_eq!((&a_state, &b_state), (&a.replayed(), &b.replayed()));
    assert!(!a_state.calls[0].sip_call_id.is_empty());
    assert_eq!(a_state.calls[0].sip_call_id, b_state.calls[0].sip_call_id);

    // Answered.
    b.phone.answer(b_call, true).unwrap();
    a.until(|e| matches!(e, PhoneEvent::Answered { .. })).await;
    b.until(|e| matches!(e, PhoneEvent::Answered { .. })).await;
    assert_eq!(a.phone.state(), a.replayed());
    assert_eq!(b.phone.state(), b.replayed());
    assert!(a.phone.state().calls[0].answered);

    // Held by us, and held by the far end.
    a.phone.hold(a_call).unwrap();
    a.until(|e| matches!(e, PhoneEvent::Held { .. })).await;
    b.until(|e| matches!(e, PhoneEvent::RemoteHold { .. }))
        .await;
    assert_eq!(a.phone.state(), a.replayed());
    assert_eq!(b.phone.state(), b.replayed());
    assert!(a.phone.state().calls[0].held);
    assert!(b.phone.state().calls[0].remote_held);
    a.phone.resume(a_call).unwrap();
    a.until(|e| matches!(e, PhoneEvent::Resumed { .. })).await;
    b.until(|e| matches!(e, PhoneEvent::RemoteResume { .. }))
        .await;
    assert_eq!(a.phone.state(), a.replayed());
    assert_eq!(b.phone.state(), b.replayed());
    assert!(!a.phone.state().calls[0].held);

    // Ended: no call left.
    a.phone.hang_up(a_call).unwrap();
    a.until(|e| matches!(e, PhoneEvent::Ended { .. })).await;
    b.until(|e| matches!(e, PhoneEvent::Ended { .. })).await;
    assert_eq!(a.phone.state(), a.replayed());
    assert_eq!(b.phone.state(), b.replayed());
    assert!(a.phone.state().calls.is_empty() && b.phone.state().calls.is_empty());
    a.finish().await;
    b.finish().await;
}

/// The last event of a call that has ended is its `Ended`.
fn last_call_event(side: &Side) -> &PhoneEvent {
    side.call_events().last().copied().expect("a call event")
}

#[tokio::test]
async fn a_call_ends_as_declined_cancelled_or_not_reached_and_the_other_side_as_local_declined_or_missed()
 {
    let proxy = proxy(false).await;
    let mut a = side("1001", "secret", &proxy).await;
    let mut b = side("1002", "secret", &proxy).await;

    // B declines.
    a.phone.dial("1002", false).unwrap();
    let call = incoming_id(b.until(|e| matches!(e, PhoneEvent::Incoming { .. })).await);
    b.phone.decline(call).unwrap();
    a.until(|e| matches!(e, PhoneEvent::Ended { .. })).await;
    b.until(|e| matches!(e, PhoneEvent::Ended { .. })).await;
    assert!(
        matches!(
            last_call_event(&a),
            PhoneEvent::Ended {
                end: CallEnd::Declined,
                status: Some(603),
                ..
            }
        ),
        "{:?}",
        a.log
    );
    assert!(
        matches!(
            last_call_event(&b),
            PhoneEvent::Ended {
                end: CallEnd::LocalDeclined,
                ..
            }
        ),
        "{:?}",
        b.log
    );

    // A hangs up while B rings.
    let call = a.phone.dial("1002", false).unwrap();
    b.until(|e| matches!(e, PhoneEvent::Incoming { call, .. } if *call == CallId(2)))
        .await;
    a.phone.hang_up(call).unwrap();
    a.until(|e| matches!(e, PhoneEvent::Ended { call, .. } if *call == CallId(2)))
        .await;
    b.until(|e| matches!(e, PhoneEvent::Ended { call, .. } if *call == CallId(2)))
        .await;
    assert!(
        matches!(
            last_call_event(&a),
            PhoneEvent::Ended {
                end: CallEnd::Cancelled,
                ..
            }
        ),
        "{:?}",
        a.log
    );
    assert!(
        matches!(
            last_call_event(&b),
            PhoneEvent::Ended {
                end: CallEnd::Missed,
                ..
            }
        ),
        "{:?}",
        b.log
    );

    // Nobody is registered as 1009: the proxy answers 404.
    a.phone.dial("1009", false).unwrap();
    let ended = a
        .until(|e| matches!(e, PhoneEvent::Ended { call, .. } if *call == CallId(3)))
        .await;
    assert!(
        matches!(&ended, PhoneEvent::Ended { end, .. } if *end != CallEnd::LocalHangup),
        "{ended:?}"
    );
    a.finish().await;
    b.finish().await;
}

#[tokio::test]
async fn commands_that_do_not_fit_are_refused_with_the_reason_and_those_that_fit_are_taken() {
    let proxy = proxy(false).await;
    let mut a = media_side("1001", "secret", &proxy).await;
    let mut b = media_side("1002", "secret", &proxy).await;
    assert_eq!(
        a.phone.answer(CallId(7), true),
        Err(CommandError::NoSuchCall)
    );

    let (a_call, _) = video_call(&mut a, &mut b).await;
    assert_eq!(a.phone.dial("1002", true), Err(CommandError::Busy));
    assert_eq!(a.phone.hold(a_call), Ok(()));
    a.until(|e| matches!(e, PhoneEvent::Held { .. })).await;
    assert_eq!(a.phone.hold(a_call), Err(CommandError::WrongState));
    assert_eq!(
        a.phone.dtmf(a_call, "12x"),
        Err(CommandError::InvalidArgument)
    );
    a.finish().await;
    b.finish().await;
}

// ---- (b) a call always ends: lost registration and stop -----------------------------------

/// Wait at most `within` for the call of `side` to end.
async fn ends_within(side: &mut Side, within: Duration) -> PhoneEvent {
    tokio::time::timeout(
        within,
        side.until(|e| matches!(e, PhoneEvent::Ended { .. })),
    )
    .await
    .unwrap_or_else(|_| panic!("the call did not end within {within:?}; saw {:?}", side.log))
}

#[tokio::test]
async fn a_registration_lost_in_an_answered_call_ends_it_as_registration_lost_and_the_other_side_hangs_up_too()
 {
    let proxy = proxy_granting(false, Some(2)).await;
    let mut a = media_side("1001", "secret", &proxy).await;
    let mut b = media_side("1002", "secret", &proxy).await;
    let _a_media = pump(&a, 1000, 5000);
    let _b_media = pump(&b, -2000, 9000);
    video_call(&mut a, &mut b).await;

    proxy.refuse_registers_of("1002");
    b.until(|e| matches!(e, PhoneEvent::Stopped)).await;
    b.assert_lost_in_call(CallEnd::RegistrationLost);
    ends_within(&mut a, Duration::from_secs(5)).await;
    a.finish().await;
    b.finish().await;
}

#[tokio::test]
async fn a_registration_lost_while_an_incoming_call_rings_ends_it_as_registration_lost_and_the_callers_call_ends()
 {
    let proxy = proxy_granting(false, Some(2)).await;
    let mut a = side("1001", "secret", &proxy).await;
    let mut b = side("1002", "secret", &proxy).await;
    a.phone.dial("1002", true).unwrap();
    b.until(|e| matches!(e, PhoneEvent::Incoming { .. })).await;

    proxy.refuse_registers_of("1002");
    b.until(|e| matches!(e, PhoneEvent::Stopped)).await;
    b.assert_lost_in_call(CallEnd::RegistrationLost);
    ends_within(&mut a, Duration::from_secs(5)).await;
    a.finish().await;
    b.finish().await;
}

#[tokio::test]
async fn a_registration_lost_while_an_outgoing_call_rings_ends_it_as_registration_lost_and_the_callees_call_ends()
 {
    let proxy = proxy_granting(false, Some(2)).await;
    let mut a = side("1001", "secret", &proxy).await;
    let mut b = side("1002", "secret", &proxy).await;
    a.phone.dial("1002", true).unwrap();
    b.until(|e| matches!(e, PhoneEvent::Incoming { .. })).await;
    a.until(|e| matches!(e, PhoneEvent::Ringing { .. })).await;

    proxy.refuse_registers_of("1001");
    a.until(|e| matches!(e, PhoneEvent::Stopped)).await;
    a.assert_lost_in_call(CallEnd::RegistrationLost);
    ends_within(&mut b, Duration::from_secs(5)).await;
    a.finish().await;
    b.finish().await;
}

/// How the (only) call of `side` ended.
fn the_end(side: &Side) -> CallEnd {
    let ends: Vec<CallEnd> = side
        .log
        .iter()
        .filter_map(|e| match e {
            PhoneEvent::Ended { end, .. } => Some(*end),
            _ => None,
        })
        .collect();
    assert_eq!(ends.len(), 1, "expected one Ended; saw {:?}", side.log);
    ends[0]
}

#[tokio::test]
async fn a_stop_in_an_answered_call_ends_it_as_phone_stopped_and_the_other_side_as_remote_hangup() {
    let proxy = proxy(false).await;
    let mut a = media_side("1001", "secret", &proxy).await;
    let mut b = media_side("1002", "secret", &proxy).await;
    let _a_media = pump(&a, 1000, 5000);
    let _b_media = pump(&b, -2000, 9000);
    video_call(&mut a, &mut b).await;

    a.phone.stop();
    a.until(|e| matches!(e, PhoneEvent::Stopped)).await;
    ends_within(&mut b, Duration::from_secs(5)).await;
    assert_eq!(the_end(&a), CallEnd::PhoneStopped);
    assert_eq!(the_end(&b), CallEnd::RemoteHangup);
    a.finish().await;
    b.finish().await;
}

/// Both ends send a BYE at once (RFC 3261 section 15.1.2: each answers the other's, and both
/// calls are over): neither waits for the other's answer to its own until the wait runs out.
#[tokio::test]
async fn a_stop_of_both_phones_of_a_call_at_once_ends_both_calls_at_once() {
    let proxy = proxy(false).await;
    let mut a = media_side("1001", "secret", &proxy).await;
    let mut b = media_side("1002", "secret", &proxy).await;
    let _a_media = pump(&a, 1000, 5000);
    let _b_media = pump(&b, -2000, 9000);
    video_call(&mut a, &mut b).await;

    let began = std::time::Instant::now();
    a.phone.stop();
    b.phone.stop();
    a.until(|e| matches!(e, PhoneEvent::Stopped)).await;
    b.until(|e| matches!(e, PhoneEvent::Stopped)).await;
    let took = began.elapsed();
    assert!(
        took < Duration::from_millis(1000),
        "both phones took {took:?} to stop"
    );
    assert_eq!(the_end(&a), CallEnd::PhoneStopped);
    assert_eq!(the_end(&b), CallEnd::PhoneStopped);
    a.finish().await;
    b.finish().await;
}

#[tokio::test]
async fn a_stop_while_an_incoming_call_rings_ends_it_as_phone_stopped_and_the_callers_call_ends() {
    let proxy = proxy(false).await;
    let mut a = side("1001", "secret", &proxy).await;
    let mut b = side("1002", "secret", &proxy).await;
    a.phone.dial("1002", true).unwrap();
    b.until(|e| matches!(e, PhoneEvent::Incoming { .. })).await;

    b.phone.stop();
    b.until(|e| matches!(e, PhoneEvent::Stopped)).await;
    ends_within(&mut a, Duration::from_secs(5)).await;
    assert_eq!(the_end(&b), CallEnd::PhoneStopped);
    a.finish().await;
    b.finish().await;
}

#[tokio::test]
async fn a_stop_while_an_outgoing_call_rings_out_ends_it_as_phone_stopped_and_the_callee_sees_missed()
 {
    let proxy = proxy(false).await;
    let mut a = side("1001", "secret", &proxy).await;
    let mut b = side("1002", "secret", &proxy).await;
    a.phone.dial("1002", true).unwrap();
    b.until(|e| matches!(e, PhoneEvent::Incoming { .. })).await;
    a.until(|e| matches!(e, PhoneEvent::Ringing { .. })).await;

    a.phone.stop();
    a.until(|e| matches!(e, PhoneEvent::Stopped)).await;
    ends_within(&mut b, Duration::from_secs(5)).await;
    assert_eq!(the_end(&a), CallEnd::PhoneStopped);
    assert_eq!(the_end(&b), CallEnd::Missed);
    a.finish().await;
    b.finish().await;
}

#[tokio::test]
async fn a_dial_while_the_phone_unregisters_is_refused_or_ends_before_stopped_and_leaves_no_call() {
    let proxy = proxy(false).await;
    let mut a = side("1001", "secret", &proxy).await;
    // The registrar says nothing now, so the unregister at the stop waits.
    proxy.deaf.store(true, Ordering::SeqCst);
    a.phone.stop();
    tokio::time::sleep(Duration::from_millis(300)).await;

    let dialled = a.phone.dial("1002", true);
    a.until(|e| matches!(e, PhoneEvent::Stopped)).await;
    if let Ok(id) = dialled {
        let ended = a
            .log
            .iter()
            .position(|e| matches!(e, PhoneEvent::Ended { call, .. } if *call == id));
        assert!(
            ended.is_some_and(|at| at < a.log.len() - 1),
            "the dial that returned {id:?} has no Ended before Stopped; saw {:?}",
            a.log
        );
    }
    assert!(
        a.phone.state().calls.is_empty(),
        "a call is left after Stopped: {:?}",
        a.phone.state()
    );
    a.finish().await;
}

// ---- (c) a call always ends: a change in flight, a dial that comes too late ----------------

/// A call is answered and the proxy goes deaf; the holder sends `hold`, waits 300 ms while that
/// re-INVITE is in flight, and sends `hold` again. The second one is taken by the command check
/// (nothing says `Held` yet) and refused by the task: `HoldFailed` with no status. When the
/// proxy hears again the first hold goes through and the call stays up.
async fn a_second_hold_while_the_first_is_in_flight(caller_holds: bool) {
    let proxy = proxy(false).await;
    let mut a = media_side("1001", "secret", &proxy).await;
    let mut b = media_side("1002", "secret", &proxy).await;
    let (a_call, b_call) = video_call(&mut a, &mut b).await;
    let (holder, call) = if caller_holds {
        (&mut a, a_call)
    } else {
        (&mut b, b_call)
    };

    // The ACK of the answer has passed the proxy by now; a deaf proxy would lose it.
    tokio::time::sleep(Duration::from_millis(300)).await;
    proxy.deaf.store(true, Ordering::SeqCst);
    assert_eq!(holder.phone.hold(call), Ok(()));
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(holder.phone.hold(call), Ok(()));
    let failed = holder
        .until(|e| matches!(e, PhoneEvent::HoldFailed { .. }))
        .await;
    assert_eq!(
        failed,
        PhoneEvent::HoldFailed { call, status: None },
        "saw {:?}",
        holder.log
    );

    proxy.deaf.store(false, Ordering::SeqCst);
    holder.until(|e| matches!(e, PhoneEvent::Held { .. })).await;
    assert!(
        holder
            .phone
            .state()
            .calls
            .iter()
            .any(|c| c.id == call && c.state == wisesip_core::CallState::Active && c.held),
        "{:?}",
        holder.phone.state()
    );
    assert!(
        !holder
            .log
            .iter()
            .any(|e| matches!(e, PhoneEvent::Ended { .. })),
        "{:?}",
        holder.log
    );
    a.finish().await;
    b.finish().await;
}

#[tokio::test]
async fn a_hold_sent_while_the_callers_first_hold_is_in_flight_fails_without_a_status_and_the_first_still_lands()
 {
    a_second_hold_while_the_first_is_in_flight(true).await;
}

#[tokio::test]
async fn a_hold_sent_while_the_callees_first_hold_is_in_flight_fails_without_a_status_and_the_first_still_lands()
 {
    a_second_hold_while_the_first_is_in_flight(false).await;
}

#[tokio::test]
async fn a_dial_that_comes_while_a_call_rings_ends_as_cancelled_and_leaves_the_ringing_call_to_be_answered()
 {
    let proxy = proxy(false).await;
    let mut a = side("1001", "secret", &proxy).await;
    let mut b = side("1002", "secret", &proxy).await;
    let a_call = a.phone.dial("1002", true).unwrap();
    let ringing = incoming_id(b.until(|e| matches!(e, PhoneEvent::Incoming { .. })).await);

    let late = b.phone.dial_unchecked("1001", true);
    assert_ne!(late, ringing);
    let ended = b
        .until(|e| matches!(e, PhoneEvent::Ended { call, .. } if *call == late))
        .await;
    assert!(
        matches!(
            &ended,
            PhoneEvent::Ended { end: CallEnd::Cancelled, reason, .. }
                if reason == "another call came first"
        ),
        "{ended:?}"
    );
    let events = b.call_events();
    let calling = events
        .iter()
        .position(|e| matches!(e, PhoneEvent::Calling { call, .. } if *call == late));
    let ended_at = events
        .iter()
        .position(|e| matches!(e, PhoneEvent::Ended { call, .. } if *call == late));
    assert!(
        calling.is_some() && calling < ended_at,
        "Calling must come before Ended: {events:?}"
    );
    assert!(
        b.phone
            .state()
            .calls
            .iter()
            .any(|c| c.id == ringing && c.state == wisesip_core::CallState::Incoming),
        "{:?}",
        b.phone.state()
    );

    assert_eq!(b.phone.answer(ringing, true), Ok(()));
    a.until(|e| matches!(e, PhoneEvent::Answered { call, .. } if *call == a_call))
        .await;
    b.until(|e| matches!(e, PhoneEvent::Answered { call, .. } if *call == ringing))
        .await;
    assert!(
        b.phone
            .state()
            .calls
            .iter()
            .any(|c| c.id == ringing && c.state == wisesip_core::CallState::Active),
        "{:?}",
        b.phone.state()
    );
    a.finish().await;
    b.finish().await;
}

// ---- (d) a command is for one call and for no other -----------------------------------------

#[tokio::test]
async fn a_hang_up_of_a_late_dials_call_ends_that_call_and_leaves_the_ringing_one_to_be_answered() {
    let proxy = proxy(false).await;
    let mut a = side("1001", "secret", &proxy).await;
    let mut b = side("1002", "secret", &proxy).await;
    let a_call = a.phone.dial("1002", false).unwrap();
    let ringing = incoming_id(b.until(|e| matches!(e, PhoneEvent::Incoming { .. })).await);

    // Call 2 is in B's state until the task has seen its dial; a hang up for it is taken.
    let late = b.phone.dial_unchecked("1001", false);
    assert_ne!(late, ringing);
    let _ = b.phone.hang_up(late);

    let ended = b
        .until(|e| matches!(e, PhoneEvent::Ended { call, .. } if *call == late))
        .await;
    assert!(
        matches!(
            &ended,
            PhoneEvent::Ended {
                end: CallEnd::Cancelled,
                ..
            }
        ),
        "{ended:?}"
    );
    // The hang up was for call 2: the call that rings is not declined.
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(
        b.phone
            .state()
            .calls
            .iter()
            .any(|c| c.id == ringing && c.state == wisesip_core::CallState::Incoming),
        "{:?}; saw {:?}",
        b.phone.state(),
        b.log
    );
    assert_eq!(b.phone.answer(ringing, false), Ok(()));
    a.until(|e| matches!(e, PhoneEvent::Answered { call, .. } if *call == a_call))
        .await;
    b.until(|e| matches!(e, PhoneEvent::Answered { call, .. } if *call == ringing))
        .await;
    assert!(
        b.phone
            .state()
            .calls
            .iter()
            .any(|c| c.id == ringing && c.state == wisesip_core::CallState::Active),
        "{:?}",
        b.phone.state()
    );
    a.finish().await;
    b.finish().await;
}

#[tokio::test]
async fn a_hang_up_for_a_call_that_has_ended_changes_nothing_in_the_call_that_runs_now() {
    let proxy = proxy(false).await;
    let mut a = side("1001", "secret", &proxy).await;
    let mut b = side("1002", "secret", &proxy).await;
    // Call 1: made, answered, ended by A.
    let a_first = a.phone.dial("1002", false).unwrap();
    let b_first = incoming_id(b.until(|e| matches!(e, PhoneEvent::Incoming { .. })).await);
    b.phone.answer(b_first, false).unwrap();
    a.until(|e| matches!(e, PhoneEvent::Answered { .. })).await;
    a.phone.hang_up(a_first).unwrap();
    a.until(|e| matches!(e, PhoneEvent::Ended { call, .. } if *call == a_first))
        .await;
    b.until(|e| matches!(e, PhoneEvent::Ended { call, .. } if *call == b_first))
        .await;
    // Call 2 between them, active.
    let a_call = a.phone.dial("1002", false).unwrap();
    let b_call = incoming_id(b.until(|e| matches!(e, PhoneEvent::Incoming { .. })).await);
    b.phone.answer(b_call, false).unwrap();
    a.until(|e| matches!(e, PhoneEvent::Answered { call, .. } if *call == a_call))
        .await;
    b.until(|e| matches!(e, PhoneEvent::Answered { call, .. } if *call == b_call))
        .await;
    assert_ne!(a_call, a_first);
    assert_ne!(b_call, b_first);

    // A command for call 1 reaches both tasks, past the check of the state.
    let (a_seen, b_seen) = (a.log.len(), b.log.len());
    a.phone.hang_up_unchecked(a_first);
    b.phone.hang_up_unchecked(b_first);
    tokio::time::sleep(Duration::from_millis(700)).await;
    for side in [&mut a, &mut b] {
        while let Ok(event) = side.events.try_recv() {
            side.log.push(event);
        }
    }
    assert_eq!(a.log[a_seen..], [], "A's events gained something");
    assert_eq!(b.log[b_seen..], [], "B's events gained something");
    for (side, call) in [(&a, a_call), (&b, b_call)] {
        assert!(
            side.phone
                .state()
                .calls
                .iter()
                .any(|c| c.id == call && c.state == wisesip_core::CallState::Active),
            "{:?}",
            side.phone.state()
        );
    }
    a.finish().await;
    b.finish().await;
}

// ---- (e) a call that rings out is not kept waiting for a far end that is silent -------------

/// With the timers of RFC 3261 the far end's answer to a CANCEL is waited for 32 s. A person who
/// ends a call that rings, or a phone that stops, is not kept waiting for that.
#[tokio::test]
async fn a_hang_up_or_a_stop_while_a_call_rings_and_the_far_end_is_silent_ends_it_within_seconds() {
    for stop in [false, true] {
        let proxy = proxy(false).await;
        let mut a = unregistered_with("1001", "secret", &proxy, Timers::default()).await;
        let mut b = unregistered_with("1002", "secret", &proxy, Timers::default()).await;
        a.until(|e| matches!(e, PhoneEvent::Registered { .. }))
            .await;
        b.until(|e| matches!(e, PhoneEvent::Registered { .. }))
            .await;
        let a_call = a.phone.dial("1002", false).unwrap();
        a.until(|e| matches!(e, PhoneEvent::Ringing { .. })).await;

        proxy.deaf.store(true, Ordering::SeqCst);
        let started = tokio::time::Instant::now();
        if stop {
            a.phone.stop();
        } else {
            a.phone.hang_up(a_call).unwrap();
        }
        let ended = a.until(|e| matches!(e, PhoneEvent::Ended { .. })).await;
        let want = if stop {
            CallEnd::PhoneStopped
        } else {
            CallEnd::Cancelled
        };
        assert!(
            matches!(&ended, PhoneEvent::Ended { call, end, .. } if *call == a_call && *end == want),
            "stop: {stop}; {ended:?}"
        );
        assert!(
            started.elapsed() < Duration::from_secs(3),
            "stop: {stop}; Ended after {:?}",
            started.elapsed()
        );
        if stop {
            a.until(|e| matches!(e, PhoneEvent::Stopped)).await;
            // Two seconds for the cancel, three for the unregister, both unanswered.
            assert!(
                started.elapsed() < Duration::from_secs(6),
                "Stopped after {:?}",
                started.elapsed()
            );
        }
        a.finish().await;
        b.finish().await;
    }
}

// ---- (f) the ends and the failures of the phone's own calls -----------------------------------

/// The end and the status of the call `call` of `side`.
async fn end_of(side: &mut Side, call: CallId) -> (CallEnd, Option<u16>) {
    let ended = side
        .until(|e| matches!(e, PhoneEvent::Ended { call: c, .. } if *c == call))
        .await;
    let PhoneEvent::Ended { end, status, .. } = ended else {
        unreachable!()
    };
    (end, status)
}

#[tokio::test]
async fn a_dial_to_a_user_the_proxy_does_not_know_ends_not_found_with_404() {
    let proxy = proxy(false).await;
    let mut a = side("1001", "secret", &proxy).await;
    let call = a.phone.dial("1009", false).unwrap();
    assert_eq!(
        end_of(&mut a, call).await,
        (CallEnd::NotFound, Some(404)),
        "saw {:?}",
        a.log
    );
    a.finish().await;
}

/// A request that gets no response at all is the INVITE's timer B, which the call model reads as
/// the answer timing out (`no_answer`, as for a 408). `spec.md` also says a transport error is
/// `network`; the two do not agree about this case (debt entry R4), and this test pins what the
/// Core does.
#[tokio::test]
async fn a_dial_while_the_proxy_is_deaf_ends_no_answer_without_a_status() {
    let proxy = proxy(false).await;
    let mut a = side("1001", "secret", &proxy).await;
    proxy.deaf.store(true, Ordering::SeqCst);
    let call = a.phone.dial("1002", false).unwrap();
    assert_eq!(
        end_of(&mut a, call).await,
        (CallEnd::NoAnswer, None),
        "saw {:?}",
        a.log
    );
    a.finish().await;
}

/// A target too long for one datagram: the socket refuses the INVITE, which is a transport error.
#[tokio::test]
async fn a_dial_whose_invite_the_socket_refuses_ends_network_without_a_status() {
    let proxy = proxy(false).await;
    let mut a = side("1001", "secret", &proxy).await;
    let call = a.phone.dial(&"9".repeat(70_000), false).unwrap();
    assert_eq!(
        end_of(&mut a, call).await,
        (CallEnd::Network, None),
        "saw {:?}",
        a.log
            .iter()
            .map(|e| format!("{e:?}").chars().take(200).collect::<String>())
            .collect::<Vec<_>>()
    );
    a.finish().await;
}

#[tokio::test]
async fn a_phone_whose_registrar_never_answers_reports_registration_failed_without_a_status() {
    let silent = UdpSocket::bind(LOOPBACK).await.unwrap();
    let proxy = Proxy {
        addr: silent.local_addr().unwrap(),
        phones: Phones::default(),
        deaf: Arc::default(),
        refused: Arc::default(),
    };
    let mut a = unregistered("1001", "secret", &proxy).await;
    let failed = a
        .until(|e| matches!(e, PhoneEvent::RegistrationFailed { .. }))
        .await;
    assert!(
        matches!(failed, PhoneEvent::RegistrationFailed { status: None, .. }),
        "{failed:?}"
    );
    a.until(|e| matches!(e, PhoneEvent::Stopped)).await;
    assert_eq!(a.phone.dial("1002", false), Err(CommandError::Stopped));
    a.finish().await;
}

#[tokio::test]
async fn a_dial_after_stopped_is_refused_with_stopped_and_leaves_no_call_even_when_forced() {
    let proxy = proxy(false).await;
    let mut a = side("1001", "secret", &proxy).await;
    a.phone.stop();
    a.until(|e| matches!(e, PhoneEvent::Stopped)).await;
    // The task is gone once it has said `Stopped`.
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(a.phone.dial("1002", false), Err(CommandError::Stopped));
    assert!(a.phone.state().calls.is_empty(), "{:?}", a.phone.state());
    // Past the check, the dial reaches a task that has gone: the call it added is ended at once.
    a.phone.dial_unchecked("1002", false);
    assert!(a.phone.state().calls.is_empty(), "{:?}", a.phone.state());
    a.finish().await;
}

// ---- (g) the phone with two threads: its task and the test run at the same moment -------------

impl Side {
    /// Take events until one satisfies `done`; after each one, read the phone's state at once
    /// and check that it is not behind the event just taken.
    async fn until_checked(&mut self, done: impl Fn(&PhoneEvent) -> bool) {
        loop {
            let event = tokio::time::timeout(WAIT, self.events.recv())
                .await
                .unwrap_or_else(|_| panic!("timed out; saw {:?}", self.log))
                .unwrap_or_else(|| panic!("closed; saw {:?}", self.log));
            let state = self.phone.state();
            self.log.push(event.clone());
            assert_not_behind(&state, &event, &self.log);
            if done(&event) {
                return;
            }
        }
    }
}

/// `state`, read after `event` was taken, holds at least what that event makes of it: a call that
/// the event ended is gone, and one it answered or rang is there as such, unless a later event
/// has ended it already.
fn assert_not_behind(state: &PhoneState, event: &PhoneEvent, log: &[PhoneEvent]) {
    use wisesip_core::{CallState, RegistrationState};
    if matches!(event, PhoneEvent::Registered { .. }) {
        assert!(
            !matches!(state.registration, RegistrationState::Registering),
            "after {event:?} the state was {state:?}; saw {log:?}"
        );
    }
    let Some(call) = call_of(event) else { return };
    let now = state.calls.iter().find(|c| c.id == call);
    let fine = match event {
        PhoneEvent::Ended { .. } => now.is_none(),
        PhoneEvent::Answered { .. } => now.is_none_or(|c| c.state == CallState::Active),
        PhoneEvent::Ringing { .. } => {
            now.is_none_or(|c| matches!(c.state, CallState::Ringing | CallState::Active))
        }
        _ => true,
    };
    assert!(fine, "after {event:?} the state was {state:?}; saw {log:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_state_is_never_behind_the_events_a_reader_has_taken_over_fifty_short_calls() {
    let proxy = proxy(false).await;
    let mut a = unregistered("1001", "secret", &proxy).await;
    let mut b = unregistered("1002", "secret", &proxy).await;
    a.until_checked(|e| matches!(e, PhoneEvent::Registered { .. }))
        .await;
    b.until_checked(|e| matches!(e, PhoneEvent::Registered { .. }))
        .await;
    for _ in 0..50 {
        let a_call = a.phone.dial("1002", false).unwrap();
        b.until_checked(|e| matches!(e, PhoneEvent::Incoming { .. }))
            .await;
        let b_call = incoming_id(
            b.log
                .iter()
                .rev()
                .find(|e| matches!(e, PhoneEvent::Incoming { .. }))
                .unwrap()
                .clone(),
        );
        b.phone.answer(b_call, false).unwrap();
        a.until_checked(|e| matches!(e, PhoneEvent::Answered { .. }))
            .await;
        b.until_checked(|e| matches!(e, PhoneEvent::Answered { .. }))
            .await;
        a.phone.hang_up(a_call).unwrap();
        a.until_checked(|e| matches!(e, PhoneEvent::Ended { .. }))
            .await;
        b.until_checked(|e| matches!(e, PhoneEvent::Ended { .. }))
            .await;
    }
    assert!(a.phone.state().calls.is_empty() && b.phone.state().calls.is_empty());
    a.finish().await;
    b.finish().await;
}

/// Two calls that cross: whatever each phone made of them, nothing is left in either state and
/// both phones can call again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_phones_that_dial_each_other_at_the_same_moment_twenty_times_end_every_call_and_can_call_again()
 {
    let proxy = proxy(false).await;
    let mut a = side("1001", "secret", &proxy).await;
    let mut b = side("1002", "secret", &proxy).await;
    let mut crossed = 0;
    for round in 0..20 {
        let barrier = Arc::new(std::sync::Barrier::new(2));
        let dial = |phone: PhoneHandle, target: &'static str| {
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                barrier.wait();
                phone.dial(target, false)
            })
        };
        let (from_a, from_b) = (dial(a.phone.clone(), "1002"), dial(b.phone.clone(), "1001"));
        let (from_a, from_b) = (from_a.join().unwrap(), from_b.join().unwrap());
        // One of the threads may come so late that the other phone's call rings here already, and
        // then the dial is refused. One dial is always taken.
        assert!(
            from_a.is_ok() || from_b.is_ok(),
            "round {round}: {from_a:?}, {from_b:?}"
        );
        for (phone, dialled) in [(&a.phone, from_a), (&b.phone, from_b)] {
            if let Err(refused) = dialled {
                let calls = phone.state().calls;
                assert_eq!(refused, CommandError::Busy, "round {round}");
                assert!(
                    calls.iter().any(|c| c.state == CallState::Incoming),
                    "round {round}: {calls:?}"
                );
            }
        }
        crossed += u32::from(from_a.is_ok() && from_b.is_ok());

        // Let the calls settle, then end whatever is still up, on either side.
        tokio::time::sleep(Duration::from_millis(400)).await;
        for side in [&a, &b] {
            for call in side.phone.state().calls {
                let _ = side.phone.hang_up(call.id);
            }
        }
        wait_for("both phones to be free", || {
            a.phone.state().calls.is_empty() && b.phone.state().calls.is_empty()
        })
        .await;
    }

    assert!(crossed > 0, "no two dials were taken at once");

    // What the rounds said is read now; then both phones make a normal call.
    for side in [&mut a, &mut b] {
        while let Ok(event) = side.events.try_recv() {
            side.log.push(event);
        }
    }
    plain_call(&mut a, &mut b, "1002").await;
    plain_call(&mut b, &mut a, "1001").await;
    assert!(a.phone.state().calls.is_empty() && b.phone.state().calls.is_empty());
    a.finish().await;
    b.finish().await;
}

/// `from` calls `target`, which is `to`; `to` answers and `from` hangs up.
async fn plain_call(from: &mut Side, to: &mut Side, target: &str) {
    let call = from.phone.dial(target, false).unwrap();
    let ringing = incoming_id(to.until(|e| matches!(e, PhoneEvent::Incoming { .. })).await);
    to.phone.answer(ringing, false).unwrap();
    from.until(|e| matches!(e, PhoneEvent::Answered { call: c, .. } if *c == call))
        .await;
    from.phone.hang_up(call).unwrap();
    from.until(|e| matches!(e, PhoneEvent::Ended { call: c, .. } if *c == call))
        .await;
    to.until(|e| matches!(e, PhoneEvent::Ended { call: c, .. } if *c == ringing))
        .await;
}

// ---- (g) an INVITE that is given up is still answered when its far end speaks late ----------

const LATE_ANSWER: &str = "v=0\r\no=- 9 9 IN IP4 127.0.0.1\r\ns=-\r\nc=IN IP4 127.0.0.1\r\nt=0 0\r\nm=audio 30000 RTP/AVP 0\r\n";

/// A far end that is registrar and callee in one, and says nothing to an INVITE until the test
/// tells it to. It answers a REGISTER, a BYE and (when `answers_cancel`) a CANCEL, which it
/// follows with the 487 of the INVITE.
struct LateFar {
    addr: SocketAddr,
    sock: Arc<UdpSocket>,
    /// Those it hears, as [`Proxy::phones`].
    phones: Phones,
    /// Whoever registered: where the far end's responses go.
    party: Arc<Mutex<Option<SocketAddr>>>,
    seen: Arc<Mutex<Vec<Request>>>,
}

async fn late_far(answers_cancel: bool) -> LateFar {
    let sock = Arc::new(UdpSocket::bind(LOOPBACK).await.unwrap());
    let far = LateFar {
        addr: sock.local_addr().unwrap(),
        sock: sock.clone(),
        phones: Phones::default(),
        party: Arc::default(),
        seen: Arc::default(),
    };
    let (known, party, seen) = (far.phones.clone(), far.party.clone(), far.seen.clone());
    tokio::spawn(async move {
        let mut buf = vec![0u8; 65535];
        loop {
            let (n, from) = sock.recv_from(&mut buf).await.unwrap();
            if !known.lock().unwrap().contains(&from) {
                continue;
            }
            let Ok(SipMessage::Request(req)) = parse(&buf[..n]) else {
                continue;
            };
            let mut replies = Vec::new();
            match req.method {
                Method::Register => {
                    *party.lock().unwrap() = Some(from);
                    let mut ok = Response::for_request(&req, 200, "OK");
                    ok.headers.push("Expires", "300");
                    replies.push(ok);
                }
                Method::Bye => replies.push(Response::for_request(&req, 200, "OK")),
                Method::Cancel if answers_cancel => {
                    replies.push(Response::for_request(&req, 200, "OK"));
                    let invite = seen
                        .lock()
                        .unwrap()
                        .iter()
                        .find(|r| r.method == Method::Invite)
                        .cloned()
                        .expect("an INVITE before its CANCEL");
                    replies.push(Response::for_request(&invite, 487, "Request Terminated"));
                }
                _ => {}
            }
            seen.lock().unwrap().push(req);
            for reply in replies {
                sock.send_to(&SipMessage::Response(reply).to_bytes(), from)
                    .await
                    .unwrap();
            }
        }
    });
    far
}

impl LateFar {
    /// The registrar as the phones' tests know it, for a phone to register with.
    fn as_proxy(&self) -> Proxy {
        Proxy {
            addr: self.addr,
            phones: self.phones.clone(),
            deaf: Arc::default(),
            refused: Arc::default(),
        }
    }

    fn requests(&self, method: Method) -> Vec<Request> {
        let seen = self.seen.lock().unwrap();
        seen.iter()
            .filter(|r| r.method == method)
            .cloned()
            .collect()
    }

    /// Wait (up to 5 s) until `method` has been received `count` times; returns them.
    async fn wait_for(&self, method: Method, count: usize) -> Vec<Request> {
        for _ in 0..1000 {
            let got = self.requests(method.clone());
            if got.len() >= count {
                return got;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!(
            "fewer than {count} {method} within 5 s; saw {:?}",
            self.seen
                .lock()
                .unwrap()
                .iter()
                .map(|r| r.method.to_string())
                .collect::<Vec<_>>()
        );
    }

    async fn say(&self, response: Response) {
        let to = self.party.lock().unwrap().expect("somebody registered");
        self.sock
            .send_to(&SipMessage::Response(response).to_bytes(), to)
            .await
            .unwrap();
    }

    /// 180 for the INVITE received first.
    async fn ring(&self) {
        let invite = self.requests(Method::Invite).remove(0);
        self.say(Response::for_request(&invite, 180, "Ringing"))
            .await;
    }

    /// 200 with a session description for the INVITE received first.
    async fn answer(&self) {
        let invite = self.requests(Method::Invite).remove(0);
        let mut ok = Response::for_request(&invite, 200, "OK");
        let mut headers = wisesip_sip::Headers::new();
        for (name, value) in ok.headers.iter() {
            if !name.eq_ignore_ascii_case("Content-Length") {
                headers.push(name, value);
            }
        }
        headers.push("Contact", format!("<sip:1002@{}>", self.addr));
        headers.push("Content-Type", "application/sdp");
        headers.push("Content-Length", LATE_ANSWER.len().to_string());
        ok.headers = headers;
        ok.body = bytes::Bytes::from_static(LATE_ANSWER.as_bytes());
        self.say(ok).await;
    }
}

/// A phone of another test, whose proxy had the port `to` before, registers there and calls.
async fn a_stranger_calls(to: SocketAddr) {
    let stranger = UdpSocket::bind(LOOPBACK).await.unwrap();
    let from = stranger.local_addr().unwrap();
    for method in [Method::Register, Method::Invite, Method::Bye] {
        let request = format!(
            "{method} sip:1002@{to} SIP/2.0\r\nVia: SIP/2.0/UDP {from};branch=z9hG4bK{method}\r\n\
             Max-Forwards: 70\r\nFrom: <sip:1001@{to}>;tag=stranger\r\nTo: <sip:1002@{to}>\r\n\
             Call-ID: stranger\r\nCSeq: 1 {method}\r\nContact: <sip:1001@{from}>\r\n\
             Content-Length: 0\r\n\r\n"
        );
        stranger.send_to(request.as_bytes(), to).await.unwrap();
    }
}

/// A phone that dials the far end and hangs up before the far end has said anything. The call
/// ends for the caller after about two seconds. With the timers of RFC 3261 the INVITE's
/// transaction outlives that by far.
async fn a_call_hung_up_before_any_response() -> (LateFar, Side) {
    let far = late_far(true).await;
    a_stranger_calls(far.addr).await;
    let mut a = unregistered_with("1001", "secret", &far.as_proxy(), Timers::default()).await;
    a.until(|e| matches!(e, PhoneEvent::Registered { .. }))
        .await;
    let call = a.phone.dial("1002", false).unwrap();
    far.wait_for(Method::Invite, 1).await;
    let hung_up = tokio::time::Instant::now();
    a.phone.hang_up(call).unwrap();
    let ended = a.until(|e| matches!(e, PhoneEvent::Ended { .. })).await;
    assert!(
        matches!(&ended, PhoneEvent::Ended { call: c, end, .. } if *c == call && *end == CallEnd::Cancelled),
        "{ended:?}"
    );
    let waited = hung_up.elapsed();
    assert!(
        waited > Duration::from_millis(1500) && waited < Duration::from_millis(3500),
        "Ended after {waited:?}"
    );
    (far, a)
}

#[tokio::test]
async fn a_far_end_that_rings_after_the_call_was_given_up_is_sent_the_cancel() {
    let (far, a) = a_call_hung_up_before_any_response().await;
    assert!(far.requests(Method::Cancel).is_empty());
    far.ring().await;
    let cancels = far.wait_for(Method::Cancel, 1).await;
    let invite = far.requests(Method::Invite).remove(0);
    assert_eq!(
        cancels[0].headers.via().unwrap()[0].branch(),
        invite.headers.via().unwrap()[0].branch()
    );
    a.finish().await;
}

#[tokio::test]
async fn a_far_end_that_answers_after_the_call_was_given_up_is_sent_the_ack_and_the_bye() {
    let (far, a) = a_call_hung_up_before_any_response().await;
    far.answer().await;
    far.wait_for(Method::Ack, 1).await;
    far.wait_for(Method::Bye, 1).await;
    a.finish().await;
}

#[tokio::test]
async fn a_hang_up_after_the_answer_timeout_began_the_cancel_ends_the_call_within_seconds() {
    // The far end rings, and is silent to the CANCEL too: its answer is waited for 64 * T1.
    let far = late_far(false).await;
    let mut a = unregistered_answering(
        "1001",
        "secret",
        &far.as_proxy(),
        Timers::default(),
        Duration::from_millis(500),
    )
    .await;
    a.until(|e| matches!(e, PhoneEvent::Registered { .. }))
        .await;
    let call = a.phone.dial("1002", false).unwrap();
    far.wait_for(Method::Invite, 1).await;
    far.ring().await;
    far.wait_for(Method::Cancel, 1).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let hung_up = tokio::time::Instant::now();
    a.phone.hang_up(call).unwrap();
    let ended = ends_within(&mut a, Duration::from_millis(3500)).await;
    assert!(
        matches!(&ended, PhoneEvent::Ended { call: c, .. } if *c == call),
        "{ended:?}"
    );
    assert!(hung_up.elapsed() > Duration::from_millis(1500));
    a.finish().await;
}

// ---- nothing old is sent ---------------------------------------------------------------------

/// A user name that no other phone has, in this process or another. A phone that stops when its
/// test is over unregisters, and its proxy's port may be that of another test's proxy by then.
fn unique(user: &str) -> String {
    use std::sync::atomic::AtomicU32;
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    // It ends in a letter, so that none is the beginning of another.
    format!("{user}p{}n{n}x", std::process::id())
}

async fn steady_side(user: &str, proxy: &Proxy) -> Side {
    let timers = Timers {
        t1: Duration::from_millis(100),
        t2: Duration::from_millis(400),
        t4: Duration::from_millis(200),
    };
    let mut side = unregistered_with(user, "secret", proxy, timers).await;
    side.until(|e| matches!(e, PhoneEvent::Registered { .. }))
        .await;
    side
}

const OLD_LEVEL: i16 = 3000;
const NEW_LEVEL: i16 = 1000;
const OLD_PICTURE: u32 = 7000;

/// All that the feeds keep: 200 ms of sound and a picture.
fn push_old(side: &Side) {
    side.audio.push(&[OLD_LEVEL; 1600]);
    side.video.push(Camera::frame(OLD_PICTURE));
}

/// Before the call, while it rings and after its end its phone has sound and a picture in its
/// feeds. Neither far end gets any of it: not that of the call, and not that of the next.
async fn nothing_old_is_sent(calls: bool) {
    let proxy = proxy(false).await;
    let users = ["1001", "1002", "1003"].map(unique);
    let mut a = steady_side(&users[0], &proxy).await;
    for (far, with_video) in [(1, true), (2, false), (1, true), (2, true)] {
        // A phone of its own for each call: what it has got is of this call.
        let far_user = unique(&users[far]);
        let mut b = steady_side(&far_user, &proxy).await;
        push_old(&a);
        let (caller, callee, target) = match calls {
            true => (&mut a, &mut b, &far_user),
            false => (&mut b, &mut a, &users[0]),
        };
        let call = caller.phone.dial(target, with_video).unwrap();
        let rings = callee
            .until(|e| matches!(e, PhoneEvent::Incoming { .. }))
            .await;
        // Time for a picture to get as far as it can before the media starts.
        push_old(&a);
        tokio::time::sleep(Duration::from_millis(150)).await;
        push_old(&a);
        let (caller, callee) = match calls {
            true => (&mut a, &mut b),
            false => (&mut b, &mut a),
        };
        callee.phone.answer(incoming_id(rings), with_video).unwrap();
        for side in [&mut *callee, &mut *caller] {
            side.until(|e| matches!(e, PhoneEvent::Answered { .. }))
                .await;
        }
        {
            let _new = pump(&a, NEW_LEVEL, 100);
            wait_for("new sound and pictures", || {
                b.heard_near(NEW_LEVEL) > 8000 && (!with_video || b.pictures() >= 3)
            })
            .await;
        }
        let mut old_pictures = b.counters();
        old_pictures.retain(|n| *n == OLD_PICTURE);
        assert_eq!(
            (b.heard_near(OLD_LEVEL), old_pictures),
            (0, vec![]),
            "old sound and old pictures: {far}, video {with_video}"
        );
        // What is pushed in the moment of the end is of no later call either.
        let caller = if calls { &a } else { &b };
        caller.phone.hang_up(call).unwrap();
        push_old(&a);
        a.until(|e| matches!(e, PhoneEvent::Ended { .. })).await;
        push_old(&a);
        b.until(|e| matches!(e, PhoneEvent::Ended { .. })).await;
        b.finish().await;
    }
    a.finish().await;
}

#[tokio::test]
async fn a_caller_sends_nothing_that_was_pushed_before_its_media_started() {
    nothing_old_is_sent(true).await;
}

#[tokio::test]
async fn a_callee_sends_nothing_that_was_pushed_before_its_media_started() {
    nothing_old_is_sent(false).await;
}

/// The switches are of the phone, not of a call: those set before the media starts stay.
#[tokio::test]
async fn the_mute_and_the_camera_switch_set_before_a_call_hold_in_it() {
    let proxy = proxy(false).await;
    let [a_user, b_user] = ["1001", "1002"].map(unique);
    let mut a = steady_side(&a_user, &proxy).await;
    let mut b = steady_side(&b_user, &proxy).await;
    a.audio.set_muted(true);
    a.video.set_enabled(false);
    a.phone.dial(&b_user, true).unwrap();
    let call = incoming_id(b.until(|e| matches!(e, PhoneEvent::Incoming { .. })).await);
    b.phone.answer(call, true).unwrap();
    a.until(|e| matches!(e, PhoneEvent::Answered { .. })).await;
    let _out = pump(&a, NEW_LEVEL, 100);
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert_eq!((b.heard_near(NEW_LEVEL), b.pictures()), (0, 0));
    a.audio.set_muted(false);
    a.video.set_enabled(true);
    wait_for("sound and pictures", || {
        b.heard_near(NEW_LEVEL) > 1600 && b.pictures() > 2
    })
    .await;
}

// ---- nothing from before a command -----------------------------------------------------------

/// How a far end comes to get A's sound, or its pictures, again.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Again {
    Unmute,
    CameraOn,
    /// A resumes the call that it holds.
    Resume,
    /// The far end resumes the call that it holds.
    FarResume,
}

/// What A pushed before it, with all that the feeds keep, does not reach the far end.
async fn nothing_from_before(calls: bool) -> Vec<String> {
    let proxy = proxy(false).await;
    let [a_user, b_user] = ["1001", "1002"].map(unique);
    let mut a = steady_side(&a_user, &proxy).await;
    let mut b = steady_side(&b_user, &proxy).await;
    let (caller, callee, target) = match calls {
        true => (&mut a, &mut b, &b_user),
        false => (&mut b, &mut a, &a_user),
    };
    let at_caller = caller.phone.dial(target, true).unwrap();
    let rings = callee
        .until(|e| matches!(e, PhoneEvent::Incoming { .. }))
        .await;
    let at_callee = incoming_id(rings);
    callee.phone.answer(at_callee, true).unwrap();
    for side in [&mut *caller, &mut *callee] {
        side.until(|e| matches!(e, PhoneEvent::Answered { .. }))
            .await;
    }
    let (a_call, b_call) = match calls {
        true => (at_caller, at_callee),
        false => (at_callee, at_caller),
    };
    let mut wrong = Vec::new();
    for again in [
        Again::Unmute,
        Again::CameraOn,
        Again::Resume,
        Again::FarResume,
    ] {
        match again {
            Again::Unmute => a.audio.set_muted(true),
            Again::CameraOn => a.video.set_enabled(false),
            Again::Resume => {
                a.phone.hold(a_call).unwrap();
                a.until(|e| matches!(e, PhoneEvent::Held { .. })).await;
            }
            Again::FarResume => {
                b.phone.hold(b_call).unwrap();
                a.until(|e| matches!(e, PhoneEvent::RemoteHold { .. }))
                    .await;
            }
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
        b.heard.lock().unwrap().clear();
        b.seen.lock().unwrap().clear();
        // While the far end gets neither, or only the other one.
        if again != Again::Unmute {
            a.video.push(Camera::frame(OLD_PICTURE));
            tokio::time::sleep(Duration::from_millis(100)).await;
            a.video.push(Camera::frame(OLD_PICTURE));
        }
        if again != Again::CameraOn {
            a.audio.push(&[OLD_LEVEL; 1600]);
        }
        match again {
            Again::Unmute => a.audio.set_muted(false),
            Again::CameraOn => a.video.set_enabled(true),
            Again::Resume => {
                a.phone.resume(a_call).unwrap();
                a.until(|e| matches!(e, PhoneEvent::Resumed { .. })).await;
            }
            Again::FarResume => {
                b.phone.resume(b_call).unwrap();
                a.until(|e| matches!(e, PhoneEvent::RemoteResume { .. }))
                    .await;
            }
        }
        {
            let _new = pump(&a, NEW_LEVEL, 100);
            wait_for("new sound and pictures", || {
                b.heard_near(NEW_LEVEL) > 8000
                    && b.newest_counter().is_some()
                    && b.counters().iter().filter(|n| **n < OLD_PICTURE).count() >= 3
            })
            .await;
        }
        let mut pictures = b.counters();
        pictures.retain(|n| *n == OLD_PICTURE);
        let sound = b.heard_near(OLD_LEVEL);
        if (sound, pictures.len()) != (0, 0) {
            wrong.push(format!(
                "calls {calls}, {again:?}: {sound} old samples, {} old pictures",
                pictures.len()
            ));
        }
    }
    a.finish().await;
    b.finish().await;
    wrong
}

#[tokio::test]
async fn an_unmute_a_resume_or_a_camera_switched_on_sends_nothing_from_before_it() {
    let mut wrong = nothing_from_before(true).await;
    wrong.extend(nothing_from_before(false).await);
    assert!(wrong.is_empty(), "{wrong:#?}");
}
