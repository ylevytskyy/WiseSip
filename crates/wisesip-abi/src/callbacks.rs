//! The gate in front of every callback into the app: process-wide and one-way.
//!
//! `ws_callbacks_close` closes it. From then on no callback begins, on any thread; the call then
//! waits, for a limit, for the callbacks that had begun. Every callback of the crate goes through
//! [`crate::callback`], which asks the gate, so there is no other way in.
//!
//! One atomic word holds the whole state: bit 0 is "closed", the rest counts the callbacks that
//! are running (each counts for 2). A callback begins by a compare-and-swap that adds 1 to the
//! count only when the word says "open"; the close sets the bit with a read-modify-write. Both
//! are read-modify-writes of the same word, so they have one order (the word's modification
//! order). A callback whose swap is before the close in that order is counted when the close
//! reads the word afterwards, and the closer waits for it. One whose swap is after it sees the
//! bit and does not run. There is no moment between "the gate was seen open" and "the callback
//! is counted": they are one step. A single word needs no sequentially consistent order, since
//! no other memory is ordered by it, except that what a callback did is visible to the closer
//! that sees it end (release on the decrement, acquire on the read).
//!
//! The count is given back by a guard that is dropped, so a callback that unwinds does not leave
//! a count behind, and the closer does not wait for it. A thread that is ended inside a callback
//! without unwinding does leave one, and a closer then gives up at its limit.
//!
//! The cost of a callback is a load, a compare-and-swap and an atomic subtraction on a word that
//! only the Core's callback threads touch. The gate holds no lock while a callback runs and a
//! closer waits for a blocked callback only until its limit; what else waits for a callback
//! (the end of its call, its phone's stop, `ws_call_stats`) is as it was, and is in the header.

use crate::{in_callback, types::*};
use std::{
    sync::atomic::{AtomicUsize, Ordering},
    thread,
    time::{Duration, Instant},
};

/// Bit 0 of the state: no callback begins.
const CLOSED: usize = 1;
/// What one running callback adds to the state.
const ONE: usize = 2;
/// How often a closer looks at the count while it waits.
const POLL: Duration = Duration::from_millis(1);

pub(crate) struct CallbackGate {
    state: AtomicUsize,
}

/// A callback that has begun; dropping it ends it, also when it unwinds.
pub(crate) struct Running<'a>(&'a CallbackGate);

impl Drop for Running<'_> {
    fn drop(&mut self) {
        self.0.state.fetch_sub(ONE, Ordering::Release);
    }
}

impl CallbackGate {
    pub(crate) const fn new() -> CallbackGate {
        CallbackGate {
            state: AtomicUsize::new(0),
        }
    }

    /// Count a callback as running, unless the gate is closed: one step, so a close either waits
    /// for this callback or is seen by it.
    pub(crate) fn enter(&self) -> Option<Running<'_>> {
        let mut state = self.state.load(Ordering::Relaxed);
        loop {
            if state & CLOSED != 0 {
                return None;
            }
            match self.state.compare_exchange_weak(
                state,
                state + ONE,
                Ordering::Acquire,
                Ordering::Relaxed,
            ) {
                Ok(_) => return Some(Running(self)),
                Err(seen) => state = seen,
            }
        }
    }

    /// Run `call` as a callback, unless the gate is closed: then it is dropped, with whatever
    /// it owns, and not run.
    pub(crate) fn run(&self, call: impl FnOnce()) {
        if let Some(_running) = self.enter() {
            call();
        }
    }

    /// Close the gate for good, then wait up to `timeout` for the callbacks that had begun.
    /// True: none runs. False: one still does at the limit; the gate stays closed.
    pub(crate) fn close(&self, timeout: Duration) -> bool {
        self.state.fetch_or(CLOSED, Ordering::AcqRel);
        let limit = Instant::now().checked_add(timeout);
        loop {
            if self.state.load(Ordering::Acquire) < ONE {
                return true;
            }
            let left = match limit {
                Some(limit) => limit.saturating_duration_since(Instant::now()),
                None => POLL,
            };
            if left.is_zero() {
                return false;
            }
            thread::sleep(left.min(POLL));
        }
    }
}

