//! End-to-end text on a [`Phone`](crate::Phone): the [`E2eEngine`] driven by the phone's events and
//! the other way round.
//!
//! The engine is sans-IO; this is its driver. A task feeds it the phone's MESSAGEs of the two
//! E2E types, a 250 ms tick, and the outcome of every MESSAGE it asked the phone to send. Its
//! outputs go out through [`PhoneHandle::send_message`] and its events to the app, in the order
//! the engine made them.
//!
//! **Order.** The phone sends each MESSAGE on a task of its own, so two sent together may arrive
//! in either order, and an Olm message that overtakes an earlier one can no longer be decrypted.
//! So at most one MESSAGE is in flight to a peer: the next leaves when the phone has reported the
//! previous one's `MessageSent` or `MessageFailed` (stop-and-wait per peer, peers independent).
//! Nothing here logs or prints a text, a key or a body.
//!
//! **State.** The engine puts `StateChanged` before the outputs that depend on the change. This
//! driver calls the app's `save` hook at that point, synchronously, before it sends or tells
//! anything that came after it, and only then passes `StateChanged` on. `save` runs with the
//! driver's lock held: it must not call the [`SecurePhone`] it belongs to. If it panics on the
//! driver's task, that task ends and the event receiver stays open until the `SecurePhone` is
//! dropped; the app should treat a panic in `save` as fatal.

use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::{Arc, Mutex, MutexGuard, Weak},
    time::{Duration, Instant},
};
use tokio::{select, sync::mpsc, time::MissedTickBehavior};

use crate::{
    CommandError, IdentityKey, PhoneEvent, PhoneHandle,
    e2e::{
        E2eEngine, E2eError, E2eEvent, E2eMessageId, E2eOutput, KEYS_CONTENT_TYPE,
        OLM_CONTENT_TYPE, WireId,
    },
    state::MessageId,
};

/// The two content types of E2E MESSAGEs. A phone that takes E2E has both in its allowlist.
pub const E2E_MESSAGE_TYPES: [&str; 2] = [KEYS_CONTENT_TYPE, OLM_CONTENT_TYPE];

/// How often the engine's clock is ticked.
const TICK: Duration = Duration::from_millis(250);

/// What a secure phone tells the app: the phone's own events (the E2E MESSAGEs and the outcomes
/// of the MESSAGEs the engine sent left out) and the engine's.
#[derive(Debug, Clone, PartialEq)]
pub enum SecureEvent {
    Phone(PhoneEvent),
    E2e(E2eEvent),
}

type Save = Box<dyn FnMut(&E2eEngine) + Send>;

struct State {
    engine: E2eEngine,
    /// The engine's wire id and peer of each MESSAGE the phone has in flight for it.
    wires: HashMap<MessageId, (WireId, String)>,
    /// Peers (`user@host`: the host in lower case, the user part as sent) that have a MESSAGE in flight: the next one to them waits for its outcome.
    busy: HashSet<String>,
    /// MESSAGEs waiting for their peer's turn, in the order the engine made them.
    waiting: HashMap<String, VecDeque<Waiting>>,
    /// `None` once the phone's events have ended.
    tx: Option<mpsc::UnboundedSender<SecureEvent>>,
    save: Save,
}

struct Shared {
    handle: PhoneHandle,
    state: Mutex<State>,
}

/// An engine output that waits for the MESSAGE before it to the same peer to be settled.
struct Waiting {
    wire: WireId,
    to: String,
    content_type: String,
    body: Vec<u8>,
}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

fn is_e2e_type(content_type: &str) -> bool {
    let essence = content_type.split(';').next().unwrap_or_default().trim();
    E2E_MESSAGE_TYPES
        .iter()
        .any(|t| essence.eq_ignore_ascii_case(t))
}

impl State {
    fn tell(&self, event: SecureEvent) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(event);
        }
    }

    /// Act on every output the engine has, in order: a `StateChanged` is saved before the next
    /// output is acted on.
    fn drain(&mut self, handle: &PhoneHandle) {
        while let Some(output) = self.engine.poll_output() {
            match output {
                E2eOutput::Event(event) => {
                    if event == E2eEvent::StateChanged {
                        (self.save)(&self.engine);
                    }
                    self.tell(SecureEvent::E2e(event));
                }
                E2eOutput::Send {
                    wire,
                    to,
                    content_type,
                    body,
                } => {
                    // `to` is the engine's normalised peer: the user part is case-sensitive.
                    let peer = to.clone();
                    self.waiting
                        .entry(peer.clone())
                        .or_default()
                        .push_back(Waiting {
                            wire,
                            to,
                            content_type: content_type.to_string(),
                            body,
                        });
                    self.dispatch(handle, &peer);
                }
            }
        }
    }

    /// Send the next waiting MESSAGE to `peer` if none is in flight to it. A MESSAGE the phone
    /// refuses is failed at once and the one after it goes.
    fn dispatch(&mut self, handle: &PhoneHandle, peer: &str) {
        while !self.busy.contains(peer) {
            let Some(next) = self.waiting.get_mut(peer).and_then(VecDeque::pop_front) else {
                self.waiting.remove(peer);
                return;
            };
            match handle.send_message(&next.to, &next.content_type, &next.body) {
                Ok(id) => {
                    self.busy.insert(peer.to_string());
                    self.wires.insert(id, (next.wire, peer.to_string()));
                }
                Err(e) => {
                    let reason = match e {
                        CommandError::Stopped => "the phone stopped",
                        CommandError::NotRegistered => "the phone is not registered",
                        _ => "the message was refused",
                    };
                    self.engine
                        .on_wire_outcome(next.wire, Err((None, reason.to_string())));
                }
            }
        }
    }

    /// The outcome of the MESSAGE `message`, if it is one of ours: tell the engine, free its peer.
    fn settle(
        &mut self,
        handle: &PhoneHandle,
        message: MessageId,
        outcome: Result<u16, (Option<u16>, String)>,
    ) {
        if let Some((wire, peer)) = self.wires.remove(&message) {
            self.busy.remove(&peer);
            self.engine.on_wire_outcome(wire, outcome);
            self.dispatch(handle, &peer);
        }
    }

    fn on_phone_event(&mut self, handle: &PhoneHandle, event: PhoneEvent) {
        match event {
            PhoneEvent::MessageSent { message, status } if self.wires.contains_key(&message) => {
                self.settle(handle, message, Ok(status));
            }
            PhoneEvent::MessageFailed {
                message,
                status,
                reason,
            } if self.wires.contains_key(&message) => {
                self.settle(handle, message, Err((status, reason)));
            }
            PhoneEvent::MessageReceived {
                from,
                content_type,
                body,
                ..
            } if is_e2e_type(&content_type) => {
                self.engine
                    .on_message(Instant::now(), &from, &content_type, &body);
            }
            other => self.tell(SecureEvent::Phone(other)),
        }
        self.drain(handle);
    }
}

