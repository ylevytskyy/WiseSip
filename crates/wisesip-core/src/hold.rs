//! What a call in progress does when it is put on hold, or puts itself on hold: answer the far
//! end's re-offers (RFC 3264 section 8) and stop or start our media as the new directions say;
//! send our own hold and resume as re-INVITEs and apply the answers. Both call loops, the
//! caller's and the listener's, use this one path.

use crate::client::sleep_until;
use crate::driver::{Driver, ServerTx, TxError};
use crate::ice::{Moved, Restart, Turn, renewed};
use crate::media::{FarEnd, Mark, MediaHandle};
use crate::moving::NewPlace;
use crate::path::Standing;
use crate::srtp::{AUDIO_LOST_AFTER, Srtp, StreamKeys, VIDEO_LOST_AFTER};
use crate::video::{VideoHandle, VideoReport};
use std::{
    collections::VecDeque,
    future::poll_fn,
    net::SocketAddr,
    task::Poll,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::sync::{mpsc, watch};
use wisesip_audio::stream::StreamStats;
use wisesip_sdp::{
    AgreedKeys, CallNegotiated, Direction, IceChosen, IceDescription, InlineKey, LocalAudio,
    LocalVideo, MediaKind, SessionDescription, accept_call_answer, answer_call_limited, as_offer,
    has_unusable_video_keys, move_to, reoffer, say_chosen, set_version, without_ice,
};
use wisesip_sip::{
    Method, Request, Response, SipMessage,
    call::{Call, InDialogEvent, ReinviteEvent},
};

/// How long a hold or resume that cannot go out yet (a re-INVITE of the far end is unfinished)
/// waits before it looks again.
const RETRY_EVERY: Duration = Duration::from_millis(50);
/// How long a session refresh waits that is due while the far end does not know where we are.
const REFRESH_LATER: Duration = Duration::from_secs(1);

/// Whether `direction`, ours, lets us send.
pub(crate) fn sends(direction: Direction) -> bool {
    matches!(direction, Direction::SendRecv | Direction::SendOnly)
}

fn stream_keys(
    agreed: Option<&AgreedKeys>,
    direction: Direction,
    patience: Duration,
    held: bool,
    unacknowledged: bool,
) -> Option<StreamKeys> {
    Some(StreamKeys {
        agreed: agreed?.clone(),
        patience: matches!(direction, Direction::SendRecv | Direction::RecvOnly)
            .then_some(patience),
        held,
        unacknowledged,
    })
}

/// Take an ACK of the far end to `call`. When it is for our answer to a re-INVITE, the streams may
/// begin a new handshake from now on.
pub(crate) fn acknowledge(
    call: &mut Call,
    ack: &Request,
    media: &MediaHandle,
    video: Option<&VideoHandle>,
) {
    if call.handle_ack(ack) {
        media.acknowledged();
        video.inspect(|video| video.acknowledged());
    }
}

/// A number that varies from call to call, for the wait after a 491 (RFC 3261 section 14.1).
fn random() -> u32 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.subsec_nanos())
}

/// What a re-offer did to the call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Change {
    /// We sent before, and now no stream may send.
    Hold,
    /// The reverse.
    Resume,
}

/// What came of a request from the far end during the call.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Served {
    /// The request ended the call (a BYE in our dialog).
    pub ended: bool,
    /// A re-INVITE that held or resumed the call.
    pub change: Option<Change>,
}

/// The far end's holds, as the report counts them.
#[derive(Debug, Clone, Copy, Default)]
struct RemoteHolds {
    /// Holds accepted.
    count: u32,
    /// RTP packets we sent while held, in holds that have ended.
    rtp_sent: u64,
    /// While held: the RTP packets sent (audio and video) when our 200 to the hold went out.
    held_at: Option<u64>,
}

/// Which of our two re-INVITEs is next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Step {
    Hold,
    Resume,
}

/// What a re-INVITE of ours is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sent {
    /// Our hold or our resume.
    Own(Step),
    /// A session refresh (RFC 4028): the last description again, nothing changed.
    Refresh,
    /// We are in another network.
    Move,
}

/// Where we are, for the far end.
enum Whereabouts {
    /// Where it was told last.
    Told,
    /// Nowhere: no connection leads to it.
    Away,
    /// In another network, where the streams have no sockets yet.
    Arrived,
    /// There, and it is to be told at this time.
    At(Box<NewPlace>, tokio::time::Instant),
}

/// What stays of our side of a call in another network, and where the far end receives each stream
/// that has no ICE.
pub(crate) struct Stays {
    pub(crate) audio: LocalAudio,
    pub(crate) video: Option<LocalVideo>,
    pub(crate) far: [Option<SocketAddr>; 2],
}

/// Our re-INVITE that has no final response yet.
struct Inflight {
    sent: Sent,
    /// What we offered, and the same with all candidates.
    offer: SessionDescription,
    whole: SessionDescription,
    /// When it counts as unanswered: 64*T1 after it went out. A provisional response stops the
    /// transaction's own timer (RFC 3261 section 17.1.1.2), so this one is ours.
    unanswered_at: tokio::time::Instant,
}

type Updates = mpsc::UnboundedReceiver<Result<Response, TxError>>;

/// How many re-INVITEs of ours are listened to after their 2xx. A far end takes no re-INVITE
/// before it has the ACK of the last one (RFC 3261 section 14.2), so the ACK that is missing is
/// the newest's: the others are for a far end that does not keep to that.
const ACKNOWLEDGED: usize = 16;

/// The re-INVITEs of ours that got their 2xx, the oldest first: the ACK of each, and its
/// responses. The far end repeats its 2xx until it has the ACK, for 64*T1 at most, whatever
/// else has been sent meanwhile; the driver hands the repeats on for that long, and then closes
/// the channel.
#[derive(Default)]
struct Acknowledged(VecDeque<(Request, Updates)>);

impl Acknowledged {
    fn push(&mut self, ack: Request, repeats: Updates) {
        if self.0.len() == ACKNOWLEDGED {
            self.0.pop_front();
        }
        self.0.push_back((ack, repeats));
    }

    /// The ACK to send again, for a 2xx that came again; never ready without one.
    async fn next(&mut self) -> Request {
        poll_fn(|cx| {
            let mut i = 0;
            while let Some((ack, repeats)) = self.0.get_mut(i) {
                match repeats.poll_recv(cx) {
                    Poll::Ready(Some(Ok(response))) if is_acknowledged_by(&response, ack) => {
                        return Poll::Ready(ack.clone());
                    }
                    Poll::Ready(Some(_)) => {}
                    Poll::Ready(None) => drop(self.0.remove(i)),
                    Poll::Pending => i += 1,
                }
            }
            Poll::Pending
        })
        .await
    }
}

/// Whether `response` is a 2xx to the INVITE that `ack` acknowledges.
fn is_acknowledged_by(response: &Response, ack: &Request) -> bool {
    let (Ok(of), Ok(acked)) = (response.headers.cseq(), ack.headers.cseq()) else {
        return false;
    };
    (200..300).contains(&response.status) && of.method == Method::Invite && of.seq == acked.seq
}

/// What a re-INVITE of ours has brought.
pub(crate) enum Heard {
    /// A response to the one that is unanswered; an error is its transaction giving up.
    Update(Result<Response, TxError>),
    /// The 2xx of an earlier one came again: send this ACK, its own, again.
    Repeat(Request),
}

/// The next update from `responses`; never ready when there is no channel.
async fn recv(responses: &mut Option<Updates>) -> Option<Result<Response, TxError>> {
    match responses {
        Some(responses) => responses.recv().await,
        None => std::future::pending().await,
    }
}

/// How long our re-INVITE may go without a final response, on `driver`'s timers.
fn unanswered_at(driver: &Driver) -> tokio::time::Instant {
    tokio::time::Instant::now() + driver.timers().t1 * 64
}