/// The gate of the process.
pub(crate) static GATE: CallbackGate = CallbackGate::new();

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ws_callbacks_close(timeout_ms: u32) -> WsStatus {
    // A callback cannot wait for itself, and closing without waiting would leave the caller
    // believing nothing runs: it does nothing, as the stops do.
    if in_callback() {
        return WS_ERR_IN_CALLBACK;
    }
    if GATE.close(Duration::from_millis(u64::from(timeout_ms))) {
        WS_OK
    } else {
        WS_ERR_WRONG_STATE
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        panic::{AssertUnwindSafe, catch_unwind},
        sync::{
            Arc,
            atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst},
        },
        thread,
        time::Instant,
    };

    /// A generous bound for what must not take long, on a machine that is busy.
    const SLACK: Duration = Duration::from_secs(3);

    /// Sets the flag when dropped, also when a test fails: scoped threads waiting for it end.
    struct Set<'a>(&'a AtomicBool);

    impl Drop for Set<'_> {
        fn drop(&mut self) {
            self.0.store(true, SeqCst);
        }
    }

    /// `gate.close(limit)` on a thread of its own, waited for with a bound: a close that does not
    /// give up at its limit fails the test, with the callback released so that nothing hangs.
    fn close_in_time(gate: &CallbackGate, limit: Duration, release: &AtomicBool) -> bool {
        thread::scope(|scope| {
            let (sender, receiver) = std::sync::mpsc::channel();
            scope.spawn(move || {
                let _ = sender.send(gate.close(limit));
            });
            match receiver.recv_timeout(limit + SLACK) {
                Ok(answer) => answer,
                Err(_) => {
                    release.store(true, SeqCst);
                    panic!("a close did not give up at its limit");
                }
            }
        })
    }

    fn pause() {
        thread::sleep(Duration::from_millis(1));
    }

    #[test]
    fn a_closed_gate_skips_the_callback_and_drops_what_it_owned() {
        let gate = CallbackGate::new();
        assert!(gate.close(Duration::ZERO));
        let owned = Arc::new(());
        let ran = AtomicBool::new(false);
        let (kept, flag) = (owned.clone(), &ran);
        gate.run(move || {
            let _kept = kept;
            flag.store(true, SeqCst);
        });
        assert!(!ran.load(SeqCst));
        assert_eq!(
            Arc::strong_count(&owned),
            1,
            "a skipped callback kept what it owned"
        );
    }

    #[test]
    fn an_open_gate_runs_the_callback() {
        let gate = CallbackGate::new();
        let ran = AtomicBool::new(false);
        gate.run(|| ran.store(true, SeqCst));
        assert!(ran.load(SeqCst));
        assert!(gate.close(Duration::ZERO), "nothing runs");
    }

    #[test]
    fn a_running_callback_is_waited_for_and_the_limit_holds() {
        let gate = CallbackGate::new();
        let (inside, release, finished) = (
            AtomicBool::new(false),
            AtomicBool::new(false),
            AtomicBool::new(false),
        );
        thread::scope(|scope| {
            let _end = Set(&release);
            scope.spawn(|| {
                gate.run(|| {
                    inside.store(true, SeqCst);
                    while !release.load(SeqCst) {
                        pause();
                    }
                    finished.store(true, SeqCst);
                })
            });
            while !inside.load(SeqCst) {
                pause();
            }
            let began = Instant::now();
            assert!(
                !close_in_time(&gate, Duration::ZERO, &release),
                "a limit of 0 said none runs"
            );
            assert!(began.elapsed() < SLACK);
            let began = Instant::now();
            assert!(!close_in_time(&gate, Duration::from_millis(100), &release));
            let took = began.elapsed();
            assert!(
                took >= Duration::from_millis(100) && took < Duration::from_millis(100) + SLACK,
                "the limit held for {took:?}"
            );
            let ran = AtomicBool::new(false);
            gate.run(|| ran.store(true, SeqCst));
            assert!(!ran.load(SeqCst), "a callback began after the close");
            scope.spawn(|| {
                thread::sleep(Duration::from_millis(100));
                release.store(true, SeqCst);
            });
            assert!(
                gate.close(Duration::from_secs(20)),
                "a later call waits again"
            );
            assert!(finished.load(SeqCst), "it returned before the callback had");
        });
    }

    #[test]
    fn several_closers_wait_for_the_same_callback() {
        let gate = CallbackGate::new();
        let (inside, release) = (AtomicBool::new(false), AtomicBool::new(false));
        thread::scope(|scope| {
            let _end = Set(&release);
            scope.spawn(|| {
                gate.run(|| {
                    inside.store(true, SeqCst);
                    while !release.load(SeqCst) {
                        pause();
                    }
                })
            });
            while !inside.load(SeqCst) {
                pause();
            }
            let closers: Vec<_> = (0..4)
                .map(|_| scope.spawn(|| gate.close(Duration::from_secs(20))))
                .collect();
            thread::sleep(Duration::from_millis(200));
            assert!(closers.iter().all(|closer| !closer.is_finished()));
            release.store(true, SeqCst);
            for closer in closers {
                assert!(closer.join().unwrap());
            }
        });
    }

    #[test]
    fn a_callback_that_unwinds_leaves_no_count_behind() {
        let gate = CallbackGate::new();
        let result = catch_unwind(AssertUnwindSafe(|| {
            gate.run(|| panic!("the app's callback"))
        }));
        assert!(result.is_err());
        assert!(
            gate.close(Duration::ZERO),
            "the unwound callback still counts as running"
        );
    }

    /// Many rounds of the race: callbacks begin on four threads while a fifth closes. Whenever
    /// the close says none runs, none does; and none begins after that.
    #[test]
    fn no_callback_runs_when_the_close_says_none_does_nor_begins_after_it() {
        for round in 0..1500 {
            let gate = CallbackGate::new();
            let (running, closed, stop) = (
                AtomicUsize::new(0),
                AtomicBool::new(false),
                AtomicBool::new(false),
            );
            let (begun, late) = (AtomicUsize::new(0), AtomicUsize::new(0));
            thread::scope(|scope| {
                let _end = Set(&stop);
                for _ in 0..4 {
                    scope.spawn(|| {
                        while !stop.load(SeqCst) {
                            gate.run(|| {
                                running.fetch_add(1, SeqCst);
                                begun.fetch_add(1, SeqCst);
                                if closed.load(SeqCst) {
                                    late.fetch_add(1, SeqCst);
                                }
                                for _ in 0..(round % 7) * 20 {
                                    std::hint::spin_loop();
                                }
                                running.fetch_sub(1, SeqCst);
                            });
                            // A spinner that never gives its processor up starves the threads this
                            // test and the others start (on two processors a spawn waited a
                            // scheduling quantum or more), so it takes minutes on Windows.
                            thread::yield_now();
                        }
                    });
                }
                for _ in 0..(round % 40) * 50 {
                    std::hint::spin_loop();
                }
                assert!(gate.close(Duration::from_secs(20)), "round {round}");
                assert_eq!(
                    running.load(SeqCst),
                    0,
                    "round {round}: one runs after the close"
                );
                closed.store(true, SeqCst);
                let after_close = begun.load(SeqCst);
                for _ in 0..20 {
                    thread::yield_now();
                }
                assert_eq!(
                    begun.load(SeqCst),
                    after_close,
                    "round {round}: one began after"
                );
                stop.store(true, SeqCst);
            });
            assert_eq!(late.load(SeqCst), 0, "round {round}");
        }
    }
}
