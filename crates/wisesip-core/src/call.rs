//! Calls on top of the [`Driver`]: register, INVITE with an audio offer, ACK, audio for a
//! while, BYE.

use crate::client::{
    Account, Client, Ids, RegisterError, RegistrationHandle, resolve, sleep_until,
};
use crate::control::{CallCommand, Control, LiveMedia, gate_of, snapshot};
use crate::driver::{Incoming, OurBye, Queue, SentInvite, TxError};
use crate::gate::Ends;
use crate::gather::together;
use crate::hold::{Change, Own, Reoffers, Step, acknowledge};
use crate::ice::{Ice, IcePair, IceStream, name, name_video};
use crate::line::Patience;
use crate::live::VideoIo;
use crate::media::{
    AudioSetupError, AudioSink, AudioSinkSpec, AudioSource, AudioSourceSpec, IceNews, IceWatch,
    KeysFailed, MediaHandle, SilenceGuard,
};
use crate::moving::Moves;
use crate::state::CallId;
use crate::video::{VideoHandle, VideoOptions, VideoReport, VideoSession};
use std::{
    fmt, io,
    net::SocketAddr,
    time::{Duration, Instant},
};
use tokio::sync::mpsc;
use wisesip_audio::stream::StreamStats;
use wisesip_ice::Role;
use wisesip_sdp::{
    AudioFormat, CallNegotiated, LocalAudio, LocalKey, NegotiateError, SessionDescription,
    accept_call_answer, agreed_offer, audio_offer, call_offer,
};
use wisesip_sip::{
    Request, Response, SipMessage, Uri,
    call::{Call, CallConfig, CallEvent},
    session_timer::{RefreshBy, SessionTimerConfig},
};

/// How long we wait for the far end to answer. The INVITE transaction has no timer of its own
/// once a provisional response has arrived (RFC 3261 Figure 5).
pub const DEFAULT_ANSWER_TIMEOUT: Duration = Duration::from_secs(180);

/// How long setting up a call may take.
#[derive(Clone, Copy)]
struct SetupLimits {
    cancel_after: Option<Duration>,
    answer_timeout: Duration,
}

/// Why a call is being cancelled.
#[derive(Clone, Copy)]
enum Ending {
    /// The caller asked for it (`cancel_after`).
    Cancelled,
    /// The answer limit ran out.
    Timeout,
}

impl Ending {
    fn error(self) -> CallError {
        match self {
            Ending::Cancelled => CallError::Cancelled,
            Ending::Timeout => CallError::Timeout,
        }
    }
}

/// How long we wait for the far end's answer to a BYE we send because its media fell silent: a
/// far end that has gone away may never answer.
pub(crate) const SILENT_BYE_WAIT: Duration = Duration::from_secs(2);

#[derive(Debug, Clone)]
pub struct CallOptions {
    /// An extension (`1003`, dialled at the account's domain) or a whole `sip:` URI.
    pub target: String,
    /// How long to stay in the call before hanging up.
    pub duration: Duration,
    /// What we send.
    pub audio_source: AudioSourceSpec,
    /// Where what we receive goes.
    pub audio_sink: AudioSinkSpec,
    /// End the call (BYE, [`EndReason::MediaTimeout`]) when the far end has sent no RTP and no
    /// RTCP packet for this long. Zero never ends it. [`DEFAULT_MEDIA_TIMEOUT`](crate::media::DEFAULT_MEDIA_TIMEOUT) is the usual.
    pub media_timeout: Duration,
    /// Digits (`0-9 * # A-D`) to send as RFC 4733 events; empty sends none.
    pub dtmf: String,
    /// When the digits go out, counted from the answer.
    pub dtmf_at: Duration,
    /// When our hold goes out, counted from the answer; `None` never holds.
    pub hold_at: Option<Duration>,
    /// How long we stay on hold: from the 2xx to our hold until the resume is sent.
    pub hold_for: Duration,
    /// Cancel the call (CANCEL, [`CallError::Cancelled`]) this long after the first provisional
    /// response, if it is still unanswered. `None` never cancels. With no provisional response
    /// the CANCEL waits for one.
    pub cancel_after: Option<Duration>,
    /// How long to wait for the answer before giving up with a CANCEL and
    /// [`CallError::Timeout`]. [`DEFAULT_ANSWER_TIMEOUT`] is the usual.
    pub answer_timeout: Duration,
    /// The session timer (RFC 4028) to ask for; `None` runs none: no timer header goes out and
    /// a timer the far end names is not taken up. The CLI's default is 1800 s with `Min-SE` 90.
    pub session_expires: Option<SessionTimerConfig>,
}

/// The `status` of a `HoldFailed` that has no response behind it: the hold or resume was refused
/// at once, because a re-INVITE of ours was still in flight.
pub const NO_STATUS: u16 = 0;

/// What happens while a call is set up, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CallProgress {
    Registered {
        expires: u32,
    },
    /// The INVITE is built; `sip_call_id` is its Call-ID header.
    Calling {
        sip_call_id: String,
    },
    Ringing,
    Answered {
        format: AudioFormat,
    },
    /// The far end put the call on hold and we accepted: we send no media until it resumes.
    RemoteHold,
    /// The far end resumed a call it had on hold, and we accepted: we send media again.
    RemoteResume,
    /// The far end accepted our hold: we send no media until we resume.
    Held,
    /// The far end accepted our resume: we send media again where it allows.
    Resumed,
    /// Our hold or resume failed with `status` (or the far end did not answer: 408): the call
    /// goes on as it was, or is hung up when the far end has no such call. `status` is
    /// [`NO_STATUS`] when nothing was sent because a re-INVITE of ours was still in flight.
    HoldFailed {
        status: u16,
    },
    /// ICE has found the way that the audio takes from now on.
    IceConnected(IcePair),
    /// The far end of this stream has not answered ICE for 15 s. What we send may be lost, and we
    /// stop after 30 s; the call ends when no stream has had a way for the media timeout.
    IceInterrupted(IceStream),
    /// ICE has looked for a way for this stream for 15 s in vain. It goes on for some time.
    IceFailed(IceStream),
    /// There is a way for this stream again, or after all.
    IceRestored(IceStream),
    /// A session refresh of ours (RFC 4028) ended the call: the far end answered `status` (481,
    /// or 408 for no answer) and the call is hung up.
    RefreshFailed {
        status: u16,
    },
}

