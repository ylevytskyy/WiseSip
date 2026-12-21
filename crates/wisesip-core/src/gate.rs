//! What stops the sending of a call at the moment its end begins, whatever its loop and its
//! streams are doing then.

use crate::state::CallId;
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, MutexGuard, OnceLock},
    time::Instant,
};

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// What every RTP packet of a call goes through, of both streams. It opens once and closes once.
/// Clones share it.
#[derive(Debug, Clone, Default)]
pub(crate) struct SendGate {
    closed: Arc<Mutex<bool>>,
}

impl SendGate {
    /// No packet is sent from the return on. This waits at most for one that is being handed to
    /// its socket, which does not block: never for a callback of the app.
    pub(crate) fn close(&self) {
        *locked(&self.closed) = true;
    }

    pub(crate) fn is_closed(&self) -> bool {
        *locked(&self.closed)
    }

    /// Run `send`, which hands one packet to its socket and must not block; `None` when the gate
    /// is closed. It cannot close meanwhile.
    pub(crate) fn pass<T>(&self, send: impl FnOnce() -> T) -> Option<T> {
        let closed = locked(&self.closed);
        (!*closed).then(send)
    }
}

/// A gate that closes when its owner is dropped.
#[derive(Debug)]
pub(crate) struct OwnedGate(pub(crate) SendGate);

impl Drop for OwnedGate {
    fn drop(&mut self) {
        self.0.close();
    }
}

/// Which ends of a phone have begun: its own, and those of its calls.
#[derive(Debug, Default)]
pub(crate) struct Ends {
    stopping: OnceLock<Instant>,
    /// One for each call that has started its media, or that was hung up, and has not ended.
    gates: Mutex<BTreeMap<CallId, SendGate>>,
}

impl Ends {
    /// The phone stops: it was told to, or it has lost its registration. No call sends from the
    /// return on, and none will. The waits of the stop count from the first time.
    pub(crate) fn stop(&self) {
        self.stopping.get_or_init(Instant::now);
        let gates: Vec<SendGate> = locked(&self.gates).values().cloned().collect();
        gates.iter().for_each(SendGate::close);
    }

    /// When the phone began to stop.
    pub(crate) fn stopping(&self) -> Option<Instant> {
        self.stopping.get().copied()
    }

    /// The gate of `call`: closed already if the phone stops, or the call was hung up before its
    /// media started.
    pub(crate) fn gate(&self, call: CallId) -> SendGate {
        let gate = locked(&self.gates).entry(call).or_default().clone();
        // A stop that does not find the gate has begun by now.
        if self.stopping().is_some() {
            gate.close();
        }
        gate
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        locked(&self.gates).len()
    }

    /// `call` has ended, and is asked for no more.
    pub(crate) fn forget(&self, call: CallId) {
        locked(&self.gates).remove(&call);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_closed_gate_lets_nothing_pass_and_closes_for_every_clone() {
        let gate = SendGate::default();
        let other = gate.clone();
        assert_eq!(gate.pass(|| 1), Some(1));
        other.close();
        assert_eq!(gate.pass(|| 1), None);
        let gate = SendGate::default();
        drop(OwnedGate(gate.clone()));
        assert!(gate.is_closed());
    }

    #[test]
    fn a_call_that_ended_before_its_media_started_never_sends() {
        let ends = Ends::default();
        ends.gate(CallId(1)).close();
        assert!(ends.gate(CallId(1)).is_closed());
        assert!(!ends.gate(CallId(2)).is_closed(), "another call");
        ends.forget(CallId(1));
        assert_eq!(ends.len(), 1);
    }

    #[test]
    fn a_stop_closes_the_gates_there_are_and_those_that_come() {
        let ends = Ends::default();
        let up = ends.gate(CallId(1));
        assert!(!up.is_closed());
        ends.stop();
        assert!(up.is_closed());
        assert!(ends.gate(CallId(2)).is_closed());
        let began = ends.stopping();
        ends.stop();
        assert_eq!(ends.stopping(), began);
    }
}
