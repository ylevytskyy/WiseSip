//! Sans-IO REGISTER state machine (RFC 3261 section 10): builds the request, answers one
//! 401/407 challenge per request, reports the outcome and schedules the refresh.
//!
//! The caller owns the clock, the transport and randomness: Call-ID, From tag and cnonce are
//! passed in, `Via` is left to the transport layer.

use crate::{
    Method, Request, Response, Uri,
    digest::{
        Credentials, DigestChallenge, DigestError, authorize, authorize_ha1_raw, has_control_char,
    },
    uri_host,
};
use bytes::Bytes;
use std::time::{Duration, Instant};

/// A refresh is never scheduled sooner than this after the 200 that granted it.
const MIN_REFRESH: Duration = Duration::from_secs(1);

/// Everything a registration needs. `domain` is the registrar (it is also the request-URI);
/// `contact_host` is the reachable `host:port` that goes into Contact.
#[derive(Debug, Clone)]
pub struct RegistrationConfig {
    pub user: String,
    pub password: String,
    pub domain: String,
    pub contact_host: String,
    pub call_id: String,
    pub from_tag: String,
    pub cnonce: String,
    /// The `Expires` value to request, in seconds.
    pub expires: u32,
}

/// What the machine wants after a response.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegistrationEvent {
    /// Send this request (the same registration, with credentials).
    Send(Request),
    Registered {
        expires: u32,
    },
    Failed {
        status: u16,
        reason: String,
    },
}

/// A registration cannot be built from this configuration.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RegistrationError {
    #[error("{0} contains a control character")]
    ControlCharacter(&'static str),
}

#[derive(Debug)]
pub struct Registration {
    cfg: RegistrationConfig,
    cseq: u32,
    /// The last request went out with credentials; a further challenge is final.
    authenticated: bool,
    /// The last request built was an unregister.
    unregistering: bool,
    refresh_at: Option<Instant>,
    /// Answer challenges from this HA1 instead of `cfg.password`.
    ha1: Option<Ha1>,
    /// Where the registrar saw the last request that it granted come from.
    seen: Option<String>,
    /// Addresses of the time before a move, to be taken back with the next registration.
    left: Vec<String>,
}

/// An HA1 that stays out of debug output.
#[derive(Clone)]
struct Ha1(String);

impl std::fmt::Debug for Ha1 {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Ha1(<hidden>)")
    }
}

impl Registration {
    pub fn new(cfg: RegistrationConfig) -> Result<Self, RegistrationError> {
        let fields = [
            ("user", &cfg.user),
            ("domain", &cfg.domain),
            ("contact_host", &cfg.contact_host),
            ("call_id", &cfg.call_id),
            ("from_tag", &cfg.from_tag),
            ("cnonce", &cfg.cnonce),
        ];
        if let Some((name, _)) = fields.iter().find(|(_, v)| has_control_char(v)) {
            return Err(RegistrationError::ControlCharacter(name));
        }
        Ok(Registration {
            cfg,
            cseq: 0,
            authenticated: false,
            unregistering: false,
            refresh_at: None,
            ha1: None,
            seen: None,
            left: Vec::new(),
        })
    }

    /// Answer challenges from `ha1` (the hash of `user:realm:password` in the challenge's
    /// algorithm, lower-case hex) instead of `cfg.password`, which is then not used.
    pub fn with_ha1(mut self, ha1: String) -> Self {
        self.ha1 = Some(Ha1(ha1));
        self
    }

    /// Start a REGISTER cycle (first registration, or a refresh by hand).
    pub fn register(&mut self, _now: Instant) -> Request {
        self.begin(self.cfg.expires, false)
    }

    /// Be at `contact_host` from the next request on, and take back the address there was: the one
    /// that was given, and the one that the registrar saw, which may be what it kept (behind a NAT).
    /// Until it does so, calls may go there.
    pub fn move_to(&mut self, contact_host: String) -> Result<(), RegistrationError> {
        if has_control_char(&contact_host) {
            return Err(RegistrationError::ControlCharacter("contact_host"));
        }
        let old = std::mem::replace(&mut self.cfg.contact_host, contact_host);
        let parameters = old.split_once(';').map_or("", |(_, all)| all);
        let seen = self.seen.take().map(|seen| match parameters {
            "" => seen,
            _ => format!("{seen};{parameters}"),
        });
        for left in [Some(old), seen].into_iter().flatten() {
            if !self.left.contains(&left) {
                self.left.push(left);
            }
        }
        let here = &self.cfg.contact_host;
        self.left.retain(|left| left != here);
        Ok(())
    }

    /// Build the unregister (`Expires: 0`) and cancel any pending refresh.
    pub fn unregister(&mut self, _now: Instant) -> Request {
        self.begin(0, true)
    }

    /// When the next refresh is due: 90% of the granted `expires` after the 200.
    pub fn next_refresh(&self) -> Option<Instant> {
        self.refresh_at
    }

    /// The refresh REGISTER, once, when `now` has reached [`next_refresh`](Self::next_refresh).
    pub fn poll_refresh(&mut self, now: Instant) -> Option<Request> {
        if self.refresh_at.is_some_and(|at| now >= at) {
            return Some(self.begin(self.cfg.expires, false));
        }
        None
    }

