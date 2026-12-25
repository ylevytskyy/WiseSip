//! Asks a STUN server for the public address of a socket (RFC 8489).

use crate::lookup::lookup;
use std::{
    collections::hash_map::RandomState,
    fmt,
    hash::BuildHasher,
    io,
    net::{Ipv4Addr, Ipv6Addr, SocketAddr},
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{
    net::UdpSocket,
    task::JoinHandle,
    time::{timeout, timeout_at},
};
use wisesip_ice::{Binding, BindingError, Builder, Class, Step, TransactionId, stun::BINDING};

pub use wisesip_ice::Timing;

/// Where a STUN server listens unless it says otherwise.
pub const DEFAULT_STUN_PORT: u16 = 3478;

/// Why there is no public address.
#[derive(Debug)]
pub enum StunQueryError {
    /// The server's name was not found, or the socket failed.
    Io(io::Error),
    /// The server never answered.
    NoAnswer,
    /// It answered without giving the address.
    Answer(BindingError),
}

impl fmt::Display for StunQueryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StunQueryError::Io(e) => e.fmt(f),
            StunQueryError::NoAnswer => f.write_str("the STUN server did not answer"),
            StunQueryError::Answer(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for StunQueryError {}

impl From<io::Error> for StunQueryError {
    fn from(e: io::Error) -> Self {
        StunQueryError::Io(e)
    }
}

/// The address that `server` sees this socket's datagrams come from: behind a NAT, the public
/// one. Nothing else may read from the socket meanwhile; other datagrams that arrive are lost.
pub async fn public_address(
    socket: &UdpSocket,
    server: SocketAddr,
    timing: Timing,
) -> Result<SocketAddr, StunQueryError> {
    let mut binding = Binding::new(server, random_transaction(), timing, Instant::now());
    // Any datagram fits: on Windows, one that does not is an error, and anyone can send it.
    let mut buf = vec![0; 65_535];
    loop {
        let until = match binding.poll(Instant::now()) {
            Step::Send(request) => {
                socket.send_to(request, server).await?;
                continue;
            }
            Step::Wait(until) => until,
            Step::TimedOut => return Err(StunQueryError::NoAnswer),
        };
        let Ok(received) = timeout_at(until.into(), socket.recv_from(&mut buf)).await else {
            continue;
        };
        let (len, from) = received?;
        if let Some(answer) = binding.receive(from, &buf[..len]) {
            return answer.map_err(StunQueryError::Answer);
        }
    }
}

/// The same for a new socket and a server given by name or address.
pub async fn public_address_from(
    host: &str,
    port: u16,
    timing: Timing,
) -> Result<SocketAddr, StunQueryError> {
    let server = *lookup(host, port)
        .await?
        .first()
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("{host} has no address")))?;
    let any: SocketAddr = match server {
        SocketAddr::V4(_) => (Ipv4Addr::UNSPECIFIED, 0).into(),
        SocketAddr::V6(_) => (Ipv6Addr::UNSPECIFIED, 0).into(),
    };
    public_address(&UdpSocket::bind(any).await?, server, timing).await
}

/// How long the public address may hold up an offer or an answer, the server's name included.
const GATHERING: Duration = Duration::from_secs(1);

/// A router forgets a flow that nothing goes through; no usual one does so sooner than 30 s.
const KEPT_ALIVE_EVERY: Duration = Duration::from_secs(15);

/// The public addresses of the sockets for RTP and for RTCP. While it lives, the router keeps them.
#[derive(Debug)]
pub(crate) struct Public {
    pub(crate) addresses: [SocketAddr; 2],
    keeping: JoinHandle<()>,
}

impl Drop for Public {
    fn drop(&mut self) {
        self.keeping.abort();
    }
}

