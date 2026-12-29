//! A phone that keeps one registration and runs calls, both ways, on command.

use crate::call::{CallError, CallOptions, CallProgress, CallReport, NO_STATUS, SILENT_BYE_WAIT};
use crate::client::{Account, Client, RegisterError, RegistrationHandle};
use crate::control::{CallCommand, CallSnapshot, LiveMedia};
use crate::driver::Queue;
use crate::gate::Ends;
use crate::gather::IceServers;
use crate::listen::{ControlProgress, ListenError, ListenExit, ListenOptions, ListenProgress};
use crate::live::{AudioFeed, AudioTap, VideoFeed, VideoIo, VideoTap};
use crate::media::{AudioSinkSpec, AudioSource, AudioSourceSpec};
use crate::pager::{Inbound, wire_form};
use crate::state::{
    CallDirection, CallEnd, CallId, CommandError, MessageId, PhoneEvent, PhoneState,
    RegistrationState,
};
use crate::video::{VideoOptions, VideoSource};
use std::{
    collections::BTreeMap,
    future::Future,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::{
    sync::{mpsc, oneshot, watch},
    task::{AbortHandle, JoinHandle},
};
use wisesip_sip::{
    pager::{MESSAGE_BODY_MAX_RELIABLE, MESSAGE_BODY_MAX_UDP, MediaType},
    session_timer::SessionTimerConfig,
};
use wisesip_video::{Camera, Frame};

/// How long a snapshot waits for the call to answer before it is given up as `None`.
const SNAPSHOT_WAIT: Duration = Duration::from_secs(2);
/// How long the unregister at the end waits for the registrar. A stop that has to cancel a call
/// first waits up to `SILENT_BYE_WAIT` for that, so `Stopped` follows a stop within 5 s in all.
const UNREGISTER_WAIT: Duration = Duration::from_secs(3);
/// How often the picture source is looked at, and the synthetic camera's picture interval.
const PICTURE_POLL: Duration = Duration::from_millis(5);
const PICTURE_INTERVAL: Duration = Duration::from_micros(66_667);

/// What the phone registers as and how its calls behave.
#[derive(Debug, Clone)]
pub struct PhoneConfig {
    pub account: Account,
    /// End a call (BYE) when the far end has sent nothing for this long; zero never ends it.
    pub media_timeout: Duration,
    /// Cancel a call of ours that is not answered within this time.
    pub answer_timeout: Duration,
    /// The session timer to ask for; `None` runs none.
    pub session_expires: Option<SessionTimerConfig>,
    /// The media types of the MESSAGEs the phone accepts; any other is refused with 415.
    pub message_types: Vec<MediaType>,
}

/// What the audio of the next call is sent from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioInput {
    /// What is pushed into the [`PhoneMedia::audio_feed`].
    Feed,
    /// A sine tone of this many hertz.
    Tone(u32),
    Silence,
}

/// What the pictures of the next call are sent from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoInput {
    /// What is pushed into the [`PhoneMedia::video_feed`].
    Feed,
    /// The synthetic camera.
    Synthetic,
}

/// The live ends of the phone's calls.
#[derive(Clone)]
pub struct PhoneMedia {
    pub audio_feed: AudioFeed,
    pub audio_tap: Option<AudioTap>,
    pub video_feed: VideoFeed,
    pub video_tap: Option<VideoTap>,
}

/// The messages the phone sends: each runs as a task of its own (so no call loop waits for a
/// MESSAGE), and each id gets exactly one outcome event, from its task or, when the phone
/// stops first, from [`Messages::close`] before `Stopped`.
struct Messages {
    account: Account,
    /// The media types the phone accepts in a MESSAGE, as it was configured.
    message_types: Vec<MediaType>,
    next_id: AtomicU64,
    runtime: tokio::runtime::Handle,
    inner: Mutex<Outgoing>,
}

struct Outgoing {
    /// False once the phone has stopped: nothing more is sent.
    open: bool,
    client: Option<Arc<Client>>,
    events: Option<mpsc::UnboundedSender<PhoneEvent>>,
    /// The messages that have no outcome yet.
    in_flight: BTreeMap<MessageId, AbortHandle>,
}

impl Messages {
    /// The outcome of message `id`, unless the phone's stop told it already.
    fn done(
        &self,
        id: MessageId,
        result: Result<crate::pager::MessageAccepted, crate::pager::MessageError>,
    ) {
        let mut out = locked(&self.inner);
        if out.in_flight.remove(&id).is_none() {
            return;
        }
        let event = match result {
            Ok(accepted) => PhoneEvent::MessageSent {
                message: id,
                status: accepted.status,
            },
            Err(e) => PhoneEvent::MessageFailed {
                message: id,
                status: e.status,
                reason: e.reason,
            },
        };
        if let Some(events) = &out.events {
            let _ = events.send(event);
        }
    }

    /// The phone stops: what is in flight fails (in the order of the ids), and no message is
    /// sent or told after this. It comes before the phone's `Stopped`.
    fn close(&self) {
        let mut out = locked(&self.inner);
        out.open = false;
        out.client = None;
        let events = out.events.take();
        for (id, task) in std::mem::take(&mut out.in_flight) {
            task.abort();
            if let Some(events) = &events {
                let _ = events.send(PhoneEvent::MessageFailed {
                    message: id,
                    status: None,
                    reason: "the phone stopped".to_string(),
                });
            }
        }
    }
}

/// What the phone's handles and its task share: the state the events leave, and the counter
/// that gives every call, dialled or incoming, its id.
struct Shared {
    state: Mutex<PhoneState>,
    /// Also in the hands of the listener loop, which takes the id of each call that rings.
    next_id: Arc<AtomicU64>,
    /// What the calls send their pictures from, whatever the input is.
    sending: VideoFeed,
    /// The ends that have begun: the phone's own, and those of its calls.
    ends: Ends,
    /// Counts the networks that the app has told of; `None` when the phone does not follow it there.
    networks: Option<watch::Sender<u64>>,
    /// What a Bridge asked for last (test observation).
    #[cfg(test)]
    followed: Mutex<Option<bool>>,
    /// A Bridge that asks for this state waits before it is told to the phone (test hook).
    #[cfg(test)]
    stalled: Mutex<Option<bool>>,
}

impl Shared {
    fn next_call(&self) -> CallId {
        CallId(self.next_id.fetch_add(1, Ordering::SeqCst))
    }

    /// Apply `event` to `state`, which is this phone's and locked.
    fn apply(&self, state: &mut PhoneState, event: &PhoneEvent) {
        state.apply(event);
        if let PhoneEvent::Ended { call, .. } = event {
            self.ends.forget(*call);
        }
    }
}

/// Where the task's events go: each is applied to the shared state, under its lock, and then
/// sent, so that the state is never behind the events a reader has taken.
#[derive(Clone)]
struct Emitter {
    shared: Arc<Shared>,
    events: mpsc::UnboundedSender<PhoneEvent>,
    /// The messages in flight, which fail before the phone's end is told.
    messages: Arc<Messages>,
}

impl Emitter {
    fn emit(&self, event: PhoneEvent) {
        let mut state = locked(&self.shared.state);
        self.shared.apply(&mut state, &event);
        let _ = self.events.send(event);
    }
}

impl Emitter {
    /// Apply and send the events `make` builds from the state, all under one lock of it: no
    /// command can change the state between them.
    fn emit_atomically(&self, make: impl FnOnce(&PhoneState) -> Vec<PhoneEvent>) {
        let mut state = locked(&self.shared.state);
        for event in make(&state) {
            self.shared.apply(&mut state, &event);
            let _ = self.events.send(event);
        }
    }
}

type Inputs = Arc<Mutex<(AudioInput, VideoInput)>>;

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// Stops the phone when the last [`PhoneHandle`] clone is dropped.
struct Guard(mpsc::UnboundedSender<CallCommand>, Arc<Shared>);

impl Guard {
    fn stop(&self) {
        // Before the task, which may be busy, hears of it.
        self.1.ends.stop();
        // A phone that has stopped takes no more commands.
        let _ = self.0.send(CallCommand::Stop);
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        self.stop();
    }
}

/// What a person asks of the phone. A command that does not fit what the phone is doing is
/// refused with the reason (the checks of [`PhoneState`]); one that fits is handed to the
/// phone's task. Clones share the phone; when the last one is dropped the phone stops.
#[derive(Clone)]
pub struct PhoneHandle {
    guard: Arc<Guard>,
    inputs: Inputs,
    shared: Arc<Shared>,
    messages: Arc<Messages>,
}

impl std::fmt::Debug for PhoneHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PhoneHandle").finish_non_exhaustive()
    }
}

impl PhoneHandle {
    /// Hand `command`, addressed to `call`, to the task if `check` passes on the state as it is
    /// now. The loop that owns the call drops it when it is on another call by then.
    fn command(
        &self,
        call: CallId,
        check: impl FnOnce(&PhoneState) -> Result<(), CommandError>,
        command: CallCommand,
    ) -> Result<(), CommandError> {
        check(&locked(&self.shared.state))?;
        self.send_to(call, command)
    }

    fn send_to(&self, call: CallId, command: CallCommand) -> Result<(), CommandError> {
        // A phone that has stopped takes no more commands.
        self.guard
            .0
            .send(CallCommand::Addressed {
                call,
                command: Box::new(command),
            })
            .map_err(|_| CommandError::Stopped)
    }

    /// The registration and the calls, as the events sent so far have left them.
    pub fn state(&self) -> PhoneState {
        locked(&self.shared.state).clone()
    }

    /// The call that is up (answered, not ended), if any.
    pub fn current_call(&self) -> Option<CallId> {
        locked(&self.shared.state)
            .calls
            .iter()
            .find(|c| c.state == crate::state::CallState::Active)
            .map(|c| c.id)
    }

