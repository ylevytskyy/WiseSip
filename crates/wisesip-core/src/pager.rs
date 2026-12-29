//! SIP MESSAGE (pager mode) sent from a [`Client`].

use crate::{
    client::{Account, Client, Ids, resolve},
    driver::{ServerTx, TxError},
    peer::normalise_peer,
    secure::E2E_MESSAGE_TYPES,
    state::PhoneEvent,
};
use std::{
    collections::VecDeque,
    fmt,
    net::SocketAddr,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{sync::mpsc, time::Instant};
use wisesip_sip::{
    Address, Headers, Method, Request, Response, Uri,
    digest::{Credentials, DigestChallenge, authorize, has_control_char},
    envelope,
    pager::{MediaType, check_incoming, message_request},
    uri_host,
};

/// The media types a phone accepts unless it is told otherwise: `text/plain`.
pub fn default_message_types() -> Vec<MediaType> {
    vec![MediaType {
        type_: "text".into(),
        subtype: "plain".into(),
        params: Vec::new(),
    }]
}

/// What goes on the wire for a message of `content_type`: `text/plain` as it is, any other type
/// in the envelope under `text/plain; charset=UTF-8`. A `text/plain` body that starts like an
/// envelope is wrapped as well, so the receiver does not take it for one.
pub(crate) fn wire_form(content_type: &MediaType, body: &[u8]) -> (MediaType, Vec<u8>) {
    // A text/plain body that would read as an envelope is wrapped too: the receiver gets it back.
    if body.is_empty()
        || (content_type.essence() == "text/plain" && envelope::unwrap(body).is_none())
    {
        return (content_type.clone(), body.to_vec());
    }
    let wrapped = MediaType {
        type_: "text".into(),
        subtype: "plain".into(),
        params: vec![("charset".into(), "UTF-8".into())],
    };
    (wrapped, envelope::wrap(content_type, body))
}

/// Rate limit of incoming MESSAGEs: two token buckets, and a message needs a token from both.
///
/// Each sender (see [`identity`]: user and host of its From URI, lower-cased, without
/// scheme, parameters or port) may send [`RATE_BURST`] messages at once and then one more every
/// [`REFILL_EVERY`]. At most [`SENDERS_MAX`] senders have a bucket; for a new one the least
/// recently used (a throttled sender that keeps trying counts as used) is forgotten.
/// One overall bucket is shared by all senders: [`OVERALL_BURST`] messages at once, then one more
/// every [`OVERALL_REFILL_EVERY`], so many senders together cannot flood the phone.
///
/// The two E2E content types ([`E2E_MESSAGE_TYPES`], judged by the inner type of the envelope) have
/// their own, larger pair of buckets, so a text costs `text/plain` nothing and the other way
/// round. Each text also costs a receipt and now and then a key message: 50 texts each way make
/// about 105 MESSAGEs from one peer, so a sender may send [`E2E_RATE_BURST`] (200, about twice
/// that) at once and then one more every [`E2E_REFILL_EVERY`] (100 ms, 10 a second, well above any
/// chat), and all senders together [`E2E_OVERALL_BURST`] (400) then one every 50 ms.
const RATE_BURST: u32 = 30;
const REFILL_EVERY: Duration = Duration::from_secs(2);
const SENDERS_MAX: usize = 256;
const OVERALL_BURST: u32 = 120;
const OVERALL_REFILL_EVERY: Duration = Duration::from_millis(500);
const E2E_RATE_BURST: u32 = 200;
const E2E_REFILL_EVERY: Duration = Duration::from_millis(100);
const E2E_OVERALL_BURST: u32 = 400;
const E2E_OVERALL_REFILL_EVERY: Duration = Duration::from_millis(50);

/// The buckets of one class of messages (`text/plain` and the like, or the E2E types).
struct Limits {
    burst: u32,
    every: Duration,
    overall_burst: u32,
    overall_every: Duration,
    senders: VecDeque<(String, Bucket)>,
    overall: Bucket,
}

impl Limits {
    fn new(burst: u32, every: Duration, overall_burst: u32, overall_every: Duration) -> Limits {
        Limits {
            burst,
            every,
            overall_burst,
            overall_every,
            senders: VecDeque::new(),
            overall: Bucket::full(overall_burst, Instant::now()),
        }
    }

    /// True when `sender` (already an [`identity`]) and the class as a whole have a token; one is
    /// taken from each. A sender without a token is refused before the overall bucket is touched.
    fn take(&mut self, sender: String, now: Instant) -> bool {
        let mut bucket = match self.senders.iter().position(|(id, _)| *id == sender) {
            Some(at) => self.senders.remove(at).map(|(_, bucket)| bucket),
            None => None,
        }
        .unwrap_or_else(|| Bucket::full(self.burst, now));
        // The most recently used bucket goes last, the least recently used is forgotten first.
        let own = bucket.take(self.burst, self.every, now);
        if self.senders.len() >= SENDERS_MAX {
            self.senders.pop_front();
        }
        self.senders.push_back((sender, bucket));
        own && self
            .overall
            .take(self.overall_burst, self.overall_every, now)
    }
}

/// A token bucket.
struct Bucket {
    tokens: u32,
    refilled: Instant,
}

impl Bucket {
    fn full(burst: u32, now: Instant) -> Bucket {
        Bucket {
            tokens: burst,
            refilled: now,
        }
    }

    /// Refill up to `burst` by the time passed, then take one token if there is one.
    fn take(&mut self, burst: u32, every: Duration, now: Instant) -> bool {
        let gained = now.saturating_duration_since(self.refilled).as_nanos() / every.as_nanos();
        if gained > 0 {
            let gained = u32::try_from(gained).unwrap_or(u32::MAX);
            self.tokens = self.tokens.saturating_add(gained).min(burst);
            self.refilled += every * gained;
        }
        if self.tokens == 0 {
            return false;
        }
        self.tokens -= 1;
        true
    }
}

/// Who a From URI names for the rate limit: its peer (`user@host`, see [`normalise_peer`]); a
/// URI that names no peer is told apart by [`fallback_identity`].
fn identity(uri: &str) -> String {
    normalise_peer(uri, "").unwrap_or_else(|_| fallback_identity(uri))
}

/// A URI that names no peer (no user part, an odd host or user): `scheme:user@host`, lower-cased,
/// without URI parameters, headers, port or password, so that varying them makes no new sender.
fn fallback_identity(uri: &str) -> String {
    // Headers come last in a URI and may hold an '@' of their own: cut them off first.
    let uri = &uri[..uri.find('?').unwrap_or(uri.len())];
    let (scheme, rest) = uri.split_once(':').unwrap_or(("", uri));
    let (user, host) = match rest.rsplit_once('@') {
        Some((user, host)) => (Some(user), host),
        None => (None, rest),
    };
    let end = |s: &str, stops: &[char]| s.find(stops).unwrap_or(s.len());
    let host = if host.starts_with('[') {
        // An IPv6 literal: up to the closing bracket.
        &host[..host.find(']').map_or(host.len(), |at| at + 1)]
    } else {
        &host[..end(host, &[';', '?', ':'])]
    };
    let mut id = format!("{scheme}:");
    if let Some(user) = user {
        id.push_str(&user[..end(user, &[';', ':'])]);
        id.push('@');
    }
    id.push_str(host);
    id.to_lowercase()
}

/// What the phone does with a MESSAGE that comes to it: the checks of the plan, in order (source,
/// size, type, rate), the answer, and the event.
pub(crate) struct Inbound {
    allow: Vec<MediaType>,
    /// The only address a MESSAGE is taken from: where the phone's REGISTER went.
    registrar: Arc<Mutex<Option<SocketAddr>>>,
    reliable: bool,
    text: Limits,
    e2e: Limits,
    events: mpsc::UnboundedSender<PhoneEvent>,
}

/// Text from the wire for an event: a control character becomes `?`.
fn plain(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { '?' } else { c })
        .collect()
}