impl From<IceNews> for CallProgress {
    fn from(news: IceNews) -> CallProgress {
        match news {
            IceNews::Connected(pair) => CallProgress::IceConnected(pair),
            IceNews::Interrupted(stream) => CallProgress::IceInterrupted(stream),
            IceNews::Failed(stream) => CallProgress::IceFailed(stream),
            IceNews::Restored(stream) => CallProgress::IceRestored(stream),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndReason {
    /// We hung up.
    LocalBye,
    /// The far end hung up.
    RemoteBye,
    /// We answered and the caller never acknowledged.
    NoAck,
    /// The far end sent no RTP and no RTCP for the media timeout; we hung up.
    MediaTimeout,
    /// The far end was to refresh the session (RFC 4028) and did not in time; we hung up.
    SessionExpired,
    /// The DTLS handshake of a stream gave no keys: the far end is not who it announced, or did
    /// not answer; we hung up.
    NoMediaKeys,
}

/// A call that was answered and has ended.
#[derive(Debug, Clone, PartialEq)]
pub struct CallReport {
    pub reason: EndReason,
    /// From the answer to the end.
    pub duration: Duration,
    /// The audio stream's counters.
    pub stats: StreamStats,
    /// Our holds that the far end accepted.
    pub holds: u32,
    /// Milliseconds from our 200 to our hold to our 200 to our resume, summed.
    pub hold_ms: u64,
    /// Audio and video RTP packets we sent in that time.
    pub hold_rtp_sent: u64,
    /// The far end's holds that we accepted.
    pub remote_holds: u32,
    /// Audio and video RTP packets we sent from our 200 to the far end's hold to our 200 to its
    /// resume (or to the end of the call, if it never resumed).
    pub remote_hold_rtp_sent: u64,
    /// Audio packets received after the last resume, ours or the far end's; 0 if there was none.
    pub rtp_received_after_resume: u64,
    /// Pictures decoded after the last resume; 0 if there was none.
    pub video_decoded_after_resume: u64,
    /// The digits we sent, in order; empty when none went out.
    pub dtmf_sent: String,
    /// The digits we received, in order, each counted once per event.
    pub dtmf_received: String,
    /// RTP and RTCP datagrams dropped because they came from another address than the one the
    /// socket was locked to, on all four sockets.
    pub rtp_foreign: u64,
    /// The session interval the call agreed, in seconds; 0 when it runs no session timer.
    pub session_expires: u32,
    /// Who sends the session refreshes: us, the far end, or nobody.
    pub session_refresher: RefreshBy,
    /// Session refreshes of ours that the far end answered with a 2xx.
    pub session_refreshes_sent: u32,
    /// Session refreshes of the far end that we answered: re-INVITEs that changed nothing.
    pub session_refreshes_received: u32,
    /// The video stream's counters and configuration; `None` for an audio-only call.
    pub video: Option<Box<VideoReport>>,
}

impl CallReport {
    /// The `ENDED` line of the call, as the CLI prints it and the C ABI hands it out: the audio
    /// fields, the video fields when the call had video, the hold fields, the digits sent and
    /// received (`-` for none), the session fields, then the count of foreign datagrams.
    pub fn ended_line(&self) -> String {
        let reason = match self.reason {
            EndReason::LocalBye => "local-bye",
            EndReason::RemoteBye => "remote-bye",
            EndReason::NoAck => "no-ack",
            EndReason::MediaTimeout => "media-timeout",
            EndReason::NoMediaKeys => "no-media-keys",
            EndReason::SessionExpired => "session-expired",
        };
        let s = &self.stats;
        let mut line = format!(
            "ENDED reason={reason} duration={:.1} rtp_sent={} rtp_received={} rtp_lost={} rtp_late={} \
             rtp_dropped={} rtcp_sent={} rtcp_received={}",
            self.duration.as_secs_f64(),
            s.sent,
            s.received,
            s.lost,
            s.late,
            s.dropped,
            s.rtcp_sent,
            s.rtcp_received
        );
        if let Some(video) = &self.video {
            line.push(' ');
            line.push_str(&video.fields());
        }
        line.push_str(&format!(
            " holds={} hold_ms={} hold_rtp_sent={} remote_holds={} remote_hold_rtp_sent={} \
             rtp_received_after_resume={} video_decoded_after_resume={}",
            self.holds,
            self.hold_ms,
            self.hold_rtp_sent,
            self.remote_holds,
            self.remote_hold_rtp_sent,
            self.rtp_received_after_resume,
            self.video_decoded_after_resume
        ));
        let digits = |digits: &str| {
            if digits.is_empty() {
                "-".to_string()
            } else {
                digits.to_string()
            }
        };
        line.push_str(&format!(
            " dtmf_sent={} dtmf_received={}",
            digits(&self.dtmf_sent),
            digits(&self.dtmf_received)
        ));
        line.push_str(&format!(
            " session_expires={} session_refresher={} session_refreshes_sent={} \
             session_refreshes_received={}",
            self.session_expires,
            self.session_refresher.as_str(),
            self.session_refreshes_sent,
            self.session_refreshes_received
        ));
        line.push_str(&format!(" rtp_foreign={}", self.rtp_foreign));
        line
    }
}

#[derive(Debug)]
pub enum CallError {
    Register(RegisterError),
    /// The far end refused the call.
    Rejected {
        status: u16,
        reason: String,
    },
    Timeout,
    /// The call was cancelled before it was answered: by `cancel_after`, and the far end ended
    /// it (or answered just as the CANCEL crossed and was hung up).
    Cancelled,
    /// The far end answered and hung up, and its BYE came before its answer.
    HungUp,
    Transport(io::Error),
    /// The call was answered with a session description we cannot use; it was hung up.
    Media(NegotiateError),
    /// The call cannot be put on the wire (for example a control character in the target).
    InvalidCall(String),
    /// The audio source or sink cannot be used; nothing was sent.
    Audio(AudioSetupError),
    /// The media may only go through relays ([`Ice::RelayOnly`]), and there is not one for each
    /// stream; nothing was sent.
    Relay(&'static str),
}

impl fmt::Display for CallError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CallError::Register(e) => write!(f, "registration failed: {e}"),
            CallError::Rejected { status, reason } => write!(f, "{status} {reason}"),
            CallError::Timeout => f.write_str("timeout"),
            CallError::Cancelled => f.write_str("cancelled"),
            CallError::HungUp => f.write_str("the far end hung up"),
            CallError::Transport(e) => write!(f, "transport error: {e}"),
            CallError::Media(e) => write!(f, "media: {e}"),
            CallError::InvalidCall(why) => write!(f, "invalid call: {why}"),
            CallError::Audio(e) => write!(f, "{e}"),
            CallError::Relay(why) => write!(f, "relay only: {why}"),
        }
    }
}

impl std::error::Error for CallError {}

impl From<TxError> for CallError {
    fn from(e: TxError) -> Self {
        match e {
            TxError::Timeout => CallError::Timeout,
            TxError::Transport(e) => CallError::Transport(e),
        }
    }
}

impl Client {
    /// Register `account`, call `options.target`, stay in the call for `options.duration`, hang
    /// up and unregister. `progress` is told each step as it happens; a closed channel is ignored.
    ///
    /// Every request goes to the account's registrar address, which acts as our outbound proxy.
    pub async fn call(
        &self,
        account: Account,
        options: CallOptions,
        progress: mpsc::UnboundedSender<CallProgress>,
    ) -> Result<CallReport, CallError> {
        self.call_with_video(account, options, VideoOptions::default(), progress)
            .await
    }

