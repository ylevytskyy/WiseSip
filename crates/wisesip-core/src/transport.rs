//! Transports: a bound UDP socket, or a byte stream (TCP) cut into messages. Timers live above.

use std::{
    io,
    net::{Ipv4Addr, Ipv6Addr, SocketAddr},
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadHalf, WriteHalf},
    net::{TcpStream, UdpSocket},
    sync::{Mutex, watch},
};
use wisesip_sip::framing::StreamFramer;

/// The largest body accepted on a stream, in bytes.
const MAX_BODY: usize = 1024 * 1024;
/// The largest message a transport hands to the driver: 64 KB of headers and a body.
pub(crate) const MAX_MESSAGE: usize = 64 * 1024 + MAX_BODY;
/// A far end that takes longer than this to accept one message has stopped reading.
const WRITE_TIMEOUT: Duration = Duration::from_secs(5);
/// How long a UDP socket waits for the server's name before it is bound for IPv4: long enough for the
/// system's resolver to ask twice, and less than the 10 s that a phone gives its connection.
const BIND_LOOKUP: Duration = Duration::from_secs(8);

/// A bound UDP socket. UDP is unreliable, so transactions run with retransmission timers.
#[derive(Debug)]
pub struct UdpTransport {
    socket: UdpSocket,
}

impl UdpTransport {
    pub async fn bind(addr: SocketAddr) -> io::Result<Self> {
        Ok(UdpTransport {
            socket: UdpSocket::bind(addr).await?,
        })
    }

    /// Bind a free port for the server at `host`: on IPv6 only when we have no way to an address of
    /// IPv4. A name that is not found, or not in [`BIND_LOOKUP`], is left to whoever sends there.
    pub async fn bind_toward(host: &str, port: u16) -> io::Result<Self> {
        Self::bind_within(host, port, BIND_LOOKUP).await
    }

    async fn bind_within(host: &str, port: u16, lookup: Duration) -> io::Result<Self> {
        let found = tokio::time::timeout(lookup, crate::lookup::lookup(host, port)).await;
        let found = found.ok().and_then(Result::ok).unwrap_or_default();
        // To connect a UDP socket sends nothing, and fails without a way.
        let leads_to = |any: SocketAddr, server: SocketAddr| {
            any.is_ipv4() == server.is_ipv4()
                && std::net::UdpSocket::bind(any).is_ok_and(|socket| socket.connect(server).is_ok())
        };
        let ipv4 = SocketAddr::from((Ipv4Addr::UNSPECIFIED, 0));
        let ipv6 = SocketAddr::from((Ipv6Addr::UNSPECIFIED, 0));
        let mut each = [ipv4, ipv6].into_iter();
        let found = each.find(|any| found.iter().any(|server| leads_to(*any, *server)));
        Self::bind(found.unwrap_or(ipv4)).await
    }

    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.socket.local_addr()
    }
}

/// What the driver needs from a socket; tests substitute a failing one.
pub(crate) trait Datagrams: Send + Sync + 'static {
    fn send_to(
        &self,
        bytes: &[u8],
        to: SocketAddr,
    ) -> impl Future<Output = io::Result<usize>> + Send;
    fn recv_from(
        &self,
        buf: &mut [u8],
    ) -> impl Future<Output = io::Result<(usize, SocketAddr)>> + Send;
}

impl Datagrams for UdpTransport {
    async fn send_to(&self, bytes: &[u8], to: SocketAddr) -> io::Result<usize> {
        self.socket.send_to(bytes, to).await
    }

    async fn recv_from(&self, buf: &mut [u8]) -> io::Result<(usize, SocketAddr)> {
        self.socket.recv_from(buf).await
    }
}

/// A byte stream cut into SIP messages: TCP, or TLS over it. The stream is opened by us and
/// kept for the life of the driver; requests from the far end arrive on it too (RFC 5626's
/// connection reuse, without the rest). It is reliable, so transactions run without
/// retransmission timers.
#[derive(Debug)]
pub struct StreamTransport<S> {
    /// Both halves are dropped, which closes the connection, once it is finished.
    reader: Mutex<Option<Reader<S>>>,
    writer: Mutex<Option<WriteHalf<S>>>,
    write_timeout: Duration,
    /// Set when a write failed or took too long. Part of a message may be on the wire, so
    /// the stream is out of step for good, and receiving ends as well.
    broken: watch::Sender<bool>,
    local: SocketAddr,
    peer: SocketAddr,
}

