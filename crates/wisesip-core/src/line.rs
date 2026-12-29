//! A connection to a TURN server, over TCP or TLS, for one of the sockets of a call's stream.
//!
//! A connection that stalls keeps everything and brings it late, when it is of no use any more. So
//! little may wait in the system, and what waits here for too long is thrown away.

use crate::tls::{TlsProvider, TlsStream};
use std::{
    collections::VecDeque,
    io,
    net::SocketAddr,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::TcpSocket,
    sync::{Notify, mpsc},
    task::JoinHandle,
};
use wisesip_ice::{Class, Framer, Message, framed};

/// How much of a stream may wait for a connection that is slower than it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Patience {
    /// Media that has waited longer than this is not sent any more.
    oldest: Duration,
    /// How much the system may hold that the server has not got yet. What it holds cannot be thrown
    /// away. Linux doubles this.
    unsent: u32,
}

impl Patience {
    /// The system holds a second and a half of audio, and on Linux up to three. Less would be too
    /// little for a slow round trip.
    pub(crate) const AUDIO: Patience = Patience {
        oldest: Duration::from_millis(200),
        unsent: 16 * 1024,
    };
    /// A whole picture goes out at once, and a slow connection needs its time for it. Without its
    /// end it is of no use, and the next one is as big.
    pub(crate) const VIDEO: Patience = Patience {
        oldest: Duration::from_secs(1),
        unsent: 64 * 1024,
    };
}

/// How many messages of a relay wait for the call to take them, before the server has to wait.
pub(crate) const WAITING: usize = 64;

/// What came over the connection for `component` to the relay with this number.
pub(crate) struct Came {
    pub(crate) relay: usize,
    pub(crate) component: u8,
    /// A whole message, or why the connection has ended.
    pub(crate) what: Result<Vec<u8>, String>,
}

/// Connect to `server`. With `tls`, the certificate has to be for that name.
pub(crate) async fn connect(
    server: SocketAddr,
    tls: Option<(&str, &dyn TlsProvider)>,
    patience: Patience,
) -> io::Result<Box<dyn TlsStream>> {
    let socket = match server {
        SocketAddr::V4(_) => TcpSocket::new_v4()?,
        SocketAddr::V6(_) => TcpSocket::new_v6()?,
    };
    socket.set_send_buffer_size(patience.unsent)?;
    let stream = socket.connect(server).await?;
    // Each packet matters now.
    stream.set_nodelay(true)?;
    Ok(match tls {
        Some((name, provider)) => provider.connect(name, stream).await?,
        None => Box::new(stream),
    })
}

/// A connection that is up. Dropped, it closes.
pub(crate) struct Line {
    out: Arc<Outbox>,
    task: JoinHandle<()>,
}

impl Drop for Line {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Line {
    /// Everything that comes over `stream` goes to `to`, for the relay with number `relay`.
    pub(crate) fn new(
        stream: Box<dyn TlsStream>,
        (relay, component): (usize, u8),
        to: mpsc::Sender<Came>,
        patience: Patience,
    ) -> Line {
        let out = Arc::new(Outbox::new(patience.oldest));
        let waiting = out.clone();
        let task = tokio::spawn(async move {
            let (reader, writer) = tokio::io::split(stream);
            let came = |what| Came {
                relay,
                component,
                what,
            };
            let ended = tokio::select! {
                ended = read(reader, &to, came) => ended,
                ended = write(writer, &waiting) => ended,
            };
            let _ = to.send(came(Err(ended.to_string()))).await;
        });
        Line { out, task }
    }

