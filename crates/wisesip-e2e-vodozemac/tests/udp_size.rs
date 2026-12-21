//! How long a text may be on a UDP account (slices 5.4.2 and 5.4.12): the MESSAGE of its pre-key
//! ciphertext and the resend with the digest `Authorization` header, measured as datagrams on a
//! real UDP socket over the real cipher, stay within 1300 bytes (RFC 3261 18.1.1) for the names
//! of the account and of the peer that the engine was told, whatever their length.

mod common;

use common::*;
use std::{net::SocketAddr, sync::Arc, time::Instant};
use tokio::{net::UdpSocket, sync::Mutex};
use wisesip_core::{
    Account, Client, Driver, E2E_TEXT_MAX, E2E_TEXT_MAX_UDP, E2eEngine, E2eError, E2eOutput,
    MediaType, OLM_CONTENT_TYPE, Transport, UdpTransport, envelope,
};
use wisesip_e2e_vodozemac::VodozemacCipher;
use wisesip_testproxy::TestProxy;

const A: &str = "<sip:1201@pbx.test>";
const B: &str = "<sip:1202@pbx.test>";
/// What the SIP datagram may be, with its header, on an Ethernet path (RFC 3261 18.1.1).
const DATAGRAM_MAX: usize = 1300;
/// The challenge Asterisk sends.
const CHALLENGE: &str = "Digest realm=\"asterisk\",nonce=\"1765555555/0123456789abcdef0123456789abcdef\",opaque=\"0123456789abcdef\",algorithm=MD5,qop=\"auth\"";

/// The pre-key ciphertext a real engine on a UDP account sends for `text`.
fn first_olm_body(text: &str, udp: bool) -> Vec<u8> {
    let now = Instant::now();
    let mut a = E2eEngine::new(Box::new(VodozemacCipher::new()), "pbx.test");
    let mut b = E2eEngine::new(Box::new(VodozemacCipher::new()), "pbx.test");
    a.set_reliable(!udp);
    b.set_reliable(!udp);
    a.send_text(now, "1202", text).expect("the text is taken");
    let mut olm = None;
    for _ in 0..8 {
        while let Some(output) = a.poll_output() {
            if let E2eOutput::Send {
                content_type, body, ..
            } = output
            {
                if content_type == OLM_CONTENT_TYPE {
                    olm = Some(body.clone());
                }
                b.on_message(now, A, content_type, &body);
            }
        }
        while let Some(output) = b.poll_output() {
            if let E2eOutput::Send {
                content_type, body, ..
            } = output
            {
                a.on_message(now, B, content_type, &body);
            }
        }
    }
    olm.expect("the text went out")
}

/// A UDP server that challenges the first MESSAGE and accepts the one with credentials; the
/// lengths of the datagrams it read.
async fn scripted_server() -> (SocketAddr, Arc<Mutex<Vec<usize>>>) {
    scripted_server_with(401, CHALLENGE.to_owned()).await
}

/// The same, with a challenge of its own: `status` 401 (`WWW-Authenticate`) or 407
/// (`Proxy-Authenticate`, whose answer is `Proxy-Authorization`).
async fn scripted_server_with(
    status: u16,
    challenge: String,
) -> (SocketAddr, Arc<Mutex<Vec<usize>>>) {
    let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let addr = socket.local_addr().unwrap();
    let lengths: Arc<Mutex<Vec<usize>>> = Arc::default();
    let log = lengths.clone();
    tokio::spawn(async move {
        let mut buf = vec![0u8; 65535];
        loop {
            let (n, from) = socket.recv_from(&mut buf).await.unwrap();
            log.lock().await.push(n);
            let request = String::from_utf8_lossy(&buf[..n]).into_owned();
            let head = request.split("\r\n\r\n").next().unwrap_or_default();
            // The headers an answer copies from its request.
            let copied: String = head
                .lines()
                .filter(|l| {
                    ["Via:", "From:", "To:", "Call-ID:", "CSeq:"]
                        .iter()
                        .any(|h| l.starts_with(h))
                })
                .map(|l| format!("{l}\r\n"))
                .collect();
            let answer = if head.contains("Authorization:") {
                format!("SIP/2.0 202 Accepted\r\n{copied}Content-Length: 0\r\n\r\n")
            } else if status == 407 {
                format!(
                    "SIP/2.0 407 Proxy Authentication Required\r\n{copied}Proxy-Authenticate: {challenge}\r\nContent-Length: 0\r\n\r\n"
                )
            } else {
                format!(
                    "SIP/2.0 401 Unauthorized\r\n{copied}WWW-Authenticate: {challenge}\r\nContent-Length: 0\r\n\r\n"
                )
            };
            socket.send_to(answer.as_bytes(), from).await.unwrap();
        }
    });
    (addr, lengths)
}