    /// [`call`](Client::call), offering video too when `video` has a source. A far end that
    /// declines it leaves an audio-only call.
    pub async fn call_with_video(
        &self,
        account: Account,
        options: CallOptions,
        video: VideoOptions,
        progress: mpsc::UnboundedSender<CallProgress>,
    ) -> Result<CallReport, CallError> {
        // Before anything goes on the wire: a source or sink that cannot work ends it here.
        let source = AudioSource::open(&options.audio_source).map_err(CallError::Audio)?;
        let sink = AudioSink::create(&options.audio_sink).map_err(CallError::Audio)?;
        let registration = self
            .keep_registered(account.clone())
            .await
            .map_err(CallError::Register)?;
        let _ = progress.send(CallProgress::Registered {
            expires: registration.expires(),
        });
        let result = self
            .call_registered(
                account,
                options,
                video,
                source,
                sink,
                VideoIo::default(),
                &mut Control::none(),
                &progress,
            )
            .await;
        // The registration goes whatever became of the call; failing to remove it does not
        // change the call's outcome.
        if let Err(e) = registration.unregister().await {
            tracing::warn!("could not unregister: {e}");
        }
        result
    }

    /// A call on command, for an account that is registered already: call `options.target`
    /// with `live` media and stay in the call until `commands` says otherwise, or the far end or
    /// the media ends it (`options.duration` is not used). `HangUp` cancels the call before it
    /// is answered and hangs up after; `Hold`, `Resume`, `Dtmf` and `Snapshot` act on the
    /// call that runs. The registration is the caller's: it is neither made nor removed here.
    ///
    /// The second item of the result is whether `Stop` was taken: the call has been ended then
    /// and the caller is to stop too. A sender that is dropped is "no more commands".
    #[doc(hidden)]
    pub async fn call_controlled(
        &self,
        account: Account,
        options: CallOptions,
        video: VideoOptions,
        live: LiveMedia,
        commands: &mut mpsc::UnboundedReceiver<CallCommand>,
        progress: &mpsc::UnboundedSender<CallProgress>,
    ) -> (Result<CallReport, CallError>, bool) {
        let (result, stop, _) = self
            .call_controlled_with(
                account,
                options,
                video,
                live,
                Control::new(commands),
                progress,
            )
            .await;
        (result, stop)
    }

    /// [`call_controlled`](Client::call_controlled) that also ends the call, as for a `Stop`,
    /// when `registration` is lost. The third item of the result is that loss, when it came.
    /// The loop is on the call `call` from its first line: a command addressed to another call
    /// is dropped.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn call_controlled_watching(
        &self,
        account: Account,
        options: CallOptions,
        video: VideoOptions,
        live: LiveMedia,
        commands: &mut mpsc::UnboundedReceiver<CallCommand>,
        registration: &mut RegistrationHandle,
        queue: &mut Queue,
        ends: &Ends,
        call: Option<CallId>,
        progress: &mpsc::UnboundedSender<CallProgress>,
    ) -> (Result<CallReport, CallError>, bool, Option<RegisterError>) {
        self.call_controlled_with(
            account,
            options,
            video,
            live,
            Control::watching(commands, registration)
                .on_call(call)
                .reading(queue)
                .until(ends),
            progress,
        )
        .await
    }

    async fn call_controlled_with(
        &self,
        account: Account,
        options: CallOptions,
        video: VideoOptions,
        live: LiveMedia,
        mut control: Control<'_>,
        progress: &mpsc::UnboundedSender<CallProgress>,
    ) -> (Result<CallReport, CallError>, bool, Option<RegisterError>) {
        let result = self
            .call_registered(
                account,
                options,
                video,
                live.source(),
                live.sink(),
                live.video,
                &mut control,
                progress,
            )
            .await;
        (result, control.stop, control.lost)
    }

    /// Where the requests of a call go.
    async fn look_up(&self, host: &str, port: u16) -> io::Result<SocketAddr> {
        #[cfg(test)]
        if let Some(gate) = &self.lookup_gate {
            gate.wait().await;
        }
        resolve(host, port, self.driver.local_addr()).await
    }

