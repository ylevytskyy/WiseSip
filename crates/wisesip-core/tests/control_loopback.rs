//! Calls that take commands, over real loopback sockets: two real `Client`s, each on its own UDP
//! socket, with a minimal proxy between them so that the SIP and the RTP are the real ones. One
//! side runs a controlled loop (outgoing or listening) and the test is its user; the other is
//! the ordinary scripted CLI side.

use std::{net::SocketAddr, sync::Arc, time::Duration};
use tokio::{
    net::UdpSocket,
    sync::{Notify, mpsc},
    task::JoinHandle,
};
use wisesip_core::{
    Account, AudioSinkSpec, AudioSource, AudioSourceSpec, CallCommand, CallError, CallOptions,
    CallProgress, CallReport, CallSnapshot, Client, ControlProgress, Driver, EndReason,
    ListenError, ListenExit, ListenOptions, ListenProgress, LiveMedia, RegistrationHandle,
    Transport, UdpTransport, VideoIo, VideoOptions, VideoSource,
};
use wisesip_sip::{Method, Response, SipMessage, parse, timers::Timers};

const LOOPBACK: &str = "127.0.0.1:0";
/// How long a test waits for something it has told the call to do.
const WAIT: Duration = Duration::from_secs(10);

fn fast_timers() -> Timers {
    Timers {
        t1: Duration::from_millis(20),
        t2: Duration::from_millis(80),
        t4: Duration::from_millis(40),
    }
}

// ---- two real clients through a proxy ----------------------------------------------------

/// A registrar that is also a proxy for two parties: it answers REGISTER itself and hands every
/// other message to the registered party that did not send it.
struct Proxy {
    addr: SocketAddr,
}

async fn proxy() -> Proxy {
    let sock = UdpSocket::bind(LOOPBACK).await.unwrap();
    let addr = sock.local_addr().unwrap();
    tokio::spawn(async move {
        let mut parties: Vec<SocketAddr> = Vec::new();
        let mut buf = vec![0u8; 65535];
        loop {
            let (n, from) = sock.recv_from(&mut buf).await.unwrap();
            let Ok(message) = parse(&buf[..n]) else {
                continue;
            };
            match message {
                SipMessage::Request(req) if req.method == Method::Register => {
                    if !parties.contains(&from) {
                        parties.push(from);
                    }
                    let mut ok = Response::for_request(&req, 200, "OK");
                    let asked = req.headers.get("Expires").unwrap_or("300");
                    ok.headers.push("Expires", asked.min("300"));
                    sock.send_to(&SipMessage::Response(ok).to_bytes(), from)
                        .await
                        .unwrap();
                }
                _ => {
                    if let Some(to) = parties.iter().find(|p| **p != from) {
                        sock.send_to(&buf[..n], to).await.unwrap();
                    }
                }
            }
        }
    });
    Proxy { addr }
}

fn account(user: &str, proxy: &Proxy) -> Account {
    Account {
        outbound_proxy: None,
        user: user.into(),
        password: "secret".into(),
        domain: "127.0.0.1".into(),
        port: proxy.addr.port(),
        transport: Transport::Udp,
    }
}

async fn client() -> Client {
    let t = UdpTransport::bind(LOOPBACK.parse().unwrap()).await.unwrap();
    Client::new(Driver::start_with_timers(t, fast_timers()))
}

fn video_options(enabled: bool) -> VideoOptions {
    VideoOptions {
        source: if enabled {
            VideoSource::Camera
        } else {
            VideoSource::None
        },
        ..VideoOptions::default()
    }
}

fn live() -> LiveMedia {
    LiveMedia {
        audio_source: Arc::new(|| AudioSource::open(&AudioSourceSpec::Tone(440)).unwrap()),
        audio_tap: None,
        video: VideoIo::default(),
    }
}