    /// Call `target` (an extension or a `sip:` URI), with video or audio only. The call is in
    /// the state, as `Calling`, when this returns its id.
    pub fn dial(&self, target: &str, video: bool) -> Result<CallId, CommandError> {
        let call = self.add_dialled(target, video, true)?;
        self.hand_over(call, target, video)
            .then_some(call)
            .ok_or(CommandError::Stopped)
    }

    /// [`dial`](Self::dial) without the check of the state: the call is added and handed to the
    /// task whatever the phone is doing, and the task has to cope (it ends the call at once when
    /// another one rings or runs). It exists so a test can make a dial arrive late.
    #[doc(hidden)]
    pub fn dial_unchecked(&self, target: &str, video: bool) -> CallId {
        let call = self
            .add_dialled(target, video, false)
            .expect("an unchecked dial is not refused");
        self.hand_over(call, target, video);
        call
    }

    /// Check the state (when `checked`) and add the dialled call to it, under one lock.
    fn add_dialled(
        &self,
        target: &str,
        video: bool,
        checked: bool,
    ) -> Result<CallId, CommandError> {
        let mut state = locked(&self.shared.state);
        if checked {
            state.check_dial(target)?;
        }
        let call = self.shared.next_call();
        state.apply(&PhoneEvent::Calling {
            call,
            target: target.to_string(),
            video,
            sip_call_id: String::new(),
        });
        Ok(call)
    }

    /// Hand the dial of `call` to the task. When the phone has gone the call is ended at once
    /// and this says `false`.
    fn hand_over(&self, call: CallId, target: &str, video: bool) -> bool {
        let sent = self.guard.0.send(CallCommand::Dial {
            target: target.to_string(),
            video,
            call: Some(call),
        });
        if sent.is_err() {
            // The phone has gone: the call was never made.
            let ended = PhoneEvent::Ended {
                call,
                end: CallEnd::PhoneStopped,
                status: None,
                reason: "the phone has stopped".to_string(),
                report: None,
            };
            self.shared.apply(&mut locked(&self.shared.state), &ended);
        }
        sent.is_ok()
    }

    /// Answer the call that rings, with its video or audio only.
    pub fn answer(&self, call: CallId, video: bool) -> Result<(), CommandError> {
        self.command(
            call,
            |s| s.check_answer(call),
            CallCommand::Answer { video },
        )
    }

    /// Refuse the call that rings (603).
    pub fn decline(&self, call: CallId) -> Result<(), CommandError> {
        self.command(call, |s| s.check_answer(call), CallCommand::Reject)
    }

    /// End the call whatever its state: cancel it while it rings out, decline it while it
    /// rings here, hang up (BYE) once it is answered. It sends no sound and no picture from the
    /// return on, whatever its loop is doing.
    pub fn hang_up(&self, call: CallId) -> Result<(), CommandError> {
        let gate = {
            let state = locked(&self.shared.state);
            state.check_hang_up(call)?;
            // Asked for under the lock, under which the call's end forgets it.
            self.shared.ends.gate(call)
        };
        gate.close();
        self.send_to(call, CallCommand::HangUp)
    }

    /// Keep the call's end from stopping its sending while `held` runs, and its packets from
    /// being sent. It exists so a test can see what waits for the sending to stop.
    #[doc(hidden)]
    pub fn hold_sending(&self, call: CallId, held: impl FnOnce()) {
        self.shared.ends.gate(call).pass(held);
    }

    /// [`hang_up`](Self::hang_up) without the check of the state: the command goes to the task
    /// whatever the call is doing, or whether it is a call at all. It exists so a test can make
    /// a command arrive after its call has ended.
    #[doc(hidden)]
    pub fn hang_up_unchecked(&self, call: CallId) {
        let _ = self.send_to(call, CallCommand::HangUp);
    }

    pub fn hold(&self, call: CallId) -> Result<(), CommandError> {
        self.command(call, |s| s.check_hold(call), CallCommand::Hold)
    }

    pub fn resume(&self, call: CallId) -> Result<(), CommandError> {
        self.command(call, |s| s.check_resume(call), CallCommand::Resume)
    }

    /// The state a Bridge wants the call to be in now, held or not, from `not_before` on (see
    /// [`CallCommand::Follow`]). It is refused only when the call is not active.
    pub(crate) fn follow(
        &self,
        call: CallId,
        hold: bool,
        not_before: Option<Instant>,
    ) -> Result<(), CommandError> {
        let command = CallCommand::Follow { hold, not_before };
        #[cfg(test)]
        {
            while *locked(&self.shared.stalled) == Some(hold) {
                std::thread::sleep(Duration::from_millis(1));
            }
            *locked(&self.shared.followed) = Some(hold);
        }
        self.command(call, |s| s.check_active(call), command)
    }

    /// Send digits (`0-9 * # A-D`) in the call.
    pub fn dtmf(&self, call: CallId, digits: &str) -> Result<(), CommandError> {
        self.command(
            call,
            |s| s.check_dtmf(call, digits),
            CallCommand::Dtmf(digits.to_string()),
        )
    }

    /// What the next call sends: the audio and the pictures. A call that is up is not changed.
    pub fn set_inputs(&self, audio: AudioInput, video: VideoInput) {
        *locked(&self.inputs) = (audio, video);
    }

    /// Send no picture, of the camera or the synthetic one, or go on: the hold of a Bridge,
    /// which does not wait for the far end to take it. The switch of the camera stays as it is.
    pub(crate) fn hold_pictures(&self, held: bool) {
        self.shared.sending.set_held(held);
    }

    /// Whether `call` may send, or could if its media started now.
    #[cfg(test)]
    pub(crate) fn may_send(&self, call: CallId) -> bool {
        !self.shared.ends.gate(call).is_closed()
    }

    /// For how many calls it is known whether they may send.
    #[cfg(test)]
    pub(crate) fn gates(&self) -> usize {
        self.shared.ends.len()
    }

    #[cfg(test)]
    pub(crate) fn stall_follow(&self, hold: Option<bool>) {
        *locked(&self.shared.stalled) = hold;
    }

    #[cfg(test)]
    pub(crate) fn followed(&self) -> Option<bool> {
        *locked(&self.shared.followed)
    }

    #[cfg(test)]
    pub(crate) fn pictures(&self) -> &VideoFeed {
        &self.shared.sending
    }

    #[cfg(test)]
    pub(crate) fn pictures_held(&self) -> bool {
        self.shared.sending.is_held()
    }

    /// The counters of the call that is up. `WrongState` when the phone does not answer within
    /// a couple of seconds (the call is not up, or has just ended).
    pub async fn snapshot(&self, call: CallId) -> Result<CallSnapshot, CommandError> {
        locked(&self.shared.state).check_stats(call)?;
        let (reply, answer) = oneshot::channel();
        self.send_to(call, CallCommand::Snapshot(reply))?;
        match tokio::time::timeout(SNAPSHOT_WAIT, answer).await {
            Ok(Ok(snapshot)) => Ok(snapshot),
            _ => Err(CommandError::WrongState),
        }
    }

    /// Send a message (a SIP MESSAGE) to `target`, an extension or a `sip:` URI. It goes on a task
    /// of its own, so a call is not held up by it, and several may be in flight; its outcome is
    /// one [`PhoneEvent::MessageSent`] or [`PhoneEvent::MessageFailed`] with the id returned
    /// here, in any order among the messages. A phone that stops first fails what is in flight
    /// before its `Stopped`. `InvalidArgument` for an empty target or body, a content type that
    /// does not parse, or a body over the cap of the transport.
    pub fn send_message(
        &self,
        target: &str,
        content_type: &str,
        body: &[u8],
    ) -> Result<MessageId, CommandError> {
        let content_type =
            MediaType::parse(content_type).map_err(|_| CommandError::InvalidArgument)?;
        if target.is_empty() || body.is_empty() {
            return Err(CommandError::InvalidArgument);
        }
        match locked(&self.shared.state).registration {
            RegistrationState::Registered { .. } => {}
            RegistrationState::Stopped => return Err(CommandError::Stopped),
            _ => return Err(CommandError::NotRegistered),
        }
        let mut out = locked(&self.messages.inner);
        let (true, Some(client), Some(events)) = (out.open, out.client.clone(), out.events.clone())
        else {
            return Err(CommandError::Stopped);
        };
        let _ = events;
        let (content_type, body) = wire_form(&content_type, body);
        let cap = if client.driver.is_reliable() {
            MESSAGE_BODY_MAX_RELIABLE
        } else {
            MESSAGE_BODY_MAX_UDP
        };
        if body.len() > cap {
            return Err(CommandError::InvalidArgument);
        }
        let id = MessageId(self.messages.next_id.fetch_add(1, Ordering::SeqCst));
        let (messages, target) = (self.messages.clone(), target.to_string());
        // The lock is held until the task is in `in_flight`: its outcome waits for it.
        let task = self.messages.runtime.spawn(async move {
            let result = client
                .send_wire(&messages.account, &target, &content_type, &body)
                .await;
            messages.done(id, result);
        });
        out.in_flight.insert(id, task.abort_handle());
        Ok(id)
    }

    /// True when the phone's transport is reliable (TCP, TLS), false on UDP; true once it has stopped.
    pub fn is_reliable(&self) -> bool {
        locked(&self.messages.inner)
            .client
            .as_ref()
            .is_none_or(|client| client.driver.is_reliable())
    }

    /// The user name of the phone's account (what its requests carry in `From`).
    pub fn account_user(&self) -> &str {
        &self.messages.account.user
    }

    /// The media types of the MESSAGEs this phone accepts (`PhoneConfig::message_types`).
    pub fn message_types(&self) -> Vec<MediaType> {
        self.messages.message_types.clone()
    }

    /// Use `servers`, and no other, for the calls that begin from now on: see
    /// [`Client::set_ice_servers`].
    pub fn set_ice_servers(&self, servers: IceServers) -> Result<(), CommandError> {
        let out = locked(&self.messages.inner);
        let client = out.client.as_ref().ok_or(CommandError::Stopped)?;
        client.set_ice_servers(servers);
        Ok(())
    }