/// Our own holds, as the report counts them, and what drives the next re-INVITE.
struct OwnHolds {
    /// How long we stay on hold, from the 2xx to the hold to the resume going out.
    hold_for: Duration,
    /// The re-INVITE that goes out next, and when; `None` once there is none to send. A session
    /// refresh is never in here: it goes out when the call says one is due.
    next: Option<(Step, tokio::time::Instant)>,
    inflight: Option<Inflight>,
    /// The responses to the latest re-INVITE of ours, until its 2xx.
    responses: Option<Updates>,
    acknowledged: Acknowledged,
    /// Whether the re-INVITE in `next` has been refused with 491 once already.
    glared: bool,
    /// What a Bridge last asked for while the hold or resume in `inflight` was out.
    wanted: Option<Step>,
    /// Our hold was asked for on command: no resume is scheduled, and the call stays held until
    /// a resume that is asked for succeeds.
    on_demand: bool,
    /// While we hold: when the 2xx to our hold arrived and the RTP packets sent by then.
    held_since: Option<(Instant, u64)>,
    /// Holds the far end accepted.
    count: u32,
    /// Milliseconds, 2xx to 2xx, in holds that have ended.
    ms: u64,
    /// RTP packets sent in them.
    rtp_sent: u64,
}

/// What came of a response to a re-INVITE of ours.
#[derive(Debug)]
pub(crate) enum Own {
    /// Nothing the call has to act on.
    Nothing,
    /// The far end accepted our hold: no stream sends.
    Held,
    /// The far end accepted our resume.
    Resumed,
    /// The hold or the resume failed and the call goes on as it was.
    Failed { status: u16 },
    /// The call is over (481, 408, no answer): send `bye`. `refresh` says the re-INVITE was a
    /// session refresh, not our hold or resume.
    Ended {
        status: u16,
        bye: Request,
        refresh: bool,
    },
}

/// The hold fields of a call that has ended, for the report.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct HoldReport {
    pub holds: u32,
    pub hold_ms: u64,
    pub hold_rtp_sent: u64,
    pub remote_holds: u32,
    pub remote_hold_rtp_sent: u64,
    pub rtp_received_after_resume: u64,
    pub video_decoded_after_resume: u64,
}

/// What a re-INVITE of the far end does to the keys of a stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KeyChange {
    /// Nothing that asks for a new key of ours in the description.
    None,
    /// The far end has a new key, or goes over from DTLS to keys in the description, where a key
    /// of ours may have been in use before.
    New,
    /// It uses its old key in another suite. What it sent before could be cut to the tag of
    /// the new suite and sent again.
    Unsafe,
}

fn key_change(old: Option<&AgreedKeys>, new: Option<&AgreedKeys>) -> KeyChange {
    match (old, new) {
        (Some(AgreedKeys::Sdes(old)), Some(AgreedKeys::Sdes(new))) => {
            if old.remote != new.remote {
                KeyChange::New
            } else if old.suite != new.suite {
                KeyChange::Unsafe
            } else {
                KeyChange::None
            }
        }
        (Some(AgreedKeys::Dtls(_)), Some(AgreedKeys::Sdes(_))) => KeyChange::New,
        _ => KeyChange::None,
    }
}

/// Where the far end receives a stream.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Place {
    At(SocketAddr),
    /// Where ICE says, for this user name of the far end; the address in its description may change
    /// to that of the chosen pair.
    Ice(String),
}

/// Where the far end receives audio and video, as `agreed` has it.
fn places_of(agreed: &CallNegotiated) -> [Option<Place>; 2] {
    let [audio, video] = ice_of(agreed).map(|ufrag| ufrag.map(Place::Ice));
    let video_at = agreed.video.as_ref().map(|video| video.remote);
    [
        audio.or(Some(Place::At(agreed.audio.remote))),
        video.or(video_at.map(Place::At)),
    ]
}

/// What a description of ours says of the pairs that ICE chose for the audio and the video; `None`
/// for a stream that names all its candidates, or has none.
type Pairs = [Option<IceChosen>; 2];

/// ICE does not begin again.
const NONE: [Option<Turn>; 2] = [None, None];

fn pairs_of(media: &MediaHandle, video: Option<&VideoHandle>) -> Pairs {
    let of = |standing: &watch::Receiver<Standing>| standing.borrow().chosen.clone();
    [
        of(&media.standing),
        video.and_then(|video| of(&video.standing)),
    ]
}

fn say_pairs(description: &mut SessionDescription, pairs: &Pairs) {
    for (kind, chose) in [MediaKind::Audio, MediaKind::Video].into_iter().zip(pairs) {
        if let Some(chose) = chose {
            say_chosen(description, kind, chose);
        }
    }
}

/// The far end's ICE user name, new with every start of ICE.
fn ice_of(agreed: &CallNegotiated) -> [Option<String>; 2] {
    let ufrag = |ice: Option<&IceDescription>| ice.map(|ice| ice.ufrag.clone());
    let video = agreed.video.as_ref();
    [
        ufrag(agreed.audio.ice.as_ref()),
        ufrag(video.and_then(|video| video.ice.as_ref())),
    ]
}

/// The state a call needs to answer the far end's re-INVITEs and to send its own.
pub(crate) struct Reoffers {
    local: LocalAudio,
    local_video: Option<LocalVideo>,
    /// The last description we sent, offer or answer.
    last_sent: SessionDescription,
    /// The same with all candidates, where `last_sent` names the pairs of ICE only: the next one is
    /// made of this, since ICE may be over by then.
    whole: SessionDescription,
    /// Whether `last_sent` is a seed that differs from what went on the wire under its
    /// version (the caller's offer, cut down to what the answer took).
    unsent: bool,
    /// Whether the far end lets any of our streams send, after the last re-offer.
    sending: bool,
    /// Where the far end receives audio and video, after the last re-offer: a re-INVITE that
    /// leaves these and our directions as they were is a session refresh.
    places: [Option<Place>; 2],
    /// Where new keys of ours come from; `None` when we do not encrypt.
    srtp: Option<Srtp>,
    /// The keys the audio and the video run on. Once there are keys the call stays encrypted.
    crypto: Option<AgreedKeys>,
    video_crypto: Option<AgreedKeys>,
    /// The ICE user name of the far end while the audio, or the video, goes where ICE says.
    ice: [Option<String>; 2],
    /// The far end has taken the video out of the call.
    video_removed: bool,
    /// Session refreshes of ours that were answered with a 2xx.
    refreshes_sent: u32,
    /// Re-INVITEs of the far end that changed nothing.
    refreshes_received: u32,
    /// A refresh of ours met a 491: it waits until then.
    refresh_after: Option<Instant>,
    remote: RemoteHolds,
    own: OwnHolds,
    whereabouts: Whereabouts,
    /// The counters at the last resume, ours or the far end's.
    resumed: Option<Mark>,
}

impl Reoffers {
    /// `local` and `local_video` are where we receive, as first offered or answered; `first` is
    /// that offer or answer; `agreed` is what it settled. We hold at `hold_at` (if any) for
    /// `hold_for`.
    pub(crate) fn new(
        local: LocalAudio,
        local_video: Option<LocalVideo>,
        first: SessionDescription,
        agreed: &CallNegotiated,
        hold_at: Option<Instant>,
        hold_for: Duration,
    ) -> Reoffers {
        Reoffers {
            local,
            local_video,
            whole: first.clone(),
            last_sent: first,
            unsent: false,
            sending: sends(agreed.audio.direction),
            places: places_of(agreed),
            srtp: None,
            crypto: agreed.audio.crypto.clone(),
            video_crypto: agreed.video.as_ref().and_then(|v| v.crypto.clone()),
            ice: ice_of(agreed),
            video_removed: false,
            refreshes_sent: 0,
            refreshes_received: 0,
            refresh_after: None,
            remote: RemoteHolds::default(),
            own: OwnHolds {
                hold_for,
                next: hold_at.map(|at| (Step::Hold, tokio::time::Instant::from_std(at))),
                inflight: None,
                responses: None,
                acknowledged: Acknowledged::default(),
                glared: false,
                wanted: None,
                on_demand: false,
                held_since: None,
                count: 0,
                ms: 0,
                rtp_sent: 0,
            },
            whereabouts: Whereabouts::Told,
            resumed: None,
        }
    }

