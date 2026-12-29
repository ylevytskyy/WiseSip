//! The far end's consent to what we send on the pair that ICE chose (RFC 7675), and what becomes of a
//! call without it. These tests take as long as the real limits do: 15 s until the app is told, 30 s
//! until we stop.

mod scripted;

use scripted::far::{Far, Shake, hold, ice_in, ice_of};
use scripted::*;
use std::{
    ops::Range,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::sync::mpsc;
use wisesip_core::{
    CallOptions, CallProgress, CallReport, EndReason, Ice, IceStream, KeyExchange, ListenProgress,
    MediaEncryption,
};
use wisesip_ice::Role;
use wisesip_sip::Method;

/// What the call told of ICE, and when after its answer.
type Told = Arc<Mutex<Vec<(CallProgress, f32)>>>;

const LONG: Duration = Duration::from_secs(100);

/// A call of ours that lasts until something ends it.
fn options(hold_at: Option<Duration>) -> CallOptions {
    CallOptions {
        duration: LONG,
        media_timeout: Duration::from_secs(5),
        hold_at,
        hold_for: LONG,
        ..call_options()
    }
}

/// Answers of `lines` to every offer, held where the offer holds.
fn taking(lines: Vec<String>) -> Answer {
    Box::new(move |offer| {
        let mut lines = lines.clone();
        if offer.contains("a=sendonly") {
            hold(&mut lines);
        }
        (200, lines)
    })
}

/// Collect what is told of ICE.
fn telling() -> (mpsc::UnboundedSender<CallProgress>, Told) {
    let (progress, mut steps) = mpsc::unbounded_channel();
    let told = Told::default();
    let keep = told.clone();
    tokio::spawn(async move {
        let mut answered = Instant::now();
        while let Some(step) = steps.recv().await {
            match step {
                CallProgress::Answered { .. } => answered = Instant::now(),
                CallProgress::IceInterrupted(_)
                | CallProgress::IceFailed(_)
                | CallProgress::IceRestored(_) => {
                    let at = answered.elapsed().as_secs_f32();
                    keep.lock().unwrap().push((step, at));
                }
                _ => {}
            }
        }
    });
    (progress, told)
}

/// A call to `far`, which talks on for 100 s whatever becomes of the call. How long the call lasted,
/// and when our last packet of media came to the far end, both after the answer.
async fn call(far: &Far, options: CallOptions) -> (CallReport, Told, Duration, Duration) {
    call_on(Way::Ipv4, far, options).await
}

async fn call_on(
    way: Way,
    far: &Far,
    options: CallOptions,
) -> (CallReport, Told, Duration, Duration) {
    let dtls = far.shake.is_some();
    let lines = match dtls {
        true => far.dtls_lines("farend"),
        false => far.lines("farend", true),
    };
    let server = server_on(way, Some(taking(lines)), None).await;
    let client = match dtls {
        true => {
            let required = MediaEncryption::Required;
            server.dtls_client(required, KeyExchange::Dtls).await.0
        }
        false => server.client_with(MediaEncryption::Off).await.0,
    };
    let client = client.with_ice(Ice::On);
    let (progress, told) = telling();
    let answered = Mutex::new(None);
    let script = async {
        server.first_answered_offer("audio").await;
        *answered.lock().unwrap() = Some(Instant::now());
        let ours = ice_in(&server.requests(Method::Invite)[0].body);
        far.talk(Role::Controlled, ours, None, LONG).await
    };
    let report = tokio::select! {
        report = Box::pin(client.call(server.account(), options, progress)) => report.unwrap(),
        _ = script => panic!("the call did not end"),
    };
    let answered = answered.lock().unwrap().expect("no answer");
    let last = far.last_media.lock().unwrap().unwrap_or(answered);
    (report, told, answered.elapsed(), last - answered)
}

fn between(what: Duration, from: u64, to: u64) {
    let range = Duration::from_secs(from)..Duration::from_secs(to);
    assert!(range.contains(&what), "{what:?} is not in {range:?}");
}

/// What the far end sends is no consent. Checks are 4 to 6 s apart, so that the last answer comes at
/// 4 s at the latest, and may have come as early as with the first pair.
#[tokio::test]
async fn without_consent_the_app_is_told_and_the_media_stops_and_the_call_ends() {
    without_consent(Way::Ipv4).await;
}

#[tokio::test]
async fn so_it_is_on_ipv6() {
    without_consent(Way::Ipv6).await;
}

#[tokio::test]
async fn so_it_is_through_a_nat64() {
    without_consent(Way::Nat64).await;
}

async fn without_consent(way: Way) {
    let far = Far {
        deaf: Duration::from_secs(4)..LONG,
        ..Far::on(way, true).await
    };
    let (report, told, lasted, last) = call_on(way, &far, options(None)).await;
    assert_eq!(report.reason, EndReason::MediaTimeout, "{report:?}");
    assert!(report.stats.received > 1000, "it is heard: {report:?}");
    between(last, 29, 35);
    between(lasted, 34, 41);
    assert!(
        lasted - last > Duration::from_secs(4),
        "{lasted:?} {last:?}"
    );
    let told = told.lock().unwrap();
    let [(CallProgress::IceInterrupted(IceStream::Audio), at)] = told[..] else {
        panic!("{told:?}");
    };
    assert!((14.9..20.0).contains(&at), "{told:?}");
}

/// RTCP has a port of its own that nothing gets through to. ICE gives up on that after 39.5 s, and the
/// call goes on.
#[tokio::test]
async fn a_call_whose_rtcp_alone_has_no_way_goes_on() {
    let far = Far {
        rtcp_blocked: true,
        ..Far::new(false).await
    };
    let options = CallOptions {
        duration: Duration::from_secs(44),
        ..options(None)
    };
    let (report, told, lasted, last) = call(&far, options).await;
    assert_eq!(report.reason, EndReason::LocalBye, "{report:?}");
    between(lasted, 43, 47);
    between(last, 43, 46);
    assert_eq!(told.lock().unwrap()[..], []);
}

/// A call on hold is silent anyway, and ends all the same.
#[tokio::test]
async fn a_held_call_without_consent_ends_too() {
    let far = Far {
        shake: Some(Shake::Server),
        deaf: Duration::from_secs(4)..LONG,
        ..Far::new(true).await
    };
    let held = options(Some(Duration::from_secs(2)));
    let (report, told, lasted, last) = call(&far, held).await;
    assert_eq!(report.holds, 1);
    assert_eq!(report.reason, EndReason::MediaTimeout, "{report:?}");
    between(lasted, 34, 41);
    between(last, 1, 34);
    assert_eq!(told.lock().unwrap().len(), 1, "{told:?}");
}

/// The same when it was the far end that held the call, of these streams.
async fn they_hold(kinds: &[&str]) {
    let far = |far| Far {
        deaf: Duration::from_secs(4)..LONG,
        ..far
    };
    let audio = far(Far::new(true).await);
    let video = far(Far::video(true).await);
    let mut lines = audio.lines(audio.ufrag, true);
    if kinds.contains(&"video") {
        lines.extend(video.lines(video.ufrag, true));
    }
    let first: Vec<&str> = lines.iter().map(String::as_str).collect();
    let server = server_that(None, Some(&first)).await;
    let client = server.client_with(MediaEncryption::Off).await.0;
    let client = client.with_ice(Ice::On);
    let (progress, mut steps) = mpsc::unbounded_channel();
    let options = wisesip_core::ListenOptions {
        media_timeout: Duration::from_secs(5),
        ..listen_options()
    };
    let script = async {
        let ok = server.final_response().await;
        let to = ok.headers.get("To").unwrap().to_string();
        let ack = request(server.port, Method::Ack, 1, &to, "");
        server.send.send(ack).unwrap();
        let start = Instant::now();
        let talk = async {
            let heard = audio.talk(Role::Controlling, ice_of(&ok.body, "audio"), None, LONG);
            if !kinds.contains(&"video") {
                heard.await;
                return;
            }
            let seen = video.talk(Role::Controlling, ice_of(&ok.body, "video"), None, LONG);
            tokio::join!(heard, seen);
        };
        let held = async {
            tokio::time::sleep(Duration::from_secs(2)).await;
            hold(&mut lines);
            for line in &mut lines {
                *line = line.replace("a=recvonly", "a=sendonly");
            }
            offer_again(&server, &ok, 2, &lines).await;
            let (mut told, mut holds) = (Vec::new(), 0);
            loop {
                match steps.recv().await.unwrap() {
                    ListenProgress::Ended(report) => break (report, told, holds),
                    ListenProgress::RemoteHold => holds += 1,
                    step => told.push(format!("{step:?}")),
                }
            }
        };
        let (report, told, holds) = tokio::select! {
            _ = talk => panic!("the call did not end"),
            ended = held => ended,
        };
        assert_eq!(holds, 1);
        assert_eq!(report.reason, EndReason::MediaTimeout, "{report:?}");
        between(start.elapsed(), 34, 41);
        let lost = |step: &&String| step.contains("Ice") && !step.contains("IceConnected");
        let mut told: Vec<_> = told.iter().filter(lost).collect();
        told.sort();
        let both = ["IceInterrupted(Audio)", "IceInterrupted(Video)"];
        assert_eq!(told, both[..kinds.len()]);
    };
    listen_by(options, &server, client, progress, script).await;
}

#[tokio::test]
async fn a_call_that_the_far_end_holds_ends_without_consent_too() {
    they_hold(&["audio"]).await;
}

#[tokio::test]
async fn a_video_call_that_the_far_end_holds_ends_without_consent_too() {
    they_hold(&["audio", "video"]).await;
}

/// The far end is gone for two seconds: nobody is told. For 20 s: the app is, and that it is back.
#[tokio::test]
async fn consent_that_comes_back_in_time_ends_nothing() {
    let short = Far {
        deaf: Duration::from_secs(4)..Duration::from_secs(6),
        ..Far::new(true).await
    };
    let long = Far {
        deaf: Duration::from_secs(4)..Duration::from_secs(24),
        ..Far::new(true).await
    };
    let options = CallOptions {
        duration: Duration::from_secs(33),
        ..options(None)
    };
    let (first, second) = tokio::join!(call(&short, options.clone()), call(&long, options));
    let (report, told, ..) = first;
    assert_eq!(report.reason, EndReason::LocalBye, "{report:?}");
    assert_eq!(*told.lock().unwrap(), []);
    let (report, told, _, last) = second;
    assert_eq!(report.reason, EndReason::LocalBye, "{report:?}");
    between(last, 32, 35);
    let told = told.lock().unwrap();
    let [
        (CallProgress::IceInterrupted(IceStream::Audio), _),
        (CallProgress::IceRestored(IceStream::Audio), at),
    ] = told[..]
    else {
        panic!("{told:?}");
    };
    assert!((23.9..31.0).contains(&at), "{told:?}");
}

/// The far end is heard, from where it says, but answers nothing and asks nothing: nothing of ours
/// goes out. The app is told after 15 s, and the call ends when ICE has given up.
#[tokio::test]
async fn a_far_end_that_never_gives_consent_is_not_listened_to_for_ever() {
    let far = Far::new(true).await;
    let server = server_that(Some(taking(far.lines("farend", true))), None).await;
    let client = server
        .client_with(MediaEncryption::Off)
        .await
        .0
        .with_ice(Ice::On);
    let (progress, told) = telling();
    let script = async {
        let to = server.answered_offer("audio").await;
        let start = Instant::now();
        let mut tick = tokio::time::interval(Duration::from_millis(20));
        for sequence in 0.. {
            tick.tick().await;
            let packet = audio_packet(sequence, None);
            far.rtp.send_to(&packet, to).await.unwrap();
            if start.elapsed() > LONG {
                break;
            }
        }
    };
    let start = Instant::now();
    let report = tokio::select! {
        report = Box::pin(client.call(server.account(), options(None), progress)) => report.unwrap(),
        () = script => panic!("the call did not end"),
    };
    assert_eq!(report.reason, EndReason::MediaTimeout, "{report:?}");
    assert!(report.stats.received > 1000, "it is heard: {report:?}");
    assert_eq!(report.stats.sent, 0);
    between(start.elapsed(), 38, 46);
    let told = told.lock().unwrap();
    let [(CallProgress::IceFailed(IceStream::Audio), at)] = told[..] else {
        panic!("{told:?}");
    };
    assert!((14.9..17.0).contains(&at), "{told:?}");
}

/// The audio is enough for a call.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn video_without_consent_stops_and_the_call_goes_on() {
    let audio = Far::new(true).await;
    let video = Far {
        deaf: Duration::from_secs(4)..LONG,
        ..Far::video(true).await
    };
    let mut lines = audio.lines(audio.ufrag, true);
    lines.extend(video.lines(video.ufrag, true));
    let server = server_that(Some(taking(lines)), None).await;
    let client = server
        .client_with(MediaEncryption::Off)
        .await
        .0
        .with_ice(Ice::On);
    let (progress, told) = telling();
    let options = CallOptions {
        duration: Duration::from_secs(44),
        ..options(None)
    };
    let script = async {
        server.answered_offer("video").await;
        let offer = server.requests(Method::Invite).remove(0).body;
        let [ours, theirs] = ["audio", "video"].map(|kind| ice_of(&offer, kind));
        tokio::join!(
            audio.talk(Role::Controlled, ours, None, LONG),
            video.talk(Role::Controlled, theirs, None, LONG),
        )
    };
    let call = client.call_with_video(server.account(), options, camera(), progress);
    let report = tokio::select! {
        report = Box::pin(call) => report.unwrap(),
        _ = script => panic!("the call did not end"),
    };
    assert_eq!(report.reason, EndReason::LocalBye, "{report:?}");
    let [sound, picture] = [&audio, &video].map(|far| far.last_media.lock().unwrap().unwrap());
    between(sound - picture, 8, 16);
    let told = told.lock().unwrap();
    let [(CallProgress::IceInterrupted(IceStream::Video), at)] = told[..] else {
        panic!("{told:?}");
    };
    assert!((14.9..20.0).contains(&at), "{told:?}");
}

