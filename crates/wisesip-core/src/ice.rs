//! ICE for the audio of a call (RFC 8445): our candidates and password, and the way to the far end.

use std::{
    io,
    net::{IpAddr, SocketAddr},
    time::Instant,
};
use wisesip_ice::{Agent, AgentStep, Candidate, Config, Credentials, Kind, Remote, Role, State};
use wisesip_sdp::{IceCandidate, IceDescription, IceKind};

/// Whether calls look for a way to the far end with ICE.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Ice {
    /// Media goes to the address in the far end's description.
    #[default]
    Off,
    /// Offered, and used when the far end has it too. A call with video or with DTLS goes without.
    On,
}

/// The addresses that ICE chose for the audio of a call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IcePair {
    /// Ours, as the far end sees it.
    pub local: SocketAddr,
    pub remote: SocketAddr,
}

/// Our side for sockets on ports `rtp` and `rtcp` of `address`, with a new password.
pub(crate) fn describe(address: IpAddr, rtp: u16, rtcp: u16) -> io::Result<IceDescription> {
    let candidate = |component, port| IceCandidate {
        foundation: "1".to_string(),
        component,
        priority: Kind::Host.priority(u16::MAX, component),
        address: SocketAddr::new(address, port),
        kind: IceKind::Host,
        related: None,
    };
    Ok(IceDescription {
        ufrag: random_text(8)?,
        password: random_text(24)?,
        candidates: vec![candidate(1, rtp), candidate(2, rtcp)],
        lite: false,
    })
}

/// Name in `ours` the `public` addresses of its sockets too. Without a NAT they are the same.
pub(crate) fn add_public(ours: &mut IceDescription, public: [SocketAddr; 2]) {
    let found = ours.candidates.iter().zip(public);
    let found: Vec<_> = found
        .map(|(host, address)| IceCandidate {
            foundation: "2".to_string(),
            priority: Kind::ServerReflexive.priority(u16::MAX, host.component),
            address,
            kind: IceKind::ServerReflexive,
            related: Some(host.address),
            ..host.clone()
        })
        .collect();
    if found.iter().any(|c| c.related != Some(c.address)) {
        ours.candidates.extend(found);
    }
}

/// `length` characters of six random bits each, from the operating system.
fn random_text(length: usize) -> io::Result<String> {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut bytes = vec![0; length];
    getrandom::fill(&mut bytes).map_err(io::Error::other)?;
    let text = bytes.iter().map(|b| ALPHABET[usize::from(b & 63)] as char);
    Ok(text.collect())
}

/// Whether `datagram`, from a socket that has RTP or RTCP too, is STUN (RFC 7983, RFC 8489).
pub(crate) fn is_stun(datagram: &[u8]) -> bool {
    matches!(datagram, [0..=3, _, _, _, 0x21, 0x12, 0xA4, 0x42, ..]) && datagram.len() >= 20
}

/// The way to the far end of one stream, while ICE looks for it and once it is found.
pub(crate) struct Route {
    agent: Agent,
    /// Our sockets, RTP then RTCP, as the candidates name them.
    ours: [Option<SocketAddr>; 2],
}

impl Route {
    pub(crate) fn new(
        ours: &IceDescription,
        role: Role,
        far: &IceDescription,
    ) -> io::Result<Route> {
        // The far end's candidates say whether RTCP has a port of its own.
        let of = |component| {
            let has =
                |side: &IceDescription| side.candidates.iter().any(|c| c.component == component);
            let ours = ours.candidates.iter().find(|c| c.component == component);
            ours.filter(|_| has(far)).map(|c| c.address)
        };
        let sockets = [of(1), of(2)];
        let mut tie_breaker = [0; 8];
        getrandom::fill(&mut tie_breaker).map_err(io::Error::other)?;
        let config = Config {
            role,
            credentials: credentials(ours),
            tie_breaker: u64::from_ne_bytes(tie_breaker),
            candidates: candidates(ours)
                .filter(|c| sockets.contains(&Some(c.address)))
                .collect(),
            transactions: Box::new(crate::stun::random_transaction),
        };
        let far = Remote {
            credentials: credentials(far),
            candidates: candidates(far).collect(),
            lite: far.lite,
        };
        Ok(Route {
            agent: Agent::new(config, far, Instant::now()),
            ours: sockets,
        })
    }

    /// Take a STUN message that came from `from` on the socket of `component`.
    pub(crate) fn receive(&mut self, component: u8, from: SocketAddr, datagram: &[u8]) {
        if let Some(Some(base)) = self.ours.get(usize::from(component) - 1) {
            self.agent.receive(*base, from, datagram, Instant::now());
        }
    }

    /// The next message to send now: the component whose socket it goes out of, where to, and it.
    pub(crate) fn next(&mut self) -> Option<(u8, SocketAddr, Vec<u8>)> {
        match self.agent.poll(Instant::now()) {
            AgentStep::Send { from, to, datagram } => {
                let component = if self.ours[1] == Some(from) { 2 } else { 1 };
                Some((component, to, datagram))
            }
            AgentStep::Wait(_) => None,
        }
    }

    /// Where the media of `component` goes, once that is known.
    pub(crate) fn to(&self, component: u8) -> Option<SocketAddr> {
        Some(self.agent.selected(component)?.remote)
    }

    /// Whether every pair has been tried in vain.
    pub(crate) fn has_failed(&self) -> bool {
        self.agent.state() == State::Failed
    }

    /// Whether media from `from` is the far end's.
    pub(crate) fn knows(&self, from: SocketAddr) -> bool {
        self.agent.knows(from)
    }

    /// What was chosen for RTP.
    pub(crate) fn pair(&self) -> Option<IcePair> {
        let pair = self.agent.selected(1)?;
        Some(IcePair {
            local: pair.local,
            remote: pair.remote,
        })
    }
}

fn credentials(side: &IceDescription) -> Credentials {
    Credentials {
        ufrag: side.ufrag.clone(),
        password: side.password.clone(),
    }
}

fn candidates(side: &IceDescription) -> impl Iterator<Item = Candidate> {
    side.candidates.iter().map(|c| Candidate {
        foundation: c.foundation.clone(),
        component: c.component,
        priority: c.priority,
        address: c.address,
        kind: match c.kind {
            IceKind::Host => Kind::Host,
            IceKind::ServerReflexive => Kind::ServerReflexive,
            IceKind::PeerReflexive => Kind::PeerReflexive,
            IceKind::Relayed => Kind::Relayed,
        },
        related: c.related,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_call_has_a_password_of_its_own() {
        let new = || describe("192.0.2.1".parse().unwrap(), 4000, 4001).unwrap();
        let (one, other) = (new(), new());
        assert_eq!((one.ufrag.len(), one.password.len()), (8, 24));
        assert!(one.ufrag != other.ufrag && one.password != other.password);
    }

    #[test]
    fn rtp_rtcp_and_dtls_are_not_stun() {
        let mut stun = vec![0; 20];
        stun[4..8].copy_from_slice(&[0x21, 0x12, 0xA4, 0x42]);
        assert!(is_stun(&stun) && !is_stun(&stun[..19]));
        for first in [22, 0x80, 0x90] {
            stun[0] = first;
            assert!(!is_stun(&stun));
        }
    }
}