    /// Nothing reaches the far end, and no answer comes any more. What we wanted of it waits, and is
    /// asked for once it knows where we are.
    pub(crate) fn lost(&mut self, media: &MediaHandle, video: Option<&VideoHandle>) {
        self.whereabouts = Whereabouts::Away;
        self.own.responses = None;
        self.own.acknowledged = Acknowledged::default();
        let wanted = self.own.wanted.take();
        let Some(Sent::Own(step)) = self.own.inflight.take().map(|sent| sent.sent) else {
            return;
        };
        if step == Step::Hold {
            media.holding(false);
            video.inspect(|video| video.holding(false));
        }
        // Else it is still what comes next: only its answer would have taken it from there.
        if wanted.is_some_and(|wanted| wanted != step) {
            self.drop_next();
        }
    }

    /// There is a connection in another network. What the streams' new sockets are for.
    pub(crate) fn arrived(&mut self, media: &MediaHandle, video: Option<&VideoHandle>) -> Stays {
        self.lost(media, video);
        self.whereabouts = Whereabouts::Arrived;
        Stays {
            audio: self.local.clone(),
            video: self.local_video.clone(),
            far: self.described(),
        }
    }

    /// Tell the far end that we are at `place`.
    pub(crate) fn go_to(&mut self, place: NewPlace) {
        self.whereabouts = Whereabouts::At(Box::new(place), tokio::time::Instant::now());
    }

    /// Where the far end receives the streams that have no ICE.
    fn described(&self) -> [Option<SocketAddr>; 2] {
        [0, 1].map(|of| match &self.places[of] {
            Some(Place::At(remote)) => Some(*remote),
            _ => None,
        })
    }

    /// Take new keys of ours from `srtp`, when the far end changes its own.
    pub(crate) fn with_srtp(mut self, srtp: Option<Srtp>) -> Reoffers {
        self.srtp = srtp;
        self
    }

    /// The session refreshes of the call so far: ours that were answered, and the far end's.
    pub(crate) fn refreshes(&self) -> (u32, u32) {
        (self.refreshes_sent, self.refreshes_received)
    }

    /// True while the call is on hold, the far end's or ours: from our 200 to the far end's hold
    /// until our 200 to its resume, and from the 2xx to our hold until the 2xx to our resume. Our
    /// own hold counts only while a resume is still to come (`own.next`), or when it was asked
    /// for on command, which waits for a resume that is asked for: a scheduled hold whose resume
    /// failed for good leaves the call as it was, and the media limit applies again.
    pub(crate) fn held(&self) -> bool {
        self.remote.held_at.is_some()
            || (self.own.held_since.is_some() && (self.own.next.is_some() || self.own.on_demand))
    }

    /// Whether our hold is in effect, and whether the far end's is.
    pub(crate) fn holds(&self) -> (bool, bool) {
        (self.own.held_since.is_some(), self.remote.held_at.is_some())
    }

    /// Ask for our hold or our resume now. Ignored, with `false`, while a re-INVITE of ours is
    /// in flight and when the call is already in that state. The re-INVITE goes out at the next
    /// look at [`due`](Reoffers::due), and so after the one that tells of a new network.
    pub(crate) fn request(&mut self, step: Step) -> bool {
        let waits = matches!(&self.own.inflight, Some(i) if i.sent != Sent::Move);
        !waits && self.ask(step)
    }

    /// The state a Bridge wants now: held, or not. The latest one wins. It is never refused:
    /// - While a session refresh of ours is in flight, or what tells of a new network, the
    ///   re-INVITE waits, and goes out as soon as that has ended, answered or refused. (One never answered ends the call.)
    /// - One that waits, for that or for its time (`not_before`, or after a 491), is replaced;
    ///   when the call is in the state already, it is dropped and nothing is sent.
    /// - A hold or resume of ours that has gone out is not taken back. What comes of it is told,
    ///   and the Bridge looks again; but it is not sent again after a 491 if it is not wanted.
    pub(crate) fn follow(&mut self, hold: bool, not_before: Option<Instant>) {
        let step = if hold { Step::Hold } else { Step::Resume };
        if matches!(&self.own.inflight, Some(i) if matches!(i.sent, Sent::Own(_))) {
            self.own.wanted = Some(step);
        } else if self.own.held_since.is_some() == hold {
            self.drop_next();
        } else if self.own.next.is_none_or(|(next, _)| next != step) {
            self.ask(step);
            if let (Some((_, at)), Some(not_before)) = (&mut self.own.next, not_before) {
                *at = (*at).max(tokio::time::Instant::from_std(not_before));
            }
        }
    }

    /// Nothing of ours is to be sent: the call stays as it is.
    fn drop_next(&mut self) {
        self.own.next = None;
        // A hold asked for that never took effect is nothing to wait for a resume of.
        if self.own.held_since.is_none() {
            self.own.on_demand = false;
        }
    }

    fn ask(&mut self, step: Step) -> bool {
        let holding = self.own.held_since.is_some();
        if holding == (step == Step::Hold) {
            return false;
        }
        if step == Step::Hold {
            self.own.on_demand = true;
        }
        self.own.glared = false;
        self.own.next = Some((step, tokio::time::Instant::now()));
        true
    }

    /// Whether a re-INVITE of ours has no final response yet: a hold or resume asked for now is
    /// refused ([`request`](Reoffers::request) says `false`) for that reason, not because the
    /// call is already in the state asked for.
    pub(crate) fn in_flight(&self) -> bool {
        self.own.inflight.is_some()
    }

    /// When the next re-INVITE of ours is due, if there is one and none is in flight.
    pub(crate) fn due(&self) -> Option<tokio::time::Instant> {
        if self.own.inflight.is_some() {
            return None;
        }
        match &self.whereabouts {
            Whereabouts::Told => self.own.next.map(|(_, at)| at),
            Whereabouts::Away | Whereabouts::Arrived => None,
            // First of all: nothing is heard before it.
            Whereabouts::At(_, at) => Some(*at),
        }
    }

    /// Send the re-INVITE that says where we are now.
    fn start_move(&mut self, call: &mut Call, driver: &Driver, peer: SocketAddr) {
        let far = self.described().map(|at| at.map(|at| at.ip()));
        let Whereabouts::At(place, at) = &mut self.whereabouts else {
            return;
        };
        let direction = match self.own.held_since {
            Some(_) => Direction::SendOnly,
            None => Direction::SendRecv,
        };
        let mut offer = reoffer(&self.whole, direction, None);
        let video = place.video.as_ref().map(|(_, local)| local);
        move_to(&mut offer, &place.audio.1, video, far);
        let request = match call.may_reinvite() {
            true => call.reinvite(offer.to_bytes().into()).ok(),
            false => None,
        };
        let Some(request) = request else {
            *at = tokio::time::Instant::now() + RETRY_EVERY;
            return;
        };
        self.own.responses = Some(driver.send_invite(request, peer));
        self.own.inflight = Some(Inflight {
            sent: Sent::Move,
            whole: offer.clone(),
            offer,
            unanswered_at: unanswered_at(driver),
        });
    }

    /// Send our next re-INVITE to `peer` if `call` allows one now, else look again soon.
    pub(crate) fn start(
        &mut self,
        call: &mut Call,
        driver: &Driver,
        peer: SocketAddr,
        media: &MediaHandle,
        video: Option<&VideoHandle>,
    ) {
        if matches!(self.whereabouts, Whereabouts::At(..)) {
            return self.start_move(call, driver, peer);
        }
        let Some((step, _)) = self.own.next else {
            return;
        };
        let direction = match step {
            Step::Hold => Direction::SendOnly,
            Step::Resume => Direction::SendRecv,
        };
        let whole = reoffer(&self.whole, direction, None);
        let mut offer = whole.clone();
        say_pairs(&mut offer, &pairs_of(media, video));
        let request = if call.may_reinvite() {
            call.reinvite(offer.to_bytes().into()).ok()
        } else {
            None
        };
        match request {
            Some(request) => {
                self.own.wanted = None;
                if step == Step::Hold {
                    media.holding(true);
                    video.inspect(|video| video.holding(true));
                }
                self.own.responses = Some(driver.send_invite(request, peer));
                self.own.inflight = Some(Inflight {
                    sent: Sent::Own(step),
                    offer,
                    whole,
                    unanswered_at: unanswered_at(driver),
                });
            }
            None => self.own.next = Some((step, tokio::time::Instant::now() + RETRY_EVERY)),
        }
    }