    /// The call itself, once registered.
    #[allow(clippy::too_many_arguments)]
    async fn call_registered(
        &self,
        account: Account,
        options: CallOptions,
        video: VideoOptions,
        source: AudioSource,
        sink: AudioSink,
        io: VideoIo,
        control: &mut Control<'_>,
        progress: &mpsc::UnboundedSender<CallProgress>,
    ) -> Result<CallReport, CallError> {
        let (host, port) = account.server();
        // It may take long, and the phone dials by now: requests are answered meanwhile, and a
        // hang-up, a stop or a lost registration ends the call, with nothing sent.
        let proxy = unless_ended(control, self.look_up(&host, port)).await?;
        let proxy = proxy.map_err(CallError::Transport)?;
        let contact = self.driver.contact_addr(proxy);
        let relay_only = self.ice == Ice::RelayOnly;
        let bound = self.bind_audio(contact.ip()).await;
        let (media, crypto) = bound.map_err(CallError::Transport)?;
        let (mut video_session, mut local_video) = self
            .bind_video(&video, contact.ip())
            .await
            .map_err(CallError::Transport)?
            .unzip();
        let ids = Ids::new();
        let ice = self
            .describe_ice(&media, contact.ip())
            .map_err(CallError::Transport)?;
        if let Some((session, local)) = video_session.as_ref().zip(local_video.as_mut()) {
            local.ice = self
                .describe_ice(session.sockets(), contact.ip())
                .map_err(CallError::Transport)?;
        }
        let of_video = video_session.as_ref().map(VideoSession::sockets);
        let gathering = together(
            self.gather(&media, Patience::AUDIO, None),
            of_video.and_then(|sockets| self.gather(sockets, Patience::VIDEO, None)),
        );
        let mut local = LocalAudio {
            address: contact.ip(),
            port: media.local_port(),
            session_id: session_id(&ids),
            formats: vec![AudioFormat::Pcmu, AudioFormat::Pcma],
            crypto,
            ice,
        };
        let mut media = media;
        if let Some(gathering) = gathering {
            let found = unless_ended(control, gathering).await?;
            let no_relay = CallError::Relay("there is no relay");
            if let Some(found) = found.audio {
                if !name(&mut local, &found, self.ice) {
                    return Err(no_relay);
                }
                media = media.keeping(found.keeper, relay_only);
            }
            if let Some((found, local)) = found.video.zip(local_video.as_mut()) {
                if !name_video(local, &found, self.ice) {
                    return Err(no_relay);
                }
                video_session = video_session.map(|v| v.keeping(found.keeper, relay_only));
            }
        }
        let cname = format!("{}@{}", account.user, local.address);
        let media = media.with_ice(local.ice.clone(), Role::Controlling);
        let video_ice = local_video.as_ref().and_then(|local| local.ice.clone());
        let video_session = video_session.map(|v| v.with_ice(video_ice, Role::Controlling));
        let describe = |local: &LocalAudio| match &local_video {
            Some(local_video) => call_offer(local, local_video),
            None => audio_offer(local),
        };
        let mut offer = describe(&local);
        // What a far end that takes nothing but SRTP is offered once it has refused `offer`.
        let mut fallback = local.crypto.clone().filter(|key| key.optional).map(|key| {
            let mut insisting = describe(&LocalAudio {
                crypto: Some(LocalKey {
                    optional: false,
                    ..key
                }),
                ..local.clone()
            });
            insisting.origin.session_version += 1;
            insisting
        });
        let (mut call, invite) = Call::outgoing(
            CallConfig {
                user: account.user.clone(),
                password: account.password,
                domain: account.domain,
                target: options.target,
                contact: Uri::new(format!(
                    "sip:{}@{contact}{}",
                    account.user,
                    self.contact_parameters()
                )),
                call_id: format!("{}@{}", ids.next(), contact.ip()),
                from_tag: ids.next(),
                cnonce: ids.next(),
                session_timer: options.session_expires,
            },
            offer.to_bytes().into(),
        )
        .map_err(|e| CallError::InvalidCall(e.to_string()))?;
        if let Some(fallback) = &fallback {
            call.offer_after_488(fallback.to_bytes().into());
        }
        let _ = progress.send(CallProgress::Calling {
            sip_call_id: invite.headers.call_id().unwrap_or_default().to_string(),
        });

        // From here on, requests from the far end are ours to answer.
        let mut own_queue;
        let incoming = match control.queue.take() {
            Some(queue) => queue,
            None => {
                own_queue = Queue::new(&self.driver);
                &mut own_queue
            }
        };
        let mut unended = None;
        let setup = self
            .invite_until_answered(
                &mut call,
                invite,
                proxy,
                &mut offer,
                &mut fallback,
                progress,
                incoming,
                control,
                SetupLimits {
                    cancel_after: options.cancel_after,
                    answer_timeout: options.answer_timeout,
                },
                &mut unended,
            )
            .await;
        let (mut responses, negotiated) = match setup {
            Ok(setup) => setup,
            Err(e) => {
                // The call is over for its owner; the INVITE may not be.
                if let Some(responses) = unended {
                    self.finish_invite(call, responses, proxy);
                }
                return Err(e);
            }
        };
        let answered_at = Instant::now();
        let _ = progress.send(CallProgress::Answered {
            format: negotiated.audio.format,
        });
        let gate = gate_of(control.ends, control.call);
        let video_handle =
            video_session
                .zip(negotiated.video.clone())
                .and_then(|(session, agreed)| {
                    session
                        .start_in_call(
                            &agreed,
                            video.source,
                            &video,
                            cname.clone(),
                            io.of_call(control.call),
                            gate.clone(),
                        )
                        .inspect_err(|e| tracing::warn!("video not started: {e}"))
                        .ok()
                });
        // Our re-offers keep the session as agreed, not as first offered.
        let session = agreed_offer(&offer, &negotiated);
        let mut reoffers = Reoffers::new(
            local,
            local_video.filter(|_| video_handle.is_some()),
            session,
            &negotiated,
            options.hold_at.map(|at| answered_at + at),
            options.hold_for,
        )
        .with_srtp(self.srtp.clone());
        reoffers.seeded_from(&offer);
        let sink = sink.of_call(control.call);
        let media = media.start_in_call(&negotiated.audio, source, sink, cname, gate);
        let mut silence = SilenceGuard::new(options.media_timeout, answered_at);
        // The 2xx we send to the far end's re-INVITEs go on this transport's timers.
        call.set_transport(self.driver.timers(), self.driver.is_reliable());

        // In the call. Whatever ends it, its streams stop sending before the far end is told
        // (`end_sending`), and are stopped when that is done: to stop one is to wait for it, and
        // so for a callback of the app.
        // A repeated 2xx means the peer has not seen our ACK yet.
        // A call on command has no fixed duration.
        let hang_up_at =
            (!control.attached()).then(|| tokio::time::Instant::now() + options.duration);
        // Digits wait for their time, counted from the answer.
        let mut dtmf_due = (!options.dtmf.is_empty())
            .then(|| tokio::time::Instant::from_std(answered_at + options.dtmf_at));
        let mut ice = IceWatch::new(&media, video_handle.as_ref());
        let mut proxy = proxy;
        let mut moves = Moves::new(&self.driver);
        let ended = loop {
            // Counted at the sockets of every stream; not while the far end holds the call.
            let silent_at = silence
                .deadline(
                    last_heard(&media, video_handle.as_ref()),
                    reoffers.held(),
                    ice.stuck(reoffers.held()),
                )
                .map(tokio::time::Instant::from_std);
            let wake = reoffers
                .wake(call.next_timeout(), &mut call, Instant::now())
                .map(tokio::time::Instant::from_std);
            let hold_due = reoffers.due();
            let no_keys = KeysFailed::any(
                Some(media.keys_failed.clone()),
                video_handle.as_ref().map(|v| v.keys_failed.clone()),
            );
            tokio::select! {
                () = sleep_until(wake) => {
                    let now = Instant::now();
                    if let Some(bye) = call.session_expired(now) {
                        // The far end was to refresh the session and has not: it is gone.
                        media.end_sending();
                        break Ok(self.hang_up_expired(bye, proxy).await);
                    }
                    if let Some(bye) = call.handle_timeout(now) {
                        // The far end never acknowledged our 200 to its re-INVITE: hang up,
                        // without waiting for a peer that is probably gone.
                        media.end_sending();
                        let sent = self.driver.send_request(bye, proxy);
                        tokio::spawn(async move {
                            let _ = sent.await;
                        });
                        break Ok(EndReason::NoAck);
                    }
                    if let Some(ok) = call.poll_retransmit(now) {
                        self.driver.send_stateless(SipMessage::Response(ok), proxy);
                    }
                    let video = video_handle.as_ref();
                    reoffers.refresh(&mut call, &self.driver, proxy, now, &media, video);
                }
                () = sleep_until(silent_at) => {
                    // The deadline was set before the latest packets: look again.
                    let heard = last_heard(&media, video_handle.as_ref());
                    let held = reoffers.held();
                    let deadline = silence.deadline(heard, held, ice.stuck(held));
                    if deadline.is_some_and(|at| at <= Instant::now()) {
                        media.end_sending();
                        break Ok(self.hang_up_silent(&mut call, proxy).await);
                    }
                }
                () = no_keys => {
                    media.end_sending();
                    let _ = self.hang_up_silent(&mut call, proxy).await;
                    break Ok(EndReason::NoMediaKeys);
                }
                news = moves.next() => {
                    let video = video_handle.as_ref();
                    self.move_call(
                        news, &mut moves, &account.user, &mut call, &mut proxy, &mut reoffers, &media, video,
                    );
                }
                news = ice.changed() => {
                    for news in news {
                        let _ = progress.send(news.into());
                    }
                }
                () = sleep_until(dtmf_due) => {
                    dtmf_due = None;
                    media.send_dtmf(&options.dtmf);
                }
                () = sleep_until(hold_due) => {
                    reoffers.start(&mut call, &self.driver, proxy, &media, video_handle.as_ref());
                }
                update = reoffers.next_response() => {
                    let own = reoffers
                        .settle(update, &mut call, &self.driver, proxy, &media, video_handle.as_ref())
                        .await;
                    match own {
                        Own::Nothing => {}
                        Own::Held => {
                            let _ = progress.send(CallProgress::Held);
                        }
                        Own::Resumed => {
                            silence.restart(Instant::now());
                            let _ = progress.send(CallProgress::Resumed);
                        }
                        Own::Failed { status } => {
                            // The media limit counts again, from now.
                            silence.restart(Instant::now());
                            let _ = progress.send(CallProgress::HoldFailed { status });
                        }
                        Own::Ended { status, bye, refresh } => {
                            let _ = progress.send(if refresh {
                                CallProgress::RefreshFailed { status }
                            } else {
                                CallProgress::HoldFailed { status }
                            });
                            // The far end has no such call or does not answer: hang up without
                            // waiting for it.
                            media.end_sending();
                            let sent = self.driver.send_request(bye, proxy);
                            tokio::spawn(async move {
                                let _ = sent.await;
                            });
                            break Ok(EndReason::LocalBye);
                        }
                    }
                }
                () = sleep_until(hang_up_at) => {
                    media.end_sending();
                    break self.hang_up_answering(&mut call, proxy, incoming).await.map(|()| EndReason::LocalBye);
                }
                command = control.next() => match command {
                    CallCommand::HangUp | CallCommand::Stop => {
                        control.stop |= matches!(command, CallCommand::Stop);
                        media.end_sending();
                        // The person hung up: the call is over for them now, whether or not
                        // a far end that may have vanished ever answers the BYE.
                        let hung_up = self.hang_up_answering(&mut call, proxy, incoming);
                        let _ = tokio::time::timeout(SILENT_BYE_WAIT, hung_up).await;
                        break Ok(EndReason::LocalBye);
                    }
                    CallCommand::Dtmf(digits) => media.send_dtmf(&digits),
                    CallCommand::Hold => {
                        if !reoffers.request(Step::Hold) && reoffers.in_flight() {
                            let _ = progress.send(CallProgress::HoldFailed { status: NO_STATUS });
                        }
                    }
                    CallCommand::Resume => {
                        if !reoffers.request(Step::Resume) && reoffers.in_flight() {
                            let _ = progress.send(CallProgress::HoldFailed { status: NO_STATUS });
                        }
                    }
                    CallCommand::Follow { hold, not_before } => {
                        reoffers.follow(hold, not_before);
                    }
                    CallCommand::Snapshot(reply) => {
                        let _ = reply.send(
                            snapshot(answered_at, &media, video_handle.as_ref(), &reoffers).await,
                        );
                    }
                    // Nothing rings here, and a call is up already (`Control::next` has taken
                    // an addressed command out of its wrapper).
                    CallCommand::Answer { .. }
                    | CallCommand::Reject
                    | CallCommand::Dial { .. }
                    | CallCommand::Addressed { .. } => {}
                },
                Some(update) = responses.recv() => {
                    if let Ok(response) = update
                        && let CallEvent::ResendAck(ack) =
                            call.handle_response_at(&response, Instant::now())
                    {
                        self.driver.send_stateless(SipMessage::Request(ack), proxy);
                    }
                }
                request = incoming.next() => match request {
                    Some(Incoming::Request { request, tx, .. }) => {
                        let served = reoffers
                            .serve(&mut call, &request, &tx, &media, video_handle.as_ref())
                            .await;
                        match served.change {
                            Some(Change::Hold) => {
                                let _ = progress.send(CallProgress::RemoteHold);
                            }
                            Some(Change::Resume) => {
                                silence.restart(Instant::now());
                                let _ = progress.send(CallProgress::RemoteResume);
                            }
                            None => {}
                        }
                        if served.ended {
                            break Ok(EndReason::RemoteBye);
                        }
                    }
                    // The ACK for a 2xx of ours to the far end's re-INVITE.
                    Some(Incoming::Ack { request, .. }) => {
                        acknowledge(&mut call, &request, &media, video_handle.as_ref());
                    }
                    // The driver let go of us: its connection is gone.
                    None => {
                        break Err(CallError::Transport(io::Error::new(
                            io::ErrorKind::ConnectionAborted,
                            "the connection was lost",
                        )));
                    }
                },
            }
        };
        // The audio stops and the recording is written whatever became of the BYE.
        let duration = answered_at.elapsed();
        let sent = media.rtp_sent() + video_handle.as_ref().map_or(0, VideoHandle::rtp_sent);
        let media_end = media.finish().await;
        let video = match video_handle {
            Some(handle) => handle.stop().await,
            None => None,
        };
        let held = reoffers.report(sent, &media_end.stats, video.as_deref());
        let refreshes = reoffers.refreshes();
        Ok(CallReport {
            reason: ended?,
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
            session_expires: call.session_interval(),
            session_refresher: call.session_refresher(),
            session_refreshes_sent: refreshes.0,
            session_refreshes_received: refreshes.1,
            video,
        })
    }

