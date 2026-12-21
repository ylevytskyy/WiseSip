//! Phones on a Bridge, on an in-test proxy: C (600 Hz) and D (800 Hz) call X1 and X2, which are
//! legs of one Bridge whose microphone is a 1000 Hz tone. The routing of the legs is heard at
//! C and D and shows as SIP hold at their side.

use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};
use tokio::sync::mpsc::UnboundedReceiver;
use wisesip_audio::{
    stream::FRAME_SAMPLES,
    tone::{TONE_ABSENT, TONE_PRESENT, Tone, tone_power},
};
use wisesip_core::{
    Account, AudioFeed, AudioInput, AudioTap, Bridge, Client, Driver, LegId, LegMode, Phone,
    PhoneConfig, PhoneEvent, PhoneHandle, PhoneMedia, Transport, UdpTransport, VideoFeed,
    VideoInput, VideoTap,
    bridge::{BridgeClock, forward_events},
};
use wisesip_sip::timers::Timers;
use wisesip_testproxy::TestProxy;
use wisesip_video::Frame;

const WAIT: Duration = Duration::from_secs(10);
const WINDOW: Duration = Duration::from_millis(400);

fn fast_timers() -> Timers {
    Timers {
        t1: Duration::from_millis(20),
        t2: Duration::from_millis(80),
        t4: Duration::from_millis(40),
    }
}

type Heard = Arc<Mutex<Vec<(Instant, [i16; FRAME_SAMPLES])>>>;

/// A phone outside the bridge: sends one tone and keeps what arrives, with its time.
struct Plain {
    phone: PhoneHandle,
    events: UnboundedReceiver<PhoneEvent>,
    heard: Heard,
    /// How many pictures have been decoded from the far end so far.
    pictures: Arc<AtomicUsize>,
}

impl Plain {
    /// The power at `hz` of the audio that arrived in the last 400 ms (0 when none did).
    fn power(&self, hz: u32) -> f64 {
        let from = Instant::now() - WINDOW;
        let samples: Vec<i16> = self
            .heard
            .lock()
            .unwrap()
            .iter()
            .filter(|(at, _)| *at >= from)
            .flat_map(|(_, frame)| *frame)
            .collect();
        tone_power(&samples, hz, 8000)
    }

    fn remote_held(&self) -> bool {
        self.phone
            .state()
            .calls
            .first()
            .is_some_and(|c| c.remote_held)
    }
}

fn account(user: &str, port: u16) -> Account {
    Account {
        outbound_proxy: None,
        user: user.into(),
        password: "secret".into(),
        domain: "127.0.0.1".into(),
        port,
        transport: Transport::Udp,
    }
}

async fn start_phone(
    user: &str,
    port: u16,
    media: PhoneMedia,
) -> (PhoneHandle, UnboundedReceiver<PhoneEvent>) {
    start_phone_with(user, port, media, fast_timers()).await
}

async fn start_phone_with(
    user: &str,
    port: u16,
    media: PhoneMedia,
    timers: Timers,
) -> (PhoneHandle, UnboundedReceiver<PhoneEvent>) {
    let t = UdpTransport::bind("127.0.0.1:0".parse().unwrap())
        .await
        .unwrap();
    let client = Client::new(Driver::start_with_timers(t, timers));
    Phone::start(
        client,
        PhoneConfig {
            account: account(user, port),
            media_timeout: wisesip_core::DEFAULT_MEDIA_TIMEOUT,
            answer_timeout: wisesip_core::DEFAULT_ANSWER_TIMEOUT,
            session_expires: None,
            message_types: wisesip_core::default_message_types(),
        },
        media,
    )
}

async fn until(
    who: &str,
    events: &mut UnboundedReceiver<PhoneEvent>,
    done: impl Fn(&PhoneEvent) -> bool,
) -> PhoneEvent {
    loop {
        let event = tokio::time::timeout(WAIT, events.recv())
            .await
            .unwrap_or_else(|_| panic!("{who}: timed out"))
            .unwrap_or_else(|| panic!("{who}: events closed"));
        if done(&event) {
            return event;
        }
    }
}

async fn plain(user: &str, port: u16, hz: u32) -> Plain {
    plain_with(user, port, hz, VideoInput::Feed, fast_timers()).await
}

