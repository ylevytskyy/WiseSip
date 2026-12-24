//! The DTLS association of a call that is under way: kept by a re-INVITE that keeps the
//! certificate, the role and the address, and replaced by one that does not, or when either end
//! begins anew.

mod scripted;

use scripted::*;
use std::{
    cell::Cell,
    net::SocketAddr,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::{net::UdpSocket, sync::mpsc};
use wisesip_core::{
    CallOptions, CallProgress, CallReport, EndReason, Fingerprint, KeyExchange, ListenProgress,
    MediaEncryption,
};
use wisesip_sip::{Method, session_timer::SessionTimerConfig};

const DTLS: &str = "UDP/TLS/RTP/SAVP";
/// Another certificate of the far end.
const NEW_PRINT: Fingerprint = [0xC3; 32];

fn audio(setup: &str, print: Fingerprint, more: &[&str]) -> Vec<String> {
    let mut lines = vec![format!("m=audio PORT {DTLS} 0")];
    lines.extend(dtls_lines(setup, print));
    lines.extend(more.iter().map(|line| line.to_string()));
    lines
}

/// What comes in on `socket` in `time`: `Hello(n)` for a hello of the client, else the first byte
/// of the tag of a packet; without repeats, in order.
#[derive(Debug, PartialEq, Clone, Copy)]
enum Came {
    Hello(u8),
    Under(u8),
}
use Came::{Hello, Under};

/// What waits, and what comes in `time`.
async fn came(socket: &UdpSocket, time: Duration) -> Vec<Came> {
    let mut buf = [0u8; 2048];
    let mut all = Vec::new();
    let mut reading = Box::pin(async {
        while let Ok((n, _)) = socket.recv_from(&mut buf).await {
            all.push(match buf[..n] {
                [22, b'C', number, ..] => Hello(number),
                [22, ..] => panic!("another handshake packet"),
                _ => {
                    assert_eq!(buf[n - TAG..n], [buf[n - 1]; TAG], "plain media");
                    Under(buf[n - 1])
                }
            });
            all.dedup();
        }
    });
    let _ = tokio::time::timeout(Duration::ZERO, &mut reading).await;
    within(time, reading).await;
    all
}

/// What comes in `time` from the first datagram on: if this thread stood still, the client, which
/// is on it too, may have sent none yet.
async fn came_at_last(socket: &UdpSocket, time: Duration) -> Vec<Came> {
    let mut first = [0u8; 2048];
    let first = within(Duration::from_secs(3), socket.peek_from(&mut first)).await;
    first.expect("nothing came").unwrap();
    came(socket, time).await
}

/// What comes until the client has sent something `count` times.
async fn next(socket: &UdpSocket, count: u16) -> Vec<Came> {
    let mut all = Vec::new();
    for _ in 0..count {
        all.extend(came_at_last(socket, Duration::ZERO).await);
    }
    all.dedup();
    all
}

/// Wait for `awaited`, and return what came before it.
async fn before(socket: &UdpSocket, awaited: Came) -> Vec<Came> {
    let wait = async {
        let mut all = Vec::new();
        loop {
            all.extend(next(socket, 1).await);
            all.dedup();
            if let Some(at) = all.iter().position(|came| *came == awaited) {
                all.truncate(at);
                return all;
            }
        }
    };
    let before = within(Duration::from_secs(3), wait).await;
    before.unwrap_or_else(|| panic!("no {awaited:?}"))
}

/// Wait for our answer, as the server, to hello `n`.
async fn answered_by_server(socket: &UdpSocket, n: u8) {
    let answer = async {
        loop {
            let (datagram, _) = next_on(socket).await;
            if datagram[0] == 22 {
                break datagram;
            }
        }
    };
    let answer = within(Duration::from_secs(3), answer).await;
    assert_eq!(answer.expect("no answer"), hello(b'S', n, OUR_PRINT));
}

const MOMENT: Duration = Duration::from_millis(80);

/// A far end that sends a packet with each one that the client seals. At a pace of its own it could
/// be silent for the client: both are on one thread, and that may be slow.
#[derive(Default)]
struct Along {
    sent: Cell<u16>,
    /// How many of the next packets take the client 25 ms each.
    slow: Cell<u16>,
}

impl Along {
    fn start(socket: &Arc<UdpSocket>, to: SocketAddr, key: u8) -> Rc<Along> {
        let along = Rc::new(Along::default());
        let (it, socket) = (along.clone(), socket.clone());
        MEANWHILE.set(Box::new(move || {
            let seq = it.sent.replace(it.sent.get() + 1);
            let packet = audio_packet(seq, Some(key));
            socket.try_send_to(&packet, to).unwrap();
            if let Some(left) = it.slow.get().checked_sub(1) {
                it.slow.set(left);
                std::thread::sleep(Duration::from_millis(25));
            }
        }));
        along
    }

    /// Send no more. Returns how many packets there were, when the client has read them: it does so
    /// before it sends one itself.
    async fn stop(&self, socket: &UdpSocket) -> u64 {
        MEANWHILE.set(Box::new(|| ()));
        next(socket, 3).await;
        self.sent.get().into()
    }
}

/// Talk with the client that called us until it has sent something 32 times after its ACK number
/// `acks`, and hang up. All that comes must be under `ours`, but for a hello `shaken` that was sent
/// again before.
async fn talk_and_hang_up(
    server: &Server,
    to: SocketAddr,
    (ours, theirs): (u8, u8),
    shaken: Option<u8>,
    acks: usize,
) {
    let along = Along::start(&server.media, to, theirs);
    let mut heard = Vec::new();
    let mut after = 0;
    for _ in 0..1000 {
        if after == 32 {
            along.stop(&server.media).await;
            return server.hang_up();
        }
        after += u16::from(server.requests(Method::Ack).len() >= acks);
        heard.extend(next(&server.media, 1).await);
        heard.dedup();
        if shaken.is_some_and(|n| heard.first() == Some(&Hello(n))) {
            heard.remove(0);
        }
        assert!(heard.is_empty() || heard == [Under(ours)], "{heard:?}");
    }
    panic!("the call did not go on: {heard:?}");
}

/// An incoming call with DTLS, answered and acknowledged; its handshake is still to come.
struct Answered<'a> {
    server: &'a Server,
    to: String,
    at: SocketAddr,
    seq: Cell<u16>,
}