    /// Send the INVITE (and once more with credentials when challenged) until the call is
    /// answered, acknowledging the 2xx. Returns the channel that carries repeats of the 2xx.
    /// `call` sends `fallback` in place of `offer` when that is not acceptable to the far end;
    /// `offer` is then that one.
    ///
    /// The call is cancelled (RFC 3261 section 9.1) when `limits.cancel_after` has passed since
    /// the first provisional response, and when `limits.answer_timeout` runs out. The result is
    /// then [`CallError::Cancelled`] or [`CallError::Timeout`] once the far end has ended the
    /// INVITE; a 2xx that crossed the CANCEL is acknowledged and hung up first.
    ///
    /// When the call is given up before the far end has ended the INVITE, or may still repeat its
    /// 2xx, `unended` is left with the INVITE's responses: [`finish_invite`](Self::finish_invite) listens on.
    #[allow(clippy::too_many_arguments)]
    async fn invite_until_answered(
        &self,
        call: &mut Call,
        mut invite: Request,
        proxy: SocketAddr,
        offer: &mut SessionDescription,
        fallback: &mut Option<SessionDescription>,
        progress: &mpsc::UnboundedSender<CallProgress>,
        incoming: &mut Queue,
        control: &mut Control<'_>,
        limits: SetupLimits,
        unended: &mut Option<mpsc::UnboundedReceiver<Result<Response, TxError>>>,
    ) -> Result<
        (
            mpsc::UnboundedReceiver<Result<Response, TxError>>,
            CallNegotiated,
        ),
        CallError,
    > {
        let answer_deadline = tokio::time::Instant::now() + limits.answer_timeout;
        // Why the call is being cancelled, once it is.
        let mut ending: Option<Ending> = None;
        // When we stop waiting for the far end to end the INVITE after our CANCEL went out.
        let mut give_up: Option<tokio::time::Instant> = None;
        // The person (or the phone's stop, or a lost registration) ended the call: nobody is
        // kept waiting for a far end that may be silent.
        let mut by_command = false;
        'transaction: loop {
            let SentInvite { mut responses, via } =
                self.driver.send_invite_with_via(invite, proxy).await?;
            // Counted from the first provisional response to this INVITE.
            let mut cancel_due: Option<tokio::time::Instant> = None;
            loop {
                // Responses and requests come on two channels. The responses that came before a
                // request are in theirs by the time it is out of its own, and go first: what is
                // right behind the 200 is for the call that the 200 sets up.
                if responses.is_empty()
                    && let Some(request) = incoming.ahead.pop_front()
                {
                    let Some(request) = incoming.screened(request) else {
                        continue;
                    };
                    // No call is up yet, so whatever arrives is refused; except the BYE that
                    // overtook the 200. The call is over, and its INVITE is given up.
                    if answer(call, request) {
                        if ending.is_none() {
                            self.begin_cancel(call, &via, proxy, &mut give_up, true);
                        }
                        *unended = Some(responses);
                        return Err(ending.map_or(CallError::HungUp, Ending::error));
                    }
                    continue;
                }
                let update = tokio::select! {
                    update = responses.recv() => update,
                    Some(request) = incoming.channel.recv(), if incoming.ahead.is_empty() => {
                        if let Some(request) = incoming.screened(request) {
                            incoming.ahead.push_back(request);
                        }
                        continue;
                    }
                    // The person ends the call before it is answered: as if `cancel_after` ran
                    // out. Nothing else they can ask of a call that is not up yet.
                    command = control.next() => {
                        match command {
                            CallCommand::HangUp | CallCommand::Stop => {
                                control.stop |= matches!(command, CallCommand::Stop);
                                if ending.is_none() {
                                    ending = Some(Ending::Cancelled);
                                    self.begin_cancel(call, &via, proxy, &mut give_up, true);
                                }
                                // A CANCEL that waits for a provisional response, or a
                                // cancel already on its way (a timer's too), is given up after
                                // the same wait, counted from the command.
                                by_command = true;
                                let latest = tokio::time::Instant::now() + SILENT_BYE_WAIT;
                                give_up = Some(give_up.map_or(latest, |at| at.min(latest)));
                            }
                            // No call is up to hold, count or ring.
                            _ => {}
                        }
                        continue;
                    }
                    () = sleep_until(ending.is_none().then_some(answer_deadline)) => {
                        ending = Some(Ending::Timeout);
                        self.begin_cancel(call, &via, proxy, &mut give_up, false);
                        continue;
                    }
                    () = sleep_until(cancel_due.filter(|_| ending.is_none())) => {
                        ending = Some(Ending::Cancelled);
                        self.begin_cancel(call, &via, proxy, &mut give_up, false);
                        continue;
                    }
                    () = sleep_until(give_up) => {
                        *unended = Some(responses);
                        return Err(ending.unwrap_or(Ending::Timeout).error());
                    }
                };
                let response = update.ok_or_else(|| {
                    CallError::Transport(io::Error::new(
                        io::ErrorKind::BrokenPipe,
                        "driver stopped",
                    ))
                })??;
                if response.status < 200
                    && cancel_due.is_none()
                    && let Some(after) = limits.cancel_after
                {
                    cancel_due = Some(tokio::time::Instant::now() + after);
                }
                match call.handle_response_at(&response, Instant::now()) {
                    CallEvent::Send(next) => {
                        // From here on the answer is to the other offer.
                        if let Some(sent) = fallback.take_if(|f| f.to_bytes() == next.body[..]) {
                            *offer = sent;
                        }
                        invite = next;
                        continue 'transaction;
                    }
                    CallEvent::Ringing => {
                        let _ = progress.send(CallProgress::Ringing);
                    }
                    CallEvent::Cancel(cancel) => {
                        self.send_cancel(cancel, proxy, &mut give_up, by_command);
                    }
                    CallEvent::Cancelled => {
                        return Err(ending.unwrap_or(Ending::Cancelled).error());
                    }
                    CallEvent::HungUp { ack, bye } => {
                        self.driver.send_stateless(SipMessage::Request(ack), proxy);
                        let sent = self.driver.send_request(bye, proxy);
                        let _ = tokio::time::timeout(SILENT_BYE_WAIT, sent).await;
                        // The 2xx may come again, and from another fork.
                        *unended = Some(responses);
                        return Err(ending.unwrap_or(Ending::Cancelled).error());
                    }
                    CallEvent::Answered { ack, answer } => {
                        self.driver.send_stateless(SipMessage::Request(ack), proxy);
                        let negotiated = wisesip_sdp::parse(&answer)
                            .map_err(|_| NegotiateError::NoAudioStream)
                            .and_then(|answer| accept_call_answer(offer, &answer));
                        return match negotiated {
                            Ok(negotiated) => Ok((responses, negotiated)),
                            Err(e) => {
                                // Answered, but unusable: the call exists, so end it properly. The
                                // BYE is repeated for as long as it takes, whoever waits for it.
                                let ended = self.hang_up(call, proxy);
                                let _ = tokio::time::timeout(SILENT_BYE_WAIT, ended).await;
                                Err(CallError::Media(e))
                            }
                        };
                    }
                    CallEvent::Failed { status, reason } => {
                        return Err(CallError::Rejected { status, reason });
                    }
                    CallEvent::ResendAck(_) | CallEvent::Ignored => {}
                }
            }
        }
    }

    /// Ask `call` to cancel the INVITE that went out with `via`: the CANCEL goes now after a
    /// provisional response, else it comes with the first one (`CallEvent::Cancel`).
    fn begin_cancel(
        &self,
        call: &mut Call,
        via: &str,
        proxy: SocketAddr,
        give_up: &mut Option<tokio::time::Instant>,
        by_command: bool,
    ) {
        if let Some(cancel) = call.cancel(via) {
            self.send_cancel(cancel, proxy, give_up, by_command);
        }
    }

    /// Put the CANCEL on the wire, and start the clock on how long we wait for the INVITE's end:
    /// `SILENT_BYE_WAIT` when a command ended the call, else `64 * T1`.
    fn send_cancel(
        &self,
        cancel: Request,
        proxy: SocketAddr,
        give_up: &mut Option<tokio::time::Instant>,
        by_command: bool,
    ) {
        // Queued at once; its own response (200, or 481 when the INVITE is already over) tells
        // us nothing the INVITE's final response does not, so nobody waits for it.
        drop(self.driver.send_cancel(cancel, proxy));
        let wait = if by_command {
            SILENT_BYE_WAIT
        } else {
            self.driver.timers().t1 * 64
        };
        *give_up = Some(tokio::time::Instant::now() + wait);
    }

    /// The call was given up while the far end had not ended the INVITE. Keep the transaction
    /// until it ends, for at most `64 * T1`: a provisional response gets the CANCEL held back
    /// for it, and a final failure ends it. The 2xx of each fork gets its ACK and a BYE (the ACK
    /// alone when its call's BYE came first), and each copy of it the ACK again, for `64 * T1`
    /// from the first 2xx: as long as the driver hands them on.
    fn finish_invite(
        &self,
        mut call: Call,
        mut responses: mpsc::UnboundedReceiver<Result<Response, TxError>>,
        proxy: SocketAddr,
    ) {
        let driver = self.driver.clone();
        let wait = driver.timers().t1 * 64;
        tokio::spawn(async move {
            let mut until = tokio::time::Instant::now() + wait;
            let mut answered = false;
            loop {
                let response = tokio::select! {
                    response = responses.recv() => match response {
                        Some(Ok(response)) => response,
                        // The transaction ended: its timer, or the transport's end.
                        Some(Err(_)) | None => return,
                    },
                    () = tokio::time::sleep_until(until) => return,
                };
                if (200..300).contains(&response.status) && !answered {
                    answered = true;
                    until = tokio::time::Instant::now() + wait;
                }
                match call.handle_response_at(&response, Instant::now()) {
                    CallEvent::Cancel(cancel) => drop(driver.send_cancel(cancel, proxy)),
                    CallEvent::HungUp { ack, bye } => {
                        driver.send_stateless(SipMessage::Request(ack), proxy);
                        // Queued at once; nobody waits for its answer.
                        drop(driver.send_request(bye, proxy));
                    }
                    // A copy of a 2xx, or the 2xx of a call whose BYE came first.
                    CallEvent::ResendAck(ack) => {
                        driver.send_stateless(SipMessage::Request(ack), proxy);
                    }
                    // The call was cancelled: a final response of any kind ends the INVITE.
                    CallEvent::Cancelled | CallEvent::Failed { .. } => return,
                    CallEvent::Send(_)
                    | CallEvent::Answered { .. }
                    | CallEvent::Ringing
                    | CallEvent::Ignored => {}
                }
            }
        });
    }

    /// Send BYE to a far end that has gone silent and wait a short while for its response. The
    /// call is over all the same, whatever becomes of the BYE: a far end that has gone away
    /// does not answer, and a connection that is gone cannot send it.
    pub(crate) async fn hang_up_silent(&self, call: &mut Call, proxy: SocketAddr) -> EndReason {
        let _ = tokio::time::timeout(SILENT_BYE_WAIT, self.hang_up(call, proxy)).await;
        EndReason::MediaTimeout
    }

    /// Send the BYE of a session that expired, and wait a short while for its response: a far
    /// end that has gone away may never answer. The call is over all the same.
    pub(crate) async fn hang_up_expired(&self, bye: Request, peer: SocketAddr) -> EndReason {
        let _ = tokio::time::timeout(SILENT_BYE_WAIT, self.driver.send_request(bye, peer)).await;
        EndReason::SessionExpired
    }

    /// [`hang_up`](Self::hang_up), answering the far end's BYE if it hangs up at the same moment:
    /// it waits for that answer as we do for ours.
    async fn hang_up_answering(
        &self,
        call: &mut Call,
        proxy: SocketAddr,
        incoming: &mut Queue,
    ) -> Result<(), CallError> {
        if let Some(bye) = call.bye() {
            let ours = OurBye::of(&bye);
            let sent = self.driver.send_request(bye, proxy);
            incoming.answering_crossed_bye(&ours, sent).await?;
        }
        Ok(())
    }

    /// Send BYE and wait for its final response. Any final response ends the call.
    async fn hang_up(&self, call: &mut Call, proxy: SocketAddr) -> Result<(), CallError> {
        if let Some(bye) = call.bye() {
            self.driver.send_request(bye, proxy).await?;
        }
        Ok(())
    }
}