#[derive(Debug)]
struct Reader<S> {
    half: ReadHalf<S>,
    framer: StreamFramer,
}

impl<S: AsyncRead + AsyncWrite + Send + Unpin + 'static> StreamTransport<S> {
    pub fn new(stream: S, local: SocketAddr, peer: SocketAddr) -> Self {
        let (half, writer) = tokio::io::split(stream);
        StreamTransport {
            reader: Mutex::new(Some(Reader {
                half,
                framer: StreamFramer::new(MAX_BODY),
            })),
            writer: Mutex::new(Some(writer)),
            write_timeout: WRITE_TIMEOUT,
            broken: watch::Sender::new(false),
            local,
            peer,
        }
    }

    /// How long one message may take to write before the connection counts as finished.
    pub fn with_write_timeout(mut self, write_timeout: Duration) -> Self {
        self.write_timeout = write_timeout;
        self
    }

    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        Ok(self.local)
    }

    pub fn peer_addr(&self) -> SocketAddr {
        self.peer
    }
}

impl<S: AsyncRead + AsyncWrite + Send + Unpin + 'static> Datagrams for StreamTransport<S> {
    /// Everything goes to the connected peer, whatever `to` says. The write is bounded: a far
    /// end that does not read must not hold up whoever sends (the driver sends from the one
    /// task that also runs its timers).
    async fn send_to(&self, bytes: &[u8], _to: SocketAddr) -> io::Result<usize> {
        let mut writer = self.writer.lock().await;
        let Some(half) = writer.as_mut() else {
            return Err(finished());
        };
        // Flushed inside the same bound: a TLS stream keeps encrypted bytes until then.
        let write = async {
            half.write_all(bytes).await?;
            half.flush().await
        };
        let written = match tokio::time::timeout(self.write_timeout, write).await {
            Ok(written) => written,
            Err(_) => Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "the far end does not read",
            )),
        };
        if let Err(e) = written {
            *writer = None;
            self.broken.send_replace(true);
            return Err(e);
        }
        Ok(bytes.len())
    }

    /// The next whole message. Any error means the connection is finished: it was closed, the
    /// stream can no longer be cut into messages, or sending on it failed. It is then closed
    /// on our side too.
    async fn recv_from(&self, buf: &mut [u8]) -> io::Result<(usize, SocketAddr)> {
        // The framer keeps partial input, so dropping this future half-way loses nothing.
        let mut reader = self.reader.lock().await;
        let mut broken = self.broken.subscribe();
        let received = match reader.as_mut() {
            None => Err(finished()),
            Some(reader) => tokio::select! {
                received = reader.next_message(buf) => received.map(|n| (n, self.peer)),
                () = async { let _ = broken.wait_for(|broken| *broken).await; } => {
                    Err(io::Error::new(
                        io::ErrorKind::ConnectionAborted,
                        "sending on the connection failed",
                    ))
                }
            },
        };
        if received.is_err() {
            *reader = None;
            *self.writer.lock().await = None;
        }
        received
    }
}

/// A TCP connection to the registrar.
#[derive(Debug)]
pub struct TcpTransport {
    inner: StreamTransport<TcpStream>,
}

impl TcpTransport {
    pub async fn connect(addr: SocketAddr) -> io::Result<Self> {
        Self::from_stream(TcpStream::connect(addr).await?)
    }

    /// Connect to `host`, trying each address it resolves to.
    pub async fn connect_host(host: &str, port: u16) -> io::Result<Self> {
        Self::from_stream(TcpStream::connect((host, port)).await?)
    }

