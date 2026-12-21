//! Dialogs (RFC 3261 section 12): the state two user agents share for the life of a call, and
//! the requests built from it.
//!
//! Sans-IO. `Via` is left to the transport layer, as in [`Registration`](crate::Registration).

use crate::message::{Headers, Method, Request, Response, Uri, split_top};
use bytes::Bytes;

/// A dialog cannot be built from these messages.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DialogError {
    #[error("missing {0}")]
    Missing(&'static str),
    #[error("malformed {0}")]
    Malformed(&'static str),
}

/// One side's view of a confirmed dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dialog {
    call_id: String,
    /// Our From/To value, tag included, exactly as it goes on the wire.
    local: String,
    local_tag: String,
    remote: String,
    remote_tag: String,
    /// Where in-dialog requests go: the peer's Contact.
    remote_target: Uri,
    /// Route entries (`<uri>` with parameters), in the order we must traverse them.
    route_set: Vec<String>,
    local_cseq: u32,
    remote_cseq: Option<u32>,
}

impl Dialog {
    /// The caller's dialog, from the INVITE it sent and the 2xx it received (section 12.1.2).
    pub fn from_uac(invite: &Request, response: &Response) -> Result<Dialog, DialogError> {
        let local = header(&invite.headers, "From")?;
        let remote = header(&response.headers, "To")?;
        let mut route_set = record_route(&response.headers);
        route_set.reverse();
        Ok(Dialog {
            call_id: header(&invite.headers, "Call-ID")?,
            local_tag: tag(&invite.headers, true)?.ok_or(DialogError::Missing("local tag"))?,
            remote_tag: tag(&response.headers, false)?.ok_or(DialogError::Missing("remote tag"))?,
            local,
            remote,
            remote_target: contact(&response.headers)?,
            route_set,
            local_cseq: cseq(&invite.headers)?,
            remote_cseq: None,
        })
    }

    /// The callee's dialog, from the INVITE it received and the tag it puts in To (section
    /// 12.1.1).
    pub fn from_uas(invite: &Request, local_tag: &str) -> Result<Dialog, DialogError> {
        let to = header(&invite.headers, "To")?;
        if tag(&invite.headers, false)?.is_some() {
            return Err(DialogError::Malformed("To (already has a tag)"));
        }
        Ok(Dialog {
            call_id: header(&invite.headers, "Call-ID")?,
            local: format!("{to};tag={local_tag}"),
            local_tag: local_tag.to_string(),
            remote: header(&invite.headers, "From")?,
            remote_tag: tag(&invite.headers, true)?.ok_or(DialogError::Missing("remote tag"))?,
            remote_target: contact(&invite.headers)?,
            route_set: record_route(&invite.headers),
            local_cseq: 0,
            remote_cseq: Some(cseq(&invite.headers)?),
        })
    }

    /// Our To value with its tag, for responses inside the dialog.
    pub fn local(&self) -> &str {
        &self.local
    }

    /// The peer's tag.
    pub fn remote_tag(&self) -> &str {
        &self.remote_tag
    }

    /// A new request inside the dialog, with the next local CSeq (section 12.2.1.1).
    pub fn request(&mut self, method: Method) -> Request {
        self.request_with(method, &[], Bytes::new())
    }

    /// As [`request`](Self::request) with `headers` (name and value, in order) placed before
    /// `Content-Length`, and `body`; the caller may push more headers on the result.
    pub fn request_with(
        &mut self,
        method: Method,
        headers: &[(&str, &str)],
        body: Bytes,
    ) -> Request {
        self.local_cseq += 1;
        self.build(method, self.local_cseq, headers, body)
    }

    /// Take the Contact of a 2xx to a target refresh request as the remote target (section
    /// 12.2.1.2). A 2xx without a usable Contact leaves it as it was.
    pub fn refresh_target(&mut self, response: &Response) {
        if let Ok(target) = contact(&response.headers) {
            self.remote_target = target;
        }
    }

    /// The ACK for a 2xx to our INVITE: it reuses the INVITE's CSeq number (section 13.2.2.4).
    pub fn ack(&self, invite_cseq: u32) -> Request {
        self.build(Method::Ack, invite_cseq, &[], Bytes::new())
    }

    /// Whether `request` belongs to this dialog: same Call-ID, its From tag is the peer's and
    /// its To tag is ours (section 12.2.2).
    pub fn matches(&self, request: &Request) -> bool {
        let h = &request.headers;
        h.call_id() == Some(self.call_id.as_str())
            && tag(h, true).ok().flatten().as_deref() == Some(self.remote_tag.as_str())
            && tag(h, false).ok().flatten().as_deref() == Some(self.local_tag.as_str())
    }