/// When the far end last sent an RTP or RTCP packet on any stream of the call.
pub(crate) fn last_heard(media: &MediaHandle, video: Option<&VideoHandle>) -> Option<Instant> {
    [media.last_heard(), video.and_then(VideoHandle::last_heard)]
        .into_iter()
        .flatten()
        .max()
}

/// Do `work` before a call of ours has its INVITE, unless the call is ended first: a hang-up, a
/// stop and a lost registration are read at once, and win when they are there with the output.
/// The call is then ended as a hang-up before any answer ends it. Requests are answered meanwhile.
async fn unless_ended<T>(
    control: &mut Control<'_>,
    work: impl Future<Output = T>,
) -> Result<T, CallError> {
    let mut queue = control.queue.take();
    let watched = async {
        tokio::pin!(work);
        loop {
            tokio::select! {
                biased;
                command = control.next() => {
                    if matches!(command, CallCommand::HangUp | CallCommand::Stop) {
                        control.stop |= matches!(command, CallCommand::Stop);
                        return Err(CallError::Cancelled);
                    }
                    // Nothing else can be asked of a call that is not up yet.
                }
                output = &mut work => return Ok(output),
            }
        }
    };
    let output = refusing(queue.as_deref_mut(), watched).await;
    control.queue = queue;
    output
}

