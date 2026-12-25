//! Audio offer/answer (RFC 3264) for one G.711 stream.

use crate::crypto::{
    AgreedKeys, KeyLines, LocalKey, accept_keys, answer_keys, asks_for_encryption, has_mux,
    offer_setup,
};
use crate::ice::{self, FarIce, IceDescription};
use crate::session::{
    Attribute, Connection, Direction, Media, MediaKind, Origin, SessionDescription, address_type,
};
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};

/// The RTP profiles we speak, without a feedback profile: plain RTP, and SRTP (RFC 3711) with keys
/// from the description or from DTLS (RFC 5764).
pub(crate) const PROFILE: &str = "RTP/AVP";
pub(crate) const SECURE_PROFILE: &str = "RTP/SAVP";
pub(crate) const DTLS_PROFILE: &str = "UDP/TLS/RTP/SAVP";
const CLOCK_RATE: u32 = 8000;
/// The payload type we offer RFC 4733 events on.
pub(crate) const OFFERED_EVENT_PAYLOAD_TYPE: u8 = 101;
/// The encoding name of RFC 4733 events in `rtpmap`.
const EVENT_ENCODING: &str = "telephone-event";
/// The events we can receive: the digits 0-9, `*`, `#` and A-D.
const EVENT_RANGE: &str = "0-15";

/// The audio formats we can send and receive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioFormat {
    /// G.711 µ-law.
    Pcmu,
    /// G.711 A-law.
    Pcma,
}

impl AudioFormat {
    /// The static RTP payload type (RFC 3551).
    pub fn payload_type(self) -> u8 {
        match self {
            AudioFormat::Pcmu => 0,
            AudioFormat::Pcma => 8,
        }
    }

    /// The encoding name used in `rtpmap`.
    pub fn name(self) -> &'static str {
        match self {
            AudioFormat::Pcmu => "PCMU",
            AudioFormat::Pcma => "PCMA",
        }
    }
}

/// Our side of the audio stream: where we receive, and what we support in order of preference.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalAudio {
    pub address: IpAddr,
    pub port: u16,
    pub session_id: u64,
    pub formats: Vec<AudioFormat>,
    /// The key we encrypt this stream with (SDES, RFC 4568). With one that is not optional, the
    /// stream is SRTP or nothing: it is offered as `RTP/SAVP`. With an optional one it is
    /// offered as `RTP/AVP` with the key, which RFC 4568 does not define but others do too, and
    /// is plain RTP when the far end has no key for it. Keys are taken on either profile. DTLS is
    /// the same, with `UDP/TLS/RTP/SAVP` and a fingerprint.
    pub crypto: Option<LocalKey>,
    /// Our side of ICE: offered, and taken when the far end has it. Not yet with DTLS or video:
    /// a call that has one of them goes without. A server-reflexive candidate in it is where we
    /// receive for a far end without ICE too, instead of `address` and `port`.
    pub ice: Option<IceDescription>,
}

/// The agreed stream, from our side.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Negotiated {
    pub format: AudioFormat,
    /// The payload type number both sides use for `format`.
    pub payload_type: u8,
    /// Where the peer receives RTP.
    pub remote: SocketAddr,
    /// `SendOnly` means we send and do not expect to receive.
    pub direction: Direction,
    /// The payload type that carries RFC 4733 `telephone-event` at 8 kHz, if both sides
    /// agreed on one.
    pub event_payload_type: Option<u8>,
    /// The keys of an encrypted stream; `None` means plain RTP was agreed.
    pub crypto: Option<AgreedKeys>,
    /// RTCP goes over the port of RTP too (RFC 5761), as it always does with DTLS.
    pub rtcp_mux: bool,
    /// The far end's side of ICE; `None` means the stream goes to `remote`.
    pub ice: Option<IceDescription>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum NegotiateError {
    #[error("no usable audio stream")]
    NoAudioStream,
    #[error("no common audio format")]
    NoCommonFormat,
    #[error("the audio stream was rejected")]
    StreamRejected,
    #[error("no usable SRTP key")]
    NoUsableKey,
    #[error("the audio address is not a usable IP address")]
    UnusableAddress,
}

