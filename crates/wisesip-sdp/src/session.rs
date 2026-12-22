//! The session description model, its parser and its serializer (RFC 4566).
//!
//! Only what offer/answer needs is kept: origin, session name, connection, timing, attributes
//! and media lines. Other line types (`i=`, `u=`, `e=`, `b=`, ...) are read and dropped.

use std::net::IpAddr;

/// Largest description accepted, in bytes.
const MAX_BYTES: usize = 64 * 1024;
/// Most media lines accepted in one description.
const MAX_MEDIA: usize = 32;
/// Most attribute lines accepted in one description.
const MAX_ATTRIBUTES: usize = 1024;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SdpError {
    #[error("the description is larger than {MAX_BYTES} bytes")]
    TooLarge,
    #[error("the description is not UTF-8")]
    NotUtf8,
    #[error("line {0} is not `<type>=<value>`")]
    MalformedLine(usize),
    #[error("the description does not start with `v=0`")]
    BadVersion,
    #[error("missing `{0}=` line")]
    Missing(char),
    #[error("line {line}: malformed `{kind}=` value")]
    Malformed { line: usize, kind: char },
    #[error("more than {MAX_MEDIA} media lines")]
    TooManyMedia,
    #[error("more than {MAX_ATTRIBUTES} attribute lines")]
    TooManyAttributes,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionDescription {
    pub origin: Origin,
    pub session_name: String,
    pub connection: Option<Connection>,
    /// Start and stop time of the first `t=` line; `(0, 0)` is an unbounded session.
    pub timing: (u64, u64),
    pub attributes: Vec<Attribute>,
    pub media: Vec<Media>,
}

/// The `o=` line. `address` is kept as written: it may be a host name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Origin {
    pub username: String,
    pub session_id: u64,
    pub session_version: u64,
    /// `IP4` or `IP6`.
    pub address_type: String,
    pub address: String,
}

/// A `c=` line. `address` is kept as written: a host name, or a multicast address with a TTL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Connection {
    /// `IP4` or `IP6`.
    pub address_type: String,
    pub address: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Media {
    pub kind: MediaKind,
    pub port: u16,
    /// For example `RTP/AVP`.
    pub protocol: String,
    /// Payload types for RTP, in order of preference.
    pub formats: Vec<String>,
    pub connection: Option<Connection>,
    pub attributes: Vec<Attribute>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MediaKind {
    Audio,
    Video,
    Other(String),
}

/// An `a=` line: `a=<name>` or `a=<name>:<value>`. `Debug` hides the value of `a=crypto`, which
/// holds an SRTP key.
#[derive(Clone, PartialEq, Eq)]
pub struct Attribute {
    pub name: String,
    pub value: Option<String>,
}

impl std::fmt::Debug for Attribute {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let hidden = Some("<hidden>".to_string());
        let secret = self.name.eq_ignore_ascii_case("crypto") && self.value.is_some();
        f.debug_struct("Attribute")
            .field("name", &self.name)
            .field("value", if secret { &hidden } else { &self.value })
            .finish()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    SendRecv,
    SendOnly,
    RecvOnly,
    Inactive,
}

/// What a payload type means: `a=rtpmap:<payload type> <encoding>/<clock rate>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RtpMap {
    pub payload_type: u8,
    pub encoding: String,
    pub clock_rate: u32,
}

impl Connection {
    pub fn new(address: IpAddr) -> Connection {
        Connection {
            address_type: address_type(address).to_string(),
            address: address.to_string(),
        }
    }

    /// The address when it is a plain IP address of the stated family.
    pub fn ip(&self) -> Option<IpAddr> {
        let ip: IpAddr = self.address.parse().ok()?;
        (address_type(ip) == self.address_type).then_some(ip)
    }
}

pub(crate) fn address_type(ip: IpAddr) -> &'static str {
    if ip.is_ipv4() { "IP4" } else { "IP6" }
}

impl Direction {
    fn from_attribute(name: &str) -> Option<Direction> {
        match name {
            "sendrecv" => Some(Direction::SendRecv),
            "sendonly" => Some(Direction::SendOnly),
            "recvonly" => Some(Direction::RecvOnly),
            "inactive" => Some(Direction::Inactive),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Direction::SendRecv => "sendrecv",
            Direction::SendOnly => "sendonly",
            Direction::RecvOnly => "recvonly",
            Direction::Inactive => "inactive",
        }
    }

    /// The same stream seen from the other end.
    pub fn reversed(self) -> Direction {
        match self {
            Direction::SendOnly => Direction::RecvOnly,
            Direction::RecvOnly => Direction::SendOnly,
            other => other,
        }
    }
}

