//! `SecurePhone` on real phones over UDP at the test proxy (slice 2.6): texts both ways, nothing
//! readable on the wire, calls and plain text alongside, the allowlist, and the save order.

mod common;

use common::*;
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};
use wisesip_core::{
    E2eEngine, E2eEvent, MediaType, PhoneEvent, SecureEvent, SecurePhone, default_message_types,
};
use wisesip_e2e_vodozemac::VodozemacCipher;
use wisesip_testproxy::TestProxy;

fn no_save() -> Box<dyn FnMut(&E2eEngine) + Send> {
    Box::new(|_| {})
}

async fn pair() -> (TestProxy, Side, Side) {
    let proxy = TestProxy::start(0).expect("the test proxy starts");
    let a = Side::start("1201", &proxy, Box::new(VodozemacCipher::new()), no_save()).await;
    let b = Side::start("1202", &proxy, Box::new(VodozemacCipher::new()), no_save()).await;
    (proxy, a, b)
}

fn text(who: &str, n: usize) -> String {
    format!("{who} привіт 👋 {n}")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn twenty_texts_each_way_arrive_in_order_and_each_is_delivered() {
    let (_proxy, mut a, mut b) = pair().await;
    let from_a: Vec<String> = (0..20).map(|n| text("a", n)).collect();
    let from_b: Vec<String> = (0..20).map(|n| text("b", n)).collect();

    for t in &from_a {
        a.secure.send_text("1202", t).expect("the text is taken");
    }
    b.until(|log| count_texts(log) == 20).await;
    for t in &from_b {
        b.secure.send_text("1201", t).expect("the text is taken");
    }
    a.until(|log| count_texts(log) == 20 && count_delivered(log) == 20)
        .await;
    b.until(|log| count_delivered(log) == 20).await;

    assert_eq!(b.texts(), from_a);
    assert_eq!(a.texts(), from_b);
    assert!(a.failed().is_empty() && b.failed().is_empty());
    a.take_pending();
    b.take_pending();
    a.assert_traffic_hidden();
    b.assert_traffic_hidden();
}

fn count_texts(log: &[SecureEvent]) -> usize {
    log.iter()
        .filter(|e| matches!(e, SecureEvent::E2e(E2eEvent::TextReceived { .. })))
        .count()
}

fn count_delivered(log: &[SecureEvent]) -> usize {
    log.iter()
        .filter(|e| matches!(e, SecureEvent::E2e(E2eEvent::Delivered { .. })))
        .count()
}

/// Three texts each way over `cipher`; returns the proxy and every text sent.
async fn short_chat(
    cipher: impl Fn(u8) -> Box<dyn wisesip_core::MessageCipher>,
) -> (TestProxy, Vec<String>) {
    let proxy = TestProxy::start(0).expect("the test proxy starts");
    let mut a = Side::start("1201", &proxy, cipher(1), no_save()).await;
    let mut b = Side::start("1202", &proxy, cipher(2), no_save()).await;
    let mut sent = Vec::new();
    for n in 0..3 {
        let t = format!("secret-a-{n}-ключ");
        a.secure.send_text("1202", &t).unwrap();
        sent.push(t);
    }
    b.until(|log| count_texts(log) == 3).await;
    for n in 0..3 {
        let t = format!("secret-b-{n}-ключ");
        b.secure.send_text("1201", &t).unwrap();
        sent.push(t);
    }
    a.until(|log| count_texts(log) == 3 && count_delivered(log) == 3)
        .await;
    b.until(|log| count_delivered(log) == 3).await;
    (proxy, sent)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn nothing_the_proxy_relayed_is_plain_text_or_carries_a_sent_text() {
    let (proxy, sent) = short_chat(|_| Box::new(VodozemacCipher::new())).await;
    let relayed = check_relayed(&proxy, &sent).expect("the wire holds no text");
    assert!(relayed >= 3 + 3, "texts and keys crossed: {relayed}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_same_check_fails_when_the_cipher_encrypts_nothing() {
    let (proxy, sent) = short_chat(|seed| Box::new(NoopCipher::new(seed))).await;
    let result = check_relayed(&proxy, &sent);
    assert!(
        matches!(&result, Err(reason) if reason.contains("carries a sent text")),
        "the check must see the texts: {result:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_call_between_the_phones_connects_while_texts_flow() {
    let (_proxy, mut a, mut b) = pair().await;
    a.secure.send_text("1202", "before the call").unwrap();
    b.until(|log| count_texts(log) == 1).await;

    let a_call = a.handle.dial("1202", false).expect("the call starts");
    a.secure.send_text("1202", "while it rings").unwrap();
    b.until(|log| {
        log.iter()
            .any(|e| matches!(e, SecureEvent::Phone(PhoneEvent::Incoming { .. })))
    })
    .await;
    let call = b
        .log
        .iter()
        .find_map(|e| match e {
            SecureEvent::Phone(PhoneEvent::Incoming { call, .. }) => Some(*call),
            _ => None,
        })
        .unwrap();
    b.handle.answer(call, false).expect("the call is answered");
    b.secure.send_text("1201", "during the call").unwrap();
    for side in [&mut a, &mut b] {
        side.until(|log| {
            log.iter()
                .any(|e| matches!(e, SecureEvent::Phone(PhoneEvent::Answered { .. })))
        })
        .await;
    }
    a.until(|log| count_texts(log) == 1 && count_delivered(log) == 2)
        .await;
    b.until(|log| count_texts(log) == 2 && count_delivered(log) == 1)
        .await;
    assert_eq!(b.texts(), ["before the call", "while it rings"]);
    assert_eq!(a.texts(), ["during the call"]);

    a.handle.hang_up(a_call).unwrap();
    for side in [&mut a, &mut b] {
        side.until(|log| {
            log.iter()
                .any(|e| matches!(e, SecureEvent::Phone(PhoneEvent::Ended { .. })))
        })
        .await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_plain_text_message_arrives_as_a_phone_event_and_its_outcome_is_not_hidden() {
    let (_proxy, mut a, mut b) = pair().await;
    let id = a
        .handle
        .send_message(
            "1202",
            "text/plain; charset=UTF-8",
            "plain привіт".as_bytes(),
        )
        .unwrap();
    b.until(|log| {
        log.iter().any(|e| {
            matches!(e, SecureEvent::Phone(PhoneEvent::MessageReceived { body, content_type, .. })
                if body == "plain привіт".as_bytes() && content_type.starts_with("text/plain"))
        })
    })
    .await;
    a.until(|log| {
        log.iter().any(|e| {
            matches!(e, SecureEvent::Phone(PhoneEvent::MessageSent { message, .. }) if *message == id)
        })
    })
    .await;
    assert_eq!(count_texts(&b.log), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn start_refuses_a_phone_whose_allowlist_lacks_an_e2e_type() {
    let proxy = TestProxy::start(0).expect("the test proxy starts");
    let all = e2e_types();
    let without = |essence: &str| -> Vec<MediaType> {
        all.iter()
            .filter(|m| m.essence() != essence)
            .cloned()
            .collect()
    };
    for types in [
        default_message_types(),
        without("application/vnd.wisesip.keys+json"),
        without("application/vnd.wisesip.olm"),
    ] {
        let (handle, events) = plain_phone("1201", &proxy, types).await;
        let engine = E2eEngine::new(Box::new(VodozemacCipher::new()), DOMAIN);
        match SecurePhone::start(handle, events, engine, no_save()) {
            Err(e) => assert!(error_is_invalid(&e), "{e:?}"),
            Ok(_) => panic!("a phone without the E2E types was taken"),
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn every_state_change_is_saved_before_the_next_message_the_phone_sends() {
    let proxy = Arc::new(TestProxy::start(0).expect("the test proxy starts"));
    // Per save: the MESSAGEs to 1202 relayed when its window began (after 100 ms for what was
    // sent before it to land), and when it ended 200 ms later.
    let windows: Arc<Mutex<Vec<(usize, usize)>>> = Arc::default();
    let (seen, watched) = (windows.clone(), proxy.clone());
    let to_b = move || {
        watched
            .relayed_messages()
            .iter()
            .filter(|m| m.to == "1202")
            .count()
    };
    let save: Box<dyn FnMut(&E2eEngine) + Send> = Box::new(move |_| {
        std::thread::sleep(Duration::from_millis(100));
        let before = to_b();
        std::thread::sleep(Duration::from_millis(200));
        seen.lock().unwrap().push((before, to_b()));
    });
    let mut a = Side::start("1201", &proxy, Box::new(VodozemacCipher::new()), save).await;
    let mut b = Side::start("1202", &proxy, Box::new(VodozemacCipher::new()), no_save()).await;

    for n in 0..3 {
        a.secure.send_text("1202", &format!("hello {n}")).unwrap();
    }
    b.until(|log| count_texts(log) == 3).await;
    a.until(|log| count_delivered(log) == 3).await;
    tokio::time::sleep(Duration::from_millis(800)).await;
    a.take_pending();

    let windows = windows.lock().unwrap().clone();
    // Nothing had been sent when the first save began, so the key request waits for it.
    assert_eq!(windows.first(), Some(&(0, 0)), "windows: {windows:?}");
    // One save for each StateChanged the app was told, and more than the first.
    assert_eq!(windows.len(), a.state_changes(), "windows: {windows:?}");
    assert!(windows.len() >= 3, "windows: {windows:?}");
    // Whatever left before a save had landed by its window; nothing leaves while it runs.
    for (before, after) in &windows {
        assert_eq!(before, after, "all windows: {windows:?}");
    }
}
