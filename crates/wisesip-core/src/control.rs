//! Calls that take commands: what a person at a phone asks of a call that is ringing or running,
//! and what the call tells of itself when asked. Both call loops, the caller's and the
//! listener's, may be given a receiver of [`CallCommand`]s; without one they run as scripted.

use crate::client::{RegisterError, RegistrationHandle};
use crate::driver::Queue;
use crate::gate::{Ends, SendGate};
use crate::hold::Reoffers;
use crate::live::{AudioTap, VideoIo};
use crate::media::{AudioSink, AudioSource, MediaHandle};
use crate::state::CallId;
use crate::video::VideoHandle;
use std::{
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
    time::Instant,
};
use tokio::sync::{mpsc, oneshot};
use wisesip_audio::stream::StreamStats;
use wisesip_video::VideoStats;

/// What the person asks of the call.
#[derive(Debug)]
pub enum CallCommand {
    /// Answer the call that rings, with or without its video.
    Answer { video: bool },
    /// Refuse the call that rings (603).
    Reject,
    /// End the call: CANCEL while it rings out, BYE once it is answered.
    HangUp,
    /// Put the call on hold now.
    Hold,
    /// Take the call off hold now.
    Resume,
    /// The state a Bridge wants now, held or not. The latest one wins: it replaces one that is
    /// still to be sent, and nothing is sent when the call is in that state. It is sent when a
    /// session refresh of ours in flight has ended, and not before `not_before`.
    #[doc(hidden)]
    Follow {
        hold: bool,
        not_before: Option<Instant>,
    },
    /// Send these digits (`0-9 * # A-D`) as RFC 4733 events.
    Dtmf(String),
    /// Tell the counters of the call that runs; with none running the reply is dropped.
    Snapshot(oneshot::Sender<CallSnapshot>),
    /// Make a call. Only the listener loop, when nothing rings or runs, takes it: it returns it
    /// to its caller. Anywhere else it is ignored. `call` is the id the phone gave the call; the
    /// loop that makes it runs with that id.
    Dial {
        target: String,
        video: bool,
        call: Option<CallId>,
    },
    /// End any call and leave. The loop that takes it hangs up, then returns it to its caller.
    Stop,
    /// `command` for the call `call` only: a loop that is on another call, or on none, drops
    /// it. The phone sends every command of a call this way. A command that is not wrapped
    /// (those of `call_controlled` and `listen_controlled`) is for whatever rings or runs.
    #[doc(hidden)]
    Addressed {
        call: CallId,
        command: Box<CallCommand>,
    },
}

/// A call's counters at one moment.
#[derive(Debug, Clone, PartialEq)]
pub struct CallSnapshot {
    /// From the answer until now.
    pub duration: Duration,
    /// The audio stream's counters (`received` counts the RTP packets accepted).
    pub audio: StreamStats,
    /// Audio RTP packets handed to the socket so far.
    pub audio_rtp_sent: u64,
    /// The video stream's counters; `None` for an audio-only call.
    pub video: Option<VideoStats>,
    /// Our hold is in effect.
    pub held: bool,
    /// The far end's hold is in effect.
    pub remote_held: bool,
}

/// The call's live ends: where the audio to send comes from, where what is heard goes, and the
/// video's feed and tap. A source is made anew for every call.
#[derive(Clone)]
pub struct LiveMedia {
    pub audio_source: Arc<dyn Fn() -> AudioSource + Send + Sync>,
    pub audio_tap: Option<AudioTap>,
    pub video: VideoIo,
}

impl LiveMedia {
    pub(crate) fn source(&self) -> AudioSource {
        (self.audio_source)()
    }

    pub(crate) fn sink(&self) -> AudioSink {
        match &self.audio_tap {
            Some(tap) => AudioSink::Live(tap.clone()),
            None => AudioSink::Null,
        }
    }
}

impl std::fmt::Debug for LiveMedia {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LiveMedia").finish_non_exhaustive()
    }
}

/// The receiver of a loop's commands, if it has one, and whether `Stop` came.
pub struct Control<'a> {
    commands: Option<&'a mut mpsc::UnboundedReceiver<CallCommand>>,
    /// The registration to watch: its loss reaches the loop as a `Stop`.
    registration: Option<&'a mut RegistrationHandle>,
    /// The phone's counter of call ids, when the loop gives its calls ids.
    ids: Option<Arc<AtomicU64>>,
    /// The phone's requests, which its loops read one after the other; without it a loop takes
    /// the driver's requests over for itself.
    pub(crate) queue: Option<&'a mut Queue>,
    /// The ends that have begun. That of the phone does when it is told to stop, which may be
    /// before the `Stop` is read, or when it has lost its registration.
    pub(crate) ends: Option<&'a Ends>,
    /// The call the loop is on, set by the loop itself at the moment its call begins and ends:
    /// an addressed command for any other call is dropped.
    pub(crate) call: Option<CallId>,
    /// `Stop` was taken by the loop.
    pub(crate) stop: bool,
    /// The registration was lost, and the loop took that as a `Stop`.
    pub(crate) lost: Option<RegisterError>,
}