fn direction_in(attributes: &[Attribute]) -> Option<Direction> {
    attributes
        .iter()
        .find_map(|a| Direction::from_attribute(&a.name))
}

impl Media {
    /// The direction this media line states itself; `None` when it has no direction attribute.
    pub fn own_direction(&self) -> Option<Direction> {
        direction_in(&self.attributes)
    }

    /// What `payload_type` means on this media line: its `rtpmap` attribute, or the static
    /// assignment for 0 (PCMU) and 8 (PCMA).
    pub fn rtpmap(&self, payload_type: u8) -> Option<RtpMap> {
        let mapped = self.rtpmaps().find(|r| r.payload_type == payload_type);
        mapped.or(match payload_type {
            0 => Some(("PCMU", 8000)),
            8 => Some(("PCMA", 8000)),
            _ => None,
        }
        .map(|(encoding, clock_rate)| RtpMap {
            payload_type,
            encoding: encoding.to_string(),
            clock_rate,
        }))
    }

    /// Every well-formed `rtpmap` attribute of this media line, in order.
    pub fn rtpmaps(&self) -> impl Iterator<Item = RtpMap> + '_ {
        self.attributes
            .iter()
            .filter(|a| a.name == "rtpmap")
            .filter_map(|a| parse_rtpmap(a.value.as_deref()?))
    }
}

fn parse_rtpmap(value: &str) -> Option<RtpMap> {
    let (pt, rest) = value.split_once(' ')?;
    let mut parts = rest.trim().split('/');
    let encoding = parts.next().filter(|e| !e.is_empty())?;
    Some(RtpMap {
        payload_type: pt.parse().ok()?,
        encoding: encoding.to_string(),
        clock_rate: parts.next()?.parse().ok()?,
    })
}

impl SessionDescription {
    /// The direction of `media`: its own attribute, else the session's, else `sendrecv`.
    pub fn direction(&self, media: &Media) -> Direction {
        media
            .own_direction()
            .or(direction_in(&self.attributes))
            .unwrap_or(Direction::SendRecv)
    }

    /// The connection address that applies to `media`: its own `c=` line, else the session's.
    pub fn connection_of<'a>(&'a self, media: &'a Media) -> Option<&'a Connection> {
        media.connection.as_ref().or(self.connection.as_ref())
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = String::new();
        let mut line = |kind: char, value: &str| {
            out.push(kind);
            out.push('=');
            out.push_str(value);
            out.push_str("\r\n");
        };
        let o = &self.origin;
        line('v', "0");
        line(
            'o',
            &format!(
                "{} {} {} IN {} {}",
                o.username, o.session_id, o.session_version, o.address_type, o.address
            ),
        );
        line('s', &self.session_name);
        let connection = |c: &Connection| format!("IN {} {}", c.address_type, c.address);
        let attribute = |a: &Attribute| match &a.value {
            Some(v) => format!("{}:{v}", a.name),
            None => a.name.clone(),
        };
        if let Some(c) = &self.connection {
            line('c', &connection(c));
        }
        line('t', &format!("{} {}", self.timing.0, self.timing.1));
        for a in &self.attributes {
            line('a', &attribute(a));
        }
        for m in &self.media {
            let kind = match &m.kind {
                MediaKind::Audio => "audio",
                MediaKind::Video => "video",
                MediaKind::Other(s) => s,
            };
            line(
                'm',
                &format!("{kind} {} {} {}", m.port, m.protocol, m.formats.join(" ")),
            );
            if let Some(c) = &m.connection {
                line('c', &connection(c));
            }
            for a in &m.attributes {
                line('a', &attribute(a));
            }
        }
        out.into_bytes()
    }
}