/// Our offer: one audio stream listing `local.formats`.
pub fn audio_offer(local: &LocalAudio) -> SessionDescription {
    let formats: Vec<(u8, AudioFormat)> = local
        .formats
        .iter()
        .map(|f| (f.payload_type(), *f))
        .collect();
    let dtls = local.crypto.as_ref().and_then(|c| c.dtls);
    let ice = local.ice.as_ref();
    let ice = ice.filter(|_| !dtls.is_some_and(|dtls| dtls.offered));
    let ours = ours_at(local, ice);
    let mut line = audio_line(
        ours.port(),
        &formats,
        Some(OFFERED_EVENT_PAYLOAD_TYPE),
        Direction::SendRecv,
        offered_profile(local),
        local
            .crypto
            .as_ref()
            .map(|c| KeyLines::offered(&c.key, c.dtls.as_ref()))
            .as_ref(),
    );
    if let Some(ice) = ice {
        ice::add(&mut line, ice, true, true);
    }
    describe(local, ours.ip(), vec![line])
}

/// Answer `offer`: take its first audio stream that shares a format with us, in the offerer's
/// order of preference, and decline every other media line with port 0.
pub fn answer_audio(
    offer: &SessionDescription,
    local: &LocalAudio,
) -> Result<(SessionDescription, Negotiated), NegotiateError> {
    answer_audio_at(offer, local, Direction::SendRecv)
}

/// [`answer_audio`] limited by our own direction `local_direction` (RFC 3264 section 6.1):
/// with `SendOnly` we hold, so an offered `sendrecv` is answered `sendonly`, and an offered
/// `sendonly` `inactive`. `last_sent` is the last description we sent in this session, offer
/// or answer: the answer keeps its session id, and has its session version when it repeats it
/// and one above otherwise (section 8). Without `last_sent` the version is the session id.
pub fn answer_audio_limited(
    offer: &SessionDescription,
    local: &LocalAudio,
    local_direction: Direction,
    last_sent: Option<&SessionDescription>,
) -> Result<(SessionDescription, Negotiated), NegotiateError> {
    let (mut answer, negotiated) = answer_audio_at(offer, local, local_direction)?;
    set_version(&mut answer, last_sent);
    Ok((answer, negotiated))
}

/// The direction of our answer line: what we want (`wanted`), cut down to what the offered
/// direction, the offerer's view, allows (RFC 3264 section 6.1).
pub(crate) fn answer_direction(offered: Direction, wanted: Direction) -> Direction {
    let they_send = matches!(offered, Direction::SendRecv | Direction::SendOnly);
    let they_receive = matches!(offered, Direction::SendRecv | Direction::RecvOnly);
    let we_send = they_receive && matches!(wanted, Direction::SendRecv | Direction::SendOnly);
    let we_receive = they_send && matches!(wanted, Direction::SendRecv | Direction::RecvOnly);
    match (we_send, we_receive) {
        (true, true) => Direction::SendRecv,
        (true, false) => Direction::SendOnly,
        (false, true) => Direction::RecvOnly,
        (false, false) => Direction::Inactive,
    }
}

/// Give `answer` its session id and version: those of `last_sent` when `answer` repeats it,
/// the version above when it differs. Without `last_sent` `describe`'s version stays.
pub(crate) fn set_version(answer: &mut SessionDescription, last_sent: Option<&SessionDescription>) {
    let Some(last) = last_sent else { return };
    answer.origin.session_id = last.origin.session_id;
    answer.origin.session_version = last.origin.session_version;
    if answer != last {
        answer.origin.session_version = last.origin.session_version.saturating_add(1);
    }
}