impl<'a> Control<'a> {
    /// A loop that takes no commands.
    pub(crate) fn none() -> Control<'static> {
        Control {
            commands: None,
            registration: None,
            ids: None,
            queue: None,
            ends: None,
            call: None,
            stop: false,
            lost: None,
        }
    }

    pub(crate) fn new(commands: &'a mut mpsc::UnboundedReceiver<CallCommand>) -> Control<'a> {
        Control {
            commands: Some(commands),
            registration: None,
            ids: None,
            queue: None,
            ends: None,
            call: None,
            stop: false,
            lost: None,
        }
    }

    /// As [`new`](Self::new), and a registration whose loss is taken as a `Stop` (and kept in
    /// `lost`).
    pub(crate) fn watching(
        commands: &'a mut mpsc::UnboundedReceiver<CallCommand>,
        registration: &'a mut RegistrationHandle,
    ) -> Control<'a> {
        Control {
            registration: Some(registration),
            ..Control::new(commands)
        }
    }

    /// The loop reads the phone's requests.
    pub(crate) fn reading(mut self, queue: &'a mut Queue) -> Self {
        self.queue = Some(queue);
        self
    }

    /// The phone's calls end as `ends` says: once the phone stops no call rings.
    pub(crate) fn until(mut self, ends: &'a Ends) -> Self {
        self.ends = Some(ends);
        self
    }

    /// The phone stops for another reason than that it was told to: its waits count from now,
    /// and its calls send nothing more.
    pub(crate) fn stop_begins(&self) {
        if let Some(ends) = self.ends {
            ends.stop();
        }
    }

    pub(crate) fn is_stopping(&self) -> bool {
        self.ends.is_some_and(|ends| ends.stopping().is_some())
    }

    /// The loop gives the calls it takes their ids from `ids`, the phone's counter.
    pub(crate) fn with_ids(mut self, ids: Arc<AtomicU64>) -> Self {
        self.ids = Some(ids);
        self
    }

    /// The loop is on the call `call` from the start.
    pub(crate) fn on_call(mut self, call: Option<CallId>) -> Self {
        self.call = call;
        self
    }

    /// The id of a call that begins now; `None` when the loop does not give its calls ids.
    pub(crate) fn take_id(&self) -> Option<CallId> {
        self.ids
            .as_ref()
            .map(|ids| CallId(ids.fetch_add(1, Ordering::SeqCst)))
    }

    /// Whether commands are taken at all.
    pub(crate) fn attached(&self) -> bool {
        self.commands.is_some()
    }

    /// The next command. A sender that has gone is "no more commands", not a hang up: the wait
    /// then never ends. The loss of the watched registration comes as a `Stop`. A command
    /// addressed to a call other than `self.call` is dropped here.
    pub(crate) async fn next(&mut self) -> CallCommand {
        loop {
            let heard = {
                let command = async {
                    match &mut self.commands {
                        Some(commands) => commands.recv().await,
                        None => std::future::pending().await,
                    }
                };
                let gone = async {
                    match &mut self.registration {
                        Some(registration) => registration.lost().await,
                        None => std::future::pending().await,
                    }
                };
                tokio::select! {
                    command = command => Ok(command),
                    error = gone => Err(error),
                }
            };
            match heard {
                Ok(Some(CallCommand::Addressed { call, command })) => {
                    if self.call == Some(call) {
                        return *command;
                    }
                }
                Ok(Some(command)) => return command,
                Ok(None) => self.commands = None,
                Err(error) => {
                    self.stop_begins();
                    self.lost = Some(error);
                    self.registration = None;
                    return CallCommand::Stop;
                }
            }
        }
    }
}

/// What the call `call` sends through: the phone's gate for it, which an end closes before the
/// loop knows of it, or one of its own.
pub(crate) fn gate_of(ends: Option<&Ends>, call: Option<CallId>) -> SendGate {
    match (ends, call) {
        (Some(ends), Some(call)) => ends.gate(call),
        _ => SendGate::default(),
    }
}

/// The counters of the call that runs.
pub(crate) async fn snapshot(
    answered_at: Instant,
    media: &MediaHandle,
    video: Option<&VideoHandle>,
    reoffers: &Reoffers,
) -> CallSnapshot {
    let (held, remote_held) = reoffers.holds();
    CallSnapshot {
        duration: answered_at.elapsed(),
        audio: media.snapshot().await.unwrap_or_default(),
        audio_rtp_sent: media.rtp_sent(),
        video: match video {
            Some(video) => video.snapshot().await,
            None => None,
        },
        held,
        remote_held,
    }
}
