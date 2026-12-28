//! A UDP port of a stream, in each family that the phone has. Whoever uses it sees plain addresses:
//! which socket a datagram takes, and how a NAT64 wants its address written, is settled here.

use crate::network::{Family, Nat64};
use std::{
    io,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    sync::{Arc, OnceLock},
};
use tokio::net::UdpSocket;

/// How many times to try for a free pair of ports.
const BIND_ATTEMPTS: usize = 32;

/// Copies of it are the same port.
#[derive(Debug, Clone)]
pub(crate) struct MediaSocket {
    /// Of SIP's family, which is `family`.
    first: Arc<UdpSocket>,
    family: Family,
    /// Of the other one. Only ICE can say that we have it.
    second: Option<Arc<UdpSocket>>,
    /// Leads from IPv6 to IPv4 on a phone that has none. One for all ports of a stream.
    nat64: Arc<OnceLock<Nat64>>,
}

/// The sockets of a [`MediaSocket`] once more, to read what is there now. The runtime only knows what
/// was there when it looked last, and that is long ago when this process stood still since.
#[derive(Debug)]
pub(crate) struct Waiting {
    sockets: Vec<std::net::UdpSocket>,
    nat64: Arc<OnceLock<Nat64>>,
}

/// Two ports in a row on `local`, the even one first (RFC 3550 section 11), and that one once more.
fn bind_pair(local: IpAddr) -> io::Result<([UdpSocket; 2], std::net::UdpSocket)> {
    let mut last = io::Error::other("no free RTP port pair");
    let bind = |port| std::net::UdpSocket::bind(SocketAddr::new(local, port));
    for _ in 0..BIND_ATTEMPTS {
        let port = bind(0)?.local_addr()?.port();
        if port % 2 != 0 || local == Ipv6Addr::UNSPECIFIED && are_taken_over_ipv4([port, port + 1])
        {
            continue;
        }
        match bind(port).and_then(|rtp| Ok((rtp, bind(port + 1)?))) {
            Ok((rtp, rtcp)) => {
                let waiting = rtp.try_clone()?;
                for socket in [&rtp, &waiting, &rtcp] {
                    socket.set_nonblocking(true)?;
                }
                let both = [UdpSocket::from_std(rtp)?, UdpSocket::from_std(rtcp)?];
                return Ok((both, waiting));
            }
            Err(e) => last = e,
        }
    }
    Err(last)
}

/// Whether somebody has one of these ports over IPv4, which a socket of `::` takes too. macOS gives it
/// the port all the same, and what comes over IPv4 goes to the other one then.
fn are_taken_over_ipv4(ports: [u16; 2]) -> bool {
    ports.into_iter().any(|port| {
        let trial = std::net::UdpSocket::bind((Ipv4Addr::UNSPECIFIED, port));
        trial.is_err_and(|e| e.kind() == io::ErrorKind::AddrInUse)
    })
}

impl MediaSocket {
    /// The ports of RTP and RTCP on `local`.
    pub(crate) fn bind(local: IpAddr) -> io::Result<([MediaSocket; 2], Waiting)> {
        let (both, waiting) = bind_pair(local)?;
        let nat64 = Arc::new(OnceLock::new());
        let sockets = both.map(|socket| MediaSocket {
            first: Arc::new(socket),
            family: Family::of(local),
            second: None,
            nat64: nat64.clone(),
        });
        let waiting = Waiting {
            sockets: vec![waiting],
            nat64,
        };
        Ok((sockets, waiting))
    }

    /// Have ports on `address` too, which is of the other family.
    pub(crate) fn join(
        ports: &mut [MediaSocket; 2],
        waiting: &mut Waiting,
        address: IpAddr,
    ) -> io::Result<()> {
        let (both, more) = bind_pair(address)?;
        for (port, socket) in ports.iter_mut().zip(both) {
            port.second = Some(Arc::new(socket));
        }
        waiting.sockets.push(more);
        Ok(())
    }

    /// The port in SIP's family.
    pub(crate) fn port(&self) -> u16 {
        self.first.local_addr().map_or(0, |a| a.port())
    }

    /// Where it is in the other family.
    pub(crate) fn beside(&self) -> Option<SocketAddr> {
        self.second.as_ref()?.local_addr().ok()
    }

    /// Whether the phone has an address of this `family` of its own here.
    pub(crate) fn has(&self, family: Family) -> bool {
        self.family == family || self.second.is_some()
    }

    /// Whether the phone can only get to IPv4 through a NAT64, known already or not.
    pub(crate) fn lacks_ipv4(&self) -> bool {
        !self.has(Family::V4)
    }

    /// Whether SIP goes over IPv6 on a phone that has IPv4 too.
    pub(crate) fn has_ipv4_beside(&self) -> bool {
        self.family == Family::V6 && self.second.is_some()
    }

