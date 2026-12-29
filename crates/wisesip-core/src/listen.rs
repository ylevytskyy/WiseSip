//! Taking calls: stay registered, answer each incoming INVITE, one call at a time.

use crate::call::{CallReport, EndReason, NO_STATUS, SILENT_BYE_WAIT, last_heard};
use crate::client::{
    Account, Client, FarPlace, Ids, RegisterError, RegistrationHandle, sleep_until,
};
use crate::control::{CallCommand, Control, LiveMedia, gate_of, snapshot};
use crate::driver::{Driver, Incoming, OurBye, Queue, ServerTx, answer_crossed_bye};
use crate::gate::Ends;
use crate::gather::{CallGathered, CallGathering, together};
use crate::hold::{Change, Heard, Own, Reoffers, Step, acknowledge};
use crate::ice::{Ice, IcePair, IceStream, name, name_video};
use crate::line::Patience;
use crate::media::{
    AudioSetupError, AudioSink, AudioSinkSpec, AudioSource, AudioSourceSpec, IceNews, IceWatch,
    KeysFailed, MediaHandle, MediaSession, SilenceGuard,
};
use crate::moving::Moves;
use crate::peer::after_angle;
use crate::state::CallId;
use crate::video::{VideoHandle, VideoOptions, VideoSession};
use std::{
    fmt, io,
    net::SocketAddr,
    sync::{Arc, atomic::AtomicU64},
    time::Duration,
    time::Instant,
};
use tokio::sync::mpsc;
use wisesip_ice::Role;
use wisesip_sdp::{
    AudioFormat, CallNegotiated, LocalAudio, LocalVideo, SessionDescription, answer_call,
};
use wisesip_sip::{
    Method, Request, Response, SipMessage, Uri,
    call::{Call, outside_dialog},
    session_timer::{RefreshBy, SessionTimerConfig},
};

/// How a call is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// 486 Busy Here.
    Busy,
    /// 603 Decline.
    Decline,
}

impl Refusal {
    pub fn status(self) -> u16 {
        match self {
            Refusal::Busy => 486,
            Refusal::Decline => 603,
        }
    }

    fn reason(self) -> &'static str {
        match self {
            Refusal::Busy => "Busy Here",
            Refusal::Decline => "Decline",
        }
    }
}

#[derive(Debug, Clone)]
pub struct ListenOptions {
    /// Answer every call (after `answer_after`). Without it, and without `reject`, every call
    /// is refused as busy at once.
    pub auto_answer: bool,
    /// How long a call rings (after its 180) before it is answered.
    pub answer_after: Duration,
    /// Refuse every call this way instead of answering it.
    pub reject: Option<Refusal>,
    /// How long a call rings (after its 180) before it is refused.
    pub reject_after: Duration,
    /// Return after this many answered calls have ended.
    pub max_calls: Option<u32>,
    /// What we send in each call (a file is played from its start each time).
    pub audio_source: AudioSourceSpec,
    /// Where what we receive goes (a file holds the latest call).
    pub audio_sink: AudioSinkSpec,
    /// End a call (BYE, [`EndReason::MediaTimeout`]) when the caller has sent no RTP and no
    /// RTCP packet for this long. Zero never ends it. [`DEFAULT_MEDIA_TIMEOUT`](crate::media::DEFAULT_MEDIA_TIMEOUT) is the usual.
    pub media_timeout: Duration,
    /// Digits (`0-9 * # A-D`) to send in each call as RFC 4733 events; empty sends none.
    pub dtmf: String,
    /// When the digits go out, counted from the answer.
    pub dtmf_at: Duration,
    /// When our hold goes out, counted from the answer; `None` never holds.
    pub hold_at: Option<Duration>,
    /// How long we stay on hold: from the 2xx to our hold until the resume is sent.
    pub hold_for: Duration,
    /// The session timer (RFC 4028) a call may run; `None` takes up none: a timer a request
    /// names is not answered. The CLI's default is 1800 s with `Min-SE` 90.
    pub session_expires: Option<SessionTimerConfig>,
}

/// What happens while listening, in order.
#[derive(Debug, Clone, PartialEq)]
pub enum ListenProgress {
    Registered {
        expires: u32,
    },
    Listening,
    /// A call arrived; `from` is the URI in the caller's From.
    Incoming {
        from: String,
    },
    Answered {
        format: AudioFormat,
    },
    /// The caller put the call on hold and we accepted: we send no media until it resumes.
    RemoteHold,
    /// The caller resumed a call it had on hold, and we accepted: we send media again.
    RemoteResume,
    /// The caller accepted our hold: we send no media until we resume.
    Held,
    /// The caller accepted our resume: we send media again where it allows.
    Resumed,
    /// ICE has found the way that the audio takes from now on.
    IceConnected(IcePair),
    /// The far end of this stream has not answered ICE for 15 s. What we send may be lost, and we
    /// stop after 30 s; the call ends when no stream has had a way for the media timeout.
    IceInterrupted(IceStream),
    /// ICE has looked for a way for this stream for 15 s in vain. It goes on for some time.
    IceFailed(IceStream),
    /// There is a way for this stream again, or after all.
    IceRestored(IceStream),
    /// Our hold or resume failed with `status` (or the caller did not answer: 408): the call
    /// goes on as it was, or is hung up when the caller has no such call. `status` is
    /// [`NO_STATUS`] when nothing was sent because a re-INVITE of ours was still in flight.
    HoldFailed {
        status: u16,
    },
    /// A session refresh of ours (RFC 4028) ended the call: the caller answered `status` (481,
    /// or 408 for no answer) and the call is hung up.
    RefreshFailed {
        status: u16,
    },
    /// A call was refused as `reject` says; `from` is the URI in the caller's From.
    Rejected {
        status: u16,
        from: String,
    },
    /// The caller cancelled a call that had not been answered or refused yet; `from` is the URI
    /// in the caller's From. It counts as a call that ended.
    Cancelled {
        from: String,
    },
    Ended(CallReport),
}

impl From<IceNews> for ListenProgress {
    fn from(news: IceNews) -> ListenProgress {
        match news {
            IceNews::Connected(pair) => ListenProgress::IceConnected(pair),
            IceNews::Interrupted(stream) => ListenProgress::IceInterrupted(stream),
            IceNews::Failed(stream) => ListenProgress::IceFailed(stream),
            IceNews::Restored(stream) => ListenProgress::IceRestored(stream),
        }
    }
}

#[derive(Debug)]
pub enum ListenError {
    Register(RegisterError),
    /// A refresh failed: calls can no longer reach us.
    RegistrationLost(RegisterError),
    Transport(io::Error),
    /// The audio source or sink cannot be used; nothing was sent.
    Audio(AudioSetupError),
}

impl fmt::Display for ListenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ListenError::Register(e) => write!(f, "registration failed: {e}"),
            ListenError::RegistrationLost(e) => write!(f, "registration lost: {e}"),
            ListenError::Transport(e) => write!(f, "transport error: {e}"),
            ListenError::Audio(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for ListenError {}

/// What happens while the listener takes commands: what [`ListenProgress`] says, except that a
/// call that arrives says whether its offer has video we can take.
#[derive(Debug, Clone, PartialEq)]
pub enum ControlProgress {
    Listen(ListenProgress),
    /// A call arrived and rings until [`CallCommand::Answer`] or [`CallCommand::Reject`];
    /// `from` is the URI in the caller's From, `video` whether the offer has video we can take.
    Incoming {
        from: String,
        video: bool,
        /// The Call-ID header of the call's INVITE.
        sip_call_id: String,
        /// The id the listener took for the call, when it takes ids (the phone's does).
        call: Option<CallId>,
    },
    /// The listener is about to end what rings or runs and return, because of a `Stop` or
    /// because the registration was lost (`registration_lost`). The `Listen(Ended(..))` of
    /// the call that runs follows.
    Leaving {
        registration_lost: bool,
    },
    /// A [`CallCommand::Dial`] reached the listener while a call rings or runs: no call is made
    /// and the other call is not touched.
    LateDial {
        target: String,
        video: bool,
        call: Option<CallId>,
    },
}

/// Why a listener that takes commands returned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ListenExit {
    /// A call is to be made: nothing rang or ran when [`CallCommand::Dial`] arrived.
    Dial {
        target: String,
        video: bool,
        call: Option<CallId>,
    },
    /// [`CallCommand::Stop`]: any call has been hung up.
    Stop,
    /// `max_calls` calls have ended.
    Done,
}