/// Ask the STUN server at `host` for the public addresses of `sockets`. `None` when one of them
/// does not come in time: a far end could not be told of only one.
pub(crate) async fn find_public(
    sockets: [Arc<UdpSocket>; 2],
    host: String,
    port: u16,
) -> Option<Public> {
    let ask = async {
        let ipv4 = sockets[0].local_addr()?.is_ipv4();
        let servers = lookup(&host, port).await?;
        let server = servers.into_iter().find(|a| a.is_ipv4() == ipv4);
        let server = server.ok_or_else(|| {
            io::Error::new(io::ErrorKind::NotFound, "no address of the socket's family")
        })?;
        let timing = Timing::default();
        let (rtp, rtcp) = tokio::try_join!(
            public_address(&sockets[0], server, timing),
            public_address(&sockets[1], server, timing),
        )?;
        Ok::<_, StunQueryError>((server, [rtp, rtcp]))
    };
    let (server, addresses) = match timeout(GATHERING, ask).await {
        Ok(Ok(found)) => found,
        Ok(Err(e)) => {
            tracing::warn!("no public address for this call: {e}");
            return None;
        }
        Err(_) => {
            tracing::warn!("no public address for this call: the STUN server took too long");
            return None;
        }
    };
    // In a description these would mean a call on hold or a stream that is refused.
    let usable =
        |a: &SocketAddr| !a.ip().is_unspecified() && !a.ip().is_multicast() && a.port() != 0;
    if !addresses.iter().all(usable) {
        tracing::warn!("no public address for this call: the STUN server gave {addresses:?}");
        return None;
    }
    let keeping = tokio::spawn(async move {
        loop {
            tokio::time::sleep(KEPT_ALIVE_EVERY).await;
            for socket in &sockets {
                let indication = Builder::new(Class::Indication, BINDING, random_transaction());
                if let Ok(indication) = indication.finish(None, true) {
                    let _ = socket.send_to(&indication, server).await;
                }
            }
        }
    });
    Some(Public { addresses, keeping })
}