impl<'a> Answered<'a> {
    async fn new(server: &'a Server) -> Answered<'a> {
        let answered = server.final_response().await;
        assert_eq!(answered.status, 200);
        let answer = String::from_utf8(answered.body.to_vec()).unwrap();
        let call = Answered {
            server,
            to: answered.headers.get("To").unwrap().to_string(),
            at: SocketAddr::from(([127, 0, 0, 1], port_of(&answer, "audio"))),
            seq: Default::default(),
        };
        call.send(Method::Ack, 1, "");
        call
    }

    fn send(&self, method: Method, cseq: u32, body: &str) {
        let bytes = request(self.server.port, method, cseq, &self.to, body);
        self.server.send.send(bytes).unwrap();
    }

    /// The client's answer to a re-INVITE that must be taken.
    async fn reinvite(&self, cseq: u32, body: &str) -> String {
        self.send(Method::Invite, cseq, body);
        let response = self.server.final_response_to(cseq).await;
        self.send(Method::Ack, cseq, "");
        assert_eq!(response.status, 200);
        String::from_utf8(response.body.to_vec()).unwrap()
    }

    async fn say(&self, socket: &UdpSocket, key: u8) {
        let seq = self.seq.replace(self.seq.get() + 1);
        let packet = audio_packet(seq, Some(key));
        socket.send_to(&packet, self.at).await.unwrap();
    }

    /// Send `count` packets of audio, each when the client has sent one, and return what came: at a
    /// pace of our own the client, on the same slow thread, would hear silence.
    async fn talk(&self, socket: &UdpSocket, key: u8, count: u16) -> Vec<Came> {
        let mut heard = Vec::new();
        for _ in 0..count {
            self.say(socket, key).await;
            heard.extend(next(socket, 1).await);
        }
        heard.dedup();
        heard
    }

    async fn hang_up(self, mut events: mpsc::UnboundedReceiver<ListenProgress>) -> CallReport {
        self.send(Method::Bye, 90, "");
        loop {
            if let ListenProgress::Ended(report) = events.recv().await.unwrap() {
                return report;
            }
        }
    }
}

/// Run `$script` as the far end of an incoming call that offers `$setup`.
macro_rules! incoming {
    ($setup:expr, |$server:ident, $call:ident| $script:block) => {
        incoming!($setup, |$server, $call, _srtp| $script)
    };
    ($setup:expr, |$server:ident, $call:ident, $srtp:ident| $script:block) => {{
        let offer = audio($setup, THEIR_PRINT, &[]);
        let offer: Vec<&str> = offer.iter().map(String::as_str).collect();
        let $server = server(None, Some(&offer)).await;
        let (client, $srtp) = $server
            .dtls_client(MediaEncryption::Required, KeyExchange::Dtls)
            .await;
        let (progress, events) = mpsc::unbounded_channel();
        let script = async {
            let $call = Answered::new(&$server).await;
            $script
            $call.hang_up(events).await
        };
        to_its_end(listen_with(&$server, client, progress, script)).await
    }};
}

fn text(socket: &UdpSocket, lines: &[String]) -> String {
    let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
    description(socket.local_addr().unwrap().port(), &lines)
}

/// Hold and resume by the far end, with and without an address, keep one association in either
/// role, though its offers leave the role open again.
#[tokio::test]
async fn srtp_reinvite_dtls_of_the_far_end_keeps_the_association() {
    for (setup, answered) in [("actpass", "a=setup:active"), ("active", "a=setup:passive")] {
        let sent = Cell::new(0);
        let report = incoming!(setup, |server, call, srtp| {
            let socket = &server.media;
            let (ours, theirs) = match setup {
                "actpass" => {
                    let (n, _) = shake_as_server(socket).await;
                    (client_key(n), server_key(n))
                }
                _ => {
                    shake_as_client(socket, call.at, 9).await;
                    (server_key(9), client_key(9))
                }
            };
            let along = Along::start(socket, call.at, theirs);
            assert_eq!(next(socket, 5).await, [Under(ours)]);
            // Made once for each direction: a new one would count packets from the start again.
            let made = |srtp: &FakeSrtp| srtp.sessions.lock().unwrap().len();
            assert_eq!(made(&srtp), 2);
            let same = text(socket, &audio("actpass", THEIR_PRINT, &[]));
            let hold = text(socket, &audio("actpass", THEIR_PRINT, &["a=inactive"]));
            let nowhere = hold.replace("c=IN IP4 127.0.0.1", "c=IN IP4 0.0.0.0");
            for (cseq, offer) in [
                (2, &hold),
                (3, &same),
                (4, &nowhere),
                (5, &same),
                (6, &same),
            ] {
                let answer = call.reinvite(cseq, offer).await;
                assert!(answer.contains(answered), "{answer}");
                assert!(answer.contains("a=fingerprint:sha-256 A1:A1:"), "{answer}");
                if offer == &same {
                    assert_eq!(next(socket, 5).await, [Under(ours)]);
                }
            }
            assert_eq!(made(&srtp), 2);
            sent.set(along.stop(socket).await);
        });
        assert_eq!(report.stats.received, sent.get());
        assert_eq!(report.reason, EndReason::RemoteBye);
    }
}

/// Another certificate, role or address of the far end is another association: nothing goes out
/// before its keys, nor is anything taken under the old ones.
#[tokio::test]
async fn srtp_reinvite_dtls_with_a_change_brings_a_new_handshake() {
    enum Change {
        Certificate,
        Role,
        Address,
    }
    for change in [Change::Certificate, Change::Role, Change::Address] {
        let sent = Cell::new(0);
        let report = incoming!("actpass", |server, call| {
            let (n, _) = shake_as_server(&server.media).await;
            let old = server_key(n);
            let heard = call.talk(&server.media, old, 5).await;
            assert_eq!(heard, [Under(client_key(n))]);
            let elsewhere = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
            let (socket, setup, print) = match change {
                Change::Certificate => (&server.media, "actpass", NEW_PRINT),
                Change::Role => (&server.media, "active", THEIR_PRINT),
                Change::Address => (&elsewhere, "actpass", THEIR_PRINT),
            };
            call.reinvite(2, &text(socket, &audio(setup, print, &[])))
                .await;
            // What was sent before the change is still in our socket.
            let late = came(&server.media, Duration::from_millis(5)).await;
            assert!(!late.contains(&Hello(n)));
            // Longer than the far end may be silent when it has keys.
            let mut waiting = Vec::new();
            for _ in 0..8 {
                call.say(socket, old).await;
                waiting.extend(came(socket, Duration::from_millis(20)).await);
            }
            let keys = match change {
                Change::Role => {
                    assert!(waiting.is_empty(), "{waiting:?}");
                    shake_as_client(socket, call.at, 9).await;
                    (server_key(9), client_key(9))
                }
                _ => {
                    assert!(waiting.iter().all(|c| *c == Hello(n + 1)), "{waiting:?}");
                    let (hello_to, _) = next_on(socket).await;
                    assert_eq!(hello_to[..3], [22, b'C', n + 1]);
                    let answer = hello(b'S', n + 1, print);
                    socket.send_to(&answer, call.at).await.unwrap();
                    (client_key(n + 1), server_key(n + 1))
                }
            };
            let along = Along::start(socket, call.at, keys.1);
            // The handshake was long, but that was no silence, and there is no other.
            let between = before(socket, Under(keys.0)).await;
            assert!(between.iter().all(|c| *c == Hello(n + 1)), "{between:?}");
            assert_eq!(next(socket, 5).await, [Under(keys.0)]);
            sent.set(along.stop(socket).await);
        });
        assert_eq!(report.stats.received, 5 + sent.get());
    }
}

/// A far end that goes over to keys in the description, and back, gets a key of ours that was not
/// in use before.
#[tokio::test]
async fn srtp_reinvite_dtls_to_sdes_and_back() {
    let sent = Cell::new(0);
    let report = incoming!("actpass", |server, call| {
        let socket = &server.media;
        let (n, _) = shake_as_server(socket).await;
        call.talk(socket, server_key(n), 5).await;
        let sdes = ["m=audio PORT RTP/SAVP 0".into(), crypto(21)];
        let answer = call.reinvite(2, &text(socket, &sdes)).await;
        // Keys 1 and 2 were made for the call, for audio and video.
        assert!(answer.contains(&our_key(3)), "{answer}");
        came(socket, Duration::from_millis(5)).await;
        assert_eq!(call.talk(socket, 21, 5).await, [Under(3)]);
        let back = text(socket, &audio("actpass", THEIR_PRINT, &[]));
        call.reinvite(3, &back).await;
        came(socket, Duration::from_millis(5)).await;
        assert_eq!(shake_as_server(socket).await.0, n + 1);
        let along = Along::start(socket, call.at, server_key(n + 1));
        assert_eq!(next(socket, 5).await, [Under(client_key(n + 1))]);
        sent.set(along.stop(socket).await);
        let answer = call.reinvite(4, &text(socket, &sdes)).await;
        assert!(answer.contains(&our_key(4)), "{answer}");
    });
    assert_eq!(report.stats.received, 10 + sent.get());
}

/// The far end says nothing has changed, but has lost the association and waits for a hello, as
/// Asterisk does: silence after the re-INVITE has us begin anew, with the old keys until then.
#[tokio::test]
async fn srtp_reinvite_dtls_after_which_the_far_end_is_silent_brings_a_new_handshake() {
    let report = incoming!("actpass", |server, call| {
        let socket = &server.media;
        let (n, _) = shake_as_server(socket).await;
        call.talk(socket, server_key(n), 5).await;
        // Silence alone, or on hold, is nothing.
        let quiet = came(socket, Duration::from_millis(250)).await;
        assert_eq!(quiet, [Under(client_key(n))]);
        let hold = audio("actpass", THEIR_PRINT, &["a=recvonly"]);
        call.reinvite(2, &text(socket, &hold)).await;
        let quiet = came(socket, Duration::from_millis(250)).await;
        assert_eq!(quiet, [Under(client_key(n))]);

        let same = text(socket, &audio("actpass", THEIR_PRINT, &[]));
        call.reinvite(3, &same).await;
        let silent = before(socket, Hello(n + 1)).await;
        assert_eq!(silent, [Under(client_key(n))]);
        // Another re-INVITE meanwhile has it forget that hello too.
        call.reinvite(4, &same).await;
        before(socket, Hello(n + 2)).await;
        // Until it answers, the old keys are good both ways; a stranger's answer changes nothing.
        let old = call.talk(socket, server_key(n), 3).await;
        assert!(old.contains(&Under(client_key(n))), "{old:?}");
        let wrong = hello(b'S', n + 2, NEW_PRINT);
        socket.send_to(&wrong, call.at).await.unwrap();
        within(MOMENT, std::future::pending::<()>()).await;
        let old = call.talk(socket, server_key(n), 3).await;
        // Our hello may be repeated meanwhile.
        let mut media = old.clone();
        media.retain(|came| *came != Hello(n + 2));
        media.dedup();
        assert_eq!(media, [Under(client_key(n))], "{old:?}");

        call.reinvite(5, &same).await;
        before(socket, Hello(n + 3)).await;
        let answer = hello(b'S', n + 3, THEIR_PRINT);
        socket.send_to(&answer, call.at).await.unwrap();
        within(MOMENT, std::future::pending::<()>()).await;
        came(socket, Duration::from_millis(5)).await;
        let new = call.talk(socket, server_key(n + 3), 5).await;
        assert_eq!(new, [Under(client_key(n + 3))]);
    });
    assert_eq!(report.stats.received, 16);
}

/// The next hello of the client on `socket`.
async fn hello_on(socket: &UdpSocket) -> u8 {
    let hello = async {
        loop {
            for came in next(socket, 1).await {
                if let Hello(n) = came {
                    return n;
                }
            }
        }
    };
    let hello = within(Duration::from_secs(3), hello).await;
    hello.expect("no hello")
}

/// The far end of a call with video forgets both associations when it has our answer to its
/// re-INVITE, as Asterisk does. A hello of ours before that would be lost on it, so none goes out
/// until its ACK says that it has the answer. `send` sends a request of the far end.
async fn waits_for_the_ack(
    server: &Server,
    video: &UdpSocket,
    offer: &str,
    send: impl Fn(Method, u32, &str),
) {
    let sockets: [&UdpSocket; 2] = [&server.media, video];
    let (audio_n, _) = shake_as_server(sockets[0]).await;
    let (video_n, _) = shake_as_server(sockets[1]).await;
    send(Method::Invite, 2, offer);
    assert_eq!(server.final_response_to(2).await.status, 200);
    // Longer than either stream waits for a far end that is silent.
    let time = Duration::from_millis(450);
    let (audio, pictures) = tokio::join!(came(sockets[0], time), came(sockets[1], time));
    assert_eq!(audio, [Under(client_key(audio_n))], "audio before the ACK");
    assert_eq!(
        pictures,
        [Under(client_key(video_n))],
        "video before the ACK"
    );
    send(Method::Ack, 2, "");
    let (audio, pictures) = tokio::join!(hello_on(sockets[0]), hello_on(sockets[1]));
    let last = audio_n.max(video_n);
    assert!(audio > last && pictures > last, "{audio} {pictures} {last}");
}

fn with_video(setup: &str, video: &UdpSocket) -> Vec<String> {
    let port = video.local_addr().unwrap().port();
    let mut lines = audio(setup, THEIR_PRINT, &[]);
    lines.push(format!("m=video {port} {DTLS} 96"));
    lines.extend(H264.map(String::from));
    lines.extend(dtls_lines(setup, THEIR_PRINT));
    lines
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn srtp_reinvite_dtls_a_new_handshake_waits_for_the_ack() {
    let (video, _reports) = pair().await;
    let offer = with_video("actpass", &video);
    let lines: Vec<&str> = offer.iter().map(String::as_str).collect();
    let server = server(None, Some(&lines)).await;
    let (client, _) = server
        .dtls_client(MediaEncryption::Required, KeyExchange::Dtls)
        .await;
    let (progress, events) = mpsc::unbounded_channel();
    let script = async {
        let call = Answered::new(&server).await;
        let offer = text(&server.media, &offer);
        waits_for_the_ack(&server, &video, &offer, |m, n, body| call.send(m, n, body)).await;
        call.hang_up(events).await
    };
    let report = to_its_end(listen_with(&server, client, progress, script)).await;
    assert_eq!(report.reason, EndReason::RemoteBye);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn srtp_reinvite_dtls_a_new_handshake_waits_for_the_ack_in_a_call_we_placed() {
    let (video, _reports) = pair().await;
    let answer = with_video("passive", &video);
    let server = server_that(Some(Box::new(move |_: &str| (200, answer.clone()))), None).await;
    let (client, _) = server
        .dtls_client(MediaEncryption::Required, KeyExchange::Dtls)
        .await;
    let (progress, _kept) = mpsc::unbounded_channel();
    let options = CallOptions {
        duration: Duration::from_secs(3600),
        ..call_options()
    };
    let call = client.call_with_video(server.account(), options, camera(), progress);
    let far = async {
        server.answered_offer("audio").await;
        // Our ACK has both ends of the call, as the far end has them the other way round.
        let ack = server.requests(Method::Ack).remove(0);
        let of = |name| ack.headers.get(name).unwrap().to_string();
        let send = |method, cseq, body: &str| {
            let bytes = request(server.port, method, cseq, &of("From"), body);
            let text = String::from_utf8(bytes).unwrap();
            let text = text
                .replace("<sip:1003@example.com>;tag=abc", &of("To"))
                .replace("invite-1@test", &of("Call-ID"));
            server.send.send(text.into_bytes()).unwrap();
        };
        let offer = text(&server.media, &with_video("actpass", &video));
        waits_for_the_ack(&server, &video, &offer, send).await;
        send(Method::Bye, 3, "");
    };
    let (report, ()) = both(call, far).await;
    assert_eq!(report.unwrap().reason, EndReason::RemoteBye);
}

/// When our process stood still, it is late with several packets, and may be slow with each. The
/// far end was not silent: what it sent waits in our socket.
#[tokio::test]
async fn srtp_reinvite_dtls_a_process_that_stood_still_keeps_the_association() {
    incoming!("actpass", |server, call| {
        let socket = &server.media;
        let (n, _) = shake_as_server(socket).await;
        let same = text(socket, &audio("actpass", THEIR_PRINT, &[]));
        let along = Along::start(socket, call.at, server_key(n));
        call.reinvite(2, &same).await;
        along.slow.set(20);
        // The client is on this thread too.
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(next(socket, 30).await, [Under(client_key(n))]);
    });
}

/// The far end may begin anew once for each re-INVITE, and not without one.
#[tokio::test]
async fn srtp_reinvite_dtls_a_far_end_begins_anew_once_for_each_reinvite() {
    incoming!("active", |server, call| {
        let socket = &server.media;
        shake_as_client(socket, call.at, 9).await;
        // `came` takes no answer to a hello.
        let refused = async |n: u8, key: u8| {
            let ours = hello(b'C', n, THEIR_PRINT);
            socket.send_to(&ours, call.at).await.unwrap();
            let heard = came_at_last(socket, Duration::from_millis(150)).await;
            assert_eq!(heard, [Under(key)], "hello {n}");
        };
        refused(10, server_key(9)).await;
        let same = text(socket, &audio("actpass", THEIR_PRINT, &[]));
        call.reinvite(2, &same).await;
        let ours = hello(b'C', 10, THEIR_PRINT);
        socket.send_to(&ours, call.at).await.unwrap();
        answered_by_server(socket, 10).await;
        came(socket, Duration::from_millis(40)).await;
        refused(11, server_key(10)).await;
        // One that brings another association has its own handshake, and no other.
        let new = text(socket, &audio("active", NEW_PRINT, &[]));
        call.reinvite(3, &new).await;
        came(socket, Duration::from_millis(5)).await;
        let ours = hello(b'C', 12, NEW_PRINT);
        socket.send_to(&ours, call.at).await.unwrap();
        let (answer, _) = next_on(socket).await;
        assert_eq!(answer, hello(b'S', 12, OUR_PRINT));
        came(socket, Duration::from_millis(40)).await;
        let ours = hello(b'C', 13, NEW_PRINT);
        socket.send_to(&ours, call.at).await.unwrap();
        let heard = came_at_last(socket, Duration::from_millis(150)).await;
        assert_eq!(heard, [Under(server_key(12))]);
    });
}

/// A hello of the far end's own is answered before its ACK: it shows that the far end has begun anew.
#[tokio::test]
async fn srtp_reinvite_dtls_a_hello_that_comes_before_the_ack_is_answered() {
    incoming!("active", |server, call| {
        let socket = &server.media;
        shake_as_client(socket, call.at, 9).await;
        let same = text(socket, &audio("actpass", THEIR_PRINT, &[]));
        call.send(Method::Invite, 2, &same);
        assert_eq!(server.final_response_to(2).await.status, 200);
        let ours = hello(b'C', 10, THEIR_PRINT);
        socket.send_to(&ours, call.at).await.unwrap();
        answered_by_server(socket, 10).await;
        call.send(Method::Ack, 2, "");
        let after = came_at_last(socket, Duration::from_millis(100)).await;
        assert_eq!(after, [Under(server_key(10))]);
    });
}

/// A far end that only listens can begin anew: it is not on hold, and needs the keys of what we send.
#[tokio::test]
async fn srtp_reinvite_dtls_a_far_end_that_only_listens_gets_new_keys() {
    incoming!("active", |server, call| {
        let socket = &server.media;
        shake_as_client(socket, call.at, 9).await;
        let listens = audio("actpass", THEIR_PRINT, &["a=recvonly"]);
        call.reinvite(2, &text(socket, &listens)).await;
        let ours = hello(b'C', 10, THEIR_PRINT);
        socket.send_to(&ours, call.at).await.unwrap();
        answered_by_server(socket, 10).await;
        let after = came_at_last(socket, Duration::from_millis(100)).await;
        assert_eq!(after, [Under(server_key(10))]);
    });
}

/// The far end is our client and begins anew when we put it on hold, as Asterisk does. It cannot
/// answer until we resume, so we answer its hello then, and only then.
#[tokio::test]
async fn srtp_reinvite_dtls_a_hello_that_comes_on_hold_is_answered_at_the_resume() {
    let answer = Box::new(|offer: &str| {
        let held = offer.contains("a=sendonly");
        let more: &[&str] = if held { &["a=recvonly"] } else { &[] };
        (200, audio("active", THEIR_PRINT, more))
    });
    let server = server_that(Some(answer), None).await;
    let (client, _) = server
        .dtls_client(MediaEncryption::Required, KeyExchange::Dtls)
        .await;
    let (progress, _kept) = mpsc::unbounded_channel();
    let options = CallOptions {
        duration: Duration::from_secs(3600),
        hold_at: Some(Duration::from_millis(300)),
        hold_for: Duration::from_millis(700),
        ..call_options()
    };
    let call = client.call(server.account(), options, progress);
    let far = async {
        let socket = &server.media;
        server.waits.store(2, Ordering::Relaxed);
        let to = server.first_answered_offer("audio").await;
        shake_as_client(socket, to, 9).await;
        // The first comes before the answer to the hold, the second before that to the resume.
        for (method, count) in [(Method::Invite, 2), (Method::Ack, 2)] {
            while server.requests(method.clone()).len() < count {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            came(socket, Duration::from_millis(5)).await;
            let ours = hello(b'C', 10, THEIR_PRINT);
            socket.send_to(&ours, to).await.unwrap();
            let on_hold = came(socket, Duration::from_millis(150)).await;
            assert!(!on_hold.contains(&Under(server_key(10))));
            server.waits.fetch_add(1, Ordering::Relaxed);
        }
        answered_by_server(socket, 10).await;
        assert_eq!(server.requests(Method::Invite).len(), 3);
        let after = came_at_last(socket, Duration::from_millis(100)).await;
        assert_eq!(after, [Under(server_key(10))]);
        // The hold and the resume allow two new handshakes, not three.
        let ours = hello(b'C', 11, THEIR_PRINT);
        socket.send_to(&ours, to).await.unwrap();
        answered_by_server(socket, 11).await;
        let after = came_at_last(socket, Duration::from_millis(100)).await;
        assert_eq!(after, [Under(server_key(11))]);
        let ours = hello(b'C', 12, THEIR_PRINT);
        socket.send_to(&ours, to).await.unwrap();
        let after = came_at_last(socket, Duration::from_millis(100)).await;
        assert_eq!(after, [Under(server_key(11))]);
        server.hang_up();
    };
    let (report, ()) = both(call, far).await;
    assert_eq!(report.unwrap().holds, 1);
}

/// A hold that is refused is none: a hello that came meanwhile is answered.
#[tokio::test]
async fn srtp_reinvite_dtls_a_hello_that_comes_on_a_refused_hold_is_answered() {
    let answer = Box::new(|offer: &str| {
        let status = if offer.contains("a=sendonly") {
            488
        } else {
            200
        };
        (status, audio("active", THEIR_PRINT, &[]))
    });
    let server = server_that(Some(answer), None).await;
    let (client, _) = server
        .dtls_client(MediaEncryption::Required, KeyExchange::Dtls)
        .await;
    let (progress, _kept) = mpsc::unbounded_channel();
    let options = CallOptions {
        duration: Duration::from_secs(3600),
        hold_at: Some(Duration::from_millis(300)),
        ..call_options()
    };
    let call = client.call(server.account(), options, progress);
    let far = async {
        let socket = &server.media;
        server.waits.store(2, Ordering::Relaxed);
        let to = server.first_answered_offer("audio").await;
        shake_as_client(socket, to, 9).await;
        let hold = async {
            while server.requests(Method::Invite).len() < 2 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        within(Duration::from_secs(3), hold).await.expect("no hold");
        let ours = hello(b'C', 10, THEIR_PRINT);
        socket.send_to(&ours, to).await.unwrap();
        let before = came_at_last(socket, Duration::from_millis(100)).await;
        assert_eq!(before, [Under(server_key(9))]);
        server.waits.store(3, Ordering::Relaxed);
        answered_by_server(socket, 10).await;
        let after = came_at_last(socket, Duration::from_millis(100)).await;
        assert_eq!(after, [Under(server_key(10))]);
        server.hang_up();
    };
    let (report, ()) = both(call, far).await;
    assert_eq!(report.unwrap().holds, 0);
}

/// Our hold and resume, and a refresh of the session, keep the association: the offers leave the
/// role open, with the same certificate, and the far end answers with the role that it has.
#[tokio::test]
async fn srtp_reinvite_dtls_of_ours_keeps_the_association() {
    for (setup, timer) in [("passive", false), ("active", false), ("active", true)] {
        let answer = Box::new(move |offer: &str| {
            assert!(offer.contains("a=setup:actpass"), "{offer}");
            assert!(offer.contains("a=fingerprint:sha-256 A1:A1:"), "{offer}");
            (200, audio(setup, THEIR_PRINT, &[]))
        });
        let server = server_that(Some(answer), None).await;
        let (client, _) = server
            .dtls_client(MediaEncryption::Required, KeyExchange::Dtls)
            .await;
        let (progress, _kept) = mpsc::unbounded_channel();
        let options = CallOptions {
            duration: Duration::from_secs(3600),
            hold_at: (!timer).then_some(Duration::from_millis(400)),
            hold_for: Duration::from_millis(300),
            session_expires: timer.then_some(SessionTimerConfig {
                interval: 1,
                min_se: 1,
            }),
            ..call_options()
        };
        let call = client.call(server.account(), options, progress);
        let far = async {
            let to = server.answered_offer("audio").await;
            let (ours, theirs) = if setup == "active" {
                shake_as_client(&server.media, to, 9).await;
                (server_key(9), client_key(9))
            } else {
                let (n, _) = shake_as_server(&server.media).await;
                (client_key(n), server_key(n))
            };
            // The ACKs are of the call and the refresh, or of the call, the hold and the resume.
            let acks = if timer { 2 } else { 3 };
            talk_and_hang_up(&server, to, (ours, theirs), None, acks).await;
        };
        let (report, ()) = both(call, far).await;
        let report = report.unwrap();
        assert_eq!(report.reason, EndReason::RemoteBye);
        assert_eq!(report.holds, u32::from(!timer));
        assert_eq!(report.session_refreshes_sent > 0, timer);
        // But for some on their way at the resume.
        assert!(
            timer || report.rtp_received_after_resume >= 30,
            "{report:?}"
        );
    }
}

/// The far end loses the association with a resume or a refresh of ours. It has answered that, so
/// there is no ACK of its own to wait for: its silence alone has us begin anew.
#[tokio::test]
async fn srtp_reinvite_dtls_of_ours_after_which_the_far_end_is_silent_brings_a_new_handshake() {
    for refresh in [false, true] {
        let answer = Box::new(|offer: &str| {
            let held = offer.contains("a=sendonly");
            let more: &[&str] = if held { &["a=recvonly"] } else { &[] };
            (200, audio("passive", THEIR_PRINT, more))
        });
        let server = server_that(Some(answer), None).await;
        server.waits.store(2, Ordering::Relaxed);
        let (client, _) = server
            .dtls_client(MediaEncryption::Required, KeyExchange::Dtls)
            .await;
        let (progress, _kept) = mpsc::unbounded_channel();
        let options = CallOptions {
            duration: Duration::from_secs(3600),
            hold_at: (!refresh).then_some(Duration::from_millis(300)),
            hold_for: Duration::from_millis(300),
            session_expires: refresh.then_some(SessionTimerConfig {
                interval: 1,
                min_se: 1,
            }),
            ..call_options()
        };
        let call = client.call(server.account(), options, progress);
        let far = async {
            let (n, _) = shake_as_server(&server.media).await;
            // The client's own re-INVITE is answered after the first handshake.
            server.waits.store(usize::MAX, Ordering::Relaxed);
            let silent = before(&server.media, Hello(n + 1)).await;
            assert_eq!(silent, [Under(client_key(n))], "refresh: {refresh}");
            server.hang_up();
        };
        let (report, ()) = both(call, far).await;
        let report = report.unwrap();
        assert_eq!(report.reason, EndReason::RemoteBye);
        assert_eq!(report.holds, u32::from(!refresh));
    }
}

/// The far end answers a hold of ours with another certificate, or with another role.
#[tokio::test]
async fn srtp_reinvite_dtls_of_ours_answered_with_a_change_brings_a_new_handshake() {
    for (setup, print) in [("passive", NEW_PRINT), ("active", THEIR_PRINT)] {
        let changed = AtomicBool::new(false);
        let answer = Box::new(move |offer: &str| {
            let held = offer.contains("a=sendonly");
            let more: &[&str] = if held { &["a=recvonly"] } else { &[] };
            match changed.fetch_or(held, Ordering::Relaxed) || held {
                true => (200, audio(setup, print, more)),
                false => (200, audio("passive", THEIR_PRINT, more)),
            }
        });
        let server = server_that(Some(answer), None).await;
        server.waits.store(2, Ordering::Relaxed);
        let (client, _) = server
            .dtls_client(MediaEncryption::Required, KeyExchange::Dtls)
            .await;
        let (progress, mut events) = mpsc::unbounded_channel();
        let options = CallOptions {
            duration: Duration::from_secs(3600),
            hold_at: Some(Duration::from_millis(300)),
            hold_for: Duration::from_millis(300),
            ..call_options()
        };
        let call = client.call(server.account(), options, progress);
        let far = async {
            let (n, to) = shake_as_server(&server.media).await;
            // The hold is answered after the first handshake, however late that came. The client
            // goes by the answer from then on.
            server.waits.store(usize::MAX, Ordering::Relaxed);
            while events.recv().await.expect("no hold") != CallProgress::Held {}
            let keys = if setup == "active" {
                let old = came(&server.media, MOMENT).await;
                assert_eq!(old, [Under(client_key(n))]);
                shake_as_client(&server.media, to, 9).await;
                (server_key(9), client_key(9))
            } else {
                let old = before(&server.media, Hello(n + 1)).await;
                assert_eq!(old, [Under(client_key(n))]);
                let answer = hello(b'S', n + 1, print);
                server.media.send_to(&answer, to).await.unwrap();
                (client_key(n + 1), server_key(n + 1))
            };
            // The ACKs are of the call, the hold and the resume, which changes nothing more.
            talk_and_hang_up(&server, to, keys, Some(n + 1), 3).await;
        };
        let (report, ()) = both(call, far).await;
        let report = report.unwrap();
        assert_eq!((report.reason, report.holds), (EndReason::RemoteBye, 1));
    }
}