/// A call that we hold for longer than any limit, while the far end answers our checks.
fn held_for_long() -> CallOptions {
    CallOptions {
        duration: Duration::from_secs(74),
        hold_for: Duration::from_secs(66),
        ..options(Some(Duration::from_secs(2)))
    }
}

/// It goes on after the hold, and nothing is told of ICE.
fn went_on(report: &CallReport, told: &Told, sounds: &[Duration]) {
    assert_eq!(report.holds, 1);
    assert_eq!(report.reason, EndReason::LocalBye, "{report:?}");
    assert_eq!(told.lock().unwrap().len(), 0, "{told:?}");
    sounds.iter().for_each(|last| between(*last, 72, 76));
}

#[tokio::test]
async fn a_held_call_with_consent_stays_up() {
    let far = Far::new(true).await;
    let (report, told, _, last) = call(&far, held_for_long()).await;
    went_on(&report, &told, &[last]);
}

/// A video call to two far ends that take nothing for `deaf`. The report, what is told of ICE, how
/// long the call lasted, and when our last packets of each came, all after the answer.
async fn video_call(
    deaf: Range<Duration>,
    options: CallOptions,
) -> (CallReport, Told, Duration, [Duration; 2]) {
    let far = |far| Far {
        deaf: deaf.clone(),
        ..far
    };
    let [audio, video] = [far(Far::new(true).await), far(Far::video(true).await)];
    let mut lines = audio.lines(audio.ufrag, true);
    lines.extend(video.lines(video.ufrag, true));
    let server = server_that(Some(taking(lines)), None).await;
    let client = server.client_with(MediaEncryption::Off).await.0;
    let client = client.with_ice(Ice::On);
    let (progress, told) = telling();
    let answered = Mutex::new(None);
    let script = async {
        server.first_answered_offer("video").await;
        *answered.lock().unwrap() = Some(Instant::now());
        let offer = server.requests(Method::Invite).remove(0).body;
        let [ours, theirs] = ["audio", "video"].map(|kind| ice_of(&offer, kind));
        tokio::join!(
            audio.talk(Role::Controlled, ours, None, LONG),
            video.talk(Role::Controlled, theirs, None, LONG),
        )
    };
    let call = client.call_with_video(server.account(), options, camera(), progress);
    let report = tokio::select! {
        report = Box::pin(call) => report.unwrap(),
        _ = script => panic!("the call did not end"),
    };
    let answered = answered.lock().unwrap().expect("no answer");
    let last = [&audio, &video].map(|far| far.last_media.lock().unwrap().unwrap() - answered);
    (report, told, answered.elapsed(), last)
}