/// [`answer_audio`], shared with the video answer, which fills in the declined lines.
pub(crate) fn answer_audio_at(
    offer: &SessionDescription,
    local: &LocalAudio,
    local_direction: Direction,
) -> Result<(SessionDescription, Negotiated), NegotiateError> {
    let usable: Vec<(usize, &Media)> = offer
        .media
        .iter()
        .enumerate()
        .filter(|(_, m)| is_usable_audio(offer, m, local.crypto.as_ref()))
        .collect();
    if usable.is_empty() {
        return Err(NegotiateError::NoAudioStream);
    }
    let mut common = usable
        .iter()
        .filter_map(|(i, m)| {
            let (pt, format) = formats_of(m).find(|(_, f)| local.formats.contains(f))?;
            Some((*i, *m, pt, format))
        })
        .peekable();
    if common.peek().is_none() {
        return Err(NegotiateError::NoCommonFormat);
    }
    let ours = local.crypto.as_ref().map(LocalKey::ours);
    // The first line there is a key for, else the first that may be plain.
    let (index, media, payload_type, format, keys) = common
        .filter_map(|(i, m, pt, format)| {
            let keys = answer_keys(offer, m, ours)?;
            Some((i, m, pt, format, keys))
        })
        .min_by_key(|(.., keys)| keys.is_none())
        .ok_or(NegotiateError::NoUsableKey)?;
    let (line, crypto) = keys.unzip();
    let remote = remote_of(offer, media)?;
    let direction = answer_direction(offer.direction(media), local_direction);
    let event_payload_type = event_payload_type_of(media);
    let ours = local.ice.as_ref();
    let ours = ours.filter(|_| !matches!(crypto, Some(AgreedKeys::Dtls(_))));
    let named = ours_at(local, ours);

    let mut answered: Vec<Media> = offer
        .media
        .iter()
        .enumerate()
        .map(|(i, m)| {
            if i == index {
                audio_line(
                    named.port(),
                    &[(payload_type, format)],
                    event_payload_type,
                    direction,
                    &media.protocol,
                    line.as_ref(),
                )
            } else {
                // RFC 3264 section 6: a declined stream keeps its place, with port 0.
                Media {
                    kind: m.kind.clone(),
                    port: 0,
                    protocol: m.protocol.clone(),
                    formats: m.formats.clone(),
                    connection: None,
                    attributes: Vec::new(),
                }
            }
        })
        .collect();
    let line = &mut answered[index];
    let ice = ours.and_then(|ours| {
        let muxed = has_mux(media);
        let theirs = ice::of(offer, media, muxed);
        if let FarIce::Usable(theirs) = theirs {
            ice::add(line, ours, muxed, false);
            return Some(theirs);
        }
        if !has_mux(line) {
            ice::add_rtcp(line, ours);
        }
        if let FarIce::Rewritten = theirs {
            ice::add_mismatch(line);
        }
        None
    });
    let rtcp_mux = has_mux(line);
    Ok((
        describe(local, named.ip(), answered),
        Negotiated {
            format,
            payload_type,
            remote,
            direction,
            event_payload_type,
            crypto,
            rtcp_mux,
            ice,
        },
    ))
}

/// Read the answer to an offer made with [`audio_offer`].
pub fn accept_answer(
    offer: &SessionDescription,
    answer: &SessionDescription,
) -> Result<Negotiated, NegotiateError> {
    // The answer has one media line for each of the offer's, in the same order.
    let (index, offered) = offer
        .media
        .iter()
        .enumerate()
        .find(|(_, m)| is_live_audio(m))
        .ok_or(NegotiateError::NoAudioStream)?;
    let media = answer
        .media
        .get(index)
        .filter(|m| m.kind == MediaKind::Audio)
        .ok_or(NegotiateError::NoAudioStream)?;
    if media.port == 0 {
        return Err(NegotiateError::StreamRejected);
    }
    // The answer keeps the offer's profile (RFC 3264 section 6): SRTP is not plain RTP, and
    // an encrypted offer takes no plain answer.
    if media.protocol != offered.protocol {
        return Err(NegotiateError::NoAudioStream);
    }
    let crypto = accept_keys(offered, answer, media).ok_or(NegotiateError::NoUsableKey)?;
    let rtcp_mux = has_mux(offered) && has_mux(media);
    let ice = match ice::of(answer, media, rtcp_mux) {
        FarIce::Usable(theirs) if offered.attributes.iter().any(|a| a.name == "ice-ufrag") => {
            Some(theirs)
        }
        _ => None,
    };
    // Events count only on a payload type the offer listed as events.
    let event_payload_type = event_payload_type_of(media)
        .filter(|pt| event_payload_types(offered).any(|offered_pt| offered_pt == *pt));
    let offered: Vec<AudioFormat> = formats_of(offered).map(|(_, f)| f).collect();
    let (payload_type, format) = formats_of(media)
        .find(|(_, f)| offered.contains(f))
        .ok_or(NegotiateError::NoCommonFormat)?;
    Ok(Negotiated {
        format,
        payload_type,
        remote: remote_of(answer, media)?,
        direction: answer.direction(media).reversed(),
        event_payload_type,
        crypto,
        rtcp_mux,
        ice,
    })
}

