//! ICE for a stream of a call (RFC 8445): our candidates and password, and the way to the far end.

use crate::gather::{Gathered, Way};
use std::{
    fmt, io,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    time::Instant,
};
use wisesip_ice::{
    Agent, AgentStep, Allocation, Candidate, Config, Credentials, Kind, Message, Remote, Role,
    State, stun::attr,
};
use wisesip_sdp::{IceCandidate, IceChosen, IceDescription, IceKind, LocalAudio, LocalVideo};

/// Whether calls look for a way to the far end with ICE.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Ice {
    /// Media goes to the address in the far end's description.
    #[default]
    Off,
    /// Offered, and used when the far end has it too, for the audio and the video each by itself.
    On,
    /// All media goes through the TURN server, to a far end without ICE too, and the descriptions
    /// name no address of ours. There is no call without a relay for each of its streams.
    RelayOnly,
}

/// The addresses that ICE chose for the audio of a call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IcePair {
    /// Ours, as the far end sees it.
    pub local: SocketAddr,
    pub remote: SocketAddr,
}

/// A stream of a call. Each has an ICE of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IceStream {
    Audio,
    Video,
}

impl fmt::Display for IceStream {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            IceStream::Audio => "audio",
            IceStream::Video => "video",
        })
    }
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

/// ICE begins again for a stream, because the far end wants that: our side of it and its own.
#[derive(Debug, Clone)]
pub(crate) struct Restart {
    pub(crate) ours: IceDescription,
    pub(crate) theirs: IceDescription,
}

/// What a new description means for the ICE of a stream that has it.
#[derive(Debug, Clone)]
pub(crate) enum Turn {
    Again(Box<Restart>),
    /// The far end has taken the stream out of the call.
    Over,
}

