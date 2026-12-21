//! Pager-mode MESSAGE (RFC 3428).
use crate::{Address, Headers, Method, Request, Response, Uri, digest::has_control_char};
use bytes::Bytes;

pub const MESSAGE_BODY_MAX_UDP: usize = 1300;
pub const MESSAGE_BODY_MAX_RELIABLE: usize = 16384;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaType {
    pub type_: String,
    pub subtype: String,
    pub params: Vec<(String, String)>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PagerError {
    #[error("body is larger than {max} bytes")]
    BodyTooLarge { max: usize },
    #[error("body is empty")]
    EmptyBody,
    #[error("malformed content type")]
    BadContentType,
}

/// A Content-Type value is at most this many bytes.
const CONTENT_TYPE_MAX: usize = 256;

fn is_token(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
}

/// Split at `;` outside quoted strings.
fn split_params(s: &str) -> Vec<&str> {
    let (mut parts, mut start, mut quoted, mut escaped) = (Vec::new(), 0, false, false);
    for (i, c) in s.char_indices() {
        match c {
            _ if escaped => escaped = false,
            '\\' if quoted => escaped = true,
            '"' => quoted = !quoted,
            ';' if !quoted => {
                parts.push(&s[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    parts.push(&s[start..]);
    parts
}

impl MediaType {
    /// Parse `type/subtype[; name=value]*`. Type, subtype and parameter names are lower-cased;
    /// values are kept as written.
    pub fn parse(s: &str) -> Result<MediaType, PagerError> {
        if s.len() > CONTENT_TYPE_MAX || has_control_char(s) {
            return Err(PagerError::BadContentType);
        }
        let mut parts = split_params(s).into_iter();
        let essence = parts.next().unwrap_or("").trim();
        let (type_, subtype) = essence.split_once('/').ok_or(PagerError::BadContentType)?;
        if !is_token(type_) || !is_token(subtype) {
            return Err(PagerError::BadContentType);
        }
        let mut params = Vec::new();
        for p in parts {
            let (name, value) = p.split_once('=').ok_or(PagerError::BadContentType)?;
            let (name, value) = (name.trim(), value.trim());
            if !is_token(name) || value.is_empty() {
                return Err(PagerError::BadContentType);
            }
            params.push((name.to_ascii_lowercase(), value.to_string()));
        }
        Ok(MediaType {
            type_: type_.to_ascii_lowercase(),
            subtype: subtype.to_ascii_lowercase(),
            params,
        })
    }

    /// `type/subtype`, lower case, without parameters.
    pub fn essence(&self) -> String {
        format!("{}/{}", self.type_, self.subtype)
    }

    fn param(&self, name: &str) -> Option<&str> {
        self.params
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }
}

impl std::fmt::Display for MediaType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}/{}", self.type_, self.subtype)?;
        for (n, v) in &self.params {
            write!(f, "; {n}={v}")?;
        }
        Ok(())
    }
}

fn body_max(reliable: bool) -> usize {
    if reliable {
        MESSAGE_BODY_MAX_RELIABLE
    } else {
        MESSAGE_BODY_MAX_UDP
    }
}

/// A From tag that depends only on the Call-ID (64-bit FNV-1a, hex), for a `from` without one.
fn tag_from(call_id: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in call_id.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{hash:016x}")
}

fn from_header(from: &Address, call_id: &str) -> String {
    let mut out = String::new();
    if let Some(name) = &from.display_name {
        let escaped = name.replace('\\', "\\\\").replace('"', "\\\"");
        out.push_str(&format!("\"{escaped}\" "));
    }
    out.push_str(&format!("<{}>", from.uri.as_str()));
    for (n, v) in &from.params {
        match v {
            Some(v) => out.push_str(&format!(";{n}={v}")),
            None => out.push_str(&format!(";{n}")),
        }
    }
    if from.tag().is_none() {
        out.push_str(&format!(";tag={}", tag_from(call_id)));
    }
    out
}

/// Build a pager-mode MESSAGE (no dialog, no Contact). `Via` is left to the transport layer.
/// `from`, `to_uri` and `call_id` must be free of control characters (the caller's contract).
pub fn message_request(
    from: &Address,
    to_uri: &str,
    call_id: &str,
    cseq: u32,
    content_type: &MediaType,
    body: &[u8],
    reliable: bool,
) -> Result<Request, PagerError> {
    if body.is_empty() {
        return Err(PagerError::EmptyBody);
    }
    let max = body_max(reliable);
    if body.len() > max {
        return Err(PagerError::BodyTooLarge { max });
    }
    let mut h = Headers::new();
    h.push("From", from_header(from, call_id));
    h.push("To", format!("<{to_uri}>"));
    h.push("Call-ID", call_id);
    h.push("CSeq", format!("{cseq} MESSAGE"));
    h.push("Max-Forwards", "70");
    h.push("Content-Type", content_type.to_string());
    h.push("Content-Length", body.len().to_string());
    Ok(Request {
        method: Method::Message,
        uri: Uri::new(to_uri),
        headers: h,
        body: Bytes::copy_from_slice(body),
    })
}

fn unquote(v: &str) -> &str {
    v.strip_prefix('"')
        .and_then(|v| v.strip_suffix('"'))
        .unwrap_or(v)
}

/// The 413 and 415 checks for an incoming MESSAGE, in that order. The 403 source check and the
/// rate limit belong to the Core.
pub fn check_incoming(
    request: &Request,
    allow: &[MediaType],
    reliable: bool,
) -> Result<(), Response> {
    if request.body.len() > body_max(reliable) {
        return Err(Response::for_request(
            request,
            413,
            "Request Entity Too Large",
        ));
    }
    let allowed = request
        .headers
        .get("Content-Type")
        .and_then(|v| MediaType::parse(v).ok())
        .is_some_and(|ct| {
            let charset_ok = ct.type_ != "text"
                || ct
                    .param("charset")
                    .is_none_or(|c| unquote(c).eq_ignore_ascii_case("utf-8"));
            charset_ok && allow.iter().any(|a| a.essence() == ct.essence())
        });
    if allowed {
        return Ok(());
    }
    let mut resp = Response::for_request(request, 415, "Unsupported Media Type");
    let accept = allow
        .iter()
        .map(MediaType::essence)
        .collect::<Vec<_>>()
        .join(", ");
    resp.headers.push("Accept", accept);
    Err(resp)
}