/// An audio line that may be plain when `key`, ours, is none or optional, and may be encrypted
/// when there is one.
fn is_usable_audio(session: &SessionDescription, media: &Media, key: Option<&LocalKey>) -> bool {
    let plain_will_do = key.is_none_or(|key| key.optional) && media.protocol == PROFILE;
    let encrypted = key.is_some_and(|key| asks_for_encryption(session, media, key.dtls.is_some()));
    media.kind == MediaKind::Audio && media.port != 0 && (plain_will_do || encrypted)
}

pub(crate) fn is_known_profile(media: &Media) -> bool {
    [PROFILE, SECURE_PROFILE, DTLS_PROFILE].contains(&media.protocol.as_str())
}

/// The audio line of an offer of ours, plain or encrypted.
pub(crate) fn is_live_audio(media: &Media) -> bool {
    media.kind == MediaKind::Audio && media.port != 0 && is_known_profile(media)
}

/// The profile of every line of our offer.
pub(crate) fn offered_profile(local: &LocalAudio) -> &'static str {
    match &local.crypto {
        Some(key) if !key.optional => match &key.dtls {
            Some(dtls) if dtls.offered => DTLS_PROFILE,
            _ => SECURE_PROFILE,
        },
        _ => PROFILE,
    }
}

/// The formats of `media` that are G.711 at 8 kHz, with their payload type, in listed order.
fn formats_of(media: &Media) -> impl Iterator<Item = (u8, AudioFormat)> + '_ {
    // The rtpmap lines are read once: a description may carry thousands of formats and
    // of rtpmap lines, and reading every line again for each format is quadratic. As in
    // `Media::rtpmap`, the first line for a payload type counts, and 0 and 8 without one
    // have their static meaning.
    let mut mapped: HashMap<u8, Option<AudioFormat>> = HashMap::new();
    for map in media.rtpmaps() {
        mapped.entry(map.payload_type).or_insert_with(|| {
            [AudioFormat::Pcmu, AudioFormat::Pcma]
                .into_iter()
                .find(|a| map.encoding.eq_ignore_ascii_case(a.name()))
                .filter(|_| map.clock_rate == CLOCK_RATE)
        });
    }
    media.formats.iter().filter_map(move |f| {
        let payload_type: u8 = f.parse().ok()?;
        let format = match mapped.get(&payload_type) {
            Some(format) => (*format)?,
            None => match payload_type {
                0 => AudioFormat::Pcmu,
                8 => AudioFormat::Pcma,
                _ => return None,
            },
        };
        Some((payload_type, format))
    })
}

/// The payload types of `media` that are `telephone-event` at 8 kHz, in listed order.
///
/// The `fmtp` event range is not read: we send the digits 0-15 and a far end that lists
/// fewer or more (Asterisk lists 0-16) still takes them.
fn event_payload_types(media: &Media) -> impl Iterator<Item = u8> + '_ {
    // Read once, as in `formats_of`: the first rtpmap line for a payload type counts.
    let mut mapped: HashMap<u8, bool> = HashMap::new();
    for map in media.rtpmaps() {
        mapped.entry(map.payload_type).or_insert_with(|| {
            map.encoding.eq_ignore_ascii_case(EVENT_ENCODING) && map.clock_rate == CLOCK_RATE
        });
    }
    media.formats.iter().filter_map(move |f| {
        f.parse::<u8>()
            .ok()
            .filter(|pt| mapped.get(pt) == Some(&true))
    })
}

fn event_payload_type_of(media: &Media) -> Option<u8> {
    event_payload_types(media).next()
}

pub(crate) fn remote_of(
    session: &SessionDescription,
    media: &Media,
) -> Result<SocketAddr, NegotiateError> {
    session
        .connection_of(media)
        .and_then(Connection::ip)
        .map(|ip| SocketAddr::new(ip, media.port))
        .ok_or(NegotiateError::UnusableAddress)
}