/// Run `work`, before a call of ours has its INVITE: what is in `queue`, and what comes, is
/// refused as while the call is being set up, which dropping it does.
async fn refusing<T>(queue: Option<&mut Queue>, work: impl Future<Output = T>) -> T {
    tokio::pin!(work);
    let Some(queue) = queue else {
        return work.await;
    };
    loop {
        tokio::select! {
            output = &mut work => return output,
            Some(request) = queue.next() => drop(request),
        }
    }
}

/// Answer a request from the far end while the call is being set up. No call is up yet, so no
/// re-INVITE is taken. True when it ended the call: a BYE that came before the 200.
fn answer(call: &mut Call, incoming: Incoming) -> bool {
    match incoming {
        Incoming::Request { request, tx, .. } => {
            let reply = call.handle_request(&request);
            tx.respond(reply.response);
            reply.ended
        }
        Incoming::Ack { .. } => false,
    }
}

/// A session id for `o=`: any number that fits 63 bits.
fn session_id(ids: &Ids) -> u64 {
    u64::from_str_radix(&ids.next(), 16).unwrap_or(1) >> 1
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::Checkpoint;
    use crate::{Driver, TcpTransport, UdpTransport, client::Transport};
    use std::{collections::HashMap, sync::Arc};
    use tokio::net::{TcpListener, UdpSocket};
    use wisesip_sip::parse;

    #[tokio::test]
    async fn a_lookup_goes_on_when_the_queue_is_lost() {
        let (requests, channel) = mpsc::unbounded_channel();
        drop(requests);
        let mut queue = Queue {
            channel,
            ahead: std::collections::VecDeque::new(),
            kept_for: Duration::ZERO,
            messages: None,
        };
        let lookup = async {
            tokio::time::sleep(Duration::from_millis(50)).await;
            7
        };
        let both = refusing(Some(&mut queue), lookup);
        let found = tokio::time::timeout(Duration::from_secs(1), both).await;
        assert_eq!(found, Ok(7));
    }

    /// The phone that dials reads nothing else while the name of its server is looked up.
    #[tokio::test]
    async fn requests_during_the_lookup_for_a_dial_are_answered_before_it_ends() {
        let transport = UdpTransport::bind("127.0.0.1:0".parse().unwrap())
            .await
            .unwrap();
        let mut client = Client::new(Driver::start(transport));
        let gate = Arc::new(Checkpoint::default());
        client.lookup_gate = Some(gate.clone());
        let to = client.driver.local_addr();
        let far = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let from = far.local_addr().unwrap();
        let ask = async |method: &str| {
            let request = format!(
                "{method} sip:1001@127.0.0.1 SIP/2.0\r\n\
                 Via: SIP/2.0/UDP {from};branch=z9hG4bK{method}\r\n\
                 From: <sip:1002@127.0.0.1>;tag=far\r\nTo: <sip:1001@127.0.0.1>\r\n\
                 Call-ID: {method}\r\nCSeq: 1 {method}\r\nContent-Length: 0\r\n\r\n"
            );
            far.send_to(request.as_bytes(), to).await.unwrap();
        };
        let answered = async |wanted: usize| {
            let mut finals = HashMap::new();
            let mut buf = vec![0u8; 65535];
            let all = async {
                while finals.len() < wanted {
                    let (n, _) = far.recv_from(&mut buf).await.unwrap();
                    if let Ok(SipMessage::Response(r)) = parse(&buf[..n])
                        && r.status >= 200
                    {
                        finals.insert(r.headers.call_id().unwrap().to_string(), r.status);
                    }
                }
            };
            let in_time = tokio::time::timeout(Duration::from_secs(1), all).await;
            (in_time.is_ok(), finals)
        };

        let mut queue = Queue::new(&client.driver);
        // One waits already, taken from the channel by the loop before.
        // Asked again every T1 until it has come, as a client does: a datagram can be lost.
        let one = async {
            loop {
                ask("OPTIONS").await;
                let come = tokio::time::timeout(Duration::from_millis(500), queue.channel.recv());
                if let Ok(come) = come.await {
                    return come;
                }
            }
        };
        let one = tokio::time::timeout(Duration::from_secs(10), one).await;
        queue.ahead.extend(one.expect("no request"));
        let account = Account {
            user: "1001".into(),
            password: "pw".into(),
            domain: "127.0.0.1".into(),
            port: from.port(),
            transport: Transport::Udp,
            outbound_proxy: None,
        };
        let options = CallOptions {
            target: "1002".into(),
            duration: Duration::ZERO,
            audio_source: AudioSourceSpec::Null,
            audio_sink: AudioSinkSpec::Null,
            media_timeout: Duration::ZERO,
            dtmf: String::new(),
            dtmf_at: Duration::ZERO,
            hold_at: None,
            hold_for: Duration::ZERO,
            session_expires: None,
            cancel_after: None,
            answer_timeout: DEFAULT_ANSWER_TIMEOUT,
        };
        let (progress, mut told) = mpsc::unbounded_channel();
        let mut control = Control::none().reading(&mut queue);
        let dialling = client.call_registered(
            account,
            options,
            VideoOptions::default(),
            AudioSource::Null,
            AudioSink::Null,
            VideoIo::default(),
            &mut control,
            &progress,
        );
        let outside = async {
            for method in ["INVITE", "BYE", "INFO"] {
                ask(method).await;
            }
            let (in_time, finals) = answered(4).await;
            let wanted = [
                ("OPTIONS", 200),
                ("INVITE", 480),
                ("BYE", 481),
                ("INFO", 405),
            ];
            let wanted = wanted.map(|(method, status)| (method.to_string(), status));
            assert_eq!(finals, HashMap::from(wanted));
            assert!(in_time);
            assert!(told.try_recv().is_err(), "the lookup is still open");
            // The call goes on once the name is known.
            gate.release();
            let calling = tokio::time::timeout(Duration::from_secs(1), told.recv()).await;
            assert!(matches!(calling, Ok(Some(CallProgress::Calling { .. }))));
        };
        tokio::select! {
            result = dialling => panic!("the call has ended: {result:?}"),
            () = outside => {}
        }
    }

    /// Whatever else is asked of a call that looks up its server does not end the lookup: only a
    /// hang-up, a stop and a lost registration do.
    #[tokio::test]
    async fn a_command_that_is_not_an_end_does_not_end_the_lookup() {
        let transport = UdpTransport::bind("127.0.0.1:0".parse().unwrap())
            .await
            .unwrap();
        let mut client = Client::new(Driver::start(transport));
        let gate = Arc::new(Checkpoint::default());
        client.lookup_gate = Some(gate.clone());
        let account = Account {
            user: "1001".into(),
            password: "pw".into(),
            domain: "127.0.0.1".into(),
            port: 5060,
            transport: Transport::Udp,
            outbound_proxy: None,
        };
        let options = CallOptions {
            target: "1002".into(),
            duration: Duration::ZERO,
            audio_source: AudioSourceSpec::Null,
            audio_sink: AudioSinkSpec::Null,
            media_timeout: Duration::ZERO,
            dtmf: String::new(),
            dtmf_at: Duration::ZERO,
            hold_at: None,
            hold_for: Duration::ZERO,
            session_expires: None,
            cancel_after: None,
            answer_timeout: DEFAULT_ANSWER_TIMEOUT,
        };
        let (commands_tx, mut commands) = mpsc::unbounded_channel();
        let (progress, mut told) = mpsc::unbounded_channel();
        let mut control = Control::new(&mut commands);
        let dialling = client.call_registered(
            account,
            options,
            VideoOptions::default(),
            AudioSource::Null,
            AudioSink::Null,
            VideoIo::default(),
            &mut control,
            &progress,
        );
        let outside = async {
            gate.reached.notified().await;
            for command in [
                CallCommand::Dtmf("1".into()),
                CallCommand::Hold,
                CallCommand::Resume,
            ] {
                commands_tx.send(command).unwrap();
            }
            // The lookup is read meanwhile, and is not over.
            tokio::task::yield_now().await;
            gate.release();
            let calling = tokio::time::timeout(Duration::from_secs(5), told.recv()).await;
            assert!(matches!(calling, Ok(Some(CallProgress::Calling { .. }))));
        };
        tokio::select! {
            result = dialling => panic!("the call has ended: {result:?}"),
            () = outside => {}
        }
    }

    /// An answered call of ours whose connection to the far end has finished: the BYE cannot
    /// go out, and the driver says so at once.
    #[tokio::test]
    async fn a_bye_that_fails_at_once_still_ends_the_silent_call_with_its_reason() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let transport = TcpTransport::connect(addr).await.unwrap();
        let client = Client::new(Driver::start_tcp(transport));
        let (server, _) = listener.accept().await.unwrap();
        drop(server);
        // The driver notices the close.
        tokio::time::sleep(Duration::from_millis(200)).await;

        let (mut call, invite) = Call::outgoing(
            CallConfig {
                user: "1001".into(),
                password: "pw".into(),
                domain: "127.0.0.1".into(),
                target: "1003".into(),
                contact: Uri::new("sip:1001@127.0.0.1:5070"),
                call_id: "c1".into(),
                from_tag: "f1".into(),
                cnonce: "n1".into(),
                session_timer: None,
            },
            Vec::new().into(),
        )
        .unwrap();
        let mut ok = Response::for_request(&invite, 200, "OK");
        ok.headers.push("Contact", "<sip:1003@127.0.0.1:5080>");
        assert!(matches!(
            call.handle_response_at(&ok, Instant::now()),
            CallEvent::Answered { .. }
        ));

        let reason = client.hang_up_silent(&mut call, addr).await;
        assert_eq!(reason, EndReason::MediaTimeout);
    }
}