    /// The device is on another network now: go on from there. The phone connects anew, registers
    /// again, which it tells as another [`PhoneEvent::Registered`], and takes a running call along.
    /// Several in a row are one move, to the last network. `WrongState` when the phone was not made
    /// to follow the device: see [`Client::with_network_changes`].
    pub fn network_changed(&self) -> Result<(), CommandError> {
        if locked(&self.messages.inner).client.is_none() {
            return Err(CommandError::Stopped);
        }
        let signals = self.shared.networks.as_ref();
        let signals = signals.ok_or(CommandError::WrongState)?;
        signals.send_modify(|networks| *networks += 1);
        Ok(())
    }

    /// End any call, unregister and stop; the phone's last event is [`PhoneEvent::Stopped`].
    pub fn stop(&self) {
        self.guard.stop();
    }
}

pub struct Phone;

impl Phone {
    /// Start the phone: it registers, then takes calls and commands until it is stopped, loses
    /// its registration or every handle is gone. Returns at once; what happens is told by the
    /// events, of which [`PhoneEvent::Stopped`] is always the last. Needs a tokio runtime.
    pub fn start(
        client: Client,
        config: PhoneConfig,
        media: PhoneMedia,
    ) -> (PhoneHandle, mpsc::UnboundedReceiver<PhoneEvent>) {
        let (commands_tx, commands) = mpsc::unbounded_channel();
        let (events_tx, events) = mpsc::unbounded_channel();
        let inputs: Inputs = Arc::new(Mutex::new((AudioInput::Feed, VideoInput::Feed)));
        let shared = Arc::new(Shared {
            state: Mutex::new(PhoneState::new()),
            next_id: Arc::new(AtomicU64::new(1)),
            sending: VideoFeed::new(),
            ends: Ends::default(),
            networks: client.follow.as_ref().map(|_| watch::Sender::new(0)),
            #[cfg(test)]
            followed: Mutex::new(None),
            #[cfg(test)]
            stalled: Mutex::new(None),
        });
        media.video_feed.fills(&shared.sending);
        let client = Arc::new(client);
        let messages = Arc::new(Messages {
            account: config.account.clone(),
            message_types: config.message_types.clone(),
            next_id: AtomicU64::new(1),
            runtime: tokio::runtime::Handle::current(),
            inner: Mutex::new(Outgoing {
                open: true,
                client: Some(client.clone()),
                events: Some(events_tx.clone()),
                in_flight: BTreeMap::new(),
            }),
        });
        let handle = PhoneHandle {
            messages: messages.clone(),
            guard: Arc::new(Guard(commands_tx.clone(), shared.clone())),
            inputs: inputs.clone(),
            shared: shared.clone(),
        };
        let emitter = Emitter {
            shared,
            events: events_tx,
            messages,
        };
        tokio::spawn(run(
            client,
            config,
            media,
            inputs,
            commands,
            commands_tx,
            emitter,
        ));
        (handle, events)
    }
}

/// The phone's task.
async fn run(
    client: Arc<Client>,
    config: PhoneConfig,
    media: PhoneMedia,
    inputs: Inputs,
    mut commands: mpsc::UnboundedReceiver<CallCommand>,
    commands_tx: mpsc::UnboundedSender<CallCommand>,
    events: Emitter,
) {
    if client.follow.is_some() {
        // From the start: a connection may be lost as soon as the registrar has answered.
        client.driver.wait_for_another();
    }
    // All the loops read from it, from before the REGISTER goes out: a request that comes while
    // one ends, or before the phone listens, is the next one's. A call that comes while the
    // phone registers is kept (and the rest answered) until it is registered.
    let mut queue = Queue::new(&client.driver);
    // The MESSAGEs that come, in any state of the phone, are answered by the queue's readers and
    // told from here. They are the registrar's only.
    let (messages_tx, mut messages_rx) = mpsc::unbounded_channel();
    queue = queue.taking_messages(Inbound::new(
        config.message_types.clone(),
        client.driver.registrar(),
        client.driver.is_reliable(),
        messages_tx,
    ));
    let told = events.clone();
    let forwarder = tokio::spawn(async move {
        while let Some(event) = messages_rx.recv().await {
            told.emit(event);
        }
    });
    // While it registers the phone takes only `Stop` (and the loss of its last handle); other
    // commands do not fit, and are not kept for later.
    let registered = {
        let registering = queue.registering(client.keep_registered(config.account.clone()));
        tokio::pin!(registering);
        loop {
            tokio::select! {
                result = &mut registering => break Some(result),
                command = commands.recv() => {
                    if matches!(command, Some(CallCommand::Stop) | None) {
                        break None;
                    }
                }
            }
        }
    };
    // No message is told after `Stopped`: the queue lets go of its sender, and what it has told
    // is emitted first.
    let Some(registered) = registered else {
        events.messages.close();
        drop(queue);
        let _ = forwarder.await;
        events.emit(PhoneEvent::Stopped);
        return;
    };
    let mut registration = match registered {
        Ok(registration) => registration,
        Err(e) => {
            events.messages.close();
            drop(queue);
            let _ = forwarder.await;
            events.emit(PhoneEvent::RegistrationFailed {
                status: match &e {
                    RegisterError::AuthFailed { status } => Some(*status),
                    _ => None,
                },
                reason: e.to_string(),
            });
            events.emit(PhoneEvent::Stopped);
            return;
        }
    };
    // The loop of a call may be busy: no call sends, or starts to, once the registration is lost.
    let shared = events.shared.clone();
    registration.when_lost(move || shared.ends.stop());
    events.emit(PhoneEvent::Registered {
        expires: registration.expires(),
    });
    let following = follow_on(&client, &config.account, &mut registration, &events);
    #[cfg(test)]
    if let Some(gate) = &client.listen_gate {
        gate.wait().await;
    }

    // The calls send from this feed whatever the input is; while a call is up, `pictures` fills
    // it from the camera's feed or the synthetic camera, as the inputs say at that moment.
    let sending = events.shared.sending.clone();
    let live = LiveMedia {
        audio_source: {
            let (inputs, feed) = (inputs.clone(), media.audio_feed.clone());
            Arc::new(move || {
                let audio = locked(&inputs).0;
                match audio {
                    AudioInput::Feed => AudioSource::Live(feed.clone()),
                    AudioInput::Tone(hz) => {
                        AudioSource::open(&AudioSourceSpec::Tone(hz)).unwrap_or(AudioSource::Null)
                    }
                    AudioInput::Silence => AudioSource::Null,
                }
            })
        },
        audio_tap: media.audio_tap.clone(),
        video: VideoIo {
            feed: Some(sending.clone()),
            tap: media.video_tap.clone(),
        },
    };
    let listen_options = ListenOptions {
        auto_answer: false,
        answer_after: Duration::ZERO,
        reject: None,
        reject_after: Duration::ZERO,
        max_calls: None,
        audio_source: AudioSourceSpec::Null,
        audio_sink: AudioSinkSpec::Null,
        media_timeout: config.media_timeout,
        dtmf: String::new(),
        dtmf_at: Duration::ZERO,
        hold_at: None,
        hold_for: Duration::ZERO,
        session_expires: config.session_expires,
    };
    let mut reporter = Reporter {
        events: events.clone(),
        commands: commands_tx,
        pending: None,
        draining: false,
        current: None,
        announced: false,
        leaving: None,
        pictures: None,
        picture_source: (media.video_feed.clone(), sending, inputs.clone()),
    };

    let mut exit_of_phone = PhoneExit::Stopped;
    loop {
        let (progress_tx, mut progress) = mpsc::unbounded_channel();
        let exit = reporter
            .pump(
                client.listen_controlled_with_ids(
                    &config.account.user,
                    &listen_options,
                    &video_options(true),
                    &live,
                    &mut commands,
                    &mut registration,
                    events.shared.next_id.clone(),
                    &mut queue,
                    &events.shared.ends,
                    &progress_tx,
                ),
                &mut progress,
                Reporter::listening,
            )
            .await;
        match exit {
            Ok(ListenExit::Dial {
                target,
                video,
                call,
            }) => {
                reporter.start_pictures();
                let call = reporter.begin_dial(call, &target, video);
                let (progress_tx, mut progress) = mpsc::unbounded_channel();
                let options = CallOptions {
                    target,
                    duration: Duration::ZERO,
                    audio_source: AudioSourceSpec::Null,
                    audio_sink: AudioSinkSpec::Null,
                    media_timeout: config.media_timeout,
                    dtmf: String::new(),
                    dtmf_at: Duration::ZERO,
                    hold_at: None,
                    hold_for: Duration::ZERO,
                    session_expires: config.session_expires,
                    cancel_after: None,
                    answer_timeout: config.answer_timeout,
                };
                let (result, stop, lost_in_call) = reporter
                    .pump(
                        client.call_controlled_watching(
                            config.account.clone(),
                            options,
                            video_options(video),
                            live.clone(),
                            &mut commands,
                            &mut registration,
                            &mut queue,
                            &events.shared.ends,
                            Some(call),
                            &progress_tx,
                        ),
                        &mut progress,
                        Reporter::calling,
                    )
                    .await;
                reporter.stop_pictures();
                // A call that was ended because the phone is leaving says so.
                reporter.leaving = match (&lost_in_call, stop) {
                    (Some(_), _) => Some(CallEnd::RegistrationLost),
                    (None, true) => Some(CallEnd::PhoneStopped),
                    (None, false) => None,
                };
                reporter.outgoing_ended(result);
                if let Some(e) = lost_in_call {
                    exit_of_phone = PhoneExit::RegistrationLost(e.to_string());
                    break;
                }
                if stop {
                    break;
                }
            }
            Ok(ListenExit::Stop | ListenExit::Done) => break,
            Err(ListenError::RegistrationLost(e)) => {
                exit_of_phone = PhoneExit::RegistrationLost(e.to_string());
                break;
            }
            // Any other error is not a lost registration: the calls end as a network failure
            // and the registration is reported as failed, the way a transport error of the
            // first REGISTER is. The loop of the listener sets up its sources and its
            // registration before this phone does, so only the transport can fail here; the
            // others are told all the same.
            Err(e) => {
                let status = match &e {
                    ListenError::Register(RegisterError::AuthFailed { status }) => Some(*status),
                    _ => None,
                };
                let end = match &e {
                    ListenError::Audio(_) => CallEnd::Media,
                    _ => CallEnd::Network,
                };
                exit_of_phone = PhoneExit::Failed {
                    end,
                    status,
                    reason: e.to_string(),
                };
                break;
            }
        }
    }
    // It goes nowhere any more.
    drop(following);
    reporter.stop_pictures();
    // The messages in flight fail now, before anything of the phone's end is told.
    events.messages.close();
    // No loop follows: what is left is refused, and so is what still comes.
    drop(queue);
    let _ = forwarder.await;
    // A call that was hung up before its ACK may still have its BYE to send, and nothing runs
    // once the phone has been stopped. This is the wait that the end of a call in a stop has,
    // counted from the same moment: it is not added to it.
    let began = events.shared.ends.stopping();
    let until = began.unwrap_or_else(Instant::now) + SILENT_BYE_WAIT;
    let _ = tokio::time::timeout_at(until.into(), client.all_left()).await;
    if matches!(exit_of_phone, PhoneExit::Stopped) {
        unregister(registration).await;
    }
    // The last sweep and `Stopped` go under one lock: a dial that came in meanwhile is ended
    // here, and the next one is refused.
    reporter.finish(exit_of_phone);
}