/// An audio line listing `formats`, then the events format on `event_payload_type` if any, and
/// `keys` if the stream is or may be encrypted.
pub(crate) fn audio_line(
    port: u16,
    formats: &[(u8, AudioFormat)],
    event_payload_type: Option<u8>,
    direction: Direction,
    profile: &str,
    keys: Option<&KeyLines>,
) -> Media {
    let attribute = |name: &str, value: Option<String>| Attribute {
        name: name.to_string(),
        value,
    };
    let mut attributes: Vec<Attribute> = formats
        .iter()
        .map(|(pt, f)| attribute("rtpmap", Some(format!("{pt} {}/{CLOCK_RATE}", f.name()))))
        .collect();
    let mut listed: Vec<String> = formats.iter().map(|(pt, _)| pt.to_string()).collect();
    if let Some(pt) = event_payload_type {
        listed.push(pt.to_string());
        attributes.push(attribute(
            "rtpmap",
            Some(format!("{pt} {EVENT_ENCODING}/{CLOCK_RATE}")),
        ));
        attributes.push(attribute("fmtp", Some(format!("{pt} {EVENT_RANGE}"))));
    }
    attributes.push(attribute("ptime", Some("20".to_string())));
    attributes.extend(keys.map(KeyLines::attributes).unwrap_or_default());
    attributes.push(attribute(direction.as_str(), None));
    Media {
        kind: MediaKind::Audio,
        port,
        protocol: profile.to_string(),
        formats: listed,
        connection: None,
        attributes,
    }
}

/// Where we say that we receive: the public address among the candidates of `ice`, if there is one.
fn ours_at(local: &LocalAudio, ice: Option<&IceDescription>) -> SocketAddr {
    ice.and_then(|ice| ice::named(ice, 1))
        .unwrap_or_else(|| SocketAddr::new(local.address, local.port))
}

/// The session of `local` with these lines, which receive at `address`.
pub(crate) fn describe(
    local: &LocalAudio,
    address: IpAddr,
    media: Vec<Media>,
) -> SessionDescription {
    SessionDescription {
        origin: Origin {
            username: "wisesip".to_string(),
            session_id: local.session_id,
            session_version: local.session_id,
            address_type: address_type(local.address).to_string(),
            address: local.address.to_string(),
        },
        session_name: "-".to_string(),
        connection: Some(Connection::new(address)),
        timing: (0, 0),
        attributes: Vec::new(),
        media,
    }
}

/// A re-offer for the session `previous`, the last description we sent (RFC 3264 section 8).
///
/// Every media line stays, in its place, with its port, formats and attributes (the events
/// format included); a declined line (port 0) stays declined. Every accepted line carries
/// `direction`: `SendOnly` puts the stream on hold (section 8.4) and `SendRecv` resumes it.
/// The session id is kept. The session version is `version`, or one above `previous`'s.
pub fn reoffer(
    previous: &SessionDescription,
    direction: Direction,
    version: Option<u64>,
) -> SessionDescription {
    let mut offer = previous.clone();
    offer.origin.session_version =
        version.unwrap_or_else(|| previous.origin.session_version.saturating_add(1));
    for media in offer.media.iter_mut().filter(|m| m.port != 0) {
        set_direction(media, direction);
    }
    as_offer(&mut offer);
    offer
}

/// Make `description`, one that we sent, fit to be sent as an offer: only an answer names the
/// role that we have in the DTLS handshake, or gives up on ICE.
pub fn as_offer(description: &mut SessionDescription) {
    for media in &mut description.media {
        offer_setup(media);
        ice::remove_mismatch(media);
    }
}

fn is_direction(attribute: &Attribute) -> bool {
    attribute.value.is_none()
        && matches!(
            attribute.name.as_str(),
            "sendrecv" | "sendonly" | "recvonly" | "inactive"
        )
}

/// Make `direction` the only direction attribute of `media`, last in its attributes.
fn set_direction(media: &mut Media, direction: Direction) {
    media.attributes.retain(|a| !is_direction(a));
    media.attributes.push(Attribute {
        name: direction.as_str().to_string(),
        value: None,
    });
}
