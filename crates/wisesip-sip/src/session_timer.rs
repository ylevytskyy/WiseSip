//! Session timers (RFC 4028) for a [`Call`](crate::call::Call): the header fields, the
//! negotiation of the interval and of who refreshes, and the arithmetic of when a refresh or the
//! expiry is due. Sans-IO: time comes in as an `Instant`.

use crate::message::Headers;
use std::time::{Duration, Instant};

/// The smallest interval RFC 4028 allows on the wire (section 4), and the default `Min-SE`
/// (section 5).
pub const MIN_SE: u32 = 90;

/// What a call asks of the session timer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionTimerConfig {
    /// The session interval we ask for, in seconds. 0 means no session timer: no timer header
    /// is sent and a request's timer is not taken up.
    pub interval: u32,
    /// The smallest interval we take, in seconds: our `Min-SE`. [`MIN_SE`] unless a test
    /// needs a shorter session than the protocol allows.
    pub min_se: u32,
}

impl SessionTimerConfig {
    /// Ask for `interval` seconds, with the protocol's `Min-SE` of 90.
    pub const fn new(interval: u32) -> Self {
        SessionTimerConfig {
            interval,
            min_se: MIN_SE,
        }
    }
}

/// The header fields of a session refresh request that asks for `interval` seconds, with
/// `min_se` as the smallest interval we take (RFC 4028 section 7.1).
pub(crate) fn request_headers(interval: u32, min_se: u32) -> Vec<(&'static str, String)> {
    vec![
        ("Supported", "timer".to_string()),
        ("Session-Expires", interval.to_string()),
        ("Min-SE", min_se.to_string()),
    ]
}

/// The `refresher` parameter of `Session-Expires`: who of the request's two parties refreshes.
/// `Uac` is the sender of the request, `Uas` its receiver, so for a response the meaning is the
/// request's, not the response's sender's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refresher {
    Uac,
    Uas,
}

/// A `Session-Expires` header field value (RFC 4028 section 4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionExpires {
    /// The session interval in seconds.
    pub interval: u32,
    pub refresher: Option<Refresher>,
}

/// The `Session-Expires` of a message, in its long or its compact form `x`. `None` when there is
/// none or its value is not a number of seconds.
pub fn session_expires(headers: &Headers) -> Option<SessionExpires> {
    let (_, value) = headers.iter().find(|(name, _)| {
        name.eq_ignore_ascii_case("Session-Expires") || *name == "x" || *name == "X"
    })?;
    let mut parts = value.split(';');
    let interval = parts.next()?.trim().parse().ok()?;
    let refresher = parts.find_map(|param| {
        let (name, value) = param.split_once('=')?;
        if !name.trim().eq_ignore_ascii_case("refresher") {
            return None;
        }
        match value.trim().to_ascii_lowercase().as_str() {
            "uac" => Some(Refresher::Uac),
            "uas" => Some(Refresher::Uas),
            _ => None,
        }
    });
    Some(SessionExpires {
        interval,
        refresher,
    })
}

/// Which side of the dialog does something.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Local,
    Remote,
}

/// Who refreshes the session, as the call reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefreshBy {
    /// We send the refreshes.
    Local,
    /// The far end does.
    Remote,
    /// There is no session timer.
    None,
}

impl RefreshBy {
    /// `local`, `remote` or `none`.
    pub fn as_str(self) -> &'static str {
        match self {
            RefreshBy::Local => "local",
            RefreshBy::Remote => "remote",
            RefreshBy::None => "none",
        }
    }
}

/// What a call and its far end settled on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Agreed {
    pub interval: u32,
    pub refresher: Side,
}

/// What the 2xx to a session refresh request that we sent settles (RFC 4028 section 7.2).
/// `current` is the agreement until now, which a response without a `refresher` leaves as it
/// is. No `Session-Expires`, or one under our `Min-SE`, means no session timer.
pub(crate) fn settle_from_2xx(
    headers: &Headers,
    config: SessionTimerConfig,
    current: Option<Agreed>,
) -> Option<Agreed> {
    let se = session_expires(headers)?;
    if se.interval == 0 || se.interval < config.min_se {
        return None;
    }
    let refresher = match se.refresher {
        Some(Refresher::Uac) => Side::Local,
        Some(Refresher::Uas) => Side::Remote,
        None => current.map_or(Side::Local, |c| c.refresher),
    };
    Some(Agreed {
        interval: se.interval,
        refresher,
    })
}