    fn from_stream(stream: TcpStream) -> io::Result<Self> {
        // Signalling messages are small and each one matters now.
        stream.set_nodelay(true)?;
        let (local, peer) = (stream.local_addr()?, stream.peer_addr()?);
        Ok(TcpTransport {
            inner: StreamTransport::new(stream, local, peer),
        })
    }

    /// How long one message may take to write before the connection counts as finished.
    pub fn with_write_timeout(mut self, write_timeout: Duration) -> Self {
        self.inner = self.inner.with_write_timeout(write_timeout);
        self
    }

    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.inner.local_addr()
    }

    pub fn peer_addr(&self) -> SocketAddr {
        self.inner.peer_addr()
    }
}

impl Datagrams for TcpTransport {
    async fn send_to(&self, bytes: &[u8], to: SocketAddr) -> io::Result<usize> {
        self.inner.send_to(bytes, to).await
    }

    async fn recv_from(&self, buf: &mut [u8]) -> io::Result<(usize, SocketAddr)> {
        self.inner.recv_from(buf).await
    }
}

fn finished() -> io::Error {
    io::Error::new(io::ErrorKind::NotConnected, "the connection is finished")
}

impl<S: AsyncRead + Unpin> Reader<S> {
    async fn next_message(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let mut chunk = [0u8; 8192];
        loop {
            match self.framer.next_message() {
                Some(Ok(message)) if message.len() <= buf.len() => {
                    buf[..message.len()].copy_from_slice(&message);
                    return Ok(message.len());
                }
                Some(Ok(_)) => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "message too large",
                    ));
                }
                Some(Err(e)) => return Err(io::Error::new(io::ErrorKind::InvalidData, e)),
                None => {}
            }
            let n = self.half.read(&mut chunk).await?;
            if n == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "the connection was closed",
                ));
            }
            self.framer.push(&chunk[..n]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::duplex;

    const OPTIONS: &[u8] = b"OPTIONS sip:a@example.com SIP/2.0\r\nContent-Length: 0\r\n\r\n";

    fn addrs() -> (SocketAddr, SocketAddr) {
        (
            "127.0.0.1:5060".parse().unwrap(),
            "127.0.0.1:5061".parse().unwrap(),
        )
    }

    #[tokio::test]
    async fn a_udp_socket_is_of_ipv6_only_for_a_server_without_ipv4() {
        let _serial = crate::lookup::hooks::SERIAL.lock().await;
        // `localhost` has both families, or IPv4 only; the last name has no address.
        for (host, ipv6) in [
            ("127.0.0.1", false),
            ("::1", true),
            ("localhost", false),
            ("no-such-host.invalid", false),
        ] {
            if ipv6 && std::net::UdpSocket::bind("[::1]:0").is_err() {
                eprintln!("no IPv6 on this machine");
                continue;
            }
            let bound = UdpTransport::bind_toward(host, 5060).await.unwrap();
            assert_eq!(bound.local_addr().unwrap().is_ipv6(), ipv6, "{host}");
        }
    }

    #[tokio::test]
    async fn a_name_that_is_never_found_does_not_keep_a_udp_socket_waiting() {
        let _serial = crate::lookup::hooks::SERIAL.lock().await;
        let lookup = crate::lookup::hooks::hung("hangs.bind.test");
        let bound = UdpTransport::bind_within("hangs.bind.test", 5060, Duration::from_millis(100));
        let bound = tokio::time::timeout(Duration::from_secs(5), bound).await;
        let bound = bound.expect("it waits for the lookup").unwrap();
        assert!(bound.local_addr().unwrap().is_ipv4());
        assert_eq!(lookup.0[0].asked(), 1, "not the Core's own lookup");
    }

    async fn next(t: &impl Datagrams) -> io::Result<Vec<u8>> {
        let mut buf = vec![0u8; 4096];
        let (n, _) = t.recv_from(&mut buf).await?;
        buf.truncate(n);
        Ok(buf)
    }

    #[tokio::test]
    async fn two_messages_in_one_chunk_and_one_in_three_chunks_yield_three_messages() {
        let (near, mut far) = duplex(4096);
        let (local, peer) = addrs();
        let transport = StreamTransport::new(near, local, peer);

        let mut two = OPTIONS.to_vec();
        two.extend_from_slice(OPTIONS);
        far.write_all(&two).await.unwrap();
        let (a, b) = OPTIONS.split_at(10);
        let (b, c) = b.split_at(20);
        for part in [a, b, c] {
            far.write_all(part).await.unwrap();
            far.flush().await.unwrap();
            tokio::task::yield_now().await;
        }

        for _ in 0..3 {
            assert_eq!(next(&transport).await.unwrap(), OPTIONS);
        }
    }

    #[tokio::test]
    async fn a_write_to_a_far_end_that_never_reads_times_out_and_ends_receiving() {
        let (near, _far) = duplex(64);
        let (local, peer) = addrs();
        let transport =
            StreamTransport::new(near, local, peer).with_write_timeout(Duration::from_millis(50));

        let err = transport.send_to(&[b'x'; 1024], peer).await.unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::TimedOut);

        let received = tokio::time::timeout(Duration::from_secs(1), next(&transport))
            .await
            .expect("recv_from must fail at once, not wait");
        assert!(received.is_err());
    }

    /// A stream that keeps what is written until it is flushed, as a TLS stream keeps encrypted bytes.
    struct HoldsUntilFlush<S> {
        inner: S,
        held: Vec<u8>,
    }

    impl<S: AsyncRead + Unpin> AsyncRead for HoldsUntilFlush<S> {
        fn poll_read(
            mut self: std::pin::Pin<&mut Self>,
            cx: &mut std::task::Context<'_>,
            buf: &mut tokio::io::ReadBuf<'_>,
        ) -> std::task::Poll<io::Result<()>> {
            std::pin::Pin::new(&mut self.inner).poll_read(cx, buf)
        }
    }

    impl<S: AsyncWrite + Unpin> AsyncWrite for HoldsUntilFlush<S> {
        fn poll_write(
            mut self: std::pin::Pin<&mut Self>,
            _cx: &mut std::task::Context<'_>,
            buf: &[u8],
        ) -> std::task::Poll<io::Result<usize>> {
            self.held.extend_from_slice(buf);
            std::task::Poll::Ready(Ok(buf.len()))
        }

        fn poll_flush(
            mut self: std::pin::Pin<&mut Self>,
            cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<io::Result<()>> {
            let this = &mut *self;
            while !this.held.is_empty() {
                let n = match std::pin::Pin::new(&mut this.inner).poll_write(cx, &this.held) {
                    std::task::Poll::Ready(Ok(n)) => n,
                    other => return other.map(|r| r.map(|_| ())),
                };
                this.held.drain(..n);
            }
            std::pin::Pin::new(&mut this.inner).poll_flush(cx)
        }

        fn poll_shutdown(
            mut self: std::pin::Pin<&mut Self>,
            cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<io::Result<()>> {
            std::pin::Pin::new(&mut self.inner).poll_shutdown(cx)
        }
    }

    #[tokio::test]
    async fn a_message_sent_reaches_the_far_end_though_the_stream_holds_writes_until_flushed() {
        let (near, mut far) = duplex(4096);
        let (local, peer) = addrs();
        let held = HoldsUntilFlush {
            inner: near,
            held: Vec::new(),
        };
        let transport = StreamTransport::new(held, local, peer);

        assert_eq!(
            transport.send_to(OPTIONS, peer).await.unwrap(),
            OPTIONS.len()
        );

        let mut got = vec![0u8; OPTIONS.len()];
        tokio::time::timeout(Duration::from_secs(1), far.read_exact(&mut got))
            .await
            .expect("the message must be flushed, not left in the stream's buffer")
            .unwrap();
        assert_eq!(got, OPTIONS);
    }

    #[tokio::test]
    async fn a_far_end_that_closes_ends_receiving_with_eof_and_sending_with_not_connected() {
        let (near, far) = duplex(4096);
        let (local, peer) = addrs();
        let transport = StreamTransport::new(near, local, peer);
        drop(far);

        let err = next(&transport).await.unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::UnexpectedEof);
        let err = transport.send_to(OPTIONS, peer).await.unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::NotConnected);
    }
}
