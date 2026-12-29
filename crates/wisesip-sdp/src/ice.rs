//! ICE in a session description (RFC 8839): the credentials and candidates of one stream.

use crate::crypto::attributes_for;
use crate::negotiate::remote_of;
use crate::session::{Attribute, Connection, Media, MediaKind, SessionDescription, address_type};
use std::fmt;
use std::net::{IpAddr, SocketAddr};

/// Every attribute of a line that is only there for ICE.
const ATTRIBUTES: [&str; 6] = [
    "ice-ufrag",
    "ice-pwd",
    "ice-options",
    "candidate",
    MISMATCH,
    CHOSEN_REMOTE,
];
const MISMATCH: &str = "ice-mismatch";
/// Where the controlling side sends to, in an offer that it makes once the pairs are chosen.
const CHOSEN_REMOTE: &str = "remote-candidates";

/// How a candidate's address was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IceKind {
    Host,
    ServerReflexive,
    PeerReflexive,
    Relayed,
}

impl IceKind {
    const ALL: [(IceKind, &'static str); 4] = [
        (IceKind::Host, "host"),
        (IceKind::ServerReflexive, "srflx"),
        (IceKind::PeerReflexive, "prflx"),
        (IceKind::Relayed, "relay"),
    ];

    fn name(self) -> &'static str {
        Self::ALL
            .iter()
            .find(|(kind, _)| *kind == self)
            .map_or("host", |(_, name)| name)
    }

    fn from_name(name: &str) -> Option<IceKind> {
        Self::ALL
            .iter()
            .find(|(_, known)| known.eq_ignore_ascii_case(name))
            .map(|(kind, _)| *kind)
    }
}

/// A UDP address where a stream may be received: one `a=candidate` line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IceCandidate {
    pub foundation: String,
    /// 1 for RTP, or for both on one port; 2 for RTCP.
    pub component: u8,
    pub priority: u32,
    pub address: SocketAddr,
    pub kind: IceKind,
    /// For one that is not a host's: the address it was made from.
    pub related: Option<SocketAddr>,
}

impl IceCandidate {
    fn attribute(&self) -> Attribute {
        let mut value = format!(
            "{} {} UDP {} {} {} typ {}",
            self.foundation,
            self.component,
            self.priority,
            self.address.ip(),
            self.address.port(),
            self.kind.name(),
        );
        if let Some(related) = self.related {
            value.push_str(&format!(" raddr {} rport {}", related.ip(), related.port()));
        }
        attribute("candidate", Some(value))
    }

    /// `None` for one we have no use for: not UDP, a host name, another component.
    fn parse(value: &str) -> Option<IceCandidate> {
        let mut words = value.split_ascii_whitespace();
        let foundation = words.next().filter(|f| is_ice_text(f, 1..=32))?;
        let component = words.next()?.parse().ok().filter(|c| matches!(c, 1 | 2))?;
        words.next().filter(|t| t.eq_ignore_ascii_case("udp"))?;
        let priority = words.next()?.parse().ok()?;
        let ip: IpAddr = words.next()?.parse().ok()?;
        let port: u16 = words.next()?.parse().ok()?;
        words.next().filter(|t| *t == "typ")?;
        let kind = IceKind::from_name(words.next()?)?;
        if ip.is_unspecified() || port == 0 {
            return None;
        }
        // Then pairs of a name and a value, of which we know two.
        let (mut related_ip, mut related_port) = (None, None);
        while let (Some(name), Some(value)) = (words.next(), words.next()) {
            match name {
                "raddr" => related_ip = value.parse::<IpAddr>().ok(),
                "rport" => related_port = value.parse::<u16>().ok(),
                _ => {}
            }
        }
        Some(IceCandidate {
            foundation: foundation.to_string(),
            component,
            priority,
            address: SocketAddr::new(ip, port),
            kind,
            related: related_ip
                .zip(related_port)
                .map(|(ip, port)| SocketAddr::new(ip, port)),
        })
    }
}

/// One side's part of ICE for a stream.
#[derive(Clone, PartialEq, Eq)]
pub struct IceDescription {
    pub ufrag: String,
    pub password: String,
    pub candidates: Vec<IceCandidate>,
    /// The far end only answers checks. We never say so of ourselves.
    pub lite: bool,
}

/// The password stays out of logs and error output.
impl fmt::Debug for IceDescription {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("IceDescription")
            .field("ufrag", &self.ufrag)
            .field("password", &"<hidden>")
            .field("candidates", &self.candidates)
            .field("lite", &self.lite)
            .finish()
    }
}

