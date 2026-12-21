//! An outbound proxy: a phone whose domain does not resolve sends every request to the proxy.

use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::{sync::mpsc, task::JoinHandle};
use wisesip_core::{
    Account, AudioFeed, AudioTap, Client, Driver, Phone, PhoneConfig, PhoneEvent, PhoneHandle,
    PhoneMedia, Transport, UdpTransport, VideoFeed, VideoTap,
};
use wisesip_testproxy::TestProxy;
use wisesip_video::Camera;

const WAIT: Duration = Duration::from_secs(10);

struct Side {
    phone: PhoneHandle,
    events: mpsc::UnboundedReceiver<PhoneEvent>,
    log: Vec<PhoneEvent>,
    audio: AudioFeed,
    video: VideoFeed,
    heard: Arc<AtomicUsize>,
    seen: Arc<AtomicUsize>,
}

async fn start(user: &str, outbound_proxy: Option<String>) -> Side {
    let t = UdpTransport::bind("127.0.0.1:0".parse().unwrap())
        .await
        .unwrap();
    let client = Client::new(Driver::start(t));
    let heard = Arc::new(AtomicUsize::new(0));
    let seen = Arc::new(AtomicUsize::new(0));
    let (h, s) = (heard.clone(), seen.clone());
    let audio_tap: AudioTap = Arc::new(move |frame| {
        h.fetch_add(frame.len(), Ordering::SeqCst);
    });
    let video_tap: VideoTap = Arc::new(move |_| {
        s.fetch_add(1, Ordering::SeqCst);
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
                outbound_proxy,
                user: user.into(),
                password: "secret".into(),
                domain: "pbx.invalid".into(),
                port: 5060,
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
    }
}

impl Side {
    async fn until(&mut self, done: impl Fn(&PhoneEvent) -> bool) -> PhoneEvent {
        self.until_within(WAIT, done).await
    }

    async fn until_within(
        &mut self,
        within: Duration,
        done: impl Fn(&PhoneEvent) -> bool,
    ) -> PhoneEvent {
        loop {
            let event = tokio::time::timeout(within, self.events.recv())
                .await
                .unwrap_or_else(|_| panic!("timed out; saw {:?}", self.log))
                .unwrap_or_else(|| panic!("closed; saw {:?}", self.log));
            self.log.push(event.clone());
            if done(&event) {
                return event;
            }
        }
    }

    /// Push a microphone and a camera into the phone until the returned guard is dropped.
    fn pump(&self) -> Pump {
        let (audio, video) = (self.audio.clone(), self.video.clone());
        Pump(vec![
            tokio::spawn(async move {
                let mut tick = tokio::time::interval(Duration::from_millis(20));
                loop {
                    tick.tick().await;
                    audio.push(&[1000; 160]);
                }
            }),
            tokio::spawn(async move {
                let mut tick = tokio::time::interval(Duration::from_micros(66_667));
                for counter in 0..=u32::MAX {
                    tick.tick().await;
                    video.push(Camera::frame(counter));
                }
            }),
        ])
    }
}

struct Pump(Vec<JoinHandle<()>>);

impl Drop for Pump {
    fn drop(&mut self) {
        self.0.iter().for_each(JoinHandle::abort);
    }
}

async fn registered(user: &str, proxy: &TestProxy) -> Side {
    let mut side = start(user, Some(proxy.addr().to_string())).await;
    side.until(|e| matches!(e, PhoneEvent::Registered { .. }))
        .await;
    side
}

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

#[tokio::test]
async fn two_phones_with_an_unresolvable_domain_register_call_hold_resume_and_hang_up_through_the_outbound_proxy()
 {
    let proxy = TestProxy::start(0).unwrap();
    let mut a = registered("1001", &proxy).await;
    let mut b = registered("1002", &proxy).await;
    let (_pa, _pb) = (a.pump(), b.pump());

    let a_call = a.phone.dial("1002", true).unwrap();
    let PhoneEvent::Incoming { call, .. } =
        b.until(|e| matches!(e, PhoneEvent::Incoming { .. })).await
    else {
        unreachable!()
    };
    b.phone.answer(call, true).unwrap();
    a.until(|e| matches!(e, PhoneEvent::Answered { .. })).await;
    b.until(|e| matches!(e, PhoneEvent::Answered { .. })).await;
    let both_hear = || {
        [&a, &b]
            .iter()
            .all(|s| s.heard.load(Ordering::SeqCst) > 1600 && s.seen.load(Ordering::SeqCst) > 3)
    };
    wait_for("media at both taps", both_hear).await;

    a.phone.hold(a_call).unwrap();
    a.until(|e| matches!(e, PhoneEvent::Held { .. })).await;
    b.until(|e| matches!(e, PhoneEvent::RemoteHold { .. }))
        .await;
    let before = (
        a.heard.load(Ordering::SeqCst),
        b.heard.load(Ordering::SeqCst),
    );
    a.phone.resume(a_call).unwrap();
    a.until(|e| matches!(e, PhoneEvent::Resumed { .. })).await;
    b.until(|e| matches!(e, PhoneEvent::RemoteResume { .. }))
        .await;
    wait_for("media again after the resume", || {
        a.heard.load(Ordering::SeqCst) > before.0 + 800
            && b.heard.load(Ordering::SeqCst) > before.1 + 800
    })
    .await;

    a.phone.hang_up(a_call).unwrap();
    a.until(|e| matches!(e, PhoneEvent::Ended { .. })).await;
    b.until(|e| matches!(e, PhoneEvent::Ended { .. })).await;

    // Every request of the call went through the proxy, not round it: the first INVITE, the
    // hold, the resume and the BYE all arrived there with the call's Call-ID.
    let got = proxy.received();
    let call_id = |m: &str| {
        m.lines()
            .find_map(|l| l.strip_prefix("Call-ID:").or_else(|| l.strip_prefix("i:")))
            .map(|v| v.trim().to_string())
    };
    let first = got.iter().find(|m| m.starts_with("INVITE ")).unwrap();
    let id = call_id(first).expect("a Call-ID in the first INVITE");
    let count = |method: &str| {
        got.iter()
            .filter(|m| m.starts_with(&format!("{method} ")) && call_id(m).as_deref() == Some(&id))
            .count()
    };
    assert!(
        count("INVITE") >= 3,
        "INVITEs of the call at the proxy: {}",
        count("INVITE")
    );
    assert!(count("BYE") >= 1, "no BYE of the call at the proxy");
}

#[tokio::test]
async fn the_register_and_the_invite_that_reach_the_proxy_still_name_the_domain_in_their_request_uri_and_from()
 {
    let proxy = TestProxy::start(0).unwrap();
    let a = registered("1001", &proxy).await;
    let mut b = registered("1002", &proxy).await;
    a.phone.dial("1002", false).unwrap();
    b.until(|e| matches!(e, PhoneEvent::Incoming { .. })).await;

    let got = proxy.received();
    for method in ["REGISTER", "INVITE"] {
        let message = got
            .iter()
            .find(|m| m.starts_with(&format!("{method} ")))
            .unwrap_or_else(|| panic!("no {method} received"));
        let first_line = message.lines().next().unwrap();
        let from = message
            .lines()
            .find(|l| l.to_ascii_lowercase().starts_with("from:"))
            .unwrap();
        assert!(
            first_line.contains("sip:") && first_line.contains("pbx.invalid"),
            "{first_line}"
        );
        assert!(from.contains("@pbx.invalid"), "{from}");
    }
}

#[tokio::test]
async fn a_phone_with_an_unresolvable_domain_and_no_outbound_proxy_fails_to_register_without_a_status()
 {
    let mut phone = start("1001", None).await;
    let failed = phone
        .until(|e| {
            matches!(
                e,
                PhoneEvent::Registered { .. } | PhoneEvent::RegistrationFailed { .. }
            )
        })
        .await;
    assert!(
        matches!(failed, PhoneEvent::RegistrationFailed { status: None, .. }),
        "got {failed:?}"
    );
}

#[tokio::test]
async fn a_phone_whose_outbound_proxy_is_malformed_fails_to_register_without_a_status() {
    let mut phone = start("1001", Some("[::1]:x".into())).await;
    let failed = phone
        .until(|e| {
            matches!(
                e,
                PhoneEvent::Registered { .. } | PhoneEvent::RegistrationFailed { .. }
            )
        })
        .await;
    assert!(
        matches!(failed, PhoneEvent::RegistrationFailed { status: None, .. }),
        "got {failed:?}"
    );
}
