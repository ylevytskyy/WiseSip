//! A call to an enrolled user whose app sleeps: the INVITE is kept, a push is sent, and the
//! INVITE is delivered when the app registers, or refused when it does not.
//!
//! [`Waiting`] and [`describe`] are plain data, used by the proxy under its lock. [`Wake`] is the
//! asynchronous part: it takes the proxy's [`WakeEvent`]s, sends the pushes and sets the timers.

use std::{
    collections::HashMap,
    net::SocketAddr,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use tokio::{sync::mpsc, task::JoinHandle, task::JoinSet};
use wisesip_sip::Request;

use crate::{
    Egress, GatewayConfig,
    proxy::Core,
    push::{Push, PushError, PushSender as _, WebhookSender},
    store::Store,
};

/// An INVITE kept while its app wakes up.
pub struct Kept {
    pub request: Request,
    /// Where it came from: the PBX.
    pub src: SocketAddr,
    pub user: String,
    pub call_id: String,
}

/// The INVITEs that wait.
#[derive(Default)]
pub struct Waiting {
    kept: Vec<Kept>,
}

impl Waiting {
    pub fn has(&self, call_id: &str) -> bool {
        self.kept.iter().any(|k| k.call_id == call_id)
    }

    pub fn add(&mut self, kept: Kept) {
        self.kept.push(kept);
    }

    pub fn take_call(&mut self, call_id: &str) -> Option<Kept> {
        let at = self.kept.iter().position(|k| k.call_id == call_id)?;
        Some(self.kept.remove(at))
    }

    pub fn len(&self) -> usize {
        self.kept.len()
    }

    pub fn is_empty(&self) -> bool {
        self.kept.is_empty()
    }

    pub fn count_user(&self, user: &str) -> usize {
        self.kept.iter().filter(|k| k.user == user).count()
    }

    pub fn has_user(&self, user: &str) -> bool {
        self.kept.iter().any(|k| k.user == user)
    }

    pub fn take_user(&mut self, user: &str) -> Vec<Kept> {
        let (mine, rest) = std::mem::take(&mut self.kept)
            .into_iter()
            .partition(|k| k.user == user);
        self.kept = rest;
        mine
    }
}

/// What the proxy tells the waker.
#[derive(Debug, Clone)]
pub enum WakeMessage {
    /// A call is waiting: send the push.
    Call(WakeEvent),
    /// The app of this user has registered while calls waited: deliver them after a moment.
    Registered(String),
}

/// How long the gateway lets a freshly registered app settle before it passes the waiting
/// calls on: a phone listens for calls only once its registration is done, and a call that
/// arrives with the 200 is refused by its driver.
const SETTLE: Duration = Duration::from_millis(300);

/// A call is waiting for `user`: send the push.
#[derive(Debug, Clone)]
pub struct WakeEvent {
    pub user: String,
    pub call_id: String,
    pub caller: String,
    pub caller_name: String,
    pub video: bool,
}

/// The caller (the user part of From), its display name, and whether the offer has video.
pub fn describe(request: &Request) -> (String, String, bool) {
    let from = request.headers.from().ok();
    let caller = from
        .as_ref()
        .map(|a| {
            let rest = a
                .uri
                .as_str()
                .split_once(':')
                .map_or(a.uri.as_str(), |(_, r)| r);
            rest.split(['@', ';']).next().unwrap_or("").to_string()
        })
        .unwrap_or_default();
    let name = from
        .and_then(|a| a.display_name)
        .unwrap_or_default()
        .trim_matches('"')
        .to_string();
    let video = String::from_utf8_lossy(&request.body)
        .lines()
        .any(|l| l.starts_with("m=video"));
    (caller, name, video)
}

/// Sends the pushes and keeps the account of the tokens that did not work.
pub struct Wake {
    sender: Option<WebhookSender>,
    state_dir: PathBuf,
    timeout: Duration,
    /// user -> the token of the last push the sender could not deliver.
    failed: Mutex<HashMap<String, String>>,
    /// user -> the token the sender said is no longer valid (410).
    invalid: Mutex<HashMap<String, String>>,
}

impl Wake {
    pub fn new(config: &GatewayConfig) -> std::io::Result<Arc<Wake>> {
        let sender = config
            .push_url
            .as_deref()
            .map(WebhookSender::new)
            .transpose()
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e))?;
        Ok(Arc::new(Wake {
            sender,
            state_dir: config.state_dir.clone(),
            timeout: Duration::from_secs(config.wake_timeout),
            failed: Mutex::default(),
            invalid: Mutex::default(),
        }))
    }

    /// How many devices have a token that the last push could not use: (failed, invalid). A
    /// device whose app has sent a new token since is not counted.
    pub fn counts(&self) -> (usize, usize) {
        let current = |marks: &Mutex<HashMap<String, String>>| {
            marks
                .lock()
                .unwrap()
                .iter()
                .filter(|(user, token)| {
                    Store::lookup(&self.state_dir, user)
                        .ok()
                        .flatten()
                        .is_some_and(|d| &d.token == *token)
                })
                .count()
        };
        (current(&self.failed), current(&self.invalid))
    }

    /// Take the proxy's events until the returned handle is dropped or aborted.
    pub fn spawn(
        self: &Arc<Self>,
        core: Arc<Mutex<Core>>,
        egress: Arc<Egress>,
        mut events: mpsc::UnboundedReceiver<WakeMessage>,
    ) -> JoinHandle<()> {
        let me = self.clone();
        tokio::spawn(async move {
            // Dropping the set (when this task is aborted) ends the calls in flight.
            let mut calls = JoinSet::new();
            while let Some(message) = events.recv().await {
                while calls.try_join_next().is_some() {}
                match message {
                    WakeMessage::Call(event) => {
                        calls.spawn(me.clone().call(core.clone(), egress.clone(), event));
                    }
                    WakeMessage::Registered(user) => {
                        let (core, egress) = (core.clone(), egress.clone());
                        calls.spawn(async move {
                            tokio::time::sleep(SETTLE).await;
                            let out = core.lock().unwrap().deliver_kept(&user, Instant::now());
                            egress.send_all(out).await;
                        });
                    }
                }
            }
        })
    }

    /// One waiting call: push, wait, and refuse it if nobody took it by then.
    async fn call(self: Arc<Self>, core: Arc<Mutex<Core>>, egress: Arc<Egress>, event: WakeEvent) {
        let started = Instant::now();
        match self.push(&event).await {
            Ok(()) => tokio::time::sleep(self.timeout.saturating_sub(started.elapsed())).await,
            Err(why) => tracing::warn!(user = %event.user, %why, "no push was sent for a call"),
        }
        // Nothing happens if the app registered or the caller cancelled meanwhile.
        let out = core.lock().unwrap().refuse_wake(&event.call_id);
        egress.send_all(out).await;
    }

    async fn push(&self, event: &WakeEvent) -> Result<(), String> {
        let Some(sender) = &self.sender else {
            return Err("no push_url is configured".into());
        };
        let device = Store::lookup(&self.state_dir, &event.user)
            .map_err(|e| format!("the state file: {e}"))?
            .ok_or("the user has no enrolled device")?;
        if self.invalid.lock().unwrap().get(&event.user) == Some(&device.token) {
            return Err("the device's token was refused as invalid".into());
        }
        let push = Push {
            platform: device.platform,
            token: device.token.clone(),
            topic: device.topic.clone(),
            sandbox: device.sandbox,
            call_id: event.call_id.clone(),
            caller: event.caller.clone(),
            caller_name: event.caller_name.clone(),
            video: event.video,
            sent_at_ms: Push::now_ms(),
        };
        match sender.send(&push).await {
            Ok(()) => {
                self.failed.lock().unwrap().remove(&event.user);
                Ok(())
            }
            Err(PushError::TokenInvalid) => {
                self.invalid
                    .lock()
                    .unwrap()
                    .insert(event.user.clone(), device.token);
                Err("the sender says the device token is no longer valid".into())
            }
            Err(PushError::Failed(why)) => {
                self.failed
                    .lock()
                    .unwrap()
                    .insert(event.user.clone(), device.token);
                Err(why)
            }
        }
    }
}
