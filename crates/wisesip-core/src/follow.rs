//! Following the device to another network: a phone that is told of one connects from there on a new
//! socket, and goes on. What it is connected with is swapped under the [`Driver`], so that all who
//! have a handle of that keep it.

use crate::client::{Account, Transport, resolve};
use crate::driver::Driver;
use crate::gather::TurnTls;
use crate::tls::TlsTransport;
use crate::transport::{Datagrams, TcpTransport, UdpTransport};
use std::{
    io,
    net::{IpAddr, SocketAddr},
    time::Duration,
};
use tokio::{sync::watch, time::Instant};

/// How long a phone without a connection waits for another network, and then tries to connect from it.
pub(crate) const LIMIT: Duration = Duration::from_secs(30);
/// How long one attempt to connect may take.
const ATTEMPT: Duration = Duration::from_secs(10);
/// How long after an attempt that failed the next one is made: a network that is there may still
/// have no way out.
pub(crate) const PAUSE: Duration = Duration::from_millis(500);

/// That a client follows the device, and how.
#[derive(Debug, Clone)]
pub(crate) struct Follow {
    /// Connects over TLS, as whoever made the first connection did.
    pub(crate) tls: Option<TurnTls>,
    pub(crate) limit: Duration,
    /// Our address on the way to a server; fails without a way there.
    pub(crate) towards: fn(SocketAddr) -> io::Result<IpAddr>,
}

/// What the driver sends and receives with.
#[derive(Debug)]
pub(crate) enum Wire {
    Udp(UdpTransport),
    Tcp(TcpTransport),
    Tls(TlsTransport),
    /// Fails to receive, and counts how often it was asked to.
    #[cfg(test)]
    Failing(std::sync::Arc<std::sync::atomic::AtomicUsize>),
    /// Nothing can be sent, and nothing comes.
    #[cfg(test)]
    NoRoute,
}

impl Wire {
    pub(crate) fn local_addr(&self) -> io::Result<SocketAddr> {
        match self {
            Wire::Udp(wire) => wire.local_addr(),
            Wire::Tcp(wire) => wire.local_addr(),
            Wire::Tls(wire) => wire.local_addr(),
            #[cfg(test)]
            Wire::Failing(_) | Wire::NoRoute => Ok(SocketAddr::from(([127, 0, 0, 1], 0))),
        }
    }
}

impl Datagrams for Wire {
    async fn send_to(&self, bytes: &[u8], to: SocketAddr) -> io::Result<usize> {
        match self {
            Wire::Udp(wire) => wire.send_to(bytes, to).await,
            Wire::Tcp(wire) => wire.send_to(bytes, to).await,
            Wire::Tls(wire) => wire.send_to(bytes, to).await,
            #[cfg(test)]
            Wire::Failing(_) => Ok(bytes.len()),
            #[cfg(test)]
            Wire::NoRoute => Err(io::Error::from(io::ErrorKind::NetworkUnreachable)),
        }
    }

    async fn recv_from(&self, buf: &mut [u8]) -> io::Result<(usize, SocketAddr)> {
        match self {
            Wire::Udp(wire) => wire.recv_from(buf).await,
            Wire::Tcp(wire) => wire.recv_from(buf).await,
            Wire::Tls(wire) => wire.recv_from(buf).await,
            #[cfg(test)]
            Wire::Failing(asked) => {
                asked.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                Err(io::Error::from(io::ErrorKind::ConnectionReset))
            }
            #[cfg(test)]
            Wire::NoRoute => std::future::pending().await,
        }
    }
}

/// How the driver's connection does.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Connection {
    /// It is gone, and there is no other yet.
    pub(crate) lost: bool,
    /// None will come: whoever listens has been told that it is gone.
    pub(crate) given_up: bool,
    /// How often another one took its place.
    pub(crate) moves: u64,
    /// Where the server is from the network of the last move.
    pub(crate) server: Option<SocketAddr>,
}