    /// Say that the description this was seeded with is not what we sent first: `on_wire` is.
    /// The first description that goes out after it gets the next `o=` version (RFC 3264
    /// section 8), unless the two are the same.
    pub(crate) fn seeded_from(&mut self, on_wire: &SessionDescription) {
        self.unsent = self.last_sent != *on_wire;
    }

    /// The body of a session refresh: the last description again, byte for byte. A seed that
    /// has not been on the wire goes out with the version above its own, as the description
    /// it replaces went out under that one. So does an answer that named our DTLS role, which an
    /// offer does not, and the first description that names the `pairs` of ICE.
    /// The second is the same with all candidates.
    fn refresh_body(&self, pairs: &Pairs) -> (SessionDescription, SessionDescription) {
        let mut whole = self.whole.clone();
        as_offer(&mut whole);
        let mut body = whole.clone();
        say_pairs(&mut body, pairs);
        if self.unsent || body != self.last_sent {
            body.origin.session_version = body.origin.session_version.saturating_add(1);
        }
        whole.origin = body.origin.clone();
        (body, whole)
    }

    /// Send a session refresh to `peer` if `call` says one is due at `now` (RFC 4028 section 7.4):
    /// the last description again, with the same `o=` version, so no media changes. It waits
    /// while a re-INVITE of either side is unfinished.
    pub(crate) fn refresh(
        &mut self,
        call: &mut Call,
        driver: &Driver,
        peer: SocketAddr,
        now: Instant,
        media: &MediaHandle,
        video: Option<&VideoHandle>,
    ) {
        if self.refresh_after.is_some_and(|after| now < after) || !call.session_refresh_due(now) {
            return;
        }
        if !matches!(self.whereabouts, Whereabouts::Told) {
            self.refresh_after = Some(now + REFRESH_LATER);
            return;
        }
        let (body, whole) = self.refresh_body(&pairs_of(media, video));
        let Ok(request) = call.reinvite(body.to_bytes().into()) else {
            return;
        };
        self.refresh_after = None;
        self.own.responses = Some(driver.send_invite(request, peer));
        self.own.inflight = Some(Inflight {
            sent: Sent::Refresh,
            offer: body,
            whole,
            unanswered_at: unanswered_at(driver),
        });
    }

    /// `wake`, the call's next timer. When that timer is only the refresh the call keeps saying
    /// is due while it waits out a 491, it is put off to when the refresh may go again; every
    /// other timer of the call (repeats of a 2xx, the ACK timeout) is left as it is.
    pub(crate) fn wake(
        &self,
        wake: Option<Instant>,
        call: &mut Call,
        now: Instant,
    ) -> Option<Instant> {
        match (wake, self.refresh_after) {
            // A refresh that is due is the call's timer only while no re-INVITE is in
            // progress; with one, `wake` belongs to that transaction.
            (Some(at), Some(after))
                if now < after && at < after && call.session_refresh_due(now) =>
            {
                Some(after)
            }
            (wake, _) => wake,
        }
    }

    /// The next response to our latest re-INVITE, or a repeat of the 2xx of one before; never
    /// ready when there is none. A re-INVITE that has had no final response for 64*T1 is
    /// answered with [`TxError::Timeout`].
    pub(crate) async fn next_response(&mut self) -> Heard {
        loop {
            let unanswered = self.own.inflight.as_ref().map(|i| i.unanswered_at);
            tokio::select! {
                update = recv(&mut self.own.responses) => match update {
                    Some(update) => return Heard::Update(update),
                    None => self.own.responses = None,
                },
                ack = self.own.acknowledged.next() => return Heard::Repeat(ack),
                () = sleep_until(unanswered) => return Heard::Update(Err(TxError::Timeout)),
            }
        }
    }

    /// Act on what [`next_response`](Self::next_response) heard.
    pub(crate) async fn settle(
        &mut self,
        heard: Heard,
        call: &mut Call,
        driver: &Driver,
        peer: SocketAddr,
        media: &MediaHandle,
        video: Option<&VideoHandle>,
    ) -> Own {
        let at = Instant::now();
        let update = match heard {
            Heard::Update(update) => update,
            Heard::Repeat(ack) => {
                driver.send_stateless(SipMessage::Request(ack), peer);
                return Own::Nothing;
            }
        };
        if matches!(&update, Err(e) if driver.is_between(e)) {
            self.lost(media, video);
            return Own::Nothing;
        }
        let event = match update {
            Ok(response) => call.handle_reinvite_response_at(&response, random(), at),
            Err(_) => call.reinvite_timed_out(),
        };
        let refused = matches!(
            event,
            ReinviteEvent::Glare { .. } | ReinviteEvent::Rejected { .. }
        );
        if refused && matches!(&self.own.inflight, Some(i) if i.sent == Sent::Own(Step::Hold)) {
            media.holding(false);
            video.inspect(|video| video.holding(false));
        }
        match event {
            ReinviteEvent::Ignored => Own::Nothing,
            ReinviteEvent::ResendAck(ack) => {
                driver.send_stateless(SipMessage::Request(ack), peer);
                Own::Nothing
            }
            ReinviteEvent::Glare { wait } => {
                let step = self.own.inflight.take().map(|sent| sent.sent);
                match step {
                    // A refresh goes again after the wait, as often as it takes.
                    Some(Sent::Refresh) => {
                        self.refresh_after = Some(at + wait);
                        Own::Nothing
                    }
                    Some(Sent::Move) => {
                        if let Whereabouts::At(_, again) = &mut self.whereabouts {
                            *again = tokio::time::Instant::now() + wait;
                        }
                        Own::Nothing
                    }
                    // The opposite has been asked for meanwhile, which is the state there is.
                    Some(Sent::Own(step)) if self.own.wanted.is_some_and(|w| w != step) => {
                        self.drop_next();
                        Own::Nothing
                    }
                    // Once more, after the wait; a second 491 is a failure.
                    Some(Sent::Own(step)) if !self.own.glared => {
                        self.own.glared = true;
                        self.own.next = Some((step, tokio::time::Instant::now() + wait));
                        Own::Nothing
                    }
                    _ => self.give_up(491),
                }
            }
            ReinviteEvent::Rejected { status, .. } => {
                match self.own.inflight.take().map(|sent| sent.sent) {
                    // A refused refresh leaves our hold and resume as they were; the call tries
                    // the refresh again later.
                    Some(Sent::Refresh) => Own::Nothing,
                    // The call ends when it has been silent for too long.
                    Some(Sent::Move) => {
                        tracing::warn!("the far end refuses to go on in the new network: {status}");
                        self.whereabouts = Whereabouts::Told;
                        Own::Nothing
                    }
                    _ => self.give_up(status),
                }
            }
            ReinviteEvent::Ended { status, bye } => {
                let refresh = self
                    .own
                    .inflight
                    .take()
                    .is_some_and(|i| !matches!(i.sent, Sent::Own(_)));
                self.own.next = None;
                Own::Ended {
                    status,
                    bye,
                    refresh,
                }
            }
            ReinviteEvent::Answered { ack, answer } => {
                let Some(sent) = self.own.inflight.take() else {
                    return Own::Nothing;
                };
                // The ACK goes first: the far end hangs up on a 200 that goes unacknowledged,
                // and stopping a stream waits for the stream's thread to finish its picture.
                driver.send_stateless(SipMessage::Request(ack.clone()), peer);
                // It may be lost, and by then a newer re-INVITE may be out.
                if let Some(repeats) = self.own.responses.take() {
                    self.own.acknowledged.push(ack, repeats);
                }
                let agreed = wisesip_sdp::parse(&answer)
                    .ok()
                    .and_then(|answer| accept_call_answer(&sent.offer, &answer).ok())
                    // An encrypted call stays one: a plain answer is as good as none.
                    .filter(|new| self.crypto.is_none() || new.audio.crypto.is_some());
                if matches!(sent.sent, Sent::Own(_)) {
                    self.own.glared = false;
                }
                let own = match sent.sent {
                    Sent::Refresh => {
                        self.direct(agreed.as_ref(), false, NONE, media, video)
                            .await;
                        self.refreshes_sent += 1;
                        Own::Nothing
                    }
                    Sent::Move => {
                        let told = Whereabouts::Told;
                        let turns = match std::mem::replace(&mut self.whereabouts, told) {
                            Whereabouts::At(place, _) if agreed.is_some() => {
                                self.settle_at(*place, agreed.as_ref())
                            }
                            _ => {
                                tracing::warn!("no answer that says how to go on");
                                NONE
                            }
                        };
                        self.direct(agreed.as_ref(), false, turns, media, video)
                            .await;
                        Own::Nothing
                    }
                    Sent::Own(Step::Hold) => {
                        // Holding from here on: no stream sends, whatever the answer says.
                        self.own.held_since = Some((at, 0));
                        let agreed = agreed.as_ref();
                        let mark = self.direct(agreed, false, NONE, media, video).await;
                        self.own.held_since = Some((at, mark.sent));
                        self.own.count += 1;
                        // Asked for on command, the hold has no resume of its own.
                        self.own.next = (!self.own.on_demand).then(|| {
                            (
                                Step::Resume,
                                tokio::time::Instant::from_std(at + self.own.hold_for),
                            )
                        });
                        Own::Held
                    }
                    Sent::Own(Step::Resume) => {
                        let held_since = self.own.held_since.take();
                        let agreed = agreed.as_ref();
                        let mark = self.direct(agreed, false, NONE, media, video).await;
                        if let Some((since, sent_then)) = held_since {
                            self.own.ms += at.duration_since(since).as_millis() as u64;
                            self.own.rtp_sent += mark.sent.saturating_sub(sent_then);
                        }
                        self.resumed = Some(mark);
                        self.own.on_demand = false;
                        self.own.next = None;
                        Own::Resumed
                    }
                };
                (self.last_sent, self.whole) = (sent.offer, sent.whole);
                self.unsent = false;
                if let Some(agreed) = &agreed {
                    self.places = places_of(agreed);
                }
                own
            }
        }
    }