/// The names of an account and of its peer, by length: user, domain, target user.
#[derive(Clone, Copy, Debug)]
struct Names {
    user: usize,
    domain: usize,
    target: usize,
}

impl Names {
    fn user(&self) -> String {
        "u".repeat(self.user)
    }
    fn domain(&self) -> String {
        format!("{}.com", "d".repeat(self.domain - 4))
    }
    fn target(&self) -> String {
        "t".repeat(self.target)
    }
}

/// The sizes of the two datagrams (the MESSAGE, its authenticated resend) that carry the
/// ciphertext of a text of `len` bytes from an account with `names` (the ciphertext is made on a
/// reliable engine, to see what a text of that size would cost).
async fn datagram_sizes(len: usize, names: Names) -> (usize, usize) {
    let body = first_olm_body(&"я".repeat(len / 2), false);
    let (addr, lengths) = scripted_server().await;
    let transport = UdpTransport::bind("127.0.0.1:0".parse().unwrap())
        .await
        .unwrap();
    let client = Client::new(Driver::start(transport));
    // The names appear in the request line, From, To and the digest uri.
    let account = Account {
        user: names.user(),
        password: "a-long-enough-secret".into(),
        domain: names.domain(),
        port: 5060,
        transport: Transport::Udp,
        outbound_proxy: Some(addr.to_string()),
    };
    let media = MediaType::parse(OLM_CONTENT_TYPE).unwrap();
    let sent = client
        .send_message(&account, &names.target(), &media, &body)
        .await;
    assert_eq!(sent.map(|a| a.status), Ok(202));
    let seen = lengths.lock().await.clone();
    assert_eq!(seen.len(), 2, "the MESSAGE and one authenticated resend");
    // The wrap is what the phone sends: the body in its envelope.
    assert!(envelope::wrap(&media, &body).len() < seen[0]);
    (seen[0], seen[1])
}

/// An engine on a UDP account with `names`, as the secure phone makes it.
fn udp_engine(names: Names) -> E2eEngine {
    let mut engine = E2eEngine::new(Box::new(VodozemacCipher::new()), &names.domain());
    engine.set_reliable(false);
    engine.set_own_user(&names.user());
    engine
}

/// The R-02 review's name lengths (user, domain, target) and the ones 5.4.2 measured.
const NAMES: [Names; 5] = [
    Names {
        user: 18,
        domain: 34,
        target: 15,
    },
    Names {
        user: 30,
        domain: 34,
        target: 28,
    },
    Names {
        user: 18,
        domain: 64,
        target: 15,
    },
    Names {
        user: 30,
        domain: 64,
        target: 28,
    },
    Names {
        user: 4,
        domain: 7,
        target: 4,
    },
];

/// What a text of each size (a multiple of 4 bytes) does on a UDP account with `names`: the
/// engine takes it or refuses it, and the datagrams it would make are measured on a socket.
async fn sweep(names: Names) -> Vec<(usize, bool, usize, usize)> {
    let mut rows = Vec::new();
    for len in (4..=E2E_TEXT_MAX).step_by(4) {
        let mut engine = udp_engine(names);
        let taken = engine
            .send_text(Instant::now(), &names.target(), &"я".repeat(len / 2))
            .is_ok();
        let (first, resend) = datagram_sizes(len, names).await;
        rows.push((len, taken, first, resend));
    }
    rows
}

#[tokio::test]
async fn no_request_or_resend_over_1300_bytes_leaves_for_any_of_the_review_name_lengths() {
    for names in NAMES {
        let rows = sweep(names).await;
        for &(len, taken, first, resend) in &rows {
            if taken {
                assert!(
                    first <= DATAGRAM_MAX && resend <= DATAGRAM_MAX,
                    "{names:?}: a text of {len} bytes was taken and makes {first} and {resend} bytes"
                );
            }
        }
        let largest = rows.iter().filter(|r| r.1).map(|r| r.0).max();
        assert!(largest.is_some(), "{names:?}: no text is taken at all");
        // Not refused for nothing: the first size that is refused would be over, or very near, 1300.
        let refused = rows.iter().find(|r| !r.1).map(|r| (r.0, r.3));
        eprintln!("{names:?}: largest text {largest:?}, first refused {refused:?}");
        if let Some((len, resend)) = refused {
            assert!(
                resend > DATAGRAM_MAX - 100,
                "{names:?}: a text of {len} bytes was refused for a resend of only {resend} bytes"
            );
        }
    }
}