    /// Record the CSeq of a request from the peer. False when it is not higher than the last
    /// one, in which case the request must be refused with 500 (section 12.2.2).
    pub fn accept_remote_cseq(&mut self, request: &Request) -> bool {
        let Ok(seq) = cseq(&request.headers) else {
            return false;
        };
        if self.remote_cseq.is_some_and(|last| seq <= last) {
            return false;
        }
        self.remote_cseq = Some(seq);
        true
    }

    fn build(&self, method: Method, seq: u32, extra: &[(&str, &str)], body: Bytes) -> Request {
        let target = format!("<{}>", self.remote_target.as_str());
        // A loose router (`;lr`) at the head leaves the remote target in the Request-URI. A
        // strict router takes the Request-URI itself and the target moves to the end of Route.
        let (uri, routes): (Uri, Vec<&str>) = match self.route_set.first() {
            Some(first) if !is_loose(first) => {
                let mut rest: Vec<&str> = self.route_set[1..].iter().map(String::as_str).collect();
                rest.push(&target);
                (Uri::new(inner_uri(first)), rest)
            }
            _ => (
                self.remote_target.clone(),
                self.route_set.iter().map(String::as_str).collect(),
            ),
        };
        let mut headers = Headers::new();
        headers.push("Max-Forwards", "70");
        for route in routes {
            headers.push("Route", route);
        }
        headers.push("From", self.local.clone());
        headers.push("To", self.remote.clone());
        headers.push("Call-ID", self.call_id.clone());
        headers.push("CSeq", format!("{seq} {method}"));
        for (name, value) in extra {
            headers.push(*name, *value);
        }
        headers.push("Content-Length", body.len().to_string());
        Request {
            method,
            uri,
            headers,
            body,
        }
    }
}

fn header(h: &Headers, name: &'static str) -> Result<String, DialogError> {
    h.get(name)
        .map(|v| v.trim().to_string())
        .ok_or(DialogError::Missing(name))
}

/// The tag of From (`from == true`) or To.
fn tag(h: &Headers, from: bool) -> Result<Option<String>, DialogError> {
    let (address, name) = if from {
        (h.from(), "From")
    } else {
        (h.to(), "To")
    };
    let address = address.map_err(|_| DialogError::Malformed(name))?;
    Ok(address.tag().map(str::to_string))
}

fn cseq(h: &Headers) -> Result<u32, DialogError> {
    h.cseq()
        .map(|c| c.seq)
        .map_err(|_| DialogError::Malformed("CSeq"))
}

fn contact(h: &Headers) -> Result<Uri, DialogError> {
    if h.get("Contact").is_none() {
        return Err(DialogError::Missing("Contact"));
    }
    let contacts = h.contact().map_err(|_| DialogError::Malformed("Contact"))?;
    contacts
        .into_iter()
        .next()
        .map(|c| c.uri)
        .ok_or(DialogError::Missing("Contact"))
}

/// Every Record-Route entry, in message order.
fn record_route(h: &Headers) -> Vec<String> {
    h.get_all("Record-Route")
        .flat_map(|line| split_top(line, ','))
        .map(|entry| entry.trim().to_string())
        .filter(|entry| !entry.is_empty())
        .collect()
}

/// The text after the `<` that opens the address of a name-addr. A `<` inside a quoted display
/// name (where `\` escapes the next character) is part of the name, which the sender chooses.
fn after_angle(value: &str) -> Option<&str> {
    let (mut quoted, mut escaped) = (false, false);
    for (i, c) in value.char_indices() {
        match c {
            _ if escaped => escaped = false,
            '\\' if quoted => escaped = true,
            '"' => quoted = !quoted,
            '<' if !quoted => return Some(&value[i + 1..]),
            _ => {}
        }
    }
    None
}

/// The URI inside `<...>` of a route entry.
fn inner_uri(entry: &str) -> &str {
    after_angle(entry)
        .and_then(|rest| rest.split_once('>'))
        .map_or(entry, |(uri, _)| uri)
}

fn is_loose(entry: &str) -> bool {
    inner_uri(entry).split(';').skip(1).any(|p| {
        let name = p.split('=').next().unwrap_or(p);
        name.eq_ignore_ascii_case("lr")
    })
}