/// Take items from `rx` until one satisfies `done`; returns every item taken, that one last.
async fn until<T: std::fmt::Debug>(
    rx: &mut mpsc::UnboundedReceiver<T>,
    done: impl Fn(&T) -> bool,
) -> Vec<T> {
    let mut seen = Vec::new();
    loop {
        let item = tokio::time::timeout(WAIT, rx.recv())
            .await
            .unwrap_or_else(|_| panic!("timed out; saw {seen:?}"))
            .unwrap_or_else(|| panic!("closed; saw {seen:?}"));
        let last = done(&item);
        seen.push(item);
        if last {
            return seen;
        }
    }
}

// ---- the scripted side: a listener that answers at once ------------------------------------

struct Listener {
    task: JoinHandle<()>,
    progress: mpsc::UnboundedReceiver<ListenProgress>,
    stop: Arc<Notify>,
}

/// An auto-answering listener for 1003 that rings `answer_after` first, and takes one call.
async fn listener(proxy: &Proxy, answer_after: Duration, video: bool) -> Listener {
    let (progress, mut steps) = mpsc::unbounded_channel();
    let stop = Arc::new(Notify::new());
    let stopped = stop.clone();
    let listening = client().await;
    let account = account("1003", proxy);
    let task = tokio::spawn(async move {
        let _ = listening
            .listen_with_video(
                account,
                ListenOptions {
                    auto_answer: true,
                    answer_after,
                    reject: None,
                    reject_after: Duration::ZERO,
                    max_calls: Some(1),
                    audio_source: AudioSourceSpec::Tone(880),
                    audio_sink: AudioSinkSpec::Null,
                    media_timeout: wisesip_core::DEFAULT_MEDIA_TIMEOUT,
                    dtmf: String::new(),
                    dtmf_at: Duration::ZERO,
                    hold_at: None,
                    hold_for: Duration::ZERO,
                    session_expires: None,
                },
                video_options(video),
                async move { stopped.notified().await },
                progress,
            )
            .await;
    });
    until(&mut steps, |p| matches!(p, ListenProgress::Listening)).await;
    Listener {
        task,
        progress: steps,
        stop,
    }
}

impl Listener {
    async fn finish(mut self) -> Vec<ListenProgress> {
        let seen = until(&mut self.progress, |p| {
            matches!(
                p,
                ListenProgress::Ended(_) | ListenProgress::Cancelled { .. }
            )
        })
        .await;
        self.stop.notify_one();
        let _ = tokio::time::timeout(WAIT, self.task).await;
        seen
    }
}

// ---- the controlled side: an outgoing call -------------------------------------------------

struct Caller {
    control: mpsc::UnboundedSender<CallCommand>,
    progress: mpsc::UnboundedReceiver<CallProgress>,
    task: JoinHandle<(Result<CallReport, CallError>, bool)>,
}

async fn caller(proxy: &Proxy, video: bool, media_timeout: Duration) -> Caller {
    let client = client().await;
    let account = account("1001", proxy);
    let registration: RegistrationHandle = client.keep_registered(account.clone()).await.unwrap();
    let (control, mut commands) = mpsc::unbounded_channel();
    let (progress, steps) = mpsc::unbounded_channel();
    let task = tokio::spawn(async move {
        let outcome = client
            .call_controlled(
                account,
                CallOptions {
                    target: "1003".into(),
                    // A controlled call has no duration.
                    duration: Duration::ZERO,
                    audio_source: AudioSourceSpec::Null,
                    audio_sink: AudioSinkSpec::Null,
                    media_timeout,
                    dtmf: String::new(),
                    dtmf_at: Duration::ZERO,
                    hold_at: None,
                    hold_for: Duration::ZERO,
                    session_expires: None,
                    cancel_after: None,
                    answer_timeout: wisesip_core::DEFAULT_ANSWER_TIMEOUT,
                },
                video_options(video),
                live(),
                &mut commands,
                &progress,
            )
            .await;
        drop(registration);
        outcome
    });
    Caller {
        control,
        progress: steps,
        task,
    }
}

impl Caller {
    /// The call's counters, asked of the call that runs.
    async fn snapshot(&self) -> CallSnapshot {
        let (reply, answer) = tokio::sync::oneshot::channel();
        self.send(CallCommand::Snapshot(reply));
        tokio::time::timeout(WAIT, answer)
            .await
            .expect("the call answers a snapshot")
            .expect("the call is up")
    }