impl Inbound {
    pub(crate) fn new(
        allow: Vec<MediaType>,
        registrar: Arc<Mutex<Option<SocketAddr>>>,
        reliable: bool,
        events: mpsc::UnboundedSender<PhoneEvent>,
    ) -> Inbound {
        Inbound {
            allow,
            registrar,
            reliable,
            text: Limits::new(
                RATE_BURST,
                REFILL_EVERY,
                OVERALL_BURST,
                OVERALL_REFILL_EVERY,
            ),
            e2e: Limits::new(
                E2E_RATE_BURST,
                E2E_REFILL_EVERY,
                E2E_OVERALL_BURST,
                E2E_OVERALL_REFILL_EVERY,
            ),
            events,
        }
    }

    /// True when `sender` (a From URI) has a token in the bucket of its class (E2E or not).
    fn take_token(&mut self, sender: &str, e2e: bool, now: Instant) -> bool {
        let sender = identity(sender);
        if e2e {
            self.e2e.take(sender, now)
        } else {
            self.text.take(sender, now)
        }
    }

    /// Answer `request` (a MESSAGE that came from `from`) and tell its event.
    pub(crate) fn receive(&mut self, request: &Request, from: SocketAddr, tx: &ServerTx) {
        let registrar = *self.registrar.lock().unwrap_or_else(|e| e.into_inner());
        if registrar != Some(from) {
            tx.respond(Response::for_request(request, 403, "Forbidden"));
            return;
        }
        // A text/plain body that is an envelope is judged by its inner type; the envelope itself
        // only has to pass as text/plain (size and charset checks included).
        let envelope = request
            .headers
            .get("Content-Type")
            .and_then(|v| MediaType::parse(v).ok())
            .filter(|ct| ct.essence() == "text/plain")
            .and_then(|_| envelope::unwrap(&request.body));
        if request.body.is_empty() {
            tx.respond(Response::for_request(request, 400, "Bad Request"));
            return;
        }
        let mut outer = self.allow.clone();
        if envelope.is_some() {
            outer.extend(default_message_types());
        }
        if let Err(refusal) = check_incoming(request, &outer, self.reliable) {
            tx.respond(refusal);
            return;
        }
        let Ok(sender) = request.headers.from() else {
            tx.respond(Response::for_request(request, 400, "Bad Request"));
            return;
        };
        let uri = plain(sender.uri.as_str());
        let e2e = matches!(&envelope, Some(Ok((inner, _))) if E2E_MESSAGE_TYPES.contains(&inner.essence().as_str()));
        if !self.take_token(&uri, e2e, Instant::now()) {
            let mut busy = Response::for_request(request, 503, "Service Unavailable");
            let every = if e2e { E2E_REFILL_EVERY } else { REFILL_EVERY };
            busy.headers
                .push("Retry-After", every.as_secs().max(1).to_string());
            tx.respond(busy);
            return;
        }
        let (content_type, body) = match envelope {
            None => (
                plain(request.headers.get("Content-Type").unwrap_or_default()),
                request.body.to_vec(),
            ),
            Some(Err(_)) => {
                tx.respond(Response::for_request(request, 400, "Bad Request"));
                return;
            }
            Some(Ok((_, data))) if data.is_empty() => {
                tx.respond(Response::for_request(request, 400, "Bad Request"));
                return;
            }
            Some(Ok((inner, data))) => {
                // The same checks as for any message, on a request that carries the inner type.
                let mut headers = Headers::new();
                for (name, value) in request.headers.iter() {
                    if !name.eq_ignore_ascii_case("Content-Type")
                        && !name.eq_ignore_ascii_case("Content-Length")
                    {
                        headers.push(name, value);
                    }
                }
                headers.push("Content-Type", inner.to_string());
                let unwrapped = Request {
                    method: request.method.clone(),
                    uri: request.uri.clone(),
                    headers,
                    body: data.clone().into(),
                };
                if let Err(refusal) = check_incoming(&unwrapped, &self.allow, self.reliable) {
                    tx.respond(refusal);
                    return;
                }
                (plain(&inner.to_string()), data)
            }
        };
        tx.respond(Response::for_request(request, 200, "OK"));
        let _ = self.events.send(PhoneEvent::MessageReceived {
            from: uri,
            display_name: sender.display_name.as_deref().map(plain),
            content_type,
            body,
            date: request.headers.get("Date").map(plain),
        });
    }
}