async fn plain_with(user: &str, port: u16, hz: u32, video: VideoInput, timers: Timers) -> Plain {
    let heard: Heard = Arc::default();
    let store = heard.clone();
    let tap: AudioTap = Arc::new(move |frame| store.lock().unwrap().push((Instant::now(), *frame)));
    let pictures = Arc::new(AtomicUsize::new(0));
    let counted = pictures.clone();
    let video_tap: VideoTap = Arc::new(move |_: &Frame| {
        counted.fetch_add(1, Ordering::SeqCst);
    });
    let media = PhoneMedia {
        audio_feed: AudioFeed::new(),
        audio_tap: Some(tap),
        video_feed: VideoFeed::new(),
        video_tap: Some(video_tap),
    };
    let (phone, mut events) = start_phone_with(user, port, media, timers).await;
    phone.set_inputs(AudioInput::Tone(hz), video);
    until(user, &mut events, |e| {
        matches!(e, PhoneEvent::Registered { .. })
    })
    .await;
    Plain {
        phone,
        events,
        heard,
        pictures,
    }
}

/// Poll `condition` until it holds, at most `within`.
async fn eventually(what: &str, within: Duration, condition: impl Fn() -> bool) {
    let start = Instant::now();
    while !condition() {
        assert!(start.elapsed() < within, "within {within:?}: {what}");
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

/// Phones X1 and X2 on one Bridge whose microphone is 1000 Hz; C and D outside it.
struct Scene {
    bridge: Bridge,
    clock: BridgeClock,
    microphone: Arc<AtomicBool>,
    _stop: Stop,
    pump: Option<JoinHandle<()>>,
    legs: [LegId; 2],
    /// X1 and X2's own handles, to read their calls' `held` flag.
    x: [PhoneHandle; 2],
    x_events: [UnboundedReceiver<PhoneEvent>; 2],
    c: Plain,
    d: Plain,
    _proxy: TestProxy,
}

impl Scene {
    /// C has called X1 and X1 has answered; D has called X2 and X2 has answered.
    async fn two_calls() -> Scene {
        let proxy = TestProxy::start(0).unwrap();
        let port = proxy.addr().port();
        let bridge = Bridge::new(Arc::new(|_| {}));
        let clock = bridge.start_clock();
        let microphone = Arc::new(AtomicBool::new(true));
        let pump = {
            let (running, feed) = (microphone.clone(), bridge.microphone());
            std::thread::spawn(move || {
                let mut tone = Tone::new(1000, 8000, 8000);
                let mut next = Instant::now();
                while running.load(Ordering::SeqCst) {
                    let mut frame = [0i16; FRAME_SAMPLES];
                    tone.fill(&mut frame);
                    feed.push(&frame);
                    next += Duration::from_millis(20);
                    std::thread::sleep(next.saturating_duration_since(Instant::now()));
                }
            })
        };
        let c = plain("2001", port, 600).await;
        let d = plain("2002", port, 800).await;
        let mut legs = Vec::new();
        let mut handles = Vec::new();
        let mut x_events = Vec::new();
        for user in ["1001", "1002"] {
            let leg = bridge.add_leg();
            let media = PhoneMedia {
                audio_feed: leg.feed.clone(),
                audio_tap: Some(leg.tap.clone()),
                video_feed: VideoFeed::new(),
                video_tap: None,
            };
            let (phone, mut events) = start_phone(user, port, media).await;
            until(user, &mut events, |e| {
                matches!(e, PhoneEvent::Registered { .. })
            })
            .await;
            bridge.attach(leg.id, phone.clone());
            x_events.push(forward_events(bridge.clone(), leg.id, events).await);
            legs.push(leg.id);
            handles.push(phone);
        }
        let answer = async |caller: &Plain,
                            callee: &PhoneHandle,
                            events: &mut UnboundedReceiver<PhoneEvent>,
                            who: &str,
                            target: &str| {
            caller.phone.dial(target, false).unwrap();
            let PhoneEvent::Incoming { call, .. } =
                until(who, events, |e| matches!(e, PhoneEvent::Incoming { .. })).await
            else {
                unreachable!()
            };
            callee.answer(call, false).unwrap();
            until(who, events, |e| matches!(e, PhoneEvent::Answered { .. })).await;
        };
        answer(&c, &handles[0], &mut x_events[0], "X1", "1001").await;
        answer(&d, &handles[1], &mut x_events[1], "X2", "1002").await;
        let [e1, e2]: [UnboundedReceiver<PhoneEvent>; 2] = x_events.try_into().unwrap();
        Scene {
            bridge,
            clock,
            _stop: Stop(microphone.clone()),
            microphone,
            pump: Some(pump),
            legs: [legs[0], legs[1]],
            x: [handles[0].clone(), handles[1].clone()],
            x_events: [e1, e2],
            c,
            d,
            _proxy: proxy,
        }
    }
}

/// Stops the microphone thread when the test ends.
struct Stop(Arc<AtomicBool>);

impl Drop for Stop {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_second_call_focuses_its_leg_and_holds_the_first_on_sip() {
    let scene = Scene::two_calls().await;
    let [x1, x2] = scene.legs;
    eventually(
        "X1 Held, X2 Private, C remote-held",
        Duration::from_secs(5),
        || {
            scene.bridge.mode(x1) == Some(LegMode::Held)
                && scene.bridge.mode(x2) == Some(LegMode::Private)
                && scene.c.remote_held()
        },
    )
    .await;
    assert!(!scene.d.remote_held());
}

const SETTLE: Duration = Duration::from_secs(2);

fn present(plain: &Plain, hz: u32) -> bool {
    plain.power(hz) > TONE_PRESENT
}

fn absent(plain: &Plain, hz: u32) -> bool {
    plain.power(hz) < TONE_ABSENT
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn merged_phones_make_c_and_d_hear_each_other_and_the_microphone_but_not_themselves() {
    let scene = Scene::two_calls().await;
    let [x1, x2] = scene.legs;
    eventually("the first hold", Duration::from_secs(5), || {
        scene.c.remote_held()
    })
    .await;
    scene.bridge.merge(&[x1, x2]).unwrap();
    eventually("C hears 800 and 1000, not 600", SETTLE, || {
        present(&scene.c, 800) && present(&scene.c, 1000) && absent(&scene.c, 600)
    })
    .await;
    eventually("D hears 600 and 1000, not 800", SETTLE, || {
        present(&scene.d, 600) && present(&scene.d, 1000) && absent(&scene.d, 800)
    })
    .await;
    assert!(!scene.c.remote_held(), "merge resumed C's call");
    println!(
        "MEASURED C 600/800/1000 = {:.0}/{:.0}/{:.0}; D = {:.0}/{:.0}/{:.0}",
        scene.c.power(600),
        scene.c.power(800),
        scene.c.power(1000),
        scene.d.power(600),
        scene.d.power(800),
        scene.d.power(1000)
    );
    let _ = &scene.clock;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_split_leaves_d_with_the_microphone_alone_and_c_held_and_d_hanging_up_idles_only_its_leg()
{
    let mut scene = Scene::two_calls().await;
    let [x1, x2] = scene.legs;
    eventually("the first hold", Duration::from_secs(5), || {
        scene.c.remote_held()
    })
    .await;
    scene.bridge.merge(&[x1, x2]).unwrap();
    eventually("merged audio", SETTLE, || {
        present(&scene.c, 800) && present(&scene.d, 600)
    })
    .await;
    scene.bridge.split(x2).unwrap();
    eventually("D hears 1000 and not 600", SETTLE, || {
        present(&scene.d, 1000) && absent(&scene.d, 600)
    })
    .await;
    eventually("C hears neither 800 nor 1000, and is held", SETTLE, || {
        absent(&scene.c, 800) && absent(&scene.c, 1000) && scene.c.remote_held()
    })
    .await;
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert!(
        present(&scene.d, 1000) && absent(&scene.d, 600),
        "D after the settle"
    );
    assert!(
        absent(&scene.c, 800) && absent(&scene.c, 1000) && scene.c.remote_held(),
        "C after the settle"
    );
    println!(
        "MEASURED D 600/1000 = {:.0}/{:.0}; C 800/1000 = {:.0}/{:.0}",
        scene.d.power(600),
        scene.d.power(1000),
        scene.c.power(800),
        scene.c.power(1000)
    );
    let call = scene.d.phone.current_call().expect("D is in a call");
    scene.d.phone.hang_up(call).unwrap();
    until("D", &mut scene.d.events, |e| {
        matches!(e, PhoneEvent::Ended { .. })
    })
    .await;
    eventually("X2 Idle", Duration::from_secs(5), || {
        scene.bridge.mode(x2) == Some(LegMode::Idle)
    })
    .await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(scene.bridge.mode(x1), Some(LegMode::Held));
    assert!(scene.c.remote_held(), "C's call stays held");
}

/// Whether the first call of `phone` is held by us on SIP.
fn held_on_sip(phone: &PhoneHandle) -> bool {
    phone.state().calls.first().is_some_and(|c| c.held)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_merge_split_merge_with_no_wait_ends_merged_and_resumed_on_sip() {
    let scene = Scene::two_calls().await;
    let [x1, x2] = scene.legs;
    eventually("the first hold", Duration::from_secs(5), || {
        scene.c.remote_held()
    })
    .await;
    scene.bridge.merge(&[x1, x2]).unwrap();
    scene.bridge.split(x2).unwrap();
    scene.bridge.merge(&[x1, x2]).unwrap();
    eventually(
        "neither X held on SIP, neither C nor D remote-held, C hears D",
        Duration::from_secs(5),
        || {
            !held_on_sip(&scene.x[0])
                && !held_on_sip(&scene.x[1])
                && !scene.c.remote_held()
                && !scene.d.remote_held()
                && present(&scene.c, 800)
        },
    )
    .await;
    assert_eq!(scene.bridge.mode(x1), Some(LegMode::Merged));
    assert_eq!(scene.bridge.mode(x2), Some(LegMode::Merged));
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert!(
        !held_on_sip(&scene.x[0]) && !scene.c.remote_held() && present(&scene.c, 800),
        "after the settle"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn focus_x1_then_x2_with_no_wait_ends_with_only_x1_held_on_sip() {
    let scene = Scene::two_calls().await;
    let [x1, x2] = scene.legs;
    eventually("the first hold", Duration::from_secs(5), || {
        scene.c.remote_held()
    })
    .await;
    scene.bridge.focus(x1).unwrap();
    scene.bridge.focus(x2).unwrap();
    eventually(
        "C remote-held, D not, X1 held and X2 not on SIP",
        Duration::from_secs(5),
        || {
            scene.c.remote_held()
                && !scene.d.remote_held()
                && held_on_sip(&scene.x[0])
                && !held_on_sip(&scene.x[1])
        },
    )
    .await;
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert!(
        scene.c.remote_held() && !scene.d.remote_held(),
        "after the settle"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_held_leg_whose_far_end_hangs_up_idles_and_gets_no_hold_or_resume() {
    let mut scene = Scene::two_calls().await;
    let [x1, _] = scene.legs;
    eventually("the first hold", Duration::from_secs(5), || {
        scene.c.remote_held()
    })
    .await;
    let call = scene.c.phone.current_call().expect("C is in a call");
    scene.c.phone.hang_up(call).unwrap();
    until("C", &mut scene.c.events, |e| {
        matches!(e, PhoneEvent::Ended { .. })
    })
    .await;
    until("X1", &mut scene.x_events[0], |e| {
        matches!(e, PhoneEvent::Ended { .. })
    })
    .await;
    eventually("X1 Idle", Duration::from_secs(5), || {
        scene.bridge.mode(x1) == Some(LegMode::Idle)
    })
    .await;
    // Nothing about hold reaches X1 afterwards, and X2 is not disturbed.
    let quiet = tokio::time::timeout(Duration::from_millis(800), async {
        loop {
            match scene.x_events[0].recv().await {
                Some(
                    PhoneEvent::Held { .. }
                    | PhoneEvent::Resumed { .. }
                    | PhoneEvent::HoldFailed { .. },
                ) => return true,
                Some(_) => {}
                None => return false,
            }
        }
    })
    .await;
    assert!(
        quiet.is_err(),
        "a hold event reached X1 after its call ended"
    );
    assert!(scene.x[0].state().calls.is_empty());
    assert!(!held_on_sip(&scene.x[1]) && !scene.d.remote_held());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn dropping_the_bridge_and_every_handle_stops_every_phone() {
    let Scene {
        bridge,
        clock,
        microphone,
        pump,
        _stop,
        legs: _,
        x,
        x_events,
        c,
        d,
        _proxy,
    } = Scene::two_calls().await;
    microphone.store(false, Ordering::SeqCst);
    pump.unwrap().join().unwrap();
    drop(clock);
    drop(bridge);
    // The Plain phones are not on the bridge: they stop with their own handles.
    let Plain {
        phone: c_phone,
        events: c_events,
        ..
    } = c;
    let Plain {
        phone: d_phone,
        events: d_events,
        ..
    } = d;
    drop(c_phone);
    drop(d_phone);
    drop(x);
    let mut all: Vec<_> = x_events.into_iter().collect();
    all.extend([c_events, d_events]);
    for (i, mut events) in all.into_iter().enumerate() {
        let ended = tokio::time::timeout(Duration::from_secs(5), async {
            while events.recv().await.is_some() {}
        })
        .await;
        assert!(
            ended.is_ok(),
            "the event stream of phone {i} did not end within 5 s"
        );
    }
}

// ---- Gates for promises that had none (M13.3) ----

/// T1 of the tests below: a request that gets no final answer ends its call after 64 * T1 (3.2 s),
/// so that a busy machine does not.
const T1: Duration = Duration::from_millis(50);

fn timers() -> Timers {
    Timers {
        t1: T1,
        t2: T1 * 4,
        t4: T1 * 2,
    }
}

/// A user name that no other phone has, in this process or another: a phone that stops when its
/// test is over unregisters, and the port of its proxy may be that of the next test's proxy.
fn unique(user: &str) -> String {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    // It ends in a letter, so that none is the beginning of another.
    format!("{user}p{}n{n}x", std::process::id())
}

/// The Bridge's microphone: a 1000 Hz tone, until it is dropped.
struct Mic {
    running: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Mic {
    fn start(bridge: &Bridge) -> Mic {
        let running = Arc::new(AtomicBool::new(true));
        let (alive, feed) = (running.clone(), bridge.microphone());
        let thread = std::thread::spawn(move || {
            let mut tone = Tone::new(1000, 8000, 8000);
            let mut next = Instant::now();
            while alive.load(Ordering::SeqCst) {
                let mut frame = [0i16; FRAME_SAMPLES];
                tone.fill(&mut frame);
                feed.push(&frame);
                next += Duration::from_millis(20);
                std::thread::sleep(next.saturating_duration_since(Instant::now()));
            }
        });
        Mic {
            running,
            thread: Some(thread),
        }
    }
}

impl Drop for Mic {
    fn drop(&mut self) {
        self.running.store(false, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// A phone on a leg of the Bridge, with a counter of the pictures decoded from its far end.
struct Bridged {
    user: String,
    leg: LegId,
    phone: PhoneHandle,
    events: UnboundedReceiver<PhoneEvent>,
    pictures: Arc<AtomicUsize>,
}

async fn bridged(bridge: &Bridge, name: &str, port: u16) -> Bridged {
    let user = unique(name);
    let leg = bridge.add_leg();
    let pictures = Arc::new(AtomicUsize::new(0));
    let counted = pictures.clone();
    let video_tap: VideoTap = Arc::new(move |_: &Frame| {
        counted.fetch_add(1, Ordering::SeqCst);
    });
    let media = PhoneMedia {
        audio_feed: leg.feed.clone(),
        audio_tap: Some(leg.tap.clone()),
        video_feed: VideoFeed::new(),
        video_tap: Some(video_tap),
    };
    let (phone, mut events) = start_phone_with(&user, port, media, timers()).await;
    until(&user, &mut events, |e| {
        matches!(e, PhoneEvent::Registered { .. })
    })
    .await;
    phone.set_inputs(AudioInput::Feed, VideoInput::Synthetic);
    bridge.attach(leg.id, phone.clone());
    let events = forward_events(bridge.clone(), leg.id, events).await;
    Bridged {
        user,
        leg: leg.id,
        phone,
        events,
        pictures,
    }
}

/// A far end with a user name of its own: sends `hz` and, when it has video, the synthetic camera.
async fn far(name: &str, port: u16, hz: u32, video: bool) -> (String, Plain) {
    let user = unique(name);
    let input = if video {
        VideoInput::Synthetic
    } else {
        VideoInput::Feed
    };
    let plain = plain_with(&user, port, hz, input, timers()).await;
    (user, plain)
}

/// `far` calls `x`, which answers.
async fn far_calls(far: &Plain, x: &mut Bridged, video: bool) {
    far.phone.dial(&x.user, video).unwrap();
    let PhoneEvent::Incoming { call, .. } = until(&x.user, &mut x.events, |e| {
        matches!(e, PhoneEvent::Incoming { .. })
    })
    .await
    else {
        unreachable!()
    };
    x.phone.answer(call, video).unwrap();
    until(&x.user, &mut x.events, |e| {
        matches!(e, PhoneEvent::Answered { .. })
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn merging_four_calls_lets_each_far_end_hear_the_other_three_and_the_microphone_never_itself()
{
    let proxy = TestProxy::start(0).unwrap();
    let port = proxy.addr().port();
    let bridge = Bridge::new(Arc::new(|_| {}));
    let _clock = bridge.start_clock();
    let _mic = Mic::start(&bridge);
    let own = [600, 800, 1200, 1400];
    let mut ends = Vec::new();
    let mut xs = Vec::new();
    for (i, hz) in own.into_iter().enumerate() {
        let (_, end) = far(&format!("20{i}"), port, hz, false).await;
        let mut x = bridged(&bridge, &format!("10{i}"), port).await;
        far_calls(&end, &mut x, false).await;
        ends.push(end);
        xs.push(x);
    }
    let legs: Vec<LegId> = xs.iter().map(|x| x.leg).collect();
    bridge.merge(&legs).unwrap();
    // Every far end hears the three others and the microphone, and not its own tone.
    let hears_the_conference = || {
        ends.iter().enumerate().all(|(i, end)| {
            [600, 800, 1200, 1400, 1000].into_iter().all(|tone| {
                if tone == own[i] {
                    absent(end, tone)
                } else {
                    present(end, tone)
                }
            })
        }) && ends.iter().all(|end| !end.remote_held())
    };
    eventually(
        "every far end hears the other three and the microphone, not itself",
        Duration::from_secs(8),
        hears_the_conference,
    )
    .await;
    tokio::time::sleep(Duration::from_millis(600)).await;
    for (i, end) in ends.iter().enumerate() {
        for tone in [600, 800, 1200, 1400, 1000] {
            println!("MEASURED far end {i} {tone} Hz = {:.0}", end.power(tone));
        }
    }
    assert!(hears_the_conference(), "after the settle");
    for x in &xs {
        assert_eq!(bridge.mode(x.leg), Some(LegMode::Merged));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn merged_calls_with_video_carry_pictures_both_ways() {
    let proxy = TestProxy::start(0).unwrap();
    let port = proxy.addr().port();
    let bridge = Bridge::new(Arc::new(|_| {}));
    let _clock = bridge.start_clock();
    let _mic = Mic::start(&bridge);
    let (_, c) = far("2000", port, 600, true).await;
    let (_, d) = far("2001", port, 800, true).await;
    let mut x1 = bridged(&bridge, "1000", port).await;
    let mut x2 = bridged(&bridge, "1001", port).await;
    far_calls(&c, &mut x1, true).await;
    far_calls(&d, &mut x2, true).await;
    // The second call held the first: no picture goes out of X1 until the merge.
    bridge.merge(&[x1.leg, x2.leg]).unwrap();
    let counts = || {
        [&c.pictures, &d.pictures, &x1.pictures, &x2.pictures]
            .map(|pictures| pictures.load(Ordering::SeqCst))
    };
    let before = counts();
    // Both ways, on both calls: each far end gets pictures from its bridged phone and each
    // bridged phone gets pictures from its far end, after the merge.
    eventually(
        "pictures both ways on both merged calls",
        Duration::from_secs(10),
        || {
            counts()
                .iter()
                .zip(before)
                .all(|(now, then)| *now >= then + 10)
        },
    )
    .await;
    println!("MEASURED pictures before {before:?}, after {:?}", counts());
    assert_eq!(bridge.mode(x1.leg), Some(LegMode::Merged));
    assert_eq!(bridge.mode(x2.leg), Some(LegMode::Merged));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_outgoing_second_call_holds_the_first_when_it_is_answered_and_not_before() {
    let proxy = TestProxy::start(0).unwrap();
    let port = proxy.addr().port();
    let bridge = Bridge::new(Arc::new(|_| {}));
    let _clock = bridge.start_clock();
    let _mic = Mic::start(&bridge);
    let (_, c) = far("2000", port, 600, false).await;
    let (d_user, mut d) = far("2001", port, 800, false).await;
    let mut x1 = bridged(&bridge, "1000", port).await;
    let x2 = bridged(&bridge, "1001", port).await;
    far_calls(&c, &mut x1, false).await;
    eventually("C hears the microphone", Duration::from_secs(5), || {
        present(&c, 1000)
    })
    .await;
    // X2 dials D, which rings: the first call keeps the focus while the second is not answered.
    x2.phone.dial(&d_user, false).unwrap();
    let PhoneEvent::Incoming { call, .. } = until("D", &mut d.events, |e| {
        matches!(e, PhoneEvent::Incoming { .. })
    })
    .await
    else {
        unreachable!()
    };
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(bridge.mode(x1.leg), Some(LegMode::Private), "while D rings");
    assert_eq!(bridge.mode(x2.leg), Some(LegMode::Idle), "while D rings");
    assert!(!c.remote_held(), "C is held while D rings");
    // D answers: the outgoing call takes the focus and the first is held.
    d.phone.answer(call, false).unwrap();
    eventually(
        "X1 held and X2 private, C held on SIP and hearing nothing of the microphone",
        Duration::from_secs(8),
        || {
            bridge.mode(x1.leg) == Some(LegMode::Held)
                && bridge.mode(x2.leg) == Some(LegMode::Private)
                && c.remote_held()
                && !d.remote_held()
                && absent(&c, 1000)
                && present(&d, 1000)
        },
    )
    .await;
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert!(
        bridge.mode(x1.leg) == Some(LegMode::Held)
            && bridge.mode(x2.leg) == Some(LegMode::Private)
            && c.remote_held()
            && !d.remote_held()
            && absent(&c, 1000)
            && present(&d, 1000),
        "after the settle"
    );
    assert!(held_on_sip(&x1.phone) && !held_on_sip(&x2.phone));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn when_one_of_two_merged_calls_ends_the_call_that_is_left_becomes_private() {
    let proxy = TestProxy::start(0).unwrap();
    let port = proxy.addr().port();
    let bridge = Bridge::new(Arc::new(|_| {}));
    let _clock = bridge.start_clock();
    let _mic = Mic::start(&bridge);
    let (_, mut c) = far("2000", port, 600, false).await;
    let (_, d) = far("2001", port, 800, false).await;
    let mut x1 = bridged(&bridge, "1000", port).await;
    let mut x2 = bridged(&bridge, "1001", port).await;
    far_calls(&c, &mut x1, false).await;
    far_calls(&d, &mut x2, false).await;
    bridge.merge(&[x1.leg, x2.leg]).unwrap();
    eventually(
        "both merged, D hears C and the microphone",
        Duration::from_secs(8),
        || {
            bridge.mode(x1.leg) == Some(LegMode::Merged)
                && bridge.mode(x2.leg) == Some(LegMode::Merged)
                && present(&d, 600)
                && present(&d, 1000)
        },
    )
    .await;
    let call = c.phone.current_call().expect("C is in a call");
    c.phone.hang_up(call).unwrap();
    until("C", &mut c.events, |e| {
        matches!(e, PhoneEvent::Ended { .. })
    })
    .await;
    let left_private = || {
        bridge.mode(x1.leg) == Some(LegMode::Idle)
            && bridge.mode(x2.leg) == Some(LegMode::Private)
            && !held_on_sip(&x2.phone)
            && !d.remote_held()
            && present(&d, 1000)
            && absent(&d, 600)
    };
    eventually(
        "X1 idle, X2 private and not held, D hears the microphone and no C",
        Duration::from_secs(8),
        left_private,
    )
    .await;
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert!(left_private(), "after the settle");
    // What was routed to X1 has nothing to do with the call that is left.
    assert!(x1.phone.state().calls.is_empty());
}
