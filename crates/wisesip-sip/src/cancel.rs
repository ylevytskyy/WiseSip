//! Pure helpers for CANCEL (RFC 3261 section 9): build the request that cancels an INVITE, and
//! decide whether a CANCEL received belongs to an INVITE received.

use crate::{Headers, Method, Request};
use bytes::Bytes;

/// Whether `cancel` asks to cancel `invite`, both as received (section 9.2 with 17.2.3): the same
/// Call-ID, and a top Via with the same branch and sent-by. A CANCEL is its own transaction but
/// shares the INVITE's top Via on purpose.
pub fn cancels(cancel: &Request, invite: &Request) -> bool {
    let top = |r: &Request| r.headers.via().ok().and_then(|v| v.into_iter().next());
    let (Some(a), Some(b)) = (top(cancel), top(invite)) else {
        return false;
    };
    a.branch().is_some()
        && a.branch() == b.branch()
        && a.host.eq_ignore_ascii_case(&b.host)
        && a.port == b.port
        && cancel.headers.call_id().is_some()
        && cancel.headers.call_id() == invite.headers.call_id()
}

/// The CANCEL for `invite` (section 9.1). Request-URI, Call-ID, From, To and the CSeq number are
/// the INVITE's, the CSeq method is CANCEL, every Route is copied, and `via` is the only Via:
/// it must be the top Via the INVITE went out with, so the far end can match the two.
pub fn cancel_for(invite: &Request, via: &str) -> Request {
    let mut h = Headers::new();
    h.push("Via", via);
    for value in invite.headers.get_all("Route") {
        h.push("Route", value);
    }
    for name in ["From", "To", "Call-ID"] {
        if let Some(value) = invite.headers.get(name) {
            h.push(name, value);
        }
    }
    let seq = invite.headers.cseq().map_or(0, |c| c.seq);
    h.push("CSeq", format!("{seq} CANCEL"));
    if let Some(value) = invite.headers.get("Max-Forwards") {
        h.push("Max-Forwards", value);
    }
    h.push("Content-Length", "0");
    Request {
        method: Method::Cancel,
        uri: invite.uri.clone(),
        headers: h,
        body: Bytes::new(),
    }
}