/// The pairs that ICE chose for a stream, one for each component.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IceChosen {
    /// Our side of them: where the far end sends to.
    pub ours: Vec<IceCandidate>,
    /// Where we send to, for each of `ours`, if we are the controlling side.
    pub remote: Option<Vec<SocketAddr>>,
}

/// Say in `description`, an offer or an answer of ours, what ICE `chose` for the live line of `kind`:
/// that side of ours only, as the address of the line too (RFC 8839 section 4.4). A line without ICE
/// stays as it is.
pub fn say_chosen(description: &mut SessionDescription, kind: MediaKind, chose: &IceChosen) {
    let session = description.connection.as_ref().and_then(Connection::ip);
    let is_live = |m: &&mut Media| m.kind == kind && m.port != 0;
    let mut lines = description.media.iter_mut().filter(is_live);
    let at = |c: u8| chose.ours.iter().find(|ours| ours.component == c);
    let with_ice = |m: &&mut Media| m.attributes.iter().any(|a| a.name == "ice-ufrag");
    let (Some(media), Some(rtp)) = (lines.find(with_ice), at(1)) else {
        return;
    };
    let rtp = rtp.address;
    media.port = rtp.port();
    media.connection = (session != Some(rtp.ip())).then(|| Connection::new(rtp.ip()));
    if let Some(rtcp) = at(2)
        && let Some(line) = media.attributes.iter_mut().find(|a| a.name == "rtcp")
    {
        *line = rtcp_line(rtp, rtcp.address);
    }
    let first = media.attributes.iter().position(|a| a.name == "candidate");
    let first = first.unwrap_or(media.attributes.len());
    let of_pairs = |a: &Attribute| a.name == "candidate" || a.name == CHOSEN_REMOTE;
    media.attributes.retain(|a| !of_pairs(a));
    let remote = chose.remote.as_ref().map(|remote| {
        let each = chose
            .ours
            .iter()
            .zip(remote)
            .map(|(ours, to)| format!("{} {} {}", ours.component, to.ip(), to.port()));
        attribute(CHOSEN_REMOTE, Some(each.collect::<Vec<_>>().join(" ")))
    });
    let says = chose.ours.iter().map(IceCandidate::attribute).chain(remote);
    let says: Vec<_> = says.collect();
    media.attributes.splice(first..first, says);
}

/// What a line of the far end says of ICE.
enum FarIce {
    /// Nothing, or nothing usable: the stream goes to the address of the line.
    None,
    /// It has ICE, but somebody on the way changed the address of the line: ICE would check
    /// addresses that the far end may not have at all.
    Rewritten,
    Usable(IceDescription),
}

/// Put `ours` on `media`, our line. In an answer to a far end `at` this address, RTCP has the port of
/// RTP when `muxed`, one of its own when not; in an offer the far end chooses, and both ways are there.
fn add(media: &mut Media, ours: &IceDescription, muxed: bool, at: Option<IpAddr>, offer: bool) {
    let own_port = offer || !muxed;
    if (muxed || offer) && !crate::crypto::has_mux(media) {
        media.attributes.push(attribute("rtcp-mux", None));
    }
    if own_port && let (Some(rtp), Some(rtcp)) = (named(ours, 1, at), named(ours, 2, at)) {
        media.attributes.push(rtcp_line(rtp, rtcp));
    }
    media.attributes.extend([
        attribute("ice-ufrag", Some(ours.ufrag.clone())),
        attribute("ice-pwd", Some(ours.password.clone())),
        attribute("ice-options", Some("ice2".to_string())),
    ]);
    media.attributes.extend(
        ours.candidates
            .iter()
            .filter(|c| c.component == 1 || own_port)
            .map(IceCandidate::attribute),
    );
}

/// Put `ours` on `media`, a line that we offer.
pub(crate) fn offer(media: &mut Media, ours: &IceDescription) {
    add(media, ours, true, None, true);
}