    /// We receive at `place` from now on, as the far end has `agreed`: what that is for the streams.
    fn settle_at(&mut self, place: NewPlace, agreed: Option<&CallNegotiated>) -> [Option<Turn>; 2] {
        let (audio, local) = place.audio;
        let (video, local_video) = place.video.unzip();
        self.local = local;
        self.local_video = local_video;
        let video_agreed = agreed.and_then(|agreed| agreed.video.as_ref());
        let theirs = [
            agreed.and_then(|agreed| agreed.audio.ice.clone()),
            video_agreed.and_then(|video| video.ice.clone()),
        ];
        // A video that the far end has declined keeps the name by which it may come back.
        for (had, theirs) in self.ice.iter_mut().zip(&theirs) {
            *had = theirs.as_ref().map(|ice| ice.ufrag.clone()).or(had.take());
        }
        let [sound, pictures] = theirs;
        let turn = |media, theirs, over| {
            Turn::Moved(Box::new(Moved {
                media,
                theirs,
                over,
            }))
        };
        let gone = video_agreed.is_none();
        [
            Some(turn(audio, sound, false)),
            video.map(|video| turn(video, pictures, gone)),
        ]
    }

    /// Our hold or resume has failed for good: the session stays as it was.
    fn give_up(&mut self, status: u16) -> Own {
        self.drop_next();
        Own::Failed { status }
    }

    /// Point each stream where `agreed` says: send only where the far end lets us and we are not
    /// holding, to the address it names. Without a description we could read, the streams keep
    /// their addresses and what the far end allowed before. Returns the counters (RTP sent,
    /// received and decoded) at the moment the changes took effect. `unacknowledged` says that this
    /// is by an answer of ours, which has yet to go out. `turns` says what becomes of the ICE of each
    /// stream.
    async fn direct(
        &mut self,
        agreed: Option<&CallNegotiated>,
        unacknowledged: bool,
        [turn, new_video_turn]: [Option<Turn>; 2],
        media: &MediaHandle,
        video: Option<&VideoHandle>,
    ) -> Mark {
        let holding = self.own.held_since.is_some();
        let (audio_sends, video_sends) = match agreed {
            Some(agreed) => (
                sends(agreed.audio.direction),
                agreed.video.as_ref().is_some_and(|v| sends(v.direction)),
            ),
            None => (self.sending, self.sending),
        };
        let video_agreed = agreed.and_then(|agreed| agreed.video.as_ref());
        let mut video_turn = None;
        if let Some(agreed) = agreed {
            self.sending = audio_sends || video_sends;
            self.crypto = agreed.audio.crypto.clone();
            if agreed.audio.ice.is_none() {
                self.ice[0] = None;
            }
            let back = std::mem::replace(&mut self.video_removed, video_agreed.is_none());
            // Video that is declined keeps its keys: it may come back with them. Its ICE begins as for
            // a new stream then, with the names that the descriptions have.
            video_turn = match (video_agreed, new_video_turn) {
                (_, Some(Turn::Moved(moved))) => Some(Turn::Moved(moved)),
                (None, _) => Some(Turn::Over),
                (_, Some(turn)) => Some(turn),
                (Some(video), None) if back => self.video_anew(video.ice.as_ref()),
                _ => None,
            };
            if let Some(video) = video_agreed {
                self.video_crypto = video.crypto.clone();
                if video.ice.is_none() {
                    self.ice[1] = None;
                }
            }
        }
        // Each stream first, so that none sends a packet after the 2xx or the 200 goes out.
        let audio = media
            .direct(
                audio_sends && !holding,
                agreed.map(|agreed| FarEnd {
                    remote: agreed.audio.remote,
                    rtcp_mux: agreed.audio.rtcp_mux,
                    ice: agreed.audio.ice.is_some(),
                }),
                agreed.and_then(|agreed| {
                    stream_keys(
                        agreed.audio.crypto.as_ref(),
                        agreed.audio.direction,
                        AUDIO_LOST_AFTER,
                        holding,
                        unacknowledged,
                    )
                }),
                turn,
            )
            .await
            .unwrap_or_default();
        let pictures = match video {
            Some(video) => video
                .direct(
                    video_sends && !holding,
                    video_agreed.map(|v| FarEnd {
                        remote: v.remote,
                        rtcp_mux: v.rtcp_mux,
                        ice: v.ice.is_some(),
                    }),
                    video_agreed.and_then(|v| {
                        stream_keys(
                            v.crypto.as_ref(),
                            v.direction,
                            VIDEO_LOST_AFTER,
                            holding,
                            unacknowledged,
                        )
                    }),
                    self.crypto.is_some(),
                    video_turn,
                )
                .await
                .unwrap_or_default(),
            None => Mark::default(),
        };
        Mark {
            sent: audio.sent + pictures.sent,
            received: audio.received,
            decoded: pictures.decoded,
        }
    }

    /// ICE for the video that the far end has brought back, with what it says of it now.
    fn video_anew(&mut self, theirs: Option<&IceDescription>) -> Option<Turn> {
        let (theirs, had) = (theirs?.clone(), self.ice[1].as_mut()?);
        let ours = self.local_video.as_ref()?.ice.clone()?;
        *had = theirs.ufrag.clone();
        Some(Turn::Again(Box::new(Restart { ours, theirs })))
    }

    /// Answer a request from the far end during the call, on `tx`. An INVITE with an offer is
    /// answered at once, and media is changed before the 200 goes out.
    pub(crate) async fn serve(
        &mut self,
        call: &mut Call,
        request: &Request,
        tx: &ServerTx,
        media: &MediaHandle,
        video: Option<&VideoHandle>,
    ) -> Served {
        let reply = call.handle_request(request);
        if reply.ended {
            // The far end has hung up: nothing is sent after our answer.
            media.end_sending();
        }
        tx.respond(reply.response);
        let Some(InDialogEvent::Reinvite { offer }) = reply.event else {
            return Served {
                ended: reply.ended,
                change: None,
            };
        };
        let change = match self.answer(call, &offer, media, video).await {
            Some((response, change)) => {
                tx.respond(response);
                change
            }
            None => None,
        };
        Served {
            ended: false,
            change,
        }
    }

