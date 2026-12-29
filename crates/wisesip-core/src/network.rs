//! What the network gives a phone: an address of each family, and a way to IPv4 where the phone has
//! only IPv6, which the network's NAT64 translates (RFC 6146).

use crate::lookup::lookup;
use std::{
    io,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket},
    time::Duration,
};

/// The name that only IPv4 has, so that an IPv6 address for it shows how the network makes them, and
/// its addresses (RFC 7050).
const IPV4_ONLY: &str = "ipv4only.arpa";
const ITS_ADDRESSES: [Ipv4Addr; 2] = [Ipv4Addr::new(192, 0, 0, 170), Ipv4Addr::new(192, 0, 0, 171)];
/// Stands for the IPv4 address that a phone behind a NAT64 does not have (RFC 7335).
pub(crate) const NO_ADDRESS: Ipv4Addr = Ipv4Addr::new(192, 0, 0, 2);

/// What a client finds out about its network. A test can say something else than the system.
#[doc(hidden)]
#[derive(Debug, Clone, Default)]
pub struct Network {
    /// There is no IPv4, or no IPv6, whatever the system says.
    pub without: Option<Family>,
    /// How long the DNS takes to find [`IPV4_ONLY`], and its addresses there.
    pub ipv4_only: Option<(Duration, Vec<IpAddr>)>,
}

#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Family {
    V4,
    V6,
}

impl Family {
    pub(crate) fn of(address: IpAddr) -> Family {
        match address {
            IpAddr::V4(_) => Family::V4,
            IpAddr::V6(_) => Family::V6,
        }
    }
}

impl Network {
    /// Our address of the family that `ours` is not of: that of the default route. Where the server is
    /// on this machine, the other family's is too.
    pub(crate) fn beside(&self, ours: IpAddr) -> Option<IpAddr> {
        let (family, loopback, anywhere): (_, IpAddr, IpAddr) = match ours {
            // The addresses are for documentation (RFC 5737, RFC 3849): nobody has them.
            IpAddr::V4(_) => {
                let anywhere = Ipv6Addr::new(0x2001, 0xdb8, 0, 0, 0, 0, 0, 1);
                (Family::V6, Ipv6Addr::LOCALHOST.into(), anywhere.into())
            }
            IpAddr::V6(_) => {
                let anywhere = Ipv4Addr::new(192, 0, 2, 1);
                (Family::V4, Ipv4Addr::LOCALHOST.into(), anywhere.into())
            }
        };
        if self.without == Some(family) {
            return None;
        }
        if ours.is_loopback() {
            return Some(loopback);
        }
        let found = towards(SocketAddr::new(anywhere, 9)).ok()?;
        let of_the_link = match found {
            IpAddr::V4(ip) => ip.is_link_local(),
            IpAddr::V6(ip) => ip.is_unicast_link_local(),
        };
        (!of_the_link && !found.is_loopback() && !found.is_unspecified()).then_some(found)
    }

    /// How the network's NAT64 writes IPv4 addresses, if it has one and says so within `time`.
    pub(crate) async fn nat64(&self, time: Duration) -> Option<Nat64> {
        let asked = async {
            match &self.ipv4_only {
                Some((after, known)) => {
                    tokio::time::sleep(*after).await;
                    Ok(known.clone())
                }
                None => {
                    let found = lookup(IPV4_ONLY, 9).await?;
                    io::Result::Ok(found.iter().map(SocketAddr::ip).collect())
                }
            }
        };
        let found = tokio::time::timeout(time, asked).await.ok()?.ok()?;
        found.into_iter().find_map(|address| match address {
            IpAddr::V6(address) => Nat64::from_answer(address),
            IpAddr::V4(_) => None,
        })
    }
}

/// Our address on the way to `to`, if there is one. A connected UDP socket sends nothing.
pub(crate) fn towards(to: SocketAddr) -> io::Result<IpAddr> {
    let any: IpAddr = match to {
        SocketAddr::V4(_) => Ipv4Addr::UNSPECIFIED.into(),
        SocketAddr::V6(_) => Ipv6Addr::UNSPECIFIED.into(),
    };
    let socket = UdpSocket::bind((any, 0))?;
    socket.connect(to)?;
    Ok(socket.local_addr()?.ip())
}

/// The prefix that makes an IPv6 address of an IPv4 one (RFC 6052).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Nat64 {
    prefix: [u8; 16],
    /// In bytes.
    length: usize,
}

impl Nat64 {
    const LENGTHS: [usize; 6] = [4, 5, 6, 7, 8, 12];
    /// Always zero, unless the prefix covers it: no part of the IPv4 address is there.
    const GAP: usize = 8;