/// 96 bits that nobody outside can guess, without a crypto crate. std takes the 128-bit key of a
/// `RandomState` from the operating system's random numbers, once per thread, and counts it up for
/// each new one; its hash (SipHash) is made not to reveal the key or what it gives for another.
pub(crate) fn random_transaction() -> TransactionId {
    let state = RandomState::new();
    let mut id = [0; 12];
    id[..8].copy_from_slice(&state.hash_one(0u8).to_be_bytes());
    id[8..].copy_from_slice(&state.hash_one(1u8).to_be_bytes()[..4]);
    TransactionId(id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use wisesip_ice::{Message, stun::attr};

    const QUICK: Timing = Timing {
        first_wait: Duration::from_millis(100),
        requests: 3,
        last_wait: 2,
    };

    async fn bound() -> (UdpSocket, SocketAddr) {
        let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let address = socket.local_addr().unwrap();
        (socket, address)
    }

    /// The next request that reaches the server, and who sent it.
    async fn request(server: &UdpSocket) -> (TransactionId, SocketAddr) {
        let mut buf = [0; 1500];
        let (len, from) = tokio::time::timeout(Duration::from_secs(10), server.recv_from(&mut buf))
            .await
            .expect("a request")
            .unwrap();
        let message = Message::parse(&buf[..len]).unwrap();
        assert_eq!((message.class(), message.method()), (Class::Request, 1));
        (message.transaction(), from)
    }

    fn success(id: TransactionId, address: SocketAddr) -> Vec<u8> {
        Builder::new(Class::Success, 1, id)
            .xor_address(attr::XOR_MAPPED_ADDRESS, address)
            .finish(None, true)
            .unwrap()
    }

    #[tokio::test]
    async fn stun_sends_again_when_the_first_request_is_lost() {
        let ((client, address), (server, at)) = (bound().await, bound().await);
        let serve = async {
            let (first, _) = request(&server).await;
            let (second, from) = request(&server).await;
            assert_eq!(first, second, "the same question");
            assert_eq!(from, address);
            server.send_to(&success(second, from), from).await.unwrap();
        };
        let (answer, ()) = tokio::join!(public_address(&client, at, QUICK), serve);
        assert_eq!(answer.unwrap(), address);
    }

    #[tokio::test]
    async fn stun_ignores_a_stranger_a_wrong_transaction_and_what_is_not_stun() {
        let ((client, address), (server, at)) = (bound().await, bound().await);
        let (stranger, _) = bound().await;
        let forged: SocketAddr = "192.0.2.66:666".parse().unwrap();
        let serve = async {
            let (id, from) = request(&server).await;
            stranger.send_to(&success(id, forged), from).await.unwrap();
            let other = success(TransactionId([0; 12]), forged);
            server.send_to(&other, from).await.unwrap();
            server.send_to(b"", from).await.unwrap();
            server.send_to(&[0x80; 172], from).await.unwrap();
            server.send_to(&success(id, from), from).await.unwrap();
        };
        let (answer, ()) = tokio::join!(public_address(&client, at, QUICK), serve);
        assert_eq!(answer.unwrap(), address);
    }

    #[tokio::test]
    async fn stun_reports_the_servers_refusal() {
        let ((client, _), (server, at)) = (bound().await, bound().await);
        let serve = async {
            let (id, from) = request(&server).await;
            let refusal = Builder::new(Class::Error, 1, id)
                .attribute(attr::ERROR_CODE, b"\0\0\x04\x01Un\x1b[31mauthorized")
                .finish(None, true)
                .unwrap();
            server.send_to(&refusal, from).await.unwrap();
        };
        let (answer, ()) = tokio::join!(public_address(&client, at, QUICK), serve);
        assert_eq!(
            answer.unwrap_err().to_string(),
            r#"the STUN server refused with 401 "Un\u{1b}[31mauthorized""#
        );
    }

    /// Three requests, 100 and 200 ms apart, and 200 ms after the last.
    #[tokio::test]
    async fn stun_gives_up_on_a_silent_server() {
        let ((client, _), (server, at)) = (bound().await, bound().await);
        let start = Instant::now();
        let answer =
            tokio::time::timeout(Duration::from_secs(10), public_address(&client, at, QUICK))
                .await
                .expect("it gives up by itself");
        assert!(
            matches!(answer, Err(StunQueryError::NoAnswer)),
            "{answer:?}"
        );
        assert!(
            start.elapsed() >= Duration::from_millis(500),
            "{:?}",
            start.elapsed()
        );
        let mut buf = [0; 1500];
        let mut requests = 0;
        while server.try_recv_from(&mut buf).is_ok() {
            requests += 1;
        }
        assert_eq!(requests, 3);
    }

    #[tokio::test]
    async fn stun_takes_the_server_by_name_and_by_ipv6_address() {
        for host in ["127.0.0.1", "::1"] {
            let server = UdpSocket::bind((host, 0)).await.unwrap();
            let port = server.local_addr().unwrap().port();
            let serve = async {
                let (id, from) = request(&server).await;
                server.send_to(&success(id, from), from).await.unwrap();
                from
            };
            let (answer, from) = tokio::join!(public_address_from(host, port, QUICK), serve);
            assert_eq!(answer.unwrap(), from);
        }
    }

    /// Longer than an Ethernet frame: the address comes after 1600 bytes of another attribute.
    #[tokio::test]
    async fn stun_reads_an_answer_of_more_than_1500_bytes() {
        let ((client, address), (server, at)) = (bound().await, bound().await);
        let serve = async {
            let (id, from) = request(&server).await;
            let answer = Builder::new(Class::Success, 1, id)
                .attribute(attr::SOFTWARE, &[b'x'; 1600])
                .xor_address(attr::XOR_MAPPED_ADDRESS, from)
                .finish(None, true)
                .unwrap();
            server.send_to(&answer, from).await.unwrap();
        };
        let (answer, ()) = tokio::join!(public_address(&client, at, QUICK), serve);
        assert_eq!(answer.unwrap(), address);
    }

    #[test]
    fn stun_transactions_do_not_repeat() {
        let ids: HashSet<_> = (0..10_000).map(|_| random_transaction()).collect();
        assert_eq!(ids.len(), 10_000);
    }
}