/// The address of `component` that a far end without ICE goes by: the public one if we know it. It is
/// of the family that the far end has, if it is known to be `at` an address, and else of that of our
/// first, or IPv4 when we have none of that: an address of IPv6 is no use to those who have only the
/// other, and they are many. Without an address of our own of that family we name the relay's.
pub(crate) fn named(
    ours: &IceDescription,
    component: u8,
    at: Option<IpAddr>,
) -> Option<SocketAddr> {
    let all = || ours.candidates.iter().filter(|c| c.component == component);
    let of = |kind: IceKind, ipv4: bool| {
        let mut found = all().filter(|c| c.kind == kind && c.address.is_ipv4() == ipv4);
        found.next().map(|c| c.address)
    };
    let own = |ipv4| of(IceKind::ServerReflexive, ipv4).or_else(|| of(IceKind::Host, ipv4));
    let has_ipv4 = of(IceKind::Host, true).is_some();
    let first = all().find(|c| c.kind == IceKind::Host);
    let of_first = first.is_none_or(|c| c.address.is_ipv4());
    let ipv4 = at.map_or(!has_ipv4 || of_first, |ip| ip.is_ipv4());
    let relayed = || of(IceKind::Relayed, ipv4).filter(|_| of(IceKind::Host, ipv4).is_none());
    relayed()
        .or_else(|| own(ipv4))
        .or_else(|| own(!ipv4))
        .or_else(|| all().next().map(|c| c.address))
}

/// Where RTCP comes, for a line that names `rtp` (RFC 3605).
fn rtcp_line(rtp: SocketAddr, rtcp: SocketAddr) -> Attribute {
    let mut value = rtcp.port().to_string();
    if rtp.ip() != rtcp.ip() {
        let kind = address_type(rtcp.ip());
        value.push_str(&format!(" IN {kind} {}", rtcp.ip()));
    }
    attribute("rtcp", Some(value))
}

/// Say on `media`, an answer to a far end without ICE, where RTCP comes, unless that is the port
/// after RTP's: what it expects.
fn add_rtcp(media: &mut Media, ours: &IceDescription, at: Option<IpAddr>) {
    if let (Some(rtp), Some(rtcp)) = (named(ours, 1, at), named(ours, 2, at))
        && (rtcp.ip() != rtp.ip() || Some(rtcp.port()) != rtp.port().checked_add(1))
    {
        media.attributes.push(rtcp_line(rtp, rtcp));
    }
}

/// Put `ours` on `media`, a line of ours that is somewhere else now, for what it said of ICE and of
/// RTCP before. The far end is `at` this address.
pub(crate) fn move_to(media: &mut Media, ours: Option<&IceDescription>, at: Option<IpAddr>) {
    let had = |name| media.attributes.iter().any(|a| a.name == name);
    let (with_ice, own_port) = (had("ice-ufrag"), had("rtcp"));
    let muxed = crate::crypto::has_mux(media);
    media.attributes.retain(|a| {
        let name = a.name.as_str();
        name != "rtcp" && name != CHOSEN_REMOTE && !ATTRIBUTES.contains(&name)
    });
    match ours {
        Some(ours) if with_ice => add(media, ours, !own_port, at, false),
        Some(ours) if !muxed => add_rtcp(media, ours, at),
        _ => {}
    }
}

/// `offer` as if the far end had ICE only for the lines that `keeps` names.
pub fn without_ice(
    offer: &SessionDescription,
    keeps: impl Fn(&Media) -> bool,
) -> SessionDescription {
    let of_ice =
        |a: &Attribute| a.name.starts_with("ice-") || ATTRIBUTES.contains(&a.name.as_str());
    let mut offer = offer.clone();
    // What is said for all lines goes to those that keep it.
    let all = std::mem::take(&mut offer.attributes);
    let (for_all, others): (Vec<_>, Vec<_>) = all.into_iter().partition(of_ice);
    offer.attributes = others;
    for media in &mut offer.media {
        if keeps(media) {
            let own = |all: &Attribute| media.attributes.iter().any(|a| a.name == all.name);
            let missing: Vec<_> = for_all.iter().filter(|a| !own(a)).cloned().collect();
            media.attributes.extend(missing);
        } else {
            media.attributes.retain(|a| !of_ice(a));
        }
    }
    offer
}

/// Say of ICE on `line`, our answer to `media` of `offer`, what is due. The far end's part, when
/// both sides use it.
pub(crate) fn answer(
    offer: &SessionDescription,
    media: &Media,
    line: &mut Media,
    ours: &IceDescription,
) -> Option<IceDescription> {
    let muxed = crate::crypto::has_mux(media);
    let at = remote_of(offer, media).ok().map(|remote| remote.ip());
    let theirs = of(offer, media, muxed);
    if let FarIce::Usable(theirs) = theirs {
        add(line, ours, muxed, at, false);
        return Some(theirs);
    }
    if !crate::crypto::has_mux(line) {
        add_rtcp(line, ours, at);
    }
    if let FarIce::Rewritten = theirs {
        add_mismatch(line);
    }
    None
}

