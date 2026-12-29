//! ICE for a stream of a call (RFC 8445): our candidates and password, and the way to the far end.

use crate::gather::{Gathered, Relayed, Way};
use crate::media::MediaSession;
use crate::network::NO_ADDRESS;
use std::{
    fmt, io,
    net::{Ipv4Addr, Ipv6Addr, SocketAddr},
    time::Instant,
};
use wisesip_ice::{
    Agent, AgentStep, Candidate, Config, Credentials, Kind, Message, Remote, Role, State,
    stun::attr,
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

/// The number of a candidate's kind, for its foundation. Those of IPv6 come after those of IPv4.
const HOST: u8 = 1;
const PUBLIC: u8 = 2;
const RELAYED: u8 = 3;
/// Where the far end sees us, though no server has.
const SEEN: u8 = 4;

/// Candidates of one kind and from sockets of one family have one (RFC 8445 section 5.1.1.3).
fn foundation(number: u8, base: SocketAddr) -> String {
    match base {
        SocketAddr::V4(_) => number.to_string(),
        SocketAddr::V6(_) => (number + SEEN).to_string(),
    }
}

/// How we like the address of `base` among those of its kind: IPv6 first, when `ours` has both
/// (RFC 8421).
fn preference(ours: &[IceCandidate], base: SocketAddr) -> u16 {
    let mut hosts = ours.iter().filter(|c| c.kind == IceKind::Host);
    let has_better = base.is_ipv4() && hosts.any(|c| c.address.is_ipv6());
    u16::MAX - u16::from(has_better)
}

/// Our side for sockets at `hosts`, RTP then RTCP in each family, with a new password.
pub(crate) fn describe(hosts: &[[SocketAddr; 2]]) -> io::Result<IceDescription> {
    let each = hosts.iter().flat_map(|both| (1..).zip(*both));
    let candidate = |(component, address)| IceCandidate {
        foundation: foundation(HOST, address),
        component,
        priority: 0,
        address,
        kind: IceKind::Host,
        related: None,
    };
    let mut candidates: Vec<_> = each.map(candidate).collect();
    let all = candidates.clone();
    for one in &mut candidates {
        one.priority = Kind::Host.priority(preference(&all, one.address), one.component);
    }
    Ok(IceDescription {
        ufrag: random_text(8)?,
        password: random_text(24)?,
        candidates,
        lite: false,
    })
}

/// What stands for our IPv4 addresses when only a NAT64 leads to that family: nobody can send there,
/// so it is no candidate in a description, but the pairs with addresses of IPv4 need one of ours. As
/// the base of our public address a description has it (`raddr`), which is for people who look for a
/// fault.
fn translated(ours: &[IceCandidate]) -> impl Iterator<Item = IceCandidate> {
    let hosts = ours.iter().filter(|c| c.kind == IceKind::Host);
    hosts.map(|host| {
        let address = SocketAddr::new(NO_ADDRESS.into(), host.address.port());
        IceCandidate {
            foundation: foundation(HOST, address),
            priority: Kind::Host.priority(preference(ours, address), host.component),
            address,
            ..host.clone()
        }
    })
}

/// ICE begins again for a stream, because the far end wants that: our side of it and its own.
#[derive(Debug, Clone)]
pub(crate) struct Restart {
    pub(crate) ours: IceDescription,
    pub(crate) theirs: IceDescription,
}

/// A stream goes on from other sockets, and its ICE begins again.
#[derive(Debug)]
pub(crate) struct Moved {
    /// With our side of ICE, whose role is not looked at: the stream has one.
    pub(crate) media: MediaSession,
    pub(crate) theirs: Option<IceDescription>,
    /// The far end has taken the stream out of the call.
    pub(crate) over: bool,
}

/// What a new description means for the ICE of a stream that has it.
#[derive(Debug)]
pub(crate) enum Turn {
    Again(Box<Restart>),
    /// We are in another network.
    Moved(Box<Moved>),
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

/// Name in `ours` the `public` addresses of its sockets of one family too. Without a NAT they are the
/// same.
fn add_public(ours: &mut IceDescription, public: [SocketAddr; 2]) {
    let of_family = |c: &IceCandidate| c.address.is_ipv4() == public[0].is_ipv4();
    let hosts = ours.candidates.iter().filter(|c| c.kind == IceKind::Host);
    let mut hosts: Vec<_> = hosts.filter(|c| of_family(c)).cloned().collect();
    if hosts.is_empty() {
        hosts = translated(&ours.candidates).filter(of_family).collect();
    }
    let found = hosts.iter().zip(public);
    let found: Vec<_> = found
        .map(|(host, address)| IceCandidate {
            foundation: foundation(PUBLIC, host.address),
            priority: Kind::ServerReflexive
                .priority(preference(&ours.candidates, address), host.component),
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

/// Name in `ours` the relay's addresses for its sockets, those of IPv4 first and with less priority.
/// `hidden`: without our own beside them.
fn add_relayed(ours: &mut IceDescription, relayed: &Relayed, hidden: bool) {
    let better = (0..relayed.addresses.len() as u16).rev();
    for (better, addresses) in better.zip(&relayed.addresses) {
        let found = (1..).zip(addresses.iter().zip(relayed.mapped));
        let found = found.map(|(component, (address, mapped))| {
            let nowhere = match address {
                SocketAddr::V4(_) => SocketAddr::from((Ipv4Addr::UNSPECIFIED, 9)),
                SocketAddr::V6(_) => SocketAddr::from((Ipv6Addr::UNSPECIFIED, 9)),
            };
            IceCandidate {
                foundation: foundation(RELAYED, *address),
                component,
                priority: Kind::Relayed.priority(u16::MAX - better, component),
                address: *address,
                kind: IceKind::Relayed,
                related: Some(if hidden { nowhere } else { mapped }),
            }
        });
        ours.candidates.extend(found);
    }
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
    for public in found.public.iter().filter(|_| !hidden) {
        add_public(ours, *public);
    }
    let relayed = found.relayed.as_ref()?;
    add_relayed(ours, relayed, hidden);
    let [first, _] = relayed.addresses.first()?;
    hidden.then_some(*first)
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

/// An address of ours that ICE sends from and receives at: a socket's, or the relay's for it.
struct Base {
    component: u8,
    relayed: bool,
    address: SocketAddr,
}

/// The way to the far end of one stream, while ICE looks for it and once it is found.
pub(crate) struct Route {
    agent: Agent,
    bases: Vec<Base>,
    /// Our candidates, as our description names them.
    named: Vec<IceCandidate>,
    /// Where the far end may be, by component.
    far: Vec<(u8, SocketAddr)>,
    pub(crate) began: Instant,
}

impl Route {
    /// `nat64`: our sockets, which are of IPv6 only, get to IPv4 by one.
    pub(crate) fn new(
        ours: &IceDescription,
        role: Role,
        far: &IceDescription,
        nat64: bool,
    ) -> io::Result<Route> {
        // The far end's candidates say whether RTCP has a port of its own.
        let has = |component| far.candidates.iter().any(|c| c.component == component);
        let translated = translated(&ours.candidates).filter(|_| nat64);
        let sources: Vec<_> = ours
            .candidates
            .iter()
            .filter(|c| matches!(c.kind, IceKind::Host | IceKind::Relayed))
            .cloned()
            .chain(translated)
            .filter(|c| has(c.component))
            .collect();
        let bases = sources.iter().map(|c| Base {
            component: c.component,
            relayed: c.kind == IceKind::Relayed,
            address: c.address,
        });
        let bases = bases.collect();
        let mut tie_breaker = [0; 8];
        getrandom::fill(&mut tie_breaker).map_err(io::Error::other)?;
        let config = Config {
            role,
            credentials: credentials(ours),
            tie_breaker: u64::from_ne_bytes(tie_breaker),
            candidates: candidates(&sources).collect(),
            transactions: Box::new(crate::stun::random_transaction),
        };
        let addresses = far.candidates.iter().map(|c| (c.component, c.address));
        let addresses = addresses.collect();
        let far = Remote {
            credentials: credentials(far),
            candidates: candidates(&far.candidates).collect(),
            lite: far.lite,
        };
        let began = Instant::now();
        Ok(Route {
            agent: Agent::new(config, far, began),
            bases,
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
        let base = self.bases.iter().find(|base| {
            (base.component, base.relayed) == (component, relayed)
                && base.address.is_ipv4() == from.is_ipv4()
        });
        if let Some(base) = base {
            let now = Instant::now();
            self.agent.receive(base.address, from, datagram, now);
        }
    }

    /// The next message to send now: the component whose socket it goes out of, which way, and it.
    pub(crate) fn next(&mut self) -> Option<(u8, Way, Vec<u8>)> {
        match self.agent.poll(Instant::now()) {
            AgentStep::Send { from, to, datagram } => {
                let base = self.base(from)?;
                let relayed = base.relayed;
                Some((base.component, Way { to, relayed }, datagram))
            }
            AgentStep::Wait(_) => None,
        }
    }

    fn base(&self, address: SocketAddr) -> Option<&Base> {
        self.bases.iter().find(|base| base.address == address)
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
            relayed: self.base(pair.base).is_some_and(|base| base.relayed),
        })
    }

    /// Whether RTCP may have a port of its own.
    pub(crate) fn has_rtcp(&self) -> bool {
        self.bases.iter().any(|base| base.component == 2)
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
                foundation: foundation(SEEN, pair.base),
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

fn candidates(named: &[IceCandidate]) -> impl Iterator<Item = Candidate> {
    named.iter().map(|c| Candidate {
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
    use std::net::IpAddr;
    use wisesip_ice::{Builder, Class, Message, stun};

    #[test]
    fn every_call_has_a_password_of_its_own() {
        let at = |port| SocketAddr::from(([192, 0, 2, 1], port));
        let new = || describe(&[[at(4000), at(4001)]]).unwrap();
        let (one, other) = (new(), new());
        assert_eq!((one.ufrag.len(), one.password.len()), (8, 24));
        assert!(one.ufrag != other.ufrag && one.password != other.password);
    }

    /// A far end that never asks by itself opens no other pair when an answer is lost here.
    #[test]
    fn an_answer_counts_for_the_socket_of_its_family() {
        let at = |ip: IpAddr, port: u16| [0, 1].map(|more| SocketAddr::new(ip, port + more));
        let (v4, v6) = (Ipv4Addr::LOCALHOST.into(), Ipv6Addr::LOCALHOST.into());
        for hosts in [[v4, v6], [v6, v4]] {
            let ours = describe(&hosts.map(|ip| at(ip, 4000))).unwrap();
            let mut far = describe(&[at(v4, 5000), at(v6, 5000)]).unwrap();
            far.candidates.retain(|c| c.component == 1);
            far.lite = true;
            let mut route = Route::new(&ours, Role::Controlling, &far, false).unwrap();
            let until = Instant::now() + std::time::Duration::from_secs(5);
            while route.to(1).is_none() && Instant::now() < until {
                let Some((_, way, check)) = route.next() else {
                    std::thread::sleep(std::time::Duration::from_millis(5));
                    continue;
                };
                let id = Message::parse(&check).unwrap().transaction();
                let seen = SocketAddr::new(way.to.ip(), 4000);
                let answer = Builder::new(Class::Success, 1, id)
                    .xor_address(stun::attr::XOR_MAPPED_ADDRESS, seen);
                let answer = answer.finish(Some(far.password.as_bytes()), true);
                route.receive(1, false, way.to, &answer.unwrap());
            }
            let chosen = route.to(1).expect("no pair").to;
            assert_eq!(chosen, at(v6, 5000)[0]);
        }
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