    /// The prefix in an address of [`IPV4_ONLY`]. `None` if none of its addresses is in it, or if they
    /// are in more than one place.
    fn from_answer(address: Ipv6Addr) -> Option<Nat64> {
        let bytes = address.octets();
        let mut fits = Self::LENGTHS.into_iter().filter_map(|length| {
            let mut prefix = [0; 16];
            prefix[..length].copy_from_slice(&bytes[..length]);
            let one = Nat64 { prefix, length };
            let ipv4 = one.read(address)?;
            ITS_ADDRESSES.contains(&ipv4).then_some(one)
        });
        fits.next().filter(|_| fits.next().is_none())
    }

    /// Where the four bytes are.
    fn places(&self) -> impl Iterator<Item = usize> + use<> {
        (self.length..16).filter(|at| *at != Self::GAP).take(4)
    }

    pub(crate) fn write(&self, address: Ipv4Addr) -> Ipv6Addr {
        let mut bytes = self.prefix;
        for (at, byte) in self.places().zip(address.octets()) {
            bytes[at] = byte;
        }
        bytes.into()
    }

    /// The IPv4 address that `address` stands for.
    pub(crate) fn read(&self, address: Ipv6Addr) -> Option<Ipv4Addr> {
        let bytes = address.octets();
        let is_ours = bytes[..self.length] == self.prefix[..self.length];
        if !is_ours || (self.length <= Self::GAP && bytes[Self::GAP] != 0) {
            return None;
        }
        let mut ipv4 = [0; 4];
        for (at, byte) in self.places().zip(&mut ipv4) {
            *byte = bytes[at];
        }
        Some(ipv4.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v6(text: &str) -> Ipv6Addr {
        text.parse().unwrap()
    }

    /// The table of RFC 6052 section 2.4, with the address of `ipv4only.arpa` for the prefix.
    #[test]
    fn a_prefix_of_every_length_is_found_and_used() {
        for (answer, written) in [
            ("2001:db8:c000:aa::", "2001:db8:c000:221::"),
            ("2001:db8:1c0:0:aa::", "2001:db8:1c0:2:21::"),
            ("2001:db8:122:c000:0:aa00::", "2001:db8:122:c000:2:2100::"),
            ("2001:db8:122:3c0:0:aa::", "2001:db8:122:3c0:0:221::"),
            (
                "2001:db8:122:344:c0:0:aa00:0",
                "2001:db8:122:344:c0:2:2100::",
            ),
            (
                "2001:db8:122:344::192.0.0.170",
                "2001:db8:122:344::192.0.2.33",
            ),
            ("64:ff9b::192.0.0.171", "64:ff9b::192.0.2.33"),
        ] {
            let found = Nat64::from_answer(v6(answer)).expect(answer);
            let ipv4 = Ipv4Addr::new(192, 0, 2, 33);
            assert_eq!(found.write(ipv4), v6(written), "{answer}");
            assert_eq!(found.read(v6(written)), Some(ipv4), "{answer}");
            assert_eq!(found.read(v6("2001:db9::1")), None, "{answer}");
        }
    }

    #[test]
    fn an_answer_that_is_no_such_prefix_gives_none() {
        for answer in [
            "2001:db8::1",
            // Another IPv4 address.
            "64:ff9b::192.0.0.172",
            // The byte between has to be zero.
            "2001:db8:122:344:1c0:0:aa00:0",
            // In two places: which of them is it?
            "2001:db8:c000:aa::192.0.0.170",
        ] {
            assert_eq!(Nat64::from_answer(v6(answer)), None, "{answer}");
        }
    }

    #[tokio::test]
    async fn the_first_answer_with_a_prefix_counts() {
        let network = |answers: &[&str]| Network {
            ipv4_only: Some((
                Duration::ZERO,
                answers.iter().map(|a| a.parse().unwrap()).collect(),
            )),
            ..Network::default()
        };
        let time = Duration::from_secs(1);
        let usual = network(&["192.0.0.170", "192.0.0.171"]);
        assert_eq!(usual.nat64(time).await, None);
        let both = network(&["192.0.0.170", "2001:db8::5", "64:ff9b::192.0.0.170"]);
        let found = both.nat64(time).await.unwrap();
        let written = found.write(Ipv4Addr::new(10, 0, 0, 1));
        assert_eq!(written, v6("64:ff9b::10.0.0.1"));
    }

    #[test]
    fn beside_a_loopback_address_is_the_other_one_unless_there_is_none() {
        let (one, other): (IpAddr, IpAddr) = ([127, 0, 0, 1].into(), Ipv6Addr::LOCALHOST.into());
        let network = Network::default();
        assert_eq!(network.beside(one), Some(other));
        assert_eq!(network.beside(other), Some(one));
        let without = |family| Network {
            without: Some(family),
            ..Network::default()
        };
        assert_eq!(without(Family::V6).beside(one), None);
        assert_eq!(without(Family::V4).beside(other), None);
        assert_eq!(without(Family::V4).beside(one), Some(other));
    }
}