/// The far end's part in `media` of its `answer` to `offered`, when both sides use ICE.
pub(crate) fn accept(
    offered: &Media,
    answer: &SessionDescription,
    media: &Media,
    muxed: bool,
) -> Option<IceDescription> {
    let ours = offered.attributes.iter().any(|a| a.name == "ice-ufrag");
    match of(answer, media, muxed) {
        FarIce::Usable(theirs) if ours => Some(theirs),
        _ => None,
    }
}

/// Say on `media`, our answer, that the offer's ICE could not be used (section 4.2.5).
fn add_mismatch(media: &mut Media) {
    media.attributes.push(attribute(MISMATCH, None));
}

/// Only an answer says that.
pub(crate) fn remove_mismatch(media: &mut Media) {
    media.attributes.retain(|a| a.name != MISMATCH);
}

/// Take ICE from `media`, a line of ours. The port of RTCP stays when the far end has to be told:
/// it is not `muxed`, and not on the port after RTP's.
pub(crate) fn remove(media: &mut Media, muxed: bool) {
    let next = media.port.checked_add(1).map(|port| port.to_string());
    media.attributes.retain(|a| match a.name.as_str() {
        "rtcp" => !muxed && a.value != next,
        name => !ATTRIBUTES.contains(&name),
    });
}

/// Take the port of its own that RTCP was offered from `media`, a line of ours.
pub(crate) fn remove_rtcp(media: &mut Media) {
    media.attributes.retain(|a| match a.name.as_str() {
        "rtcp" => false,
        "candidate" => a
            .value
            .as_deref()
            .and_then(IceCandidate::parse)
            .is_none_or(|c| c.component == 1),
        _ => true,
    });
}

/// What `media`, a line of the far end, says of ICE. `muxed`: RTCP has the port of RTP.
fn of(session: &SessionDescription, media: &Media, muxed: bool) -> FarIce {
    let one = |name| attributes_for(session, media, name).next();
    let (Some(ufrag), Some(password)) = (one("ice-ufrag"), one("ice-pwd")) else {
        return FarIce::None;
    };
    let given_up = media.attributes.iter().any(|a| a.name == MISMATCH);
    if given_up || !is_ice_text(ufrag, 4..=256) || !is_ice_text(password, 22..=256) {
        return FarIce::None;
    }
    let candidates: Vec<IceCandidate> = media
        .attributes
        .iter()
        .filter(|a| a.name == "candidate")
        .filter_map(|a| IceCandidate::parse(a.value.as_deref()?))
        .filter(|c| c.component == 1 || !muxed)
        .collect();
    let listed = |component, address: SocketAddr| {
        (address.ip().is_unspecified() && address.port() == 9)
            || candidates
                .iter()
                .any(|c| c.component == component && c.address == address)
    };
    let connection = session.connection_of(media).and_then(Connection::ip);
    let mut intact = connection.is_none_or(|ip| listed(1, SocketAddr::new(ip, media.port)));
    if !muxed {
        let rtcp = media.attributes.iter().find(|a| a.name == "rtcp");
        let named = rtcp.and_then(|a| rtcp_address(a.value.as_deref()?, connection));
        let default = named.or_else(|| {
            candidates
                .iter()
                .any(|c| c.component == 2)
                .then(|| Some(SocketAddr::new(connection?, media.port.checked_add(1)?)))
                .flatten()
        });
        intact &= default.is_none_or(|address| listed(2, address));
    }
    if candidates.is_empty() || !intact {
        return FarIce::Rewritten;
    }
    FarIce::Usable(IceDescription {
        ufrag: ufrag.to_string(),
        password: password.to_string(),
        candidates,
        lite: session.attributes.iter().any(|a| a.name == "ice-lite"),
    })
}

/// `a=rtcp:<port> [IN IP4 <address>]` (RFC 3605); without an address, that of the line.
fn rtcp_address(value: &str, connection: Option<IpAddr>) -> Option<SocketAddr> {
    let mut words = value.split_ascii_whitespace();
    let port = words.next()?.parse().ok()?;
    let ip = match words.nth(2) {
        Some(address) => address.parse().ok(),
        None => connection,
    };
    Some(SocketAddr::new(ip?, port))
}

/// `ice-char`s only, as many as `length` allows.
fn is_ice_text(text: &str, length: std::ops::RangeInclusive<usize>) -> bool {
    length.contains(&text.len())
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'+' || b == b'/')
}

fn attribute(name: &str, value: Option<String>) -> Attribute {
    Attribute {
        name: name.to_string(),
        value,
    }
}