    /// Send a message of TURN as soon as there is room.
    pub(crate) fn send(&self, message: Vec<u8>) {
        self.out.push(message);
    }
}

async fn read(
    mut stream: impl AsyncRead + Unpin,
    to: &mpsc::Sender<Came>,
    came: impl Fn(Result<Vec<u8>, String>) -> Came,
) -> io::Error {
    let mut framer = Framer::new();
    let mut buffer = vec![0; 8 * 1024];
    loop {
        match stream.read(&mut buffer).await {
            Ok(0) => return io::Error::other("the server has closed it"),
            Ok(n) => framer.push(&buffer[..n]),
            Err(e) => return e,
        }
        while let Some(message) = framer.next_message() {
            match message {
                Ok(message) => {
                    let _ = to.send(came(Ok(message))).await;
                }
                Err(e) => return io::Error::other(e),
            }
        }
    }
}

async fn write(mut stream: impl AsyncWrite + Unpin, waiting: &Outbox) -> io::Error {
    loop {
        let message = waiting.next().await;
        // TLS keeps what is written to itself until it is flushed.
        let written = async {
            stream.write_all(&message).await?;
            stream.flush().await
        };
        if let Err(e) = written.await {
            return e;
        }
    }
}

/// What waits to go out.
struct Outbox {
    oldest: Duration,
    waiting: Mutex<VecDeque<(Instant, Vec<u8>)>>,
    more: Notify,
}

/// What the server has to get, however late: all but media, and what is lost like media.
fn is_request(message: &[u8]) -> bool {
    Message::parse(message).is_ok_and(|message| message.class() == Class::Request)
}

impl Outbox {
    fn new(oldest: Duration) -> Outbox {
        Outbox {
            oldest,
            waiting: Mutex::default(),
            more: Notify::new(),
        }
    }

    fn locked(&self) -> MutexGuard<'_, VecDeque<(Instant, Vec<u8>)>> {
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn push(&self, message: Vec<u8>) {
        let mut waiting = self.locked();
        waiting.retain(|(since, message)| since.elapsed() <= self.oldest || is_request(message));
        waiting.push_back((Instant::now(), framed(message)));
        drop(waiting);
        self.more.notify_one();
    }

    fn take(&self) -> Option<Vec<u8>> {
        let mut waiting = self.locked();
        while let Some((since, message)) = waiting.pop_front() {
            if since.elapsed() <= self.oldest || is_request(&message) {
                return Some(message);
            }
        }
        None
    }