/// `ours` with a new password, for another start of ICE at the same addresses.
pub(crate) fn renewed(ours: &IceDescription) -> io::Result<IceDescription> {
    Ok(IceDescription {
        ufrag: random_text(8)?,
        password: random_text(24)?,
        ..ours.clone()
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

/// Name in `ours` the relay's addresses for its sockets. `hidden`: without our own beside them.
fn add_relayed(ours: &mut IceDescription, relayed: [Allocation; 2], hidden: bool) {
    let found = (1..).zip(relayed).map(|(component, found)| {
        let nowhere = match found.relayed {
            SocketAddr::V4(_) => SocketAddr::from((Ipv4Addr::UNSPECIFIED, 9)),
            SocketAddr::V6(_) => SocketAddr::from((Ipv6Addr::UNSPECIFIED, 9)),
        };
        IceCandidate {
            foundation: "3".to_string(),
            component,
            priority: Kind::Relayed.priority(u16::MAX, component),
            address: found.relayed,
            kind: IceKind::Relayed,
            related: Some(if hidden { nowhere } else { found.mapped }),
        }
    });
    ours.candidates.extend(found);
}

/// Name in `local` what the servers gave for the audio. Whether it can be told to the far end: with
/// [`Ice::RelayOnly`] and no relay it cannot.
pub(crate) fn name(local: &mut LocalAudio, found: &Gathered, ice: Ice) -> bool {
    let relay = add(&mut local.ice, found, ice);
    if let Some(relay) = relay {
        (local.address, local.port) = (relay.ip(), relay.port());
    }
    relay.is_some() || ice != Ice::RelayOnly
}

/// [`name`] for the video, whose address is always taken from its ICE.
pub(crate) fn name_video(local: &mut LocalVideo, found: &Gathered, ice: Ice) -> bool {
    add(&mut local.ice, found, ice).is_some() || ice != Ice::RelayOnly
}

/// Add to `ours` what was `found`. The address of a relay that has to stand for ours.
fn add(ours: &mut Option<IceDescription>, found: &Gathered, ice: Ice) -> Option<SocketAddr> {
    let hidden = ice == Ice::RelayOnly;
    let ours = ours.as_mut()?;
    if let Some(public) = found.public.filter(|_| !hidden) {
        add_public(ours, public);
    }
    let relayed = found.relayed?;
    add_relayed(ours, relayed, hidden);
    hidden.then_some(relayed[0].relayed)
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
    /// The relay's addresses for them.
    relayed: [Option<SocketAddr>; 2],
    /// Our candidates, as our description names them.
    named: Vec<IceCandidate>,
    /// Where the far end may be, by component.
    far: Vec<(u8, SocketAddr)>,
    pub(crate) began: Instant,
}

impl Route {
    pub(crate) fn new(
        ours: &IceDescription,
        role: Role,
        far: &IceDescription,
    ) -> io::Result<Route> {
        // The far end's candidates say whether RTCP has a port of its own.
        let of = |component, kind| {
            let has =
                |side: &IceDescription| side.candidates.iter().any(|c| c.component == component);
            let ours = ours.candidates.iter();
            let mut ours = ours.filter(|c| c.component == component && c.kind == kind);
            ours.next().filter(|_| has(far)).map(|c| c.address)
        };
        let sockets = [of(1, IceKind::Host), of(2, IceKind::Host)];
        let relayed = [of(1, IceKind::Relayed), of(2, IceKind::Relayed)];
        let mut tie_breaker = [0; 8];
        getrandom::fill(&mut tie_breaker).map_err(io::Error::other)?;
        let config = Config {
            role,
            credentials: credentials(ours),
            tie_breaker: u64::from_ne_bytes(tie_breaker),
            candidates: candidates(ours)
                .filter(|c| [sockets, relayed].concat().contains(&Some(c.address)))
                .collect(),
            transactions: Box::new(crate::stun::random_transaction),
        };
        let addresses = far.candidates.iter().map(|c| (c.component, c.address));
        let addresses = addresses.collect();
        let far = Remote {
            credentials: credentials(far),
            candidates: candidates(far).collect(),
            lite: far.lite,
        };
        let began = Instant::now();
        Ok(Route {
            agent: Agent::new(config, far, began),
            ours: sockets,
            relayed,
            named: ours.candidates.clone(),
            far: addresses,
            began,
        })
    }

    /// Take a STUN message that came from `from` to `component`, through the relay when `relayed`.
    pub(crate) fn receive(
        &mut self,
        component: u8,
        relayed: bool,
        from: SocketAddr,
        datagram: &[u8],
    ) {
        let bases = if relayed { &self.relayed } else { &self.ours };
        if let Some(Some(base)) = bases.get(usize::from(component) - 1) {
            self.agent.receive(*base, from, datagram, Instant::now());
        }
    }

    /// The next message to send now: the component whose socket it goes out of, which way, and it.
    pub(crate) fn next(&mut self) -> Option<(u8, Way, Vec<u8>)> {
        match self.agent.poll(Instant::now()) {
            AgentStep::Send { from, to, datagram } => {
                let relayed = self.relayed.contains(&Some(from));
                let second = [self.ours[1], self.relayed[1]].contains(&Some(from));
                let component = if second { 2 } else { 1 };
                Some((component, Way { to, relayed }, datagram))
            }
            AgentStep::Wait(_) => None,
        }
    }

    /// Whether `datagram`, which is STUN, can be for this start of ICE and not for another: a check
    /// names it, and an answer does not.
    pub(crate) fn is_for(&self, datagram: &[u8]) -> bool {
        let named = |message: &Message| {
            let user = message.attribute(attr::USERNAME)?;
            Some(user.starts_with(&[self.agent.ufrag().as_bytes(), b":"].concat()))
        };
        Message::parse(datagram).is_ok_and(|message| named(&message) != Some(false))
    }

    /// Where the media of `component` goes, once that is known, and while the far end wants it.
    pub(crate) fn to(&self, component: u8) -> Option<Way> {
        let consented = self.agent.has_consent(component);
        let pair = self.agent.selected(component).filter(|_| consented)?;
        Some(Way {
            to: pair.remote,
            relayed: self.relayed.contains(&Some(pair.base)),
        })
    }

    /// Whether RTCP may have a port of its own.
    pub(crate) fn has_rtcp(&self) -> bool {
        self.ours[1].is_some() || self.relayed[1].is_some()
    }

    /// Where the far end may be, by component.
    pub(crate) fn far(&self) -> &[(u8, SocketAddr)] {
        &self.far
    }

    /// Whether every pair for RTP has been tried in vain.
    pub(crate) fn has_failed(&self) -> bool {
        self.agent.state() == State::Failed && self.agent.selected(1).is_none()
    }

    /// Whether there was a way for RTP, and the far end does not want it any more, or is gone.
    pub(crate) fn is_lost(&self) -> bool {
        self.agent.selected(1).is_some() && !self.agent.has_consent(1)
    }

    /// When the far end last answered on the way that RTP takes.
    pub(crate) fn answered(&self) -> Option<Instant> {
        self.agent.answered(1)
    }

    /// Whether the far end has shown that it does ICE with us.
    pub(crate) fn has_contact(&self) -> bool {
        self.agent.has_contact()
    }

    /// Tell a far end that may have begun again what was chosen, if we are the one that chooses.
    pub(crate) fn affirm(&mut self) {
        self.agent.affirm();
    }

    pub(crate) fn role(&self) -> Role {
        self.agent.role()
    }

    /// What a description of ours says of the chosen pairs, once each component has one.
    pub(crate) fn chosen(&self) -> Option<IceChosen> {
        let components = 1..=if self.has_rtcp() { 2 } else { 1 };
        let pairs = components.map(|c| Some((c, self.agent.selected(c)?)));
        let pairs = pairs.collect::<Option<Vec<_>>>()?;
        let ours = pairs.iter().map(|(component, pair)| {
            let is_this = |c: &&IceCandidate| c.component == *component && c.address == pair.local;
            // Where the far end sees us, though no server has: as if one had. Asterisk knows no other
            // name for it.
            let seen = || IceCandidate {
                foundation: "4".to_string(),
                component: *component,
                priority: Kind::PeerReflexive.priority(u16::MAX, *component),
                address: pair.local,
                kind: IceKind::ServerReflexive,
                related: Some(pair.base),
            };
            self.named
                .iter()
                .find(is_this)
                .cloned()
                .unwrap_or_else(seen)
        });
        let remote = pairs.iter().map(|(_, pair)| pair.remote);
        Some(IceChosen {
            ours: ours.collect(),
            remote: (self.role() == Role::Controlling).then(|| remote.collect()),
        })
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