#[tokio::test]
async fn a_held_video_call_with_consent_stays_up() {
    let never = Duration::ZERO..Duration::ZERO;
    let (report, told, _, last) = video_call(never, held_for_long()).await;
    went_on(&report, &told, &last);
}

#[tokio::test]
async fn a_held_video_call_without_consent_ends_too() {
    let deaf = Duration::from_secs(4)..LONG;
    let held = options(Some(Duration::from_secs(2)));
    let (report, told, lasted, last) = video_call(deaf, held).await;
    assert_eq!(report.holds, 1);
    assert_eq!(report.reason, EndReason::MediaTimeout, "{report:?}");
    between(lasted, 34, 41);
    last.iter().for_each(|last| between(*last, 1, 4));
    let told = told.lock().unwrap();
    let mut told: Vec<_> = told.iter().map(|(step, _)| format!("{step:?}")).collect();
    told.sort();
    assert_eq!(told, ["IceInterrupted(Audio)", "IceInterrupted(Video)"]);
}

#[tokio::test]
async fn a_short_break_of_a_video_call_is_not_told() {
    let deaf = Duration::from_secs(4)..Duration::from_secs(6);
    let options = CallOptions {
        duration: Duration::from_secs(33),
        ..options(None)
    };
    let (report, told, _, last) = video_call(deaf, options).await;
    assert_eq!(report.reason, EndReason::LocalBye, "{report:?}");
    assert_eq!(*told.lock().unwrap(), []);
    last.iter().for_each(|last| between(*last, 31, 35));
}