    /// Feed the final response to the last request.
    pub fn handle_response(&mut self, resp: &Response, now: Instant) -> RegistrationEvent {
        match resp.status {
            200..=299 => {
                if self.unregistering {
                    return RegistrationEvent::Registered { expires: 0 };
                }
                let expires = granted_expires(resp, &self.cfg).unwrap_or(self.cfg.expires);
                if expires == 0 && self.cfg.expires > 0 {
                    self.refresh_at = None;
                    return RegistrationEvent::Failed {
                        status: resp.status,
                        reason: "registrar granted Expires 0 to a registration".into(),
                    };
                }
                let after = (Duration::from_secs(u64::from(expires)) * 9 / 10).max(MIN_REFRESH);
                self.refresh_at = Some(now + after);
                self.left.clear();
                self.seen = seen_at(resp);
                RegistrationEvent::Registered { expires }
            }
            401 | 407 if !self.authenticated => match self.answer(resp) {
                Ok(request) => RegistrationEvent::Send(request),
                Err(Some(reason)) => RegistrationEvent::Failed {
                    status: resp.status,
                    reason,
                },
                Err(None) => failed(resp),
            },
            _ => failed(resp),
        }
    }

    fn aor(&self) -> String {
        format!("sip:{}@{}", self.cfg.user, uri_host(&self.cfg.domain))
    }

    fn begin(&mut self, expires: u32, unregistering: bool) -> Request {
        self.authenticated = false;
        self.unregistering = unregistering;
        self.refresh_at = None;
        self.build(expires)
    }

    fn build(&mut self, expires: u32) -> Request {
        self.cseq += 1;
        let aor = self.aor();
        let mut h = crate::Headers::new();
        h.push("From", format!("<{aor}>;tag={}", self.cfg.from_tag));
        h.push("To", format!("<{aor}>"));
        h.push("Call-ID", self.cfg.call_id.clone());
        h.push("CSeq", format!("{} REGISTER", self.cseq));
        h.push("Max-Forwards", "70");
        h.push(
            "Contact",
            format!("<sip:{}@{}>", self.cfg.user, self.cfg.contact_host),
        );
        for left in &self.left {
            h.push(
                "Contact",
                format!("<sip:{}@{left}>;expires=0", self.cfg.user),
            );
        }
        h.push("Expires", expires.to_string());
        h.push("Content-Length", "0");
        Request {
            method: Method::Register,
            uri: Uri::new(format!("sip:{}", uri_host(&self.cfg.domain))),
            headers: h,
            body: Bytes::new(),
        }
    }

    /// Rebuild the last request with the challenge's credentials and a new CSeq.
    /// `Err(Some(reason))` explains a refusal; `Err(None)` means no usable challenge.
    fn answer(&mut self, resp: &Response) -> Result<Request, Option<String>> {
        let proxy = resp.status == 407;
        let challenges = if proxy {
            resp.headers.proxy_authenticate()
        } else {
            resp.headers.www_authenticate()
        }
        .map_err(|_| None)?;
        let challenge = challenges
            .iter()
            .filter(|c| c.scheme.eq_ignore_ascii_case("Digest"))
            .find_map(|c| DigestChallenge::try_from(c).ok())
            .ok_or(None)?;
        let expires = if self.unregistering {
            0
        } else {
            self.cfg.expires
        };
        let mut request = self.build(expires);
        let value = match &self.ha1 {
            Some(Ha1(ha1)) => authorize_ha1_raw(
                &challenge,
                &self.cfg.user,
                ha1,
                request.method.as_str(),
                request.uri.as_str(),
                &self.cfg.cnonce,
                1,
            ),
            None => authorize(
                &challenge,
                &Credentials {
                    username: self.cfg.user.clone(),
                    password: self.cfg.password.clone(),
                },
                &request.method,
                &request.uri,
                &self.cfg.cnonce,
                1,
            ),
        }
        .map_err(|e| match e {
            DigestError::ControlCharacter(f) => Some(format!("challenge {e} ({f})")),
            _ => None,
        })?;
        request.headers.push(
            if proxy {
                "Proxy-Authorization"
            } else {
                "Authorization"
            },
            value,
        );
        self.authenticated = true;
        Ok(request)
    }
}

fn failed(resp: &Response) -> RegistrationEvent {
    RegistrationEvent::Failed {
        status: resp.status,
        reason: resp.reason.clone(),
    }
}

/// Where the request that `resp` answers was seen to come from (RFC 3581), when that is said.
fn seen_at(resp: &Response) -> Option<String> {
    let vias = resp.headers.via().ok()?;
    let ours = vias.first()?;
    let parameter = |wanted: &str| {
        let mut all = ours.params.iter();
        let found = all.find(|(name, _)| name.eq_ignore_ascii_case(wanted))?;
        found.1.as_deref().map(str::trim)
    };
    let port: u16 = parameter("rport")?.parse().ok()?;
    let ip = parameter("received")?.trim_matches(['[', ']']);
    Some(std::net::SocketAddr::new(ip.parse().ok()?, port).to_string())
}

/// The lifetime the registrar granted: the `expires` parameter of our Contact (or, when the
/// registrar rewrote the address, the only contact), else the `Expires` header.
fn granted_expires(resp: &Response, cfg: &RegistrationConfig) -> Option<u32> {
    let contacts = resp.headers.contact().unwrap_or_default();
    let ours = format!("@{}", cfg.contact_host);
    let mine = contacts
        .iter()
        .find(|c| c.uri.as_str().ends_with(&ours))
        .or(if contacts.len() == 1 {
            contacts.first()
        } else {
            None
        });
    let from_contact = mine.and_then(|c| {
        c.params
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case("expires"))
            .and_then(|(_, v)| v.as_deref()?.trim().parse().ok())
    });
    from_contact.or_else(|| resp.headers.get("Expires")?.trim().parse().ok())
}