/// Where the progress goes: as the scripted listener tells it, or as the one that takes commands.
enum Events<'a> {
    Scripted(&'a mpsc::UnboundedSender<ListenProgress>),
    Controlled(&'a mpsc::UnboundedSender<ControlProgress>),
}

impl Events<'_> {
    /// A closed channel is ignored by the callers.
    fn send(&self, progress: ListenProgress) -> Result<(), ()> {
        match self {
            Events::Scripted(tx) => tx.send(progress).map_err(drop),
            Events::Controlled(tx) => tx.send(ControlProgress::Listen(progress)).map_err(drop),
        }
    }

    /// The listener leaves; only the one that takes commands says so.
    fn leaving(&self, registration_lost: bool) {
        if let Events::Controlled(tx) = self {
            let _ = tx.send(ControlProgress::Leaving { registration_lost });
        }
    }

    /// A dial came while a call rings or runs; only the one that takes commands gets any.
    fn late_dial(&self, target: String, video: bool, call: Option<CallId>) {
        if let Events::Controlled(tx) = self {
            let _ = tx.send(ControlProgress::LateDial {
                target,
                video,
                call,
            });
        }
    }

    /// A call arrived. The scripted listener does not say whether its offer has video.
    fn incoming(&self, from: String, video: bool, sip_call_id: String, call: Option<CallId>) {
        let _ = match self {
            Events::Scripted(tx) => tx.send(ListenProgress::Incoming { from }).map_err(drop),
            Events::Controlled(tx) => tx
                .send(ControlProgress::Incoming {
                    from,
                    video,
                    sip_call_id,
                    call,
                })
                .map_err(drop),
        };
    }
}

/// What a new call is answered with.
struct Settings<'a> {
    options: &'a ListenOptions,
    video: &'a VideoOptions,
    /// The live ends of the media, when a person runs the phone.
    live: Option<&'a LiveMedia>,
    /// A call rings until a command answers or refuses it.
    manual: bool,
    /// The ends of the phone's that have begun, when it is a phone's listener.
    ends: Option<&'a Ends>,
}

/// The call that is up. Whatever ends it, its streams stop sending before the far end is told
/// (`MediaHandle::end_sending`), and are stopped when that is done: to stop one is to wait for
/// it, and so for a callback of the app.
struct Active {
    call: Call,
    /// Where the INVITE came from; everything for this call goes back there.
    peer: SocketAddr,
    answered_at: Instant,
    media: MediaHandle,
    video: Option<VideoHandle>,
    silence: SilenceGuard,
    /// What the far end's re-INVITEs need, and what they have done to the call.
    reoffers: Reoffers,
    ice: IceWatch,
    /// When our digits go out, until they have been handed to the audio task.
    dtmf_due: Option<tokio::time::Instant>,
}

/// The next response to the active call's re-INVITE of ours; never ready without one.
async fn own_response(active: &mut Option<Active>) -> Heard {
    match active {
        Some(call) => call.reoffers.next_response().await,
        None => std::future::pending().await,
    }
}

/// A call that has been answered with 180 and waits for its final response.
struct Ringing {
    call: Call,
    peer: SocketAddr,
    tx: ServerTx,
    /// When the final response goes out; `None` when a command decides.
    due: Option<tokio::time::Instant>,
    end: RingEnd,
    /// The id the call was given when it began to ring.
    id: Option<CallId>,
    /// The servers are still being asked for what an answer names: none goes out before that ends.
    gathering: Option<CallGathering>,
    /// The answer, with video or without, that a command gave meanwhile.
    accepted: Option<bool>,
}

/// What the servers give for the call that rings; never ready when nobody was asked.
async fn gathered(ringing: &mut Option<Ringing>) -> CallGathered {
    match ringing.as_mut().and_then(|r| r.gathering.as_mut()) {
        Some(gathering) => gathering.await,
        None => std::future::pending().await,
    }
}

/// What the final response will be.
enum RingEnd {
    Refuse(Refusal),
    Answer(Box<Prepared>),
    /// A command answers or refuses; ready as an answer with all the video we can take.
    Manual(Box<Prepared>),
}

/// Everything an answer needs, made ready before the call starts to ring.
struct Prepared {
    media: MediaSession,
    video: Option<VideoSession>,
    source: AudioSource,
    sink: AudioSink,
    answer: SessionDescription,
    negotiated: CallNegotiated,
    /// Where we receive, as the answer names it; a re-offer is answered with the same.
    local: LocalAudio,
    local_video: Option<LocalVideo>,
    cname: String,
}

impl Prepared {
    /// Say in the answer to `offer` that we receive at what was `found`. `None` when only a relay
    /// would do, and there is none.
    fn name(mut self, found: CallGathered, offer: &[u8], ice: Ice) -> Option<Prepared> {
        let relay_only = ice == Ice::RelayOnly;
        if let Some(found) = found.audio {
            if !name(&mut self.local, &found, ice) {
                return None;
            }
            self.media = self.media.keeping(found.keeper, relay_only);
        }
        if let Some((found, local)) = found.video.zip(self.local_video.as_mut()) {
            if !name_video(local, &found, ice) {
                return None;
            }
            self.video = self.video.map(|v| v.keeping(found.keeper, relay_only));
        }
        let agreed = wisesip_sdp::parse(offer)
            .ok()
            .and_then(|offer| answer_call(&offer, &self.local, self.local_video.as_ref()).ok());
        if let Some((answer, negotiated)) = agreed {
            (self.answer, self.negotiated) = (answer, negotiated);
        } else if relay_only {
            // The answer made before names our own address.
            return None;
        }
        if relay_only && let Some((user, _)) = self.cname.rsplit_once('@') {
            self.cname = format!("{user}@{}", self.local.address);
        }
        self.media = self
            .media
            .with_ice(self.local.ice.clone(), Role::Controlled);
        let of_video = self.local_video.as_ref().and_then(|v| v.ice.clone());
        self.video = self.video.map(|v| v.with_ice(of_video, Role::Controlled));
        Some(self)
    }
}

type Requests = mpsc::UnboundedReceiver<Incoming>;

/// The next request of `requests`; never ready when there is no channel.
async fn next_of(requests: &mut Option<Requests>) -> Option<Incoming> {
    match requests {
        Some(requests) => requests.recv().await,
        None => std::future::pending().await,
    }
}

/// What the far end starts. The call that rings or runs has a channel of its own from its 180
/// on, which goes on with it when it has to outlive the loop; the rest is the listener's.
struct Inbox<'a> {
    /// What it took from its channel and has not given out yet comes after what the call has.
    listener: &'a mut Queue,
    call: Option<Requests>,
}