    /// The final response to the re-INVITE that `call` has waiting, and what it changed.
    async fn answer(
        &mut self,
        call: &mut Call,
        offer: &[u8],
        media: &MediaHandle,
        video: Option<&VideoHandle>,
    ) -> Option<(wisesip_sip::Response, Option<Change>)> {
        // While we hold, the answer says so: the far end's `sendrecv` gets `sendonly`.
        let ours = if self.own.held_since.is_some() {
            Direction::SendOnly
        } else {
            Direction::SendRecv
        };
        // Refused, the call goes on as it was, with the keys it has.
        let agreed = wisesip_sdp::parse(offer)
            .ok()
            .and_then(|offer| self.agree(&offer, ours));
        let Some((mut answer, negotiated, restarts)) = agreed else {
            let refusal = call.refuse_reinvite(488, "Not Acceptable Here").ok()?;
            return Some((refusal, None));
        };
        let mut pairs = pairs_of(media, video);
        for (pair, restart) in pairs.iter_mut().zip(&restarts) {
            // An answer does not say where we send to.
            *pair = pair.take().filter(|_| restart.is_none());
            if let Some(pair) = pair {
                pair.remote = None;
            }
        }
        let mut whole = answer.clone();
        say_pairs(&mut answer, &pairs);
        set_version(&mut answer, Some(&self.last_sent));
        // `last_sent` was never on the wire as it stands: whatever we send now differs from
        // what went out under its version.
        if self.unsent && answer.origin.session_version == self.last_sent.origin.session_version {
            answer.origin.session_version = answer.origin.session_version.saturating_add(1);
        }
        let ok = call
            .answer_reinvite_with(answer.to_bytes().into(), &[], Instant::now())
            .ok()?;
        let was_sending = self.sending;
        let agreed = Some(&negotiated);
        let again = |restart| Turn::Again(Box::new(restart));
        let turns = restarts.map(|restart| restart.map(again));
        let mark = self.direct(agreed, true, turns, media, video).await;
        let change = match (was_sending, self.sending) {
            (true, false) => {
                self.remote.count += 1;
                self.remote.held_at = Some(mark.sent);
                Some(Change::Hold)
            }
            (false, true) if self.remote.held_at.is_some() => {
                let held_at = self.remote.held_at.take().unwrap_or(mark.sent);
                self.remote.rtp_sent += mark.sent.saturating_sub(held_at);
                self.resumed = Some(mark);
                Some(Change::Resume)
            }
            _ => None,
        };
        // A re-INVITE that moves nothing and holds or resumes nothing keeps the session alive.
        let places = places_of(&negotiated);
        if change.is_none() && places == self.places {
            self.refreshes_received += 1;
        }
        self.places = places;
        whole.origin = answer.origin.clone();
        (self.last_sent, self.whole) = (answer, whole);
        self.unsent = false;
        Some((ok, change))
    }

    /// Our answer to the re-INVITE's `offer`, and what it agrees to; `None` when we refuse it.
    ///
    /// An encrypted call stays encrypted, whatever was wanted of it at first. When the far end
    /// has a new key for a stream, so have we: its media may be handled elsewhere now, where
    /// nobody knows how many packets our old key has seen (RFC 4568 section 7.1.4).
    ///
    /// A stream whose ICE the far end begins again gets a new user name and password of ours too, and
    /// is told of with the answer.
    #[allow(clippy::type_complexity)]
    fn agree(
        &mut self,
        offer: &SessionDescription,
        direction: Direction,
    ) -> Option<(SessionDescription, CallNegotiated, [Option<Restart>; 2])> {
        let mut local = self.local.clone();
        let mut local_video = self.local_video.clone();
        if let Some(key) = &mut local.crypto {
            key.optional &= self.crypto.is_none();
            // The role that we have for a stream stays ours: another would be another handshake.
            if let Some(dtls) = &mut key.dtls {
                if let Some(AgreedKeys::Dtls(now)) = &self.crypto {
                    dtls.active = now.active;
                }
                if let Some(AgreedKeys::Dtls(now)) = &self.video_crypto {
                    dtls.video_active = now.active;
                }
            }
        }
        let answer = |offer, local: &LocalAudio, video: Option<&LocalVideo>| {
            answer_call_limited(offer, local, video, direction, Some(&self.last_sent)).ok()
        };
        let plain;
        let mut taken = offer;
        let mut agreed = answer(taken, &local, local_video.as_ref())?;
        // ICE that begins only now is answered without: the stream then goes to the address in the
        // description.
        let theirs = ice_of(&agreed.1);
        let begins = |of: usize| theirs[of].is_some() && self.ice[of].is_none();
        let again =
            [0, 1].map(|of| theirs[of] != self.ice[of] && theirs[of].is_some() && !begins(of));
        if begins(0) || begins(1) {
            plain = without_ice(offer, |line| {
                !begins(usize::from(line.kind == MediaKind::Video))
            });
            taken = &plain;
        }
        let ours = [
            local.ice.as_mut(),
            local_video.as_mut().and_then(|video| video.ice.as_mut()),
        ];
        for ours in ours
            .into_iter()
            .zip(again)
            .filter_map(|(ice, again)| ice.filter(|_| again))
        {
            *ours = renewed(ours).ok()?;
        }
        if begins(0) || begins(1) || again != [false; 2] {
            agreed = answer(taken, &local, local_video.as_ref())?;
        }
        let new = &agreed.1;
        // Video that is declined for keys of a kind we do not take is refused, not dropped.
        if new.video.is_none()
            && self.video_crypto.is_some()
            && local_video
                .as_ref()
                .is_some_and(|video| has_unusable_video_keys(offer, &local, video))
        {
            return None;
        }
        let new_video = new.video.as_ref().and_then(|video| video.crypto.as_ref());
        let changes = [
            key_change(self.crypto.as_ref(), new.audio.crypto.as_ref()),
            key_change(self.video_crypto.as_ref(), new_video),
        ];
        if changes.contains(&KeyChange::Unsafe) {
            return None;
        }
        if changes.contains(&KeyChange::New) {
            let audio = local.crypto.as_mut().map(|key| &mut key.key);
            let video = local_video.as_mut().and_then(|v| v.crypto.as_mut());
            for (change, key) in changes.into_iter().zip([audio, video]) {
                if change == KeyChange::New {
                    *key? = self.new_key()?;
                }
            }
            agreed = answer(taken, &local, local_video.as_ref())?;
            if let (Some(ours), Some(new)) = (&mut self.local.crypto, local.crypto) {
                ours.key = new.key;
            }
        }
        // From here on there is no refusal.
        let (answer, new) = agreed;
        let of_video = |video: &LocalVideo| video.ice.clone();
        let ours = [local.ice.clone(), local_video.as_ref().and_then(of_video)];
        let video = new.video.as_ref().and_then(|video| video.ice.clone());
        let theirs = [new.audio.ice.clone(), video];
        let mut restarts = [None, None];
        for (of, (ours, theirs)) in ours.into_iter().zip(theirs).enumerate() {
            if again[of]
                && let (Some(ours), Some(theirs)) = (ours, theirs)
            {
                self.ice[of] = Some(theirs.ufrag.clone());
                restarts[of] = Some(Restart { ours, theirs });
            }
        }
        self.local.ice = local.ice;
        self.local_video = local_video;
        Some((answer, new, restarts))
    }

    fn new_key(&self) -> Option<InlineKey> {
        let key = self.srtp.as_ref()?.inline_key();
        key.inspect_err(|e| tracing::warn!("no new SRTP key: {e}"))
            .ok()
    }