/// Tasks that end when this is dropped.
struct Tasks([AbortHandle; 2]);

impl Drop for Tasks {
    fn drop(&mut self) {
        self.0.iter().for_each(AbortHandle::abort);
    }
}

/// Have the phone, if it is made for that, go on from every network that the app tells it of.
fn follow_on(
    client: &Client,
    account: &Account,
    registration: &mut RegistrationHandle,
    events: &Emitter,
) -> Option<Tasks> {
    let follow = client.follow.clone()?;
    let signals = events.shared.networks.as_ref()?;
    let mut again = registration.registered_again()?;
    // What was told while the phone registered counts too: it may have done so from the old one.
    let mut signals = signals.subscribe();
    if *signals.borrow() > 0 {
        signals.mark_changed();
    }
    let driver = client.driver.clone();
    let moves = tokio::spawn(crate::follow::follow(
        driver,
        account.clone(),
        follow,
        signals,
    ));
    let events = events.clone();
    let tells = tokio::spawn(async move {
        while let Some(expires) = again.recv().await {
            events.emit(PhoneEvent::Registered { expires });
        }
    });
    Some(Tasks([moves.abort_handle(), tells.abort_handle()]))
}

async fn unregister(registration: RegistrationHandle) {
    match tokio::time::timeout(UNREGISTER_WAIT, registration.unregister()).await {
        Ok(Ok(())) => {}
        Ok(Err(e)) => tracing::warn!("could not unregister: {e}"),
        Err(_) => tracing::warn!("the registrar did not answer the unregister"),
    }
}

fn video_options(enabled: bool) -> VideoOptions {
    VideoOptions {
        source: if enabled {
            VideoSource::Camera
        } else {
            VideoSource::None
        },
        ..VideoOptions::default()
    }
}

/// How a call of ours that was not answered, or that broke, ends: the end, the SIP status if
/// the far end refused, and the words.
fn failure(error: &CallError) -> (CallEnd, Option<u16>, String) {
    match error {
        CallError::Rejected { status, reason } => {
            (CallEnd::from_status(*status), Some(*status), reason.clone())
        }
        CallError::Timeout => (CallEnd::NoAnswer, None, error.to_string()),
        CallError::Transport(_) | CallError::Register(_) => {
            (CallEnd::Network, None, error.to_string())
        }
        CallError::Media(_) | CallError::Audio(_) | CallError::Relay(_) => {
            (CallEnd::Media, None, error.to_string())
        }
        CallError::InvalidCall(_) => (CallEnd::InvalidTarget, None, error.to_string()),
        CallError::Cancelled => (CallEnd::Cancelled, None, error.to_string()),
        CallError::HungUp => (CallEnd::RemoteHangup, None, error.to_string()),
    }
}

/// Why the phone's task is over.
enum PhoneExit {
    /// A stop, or the loss of the last handle.
    Stopped,
    /// A refresh failed: calls can no longer reach us.
    RegistrationLost(String),
    /// The listener failed for another reason (the connection, the registration): its calls
    /// end as `end`.
    Failed {
        end: CallEnd,
        status: Option<u16>,
        reason: String,
    },
}

/// Turns what the loops report into events, and finds out whether an answered call has video.
struct Reporter {
    events: Emitter,
    /// The phone's own end of its commands: the loops answer its snapshot requests.
    commands: mpsc::UnboundedSender<CallCommand>,
    /// The snapshot that tells whether the call that has just been answered has video.
    pending: Option<oneshot::Receiver<CallSnapshot>>,
    /// The loop has returned: what is left is told without asking the call anything.
    draining: bool,
    /// The call the loops are on: dialled, or rung in.
    current: Option<CallId>,
    /// The `Calling` or `Incoming` of the current call has been sent.
    announced: bool,
    /// The task that moves pictures into the feed the call sends from, while a call is up.
    pictures: Option<JoinHandle<()>>,
    /// Why the phone is ending its calls, once it has begun to: what a call that we hang up
    /// then ends as.
    leaving: Option<CallEnd>,
    /// The camera's feed, the feed the calls send from, and the inputs that choose between them.
    picture_source: (VideoFeed, VideoFeed, Inputs),
}

/// Every few milliseconds, give `sending` what a call is to send: the newest picture of
/// `camera` or the synthetic camera's next one, by `inputs`. Its on and off are not for this
/// to give, which may come late: `camera` does that itself ([`VideoFeed::fills`]).
///
/// It runs from the ring or the dial on. `sending` takes no picture that is older than the call's
/// video, whether it was in the camera's feed then or on its way between the two.
async fn move_pictures(
    camera: VideoFeed,
    sending: VideoFeed,
    inputs: Inputs,
    synthetic_picture: impl Fn(u32) -> Frame,
) {
    let mut counter = 0u32;
    let mut next = tokio::time::Instant::now();
    let mut tick = tokio::time::interval(PICTURE_POLL);
    loop {
        tick.tick().await;
        let (_, picture) = camera.take_captured();
        let synthetic = locked(&inputs).1 == VideoInput::Synthetic;
        if synthetic {
            let now = tokio::time::Instant::now();
            if now >= next {
                next = (next + PICTURE_INTERVAL).max(now);
                let at = Instant::now();
                sending.push_captured(synthetic_picture(counter), at);
                counter = counter.wrapping_add(1);
            }
        } else if let Some((picture, at)) = picture {
            sending.push_captured(picture, at);
        }
    }
}

impl Reporter {
    fn send(&self, event: PhoneEvent) {
        self.events.emit(event);
    }

    /// The call `dial` put in the state starts, with the id `dial` took: it is the current one.
    fn begin_dial(&mut self, call: Option<CallId>, target: &str, video: bool) -> CallId {
        self.announced = false;
        let call = call.unwrap_or_else(|| {
            // Not made by `dial`: the state learns of it now.
            let call = self.events.shared.next_call();
            self.send(PhoneEvent::Calling {
                call,
                target: target.to_string(),
                video,
                sip_call_id: String::new(),
            });
            self.announced = true;
            call
        });
        self.current = Some(call);
        call
    }

    /// A dial reached the task while another call rings or runs: the call `dial` put in the
    /// state says `Calling` and ends as `Cancelled` at once. The current call is not touched.
    fn refuse_late_dial(&self, call: Option<CallId>, target: &str, video: bool) {
        let dialled = call.and_then(|id| locked(&self.events.shared.state).call(id).cloned());
        // Not made by `dial`: the state learns of it now.
        let (call, target, video) = match (call, dialled) {
            (Some(call), Some(info)) => (call, info.remote, info.video),
            (Some(call), None) => (call, target.to_string(), video),
            (None, _) => (self.events.shared.next_call(), target.to_string(), video),
        };
        self.send(PhoneEvent::Calling {
            call,
            target,
            video,
            sip_call_id: String::new(),
        });
        self.send(PhoneEvent::Ended {
            call,
            end: CallEnd::Cancelled,
            status: None,
            reason: "another call came first".to_string(),
            report: None,
        });
    }

    /// Say `Calling` for the current call, with the Call-ID of its INVITE when there is one.
    fn announce_calling(&mut self, sip_call_id: String) {
        let Some(call) = self.current else { return };
        let info = locked(&self.events.shared.state).call(call).cloned();
        if let Some(info) = info {
            self.announced = true;
            self.send(PhoneEvent::Calling {
                call,
                target: info.remote,
                video: info.video,
                sip_call_id,
            });
        }
    }

    /// The current call is over.
    fn ended(
        &mut self,
        end: CallEnd,
        status: Option<u16>,
        reason: String,
        report: Option<Box<CallReport>>,
    ) {
        if !self.announced {
            // A dial that failed before its INVITE was built still gets its `Calling`.
            self.announce_calling(String::new());
        }
        // Our own hang up or cancel, while the phone leaves, is the phone's doing.
        let end = match (self.leaving, end) {
            (Some(leaving), CallEnd::LocalHangup | CallEnd::Cancelled) => leaving,
            _ => end,
        };
        if let Some(call) = self.current.take() {
            self.send(PhoneEvent::Ended {
                call,
                end,
                status,
                reason,
                report,
            });
        }
    }