    /// Whether a datagram gets to addresses of this `family` at all.
    pub(crate) fn reaches(&self, family: Family) -> bool {
        self.has(family) || (family == Family::V4 && self.nat64().is_some())
    }

    /// Go to IPv4 by this from now on, on all ports of the stream.
    pub(crate) fn translate(&self, nat64: Nat64) {
        let _ = self.nat64.set(nat64);
    }

    pub(crate) fn nat64(&self) -> Option<Nat64> {
        self.nat64.get().copied()
    }

    /// An address that the NAT64 made, as everybody else calls it.
    pub(crate) fn plain(&self, address: SocketAddr) -> SocketAddr {
        plain(address, &self.nat64)
    }

    /// Which socket gets to `to`, and what it calls it.
    fn towards(&self, to: SocketAddr) -> (&UdpSocket, SocketAddr) {
        match &self.second {
            Some(second) if Family::of(to.ip()) != self.family => (second, to),
            _ => (&self.first, self.written(to)),
        }
    }

    /// `to` as the phone's own family has it, for a connection too.
    pub(crate) fn written(&self, to: SocketAddr) -> SocketAddr {
        match (to.ip(), self.nat64()) {
            (IpAddr::V4(ip), Some(nat64)) if self.lacks_ipv4() => {
                SocketAddr::new(nat64.write(ip).into(), to.port())
            }
            _ => to,
        }
    }

    pub(crate) async fn recv_from(&self, buf: &mut [u8]) -> io::Result<(usize, SocketAddr)> {
        let Some(second) = &self.second else {
            let (n, from) = self.first.recv_from(buf).await?;
            return Ok((n, self.plain(from)));
        };
        loop {
            let socket = tokio::select! {
                ready = self.first.readable() => ready.map(|()| &self.first)?,
                ready = second.readable() => ready.map(|()| second)?,
            };
            match socket.try_recv_from(buf) {
                Ok((n, from)) => return Ok((n, self.plain(from))),
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                Err(e) => return Err(e),
            }
        }
    }

    pub(crate) async fn send_to(&self, datagram: &[u8], to: SocketAddr) -> io::Result<usize> {
        let (socket, to) = self.towards(to);
        socket.send_to(datagram, to).await
    }

    /// Wait until there is room for a datagram to `to`, or to SIP's family.
    pub(crate) async fn writable(&self, to: Option<SocketAddr>) -> io::Result<()> {
        let socket = to.map_or(&*self.first, |to| self.towards(to).0);
        socket.writable().await
    }

    pub(crate) fn try_send_to(&self, datagram: &[u8], to: SocketAddr) -> io::Result<usize> {
        let (socket, to) = self.towards(to);
        socket.try_send_to(datagram, to)
    }

    /// The socket of SIP's family as one of the system's, for a thread of its own.
    pub(crate) fn into_std(self) -> io::Result<std::net::UdpSocket> {
        let socket = Arc::into_inner(self.first);
        let socket = socket.ok_or_else(|| io::Error::other("the socket is still in use"))?;
        let socket = socket.into_std()?;
        socket.set_nonblocking(true)?;
        Ok(socket)
    }
}

impl Waiting {
    /// The next datagram that is there.
    pub(crate) fn read(&self, buf: &mut [u8]) -> Option<(usize, SocketAddr)> {
        let mut sockets = self.sockets.iter();
        let (n, from) = sockets.find_map(|socket| socket.recv_from(buf).ok())?;
        Some((n, plain(from, &self.nat64)))
    }
}

fn plain(address: SocketAddr, nat64: &OnceLock<Nat64>) -> SocketAddr {
    let ipv4 = match (address.ip(), nat64.get()) {
        (IpAddr::V6(ip), Some(nat64)) => nat64.read(ip),
        _ => None,
    };
    ipv4.map_or(address, |ip| SocketAddr::new(ip.into(), address.port()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// macOS gives a socket of `::` a port that one of IPv4 has already. What comes to the port over
    /// IPv4 goes to that one then.
    #[tokio::test]
    async fn the_ports_of_ipv6_are_nobodys_over_ipv4() {
        let port = |socket: &std::net::UdpSocket| socket.local_addr().unwrap().port();
        for (at, half) in [("127.0.0.1:0", 0), ("0.0.0.0:0", 0), ("0.0.0.0:0", 1)] {
            // Only RTP's ports, or only those of RTCP: the other one of a pair is free.
            let sockets = (0..60).map(|_| std::net::UdpSocket::bind(at).unwrap());
            let taken: Vec<_> = sockets.filter(|s| port(s) % 2 == half).collect();
            for _ in 0..3000 {
                let ports = MediaSocket::bind(Ipv6Addr::UNSPECIFIED.into()).unwrap();
                let is_ours = |other| ports.0.iter().any(|ours| ours.port() == port(other));
                assert!(!taken.iter().any(is_ours), "{at}, {half}");
            }
        }
    }
}