    fn send(&self, command: CallCommand) {
        self.control.send(command).expect("the call is running");
    }

    async fn finish(self) -> (Result<CallReport, CallError>, bool) {
        tokio::time::timeout(WAIT, self.task)
            .await
            .expect("the call ends")
            .unwrap()
    }
}

#[tokio::test]
async fn a_hold_then_a_resume_on_an_answered_outgoing_call_show_held_then_resumed_here_and_remote_hold_then_remote_resume_there_and_a_second_hold_changes_nothing()
 {
    let proxy = proxy().await;
    let far = listener(&proxy, Duration::ZERO, false).await;
    let mut near = caller(&proxy, false, wisesip_core::DEFAULT_MEDIA_TIMEOUT).await;
    until(&mut near.progress, |p| {
        matches!(p, CallProgress::Answered { .. })
    })
    .await;

    near.send(CallCommand::Hold);
    until(&mut near.progress, |p| matches!(p, CallProgress::Held)).await;
    // Held already: this one changes nothing. A re-INVITE would show within a few round trips.
    near.send(CallCommand::Hold);
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(near.progress.try_recv().is_err(), "a second hold went out");
    near.send(CallCommand::Resume);
    until(&mut near.progress, |p| matches!(p, CallProgress::Resumed)).await;
    near.send(CallCommand::HangUp);
    let (result, _) = near.finish().await;
    let report = result.expect("the call ends cleanly");
    assert_eq!(report.holds, 1, "{report:?}");

    let far_steps = far.finish().await;
    let marks: Vec<_> = far_steps
        .iter()
        .filter(|p| matches!(p, ListenProgress::RemoteHold | ListenProgress::RemoteResume))
        .collect();
    assert_eq!(
        marks,
        [&ListenProgress::RemoteHold, &ListenProgress::RemoteResume],
        "{far_steps:?}"
    );
}

#[tokio::test]
async fn a_hang_up_on_an_outgoing_call_that_rings_cancels_it_and_the_far_end_reports_cancelled() {
    let proxy = proxy().await;
    let far = listener(&proxy, Duration::from_secs(30), false).await;
    let mut near = caller(&proxy, false, wisesip_core::DEFAULT_MEDIA_TIMEOUT).await;
    until(&mut near.progress, |p| matches!(p, CallProgress::Ringing)).await;

    near.send(CallCommand::HangUp);
    let (result, stop) = near.finish().await;
    assert!(matches!(result, Err(CallError::Cancelled)), "{result:?}");
    assert!(!stop);
    let far_steps = far.finish().await;
    assert!(
        matches!(far_steps.last(), Some(ListenProgress::Cancelled { .. })),
        "{far_steps:?}"
    );
}

#[tokio::test]
async fn a_hang_up_on_an_answered_outgoing_call_ends_it_with_a_local_bye_here_and_a_remote_bye_there()
 {
    let proxy = proxy().await;
    let far = listener(&proxy, Duration::ZERO, false).await;
    let mut near = caller(&proxy, false, wisesip_core::DEFAULT_MEDIA_TIMEOUT).await;
    until(&mut near.progress, |p| {
        matches!(p, CallProgress::Answered { .. })
    })
    .await;

    near.send(CallCommand::HangUp);
    let (result, stop) = near.finish().await;
    assert_eq!(
        result.expect("a call that ended").reason,
        EndReason::LocalBye
    );
    assert!(!stop);
    let far_steps = far.finish().await;
    let Some(ListenProgress::Ended(report)) = far_steps.last() else {
        panic!("{far_steps:?}");
    };
    assert_eq!(report.reason, EndReason::RemoteBye);
}