/// The far end took the message: the status of its final 2xx response.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MessageAccepted {
    pub status: u16,
}

/// A message that was not sent or not accepted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessageError {
    /// The final status of a refusal; `None` on a timeout, a lost transport or a message that was never sent.
    pub status: Option<u16>,
    pub reason: String,
}

impl fmt::Display for MessageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.status {
            Some(status) => write!(f, "message refused: {status} {}", self.reason),
            None => write!(f, "message not sent: {}", self.reason),
        }
    }
}

impl std::error::Error for MessageError {}

impl MessageError {
    fn unsent(reason: String) -> MessageError {
        MessageError {
            status: None,
            reason,
        }
    }
}

impl From<TxError> for MessageError {
    fn from(e: TxError) -> Self {
        MessageError::unsent(e.to_string())
    }
}

/// True when `value` can sit in a URI inside `<>` on one header line.
fn fit_for_a_uri(value: &str) -> bool {
    !has_control_char(value) && !value.contains(|c: char| c.is_whitespace() || c == '<' || c == '>')
}

/// The request URI for `target`: a `sip:` or `sips:` URI as it is, `user@host` with the scheme
/// added, and a bare user at the account's domain.
fn target_uri(target: &str, domain: &str) -> String {
    if target.starts_with("sip:") || target.starts_with("sips:") {
        target.to_string()
    } else if target.contains('@') {
        format!("sip:{target}")
    } else {
        format!("sip:{target}@{}", uri_host(domain))
    }
}