/// Connect to the server of `account` from the network there is now.
async fn connect(account: &Account, follow: &Follow) -> io::Result<(Wire, SocketAddr)> {
    let (host, port) = account.server();
    Ok(match (account.transport, &follow.tls) {
        (Transport::Udp, _) => {
            let wire = UdpTransport::bind_toward(&host, port).await?;
            let server = resolve(&host, port, wire.local_addr()?).await?;
            // A socket is there without a way out too, and what it said of our address would be wrong.
            (follow.towards)(server)?;
            (Wire::Udp(wire), server)
        }
        (Transport::Tcp, _) => {
            let wire = TcpTransport::connect_host(&host, port).await?;
            let server = wire.peer_addr();
            (Wire::Tcp(wire), server)
        }
        (Transport::Tls, Some(TurnTls(tls))) => {
            let wire = TlsTransport::connect_host(&host, port, tls.as_ref()).await?;
            let server = wire.peer_addr();
            (Wire::Tls(wire), server)
        }
        (Transport::Tls, None) => return Err(io::Error::other("no TLS provider")),
    })
}

/// Have `driver` go on from another network whenever `signals` tells of one. Without a connection it
/// waits for that as long as `follow` says, and then ends as one that does not wait.
pub(crate) async fn follow(
    driver: Driver,
    account: Account,
    follow: Follow,
    mut signals: watch::Receiver<u64>,
) {
    let mut connection = driver.connection();
    loop {
        let lost = async {
            let _ = connection.wait_for(|now| now.lost).await;
        };
        tokio::select! {
            told = signals.changed() => if told.is_err() { return },
            () = lost => {
                tracing::info!("no connection: waiting for another network");
                match tokio::time::timeout(follow.limit, signals.changed()).await {
                    Ok(Ok(())) => {}
                    Ok(Err(_)) => return,
                    Err(_) => return driver.give_up(),
                }
            }
        }
        let mut until = Instant::now() + follow.limit;
        loop {
            let attempt = tokio::time::timeout(ATTEMPT, connect(&account, &follow));
            let failed = tokio::select! {
                // Another network again: the last one counts.
                Ok(()) = signals.changed() => {
                    until = Instant::now() + follow.limit;
                    continue;
                }
                () = tokio::time::sleep_until(until) => break,
                connected = attempt => match connected {
                    Ok(Ok((wire, server))) => {
                        driver.replace(wire, server).await;
                        break;
                    }
                    Ok(Err(e)) => e.to_string(),
                    Err(_) => "it takes too long".to_string(),
                },
            };
            tracing::info!("cannot connect from the new network yet: {failed}");
            tokio::select! {
                Ok(()) = signals.changed() => until = Instant::now() + follow.limit,
                () = tokio::time::sleep(PAUSE) => {}
            }
        }
        // The old connection may still be there, and then it stays.
        if Instant::now() >= until && driver.connection().borrow().lost {
            return driver.give_up();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static ASKED: AtomicUsize = AtomicUsize::new(0);

    /// There is a way from the third time on.
    fn late(_: SocketAddr) -> io::Result<IpAddr> {
        match ASKED.fetch_add(1, Ordering::SeqCst) {
            0 | 1 => Err(io::Error::from(io::ErrorKind::NetworkUnreachable)),
            _ => Ok(IpAddr::from([127, 0, 0, 1])),
        }
    }

    #[tokio::test]
    async fn over_udp_a_phone_goes_on_when_there_is_a_way_to_the_server() {
        let wire = UdpTransport::bind("127.0.0.1:0".parse().unwrap()).await;
        let driver = Driver::start(wire.unwrap());
        driver.may_follow();
        let account = Account {
            outbound_proxy: None,
            user: "1001".into(),
            password: "pw".into(),
            domain: "127.0.0.1".into(),
            port: 9,
            transport: Transport::Udp,
        };
        let with = Follow {
            tls: None,
            limit: LIMIT,
            towards: late,
        };
        let (signal, signals) = watch::channel(0);
        let mut connection = driver.connection();
        let following = tokio::spawn(follow(driver.clone(), account, with, signals));
        signal.send(1).unwrap();
        let moved = connection.wait_for(|now| now.moves > 0);
        let moved = tokio::time::timeout(Duration::from_secs(10), moved).await;
        assert_eq!(moved.expect("a move").unwrap().moves, 1);
        assert_eq!(ASKED.load(Ordering::SeqCst), 3);
        following.abort();
    }
}