/// What a request makes of the session timer on the side that answers it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Offer {
    /// No timer: not asked for, not supported by the sender, or not on our side.
    None,
    /// The interval is under the smallest we take: 422 with this `Min-SE`.
    TooSmall { min_se: u32 },
    /// A timer to run, as the 2xx has to state it.
    Timer { interval: u32, refresher: Refresher },
}

/// Whether the message lists the option tag `timer` in `Supported`, in either spelling of the
/// header field.
fn supports_timer(headers: &Headers) -> bool {
    headers
        .get_all("Supported")
        .flat_map(|value| value.split(','))
        .any(|tag| tag.trim().eq_ignore_ascii_case("timer"))
}

/// The `Min-SE` of a message, in seconds.
pub(crate) fn min_se(headers: &Headers) -> Option<u32> {
    headers
        .get("Min-SE")?
        .split(';')
        .next()?
        .trim()
        .parse()
        .ok()
}

/// What a request that we receive makes of the timer, with `ours` the setting of our side
/// (RFC 4028 section 9 and Table 2). The caller is taken to refresh unless it names the answerer.
/// The interval is the request's, lowered to ours when ours is smaller but not below the larger of
/// our `min_se` and the request's `Min-SE`, and never raised; one under that floor is refused.
pub(crate) fn answer_request(headers: &Headers, ours: Option<SessionTimerConfig>) -> Offer {
    let Some(ours) = ours.filter(|t| t.interval > 0) else {
        return Offer::None;
    };
    if !supports_timer(headers) {
        return Offer::None;
    }
    let Some(se) = session_expires(headers) else {
        return Offer::None;
    };
    let floor = ours.min_se.max(min_se(headers).unwrap_or(0));
    if se.interval < floor {
        return Offer::TooSmall { min_se: floor };
    }
    Offer::Timer {
        interval: se.interval.min(ours.interval).max(floor),
        refresher: se.refresher.unwrap_or(Refresher::Uac),
    }
}

impl Refresher {
    fn token(self) -> &'static str {
        match self {
            Refresher::Uac => "uac",
            Refresher::Uas => "uas",
        }
    }
}

/// A `Session-Expires` value as it goes on the wire.
pub(crate) fn session_expires_value(interval: u32, refresher: Refresher) -> String {
    format!("{interval};refresher={}", refresher.token())
}

/// The header fields of a 2xx that takes up a timer (RFC 4028 section 9): `Require: timer`,
/// which the caller needs to see who refreshes, and the interval with its refresher.
pub(crate) fn response_headers(interval: u32, refresher: Refresher) -> Vec<(&'static str, String)> {
    vec![
        (
            "Session-Expires",
            session_expires_value(interval, refresher),
        ),
        ("Require", "timer".to_string()),
    ]
}

/// The session timer a call runs, and the instant its interval started.
#[derive(Debug, Default)]
pub(crate) struct Session {
    /// What we ask for; `None` when the call runs no timer of its own accord.
    config: Option<SessionTimerConfig>,
    pub agreed: Option<Agreed>,
    since: Option<Instant>,
    /// The largest `Min-SE` the far end has asked for.
    learned_min_se: u32,
    /// Not before this instant is the next refresh due, after one failed.
    retry_at: Option<Instant>,
}

impl Session {
    pub fn new(config: Option<SessionTimerConfig>) -> Self {
        Session {
            config: config.filter(|c| c.interval > 0),
            agreed: None,
            since: None,
            learned_min_se: 0,
            retry_at: None,
        }
    }

    pub fn config(&self) -> Option<SessionTimerConfig> {
        self.config
    }

    /// The far end asked for at least `min_se` seconds, in a request or in a 422: our later
    /// requests carry the largest such value (RFC 4028 section 7.4).
    pub fn learn_min_se(&mut self, min_se: u32) {
        self.learned_min_se = self.learned_min_se.max(min_se);
    }