    async fn next(&self) -> Vec<u8> {
        loop {
            if let Some(message) = self.take() {
                return message;
            }
            self.more.notified().await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::{net::TcpListener, time::sleep};
    use wisesip_ice::{Builder, TransactionId};

    /// Audio on a channel, with its number and the time it was sent in it.
    fn audio(n: u16, start: Instant) -> Vec<u8> {
        let mut message = vec![0x40, 0, 0x07, 0xd0];
        message.extend(n.to_be_bytes());
        message.extend((start.elapsed().as_millis() as u16).to_be_bytes());
        message.resize(4 + 2000, 0);
        message
    }

    fn request() -> Vec<u8> {
        let request = Builder::new(Class::Request, 4, TransactionId([1; 12]));
        request.finish(None, false).unwrap()
    }

    /// The server stops reading for two seconds. What was sent meanwhile is lost but for what the
    /// system held; what is sent afterwards comes at once, and a request is not lost.
    #[tokio::test]
    async fn a_stall_costs_the_audio_of_the_stall_and_nothing_after_it() {
        let listener = TcpSocket::new_v4().unwrap();
        // It inherits this: what the server's side holds is not ours to throw away.
        listener.set_recv_buffer_size(4096).unwrap();
        listener.bind("127.0.0.1:0".parse().unwrap()).unwrap();
        let listener: TcpListener = listener.listen(1).unwrap();
        let connected = connect(listener.local_addr().unwrap(), None, Patience::AUDIO);
        let (stream, accepted) = tokio::join!(connected, listener.accept());
        let (to, _come) = mpsc::channel(WAITING);
        let line = Line::new(stream.unwrap(), (0, 1), to, Patience::AUDIO);
        let mut server = accepted.unwrap().0;
        const OLDEST: Duration = Patience::AUDIO.oldest;
        let start = Instant::now();
        let stall = Duration::from_secs(2);

        let send = async {
            for n in 0..600u16 {
                line.send(audio(n, start));
                if n == 200 {
                    line.send(request());
                }
                sleep(Duration::from_millis(5)).await;
            }
        };
        let hear = async {
            sleep(stall).await;
            let (mut framer, mut buffer) = (Framer::new(), vec![0; 4096]);
            let (mut old, mut fresh, mut requests, mut last) = (0, 0, 0, 0);
            while last < 590 {
                let n = server.read(&mut buffer).await.unwrap();
                framer.push(&buffer[..n]);
                while let Some(message) = framer.next_message() {
                    let message = message.unwrap();
                    if message[0] != 0x40 {
                        assert_eq!(message, request());
                        requests += 1;
                        continue;
                    }
                    let at = |i| u16::from_be_bytes([message[i], message[i + 1]]);
                    last = at(4);
                    let sent = Duration::from_millis(at(6).into());
                    let late = start.elapsed().saturating_sub(sent);
                    // What waited here is sent within the oldest age, and all after the stall soon.
                    if sent + OLDEST < stall {
                        old += 1;
                    } else {
                        assert!(
                            late < OLDEST + Duration::from_millis(150),
                            "{last}: {late:?}"
                        );
                        fresh += 1;
                    }
                }
            }
            (old, fresh, requests)
        };
        let ((), (old, fresh, requests)) = tokio::join!(send, hear);
        // Of about 250. The system still holds some, on loopback more than on a network: macOS has
        // 180 kB there, 116 of them on the server's side.
        assert!((1..=150).contains(&old), "{old} old ones came");
        assert!(fresh >= 150, "{fresh} fresh ones came");
        assert_eq!(requests, 1);
    }

    /// A picture of 60 kB, given at once, over a connection that takes 125 kB a second.
    #[tokio::test]
    async fn a_big_picture_goes_whole_over_a_slow_connection() {
        const PACKETS: usize = 60;
        for (patience, whole) in [(Patience::AUDIO, false), (Patience::VIDEO, true)] {
            let (ours, mut server) = tokio::io::duplex(4096);
            let (to, _come) = mpsc::channel(WAITING);
            let line = Line::new(Box::new(ours), (0, 1), to, patience);
            for n in 0..PACKETS {
                let mut message = vec![0x40, 0, 0x03, 0xe8, n as u8];
                message.resize(4 + 1000, 0);
                line.send(message);
            }
            let (mut framer, mut buffer) = (Framer::new(), vec![0; 1250]);
            let mut come = Vec::new();
            loop {
                sleep(Duration::from_millis(10)).await;
                let read = server.read(&mut buffer);
                let Ok(read) = tokio::time::timeout(Duration::from_millis(300), read).await else {
                    break;
                };
                framer.push(&buffer[..read.unwrap()]);
                while let Some(message) = framer.next_message() {
                    come.push(usize::from(message.unwrap()[4]));
                }
            }
            let all: Vec<_> = (0..PACKETS).collect();
            assert_eq!(come == all, whole, "{come:?} with {patience:?}");
        }
    }

    /// The end of a connection is said once, with the reason, after everything that came before it.
    #[tokio::test]
    async fn the_end_of_a_connection_is_told_after_what_came_before_it() {
        for (last, why) in [(&b""[..], "closed"), (b"HTTP", "not TURN")] {
            let (ours, mut theirs) = tokio::io::duplex(64);
            let (to, mut come) = mpsc::channel(WAITING);
            let _line = Line::new(Box::new(ours), (3, 2), to, Patience::AUDIO);
            theirs.write_all(b"\x40\x00\x00\x01a\0\0\0").await.unwrap();
            theirs.write_all(last).await.unwrap();
            drop(theirs);
            let first = come.recv().await.unwrap();
            assert_eq!((first.relay, first.component), (3, 2));
            assert_eq!(first.what.unwrap(), b"\x40\x00\x00\x01a");
            let end = come.recv().await.unwrap().what.unwrap_err();
            assert!(end.contains(why), "{end}");
            assert!(come.recv().await.is_none());
        }
    }
}