    /// The phone is over: every call still in the state ends, then (when the registration was
    /// lost, with the reason given) `RegistrationLost`, then `Stopped`, all under one lock.
    fn finish(&mut self, exit: PhoneExit) {
        let end = match &exit {
            PhoneExit::Stopped => CallEnd::PhoneStopped,
            PhoneExit::RegistrationLost(_) => CallEnd::RegistrationLost,
            PhoneExit::Failed { end, .. } => *end,
        };
        let (current, announced) = (self.current.take(), self.announced);
        self.events.emit_atomically(|state| {
            let mut events = Vec::new();
            for info in &state.calls {
                if info.direction == CallDirection::Outgoing
                    && !(announced && current == Some(info.id))
                {
                    events.push(PhoneEvent::Calling {
                        call: info.id,
                        target: info.remote.clone(),
                        video: info.video,
                        sip_call_id: info.sip_call_id.clone(),
                    });
                }
                events.push(PhoneEvent::Ended {
                    call: info.id,
                    end,
                    status: None,
                    reason: end.name().to_string(),
                    report: None,
                });
            }
            match exit {
                PhoneExit::Stopped => {}
                PhoneExit::RegistrationLost(reason) => {
                    events.push(PhoneEvent::RegistrationLost { reason });
                }
                PhoneExit::Failed { status, reason, .. } => {
                    events.push(PhoneEvent::RegistrationFailed { status, reason });
                }
            }
            events.push(PhoneEvent::Stopped);
            events
        });
    }

    /// What the call of ours that has returned came to.
    fn outgoing_ended(&mut self, result: Result<CallReport, CallError>) {
        match result {
            Ok(report) => self.answered_ended(report),
            Err(e) => {
                let (end, status, reason) = failure(&e);
                self.ended(end, status, reason, None);
            }
        }
    }

    fn answered_ended(&mut self, report: CallReport) {
        let end = CallEnd::from_reason(report.reason);
        self.ended(end, None, end.name().to_string(), Some(Box::new(report)));
    }

    /// A call rings or runs: its pictures start to move.
    fn start_pictures(&mut self) {
        if self.pictures.is_none() {
            let (camera, sending, inputs) = self.picture_source.clone();
            let moving = move_pictures(camera, sending, inputs, Camera::frame);
            self.pictures = Some(tokio::spawn(moving));
        }
    }

    fn stop_pictures(&mut self) {
        if let Some(task) = self.pictures.take() {
            task.abort();
        }
    }

    /// A call was answered: its `Answered` event waits for the snapshot that says whether the
    /// call really has video.
    fn answered(&mut self) {
        let (reply, answer) = oneshot::channel();
        // Asked of the call that was answered: a loop that is on another call by now drops it,
        // and the answer is `video: false`.
        let asked = !self.draining
            && self.current.is_some_and(|call| {
                self.commands
                    .send(CallCommand::Addressed {
                        call,
                        command: Box::new(CallCommand::Snapshot(reply)),
                    })
                    .is_ok()
            });
        if asked {
            self.pending = Some(answer);
        } else {
            self.answered_event(false);
        }
    }

    fn answered_event(&self, video: bool) {
        if let Some(call) = self.current {
            self.send(PhoneEvent::Answered { call, video });
        }
    }

    /// Say `event` of the current call, if there is one.
    fn about_current(&self, event: impl FnOnce(CallId) -> PhoneEvent) {
        if let Some(call) = self.current {
            self.send(event(call));
        }
    }

    fn calling(&mut self, progress: CallProgress) {
        match progress {
            CallProgress::Calling { sip_call_id } => self.announce_calling(sip_call_id),
            CallProgress::Ringing => self.about_current(|call| PhoneEvent::Ringing { call }),
            CallProgress::Answered { .. } => self.answered(),
            CallProgress::Held => self.about_current(|call| PhoneEvent::Held { call }),
            CallProgress::Resumed => self.about_current(|call| PhoneEvent::Resumed { call }),
            CallProgress::RemoteHold => {
                self.about_current(|call| PhoneEvent::RemoteHold { call });
            }
            CallProgress::RemoteResume => {
                self.about_current(|call| PhoneEvent::RemoteResume { call });
            }
            CallProgress::HoldFailed { status } => {
                self.about_current(|call| PhoneEvent::HoldFailed {
                    call,
                    status: (status != NO_STATUS).then_some(status),
                })
            }
            CallProgress::IceInterrupted(stream) => {
                self.about_current(|call| PhoneEvent::IceInterrupted { call, stream });
            }
            CallProgress::IceFailed(stream) => {
                self.about_current(|call| PhoneEvent::IceFailed { call, stream });
            }
            CallProgress::IceRestored(stream) => {
                self.about_current(|call| PhoneEvent::IceRestored { call, stream });
            }
            // The result of the call says the rest.
            CallProgress::Registered { .. }
            | CallProgress::IceConnected(_)
            | CallProgress::RefreshFailed { .. } => {}
        }
    }

    fn listening(&mut self, progress: ControlProgress) {
        match progress {
            ControlProgress::Incoming {
                from,
                video,
                sip_call_id,
                call,
            } => {
                self.start_pictures();
                let call = call.unwrap_or_else(|| self.events.shared.next_call());
                self.current = Some(call);
                self.announced = true;
                self.send(PhoneEvent::Incoming {
                    call,
                    from,
                    video,
                    sip_call_id,
                });
            }
            ControlProgress::Leaving { registration_lost } => {
                self.leaving = Some(if registration_lost {
                    CallEnd::RegistrationLost
                } else {
                    CallEnd::PhoneStopped
                });
            }
            ControlProgress::LateDial {
                target,
                video,
                call,
            } => self.refuse_late_dial(call, &target, video),
            ControlProgress::Listen(progress) => match progress {
                ListenProgress::Answered { .. } => self.answered(),
                ListenProgress::Held => self.about_current(|call| PhoneEvent::Held { call }),
                ListenProgress::Resumed => self.about_current(|call| PhoneEvent::Resumed { call }),
                ListenProgress::RemoteHold => {
                    self.about_current(|call| PhoneEvent::RemoteHold { call });
                }
                ListenProgress::RemoteResume => {
                    self.about_current(|call| PhoneEvent::RemoteResume { call });
                }
                ListenProgress::HoldFailed { status } => {
                    self.about_current(|call| PhoneEvent::HoldFailed {
                        call,
                        status: (status != NO_STATUS).then_some(status),
                    })
                }
                ListenProgress::Cancelled { from } => {
                    self.stop_pictures();
                    self.ended(CallEnd::Missed, None, format!("cancelled by {from}"), None);
                }
                ListenProgress::Ended(report) => {
                    self.stop_pictures();
                    self.answered_ended(report);
                }
                // A call that we refused is over: with 488 when no answer could be built for
                // it, with 480 when it needed a relay, else because a person declined it.
                ListenProgress::Rejected { status: 488, .. } => {
                    self.stop_pictures();
                    self.ended(
                        CallEnd::Media,
                        Some(488),
                        "no answer could be built for the offer".to_string(),
                        None,
                    );
                }
                ListenProgress::Rejected { status: 480, .. } => {
                    self.stop_pictures();
                    self.ended(
                        CallEnd::Media,
                        Some(480),
                        "relay only: there is no relay".to_string(),
                        None,
                    );
                }
                ListenProgress::Rejected { .. } => {
                    self.stop_pictures();
                    self.ended(
                        CallEnd::LocalDeclined,
                        None,
                        "declined here".to_string(),
                        None,
                    );
                }
                ListenProgress::IceInterrupted(stream) => {
                    self.about_current(|call| PhoneEvent::IceInterrupted { call, stream });
                }
                ListenProgress::IceFailed(stream) => {
                    self.about_current(|call| PhoneEvent::IceFailed { call, stream });
                }
                ListenProgress::IceRestored(stream) => {
                    self.about_current(|call| PhoneEvent::IceRestored { call, stream });
                }
                // `Listening` comes each time the loop is entered.
                ListenProgress::Registered { .. }
                | ListenProgress::Listening
                | ListenProgress::IceConnected(_)
                | ListenProgress::Incoming { .. }
                | ListenProgress::RefreshFailed { .. } => {}
            },
        }
    }

    /// Run `work`, telling its progress as it comes; an `Answered` waits for its snapshot.
    async fn pump<T, P>(
        &mut self,
        work: impl Future<Output = T>,
        progress: &mut mpsc::UnboundedReceiver<P>,
        tell: fn(&mut Reporter, P),
    ) -> T {
        self.draining = false;
        tokio::pin!(work);
        let output = loop {
            tokio::select! {
                biased;
                Some(item) = progress.recv(), if self.pending.is_none() => tell(self, item),
                answer = wait(&mut self.pending), if self.pending.is_some() => {
                    self.pending = None;
                    let video = answer.is_ok_and(|snapshot| snapshot.video.is_some());
                    self.answered_event(video);
                }
                output = &mut work => break output,
            }
        };
        // What the loop said before it returned, and the answer it never gave.
        self.draining = true;
        if let Some(mut answer) = self.pending.take() {
            let video = answer
                .try_recv()
                .is_ok_and(|snapshot| snapshot.video.is_some());
            self.answered_event(video);
        }
        while let Ok(item) = progress.try_recv() {
            tell(self, item);
        }
        output
    }
}

