//! Message types and typed header accessors.

use bytes::Bytes;

/// Why `parse` rejected a datagram.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ParseError {
    #[error("message is not valid UTF-8 in its start line or headers")]
    InvalidUtf8,
    #[error("no blank line ends the header section")]
    MissingHeaderTerminator,
    #[error("malformed start line")]
    InvalidStartLine,
    #[error("unsupported SIP version")]
    UnsupportedVersion,
    #[error("status code is not in 100..=699")]
    InvalidStatusCode,
    #[error("malformed header line")]
    InvalidHeaderLine,
    #[error("Content-Length is not a non-negative integer")]
    InvalidContentLength,
    #[error("several Content-Length headers disagree")]
    ConflictingContentLength,
    #[error("Content-Length declares {declared} body octets but {available} are present")]
    BodyTooShort { declared: usize, available: usize },
}

/// Why a typed header accessor refused a header value.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HeaderError {
    #[error("header {0} is missing")]
    Missing(&'static str),
    #[error("header {header} is malformed: {reason}")]
    Invalid {
        header: &'static str,
        reason: &'static str,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Method {
    Invite,
    Ack,
    Bye,
    Cancel,
    Register,
    Options,
    Message,
    Other(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Uri(String);

#[derive(Clone, PartialEq, Eq)]
pub struct Request {
    pub method: Method,
    pub uri: Uri,
    pub headers: Headers,
    pub body: Bytes,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Response {
    pub status: u16,
    pub reason: String,
    pub headers: Headers,
    pub body: Bytes,
}

/// The bytes of a message body that may be a session description. `Debug` shows one with an SRTP
/// key (`a=crypto`, RFC 4568) only by its length.
#[derive(Clone, PartialEq, Eq)]
pub struct Body(pub Bytes);

impl std::fmt::Debug for Body {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        const KEY_LINE: &[u8] = b"a=crypto:";
        let has_key = self
            .0
            .windows(KEY_LINE.len())
            .any(|w| w.eq_ignore_ascii_case(KEY_LINE));
        if has_key {
            write!(f, "<{} bytes with a media key>", self.0.len())
        } else {
            self.0.fmt(f)
        }
    }
}

impl std::ops::Deref for Body {
    type Target = Bytes;

    fn deref(&self) -> &Bytes {
        &self.0
    }
}

impl From<Bytes> for Body {
    fn from(bytes: Bytes) -> Body {
        Body(bytes)
    }
}

impl std::fmt::Debug for Request {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Request")
            .field("method", &self.method)
            .field("uri", &self.uri)
            .field("headers", &self.headers)
            .field("body", &Body(self.body.clone()))
            .finish()
    }
}

impl std::fmt::Debug for Response {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Response")
            .field("status", &self.status)
            .field("reason", &self.reason)
            .field("headers", &self.headers)
            .field("body", &Body(self.body.clone()))
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SipMessage {
    Request(Request),
    Response(Response),
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Headers(Vec<(String, String)>);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Via {
    pub transport: String,
    pub host: String,
    pub port: Option<u16>,
    pub params: Vec<(String, Option<String>)>,
}

/// A `name-addr` or `addr-spec` value (From, To, Contact).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Address {
    pub display_name: Option<String>,
    pub uri: Uri,
    pub params: Vec<(String, Option<String>)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CSeq {
    pub seq: u32,
    pub method: Method,
}

/// One WWW-Authenticate or Proxy-Authenticate challenge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Challenge {
    pub scheme: String,
    pub params: Vec<(String, String)>,
}

impl Method {
    pub fn as_str(&self) -> &str {
        match self {
            Method::Invite => "INVITE",
            Method::Ack => "ACK",
            Method::Bye => "BYE",
            Method::Cancel => "CANCEL",
            Method::Register => "REGISTER",
            Method::Options => "OPTIONS",
            Method::Message => "MESSAGE",
            Method::Other(s) => s,
        }
    }

    /// Methods are case-sensitive tokens; anything that is not one of the seven known names is `Other`.
    pub(crate) fn from_token(s: &str) -> Method {
        match s {
            "INVITE" => Method::Invite,
            "ACK" => Method::Ack,
            "BYE" => Method::Bye,
            "CANCEL" => Method::Cancel,
            "REGISTER" => Method::Register,
            "OPTIONS" => Method::Options,
            "MESSAGE" => Method::Message,
            other => Method::Other(other.to_string()),
        }
    }
}

impl std::fmt::Display for Method {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// `domain` as the host of a URI: an IPv6 address goes in brackets (RFC 3261 section 25.1).
pub fn uri_host(domain: &str) -> String {
    match domain.parse::<std::net::Ipv6Addr>() {
        Ok(_) => format!("[{domain}]"),
        Err(_) => domain.to_string(),
    }
}

impl Uri {
    pub fn new(s: impl Into<String>) -> Uri {
        Uri(s.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The scheme in lower case, for example `sip`; empty if the value has none.
    pub fn scheme(&self) -> String {
        self.0
            .split_once(':')
            .map(|(s, _)| s.to_ascii_lowercase())
            .unwrap_or_default()
    }

    /// A URI as it may appear in a Request-URI or inside `<>`: `scheme:` then opaque text, with no
    /// whitespace, control character, `<`, `>` or `"`.
    pub(crate) fn checked(s: &str) -> Option<Uri> {
        let (scheme, rest) = s.split_once(':')?;
        let mut chars = scheme.chars();
        let scheme_ok = chars.next().is_some_and(|c| c.is_ascii_alphabetic())
            && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'));
        let text_ok = !rest.is_empty()
            && !s
                .chars()
                .any(|c| c.is_whitespace() || c.is_control() || matches!(c, '<' | '>' | '"'));
        (scheme_ok && text_ok).then(|| Uri(s.to_string()))
    }
}

impl Response {
    /// A response to `request` with no body: every Via, then From, To, Call-ID and CSeq are
    /// copied (RFC 3261 section 8.2.6.2). Every response but a 100 whose request has no To tag
    /// gets one derived from the request's Call-ID and top Via branch, so that all responses to
    /// one request agree; a call that has a tag of its own sets that one instead.
    pub fn for_request(request: &Request, status: u16, reason: &str) -> Response {
        let mut headers = Headers::new();
        for via in request.headers.get_all("Via") {
            headers.push("Via", via);
        }
        for name in ["From", "To", "Call-ID", "CSeq"] {
            if let Some(value) = request.headers.get(name) {
                if name == "To"
                    && status != 100
                    && request.headers.to().is_ok_and(|to| to.tag().is_none())
                {
                    headers.push(name, format!("{value};tag={}", derived_tag(request)));
                } else {
                    headers.push(name, value);
                }
            }
        }
        headers.push("Content-Length", "0");
        Response {
            status,
            reason: reason.to_string(),
            headers,
            body: Bytes::new(),
        }
    }
}

/// A To tag that depends on nothing but the request's Call-ID and top Via branch: 64-bit FNV-1a
/// over both, in hex. It only has to differ between requests, not to be unguessable.
fn derived_tag(request: &Request) -> String {
    let branch = request
        .headers
        .via()
        .ok()
        .and_then(|vias| vias.first().and_then(|v| v.branch().map(str::to_string)))
        .unwrap_or_default();
    let call_id = request.headers.call_id().unwrap_or_default();
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in call_id.bytes().chain([0xff]).chain(branch.bytes()) {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{hash:016x}")
}

impl SipMessage {
    pub fn headers(&self) -> &Headers {
        match self {
            SipMessage::Request(r) => &r.headers,
            SipMessage::Response(r) => &r.headers,
        }
    }

    pub fn body(&self) -> &Bytes {
        match self {
            SipMessage::Request(r) => &r.body,
            SipMessage::Response(r) => &r.body,
        }
    }
}

/// Long header name in lower case; the single-letter forms map to their long names.
fn canonical(name: &str) -> String {
    let lower = name.to_ascii_lowercase();
    match lower.as_str() {
        "v" => "via",
        "f" => "from",
        "t" => "to",
        "i" => "call-id",
        "m" => "contact",
        "l" => "content-length",
        "c" => "content-type",
        "e" => "content-encoding",
        "s" => "subject",
        "k" => "supported",
        _ => return lower,
    }
    .to_string()
}

fn invalid(header: &'static str, reason: &'static str) -> HeaderError {
    HeaderError::Invalid { header, reason }
}

/// Split on `sep` outside quoted strings and `<...>`.
pub(crate) fn split_top(s: &str, sep: char) -> Vec<&str> {
    let mut parts = Vec::new();
    let (mut quoted, mut escaped, mut angle) = (false, false, false);
    let mut start = 0;
    for (i, c) in s.char_indices() {
        if quoted {
            match (escaped, c) {
                (true, _) => escaped = false,
                (false, '\\') => escaped = true,
                (false, '"') => quoted = false,
                _ => {}
            }
        } else if c == '"' {
            quoted = true;
        } else if c == '<' {
            angle = true;
        } else if c == '>' {
            angle = false;
        } else if c == sep && !angle {
            parts.push(&s[start..i]);
            start = i + c.len_utf8();
        }
    }
    parts.push(&s[start..]);
    parts
}

/// `"..."` at the start of `s`: the unescaped text and what follows the closing quote.
fn quoted(s: &str) -> Option<(String, &str)> {
    let mut chars = s.strip_prefix('"')?.char_indices();
    let body = &s[1..];
    let mut out = String::new();
    while let Some((i, c)) = chars.next() {
        match c {
            '\\' => out.push(chars.next()?.1),
            '"' => return Some((out, &body[i + 1..])),
            c => out.push(c),
        }
    }
    None
}

const WS: [char; 2] = [' ', '\t'];

/// `name [= value]` parameters; `s` is the text after the first `;`.
fn params(s: &str) -> Option<Vec<(String, Option<String>)>> {
    let mut out = Vec::new();
    for part in split_top(s, ';') {
        let part = part.trim_matches(WS);
        let (name, value) = match part.split_once('=') {
            Some((n, v)) => (n.trim_matches(WS), Some(v.trim_matches(WS))),
            None => (part, None),
        };
        if !crate::parse::is_token(name) {
            return None;
        }
        let value = match value {
            None => None,
            Some(v) if v.starts_with('"') => {
                let (text, rest) = quoted(v)?;
                if !rest.trim_matches(WS).is_empty() {
                    return None;
                }
                Some(text)
            }
            Some(v) if v.is_empty() || v.contains(char::is_whitespace) => return None,
            Some(v) => Some(v.to_string()),
        };
        out.push((name.to_string(), value));
    }
    Some(out)
}

fn after_semicolon(rest: &str) -> Option<Vec<(String, Option<String>)>> {
    let rest = rest.trim_matches(WS);
    if rest.is_empty() {
        return Some(Vec::new());
    }
    params(rest.strip_prefix(';')?)
}

fn address(s: &str) -> Option<Address> {
    let s = s.trim_matches(WS);
    if s.starts_with('"') {
        let (name, rest) = quoted(s)?;
        let rest = rest.trim_start_matches(WS).strip_prefix('<')?;
        let (uri, rest) = rest.split_once('>')?;
        return Some(Address {
            display_name: Some(name),
            uri: Uri::checked(uri)?,
            params: after_semicolon(rest)?,
        });
    }
    if let Some((name, rest)) = s.split_once('<') {
        let name = name.trim_matches(WS);
        if !name.is_empty()
            && !name
                .split(WS)
                .filter(|t| !t.is_empty())
                .all(crate::parse::is_token)
        {
            return None;
        }
        let (uri, rest) = rest.split_once('>')?;
        return Some(Address {
            display_name: (!name.is_empty()).then(|| name.to_string()),
            uri: Uri::checked(uri)?,
            params: after_semicolon(rest)?,
        });
    }
    // addr-spec form: everything after the first `;` belongs to the header, not the URI.
    let (uri, rest) = match s.split_once(';') {
        Some((u, r)) => (u, Some(r)),
        None => (s, None),
    };
    if uri.contains(['?', ',']) {
        return None;
    }
    Some(Address {
        display_name: None,
        uri: Uri::checked(uri.trim_end_matches(WS))?,
        params: rest.map(params).unwrap_or(Some(Vec::new()))?,
    })
}

fn via(s: &str) -> Option<Via> {
    let (head, rest) = match split_top(s, ';').as_slice() {
        [head] => (*head, None),
        [head, ..] => (*head, Some(&s[head.len() + 1..])),
        [] => return None,
    };
    let mut slash = head.split('/');
    let (proto, version, tail) = (slash.next()?, slash.next()?, slash.next()?);
    if slash.next().is_some()
        || !proto.trim_matches(WS).eq_ignore_ascii_case("SIP")
        || version.trim_matches(WS) != "2.0"
    {
        return None;
    }
    let (transport, sent_by) = tail.trim_matches(WS).split_once(WS)?;
    let sent_by = sent_by.trim_matches(WS);
    if !crate::parse::is_token(transport)
        || sent_by.is_empty()
        || sent_by.contains(char::is_whitespace)
    {
        return None;
    }
    let (host, port) = if let Some(v6) = sent_by.strip_prefix('[') {
        let (h, p) = v6.split_once(']')?;
        (format!("[{h}]"), p.strip_prefix(':'))
    } else {
        match sent_by.rsplit_once(':') {
            Some((h, p)) => (h.to_string(), Some(p)),
            None => (sent_by.to_string(), None),
        }
    };
    if host.is_empty() {
        return None;
    }
    let port = match port {
        None => None,
        Some(p) => Some(p.parse::<u16>().ok()?),
    };
    Some(Via {
        transport: transport.to_string(),
        host,
        port,
        params: match rest {
            None => Vec::new(),
            Some(r) => params(r)?,
        },
    })
}

impl Via {
    pub fn branch(&self) -> Option<&str> {
        self.params
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case("branch"))
            .and_then(|(_, v)| v.as_deref())
    }
}

impl Address {
    pub fn tag(&self) -> Option<&str> {
        self.params
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case("tag"))
            .and_then(|(_, v)| v.as_deref())
    }
}

impl Challenge {
    /// Parameter value by case-insensitive name.
    pub fn param(&self, name: &str) -> Option<&str> {
        self.params
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

fn challenge(s: &str) -> Option<Challenge> {
    let s = s.trim_matches(WS);
    let (scheme, rest) = s.split_once(WS).unwrap_or((s, ""));
    if !crate::parse::is_token(scheme) {
        return None;
    }
    let mut out = Vec::new();
    if !rest.trim_matches(WS).is_empty() {
        for part in split_top(rest, ',') {
            let (name, value) = part.split_once('=')?;
            let (name, value) = (name.trim_matches(WS), value.trim_matches(WS));
            if !crate::parse::is_token(name) {
                return None;
            }
            let value = if value.starts_with('"') {
                let (text, tail) = quoted(value)?;
                if !tail.trim_matches(WS).is_empty() {
                    return None;
                }
                text
            } else if crate::parse::is_token(value) {
                value.to_string()
            } else {
                return None;
            };
            out.push((name.to_string(), value));
        }
    }
    Some(Challenge {
        scheme: scheme.to_string(),
        params: out,
    })
}

/// The single Content-Length of a message, shared by `parse` and `Headers::content_length`.
pub(crate) fn content_length_of(headers: &Headers) -> Result<Option<usize>, ParseError> {
    let mut found: Option<usize> = None;
    for value in headers.get_all("Content-Length") {
        if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
            return Err(ParseError::InvalidContentLength);
        }
        let n = value
            .parse::<usize>()
            .map_err(|_| ParseError::InvalidContentLength)?;
        match found {
            Some(prev) if prev != n => return Err(ParseError::ConflictingContentLength),
            _ => found = Some(n),
        }
    }
    Ok(found)
}

impl Headers {
    pub fn new() -> Headers {
        Headers(Vec::new())
    }

    pub fn push(&mut self, name: impl Into<String>, value: impl Into<String>) {
        self.0.push((name.into(), value.into()));
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &str)> {
        self.0.iter().map(|(n, v)| (n.as_str(), v.as_str()))
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// First value of a header; `name` may be the long or compact form, in any case.
    pub fn get(&self, name: &str) -> Option<&str> {
        self.get_all(name).next()
    }

    /// Every value of a header, in message order.
    pub fn get_all<'a>(&'a self, name: &str) -> impl Iterator<Item = &'a str> {
        let wanted = canonical(name);
        self.0
            .iter()
            .filter(move |(n, _)| canonical(n) == wanted)
            .map(|(_, v)| v.as_str())
    }

    pub fn call_id(&self) -> Option<&str> {
        self.get("Call-ID")
    }

    pub fn cseq(&self) -> Result<CSeq, HeaderError> {
        let v = self.get("CSeq").ok_or(HeaderError::Missing("CSeq"))?;
        let mut parts = v.split_whitespace();
        let (Some(n), Some(m), None) = (parts.next(), parts.next(), parts.next()) else {
            return Err(invalid("CSeq", "expected sequence number and method"));
        };
        if !n.bytes().all(|b| b.is_ascii_digit()) || !crate::parse::is_token(m) {
            return Err(invalid("CSeq", "bad sequence number or method"));
        }
        let seq = n
            .parse::<u32>()
            .map_err(|_| invalid("CSeq", "sequence number above 2**32-1"))?;
        Ok(CSeq {
            seq,
            method: Method::from_token(m),
        })
    }

    pub fn via(&self) -> Result<Vec<Via>, HeaderError> {
        let mut out = Vec::new();
        for line in self.get_all("Via") {
            for part in split_top(line, ',') {
                out.push(via(part.trim_matches(WS)).ok_or(invalid("Via", "malformed value"))?);
            }
        }
        if out.is_empty() {
            return Err(HeaderError::Missing("Via"));
        }
        Ok(out)
    }

    pub fn from(&self) -> Result<Address, HeaderError> {
        let v = self.get("From").ok_or(HeaderError::Missing("From"))?;
        address(v).ok_or(invalid("From", "malformed value"))
    }

    pub fn to(&self) -> Result<Address, HeaderError> {
        let v = self.get("To").ok_or(HeaderError::Missing("To"))?;
        address(v).ok_or(invalid("To", "malformed value"))
    }

    pub fn contact(&self) -> Result<Vec<Address>, HeaderError> {
        let mut out = Vec::new();
        for line in self.get_all("Contact") {
            for part in split_top(line, ',') {
                out.push(address(part).ok_or(invalid("Contact", "malformed value"))?);
            }
        }
        if out.is_empty() {
            return Err(HeaderError::Missing("Contact"));
        }
        Ok(out)
    }

    /// `Ok(None)` when the header is absent.
    pub fn content_length(&self) -> Result<Option<usize>, HeaderError> {
        content_length_of(self)
            .map_err(|_| invalid("Content-Length", "not a single non-negative integer"))
    }

    pub fn www_authenticate(&self) -> Result<Vec<Challenge>, HeaderError> {
        self.challenges("WWW-Authenticate", "WWW-Authenticate")
    }

    pub fn proxy_authenticate(&self) -> Result<Vec<Challenge>, HeaderError> {
        self.challenges("Proxy-Authenticate", "Proxy-Authenticate")
    }

    fn challenges(&self, name: &str, label: &'static str) -> Result<Vec<Challenge>, HeaderError> {
        let out: Result<Vec<_>, _> = self
            .get_all(name)
            .map(|v| challenge(v).ok_or(invalid(label, "malformed challenge")))
            .collect();
        let out = out?;
        if out.is_empty() {
            return Err(HeaderError::Missing(label));
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers(pairs: &[(&str, &str)]) -> Headers {
        let mut h = Headers::new();
        for (n, v) in pairs {
            h.push(*n, *v);
        }
        h
    }

    #[test]
    fn a_digest_challenge_yields_its_scheme_and_unquoted_parameters() {
        let h = headers(&[(
            "WWW-Authenticate",
            r#"Digest realm="asterisk", nonce="1a\"b", algorithm=MD5, qop="auth,auth-int""#,
        )]);
        let c = &h.www_authenticate().unwrap()[0];
        assert_eq!(c.scheme, "Digest");
        assert_eq!(c.param("REALM"), Some("asterisk"));
        assert_eq!(c.param("nonce"), Some("1a\"b"));
        assert_eq!(c.param("algorithm"), Some("MD5"));
        assert_eq!(c.param("qop"), Some("auth,auth-int"));
    }

    #[test]
    fn a_proxy_challenge_is_read_from_its_own_header() {
        let h = headers(&[("Proxy-Authenticate", r#"Digest realm="p""#)]);
        assert_eq!(h.proxy_authenticate().unwrap()[0].param("realm"), Some("p"));
        assert_eq!(
            h.www_authenticate(),
            Err(HeaderError::Missing("WWW-Authenticate"))
        );
    }

    #[test]
    fn a_challenge_parameter_without_a_value_is_refused() {
        let h = headers(&[("WWW-Authenticate", "Digest realm")]);
        assert!(h.www_authenticate().is_err());
    }

    #[test]
    fn compact_and_long_header_names_are_the_same_header_in_any_case() {
        let h = headers(&[
            ("v", "SIP/2.0/UDP a"),
            ("VIA", "SIP/2.0/UDP b"),
            ("i", "abc"),
        ]);
        assert_eq!(h.get_all("Via").count(), 2);
        assert_eq!(h.call_id(), Some("abc"));
    }

    #[test]
    fn a_via_value_gives_transport_host_port_and_branch() {
        let h = headers(&[(
            "Via",
            "SIP / 2.0 / udp [2001:db8::1]:5070 ;rport;branch=z9hG4bKx, SIP/2.0/TCP h",
        )]);
        let v = h.via().unwrap();
        assert_eq!(v.len(), 2);
        assert_eq!(v[0].transport, "udp");
        assert_eq!(v[0].host, "[2001:db8::1]");
        assert_eq!(v[0].port, Some(5070));
        assert_eq!(v[0].branch(), Some("z9hG4bKx"));
        assert_eq!(v[0].params[0], ("rport".to_string(), None));
        assert_eq!(v[1].host, "h");
        assert_eq!(v[1].port, None);
    }

    #[test]
    fn a_via_port_above_65535_is_refused() {
        assert!(headers(&[("Via", "SIP/2.0/UDP h:70000")]).via().is_err());
    }

    #[test]
    fn a_name_addr_gives_display_name_uri_and_tag() {
        let h = headers(&[("From", r#""A \"B\"" <sip:a@example.com;lr>;tag=xyz"#)]);
        let a = h.from().unwrap();
        assert_eq!(a.display_name.as_deref(), Some("A \"B\""));
        assert_eq!(a.uri.as_str(), "sip:a@example.com;lr");
        assert_eq!(a.uri.scheme(), "sip");
        assert_eq!(a.tag(), Some("xyz"));
    }

    #[test]
    fn in_addr_spec_form_parameters_belong_to_the_header_not_the_uri() {
        let h = headers(&[("Contact", "sip:a@b.example;x=1;y")]);
        let a = &h.contact().unwrap()[0];
        assert_eq!(a.uri.as_str(), "sip:a@b.example");
        assert_eq!(
            a.params,
            vec![("x".into(), Some("1".into())), ("y".into(), None)]
        );
    }

    #[test]
    fn contact_values_split_on_commas_outside_quotes_and_angle_brackets() {
        let h = headers(&[
            ("Contact", r#""a,b" <sip:x@h?k=1,2>, <sip:y@h>"#),
            ("m", "<sip:z@h>"),
        ]);
        let c = h.contact().unwrap();
        assert_eq!(c.len(), 3);
        assert_eq!(c[0].display_name.as_deref(), Some("a,b"));
        assert_eq!(c[0].uri.as_str(), "sip:x@h?k=1,2");
        assert_eq!(c[2].uri.as_str(), "sip:z@h");
    }

    #[test]
    fn cseq_gives_number_and_method_and_refuses_overflow() {
        let h = headers(&[("CSeq", " 0042   REGISTER ")]);
        assert_eq!(
            h.cseq().unwrap(),
            CSeq {
                seq: 42,
                method: Method::Register
            }
        );
        assert!(headers(&[("CSeq", "4294967296 INVITE")]).cseq().is_err());
        assert!(headers(&[("CSeq", "4294967295 INVITE")]).cseq().is_ok());
        assert!(headers(&[("CSeq", "1")]).cseq().is_err());
        assert_eq!(Headers::new().cseq(), Err(HeaderError::Missing("CSeq")));
    }

    #[test]
    fn content_length_accessor_reports_absent_present_and_bad() {
        assert_eq!(Headers::new().content_length(), Ok(None));
        assert_eq!(headers(&[("l", "12")]).content_length(), Ok(Some(12)));
        assert!(
            headers(&[("Content-Length", "+1")])
                .content_length()
                .is_err()
        );
        assert!(
            headers(&[("Content-Length", "1"), ("l", "2")])
                .content_length()
                .is_err()
        );
        assert_eq!(
            headers(&[("Content-Length", "3"), ("l", "3")]).content_length(),
            Ok(Some(3))
        );
    }

    #[test]
    fn unknown_methods_keep_their_exact_spelling() {
        assert_eq!(Method::from_token("REGISTER"), Method::Register);
        assert_eq!(
            Method::from_token("register"),
            Method::Other("register".into())
        );
        assert_eq!(Method::Other("X".into()).to_string(), "X");
    }
}