/// A phone with end-to-end text. Dropping it ends the task (the phone itself stops when the last
/// `PhoneHandle` is gone).
pub struct SecurePhone {
    shared: Arc<Shared>,
}

impl SecurePhone {
    /// Run `engine` on `handle`'s phone, whose events are `events`. `save` is called with the
    /// engine at every `StateChanged` (see the module doc). `InvalidArgument` when the phone's
    /// allowlist lacks either of [`E2E_MESSAGE_TYPES`]. Needs a tokio runtime.
    pub fn start(
        handle: PhoneHandle,
        events: mpsc::UnboundedReceiver<PhoneEvent>,
        mut engine: E2eEngine,
        save: Save,
    ) -> Result<(SecurePhone, mpsc::UnboundedReceiver<SecureEvent>), CommandError> {
        let allowed = handle.message_types();
        if !E2E_MESSAGE_TYPES
            .iter()
            .all(|t| allowed.iter().any(|m| m.essence().eq_ignore_ascii_case(t)))
        {
            return Err(CommandError::InvalidArgument);
        }
        // On a UDP account a text is taken only when its request, with the names of the account
        // and of the peer, stays within 1300 bytes.
        engine.set_reliable(handle.is_reliable());
        engine.set_own_user(handle.account_user());
        let (tx, rx) = mpsc::unbounded_channel();
        let shared = Arc::new(Shared {
            handle,
            state: Mutex::new(State {
                engine,
                wires: HashMap::new(),
                busy: HashSet::new(),
                waiting: HashMap::new(),
                tx: Some(tx),
                save,
            }),
        });
        tokio::spawn(run(Arc::downgrade(&shared), events));
        Ok((SecurePhone { shared }, rx))
    }

    fn with_engine<T>(&self, f: impl FnOnce(&mut E2eEngine) -> T) -> T {
        let mut state = locked(&self.shared.state);
        let result = f(&mut state.engine);
        state.drain(&self.shared.handle);
        result
    }

    pub fn send_text(&self, to: &str, text: &str) -> Result<E2eMessageId, E2eError> {
        self.with_engine(|e| e.send_text(Instant::now(), to, text))
    }

    pub fn accept_identity(&self, peer: &str, identity: &IdentityKey) -> Result<(), E2eError> {
        self.with_engine(|e| e.accept_identity(peer, identity))
    }

    pub fn reject_identity(&self, peer: &str, identity: &IdentityKey) -> Result<(), E2eError> {
        self.with_engine(|e| e.reject_identity(peer, identity))
    }

    pub fn safety_number(&self, peer: &str) -> Option<String> {
        locked(&self.shared.state).engine.safety_number(peer)
    }

    /// The engine's state, sealed with `key` (see [`E2eEngine::export`]).
    pub fn export(&self, key: &[u8; 32]) -> Vec<u8> {
        locked(&self.shared.state).engine.export(key)
    }
}

async fn run(shared: Weak<Shared>, mut events: mpsc::UnboundedReceiver<PhoneEvent>) {
    let mut tick = tokio::time::interval(TICK);
    tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        select! {
            event = events.recv() => {
                let Some(event) = event else { break };
                let Some(shared) = shared.upgrade() else { break };
                under_lock(|| locked(&shared.state).on_phone_event(&shared.handle, event));
            }
            _ = tick.tick() => {
                let Some(shared) = shared.upgrade() else { break };
                under_lock(|| {
                    let mut state = locked(&shared.state);
                    state.engine.tick(Instant::now());
                    state.drain(&shared.handle);
                });
            }
        }
    }
    if let Some(shared) = shared.upgrade() {
        under_lock(|| locked(&shared.state).tx = None);
    }
}

/// Run `work`, which takes the state's lock, on a worker of the runtime this task runs on.
///
/// An app thread may hold the lock while it waits for a task the runtime has woken from this
/// worker: that task sits in this worker's own queue, where no other worker takes it from, so
/// a worker that waits for the lock as it is would keep it from ever running. `block_in_place`
/// gives the queue to another worker for as long as this one waits. A `current_thread` runtime
/// has no other thread to hold the lock meanwhile, and `block_in_place` panics there.
fn under_lock<T>(work: impl FnOnce() -> T) -> T {
    let on_worker = tokio::runtime::Handle::try_current().is_ok_and(|runtime| {
        runtime.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread
    });
    if on_worker {
        tokio::task::block_in_place(work)
    } else {
        work()
    }
}