impl Inbox<'_> {
    /// The next request, the call's first: a BYE comes before the INVITE that followed it.
    /// `None` when the driver let go of the listener.
    async fn next(&mut self) -> Option<Incoming> {
        loop {
            // Looked at again once the listener has something: what came before it is there.
            if let Some(Ok(item)) = self.call.as_mut().map(|call| call.try_recv()) {
                return Some(item);
            }
            if let Some(item) = self.listener.ahead.pop_front() {
                return Some(item);
            }
            tokio::select! {
                Some(item) = next_of(&mut self.call) => return Some(item),
                item = self.listener.channel.recv() => self.listener.ahead.push_back(item?),
            }
        }
    }

    /// Run `work` (our BYE `ours`, awaited) while a BYE of its dialog from the far end is
    /// answered 200 as it comes (RFC 3261 section 15.1.2: crossed BYEs). What else
    /// comes is left for the listener.
    async fn answering_crossed_bye<T>(
        &mut self,
        ours: &OurBye,
        work: impl Future<Output = T>,
    ) -> T {
        tokio::pin!(work);
        // What the call's channel has now goes the same way: a BYE of it is answered.
        if let Some(call) = self.call.as_mut() {
            while let Ok(item) = call.try_recv() {
                if let Some(item) = answer_crossed_bye(ours, item) {
                    self.listener.ahead.push_back(item);
                }
            }
        }
        let waiting = std::mem::take(&mut self.listener.ahead);
        self.listener.ahead = waiting
            .into_iter()
            .filter_map(|item| answer_crossed_bye(ours, item))
            .collect();
        let mut listening = true;
        loop {
            tokio::select! {
                // What has come goes first: a BYE that reached us before the answer to ours
                // crossed it.
                biased;
                item = next_of(&mut self.call) => match item {
                    Some(item) => {
                        if let Some(item) = answer_crossed_bye(ours, item) {
                            self.listener.ahead.push_back(item);
                        }
                    }
                    None => self.call = None,
                },
                item = self.listener.channel.recv(), if listening => match item {
                    Some(item) => {
                        if let Some(item) = answer_crossed_bye(ours, item) {
                            self.listener.ahead.push_back(item);
                        }
                    }
                    None => listening = false,
                },
                out = &mut work => return out,
            }
        }
    }

    /// No call rings or runs: what comes now is the listener's. What the call's channel still
    /// has is given out all the same.
    fn call_over(&mut self) {
        if let Some(call) = &mut self.call {
            call.close();
        }
    }
}

/// Stop the call's audio and report how the call ended.
async fn finish(active: Active, reason: EndReason, progress: &Events<'_>) {
    let (_, stopping) = active.leave(reason);
    let report = stopping.await;
    let _ = progress.send(ListenProgress::Ended(report));
}

impl Active {
    /// Take the call out of its media. The second item stops the audio and the video, which may
    /// have to wait for a callback of the app, and gives the report; nothing is sent from now on.
    fn leave(self, reason: EndReason) -> (Call, impl Future<Output = CallReport>) {
        self.media.end_sending();
        let duration = self.answered_at.elapsed();
        let session = (self.call.session_interval(), self.call.session_refresher());
        let (media, video, reoffers) = (self.media, self.video, self.reoffers);
        let report = stop_media(media, video, reoffers, duration, session, reason);
        (self.call, report)
    }
}

/// Stop the call's audio and video, and report.
async fn stop_media(
    media: MediaHandle,
    video: Option<VideoHandle>,
    reoffers: Reoffers,
    duration: Duration,
    session: (u32, RefreshBy),
    reason: EndReason,
) -> CallReport {
    let sent = media.rtp_sent() + video.as_ref().map_or(0, VideoHandle::rtp_sent);
    let media_end = media.finish().await;
    let video = match video {
        Some(handle) => handle.stop().await,
        None => None,
    };
    let held = reoffers.report(sent, &media_end.stats, video.as_deref());
    let refreshes = reoffers.refreshes();
    CallReport {
        reason,
        duration,
        stats: media_end.stats,
        holds: held.holds,
        hold_ms: held.hold_ms,
        hold_rtp_sent: held.hold_rtp_sent,
        remote_holds: held.remote_holds,
        remote_hold_rtp_sent: held.remote_hold_rtp_sent,
        rtp_received_after_resume: held.rtp_received_after_resume,
        video_decoded_after_resume: held.video_decoded_after_resume,
        dtmf_sent: media_end.dtmf_sent,
        dtmf_received: media_end.dtmf_received,
        rtp_foreign: media_end.foreign + video.as_deref().map_or(0, |v| v.foreign),
        session_expires: session.0,
        session_refresher: session.1,
        session_refreshes_sent: refreshes.0,
        session_refreshes_received: refreshes.1,
        video,
    }
}

impl Client {
    /// Register `account` and take calls until `shutdown` resolves or `options.max_calls` calls
    /// have ended, then unregister. `progress` is told each step; a closed channel is ignored.
    pub async fn listen(
        &self,
        account: Account,
        options: ListenOptions,
        shutdown: impl Future<Output = ()>,
        progress: mpsc::UnboundedSender<ListenProgress>,
    ) -> Result<(), ListenError> {
        self.listen_with_video(
            account,
            options,
            VideoOptions::default(),
            shutdown,
            progress,
        )
        .await
    }

    /// [`listen`](Client::listen), accepting the video of an incoming offer when `video` has a
    /// source. An offer without usable video gives an audio-only call.
    pub async fn listen_with_video(
        &self,
        account: Account,
        options: ListenOptions,
        video: VideoOptions,
        shutdown: impl Future<Output = ()>,
        progress: mpsc::UnboundedSender<ListenProgress>,
    ) -> Result<(), ListenError> {
        // Before anything goes on the wire: a source or sink that cannot work ends it here.
        AudioSource::open(&options.audio_source).map_err(ListenError::Audio)?;
        AudioSink::create(&options.audio_sink).map_err(ListenError::Audio)?;
        let user = account.user.clone();
        // From before the REGISTER goes out: a call may come as soon as it is accepted.
        let mut queue = Queue::new(&self.driver);
        let mut registration = queue
            .registering(self.keep_registered(account))
            .await
            .map_err(ListenError::Register)?;
        let _ = progress.send(ListenProgress::Registered {
            expires: registration.expires(),
        });
        let result = self
            .serve(
                &user,
                &options,
                &video,
                None,
                shutdown,
                &Events::Scripted(&progress),
                &mut registration,
                &mut Control::none().reading(&mut queue),
            )
            .await;
        // Nobody reads it any more: what comes while the unregister waits is refused at once.
        drop(queue);
        if let Err(e) = registration.unregister().await {
            tracing::warn!("could not unregister: {e}");
        }
        result.map(|_| ())
    }

    /// Take calls for the registered `user` as `commands` say, with `live` media. An INVITE
    /// rings (180, [`ControlProgress::Incoming`]) until [`CallCommand::Answer`] or
    /// [`CallCommand::Reject`] (603); a CANCEL ends it, and a second INVITE meanwhile gets 486.
    /// `options.auto_answer`, `reject` and the timings that script a call are not used.
    /// [`CallCommand::HangUp`] declines a call that rings, as [`CallCommand::Reject`] does.
    ///
    /// Returns when nothing rings or runs and [`CallCommand::Dial`] arrives, and on
    /// [`CallCommand::Stop`] (after hanging up what runs): the registration stays, and the
    /// same receiver serves the next loop. A sender that is dropped is "no more commands".
    #[doc(hidden)]
    #[allow(clippy::too_many_arguments)]
    pub async fn listen_controlled(
        &self,
        user: &str,
        options: &ListenOptions,
        video: &VideoOptions,
        live: &LiveMedia,
        commands: &mut mpsc::UnboundedReceiver<CallCommand>,
        registration: &mut RegistrationHandle,
        progress: &mpsc::UnboundedSender<ControlProgress>,
    ) -> Result<ListenExit, ListenError> {
        self.listen_controlled_with(
            user,
            options,
            video,
            live,
            registration,
            progress,
            Control::new(commands),
        )
        .await
    }