impl Client {
    /// Send one pager-mode MESSAGE from `account` to `target`. A type other than `text/plain`
    /// goes in the envelope (see [`wire_form`]).
    pub async fn send_message(
        &self,
        account: &Account,
        target: &str,
        content_type: &MediaType,
        body: &[u8],
    ) -> Result<MessageAccepted, MessageError> {
        let (content_type, body) = wire_form(content_type, body);
        self.send_wire(account, target, &content_type, &body).await
    }

    /// Send a MESSAGE whose type and body are already as they go on the wire.
    pub(crate) async fn send_wire(
        &self,
        account: &Account,
        target: &str,
        content_type: &MediaType,
        body: &[u8],
    ) -> Result<MessageAccepted, MessageError> {
        for (field, value) in [
            ("target", target),
            ("user", account.user.as_str()),
            ("domain", account.domain.as_str()),
        ] {
            if !fit_for_a_uri(value) {
                return Err(MessageError::unsent(format!(
                    "{field} holds a control character, whitespace, '<' or '>'"
                )));
            }
        }
        let (host, port) = account.server();
        let proxy = resolve(&host, port, self.driver.local_addr())
            .await
            .map_err(|e| MessageError::unsent(format!("cannot resolve {host}: {e}")))?;
        let to_uri = target_uri(target, &account.domain);
        let from = Address {
            display_name: None,
            uri: Uri::new(format!(
                "sip:{}@{}",
                account.user,
                uri_host(&account.domain)
            )),
            params: Vec::new(),
        };
        let ids = Ids::new();
        let call_id = format!("{}@{}", ids.next(), self.driver.local_addr().ip());
        let build = |cseq: u32| {
            message_request(
                &from,
                &to_uri,
                &call_id,
                cseq,
                content_type,
                body,
                self.driver.is_reliable(),
            )
            .map_err(|e| MessageError::unsent(e.to_string()))
        };
        let mut response = self
            .driver
            .send_request(build(1)?, proxy)
            .await
            .map_err(MessageError::from)?;
        if matches!(response.status, 401 | 407) {
            // One retry with the credentials; a second challenge is final.
            let proxy_auth = response.status == 407;
            let challenges = if proxy_auth {
                response.headers.proxy_authenticate()
            } else {
                response.headers.www_authenticate()
            };
            let challenge = challenges
                .ok()
                .and_then(|all| all.iter().find_map(|c| DigestChallenge::try_from(c).ok()));
            if let Some(challenge) = challenge {
                let credentials = Credentials {
                    username: account.user.clone(),
                    password: account.password.clone(),
                };
                let value = authorize(
                    &challenge,
                    &credentials,
                    &Method::Message,
                    &Uri::new(to_uri.clone()),
                    &ids.next(),
                    1,
                )
                .map_err(|e| MessageError::unsent(e.to_string()))?;
                let mut retry = build(2)?;
                let name = if proxy_auth {
                    "Proxy-Authorization"
                } else {
                    "Authorization"
                };
                retry.headers.push(name, value);
                response = self
                    .driver
                    .send_request(retry, proxy)
                    .await
                    .map_err(MessageError::from)?;
            }
        }
        if (200..300).contains(&response.status) {
            Ok(MessageAccepted {
                status: response.status,
            })
        } else {
            Err(MessageError {
                status: Some(response.status),
                reason: response.reason,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inbound() -> Inbound {
        let (events, _) = mpsc::unbounded_channel();
        Inbound::new(Vec::new(), Arc::default(), true, events)
    }

    #[test]
    fn a_target_that_names_a_host_keeps_it_and_one_that_does_not_gets_the_domain() {
        assert_eq!(target_uri("1202", "pbx.example"), "sip:1202@pbx.example");
        assert_eq!(
            target_uri("1202@127.0.0.1", "127.0.0.1"),
            "sip:1202@127.0.0.1"
        );
        assert_eq!(target_uri("1202", "2001:db8::1"), "sip:1202@[2001:db8::1]");
        assert_eq!(target_uri("sip:a@b", "pbx.example"), "sip:a@b");
        assert_eq!(target_uri("sips:a@b", "pbx.example"), "sips:a@b");
    }

    #[test]
    fn a_sender_that_varies_the_parameters_of_its_uri_is_still_throttled_at_the_31st() {
        let (mut inbound, now) = (inbound(), Instant::now());
        let uris = (1..=40).map(|n| format!("sip:1201@host;x={n}"));
        let answers: Vec<bool> = uris.map(|u| inbound.take_token(&u, false, now)).collect();
        assert_eq!(answers.iter().filter(|ok| **ok).count(), 30, "{answers:?}");
        assert!(answers[..30].iter().all(|ok| *ok) && answers[30..].iter().all(|ok| !*ok));
        // Case, port and scheme-less user parts do not make another sender either.
        assert!(!inbound.take_token("SIP:1201@HOST:5070;tag=a?h=b", false, now));
    }

    #[test]
    fn a_from_that_names_no_peer_and_varies_its_parameters_is_still_throttled_at_the_31st() {
        // normalise_peer refuses each of these: no user part, a host with an underscore.
        for base in ["sip:pbx.test", "sip:1201@my_host"] {
            let (mut inbound, now) = (inbound(), Instant::now());
            let granted = (1..=40)
                .filter(|n| inbound.take_token(&format!("{base};x={n}"), false, now))
                .count();
            assert_eq!(granted, 30, "{base}");
        }
        // An '@' inside the headers is not the user part's: the headers are cut off first.
        let (mut inbound, now) = (inbound(), Instant::now());
        let granted = (1..=40)
            .filter(|n| inbound.take_token(&format!("sip:pbx.test?h={n}@evil"), false, now))
            .count();
        assert_eq!(granted, 30);
    }

    #[test]
    fn the_overall_bucket_throttles_the_121st_message_from_121_different_users() {
        let (mut inbound, now) = (inbound(), Instant::now());
        let answers: Vec<bool> = (1..=121)
            .map(|n| inbound.take_token(&format!("sip:{n}@host"), false, now))
            .collect();
        assert!(answers[..120].iter().all(|ok| *ok), "{answers:?}");
        assert!(!answers[120]);
        // One token comes back after half a second.
        assert!(inbound.take_token("sip:122@host", false, now + Duration::from_millis(500)));
        assert!(!inbound.take_token("sip:123@host", false, now + Duration::from_millis(500)));
    }

    #[test]
    fn a_throttled_sender_that_keeps_trying_stays_throttled_after_256_other_senders_appear() {
        let (mut inbound, start) = (inbound(), Instant::now());
        assert!((0..30).all(|_| inbound.take_token("sip:1201@host", false, start)));
        assert!(!inbound.take_token("sip:1201@host", false, start));
        // 256 others within 1.3 s (the throttled sender gets no token back in under 2 s), while
        // it keeps trying.
        for n in 0..256u32 {
            let at = start + Duration::from_millis(5 * u64::from(n));
            inbound.take_token(&format!("sip:other{n}@host"), false, at);
            if n % 8 == 0 {
                assert!(
                    !inbound.take_token("sip:1201@host", false, at),
                    "after {n} others"
                );
            }
        }
        let end = start + Duration::from_millis(1300);
        assert!(
            !inbound.take_token("sip:1201@host", false, end),
            "after all 256 others"
        );
    }
}