/// Parse a session description. Lines end with CRLF or a bare LF.
pub fn parse(bytes: &[u8]) -> Result<SessionDescription, SdpError> {
    if bytes.len() > MAX_BYTES {
        return Err(SdpError::TooLarge);
    }
    let text = std::str::from_utf8(bytes).map_err(|_| SdpError::NotUtf8)?;
    let mut origin = None;
    let mut session_name = None;
    let mut connection = None;
    let mut timing = None;
    let mut attributes = Vec::new();
    let mut media: Vec<Media> = Vec::new();
    let mut attribute_count = 0usize;

    for (index, raw) in text.split('\n').enumerate() {
        let number = index + 1;
        let line = raw.strip_suffix('\r').unwrap_or(raw);
        if line.is_empty() {
            continue;
        }
        let mut chars = line.chars();
        let (Some(kind), Some('=')) = (chars.next(), chars.next()) else {
            return Err(SdpError::MalformedLine(number));
        };
        let value = chars.as_str();
        if value.contains(['\r', '\0']) {
            return Err(SdpError::MalformedLine(number));
        }
        let malformed = SdpError::Malformed { line: number, kind };
        if number == 1 {
            if kind != 'v' || value != "0" {
                return Err(SdpError::BadVersion);
            }
            continue;
        }
        match kind {
            'v' => return Err(malformed),
            'o' => origin = Some(parse_origin(value).ok_or(malformed)?),
            's' if media.is_empty() => session_name = Some(value.to_string()),
            'c' => {
                let c = parse_connection(value).ok_or(malformed)?;
                match media.last_mut() {
                    Some(m) => m.connection = Some(c),
                    None => connection = Some(c),
                }
            }
            't' if timing.is_none() => timing = Some(parse_timing(value).ok_or(malformed)?),
            'a' => {
                attribute_count += 1;
                if attribute_count > MAX_ATTRIBUTES {
                    return Err(SdpError::TooManyAttributes);
                }
                let a = parse_attribute(value).ok_or(malformed)?;
                match media.last_mut() {
                    Some(m) => m.attributes.push(a),
                    None => attributes.push(a),
                }
            }
            'm' => {
                if media.len() == MAX_MEDIA {
                    return Err(SdpError::TooManyMedia);
                }
                media.push(parse_media(value).ok_or(malformed)?);
            }
            // i=, u=, e=, p=, b=, z=, k=, r= and further t= lines carry nothing we use.
            _ => {}
        }
    }
    if text.is_empty() {
        return Err(SdpError::BadVersion);
    }
    Ok(SessionDescription {
        origin: origin.ok_or(SdpError::Missing('o'))?,
        session_name: session_name.ok_or(SdpError::Missing('s'))?,
        connection,
        timing: timing.unwrap_or((0, 0)),
        attributes,
        media,
    })
}

fn is_address_type(s: &str) -> bool {
    matches!(s, "IP4" | "IP6")
}

/// A value that can sit between spaces on a line: not empty, no whitespace.
fn is_word(s: &str) -> bool {
    !s.is_empty() && !s.contains(char::is_whitespace)
}

fn parse_origin(value: &str) -> Option<Origin> {
    let parts: Vec<&str> = value.split(' ').collect();
    let [username, id, version, "IN", address_type, address] = parts.as_slice() else {
        return None;
    };
    (is_word(username) && is_address_type(address_type) && is_word(address)).then_some(())?;
    Some(Origin {
        username: username.to_string(),
        session_id: id.parse().ok()?,
        session_version: version.parse().ok()?,
        address_type: address_type.to_string(),
        address: address.to_string(),
    })
}

fn parse_connection(value: &str) -> Option<Connection> {
    let parts: Vec<&str> = value.split(' ').collect();
    let ["IN", address_type, address] = parts.as_slice() else {
        return None;
    };
    (is_address_type(address_type) && is_word(address)).then_some(())?;
    Some(Connection {
        address_type: address_type.to_string(),
        address: address.to_string(),
    })
}

fn parse_timing(value: &str) -> Option<(u64, u64)> {
    let (start, stop) = value.split_once(' ')?;
    Some((start.parse().ok()?, stop.parse().ok()?))
}

fn parse_attribute(value: &str) -> Option<Attribute> {
    let (name, value) = match value.split_once(':') {
        Some((name, v)) => (name, Some(v.to_string())),
        None => (value, None),
    };
    is_word(name).then(|| Attribute {
        name: name.to_string(),
        value,
    })
}

fn parse_media(value: &str) -> Option<Media> {
    let mut parts = value.split(' ');
    let kind = parts.next().filter(|k| is_word(k))?;
    // `<port>/<number of ports>` is allowed; only the first port matters to us.
    let port = parts.next()?;
    let port = port.split_once('/').map_or(port, |(p, _)| p).parse().ok()?;
    let protocol = parts.next().filter(|p| is_word(p))?;
    let formats: Vec<String> = parts.map(str::to_string).collect();
    if formats.is_empty() || !formats.iter().all(|f| is_word(f)) {
        return None;
    }
    Some(Media {
        kind: match kind {
            "audio" => MediaKind::Audio,
            "video" => MediaKind::Video,
            other => MediaKind::Other(other.to_string()),
        },
        port,
        protocol: protocol.to_string(),
        formats,
        connection: None,
        attributes: Vec::new(),
    })
}