    /// The hold fields of the report, once the streams have stopped. `sent` is the RTP packets
    /// sent in all (audio and video) when the call ended.
    pub(crate) fn report(
        &self,
        sent: u64,
        audio: &StreamStats,
        video: Option<&VideoReport>,
    ) -> HoldReport {
        let held = self.remote.held_at.map_or(0, |at| sent.saturating_sub(at));
        let (own_ms, own_sent) = self.own.held_since.map_or((0, 0), |(since, then)| {
            (
                since.elapsed().as_millis() as u64,
                sent.saturating_sub(then),
            )
        });
        let after = |now: u64, then: fn(&Mark) -> u64| {
            self.resumed
                .map_or(0, |mark| now.saturating_sub(then(&mark)))
        };
        HoldReport {
            holds: self.own.count,
            hold_ms: self.own.ms + own_ms,
            hold_rtp_sent: self.own.rtp_sent + own_sent,
            remote_holds: self.remote.count,
            remote_hold_rtp_sent: self.remote.rtp_sent + held,
            rtp_received_after_resume: after(audio.received, |mark| mark.received),
            video_decoded_after_resume: video.map_or(0, |video| {
                after(video.stats.frames_decoded, |mark| mark.decoded)
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wisesip_sdp::{AudioFormat, IceCandidate, IceKind, Negotiated, audio_offer, call_offer};

    const NONE_CHOSEN: Pairs = [None, None];

    fn reoffers(seed: SessionDescription) -> Reoffers {
        let local = LocalAudio {
            address: "127.0.0.1".parse().unwrap(),
            port: 4000,
            session_id: 7,
            formats: vec![AudioFormat::Pcmu],
            crypto: None,
            ice: None,
        };
        let agreed = CallNegotiated {
            audio: Negotiated {
                format: AudioFormat::Pcmu,
                payload_type: 0,
                remote: "127.0.0.1:5000".parse().unwrap(),
                direction: Direction::SendRecv,
                event_payload_type: None,
                crypto: None,
                rtcp_mux: false,
                ice: None,
            },
            video: None,
        };
        Reoffers::new(local.clone(), None, seed, &agreed, None, Duration::ZERO)
    }

    /// The far end may have another DTLS role for the video than for the audio; its re-offer, which
    /// leaves both open, gets for each the role that we have.
    #[test]
    fn srtp_reinvite_dtls_keeps_the_role_of_each_stream() {
        let offer = |setups: [&str; 2]| {
            let print = vec!["A1"; 32].join(":");
            let line = |media: &str, setup: &str| {
                format!(
                    "m={media}\r\na=fingerprint:sha-256 {print}\r\na=setup:{setup}\r\na=rtcp-mux\r\n"
                )
            };
            let text = format!(
                "v=0\r\no=- 1 1 IN IP4 127.0.0.1\r\ns=-\r\nc=IN IP4 127.0.0.1\r\nt=0 0\r\n{}{}\
                 a=rtpmap:96 H264/90000\r\n\
                 a=fmtp:96 packetization-mode=1;profile-level-id=42e01f\r\n",
                line("audio 5000 UDP/TLS/RTP/SAVP 0", setups[0]),
                line("video 5002 UDP/TLS/RTP/SAVP 96", setups[1]),
            );
            wisesip_sdp::parse(text.as_bytes()).unwrap()
        };
        let key = |n| InlineKey {
            master_key: [n; 16],
            master_salt: [n; 14],
        };
        let local = LocalAudio {
            address: "127.0.0.1".parse().unwrap(),
            port: 4000,
            session_id: 7,
            formats: vec![AudioFormat::Pcmu],
            crypto: Some(wisesip_sdp::LocalKey {
                key: key(1),
                optional: false,
                dtls: Some(wisesip_sdp::LocalDtls {
                    fingerprint: [0xB2; 32],
                    offered: true,
                    active: true,
                    video_active: true,
                }),
            }),
            ice: None,
        };
        let video = LocalVideo {
            port: 4002,
            crypto: Some(key(2)),
            ice: None,
        };
        let roles = |agreed: &CallNegotiated| {
            let video = agreed.video.as_ref().unwrap();
            [&agreed.audio.crypto, &video.crypto].map(|keys| match keys {
                Some(AgreedKeys::Dtls(peer)) => peer.active,
                other => panic!("{other:?}"),
            })
        };
        for (setups, ours) in [
            (["active", "actpass"], [false, true]),
            (["actpass", "active"], [true, false]),
        ] {
            let direction = Direction::SendRecv;
            let (answer, agreed) =
                answer_call_limited(&offer(setups), &local, Some(&video), direction, None).unwrap();
            assert_eq!(roles(&agreed), ours);
            let (local, video) = (local.clone(), Some(video.clone()));
            let mut call = Reoffers::new(local, video, answer, &agreed, None, Duration::ZERO);
            let (_, agreed, _) = call.agree(&offer(["actpass"; 2]), direction).unwrap();
            assert_eq!(roles(&agreed), ours);
        }
    }

    /// The far end's BYE gets its 200 only once no stream of the call can send any more: not
    /// while the test keeps the sending from stopping.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_bye_is_answered_only_after_the_sending_has_stopped() {
        use crate::{AudioSink, AudioSource, MediaSession};
        use crate::{Incoming, UdpTransport, gate::SendGate};
        use wisesip_sip::call::{CallConfig, CallEvent};
        let loopback = "127.0.0.1:0".parse().unwrap();
        let driver = Driver::start(UdpTransport::bind(loopback).await.unwrap());
        let mut incoming = driver.incoming();
        let far = tokio::net::UdpSocket::bind(loopback).await.unwrap();
        // It hears the driver only: a phone of another test, still leaving, may send to this port,
        // which was that of its proxy.
        far.connect(driver.local_addr()).await.unwrap();
        let config = CallConfig {
            user: "1001".into(),
            password: "pw".into(),
            domain: "127.0.0.1".into(),
            target: "1003".into(),
            contact: wisesip_sip::Uri::new("sip:1001@127.0.0.1:5070"),
            call_id: "c1".into(),
            from_tag: "f1".into(),
            cnonce: "n1".into(),
            session_timer: None,
        };
        let (mut call, invite) = Call::outgoing(config, Vec::new().into()).unwrap();
        let mut ok = Response::for_request(&invite, 200, "OK");
        ok.headers.push("Contact", "<sip:1003@127.0.0.1:5080>");
        let answered = call.handle_response_at(&ok, Instant::now());
        assert!(matches!(answered, CallEvent::Answered { .. }));
        let bye = |n: u32| {
            format!(
                "BYE sip:1001@127.0.0.1 SIP/2.0\r\nVia: SIP/2.0/UDP {};branch=z9hG4bKbye{n}\r\n\
                 From: {}\r\nTo: {}\r\nCall-ID: c1\r\nCSeq: 1 BYE\r\nContent-Length: 0\r\n\r\n",
                far.local_addr().unwrap(),
                ok.headers.get("To").unwrap(),
                invite.headers.get("From").unwrap(),
            )
        };
        // Another one every T1 until it has come: a datagram can be lost, and the driver refuses one
        // that it reads before it knows who listens.
        let taken = async {
            for n in 0.. {
                far.send(bye(n).as_bytes()).await.unwrap();
                let come = tokio::time::timeout(Duration::from_millis(500), incoming.recv());
                if let Ok(come) = come.await {
                    return come;
                }
            }
            None
        };
        let taken = tokio::time::timeout(Duration::from_secs(10), taken).await;
        let Ok(Some(Incoming::Request { request, tx, .. })) = taken else {
            panic!("no request");
        };
        let mut buf = [0u8; 2048];
        while far.try_recv(&mut buf).is_ok() {} // the refusals
        // It sends nothing, so it waits for no gate.
        let negotiated = Negotiated {
            format: AudioFormat::Pcmu,
            payload_type: 0,
            remote: "127.0.0.1:5000".parse().unwrap(),
            direction: Direction::Inactive,
            event_payload_type: None,
            crypto: None,
            rtcp_mux: false,
            ice: None,
        };
        let gate = SendGate::default();
        let media = MediaSession::bind(loopback.ip()).await.unwrap();
        let (source, sink) = (AudioSource::Null, AudioSink::Null);
        let media = media.start_in_call(&negotiated, source, sink, "a@b".into(), gate.clone());
        let mut reoffers = reoffers(audio_offer(&LocalAudio {
            address: loopback.ip(),
            port: 4000,
            session_id: 7,
            formats: vec![AudioFormat::Pcmu],
            crypto: None,
            ice: None,
        }));
        let (held, is_held) = std::sync::mpsc::channel();
        let (release, released) = std::sync::mpsc::channel::<()>();
        let holding = std::thread::spawn(move || {
            gate.pass(|| {
                held.send(()).unwrap();
                let _ = released.recv();
            });
        });
        is_held.recv().unwrap();
        // On a thread that is none of the runtime's: what it waits for keeps no task back.
        let runtime = tokio::runtime::Handle::current();
        let serving = std::thread::spawn(move || {
            let served = reoffers.serve(&mut call, &request, &tx, &media, None);
            runtime.block_on(served).ended
        });
        let stray = tokio::net::UdpSocket::bind(loopback).await.unwrap();
        let far_addr = far.local_addr().unwrap();
        stray.send_to(b"stray", far_addr).await.unwrap();
        let early = tokio::time::timeout(Duration::from_millis(300), far.recv(&mut buf));
        assert!(early.await.is_err(), "answered too early");
        drop(release);
        let answer = tokio::time::timeout(Duration::from_secs(5), far.recv(&mut buf));
        let n = answer.await.expect("an answer").unwrap();
        assert!(buf[..n].starts_with(b"SIP/2.0 200 "));
        holding.join().unwrap();
        assert!(serving.join().unwrap(), "the call has ended");
    }

    #[test]
    fn when_everything_was_accepted_the_first_refresh_is_the_offer_with_its_version() {
        let original = audio_offer(&LocalAudio {
            address: "127.0.0.1".parse().unwrap(),
            port: 4000,
            session_id: 7,
            formats: vec![AudioFormat::Pcmu],
            crypto: None,
            ice: None,
        });
        let mut reoffers = reoffers(original.clone());
        reoffers.seeded_from(&original);
        assert_eq!(reoffers.refresh_body(&NONE_CHOSEN).0, original);
        assert_eq!(
            reoffers.refresh_body(&NONE_CHOSEN).0.to_bytes(),
            original.to_bytes()
        );
    }

    /// The first refresh after ICE has chosen says so, and is new; the next is the same again.
    #[test]
    fn the_refresh_that_first_names_the_pair_is_one_version_up_and_the_next_is_not() {
        let at = |port| SocketAddr::from(([127, 0, 0, 1], port));
        let host = |component, port| IceCandidate {
            foundation: "1".to_string(),
            component,
            priority: 100,
            address: at(port),
            kind: IceKind::Host,
            related: None,
        };
        let ours = |port| IceDescription {
            ufrag: format!("ufrag{port}"),
            password: "a password of more than 22".to_string(),
            candidates: vec![host(1, port), host(2, port + 1)],
            lite: false,
        };
        let audio = LocalAudio {
            address: "127.0.0.1".parse().unwrap(),
            port: 4000,
            session_id: 7,
            formats: vec![AudioFormat::Pcmu],
            crypto: None,
            ice: Some(ours(4000)),
        };
        let video = LocalVideo {
            port: 4002,
            crypto: None,
            ice: Some(ours(4002)),
        };
        let original = call_offer(&audio, &video);
        let mut reoffers = reoffers(original.clone());
        reoffers.seeded_from(&original);
        let pairs = [(4000, 5000), (4002, 5002)].map(|(ours, far)| {
            Some(IceChosen {
                ours: vec![host(1, ours)],
                remote: Some(vec![at(far)]),
            })
        });
        let (first, whole) = reoffers.refresh_body(&pairs);
        let text = String::from_utf8(first.to_bytes()).unwrap();
        for far in [5000, 5002] {
            let says = format!("a=remote-candidates:1 127.0.0.1 {far}\r\n");
            assert!(text.contains(&says), "{text}");
        }
        assert_eq!(text.matches("a=candidate").count(), 2, "{text}");
        assert_eq!(
            first.origin.session_version,
            original.origin.session_version + 1
        );
        (reoffers.last_sent, reoffers.whole) = (first.clone(), whole);
        let (second, _) = reoffers.refresh_body(&pairs);
        assert_eq!(second.to_bytes(), first.to_bytes());
        // Without ICE the pair is no way any more.
        let (third, _) = reoffers.refresh_body(&NONE_CHOSEN);
        let mut plain = original.clone();
        plain.origin.session_version += 2;
        assert_eq!(third, plain);
    }

    #[test]
    fn a_seed_that_differs_from_the_offer_on_the_wire_refreshes_one_version_up() {
        let original = audio_offer(&LocalAudio {
            address: "127.0.0.1".parse().unwrap(),
            port: 4000,
            session_id: 7,
            formats: vec![AudioFormat::Pcmu],
            crypto: None,
            ice: None,
        });
        let mut seed = original.clone();
        seed.media[0].formats.retain(|f| f == "0");
        let mut reoffers = reoffers(seed.clone());
        reoffers.seeded_from(&original);
        let body = reoffers.refresh_body(&NONE_CHOSEN).0;
        assert_eq!(
            body.origin.session_version,
            original.origin.session_version + 1
        );
        let mut same = seed;
        same.origin.session_version += 1;
        assert_eq!(body, same);
    }

    fn message(cseq: &str) -> wisesip_sip::Headers {
        let mut headers = wisesip_sip::Headers::new();
        headers.push("CSeq", cseq);
        headers
    }

    fn ack(seq: u32) -> Request {
        Request {
            method: Method::Ack,
            uri: wisesip_sip::Uri::new("sip:far@127.0.0.1"),
            headers: message(&format!("{seq} ACK")),
            body: Vec::new().into(),
        }
    }

    fn response(status: u16, cseq: &str) -> Result<Response, TxError> {
        Ok(Response {
            status,
            reason: String::new(),
            headers: message(cseq),
            body: Vec::new().into(),
        })
    }

    /// The ACK that is to be sent again now, if any.
    async fn again(acknowledged: &mut Acknowledged) -> Option<Request> {
        let next = tokio::time::timeout(Duration::from_millis(20), acknowledged.next());
        next.await.ok()
    }

    #[tokio::test]
    async fn a_repeated_2xx_brings_the_ack_of_its_own_invite_and_nothing_else_brings_one() {
        let mut acknowledged = Acknowledged::default();
        let channels = [2, 3].map(|seq| {
            let (updates, repeats) = mpsc::unbounded_channel();
            acknowledged.push(ack(seq), repeats);
            updates
        });
        for (updates, seq) in channels.iter().zip([2, 3]) {
            let of = format!("{seq} INVITE");
            for _ in 0..2 {
                updates.send(response(200, &of)).unwrap();
                assert_eq!(again(&mut acknowledged).await, Some(ack(seq)));
            }
            for other in [
                response(180, &of),
                response(500, &of),
                response(200, "9 INVITE"),
                response(200, &format!("{seq} BYE")),
                Err(TxError::Timeout),
            ] {
                updates.send(other).unwrap();
            }
            assert_eq!(again(&mut acknowledged).await, None, "{seq}");
            // What did not count has not stopped it.
            updates.send(response(200, &of)).unwrap();
            assert_eq!(again(&mut acknowledged).await, Some(ack(seq)));
        }
    }

    #[tokio::test]
    async fn a_reinvite_whose_channel_the_driver_closed_is_forgotten() {
        let mut acknowledged = Acknowledged::default();
        let (first, repeats) = mpsc::unbounded_channel();
        acknowledged.push(ack(2), repeats);
        let (second, repeats) = mpsc::unbounded_channel();
        acknowledged.push(ack(3), repeats);
        drop(first);
        assert_eq!(again(&mut acknowledged).await, None);
        assert_eq!(acknowledged.0.len(), 1);
        second.send(response(200, "3 INVITE")).unwrap();
        assert_eq!(again(&mut acknowledged).await, Some(ack(3)));
    }

    #[tokio::test]
    async fn only_the_newest_reinvites_are_remembered() {
        let mut acknowledged = Acknowledged::default();
        let channels: Vec<_> = (0..40)
            .map(|seq| {
                let (updates, repeats) = mpsc::unbounded_channel();
                acknowledged.push(ack(seq), repeats);
                (seq, updates)
            })
            .collect();
        assert_eq!(acknowledged.0.len(), 16);
        for (seq, updates) in &channels {
            // The driver lets go of a channel that is closed.
            assert_eq!(updates.is_closed(), *seq < 24, "{seq}");
        }
        let (seq, updates) = &channels[24];
        let _ = updates.send(response(200, &format!("{seq} INVITE")));
        assert_eq!(again(&mut acknowledged).await, Some(ack(*seq)));
    }
}