async fn wait(
    pending: &mut Option<oneshot::Receiver<CallSnapshot>>,
) -> Result<CallSnapshot, oneshot::error::RecvError> {
    match pending {
        Some(answer) => answer.await,
        None => std::future::pending().await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;

    /// The next picture that comes into the feed the calls send from.
    async fn next_in(sending: &VideoFeed) -> Frame {
        let taken = async {
            loop {
                if let (_, Some(picture)) = sending.take() {
                    return picture;
                }
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        };
        let limit = Duration::from_secs(5);
        tokio::time::timeout(limit, taken).await.expect("a picture")
    }

    #[tokio::test]
    async fn a_picture_on_its_way_to_the_sending_feed_when_the_video_starts_is_not_sent() {
        let (camera, sending) = (VideoFeed::new(), VideoFeed::new());
        let inputs: Inputs = Arc::new(Mutex::new((AudioInput::Feed, VideoInput::Feed)));
        camera.push(Camera::frame(1));
        tokio::time::sleep(Duration::from_millis(1)).await;
        sending.begin();
        let moving = move_pictures(camera.clone(), sending.clone(), inputs, Camera::frame);
        let moving = tokio::spawn(moving);
        tokio::time::sleep(PICTURE_POLL * 10).await;
        assert!(matches!(sending.take(), (true, None)), "an old picture");
        camera.push(Camera::frame(2));
        assert_eq!(next_in(&sending).await, Camera::frame(2));
        moving.abort();
    }

    /// The far end of a phone: a registrar that answers every REGISTER (and refuses the ones
    /// after the first when told), sends calls, and tells what the phone sent.
    struct Registrar {
        socket: Arc<tokio::net::UdpSocket>,
        phone: Arc<Mutex<Option<std::net::SocketAddr>>>,
        seen: Arc<Mutex<Seen>>,
        told: Arc<tokio::sync::Notify>,
    }

    #[derive(Default)]
    struct Seen {
        /// The statuses of the responses the phone sent.
        statuses: Vec<u16>,
        /// The method and the request URI of every request the phone sent.
        requests: Vec<(wisesip_sip::Method, String)>,
    }

    impl Seen {
        fn invites(&self) -> Vec<String> {
            self.requests
                .iter()
                .filter(|(method, _)| *method == wisesip_sip::Method::Invite)
                .map(|(_, uri)| uri.clone())
                .collect()
        }
    }

    impl Registrar {
        /// It grants "expires" seconds to the first REGISTER, and refuses the later ones when
        /// "refresh_refused".
        async fn start(expires: &'static str, refresh_refused: bool) -> Registrar {
            use wisesip_sip::{Method, Response, SipMessage, parse};
            let socket = Arc::new(tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap());
            let phone = Arc::new(Mutex::new(None));
            let seen = Arc::new(Mutex::new(Seen::default()));
            let told = Arc::new(tokio::sync::Notify::new());
            let (reader, from_phone, noted, tell) =
                (socket.clone(), phone.clone(), seen.clone(), told.clone());
            tokio::spawn(async move {
                let mut buf = vec![0u8; 65535];
                let mut registers = 0;
                while let Ok((n, from)) = reader.recv_from(&mut buf).await {
                    // Ports are used again: a call of another test may still write to this one.
                    if locked(&from_phone).is_some_and(|phone| phone != from) {
                        continue;
                    }
                    match parse(&buf[..n]) {
                        Ok(SipMessage::Request(request)) => {
                            locked(&noted)
                                .requests
                                .push((request.method.clone(), request.uri.as_str().to_string()));
                            if request.method == Method::Register {
                                *locked(&from_phone) = Some(from);
                                registers += 1;
                                let answer = if refresh_refused && registers > 1 {
                                    Response::for_request(&request, 403, "Forbidden")
                                } else {
                                    let mut ok = Response::for_request(&request, 200, "OK");
                                    let asked = request.headers.get("Expires").unwrap_or("300");
                                    ok.headers
                                        .push("Expires", if asked == "0" { "0" } else { expires });
                                    ok
                                };
                                let answer = SipMessage::Response(answer).to_bytes();
                                let _ = reader.send_to(&answer, from).await;
                            }
                        }
                        Ok(SipMessage::Response(response)) => {
                            locked(&noted).statuses.push(response.status);
                        }
                        Err(_) => {}
                    }
                    tell.notify_waiters();
                }
            });
            Registrar {
                socket,
                phone,
                seen,
                told,
            }
        }

        fn port(&self) -> u16 {
            self.socket.local_addr().unwrap().port()
        }

        /// A call of ours to the phone, after it has registered.
        async fn send_call(&self, call: &str) {
            let to = locked(&self.phone).expect("the phone registered");
            let body = "v=0\r\no=- 5 5 IN IP4 127.0.0.1\r\ns=-\r\nc=IN IP4 127.0.0.1\r\nt=0 0\r\nm=audio 30000 RTP/AVP 0\r\n";
            let far = self.socket.local_addr().unwrap();
            let invite = format!(
                "INVITE sip:1003@127.0.0.1 SIP/2.0\r\n\
                 Via: SIP/2.0/UDP {far};branch=z9hG4bK{call}\r\n\
                 Max-Forwards: 70\r\nFrom: <sip:1001@127.0.0.1>;tag=far\r\n\
                 To: <sip:1003@127.0.0.1>\r\nCall-ID: {call}\r\nCSeq: 1 INVITE\r\n\
                 Contact: <sip:1001@{far}>\r\nContent-Type: application/sdp\r\n\
                 Content-Length: {}\r\n\r\n{body}",
                body.len()
            );
            self.socket.send_to(invite.as_bytes(), to).await.unwrap();
        }

        /// What the phone has sent, once "wanted" says it is there.
        async fn seen_when(&self, limit: Duration, wanted: impl Fn(&Seen) -> bool) -> Option<Seen> {
            let seen = async {
                loop {
                    let changed = self.told.notified();
                    tokio::pin!(changed);
                    changed.as_mut().enable();
                    {
                        let now = locked(&self.seen);
                        if wanted(&now) {
                            return Seen {
                                statuses: now.statuses.clone(),
                                requests: now.requests.clone(),
                            };
                        }
                    }
                    changed.await;
                }
            };
            tokio::time::timeout(limit, seen).await.ok()
        }

        async fn statuses(&self, wanted: impl Fn(&[u16]) -> bool) -> Vec<u16> {
            let limit = Duration::from_secs(5);
            let seen = self.seen_when(limit, |s| wanted(&s.statuses)).await;
            seen.expect("the statuses the phone sent").statuses
        }
    }

    type Events = mpsc::UnboundedReceiver<PhoneEvent>;

    fn account(domain: &str, port: u16) -> Account {
        Account {
            outbound_proxy: None,
            user: "1003".into(),
            password: "pw".into(),
            domain: domain.into(),
            port,
            transport: crate::Transport::Udp,
        }
    }

    async fn client() -> Client {
        let loopback = "127.0.0.1:0".parse().unwrap();
        let driver = crate::Driver::start(crate::UdpTransport::bind(loopback).await.unwrap());
        Client::new(driver)
    }

    fn start(client: Client, account: Account) -> (PhoneHandle, Events) {
        let config = PhoneConfig {
            account,
            media_timeout: Duration::ZERO,
            answer_timeout: Duration::from_secs(60),
            session_expires: None,
            message_types: crate::pager::default_message_types(),
        };
        let media = PhoneMedia {
            audio_feed: AudioFeed::new(),
            audio_tap: None,
            video_feed: VideoFeed::new(),
            video_tap: None,
        };
        Phone::start(client, config, media)
    }

    async fn next_event(events: &mut Events) -> PhoneEvent {
        let next = tokio::time::timeout(Duration::from_secs(5), events.recv()).await;
        next.expect("an event within 5 s").expect("the phone runs")
    }

    /// A registered phone whose dials wait in the lookup of their server, until the gate is
    /// released.
    async fn waiting_in_lookups(
        registrar: &Registrar,
    ) -> (PhoneHandle, Events, Arc<crate::client::Checkpoint>) {
        let mut client = client().await;
        let gate = Arc::new(crate::client::Checkpoint::default());
        client.lookup_gate = Some(gate.clone());
        let (phone, mut events) = start(client, account("127.0.0.1", registrar.port()));
        assert!(matches!(
            next_event(&mut events).await,
            PhoneEvent::Registered { .. }
        ));
        (phone, events, gate)
    }

    /// The events of a dial that the phone ended before it sent anything.
    async fn dial_ended_by(events: &mut Events, call: CallId, end: CallEnd) {
        let calling = next_event(events).await;
        assert!(
            matches!(calling, PhoneEvent::Calling { call: c, .. } if c == call),
            "{calling:?}"
        );
        let ended = next_event(events).await;
        assert!(
            matches!(&ended, PhoneEvent::Ended { call: c, end: e, report: None, .. } if *c == call && *e == end),
            "{ended:?}"
        );
    }

    /// The call is dialled again, its lookup ends, and the INVITE of that call is the only one
    /// that the registrar has had: nothing of the calls before it was sent.
    async fn only_this_dial_is_sent(
        registrar: &Registrar,
        phone: &PhoneHandle,
        events: &mut Events,
        gate: &crate::client::Checkpoint,
    ) {
        let again = phone.dial("1009", false).expect("the phone dials again");
        gate.reached.notified().await;
        gate.release();
        let seen = registrar
            .seen_when(Duration::from_secs(5), |s| !s.invites().is_empty())
            .await
            .expect("the INVITE of the second dial");
        assert_eq!(seen.invites(), ["sip:1009@127.0.0.1"]);
        phone.hang_up(again).unwrap();
        let ended = loop {
            if let PhoneEvent::Ended { call, .. } = next_event(events).await {
                break call;
            }
        };
        assert_eq!(ended, again);
        // The phone still reads its requests after a dial that went through: a call rings.
        registrar.send_call("after").await;
        let incoming = next_event(events).await;
        assert!(
            matches!(incoming, PhoneEvent::Incoming { .. }),
            "{incoming:?}"
        );
    }

    /// A hang-up during the lookup for a dial is read at once: the call ends as a hang-up before
    /// any answer does, with one "Ended", no INVITE is sent when the lookup ends, and the phone
    /// dials again.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_hang_up_during_the_lookup_for_a_dial_ends_the_call_and_no_invite_is_sent() {
        let registrar = Registrar::start("300", false).await;
        let (phone, mut events, gate) = waiting_in_lookups(&registrar).await;
        let call = phone.dial("1002", false).unwrap();
        gate.reached.notified().await;
        phone.hang_up(call).unwrap();
        dial_ended_by(&mut events, call, CallEnd::Cancelled).await;
        assert!(phone.state().calls.is_empty());
        // The lookup is let go only now: its call has ended, and sends nothing.
        gate.release();
        only_this_dial_is_sent(&registrar, &phone, &mut events, &gate).await;
        phone.stop();
    }

    /// A call that comes after such an end rings, as after any other ended dial.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_call_that_comes_after_a_hang_up_during_the_lookup_rings() {
        let registrar = Registrar::start("300", false).await;
        let (phone, mut events, gate) = waiting_in_lookups(&registrar).await;
        let call = phone.dial("1002", false).unwrap();
        gate.reached.notified().await;
        phone.hang_up(call).unwrap();
        dial_ended_by(&mut events, call, CallEnd::Cancelled).await;
        registrar.send_call("later").await;
        let incoming = next_event(&mut events).await;
        assert!(
            matches!(incoming, PhoneEvent::Incoming { .. }),
            "{incoming:?}"
        );
        let seen = registrar.statuses(|s| s.contains(&180)).await;
        assert_eq!(seen, [100, 180]);
        phone.stop();
    }

    /// A stop during the lookup ends the call as the stop does, within the stop's limits, and
    /// nothing is sent but the unregister.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_stop_during_the_lookup_for_a_dial_ends_the_call_and_no_invite_is_sent() {
        let registrar = Registrar::start("300", false).await;
        let (phone, mut events, gate) = waiting_in_lookups(&registrar).await;
        let call = phone.dial("1002", false).unwrap();
        gate.reached.notified().await;
        let stopped_at = std::time::Instant::now();
        phone.stop();
        dial_ended_by(&mut events, call, CallEnd::PhoneStopped).await;
        assert!(matches!(next_event(&mut events).await, PhoneEvent::Stopped));
        // Within the limit of a stop (2 s for the end of a call), not after the lookup.
        assert!(stopped_at.elapsed() < Duration::from_secs(2));
        gate.release();
        // The unregister is the last thing the phone sends: after it, nothing else was.
        let seen = registrar
            .seen_when(Duration::from_secs(5), |s| {
                s.requests
                    .iter()
                    .filter(|(m, _)| *m == wisesip_sip::Method::Register)
                    .count()
                    >= 2
            })
            .await
            .expect("the unregister");
        assert!(seen.invites().is_empty(), "{:?}", seen.requests);
    }

    /// The registration is lost while the server of a dialled call is looked up: the call ends
    /// at once, and the phone with it, whenever the lookup ends.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_registration_lost_during_the_lookup_for_a_dial_ends_the_call_at_once() {
        // It grants 1 s once there is a phone, and refuses every refresh.
        let registrar = Registrar::start("1", true).await;
        let (phone, mut events, gate) = waiting_in_lookups(&registrar).await;
        let call = phone.dial("1002", true).unwrap();
        gate.reached.notified().await;
        assert!(phone.may_send(call), "control");
        let closed = async {
            while phone.may_send(call) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        let closed = tokio::time::timeout(Duration::from_secs(10), closed).await;
        assert!(closed.is_ok(), "it may still send");
        assert!(!phone.may_send(CallId(99)), "the next one");
        // The loss is read while the lookup is open: the call ends, and the phone says so.
        let mut told = Vec::new();
        while !matches!(told.last(), Some(PhoneEvent::Stopped)) {
            told.push(next_event(&mut events).await);
        }
        assert!(
            matches!(
                &told[..],
                [
                    PhoneEvent::Calling { .. },
                    PhoneEvent::Ended {
                        end: CallEnd::RegistrationLost,
                        ..
                    },
                    PhoneEvent::RegistrationLost { .. },
                    PhoneEvent::Stopped
                ]
            ),
            "{told:?}"
        );
        gate.release();
        assert!(locked(&registrar.seen).invites().is_empty());
    }

    /// A hang-up and the end of the lookup are both there when the call next runs: the hang-up
    /// wins, whichever the select looks at first. Many rounds, because the order that it picks
    /// among what is ready is random.
    #[tokio::test]
    async fn a_lookup_that_ends_in_the_poll_of_the_hang_up_sends_no_invite() {
        let registrar = Registrar::start("300", false).await;
        let (phone, mut events, gate) = waiting_in_lookups(&registrar).await;
        for _ in 0..24 {
            let call = phone.dial("1002", false).unwrap();
            gate.reached.notified().await;
            // The test and the phone share one thread: nothing runs between these two.
            gate.release();
            phone.hang_up(call).unwrap();
            dial_ended_by(&mut events, call, CallEnd::Cancelled).await;
        }
        only_this_dial_is_sent(&registrar, &phone, &mut events, &gate).await;
        phone.stop();
    }

    /// A lookup that fails ends the dial as before: no INVITE, and a network end.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_lookup_that_fails_ends_the_dial_as_a_network_failure() {
        let _serial = crate::lookup::hooks::SERIAL.lock().await;
        let registrar = Registrar::start("300", false).await;
        let port = registrar.port();
        // The name is found for the registration, and not for the call.
        let asked = std::sync::atomic::AtomicUsize::new(0);
        crate::lookup::hooks::set(
            "fails-for-the-call.phone.test",
            Arc::new(move || {
                if asked.fetch_add(1, Ordering::SeqCst) == 0 {
                    Ok(vec![std::net::SocketAddr::from(([127, 0, 0, 1], port))])
                } else {
                    Err(std::io::Error::new(
                        std::io::ErrorKind::NotFound,
                        "no such name",
                    ))
                }
            }),
        );
        let (phone, mut events) = start(
            client().await,
            account("fails-for-the-call.phone.test", port),
        );
        assert!(matches!(
            next_event(&mut events).await,
            PhoneEvent::Registered { .. }
        ));
        let call = phone.dial("1002", false).unwrap();
        dial_ended_by(&mut events, call, CallEnd::Network).await;
        assert!(locked(&registrar.seen).invites().is_empty());
        phone.stop();
    }

    /// With every place for lookups taken, the lookup for a dial waits for one, and a hang-up or
    /// a stop ends the call at once; no thread is started for it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_dial_that_waits_for_a_place_to_look_up_its_server_ends_on_a_hang_up_and_on_a_stop() {
        use crate::lookup::{
            hooks::{SERIAL, hung, once},
            lookup, running_now,
        };
        let _serial = SERIAL.lock().await;
        let registrar = Registrar::start("300", false).await;
        let port = registrar.port();
        // The name is found for the registration, and for the calls after it, which are counted.
        let asked = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counted = asked.clone();
        crate::lookup::hooks::set(
            "waits.phone.test",
            Arc::new(move || {
                counted.fetch_add(1, Ordering::SeqCst);
                Ok(vec![std::net::SocketAddr::from(([127, 0, 0, 1], port))])
            }),
        );
        let (phone, mut events) = start(client().await, account("waits.phone.test", port));
        assert!(matches!(
            next_event(&mut events).await,
            PhoneEvent::Registered { .. }
        ));
        assert_eq!(asked.load(Ordering::SeqCst), 1);
        // Every place is taken by a lookup that hangs.
        let full: Vec<_> = (0..16)
            .map(|i| hung(&format!("full{i}.phone.test")))
            .collect();
        for (i, one) in full.iter().enumerate() {
            assert!(once(lookup(&format!("full{i}.phone.test"), 5060)).is_none());
            tokio::time::timeout(Duration::from_secs(10), one.0[0].asked_reaches(1))
                .await
                .expect("the lookup started");
        }
        let waits = async |asker: usize| {
            let at_the_wait = async {
                while crate::lookup::waiting_now() < asker {
                    tokio::time::sleep(Duration::from_millis(1)).await;
                }
            };
            let limit = Duration::from_secs(10);
            let reached = tokio::time::timeout(limit, at_the_wait).await;
            reached.expect("the dial waits for a place");
        };
        let call = phone.dial("1002", false).unwrap();
        waits(1).await;
        phone.hang_up(call).unwrap();
        dial_ended_by(&mut events, call, CallEnd::Cancelled).await;
        let call = phone.dial("1002", false).unwrap();
        waits(1).await;
        phone.stop();
        dial_ended_by(&mut events, call, CallEnd::PhoneStopped).await;
        assert!(matches!(next_event(&mut events).await, PhoneEvent::Stopped));
        drop(full);
        while running_now() > 0 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        // Nothing was looked up for the two calls, and nothing was sent.
        assert_eq!(asked.load(Ordering::SeqCst), 1);
        assert!(locked(&registrar.seen).invites().is_empty());
    }

    /// The registrar sends a call at the moment between the phone's "Registered" and its first
    /// read of requests, which the test holds still: the call is kept, and rings after.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_call_that_comes_between_registered_and_listening_rings() {
        let registrar = Registrar::start("300", false).await;
        let mut client = client().await;
        let gate = Arc::new(crate::client::Checkpoint::default());
        client.listen_gate = Some(gate.clone());
        let (phone, mut events) = start(client, account("127.0.0.1", registrar.port()));
        assert!(matches!(
            events.recv().await,
            Some(PhoneEvent::Registered { .. })
        ));
        // The phone is registered, and does not listen yet.
        gate.reached.notified().await;
        registrar.send_call("gap").await;
        // The driver took it: it says 100 Trying (and not 480, as it does to a phone with nobody
        // to read).
        assert_eq!(registrar.statuses(|s| !s.is_empty()).await, [100]);
        // The answer of another test's call, whose far end had this port.
        let stranger = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let theirs = b"SIP/2.0 500 Server Internal Error\r\nVia: SIP/2.0/UDP 127.0.0.1:9;branch=z9hG4bKx\r\n\
            From: <sip:a@127.0.0.1>;tag=a\r\nTo: <sip:b@127.0.0.1>;tag=b\r\nCall-ID: other\r\n\
            CSeq: 3 INVITE\r\nContent-Length: 0\r\n\r\n";
        let here = ("127.0.0.1", registrar.port());
        stranger.send_to(theirs, here).await.unwrap();
        let refused = Duration::from_millis(300);
        let late = registrar.seen_when(refused, |s| s.statuses.len() > 1).await;
        assert!(late.is_none(), "an answer to a call that is kept");
        gate.release();
        let ringing = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                match events.recv().await {
                    Some(PhoneEvent::Incoming { call, .. }) => break call,
                    Some(_) => {}
                    None => panic!("the phone ended without ringing"),
                }
            }
        })
        .await
        .expect("the call rings");
        assert_eq!(registrar.statuses(|s| s.contains(&180)).await, [100, 180]);
        phone.decline(ringing).unwrap();
        let now = registrar.statuses(|s| s.contains(&603)).await;
        assert!(!now.contains(&480), "{now:?}");
        phone.stop();
    }

    /// A phone whose server never answers. Without a call nothing moves its pictures, as when
    /// the task that does is kept from running.
    async fn unmoved(camera: &VideoFeed) -> PhoneHandle {
        let silent = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let loopback = "127.0.0.1:0".parse().unwrap();
        let transport = crate::UdpTransport::bind(loopback).await.unwrap();
        let config = PhoneConfig {
            account: Account {
                outbound_proxy: None,
                user: format!("1001p{}x", std::process::id()),
                password: "pw".into(),
                domain: "127.0.0.1".into(),
                port: silent.local_addr().unwrap().port(),
                transport: crate::Transport::Udp,
            },
            media_timeout: Duration::ZERO,
            answer_timeout: Duration::from_secs(60),
            session_expires: None,
            message_types: crate::pager::default_message_types(),
        };
        let media = PhoneMedia {
            audio_feed: AudioFeed::new(),
            audio_tap: None,
            video_feed: camera.clone(),
            video_tap: None,
        };
        Phone::start(Client::new(crate::Driver::start(transport)), config, media).0
    }

    /// Once the camera has been switched off, no picture can be taken to be sent: neither the
    /// one that waits for that, nor one that the mover has in its hands. Back on, neither can
    /// one from before, and a new one can. A hold of the Bridge is not touched.
    #[tokio::test]
    async fn a_camera_that_was_switched_off_gives_no_picture_though_the_mover_does_not_run() {
        let pause = || std::thread::sleep(Duration::from_millis(1));
        for phones in [1, 2] {
            let camera = VideoFeed::new();
            // Off before there is a phone, which then is, too.
            camera.set_enabled(false);
            let mut started = Vec::new();
            for _ in 0..phones {
                started.push(unmoved(&camera).await);
            }
            for phone in &started {
                assert!(!phone.pictures().take().0, "off from the start");
            }
            camera.set_enabled(true);
            for phone in &started {
                let sending = phone.pictures();
                let in_hand = Instant::now();
                pause();
                assert!(sending.push(Camera::frame(1)));
                camera.set_enabled(false);
                assert!(matches!(sending.take(), (false, None)), "off");
                assert!(!sending.push_captured(Camera::frame(2), in_hand));
                assert!(!sending.push_captured(Camera::frame(2), Instant::now()));
                pause();
                camera.set_enabled(true);
                assert!(!sending.push_captured(Camera::frame(2), in_hand));
                assert!(matches!(sending.take(), (true, None)), "on again");
                assert!(sending.push(Camera::frame(3)));
                // Off and on at once.
                pause();
                camera.set_enabled(false);
                camera.set_enabled(true);
                assert!(matches!(sending.take(), (true, None)), "from before");
                // The same again drops nothing.
                assert!(sending.push(Camera::frame(4)));
                camera.set_enabled(true);
                assert!(sending.take().1.is_some());
                // Held, whatever the camera's switch does, and not for longer.
                phone.hold_pictures(true);
                camera.set_enabled(false);
                camera.set_enabled(true);
                assert!(!sending.push(Camera::frame(5)), "held");
                camera.set_enabled(false);
                phone.hold_pictures(false);
                assert!(!sending.push(Camera::frame(6)), "off");
                camera.set_enabled(true);
                assert!(sending.push(Camera::frame(7)));
                sending.take();
            }
        }
    }

    /// What the mover took before the camera was switched off, and gives only after that, is not
    /// sent, nor does it switch the sending on again.
    #[tokio::test]
    async fn a_mover_that_is_late_does_not_undo_the_cameras_switch() {
        let camera = VideoFeed::new();
        let phone = unmoved(&camera).await;
        let sending = phone.pictures().clone();
        let inputs: Inputs = Arc::new(Mutex::new((AudioInput::Feed, VideoInput::Synthetic)));
        // It has looked at the camera, which is on, and is kept here until the switch is off.
        let (switched, made) = (camera.clone(), Arc::new(AtomicBool::new(false)));
        let done = made.clone();
        let make = move |counter| {
            if !done.swap(true, Ordering::SeqCst) {
                switched.set_enabled(false);
            }
            Camera::frame(counter)
        };
        let moving = tokio::spawn(move_pictures(camera.clone(), sending.clone(), inputs, make));
        let limit = tokio::time::Instant::now() + Duration::from_secs(5);
        while !made.load(Ordering::SeqCst) {
            assert!(tokio::time::Instant::now() < limit, "no picture was made");
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        assert!(matches!(sending.take(), (false, None)));
        moving.abort();
    }

    /// The camera's switch, races with the mover and the hold: once it is off nothing can be
    /// taken, and what is sent once it is on is from after that.
    #[test]
    fn no_picture_can_be_taken_after_a_switch_off_whatever_runs_beside_it() {
        let (camera, sending) = (VideoFeed::new(), VideoFeed::new());
        camera.fills(&sending);
        let done = AtomicBool::new(false);
        let picture = Camera::frame(1);
        std::thread::scope(|scope| {
            for _ in 0..2 {
                // As the mover does, and as the app.
                scope.spawn(|| {
                    while !done.load(Ordering::SeqCst) {
                        camera.push(picture.clone());
                        if let (_, Some((picture, at))) = camera.take_captured() {
                            std::thread::yield_now();
                            sending.push_captured(picture, at);
                        }
                    }
                });
            }
            scope.spawn(|| {
                let mut held = false;
                while !done.load(Ordering::SeqCst) {
                    held = !held;
                    sending.set_held(held);
                }
                sending.set_held(false);
            });
            let mut wrong = 0;
            for round in 0..2_000 {
                camera.set_enabled(false);
                wrong += usize::from(sending.take_captured().1.is_some());
                let on = Instant::now();
                camera.set_enabled(true);
                if round % 2 == 0 {
                    std::thread::yield_now();
                }
                let taken = sending.take_captured().1;
                wrong += usize::from(taken.is_some_and(|(_, at)| at < on));
            }
            done.store(true, Ordering::SeqCst);
            assert_eq!(wrong, 0, "pictures from before a switch");
        });
        assert!(sending.take().0, "on, and not held");
        // A phone that has gone is forgotten.
        drop(sending);
        camera.set_enabled(true);
        assert_eq!(camera.filled(), 0);
    }

    /// The camera was off and on again between two looks at it: the picture that had already
    /// come to the feed the calls send from is from before that.
    #[tokio::test]
    async fn a_camera_switched_off_and_on_at_once_leaves_no_picture_from_before() {
        let (camera, sending) = (VideoFeed::new(), VideoFeed::new());
        let inputs: Inputs = Arc::new(Mutex::new((AudioInput::Feed, VideoInput::Feed)));
        camera.fills(&sending);
        sending.push(Camera::frame(1));
        tokio::time::sleep(Duration::from_millis(1)).await;
        camera.set_enabled(false);
        camera.set_enabled(true);
        camera.push(Camera::frame(2));
        let moving = move_pictures(camera.clone(), sending.clone(), inputs, Camera::frame);
        let moving = tokio::spawn(moving);
        // Neither the one from before, nor is the one pushed after the switch lost.
        assert_eq!(next_in(&sending).await, Camera::frame(2));
        moving.abort();
    }

    /// The phone goes on taking the camera's pictures while a Bridge holds them back.
    #[tokio::test]
    async fn a_picture_from_a_hold_of_the_bridge_is_not_sent_after_it() {
        let (camera, sending) = (VideoFeed::new(), VideoFeed::new());
        let inputs: Inputs = Arc::new(Mutex::new((AudioInput::Feed, VideoInput::Feed)));
        sending.set_held(true);
        camera.push(Camera::frame(1));
        tokio::time::sleep(Duration::from_millis(1)).await;
        sending.set_held(false);
        let moving = move_pictures(camera.clone(), sending.clone(), inputs, Camera::frame);
        let moving = tokio::spawn(moving);
        tokio::time::sleep(PICTURE_POLL * 10).await;
        assert!(matches!(sending.take(), (true, None)), "an old picture");
        camera.push(Camera::frame(2));
        assert_eq!(next_in(&sending).await, Camera::frame(2));
        moving.abort();
    }

    #[tokio::test]
    async fn a_synthetic_picture_that_is_being_made_when_the_video_starts_is_not_sent() {
        let (camera, sending) = (VideoFeed::new(), VideoFeed::new());
        let inputs: Inputs = Arc::new(Mutex::new((AudioInput::Feed, VideoInput::Synthetic)));
        let (feed, sent) = (sending.clone(), Arc::new(Mutex::new(Vec::new())));
        let left = sent.clone();
        let make = move |counter| {
            match counter {
                0 => {
                    std::thread::sleep(Duration::from_millis(1));
                    feed.begin();
                }
                // What the one before left to send, before this one takes its place.
                _ => locked(&left).push(feed.take().1),
            }
            Camera::frame(counter)
        };
        let moving = tokio::spawn(move_pictures(camera, sending.clone(), inputs, make));
        let two = async {
            while locked(&sent).len() < 2 {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        };
        let limit = Duration::from_secs(5);
        tokio::time::timeout(limit, two).await.expect("two more");
        assert!(locked(&sent)[0].is_none(), "an old picture");
        assert!(locked(&sent)[1] == Some(Camera::frame(1)), "not the next");
        moving.abort();
    }
}