#[tokio::test]
async fn digits_sent_on_command_arrive_at_the_far_end() {
    let proxy = proxy().await;
    let far = listener(&proxy, Duration::ZERO, false).await;
    let mut near = caller(&proxy, false, wisesip_core::DEFAULT_MEDIA_TIMEOUT).await;
    until(&mut near.progress, |p| {
        matches!(p, CallProgress::Answered { .. })
    })
    .await;

    near.send(CallCommand::Dtmf("5".into()));
    // A digit is about ten packets of 20 ms and a gap.
    tokio::time::sleep(Duration::from_millis(1500)).await;
    near.send(CallCommand::HangUp);
    let (result, _) = near.finish().await;
    assert_eq!(result.expect("a call that ended").dtmf_sent, "5");
    let far_steps = far.finish().await;
    let Some(ListenProgress::Ended(report)) = far_steps.last() else {
        panic!("{far_steps:?}");
    };
    assert_eq!(report.dtmf_received, "5");
}

#[tokio::test]
async fn a_hold_on_command_outlasts_the_media_limit_and_a_resume_on_command_takes_it_off_hold() {
    let proxy = proxy().await;
    let far = listener(&proxy, Duration::ZERO, false).await;
    // One second of silence from the far end would end a call that is not held.
    let mut near = caller(&proxy, false, Duration::from_secs(1)).await;
    until(&mut near.progress, |p| {
        matches!(p, CallProgress::Answered { .. })
    })
    .await;

    near.send(CallCommand::Hold);
    until(&mut near.progress, |p| matches!(p, CallProgress::Held)).await;
    tokio::time::sleep(Duration::from_millis(2500)).await;
    let held = near.snapshot().await;
    assert!(held.held && !held.remote_held, "{held:?}");

    near.send(CallCommand::Resume);
    until(&mut near.progress, |p| matches!(p, CallProgress::Resumed)).await;
    let resumed = near.snapshot().await;
    assert!(!resumed.held, "{resumed:?}");
    near.send(CallCommand::HangUp);
    let (result, _) = near.finish().await;
    assert_eq!(
        result.expect("a call that ended").reason,
        EndReason::LocalBye
    );
    far.finish().await;
}

#[tokio::test]
async fn a_dropped_control_sender_is_no_more_commands_and_not_a_hang_up() {
    let proxy = proxy().await;
    let far = listener(&proxy, Duration::ZERO, false).await;
    let mut near = caller(&proxy, false, wisesip_core::DEFAULT_MEDIA_TIMEOUT).await;
    until(&mut near.progress, |p| {
        matches!(p, CallProgress::Answered { .. })
    })
    .await;

    let Caller { control, task, .. } = near;
    drop(control);
    tokio::time::sleep(Duration::from_millis(1000)).await;
    assert!(!task.is_finished(), "the call ended with its sender");
    // The far end hangs up: a call without a sender still ends with the far end.
    far.stop.notify_one();
    let (result, _) = tokio::time::timeout(WAIT, task)
        .await
        .expect("the call ends with the far end")
        .unwrap();
    assert_eq!(
        result.expect("a call that ended").reason,
        EndReason::RemoteBye
    );
}

// ---- the controlled side: a listener that rings until told ---------------------------------

struct Manual {
    control: mpsc::UnboundedSender<CallCommand>,
    progress: mpsc::UnboundedReceiver<ControlProgress>,
    task: JoinHandle<Result<ListenExit, ListenError>>,
}

/// A listener for 1003 that takes commands; `video` says whether it can take video.
async fn manual(proxy: &Proxy, video: bool) -> Manual {
    let client = client().await;
    let mut registration = client
        .keep_registered(account("1003", proxy))
        .await
        .unwrap();
    let (control, mut commands) = mpsc::unbounded_channel();
    let (progress, mut steps) = mpsc::unbounded_channel();
    let task = tokio::spawn(async move {
        let options = ListenOptions {
            auto_answer: false,
            answer_after: Duration::ZERO,
            reject: None,
            reject_after: Duration::ZERO,
            max_calls: None,
            audio_source: AudioSourceSpec::Null,
            audio_sink: AudioSinkSpec::Null,
            media_timeout: wisesip_core::DEFAULT_MEDIA_TIMEOUT,
            dtmf: String::new(),
            dtmf_at: Duration::ZERO,
            hold_at: None,
            hold_for: Duration::ZERO,
            session_expires: None,
        };
        client
            .listen_controlled(
                "1003",
                &options,
                &video_options(video),
                &live(),
                &mut commands,
                &mut registration,
                &progress,
            )
            .await
    });
    until(&mut steps, |p| {
        matches!(p, ControlProgress::Listen(ListenProgress::Listening))
    })
    .await;
    Manual {
        control,
        progress: steps,
        task,
    }
}