    /// [`listen_controlled`](Client::listen_controlled) for the phone: the listener takes the
    /// id of each call that rings from `ids`, and drops a command addressed to another call.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn listen_controlled_with_ids(
        &self,
        user: &str,
        options: &ListenOptions,
        video: &VideoOptions,
        live: &LiveMedia,
        commands: &mut mpsc::UnboundedReceiver<CallCommand>,
        registration: &mut RegistrationHandle,
        ids: Arc<AtomicU64>,
        queue: &mut Queue,
        ends: &Ends,
        progress: &mpsc::UnboundedSender<ControlProgress>,
    ) -> Result<ListenExit, ListenError> {
        self.listen_controlled_with(
            user,
            options,
            video,
            live,
            registration,
            progress,
            Control::new(commands)
                .with_ids(ids)
                .reading(queue)
                .until(ends),
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn listen_controlled_with(
        &self,
        user: &str,
        options: &ListenOptions,
        video: &VideoOptions,
        live: &LiveMedia,
        registration: &mut RegistrationHandle,
        progress: &mpsc::UnboundedSender<ControlProgress>,
        mut control: Control<'_>,
    ) -> Result<ListenExit, ListenError> {
        self.serve(
            user,
            options,
            video,
            Some(live),
            std::future::pending::<()>(),
            &Events::Controlled(progress),
            registration,
            &mut control,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn serve(
        &self,
        user: &str,
        options: &ListenOptions,
        video: &VideoOptions,
        live: Option<&LiveMedia>,
        shutdown: impl Future<Output = ()>,
        progress: &Events<'_>,
        registration: &mut RegistrationHandle,
        control: &mut Control<'_>,
    ) -> Result<ListenExit, ListenError> {
        let mut own_queue;
        let listener = match control.queue.take() {
            Some(queue) => queue,
            None => {
                own_queue = Queue::new(&self.driver);
                &mut own_queue
            }
        };
        let mut inbox = Inbox {
            listener,
            call: None,
        };
        let _ = progress.send(ListenProgress::Listening);
        let ids = Ids::new();
        let settings = Settings {
            options,
            video,
            live,
            manual: control.attached(),
            ends: control.ends,
        };
        let mut active: Option<Active> = None;
        let mut ringing: Option<Ringing> = None;
        let mut ended = 0u32;
        // The call that rings or runs, as the loop itself knows it: commands for any other are
        // dropped (by `Control::next`).
        let mut current: Option<CallId> = None;
        let mut moves = Moves::new(&self.driver);
        tokio::pin!(shutdown);
        loop {
            if active.is_none() {
                moves.call_over();
            }
            if active.is_none() && ringing.is_none() {
                current = None;
                inbox.call_over();
            }
            control.call = current;
            if active.is_none()
                && ringing.is_none()
                && options.max_calls.is_some_and(|max| ended >= max)
            {
                return Ok(ListenExit::Done);
            }
            let wake = active
                .as_mut()
                .and_then(|a| {
                    let next = a.call.next_timeout();
                    a.reoffers.wake(next, &mut a.call, Instant::now())
                })
                .map(tokio::time::Instant::from_std);
            // Counted at the sockets of every stream; not while the caller holds the call.
            let silent_at = active
                .as_ref()
                .and_then(|a| {
                    a.silence.deadline(
                        last_heard(&a.media, a.video.as_ref()),
                        a.reoffers.held(),
                        a.ice.stuck(a.reoffers.held()),
                    )
                })
                .map(tokio::time::Instant::from_std);
            let dtmf_due = active.as_ref().and_then(|a| a.dtmf_due);
            let hold_due = active.as_ref().and_then(|a| a.reoffers.due());
            let no_keys = KeysFailed::any(
                active.as_ref().map(|a| a.media.keys_failed.clone()),
                active
                    .as_ref()
                    .and_then(|a| a.video.as_ref())
                    .map(|v| v.keys_failed.clone()),
            );
            let ice = active.as_ref().map(|a| a.ice.clone());
            let ring_due = ringing
                .as_ref()
                .filter(|r| r.gathering.is_none())
                .and_then(|r| r.due);
            tokio::select! {
                () = &mut shutdown => {
                    if let Some(mut call) = ringing.take() {
                        // As a stop answers it: 487 answers a CANCEL.
                        call.tx.respond(call.call.reject(480, "Temporarily Unavailable"));
                    }
                    if let Some(call) = active.take() {
                        self.bye_and_finish(call, &mut inbox, None, progress).await;
                    }
                    return Ok(ListenExit::Done);
                }
                command = control.next() => match command {
                    CallCommand::Answer { video: with_video } => {
                        // An answer with video names our own address, whatever the search gives.
                        let waits = |r: &Ringing| {
                            r.gathering.is_some() && matches!(&r.end, RingEnd::Manual(_))
                        };
                        if let Some(call) = ringing.as_mut().filter(|r| waits(r)) {
                            call.accepted = Some(with_video);
                        } else if let Some(call) = ringing.take_if(|r| matches!(r.end, RingEnd::Manual(_))) {
                            self.answer_manual(call, with_video, &settings, progress, &mut active, &mut ended);
                        }
                    }
                    CallCommand::Reject => {
                        if let Some(mut call) = ringing.take_if(|r| matches!(r.end, RingEnd::Manual(_))) {
                            call.end = RingEnd::Refuse(Refusal::Decline);
                            self.end_ringing(call, &settings, progress, &mut active, &mut ended);
                        }
                    }
                    CallCommand::HangUp | CallCommand::Stop => {
                        let stop = matches!(command, CallCommand::Stop);
                        if stop {
                            progress.leaving(false);
                        }
                        if let Some(call) = active.take() {
                            // On command the BYE is not waited for longer than a moment.
                            self.bye_and_finish(call, &mut inbox, Some(SILENT_BYE_WAIT), progress).await;
                            ended += 1;
                        } else if stop && let Some(mut call) = ringing.take() {
                            // The same answer as a lost registration gives: 487 answers a CANCEL.
                            call.tx.respond(call.call.reject(480, "Temporarily Unavailable"));
                        } else if let Some(mut call) =
                            ringing.take_if(|r| matches!(r.end, RingEnd::Manual(_)))
                        {
                            // Hanging up a call that rings here is declining it.
                            call.end = RingEnd::Refuse(Refusal::Decline);
                            self.end_ringing(call, &settings, progress, &mut active, &mut ended);
                        }
                        if stop {
                            return Ok(ListenExit::Stop);
                        }
                    }
                    CallCommand::Hold => {
                        if let Some(call) = &mut active
                            && !call.reoffers.request(Step::Hold)
                            && call.reoffers.in_flight()
                        {
                            let _ = progress.send(ListenProgress::HoldFailed { status: NO_STATUS });
                        }
                    }
                    CallCommand::Resume => {
                        if let Some(call) = &mut active
                            && !call.reoffers.request(Step::Resume)
                            && call.reoffers.in_flight()
                        {
                            let _ = progress.send(ListenProgress::HoldFailed { status: NO_STATUS });
                        }
                    }
                    CallCommand::Follow { hold, not_before } => {
                        if let Some(call) = &mut active {
                            call.reoffers.follow(hold, not_before);
                        }
                    }
                    CallCommand::Dtmf(digits) => {
                        if let Some(call) = &active {
                            call.media.send_dtmf(&digits);
                        }
                    }
                    CallCommand::Snapshot(reply) => {
                        if let Some(call) = &active {
                            let counters = snapshot(
                                call.answered_at,
                                &call.media,
                                call.video.as_ref(),
                                &call.reoffers,
                            )
                            .await;
                            let _ = reply.send(counters);
                        }
                    }
                    CallCommand::Dial { target, video, call } => {
                        if active.is_none() && ringing.is_none() {
                            return Ok(ListenExit::Dial { target, video, call });
                        }
                        // A call rings or runs: the dial is over before it began.
                        progress.late_dial(target, video, call);
                    }
                    // `Control::next` has taken an addressed command out of its wrapper.
                    CallCommand::Addressed { .. } => {}
                },
                lost = registration.lost() => {
                    control.stop_begins();
                    // A call that rings or runs ends on the wire before the listener goes, the
                    // scripted one too.
                    progress.leaving(true);
                    if let Some(mut call) = ringing.take() {
                        call.tx.respond(call.call.reject(480, "Temporarily Unavailable"));
                    }
                    if let Some(call) = active.take() {
                        self.bye_and_finish(call, &mut inbox, Some(SILENT_BYE_WAIT), progress).await;
                    }
                    return Err(ListenError::RegistrationLost(lost));
                }
                item = inbox.next() => match item {
                    None => {
                        return Err(ListenError::Transport(io::Error::new(
                            io::ErrorKind::BrokenPipe,
                            "driver stopped",
                        )));
                    }
                    Some(Incoming::Ack { request, .. }) => {
                        if let Some(call) = &mut active {
                            let video = call.video.as_ref();
                            acknowledge(&mut call.call, &request, &call.media, video);
                        }
                    }
                    // A CANCEL is its own transaction: it never goes through `handle_request`.
                    Some(Incoming::Request { request, tx, .. }) if request.method == Method::Cancel => {
                        if let Some(call) = &mut active {
                            // The INVITE has its final response: the CANCEL changes nothing.
                            tx.respond(call.call.handle_cancel(&request).response);
                        } else if let Some(call) = ringing.as_mut() {
                            let reply = call.call.handle_cancel(&request);
                            tx.respond(reply.response);
                            if reply.cancelled
                                && let Some(call) = ringing.take()
                            {
                                if let Some(terminated) = reply.invite_response {
                                    call.tx.respond(terminated);
                                }
                                let _ = progress.send(ListenProgress::Cancelled {
                                    from: uri_of(call.call.caller()).to_string(),
                                });
                                ended += 1;
                            }
                        } else {
                            tx.respond(outside_dialog(&request));
                        }
                    }
                    // A MESSAGE is answered by the same checks wherever the phone is: it rings,
                    // runs a call (a MESSAGE inside that dialog too), or does neither.
                    Some(Incoming::Request { request, from, tx })
                        if request.method == Method::Message && inbox.listener.takes_messages() =>
                    {
                        inbox.listener.message(&request, from, &tx);
                    }
                    Some(Incoming::Request { request, from, tx }) => match &mut active {
                        Some(call) => {
                            if during_call(call, &request, &tx, progress).await
                                && let Some(call) = active.take()
                            {
                                finish(call, EndReason::RemoteBye, progress).await;
                                ended += 1;
                            }
                        }
                        // An INVITE inside a dialog that is not here (a re-INVITE for a dead call).
                        None if request.method == Method::Invite
                            && request.headers.to().is_ok_and(|to| to.tag().is_some()) =>
                        {
                            tx.respond(outside_dialog(&request));
                        }
                        // The caller hangs up what still rings (section 15.1.2): the BYE is answered
                        // and the INVITE ends with a 487, as it does for a CANCEL.
                        None if ringing.is_some() && request.method == Method::Bye => {
                            let Some(call) = ringing.as_mut() else { continue };
                            let reply = call.call.handle_request(&request);
                            tx.respond(reply.response);
                            if reply.ended
                                && let Some(call) = ringing.take()
                            {
                                if let Some(terminated) = reply.unfinished {
                                    call.tx.respond(terminated);
                                }
                                let _ = progress.send(ListenProgress::Cancelled {
                                    from: uri_of(call.call.caller()).to_string(),
                                });
                                ended += 1;
                            }
                        }
                        // One call at a time: a call that rings is a call in progress.
                        None if ringing.is_some() && request.method == Method::Invite => {
                            tx.respond(busy(&request));
                        }
                        // The phone stops, and takes no call; or the connection that this one
                        // came over is gone, and nobody can answer it.
                        None if request.method == Method::Invite
                            && (control.is_stopping()
                                || inbox.listener.is_lost()
                                || !self.driver.reaches(&tx)) =>
                        {
                            tx.respond(outside_dialog(&request));
                        }
                        None if ringing.is_none()
                            && request.method == Method::Invite
                            && (settings.manual || options.auto_answer || options.reject.is_some()) =>
                        {
                            ringing = self
                                .ring(user, &ids, &settings, &request, from, tx, progress, control)
                                .await;
                            if let Some(ringing) = &ringing {
                                current = ringing.id;
                                // Before its 200 goes out: the ACK comes on this channel.
                                inbox.call = ringing
                                    .call
                                    .requests()
                                    .map(|own| self.driver.claim(move |r| own.contains(r)));
                            }
                            // No wait: the final response follows the 180 at once.
                            if ringing
                                .as_ref()
                                .is_some_and(|r| r.gathering.is_none()
                                    && r.due.is_some_and(|due| due <= tokio::time::Instant::now()))
                                && let Some(call) = ringing.take()
                            {
                                self.end_ringing(call, &settings, progress, &mut active, &mut ended);
                            }
                        }
                        None if request.method == Method::Invite => tx.respond(busy(&request)),
                        None => tx.respond(outside_dialog(&request)),
                    },
                },
                // The ringing period is over. The caller's CANCEL (above) can end it first.
                () = sleep_until(ring_due) => {
                    if let Some(call) = ringing.take() {
                        self.end_ringing(call, &settings, progress, &mut active, &mut ended);
                    }
                }
                found = gathered(&mut ringing) => {
                    if let Some(mut call) = ringing.take() {
                        call.gathering = None;
                        let named = |p: Box<Prepared>| p.name(found, call.call.offer(), self.ice);
                        let end = match call.end {
                            RingEnd::Answer(p) => named(p).map(|p| RingEnd::Answer(Box::new(p))),
                            RingEnd::Manual(p) => named(p).map(|p| RingEnd::Manual(Box::new(p))),
                            refuse => Some(refuse),
                        };
                        let Some(end) = end else {
                            tracing::warn!("a call is refused: there is no relay for each of its streams");
                            let from = uri_of(call.call.caller()).to_string();
                            call.tx.respond(call.call.reject(480, "Temporarily Unavailable"));
                            let _ = progress.send(ListenProgress::Rejected { status: 480, from });
                            ended += 1;
                            continue;
                        };
                        call.end = end;
                        match call.accepted {
                            Some(video) => {
                                self.answer_manual(call, video, &settings, progress, &mut active, &mut ended);
                            }
                            None => ringing = Some(call),
                        }
                    }
                }
                news = moves.next() => {
                    if let Some(a) = &mut active {
                        let video = a.video.as_ref();
                        self.move_call(
                            news, &mut moves, user, &mut a.call, &mut a.peer, &mut a.reoffers, &a.media, video,
                        );
                    } else if let Some(call) = ringing.take_if(|r| !self.driver.reaches(&r.tx)) {
                        // The caller hears no answer to that INVITE any more.
                        let _ = progress.send(ListenProgress::Cancelled {
                            from: uri_of(call.call.caller()).to_string(),
                        });
                        ended += 1;
                    }
                }
                (news, ice) = ice_news(ice) => {
                    if let Some(call) = &mut active {
                        call.ice = ice;
                    }
                    for news in news {
                        let _ = progress.send(news.into());
                    }
                }
                () = sleep_until(dtmf_due) => {
                    if let Some(call) = &mut active {
                        call.dtmf_due = None;
                        call.media.send_dtmf(&options.dtmf);
                    }
                }
                () = sleep_until(hold_due) => {
                    if let Some(call) = &mut active {
                        call.reoffers.start(&mut call.call, &self.driver, call.peer, &call.media, call.video.as_ref());
                    }
                }
                update = own_response(&mut active) => {
                    let Some(call) = &mut active else { continue };
                    let own = call
                        .reoffers
                        .settle(update, &mut call.call, &self.driver, call.peer, &call.media, call.video.as_ref())
                        .await;
                    match own {
                        Own::Nothing => {}
                        Own::Held => {
                            let _ = progress.send(ListenProgress::Held);
                        }
                        Own::Resumed => {
                            call.silence.restart(Instant::now());
                            let _ = progress.send(ListenProgress::Resumed);
                        }
                        Own::Failed { status } => {
                            // The media limit counts again, from now.
                            call.silence.restart(Instant::now());
                            let _ = progress.send(ListenProgress::HoldFailed { status });
                        }
                        Own::Ended { status, bye, refresh } => {
                            let _ = progress.send(if refresh {
                                ListenProgress::RefreshFailed { status }
                            } else {
                                ListenProgress::HoldFailed { status }
                            });
                            // The far end has no such call or does not answer: hang up without
                            // waiting for it.
                            call.media.end_sending();
                            let sent = self.driver.send_request(bye, call.peer);
                            tokio::spawn(async move {
                                let _ = sent.await;
                            });
                            if let Some(call) = active.take() {
                                finish(call, EndReason::LocalBye, progress).await;
                                ended += 1;
                            }
                        }
                    }
                }
                () = no_keys => {
                    if let Some(call) = active.take() {
                        self.hang_up_dead(call, &mut inbox, EndReason::NoMediaKeys, progress).await;
                        ended += 1;
                    }
                }
                () = sleep_until(silent_at) => {
                    // The deadline was set before the latest packets: look again.
                    let Some(call) = &mut active else { continue };
                    let heard = last_heard(&call.media, call.video.as_ref());
                    let held = call.reoffers.held();
                    let deadline = call.silence.deadline(heard, held, call.ice.stuck(held));
                    if deadline.is_some_and(|at| at <= Instant::now())
                        && let Some(call) = active.take()
                    {
                        self.hang_up_dead(call, &mut inbox, EndReason::MediaTimeout, progress).await;
                        ended += 1;
                    }
                }
                () = sleep_until(wake) => {
                    let Some(call) = &mut active else { continue };
                    let now = Instant::now();
                    if let Some(bye) = call.call.session_expired(now) {
                        // The caller was to refresh the session and has not: it is gone.
                        call.media.end_sending();
                        let reason = self.hang_up_expired(bye, call.peer).await;
                        if let Some(call) = active.take() {
                            finish(call, reason, progress).await;
                            ended += 1;
                        }
                    } else if let Some(bye) = call.call.handle_timeout(now) {
                        // The caller never acknowledged our answer: hang up, without waiting
                        // for a peer that is probably gone.
                        call.media.end_sending();
                        let sent = self.driver.send_request(bye, call.peer);
                        tokio::spawn(async move {
                            let _ = sent.await;
                        });
                        if let Some(call) = active.take() {
                            finish(call, EndReason::NoAck, progress).await;
                            ended += 1;
                        }
                    } else {
                        if let Some(ok) = call.call.poll_retransmit(now) {
                            self.driver.send_stateless(SipMessage::Response(ok), call.peer);
                        }
                        let (media, video) = (&call.media, call.video.as_ref());
                        call.reoffers.refresh(&mut call.call, &self.driver, call.peer, now, media, video);
                    }
                }
            }
        }
    }

    /// Take a new INVITE: send the 180 and set up what the final response needs. `None` when
    /// it was refused outright (the refusal has been sent).
    #[allow(clippy::too_many_arguments)]
    async fn ring(
        &self,
        user: &str,
        ids: &Ids,
        settings: &Settings<'_>,
        invite: &Request,
        from: SocketAddr,
        tx: ServerTx,
        progress: &Events<'_>,
        control: &Control<'_>,
    ) -> Option<Ringing> {
        let Settings {
            options,
            video,
            live,
            manual,
            ..
        } = settings;
        let contact = self.driver.contact_addr(from);
        let mut call = match Call::incoming_with_session_timer(
            invite,
            ids.next(),
            Uri::new(format!("sip:{user}@{contact}{}", self.contact_parameters())),
            self.driver.timers(),
            self.driver.is_reliable(),
            options.session_expires,
        ) {
            Ok(call) => call,
            Err(refusal) => {
                tx.respond(refusal);
                return None;
            }
        };
        let now = tokio::time::Instant::now();
        if !manual && let Some(refusal) = options.reject {
            tx.respond(call.ringing());
            return Some(Ringing {
                call,
                peer: from,
                tx,
                due: Some(now + options.reject_after),
                end: RingEnd::Refuse(refusal),
                id: None,
                gathering: None,
                accepted: None,
            });
        }
        // The sockets, and the source and sink (checked once already when listening began).
        let audio = self.bind_audio(contact.ip()).await;
        let video_sockets = self.bind_video(video, contact.ip()).await;
        let source = live.map_or_else(
            || AudioSource::open(&options.audio_source),
            |live| Ok(live.source()),
        );
        let sink = live.map_or_else(
            || AudioSink::create(&options.audio_sink),
            |live| Ok(live.sink()),
        );
        let (Ok((media, crypto)), Ok(video_sockets), Ok(source), Ok(sink)) =
            (audio, video_sockets, source, sink)
        else {
            tx.respond(call.reject(500, "Server Internal Error"));
            return None;
        };
        let describe = |media: &MediaSession| {
            self.describe_ice(media, contact.ip())
                .inspect_err(|e| tracing::warn!("no ICE: {e}"))
                .ok()
                .flatten()
        };
        let ice = describe(&media);
        let media = media.with_ice(ice.clone(), Role::Controlled);
        let video_sockets = video_sockets.map(|(session, local)| {
            let ice = describe(session.sockets());
            let session = session.with_ice(ice.clone(), Role::Controlled);
            (session, LocalVideo { ice, ..local })
        });
        let local = LocalAudio {
            address: contact.ip(),
            port: media.local_port(),
            session_id: u64::from_str_radix(&ids.next(), 16).unwrap_or(1) >> 1,
            formats: vec![AudioFormat::Pcmu, AudioFormat::Pcma],
            crypto,
            ice,
        };
        let (video_session, local_video) = video_sockets.unzip();
        // No offer, an unreadable one, or one with nothing we support.
        let agreed = wisesip_sdp::parse(call.offer())
            .ok()
            .and_then(|offer| answer_call(&offer, &local, local_video.as_ref()).ok());
        let Some((answer, negotiated)) = agreed else {
            tx.respond(call.reject(488, "Not Acceptable Here"));
            return None;
        };
        tx.respond(call.ringing());
        // The call has its id from here, in the loop's own hands: no command for an earlier
        // call can reach it, whenever the phone hears of this one.
        let id = control.take_id();
        progress.incoming(
            uri_of(call.caller()).to_string(),
            negotiated.video.is_some(),
            invite.headers.call_id().unwrap_or_default().to_string(),
            id,
        );
        let agreed_video = video_session.as_ref().zip(negotiated.video.as_ref());
        let audio = &negotiated.audio;
        let far = |ice, remote| Some(FarPlace { remote, ice });
        let gathering = together(
            self.gather(
                &media,
                Patience::AUDIO,
                far(audio.ice.as_ref(), audio.remote),
            ),
            agreed_video.and_then(|(session, video)| {
                let far = far(video.ice.as_ref(), video.remote);
                self.gather(session.sockets(), Patience::VIDEO, far)
            }),
        );
        let prepared = Box::new(Prepared {
            media,
            video: video_session,
            source,
            sink,
            answer,
            negotiated,
            local,
            local_video,
            cname: format!("{user}@{}", contact.ip()),
        });
        Some(Ringing {
            call,
            peer: from,
            tx,
            due: (!manual).then(|| now + options.answer_after),
            end: if *manual {
                RingEnd::Manual(prepared)
            } else {
                RingEnd::Answer(prepared)
            },
            id,
            gathering,
            accepted: None,
        })
    }

    /// Answer the call that rings for a command: with its video when `with_video` and the
    /// offer has video we can take, else audio only (the video line refused).
    fn answer_manual(
        &self,
        ringing: Ringing,
        with_video: bool,
        settings: &Settings<'_>,
        progress: &Events<'_>,
        active: &mut Option<Active>,
        ended: &mut u32,
    ) {
        let Ringing {
            mut call,
            peer,
            tx,
            due,
            end,
            id,
            ..
        } = ringing;
        let RingEnd::Manual(mut prepared) = end else {
            return;
        };
        if !with_video && prepared.video.is_some() {
            prepared.video = None;
            prepared.local_video = None;
            let audio_only = wisesip_sdp::parse(call.offer())
                .ok()
                .and_then(|offer| answer_call(&offer, &prepared.local, None).ok());
            let Some((answer, negotiated)) = audio_only else {
                let from = uri_of(call.caller()).to_string();
                tx.respond(call.reject(488, "Not Acceptable Here"));
                let _ = progress.send(ListenProgress::Rejected { status: 488, from });
                *ended += 1;
                return;
            };
            prepared.answer = answer;
            prepared.negotiated = negotiated;
        }
        let ringing = Ringing {
            call,
            peer,
            tx,
            due,
            end: RingEnd::Answer(prepared),
            id,
            gathering: None,
            accepted: None,
        };
        self.end_ringing(ringing, settings, progress, active, ended);
    }

    /// Hang up the active call and report how it ended. Before the ACK the BYE has to wait for
    /// it: see [`leave_unacked`](Self::leave_unacked).
    /// With `wait`, the BYE's response is waited for no longer than that: a far end that
    /// has vanished never answers, and the call is over all the same.
    async fn bye_and_finish(
        &self,
        mut call: Active,
        inbox: &mut Inbox<'_>,
        wait: Option<Duration>,
        progress: &Events<'_>,
    ) {
        if call.call.awaits_ack() {
            self.leave_unacked(call, inbox, EndReason::LocalBye, progress)
                .await;
            return;
        }
        call.media.end_sending();
        if let Some(bye) = call.call.bye() {
            let ours = OurBye::of(&bye);
            let sent = self.driver.send_request(bye, call.peer);
            // The far end may hang up at the same moment: its BYE is answered meanwhile.
            let waiting = async {
                match wait {
                    Some(wait) => drop(tokio::time::timeout(wait, sent).await),
                    None => drop(sent.await),
                }
            };
            inbox.answering_crossed_bye(&ours, waiting).await;
        }
        finish(call, EndReason::LocalBye, progress).await;
    }

    /// Hang up a call that has no media, as at shutdown, and wait only a little for an answer from
    /// a peer that is probably gone.
    async fn hang_up_dead(
        &self,
        mut call: Active,
        inbox: &mut Inbox<'_>,
        reason: EndReason,
        progress: &Events<'_>,
    ) {
        call.media.end_sending();
        if call.call.awaits_ack() {
            self.leave_unacked(call, inbox, reason, progress).await;
        } else {
            let _ = self.hang_up_silent(&mut call.call, call.peer).await;
            finish(call, reason, progress).await;
        }
    }

    /// Leave a call whose 200 has no ACK yet. A BYE may not go out before the ACK (RFC 3261
    /// section 15), and the caller, who may have the 200 already, must hear of the end: the call
    /// goes on by itself, with its requests, until its BYE has been answered. Its media stops at
    /// once, which the BYE does not wait for, and its end is reported when both are done, or
    /// when the media has stopped and `SILENT_BYE_WAIT` is over.
    async fn leave_unacked(
        &self,
        active: Active,
        inbox: &mut Inbox<'_>,
        reason: EndReason,
        progress: &Events<'_>,
    ) {
        let peer = active.peer;
        let (call, stopping) = active.leave(reason);
        let (driver, requests) = (self.driver.clone(), inbox.call.take());
        let leaving = self.leaving();
        let left = tokio::spawn(async move {
            hang_up_once_acked(driver, call, peer, requests).await;
            drop(leaving);
        });
        let left = tokio::time::timeout(SILENT_BYE_WAIT, left);
        let (report, _) = tokio::join!(stopping, left);
        let _ = progress.send(ListenProgress::Ended(report));
    }

    /// The ringing period is over: send the final response. A refusal counts as a call that
    /// ended; an answer makes the call `active`.
    fn end_ringing(
        &self,
        ringing: Ringing,
        settings: &Settings<'_>,
        progress: &Events<'_>,
        active: &mut Option<Active>,
        ended: &mut u32,
    ) {
        let Ringing {
            mut call,
            peer,
            tx,
            end,
            id,
            ..
        } = ringing;
        let video = settings.video;
        match end {
            RingEnd::Refuse(refusal) => {
                let from = uri_of(call.caller()).to_string();
                tx.respond(call.reject(refusal.status(), refusal.reason()));
                let _ = progress.send(ListenProgress::Rejected {
                    status: refusal.status(),
                    from,
                });
                *ended += 1;
            }
            RingEnd::Answer(prepared) | RingEnd::Manual(prepared) => {
                let Prepared {
                    media,
                    video: video_session,
                    source,
                    sink,
                    answer,
                    negotiated,
                    local,
                    local_video,
                    cname,
                } = *prepared;
                tx.respond(call.answer(answer.to_bytes().into(), Instant::now()));
                let gate = gate_of(settings.ends, id);
                let video_handle =
                    video_session
                        .zip(negotiated.video.clone())
                        .and_then(|(session, agreed)| {
                            session
                                .start_in_call(
                                    &agreed,
                                    video.source,
                                    video,
                                    cname.clone(),
                                    settings
                                        .live
                                        .map(|l| l.video.clone())
                                        .unwrap_or_default()
                                        .of_call(id),
                                    gate.clone(),
                                )
                                .inspect_err(|e| tracing::warn!("video not started: {e}"))
                                .ok()
                        });
                let format = negotiated.audio.format;
                let answered_at = Instant::now();
                let reoffers = Reoffers::new(
                    local,
                    local_video.filter(|_| video_handle.is_some()),
                    answer,
                    &negotiated,
                    settings.options.hold_at.map(|at| answered_at + at),
                    settings.options.hold_for,
                )
                .with_srtp(self.srtp.clone());
                let sink = sink.of_call(id);
                let media = media.start_in_call(&negotiated.audio, source, sink, cname, gate);
                *active = Some(Active {
                    ice: IceWatch::new(&media, video_handle.as_ref()),
                    call,
                    peer,
                    answered_at,
                    silence: SilenceGuard::new(settings.options.media_timeout, answered_at),
                    reoffers,
                    media,
                    video: video_handle,
                    dtmf_due: (!settings.options.dtmf.is_empty()).then(|| {
                        tokio::time::Instant::from_std(answered_at + settings.options.dtmf_at)
                    }),
                });
                let _ = progress.send(ListenProgress::Answered { format });
            }
        }
    }
}

/// See [`IceWatch::changed`]; never ready without a call.
async fn ice_news(ice: Option<IceWatch>) -> (Vec<IceNews>, IceWatch) {
    match ice {
        Some(mut ice) => (ice.changed().await, ice),
        None => std::future::pending().await,
    }
}

/// Repeat the 200 of `call`, which nobody is in any more, until its ACK comes or is given up,
/// and then hang up; or until the caller hangs up.
async fn hang_up_once_acked(
    driver: Driver,
    mut call: Call,
    peer: SocketAddr,
    mut requests: Option<Requests>,
) {
    let bye = loop {
        let wake = call.next_timeout().map(tokio::time::Instant::from_std);
        tokio::select! {
            item = next_of(&mut requests) => match item {
                Some(Incoming::Ack { request, .. }) => {
                    call.handle_ack(&request);
                    if let Some(bye) = call.bye() {
                        break bye;
                    }
                }
                Some(Incoming::Request { request, tx, .. }) => {
                    if answer_left(&mut call, &request, &tx) {
                        return;
                    }
                }
                // The connection is gone.
                None => return,
            },
            () = sleep_until(wake) => {
                let now = Instant::now();
                if let Some(bye) = call.handle_timeout(now) {
                    break bye;
                }
                if let Some(ok) = call.poll_retransmit(now) {
                    driver.send_stateless(SipMessage::Response(ok), peer);
                }
            }
        }
    };
    let sent = driver.send_request(bye, peer);
    tokio::pin!(sent);
    loop {
        tokio::select! {
            _ = &mut sent => return,
            Some(item) = next_of(&mut requests) => {
                if let Incoming::Request { request, tx, .. } = item {
                    answer_left(&mut call, &request, &tx);
                }
            }
        }
    }
}

/// Answer a request of a call that nobody is in any more. True when it ended the call.
fn answer_left(call: &mut Call, request: &Request, tx: &ServerTx) -> bool {
    if request.method == Method::Cancel {
        tx.respond(call.handle_cancel(request).response);
        return false;
    }
    if let Some(ok) = call.duplicate_invite_reply(request) {
        tx.respond(ok);
        return false;
    }
    let reply = call.handle_request(request);
    tx.respond(reply.response);
    reply.ended
}

/// Answer a request that arrives while a call is up. True when it ended that call.
async fn during_call(
    active: &mut Active,
    request: &Request,
    tx: &ServerTx,
    progress: &Events<'_>,
) -> bool {
    let call = &mut active.call;
    // Our INVITE again: the caller has not seen the 200 yet.
    if let Some(ok) = call.duplicate_invite_reply(request) {
        tx.respond(ok);
        return false;
    }
    // A new call (an INVITE inside our dialog would carry our To tag): one call at a time.
    let new_call =
        request.method == Method::Invite && request.headers.to().is_ok_and(|to| to.tag().is_none());
    if new_call {
        tx.respond(busy(request));
        return false;
    }
    let served = active
        .reoffers
        .serve(call, request, tx, &active.media, active.video.as_ref())
        .await;
    match served.change {
        Some(Change::Hold) => {
            let _ = progress.send(ListenProgress::RemoteHold);
        }
        Some(Change::Resume) => {
            active.silence.restart(Instant::now());
            let _ = progress.send(ListenProgress::RemoteResume);
        }
        None => {}
    }
    served.ended
}

fn busy(request: &Request) -> Response {
    Response::for_request(request, 486, "Busy Here")
}

/// The URI of a From value: what is inside `<...>`, else everything before the parameters.
fn uri_of(from: &str) -> &str {
    match after_angle(from).and_then(|rest| rest.split_once('>')) {
        Some((uri, _)) => uri,
        None => from.split(';').next().unwrap_or(from).trim(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gate::SendGate;
    use wisesip_sdp::{Direction, Negotiated, audio_offer};
    use wisesip_sip::call::CallConfig;

    /// The BYE of a call that is left goes out by itself, so nothing is sent from the moment it
    /// is left, whenever the media is stopped.
    #[tokio::test]
    async fn a_call_that_is_left_sends_nothing_before_its_media_is_stopped() {
        let config = CallConfig {
            user: "1001".into(),
            password: "pw".into(),
            domain: "127.0.0.1".into(),
            target: "1003".into(),
            contact: Uri::new("sip:1001@127.0.0.1:5070"),
            call_id: "c1".into(),
            from_tag: "f1".into(),
            cnonce: "n1".into(),
            session_timer: None,
        };
        let (call, _) = Call::outgoing(config, Vec::new().into()).unwrap();
        let peer: SocketAddr = "127.0.0.1:5060".parse().unwrap();
        let local = LocalAudio {
            address: peer.ip(),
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
                direction: Direction::Inactive,
                event_payload_type: None,
                crypto: None,
                rtcp_mux: false,
                ice: None,
            },
            video: None,
        };
        let gate = SendGate::default();
        let media = MediaSession::bind(peer.ip()).await.unwrap();
        let (source, sink) = (AudioSource::Null, AudioSink::Null);
        let offer = audio_offer(&local);
        let now = Instant::now();
        let media = media.start_in_call(&agreed.audio, source, sink, "a@b".into(), gate.clone());
        let active = Active {
            ice: IceWatch::new(&media, None),
            call,
            peer,
            answered_at: now,
            media,
            video: None,
            silence: SilenceGuard::new(Duration::ZERO, now),
            reoffers: Reoffers::new(local, None, offer, &agreed, None, Duration::ZERO),
            dtmf_due: None,
        };
        assert!(!gate.is_closed());
        let (_call, stopping) = active.leave(EndReason::LocalBye);
        assert!(gate.is_closed(), "it may still send");
        assert_eq!(stopping.await.reason, EndReason::LocalBye);
    }

    #[test]
    fn the_callers_uri_is_taken_out_of_its_from_value() {
        assert_eq!(uri_of("\"A\" <sip:1001@h>;tag=x"), "sip:1001@h");
        assert_eq!(
            uri_of("<sip:1001@h;transport=tcp>;tag=x"),
            "sip:1001@h;transport=tcp"
        );
        assert_eq!(uri_of("sip:1001@h;tag=x"), "sip:1001@h");
    }

    #[test]
    fn an_address_written_in_the_callers_quoted_name_is_not_the_callers_uri() {
        for from in [
            r#""x <sip:1001@h>" <sip:1213@h>;tag=x"#,
            r#""x \" <sip:1001@h>" <sip:1213@h>;tag=x"#,
            r#""x \\" <sip:1213@h>;tag=x"#,
            r#""<" <sip:1213@h>;tag=x"#,
            r#"  "<sip:1001@h>"<sip:1213@h>;tag=x"#,
        ] {
            assert_eq!(uri_of(from), "sip:1213@h", "{from}");
        }
        // A quote that never closes names nobody: not the address after it.
        assert_ne!(uri_of(r#""x <sip:1001@h>;tag=x"#), "sip:1001@h");
    }
}