#[tokio::test]
async fn a_text_of_the_udp_floor_is_taken_with_short_names_and_fits() {
    let names = Names {
        user: 4,
        domain: 7,
        target: 4,
    };
    let mut engine = udp_engine(names);
    assert!(
        engine
            .send_text(
                Instant::now(),
                &names.target(),
                &"a".repeat(E2E_TEXT_MAX_UDP)
            )
            .is_ok()
    );
    let (first, resend) = datagram_sizes(E2E_TEXT_MAX_UDP, names).await;
    assert!(
        first <= DATAGRAM_MAX && resend <= DATAGRAM_MAX,
        "{first}, {resend}"
    );
}

#[test]
fn the_udp_limit_is_below_the_reliable_one() {
    const { assert!(E2E_TEXT_MAX_UDP < E2E_TEXT_MAX) };
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_secure_phone_on_a_udp_account_refuses_a_text_over_the_udp_limit_and_takes_the_limit() {
    let proxy = TestProxy::start(0).expect("the test proxy starts");
    let a = Side::start(
        "1201",
        &proxy,
        Box::new(VodozemacCipher::new()),
        Box::new(|_| {}),
    )
    .await;
    // A text that is within E2E_TEXT_MAX but whose request would pass 1300 bytes.
    assert_eq!(
        a.secure
            .send_text("1202", &"a".repeat(E2E_TEXT_MAX_UDP * 2)),
        Err(E2eError::TooLong)
    );
    assert!(
        a.secure
            .send_text("1202", &"a".repeat(E2E_TEXT_MAX_UDP))
            .is_ok()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_secure_phone_on_a_udp_account_takes_the_length_of_its_user_into_the_limit() {
    let proxy = TestProxy::start(0).expect("the test proxy starts");
    // The same text: a short user takes it, one with a 120-character name does not.
    let short = Side::start(
        "1201",
        &proxy,
        Box::new(VodozemacCipher::new()),
        Box::new(|_| {}),
    )
    .await;
    let long_user = "u".repeat(120);
    let long = Side::start(
        &long_user,
        &proxy,
        Box::new(VodozemacCipher::new()),
        Box::new(|_| {}),
    )
    .await;
    let text = "a".repeat(E2E_TEXT_MAX_UDP);
    assert!(short.secure.send_text("1202", &text).is_ok());
    assert_eq!(long.secure.send_text("1202", &text), Err(E2eError::TooLong));
}

/// The sizes of the datagrams that `body` of `content_type` makes from `user` to `target`.
async fn datagram_lengths(
    user: &str,
    domain: &str,
    target: &str,
    content_type: &str,
    body: &[u8],
    status: u16,
    challenge: &str,
) -> Vec<usize> {
    let (addr, lengths) = scripted_server_with(status, challenge.to_owned()).await;
    let transport = UdpTransport::bind("127.0.0.1:0".parse().unwrap())
        .await
        .unwrap();
    let client = Client::new(Driver::start(transport));
    let account = Account {
        user: user.into(),
        password: "a-long-enough-secret".into(),
        domain: domain.into(),
        port: 5060,
        transport: Transport::Udp,
        outbound_proxy: Some(addr.to_string()),
    };
    let media = MediaType::parse(content_type).unwrap();
    let sent = client.send_message(&account, target, &media, body).await;
    assert_eq!(sent.map(|a| a.status), Ok(202));
    lengths.lock().await.clone()
}

/// Two UDP engines with `names` (the second one's user is the first one's target) run a first
/// text through the key request, the bundle and the ciphertext. The sizes of every datagram that
/// either of them sends, and whether the text arrived.
async fn exchange(names: Names) -> (Vec<usize>, bool) {
    let now = Instant::now();
    let (domain, ua, ub) = (names.domain(), names.user(), names.target());
    let mut a = udp_engine(names);
    let mut b = E2eEngine::new(Box::new(VodozemacCipher::new()), &domain);
    b.set_reliable(false);
    b.set_own_user(&ub);
    let (from_a, from_b) = (
        format!("<sip:{ua}@{domain}>"),
        format!("<sip:{ub}@{domain}>"),
    );
    a.send_text(now, &ub, "hello")
        .expect("a short text is taken");
    let (mut sizes, mut arrived) = (Vec::new(), false);
    for _ in 0..8 {
        while let Some(output) = a.poll_output() {
            if let E2eOutput::Send {
                content_type, body, ..
            } = output
            {
                sizes.extend(
                    datagram_lengths(&ua, &domain, &ub, content_type, &body, 401, CHALLENGE).await,
                );
                b.on_message(now, &from_a, content_type, &body);
            }
        }
        while let Some(output) = b.poll_output() {
            match output {
                E2eOutput::Send {
                    content_type, body, ..
                } => {
                    sizes.extend(
                        datagram_lengths(&ub, &domain, &ua, content_type, &body, 401, CHALLENGE)
                            .await,
                    );
                    a.on_message(now, &from_b, content_type, &body);
                }
                E2eOutput::Event(wisesip_core::E2eEvent::TextReceived { .. }) => arrived = true,
                E2eOutput::Event(_) => {}
            }
        }
    }
    (sizes, arrived)
}

#[tokio::test]
async fn no_datagram_of_a_key_exchange_passes_1300_bytes_and_with_short_names_the_text_arrives() {
    for names in NAMES {
        let (sizes, arrived) = exchange(names).await;
        eprintln!("{names:?}: datagrams {sizes:?}, arrived {arrived}");
        assert!(
            sizes.iter().all(|&n| n <= DATAGRAM_MAX),
            "{names:?}: {sizes:?}"
        );
        if names.domain == 7 {
            assert!(arrived, "{names:?}: the text did not arrive");
        }
    }
}

/// A 407 whose realm is the account's domain (a common PBX setting: Asterisk's `realm`,
/// FreeSWITCH's default); the answer is a `Proxy-Authorization` header.
fn realm_is_domain_challenge(domain: &str) -> String {
    format!(
        "Digest realm=\"{domain}\",nonce=\"1765555555/0123456789abcdef0123456789abcdef\",opaque=\"0123456789abcdef\",algorithm=MD5,qop=\"auth\""
    )
}

#[tokio::test]
async fn no_text_the_engine_takes_makes_a_datagram_over_1300_bytes_with_a_realm_that_is_the_domain()
{
    let bodies: Vec<Vec<u8>> = (1..=E2E_TEXT_MAX)
        .map(|len| first_olm_body(&"a".repeat(len), false))
        .collect();
    for names in NAMES {
        let challenge = realm_is_domain_challenge(&names.domain());
        let mut taken_any = false;
        for len in 1..=E2E_TEXT_MAX {
            let mut engine = udp_engine(names);
            let text = "a".repeat(len);
            if engine
                .send_text(Instant::now(), &names.target(), &text)
                .is_err()
            {
                continue;
            }
            taken_any = true;
            let sizes = datagram_lengths(
                &names.user(),
                &names.domain(),
                &names.target(),
                OLM_CONTENT_TYPE,
                &bodies[len - 1],
                407,
                &challenge,
            )
            .await;
            assert!(
                sizes.iter().all(|&n| n <= DATAGRAM_MAX),
                "{names:?}: a text of {len} bytes was taken and makes {sizes:?} bytes"
            );
        }
        assert!(taken_any, "{names:?}: no text is taken at all");
    }
}

/// A session made while both engines were reliable (TCP or TLS, or a shorter domain kept by an
/// import), then both on UDP: the receipt of the short user to the long one is a request too.
#[tokio::test]
async fn a_receipt_to_a_long_user_on_a_udp_account_never_makes_a_datagram_over_1300_bytes() {
    let now = Instant::now();
    let domain = "pbx.test";
    let (ux, uy) = ("x".repeat(200), "1".to_owned());
    let mut x = E2eEngine::new(Box::new(VodozemacCipher::new()), domain);
    let mut y = E2eEngine::new(Box::new(VodozemacCipher::new()), domain);
    x.set_own_user(&ux);
    y.set_own_user(&uy);
    let (from_x, from_y) = (
        format!("<sip:{ux}@{domain}>"),
        format!("<sip:{uy}@{domain}>"),
    );
    // Runs the exchange between the two engines; what each sent, as (by x, type, body).
    let round = |x: &mut E2eEngine, y: &mut E2eEngine| {
        let mut sent = Vec::new();
        for _ in 0..8 {
            while let Some(output) = x.poll_output() {
                if let E2eOutput::Send {
                    content_type, body, ..
                } = output
                {
                    sent.push((true, content_type, body.clone()));
                    y.on_message(now, &from_x, content_type, &body);
                }
            }
            while let Some(output) = y.poll_output() {
                if let E2eOutput::Send {
                    content_type, body, ..
                } = output
                {
                    sent.push((false, content_type, body.clone()));
                    x.on_message(now, &from_y, content_type, &body);
                }
            }
        }
        sent
    };
    x.send_text(now, &uy, "over tcp").unwrap();
    round(&mut x, &mut y);
    x.set_reliable(false);
    y.set_reliable(false);
    // Whether UDP takes the text or refuses it, no request that leaves is over the limit.
    let _ = x.send_text(now, &uy, "hi");
    for (by_x, content_type, body) in round(&mut x, &mut y) {
        let (user, target) = if by_x { (&ux, &uy) } else { (&uy, &ux) };
        let sizes =
            datagram_lengths(user, domain, target, content_type, &body, 401, CHALLENGE).await;
        assert!(
            sizes.iter().all(|&n| n <= DATAGRAM_MAX),
            "{content_type} from {} characters: {sizes:?}",
            user.len()
        );
    }
}