    /// The header fields of a re-INVITE of ours (RFC 4028 section 7.4): that we support the
    /// timer, and while one runs its interval and who refreshes, seen from the request, where we
    /// are the `uac`.
    pub fn reinvite_headers(&self) -> Vec<(&'static str, String)> {
        let Some(config) = self.config else {
            return Vec::new();
        };
        let mut headers = vec![("Supported", "timer".to_string())];
        if let Some(agreed) = self.agreed {
            let refresher = match agreed.refresher {
                Side::Local => Refresher::Uac,
                Side::Remote => Refresher::Uas,
            };
            let min_se = config.min_se.max(self.learned_min_se);
            let interval = agreed.interval.max(min_se);
            headers.push((
                "Session-Expires",
                session_expires_value(interval, refresher),
            ));
            headers.push(("Min-SE", min_se.to_string()));
        }
        headers
    }

    /// Take `agreed` as the session's terms, with the interval starting at `now`; with no `now`
    /// it starts at the first instant [`anchor`](Self::anchor) is given.
    pub fn set(&mut self, agreed: Option<Agreed>, now: Option<Instant>) {
        self.agreed = agreed;
        self.since = now.filter(|_| agreed.is_some());
        self.retry_at = None;
    }

    /// Start an interval that [`set`](Self::set) left without a start.
    pub fn anchor(&mut self, now: Instant) {
        if self.agreed.is_some() && self.since.is_none() {
            self.since = Some(now);
        }
    }

    /// When the refresher's refresh is due: half the interval after it started (RFC 4028
    /// section 7.2), or later when a refresh has failed since.
    pub fn refresh_at(&self) -> Option<Instant> {
        let agreed = self.agreed.filter(|a| a.refresher == Side::Local)?;
        let at = self.since? + Duration::from_secs(u64::from(agreed.interval)) / 2;
        Some(self.retry_at.map_or(at, |retry| retry.max(at)))
    }

    /// A refresh failed at `now` without ending the call, and the session did not move on: try
    /// again halfway to the instant the far end gives up (`expires_at`'s margin, not the full
    /// interval: with 90 s it gives up at 60 s), or a second later once that has passed (section
    /// 10 asks not to repeat a refresh at once).
    pub fn refresh_failed(&mut self, now: Instant) {
        let (Some(agreed), Some(since)) = (self.agreed, self.since) else {
            return;
        };
        let interval = Duration::from_secs(u64::from(agreed.interval));
        let margin = (interval / 3).min(Duration::from_secs(32));
        let gives_up = since + interval - margin;
        let wait = (gives_up.saturating_duration_since(now) / 2).max(Duration::from_secs(1));
        self.retry_at = Some(now + wait);
    }

    /// When the side that does not refresh gives up: the interval less the smaller of 32 s and a
    /// third of it (RFC 4028 section 10).
    pub fn expires_at(&self) -> Option<Instant> {
        let agreed = self.agreed.filter(|a| a.refresher == Side::Remote)?;
        let interval = Duration::from_secs(u64::from(agreed.interval));
        let margin = (interval / 3).min(Duration::from_secs(32));
        Some(self.since? + interval - margin)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn local_refresher(interval: u32, start: Instant) -> Session {
        let mut session = Session::new(Some(SessionTimerConfig::new(interval)));
        session.set(
            Some(Agreed {
                interval,
                refresher: Side::Local,
            }),
            Some(start),
        );
        session
    }

    #[test]
    fn a_refused_refresh_at_the_shortest_interval_is_tried_again_before_the_far_end_gives_up() {
        let start = Instant::now();
        let mut session = local_refresher(90, start);
        let first = session.refresh_at().unwrap();
        assert_eq!(first, start + Duration::from_secs(45));
        // The far end, as the one that does not refresh, gives up 30 s before the 90 (a third of
        // the interval is under 32 s): RFC 4028 section 10.
        let gives_up = start + Duration::from_secs(60);
        session.refresh_failed(first);
        let retry = session.refresh_at().unwrap();
        assert!(retry > first, "not at once");
        assert!(
            retry < gives_up,
            "the retry is {:?} after the start",
            retry - start
        );
        // And again, should that one fail too.
        session.refresh_failed(retry);
        assert!(session.refresh_at().unwrap() < gives_up);
    }
}