impl Manual {
    fn send(&self, command: CallCommand) {
        self.control.send(command).expect("the listener is running");
    }

    async fn exit(self) -> Result<ListenExit, ListenError> {
        tokio::time::timeout(WAIT, self.task)
            .await
            .expect("the listener returns")
            .unwrap()
    }
}

fn is(progress: &ControlProgress, wanted: ListenProgress) -> bool {
    matches!(progress, ControlProgress::Listen(p) if *p == wanted)
}

#[tokio::test]
async fn a_call_to_a_listener_that_takes_commands_rings_and_says_who_calls_and_is_not_answered_before_answer()
 {
    let proxy = proxy().await;
    let mut far = manual(&proxy, false).await;
    let mut near = caller(&proxy, false, wisesip_core::DEFAULT_MEDIA_TIMEOUT).await;

    let seen = until(&mut far.progress, |p| {
        matches!(p, ControlProgress::Incoming { .. })
    })
    .await;
    let Some(ControlProgress::Incoming { from, video, .. }) = seen.last() else {
        panic!("{seen:?}");
    };
    assert!(from.contains("1001"), "{from}");
    assert!(!video);
    // It rings: the caller hears that, and no answer comes by itself.
    until(&mut near.progress, |p| matches!(p, CallProgress::Ringing)).await;
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert!(
        !std::iter::from_fn(|| near.progress.try_recv().ok())
            .any(|p| matches!(p, CallProgress::Answered { .. })),
        "answered before the command"
    );

    far.send(CallCommand::Answer { video: false });
    until(&mut near.progress, |p| {
        matches!(p, CallProgress::Answered { .. })
    })
    .await;
    until(&mut far.progress, |p| {
        matches!(p, ControlProgress::Listen(ListenProgress::Answered { .. }))
    })
    .await;
    near.send(CallCommand::HangUp);
    near.finish().await.0.expect("a call that ended");
}

#[tokio::test]
async fn a_reject_answers_603_and_the_caller_is_refused() {
    let proxy = proxy().await;
    let mut far = manual(&proxy, false).await;
    let near = caller(&proxy, false, wisesip_core::DEFAULT_MEDIA_TIMEOUT).await;
    until(&mut far.progress, |p| {
        matches!(p, ControlProgress::Incoming { .. })
    })
    .await;

    far.send(CallCommand::Reject);
    let (result, _) = near.finish().await;
    assert!(
        matches!(result, Err(CallError::Rejected { status: 603, .. })),
        "{result:?}"
    );
    until(&mut far.progress, |p| {
        matches!(
            p,
            ControlProgress::Listen(ListenProgress::Rejected { status: 603, .. })
        )
    })
    .await;
}

#[tokio::test]
async fn a_caller_that_cancels_a_call_that_rings_for_a_command_ends_it_and_the_listener_goes_on() {
    let proxy = proxy().await;
    let mut far = manual(&proxy, false).await;
    let near = caller(&proxy, false, wisesip_core::DEFAULT_MEDIA_TIMEOUT).await;
    until(&mut far.progress, |p| {
        matches!(p, ControlProgress::Incoming { .. })
    })
    .await;

    near.send(CallCommand::HangUp);
    let (result, _) = near.finish().await;
    assert!(matches!(result, Err(CallError::Cancelled)), "{result:?}");
    until(&mut far.progress, |p| {
        matches!(p, ControlProgress::Listen(ListenProgress::Cancelled { .. }))
    })
    .await;
    // Nothing rings now: a dial is handed back.
    far.send(CallCommand::Dial {
        target: "1001".into(),
        video: false,
        call: None,
    });
    assert_eq!(
        far.exit().await.unwrap(),
        ListenExit::Dial {
            target: "1001".into(),
            video: false,
            call: None,
        }
    );
}

