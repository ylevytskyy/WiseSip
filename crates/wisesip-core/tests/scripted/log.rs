//! What a test's thread logs.

use std::sync::{Arc, Mutex};

/// Listens until it goes. With one subscriber only, `tracing` leaves a message out for good when a
/// thread without any comes to it first; so there is a second.
pub struct Listening(
    #[allow(dead_code)] tracing::subscriber::DefaultGuard,
    #[allow(dead_code)] tracing::Dispatch,
);

/// The messages that this thread has logged.
#[derive(Clone, Default)]
pub struct Log(Arc<Mutex<String>>);

impl Log {
    /// Until the guard goes.
    pub fn start() -> (Log, Listening) {
        let log = Log::default();
        let guard = tracing::subscriber::set_default(log.clone());
        let second = tracing::Dispatch::new(Log::default());
        (log, Listening(guard, second))
    }

    pub fn text(&self) -> String {
        self.0.lock().unwrap().clone()
    }
}

impl tracing::field::Visit for Log {
    fn record_debug(&mut self, _: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        *self.0.lock().unwrap() += &format!("{value:?}\n");
    }
}

impl tracing::Subscriber for Log {
    fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
        true
    }
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, event: &tracing::Event<'_>) {
        event.record(&mut self.clone());
    }
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}
