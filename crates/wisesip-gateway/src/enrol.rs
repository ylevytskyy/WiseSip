//! Enrolment: what the API does, apart from HTTP.

use std::{
    collections::{HashMap, VecDeque},
    hash::Hash,
    io::Read as _,
    net::IpAddr,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use tokio::sync::Semaphore;

use serde::Deserialize;
use wisesip_crypto::sha256;

use crate::{
    digest,
    proxy::{Core, User},
    store::{Device, Platform, Store},
    upstream::{ENROL_TIMEOUT, Supervisor, Upstream, UpstreamError},
};
use wisesip_core::RegisterError;

/// The JSON of `POST /v1/devices`. No `Debug`: it holds the password.
#[derive(Deserialize)]
pub struct EnrolRequest {
    pub user: String,
    pub password: String,
    pub platform: Platform,
    pub token: String,
    #[serde(default)]
    pub topic: Option<String>,
    #[serde(default)]
    pub sandbox: bool,
}

pub struct Enrolled {
    pub device_id: String,
    pub secret: String,
    pub sip_proxy: String,
    pub realm: String,
}

pub enum EnrolError {
    /// 400
    Invalid(&'static str),
    /// 401: the PBX refused the credentials.
    Refused,
    /// 502: the PBX answered, but not with a grant or a refusal of credentials.
    PbxOdd,
    /// 504
    Silent,
    /// 500
    Internal,
    /// 429: too many attempts for this user or from this source in the window.
    TooMany,
    /// 503: enough enrolments are in flight already.
    Busy,
}

/// How many enrolments may run at once; each holds a socket and sends a REGISTER every 500 ms.
const IN_FLIGHT: usize = 16;
/// Failed attempts per user, and all attempts per source, in [`WINDOW`]. A user's count holds the
/// failures only (401, 403, 504): a successful sign-in is not a guess, so it never locks the user.
const PER_USER: usize = 5;
const PER_SOURCE: usize = 30;
const WINDOW: Duration = Duration::from_secs(60);
/// The most users (and sources) remembered: past it a new one takes the place of the one whose
/// latest attempt is the oldest, so addresses an attacker owns churn each other and not the real users.
const TRACKED: usize = 4096;

/// Attempts to enrol, counted per user and per source over a sliding window: a password guess
/// costs a REGISTER at the PBX, and a PBX that bans the gateway for failed logins bans every user.
#[derive(Default)]
pub struct Throttle {
    users: HashMap<String, VecDeque<Instant>>,
    sources: HashMap<IpAddr, VecDeque<Instant>>,
}

fn recent<K: Hash + Eq>(map: &mut HashMap<K, VecDeque<Instant>>, now: Instant) {
    map.retain(|_, times| {
        while times
            .front()
            .is_some_and(|t| now.duration_since(*t) >= WINDOW)
        {
            times.pop_front();
        }
        !times.is_empty()
    });
}

fn has_room<K: Hash + Eq>(map: &HashMap<K, VecDeque<Instant>>, key: &K, most: usize) -> bool {
    map.get(key).is_none_or(|times| times.len() < most)
}

/// The entry for `key`; when it is new and the map is full the stalest entry is dropped first.
fn entry_for<K: Hash + Eq + Clone>(
    map: &mut HashMap<K, VecDeque<Instant>>,
    key: K,
) -> &mut VecDeque<Instant> {
    if !map.contains_key(&key) && map.len() >= TRACKED {
        let stalest = map
            .iter()
            .min_by_key(|(_, times)| times.back().copied())
            .map(|(k, _)| k.clone());
        if let Some(stalest) = stalest {
            map.remove(&stalest);
        }
    }
    map.entry(key).or_default()
}

impl Throttle {
    /// Whether `user` may try from `source` now; an allowed attempt is counted for its source.
    pub fn allow(&mut self, user: &str, source: IpAddr, now: Instant) -> bool {
        recent(&mut self.users, now);
        recent(&mut self.sources, now);
        if !has_room(&self.users, &user.to_string(), PER_USER)
            || !has_room(&self.sources, &source, PER_SOURCE)
        {
            return false;
        }
        entry_for(&mut self.sources, source).push_back(now);
        true
    }

    /// An attempt for `user` failed (the PBX refused it or did not answer): it counts toward the
    /// lockout of that user.
    pub fn failed(&mut self, user: &str, now: Instant) {
        entry_for(&mut self.users, user.to_string()).push_back(now);
    }
}

/// Wrong secret, or no such device: not told apart.
pub struct Forbidden;

pub struct Health {
    pub devices: usize,
    pub pbx_ok: bool,
}

pub struct Enrol {
    upstream: Upstream,
    sip_proxy: String,
    store: Mutex<Store>,
    core: Arc<Mutex<Core>>,
    active: Mutex<HashMap<String, Supervisor>>,
    throttle: Mutex<Throttle>,
    in_flight: Semaphore,
}

fn random_hex(bytes: usize) -> std::io::Result<String> {
    let mut raw = vec![0u8; bytes];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut raw)?;
    Ok(raw.iter().map(|b| format!("{b:02x}")).collect())
}

fn hash_of(secret: &str) -> String {
    sha256(secret.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn same(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0u8, |acc, (x, y)| acc | (x ^ y))
            == 0
}

/// A user the gateway can put in a SIP URI as it is.
fn plausible_user(user: &str) -> bool {
    !user.is_empty()
        && user.len() <= 128
        && user
            .bytes()
            .all(|b| b.is_ascii_graphic() && !b"<>\"@;:,?&=+$/\\%[]{}|^`#".contains(&b))
}

impl Enrol {
    pub fn new(
        upstream: Upstream,
        sip_proxy: String,
        store: Store,
        core: Arc<Mutex<Core>>,
    ) -> Arc<Enrol> {
        Arc::new(Enrol {
            upstream,
            sip_proxy,
            store: Mutex::new(store),
            core,
            active: Mutex::new(HashMap::new()),
            throttle: Mutex::new(Throttle::default()),
            in_flight: Semaphore::new(IN_FLIGHT),
        })
    }

    /// Register every stored user at the PBX again, and let their apps register at the gateway.
    pub fn resume(self: &Arc<Self>) {
        let devices: Vec<Device> = self.store.lock().unwrap().devices().to_vec();
        for device in devices.into_iter().filter(|d| !d.rejected) {
            self.core.lock().unwrap().users.insert(
                device.user.clone(),
                User {
                    realm: device.realm.clone(),
                    ha1: device.ha1.clone(),
                },
            );
            let supervisor = self.supervise(&device, None);
            self.active
                .lock()
                .unwrap()
                .insert(device.device_id.clone(), supervisor);
        }
    }

    fn supervise(
        self: &Arc<Self>,
        device: &Device,
        first: Option<wisesip_core::RegistrationHandle>,
    ) -> Supervisor {
        let (me, id) = (Arc::downgrade(self), device.device_id.clone());
        Supervisor::spawn(
            self.upstream.clone(),
            device.user.clone(),
            device.ha1.clone(),
            first,
            move || {
                if let Some(me) = me.upgrade() {
                    me.reject(&id);
                }
            },
        )
    }

    /// The PBX refused a refresh: the app's next REGISTER gets 403.
    fn reject(&self, device_id: &str) {
        let mut store = self.store.lock().unwrap();
        if let Some(device) = store.get_mut(device_id) {
            device.rejected = true;
            let user = device.user.clone();
            self.core.lock().unwrap().users.remove(&user);
            self.core.lock().unwrap().bindings.remove(&user);
            if store.save().is_err() {
                tracing::error!("the state file could not be written");
            }
        }
    }

    pub async fn enrol(
        self: &Arc<Self>,
        request: EnrolRequest,
        source: IpAddr,
    ) -> Result<Enrolled, EnrolError> {
        if !plausible_user(&request.user) {
            return Err(EnrolError::Invalid("user"));
        }
        if request.token.is_empty() || request.token.len() > 4096 {
            return Err(EnrolError::Invalid("token"));
        }
        if request.platform == Platform::Apns && request.topic.as_deref().is_none_or(str::is_empty)
        {
            return Err(EnrolError::Invalid("topic"));
        }
        let Ok(_place) = self.in_flight.try_acquire() else {
            return Err(EnrolError::Busy);
        };
        if !self
            .throttle
            .lock()
            .unwrap()
            .allow(&request.user, source, Instant::now())
        {
            return Err(EnrolError::TooMany);
        }
        let made = tokio::time::timeout(ENROL_TIMEOUT, async {
            let realm = self.upstream.realm(&request.user).await?;
            let ha1 = digest::ha1(&request.user, &realm, &request.password);
            match self.upstream.register(&request.user, &ha1).await {
                Ok(handle) => Ok((realm, ha1, handle)),
                Err(RegisterError::AuthFailed { .. }) => Err(UpstreamError::Refused),
                Err(RegisterError::Timeout) => Err(UpstreamError::Silent),
                Err(other) => Err(UpstreamError::Odd(other.to_string())),
            }
        })
        .await;
        let (realm, ha1, handle) = match made {
            Err(_) | Ok(Err(UpstreamError::Silent)) => {
                self.throttle
                    .lock()
                    .unwrap()
                    .failed(&request.user, Instant::now());
                return Err(EnrolError::Silent);
            }
            Ok(Err(UpstreamError::Refused)) => {
                self.throttle
                    .lock()
                    .unwrap()
                    .failed(&request.user, Instant::now());
                return Err(EnrolError::Refused);
            }
            Ok(Err(UpstreamError::Odd(why))) => {
                tracing::warn!(%why, "enrolment: the PBX answered something unexpected");
                return Err(EnrolError::PbxOdd);
            }
            Ok(Err(UpstreamError::Local(why))) => {
                tracing::error!(%why, "enrolment: a local error");
                return Err(EnrolError::Internal);
            }
            Ok(Ok(made)) => made,
        };
        let (Ok(device_id), Ok(secret)) = (random_hex(16), random_hex(32)) else {
            return Err(EnrolError::Internal);
        };
        let device = Device {
            device_id: device_id.clone(),
            user: request.user.clone(),
            realm: realm.clone(),
            ha1: ha1.clone(),
            platform: request.platform,
            token: request.token,
            topic: request.topic,
            sandbox: request.sandbox,
            secret_sha256: hash_of(&secret),
            rejected: false,
        };
        let supervisor = self.supervise(&device, Some(handle));
        let replaced = {
            let mut store = self.store.lock().unwrap();
            let replaced = store.put(device);
            if store.save().is_err() {
                tracing::error!("enrolment: the state file could not be written");
                return Err(EnrolError::Internal);
            }
            replaced
        };
        self.core.lock().unwrap().users.insert(
            request.user,
            User {
                realm: realm.clone(),
                ha1,
            },
        );
        let mut active = self.active.lock().unwrap();
        if let Some(old) = replaced {
            // Dropped, not unregistered: the new registration has the same Contact.
            active.remove(&old.device_id);
        }
        active.insert(device_id.clone(), supervisor);
        Ok(Enrolled {
            device_id,
            secret,
            sip_proxy: self.sip_proxy.clone(),
            realm,
        })
    }

    fn check(&self, device_id: &str, secret: &str) -> Result<(), Forbidden> {
        let store = self.store.lock().unwrap();
        match store.get(device_id) {
            Some(device) if same(&device.secret_sha256, &hash_of(secret)) => Ok(()),
            _ => Err(Forbidden),
        }
    }

    pub fn update_token(
        &self,
        device_id: &str,
        secret: &str,
        token: String,
    ) -> Result<(), Forbidden> {
        self.check(device_id, secret)?;
        let mut store = self.store.lock().unwrap();
        if let Some(device) = store.get_mut(device_id) {
            device.token = token;
        }
        store.save().map_err(|_| Forbidden)
    }

    pub async fn delete(&self, device_id: &str, secret: &str) -> Result<(), Forbidden> {
        self.check(device_id, secret)?;
        let device = {
            let mut store = self.store.lock().unwrap();
            let device = store.remove(device_id);
            if store.save().is_err() {
                tracing::error!("delete: the state file could not be written");
            }
            device
        };
        if let Some(device) = device {
            let mut core = self.core.lock().unwrap();
            core.users.remove(&device.user);
            core.bindings.remove(&device.user);
        }
        let supervisor = self.active.lock().unwrap().remove(device_id);
        if let Some(supervisor) = supervisor {
            supervisor.unregister().await;
        }
        Ok(())
    }

    pub fn health(&self) -> Health {
        let devices = self.store.lock().unwrap().devices().len();
        let pbx_ok = self
            .active
            .lock()
            .unwrap()
            .values()
            .all(Supervisor::is_reachable);
        Health { devices, pbx_ok }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_locked_out_user_may_try_again_once_the_window_has_passed_and_only_that_user_is_locked() {
        let mut throttle = Throttle::default();
        let source: IpAddr = "192.0.2.1".parse().unwrap();
        let now = Instant::now();
        for _ in 0..PER_USER {
            assert!(throttle.allow("1001", source, now));
            throttle.failed("1001", now);
        }
        assert!(!throttle.allow("1001", source, now + Duration::from_secs(59)));
        assert!(throttle.allow("1002", source, now + Duration::from_secs(59)));
        assert!(throttle.allow("1001", source, now + Duration::from_secs(61)));
    }

    #[test]
    fn attempts_that_did_not_fail_never_lock_a_user_but_each_still_counts_for_its_source() {
        let mut throttle = Throttle::default();
        let now = Instant::now();
        // Twelve sign-ins of one user from twelve places, none of them failed.
        for n in 0..12u8 {
            let source: IpAddr = format!("192.0.2.{n}").parse().unwrap();
            assert!(
                throttle.allow("1001", source, now),
                "sign-in {n} was refused"
            );
        }
        // One place: every attempt counts, failed or not.
        let source: IpAddr = "198.51.100.1".parse().unwrap();
        for n in 0..PER_SOURCE {
            assert!(throttle.allow("1002", source, now), "attempt {n}");
        }
        assert!(!throttle.allow("1003", source, now));
    }

    #[test]
    fn when_the_sources_are_full_a_new_source_is_let_in_and_the_oldest_one_is_forgotten() {
        let mut throttle = Throttle::default();
        let start = Instant::now();
        let source =
            |n: usize| -> IpAddr { format!("10.{}.{}.1", n / 256, n % 256).parse().unwrap() };
        for n in 0..TRACKED {
            assert!(throttle.allow("1001", source(n), start + Duration::from_millis(n as u64)));
        }
        let now = start + Duration::from_secs(1);
        assert!(
            throttle.allow("1001", source(TRACKED), now),
            "a new source was refused"
        );
        assert_eq!(throttle.sources.len(), TRACKED);
        assert!(!throttle.sources.contains_key(&source(0)));
        assert!(throttle.sources.contains_key(&source(TRACKED)));
    }

    #[test]
    fn when_the_users_are_full_a_new_failing_user_is_counted_and_the_oldest_user_is_forgotten() {
        let mut throttle = Throttle::default();
        let start = Instant::now();
        for n in 0..TRACKED {
            throttle.failed(&format!("u{n}"), start + Duration::from_millis(n as u64));
        }
        let now = start + Duration::from_secs(1);
        for _ in 0..PER_USER {
            throttle.failed("newcomer", now);
        }
        let source: IpAddr = "192.0.2.1".parse().unwrap();
        assert!(
            !throttle.allow("newcomer", source, now),
            "the newcomer was never counted"
        );
        assert_eq!(throttle.users.len(), TRACKED);
        assert!(!throttle.users.contains_key("u0"));
    }
}