/// Ask the call behind `control` for its counters until `enough` says they are.
async fn snapshot_until(
    control: &mpsc::UnboundedSender<CallCommand>,
    enough: impl Fn(&CallSnapshot) -> bool,
) -> CallSnapshot {
    let give_up = tokio::time::Instant::now() + WAIT;
    loop {
        let (reply, answer) = tokio::sync::oneshot::channel();
        control.send(CallCommand::Snapshot(reply)).unwrap();
        let counters = tokio::time::timeout(WAIT, answer)
            .await
            .expect("the call answers a snapshot")
            .expect("a call is up");
        if enough(&counters) {
            return counters;
        }
        assert!(
            tokio::time::Instant::now() < give_up,
            "the counters never got there: {counters:?}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// An answered call from 1001 (audio and video offered) to a listener that takes commands.
async fn video_call(answer_with_video: bool) -> (Caller, Manual) {
    let proxy = proxy().await;
    let mut far = manual(&proxy, true).await;
    let mut near = caller(&proxy, true, wisesip_core::DEFAULT_MEDIA_TIMEOUT).await;
    let seen = until(&mut far.progress, |p| {
        matches!(p, ControlProgress::Incoming { .. })
    })
    .await;
    assert!(
        matches!(
            seen.last(),
            Some(ControlProgress::Incoming { video: true, .. })
        ),
        "{seen:?}"
    );
    far.send(CallCommand::Answer {
        video: answer_with_video,
    });
    until(&mut near.progress, |p| {
        matches!(p, CallProgress::Answered { .. })
    })
    .await;
    (near, far)
}

#[tokio::test]
async fn an_answer_without_video_to_an_offer_with_video_makes_an_audio_only_call() {
    let (near, mut far) = video_call(false).await;
    let here = snapshot_until(&near.control, |s| s.audio.received > 0).await;
    assert!(here.video.is_none(), "{here:?}");
    let there = snapshot_until(&far.control, |s| s.audio.received > 0).await;
    assert!(there.video.is_none(), "{there:?}");

    near.send(CallCommand::HangUp);
    let report = near.finish().await.0.expect("a call that ended");
    assert!(report.video.is_none(), "{report:?}");
    let seen = until(&mut far.progress, |p| {
        matches!(p, ControlProgress::Listen(ListenProgress::Ended(_)))
    })
    .await;
    let Some(ControlProgress::Listen(ListenProgress::Ended(report))) = seen.last() else {
        panic!("{seen:?}");
    };
    assert!(report.video.is_none(), "{report:?}");
}

#[tokio::test]
async fn a_snapshot_of_a_running_video_call_counts_audio_received_and_pictures_decoded_on_both_sides()
 {
    let (near, far) = video_call(true).await;
    let counted =
        |s: &CallSnapshot| s.audio.received > 0 && s.video.is_some_and(|v| v.frames_decoded > 0);
    let here = snapshot_until(&near.control, counted).await;
    assert!(
        here.audio_rtp_sent > 0 && !here.held && !here.remote_held,
        "{here:?}"
    );
    snapshot_until(&far.control, counted).await;

    near.send(CallCommand::HangUp);
    let report = near.finish().await.0.expect("a call that ended");
    assert!(report.video.is_some(), "{report:?}");
}

#[tokio::test]
async fn a_listener_without_video_says_the_offer_has_none_we_can_take() {
    let proxy = proxy().await;
    let mut far = manual(&proxy, false).await;
    let near = caller(&proxy, true, wisesip_core::DEFAULT_MEDIA_TIMEOUT).await;
    let seen = until(&mut far.progress, |p| {
        matches!(p, ControlProgress::Incoming { .. })
    })
    .await;
    assert!(
        matches!(
            seen.last(),
            Some(ControlProgress::Incoming { video: false, .. })
        ),
        "{seen:?}"
    );
    near.send(CallCommand::HangUp);
    near.finish().await.0.unwrap_err();
}

#[tokio::test]
async fn a_listener_that_holds_and_resumes_on_command_shows_held_and_resumed_and_the_caller_remote_hold_and_remote_resume()
 {
    let (mut near, mut far) = video_call(false).await;
    far.send(CallCommand::Hold);
    until(&mut far.progress, |p| is(p, ListenProgress::Held)).await;
    until(&mut near.progress, |p| {
        matches!(p, CallProgress::RemoteHold)
    })
    .await;
    far.send(CallCommand::Resume);
    until(&mut far.progress, |p| is(p, ListenProgress::Resumed)).await;
    until(&mut near.progress, |p| {
        matches!(p, CallProgress::RemoteResume)
    })
    .await;
    near.send(CallCommand::HangUp);
    near.finish().await.0.expect("a call that ended");
}

#[tokio::test]
async fn a_listener_that_hangs_up_on_command_ends_the_call_with_a_local_bye_and_goes_on_listening()
{
    let (near, mut far) = video_call(false).await;
    far.send(CallCommand::Dtmf("7".into()));
    tokio::time::sleep(Duration::from_millis(1500)).await;
    far.send(CallCommand::HangUp);
    let seen = until(&mut far.progress, |p| {
        matches!(p, ControlProgress::Listen(ListenProgress::Ended(_)))
    })
    .await;
    let Some(ControlProgress::Listen(ListenProgress::Ended(report))) = seen.last() else {
        panic!("{seen:?}");
    };
    assert_eq!(
        (report.reason, report.dtmf_sent.as_str()),
        (EndReason::LocalBye, "7")
    );
    let report = near.finish().await.0.expect("a call that ended");
    assert_eq!(
        (report.reason, report.dtmf_received.as_str()),
        (EndReason::RemoteBye, "7")
    );
    // Idle again, so a dial is handed back.
    far.send(CallCommand::Dial {
        target: "1001".into(),
        video: true,
        call: None,
    });
    assert_eq!(
        far.exit().await.unwrap(),
        ListenExit::Dial {
            target: "1001".into(),
            video: true,
            call: None,
        }
    );
}

#[tokio::test]
async fn a_dial_during_a_call_is_ignored_and_a_stop_hangs_up_then_returns() {
    let (near, mut far) = video_call(false).await;
    far.send(CallCommand::Dial {
        target: "1001".into(),
        video: false,
        call: None,
    });
    // Still up, and still taking commands.
    snapshot_until(&far.control, |s| s.audio.received > 0).await;
    far.send(CallCommand::Stop);
    let seen = until(&mut far.progress, |p| {
        matches!(p, ControlProgress::Listen(ListenProgress::Ended(_)))
    })
    .await;
    let Some(ControlProgress::Listen(ListenProgress::Ended(report))) = seen.last() else {
        panic!("{seen:?}");
    };
    assert_eq!(report.reason, EndReason::LocalBye);
    assert_eq!(far.exit().await.unwrap(), ListenExit::Stop);
    let report = near.finish().await.0.expect("a call that ended");
    assert_eq!(report.reason, EndReason::RemoteBye);
}

#[tokio::test]
async fn a_stop_while_a_call_rings_for_a_command_refuses_it_and_returns() {
    let proxy = proxy().await;
    let mut far = manual(&proxy, false).await;
    let near = caller(&proxy, false, wisesip_core::DEFAULT_MEDIA_TIMEOUT).await;
    until(&mut far.progress, |p| {
        matches!(p, ControlProgress::Incoming { .. })
    })
    .await;
    far.send(CallCommand::Stop);
    assert_eq!(far.exit().await.unwrap(), ListenExit::Stop);
    let (result, _) = near.finish().await;
    assert!(
        matches!(result, Err(CallError::Rejected { status: 480, .. })),
        "{result:?}"
    );
}

#[tokio::test]
async fn a_stop_on_an_outgoing_call_hangs_up_and_says_so() {
    let proxy = proxy().await;
    let far = listener(&proxy, Duration::from_secs(30), false).await;
    let mut near = caller(&proxy, false, wisesip_core::DEFAULT_MEDIA_TIMEOUT).await;
    until(&mut near.progress, |p| matches!(p, CallProgress::Ringing)).await;
    near.send(CallCommand::Stop);
    let (result, stop) = near.finish().await;
    assert!(matches!(result, Err(CallError::Cancelled)), "{result:?}");
    assert!(stop);
    far.finish().await;
}
