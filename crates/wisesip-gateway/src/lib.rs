//! The Push Gateway: to the PBX it is the user's phone, to the app it is the SIP server.
//!
//! This part serves apps that are awake: it registers them (digest, against HA1) and passes
//! their calls to the PBX and the PBX's calls to them.

pub mod bindings;
pub mod config;
pub mod digest;
pub mod doctor;
pub mod enrol;
pub mod http;
pub mod proxy;
pub mod push;
pub mod store;
pub mod upstream;
pub mod wake;

use std::{
    net::SocketAddr,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU32, Ordering},
    },
    time::Instant,
};

pub use config::GatewayConfig;
pub mod logging;
use proxy::{Core, Out, User};
use tokio::{net::UdpSocket, task::JoinHandle};
use wake::Wake;

/// Where the gateway's datagrams leave: its SIP socket, with the test switch that drops some.
pub struct Egress {
    socket: Arc<UdpSocket>,
    drop_every: AtomicU32,
    sent: AtomicU32,
}

impl Egress {
    pub async fn send_all(&self, out: Out) {
        for (to, bytes) in out {
            let every = self.drop_every.load(Ordering::SeqCst);
            if every > 0 && drops(self.sent.fetch_add(1, Ordering::SeqCst), every) {
                tracing::debug!(%to, "packet dropped on purpose");
                continue;
            }
            let _ = self.socket.send_to(&bytes, to).await;
        }
    }
}

/// Whether packet number `count` (from 0) is the dropped one of its window of `every`.
fn drops(count: u32, every: u32) -> bool {
    let window = u64::from(count / every);
    let chosen = window.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 33;
    u64::from(count % every) == chosen % u64::from(every)
}

pub struct Gateway {
    addr: SocketAddr,
    task: JoinHandle<()>,
    core: Arc<Mutex<Core>>,
    egress: Arc<Egress>,
    http_addr: SocketAddr,
    wake_task: JoinHandle<()>,
    http_task: JoinHandle<()>,
    /// Held so that the registrations at the PBX end with the gateway.
    #[allow(dead_code)]
    enrol: Arc<enrol::Enrol>,
}

impl Gateway {
    /// Bind the SIP port and serve until the returned handle is dropped.
    pub async fn start(config: GatewayConfig) -> std::io::Result<Gateway> {
        let pbx = tokio::net::lookup_host(&config.pbx)
            .await?
            .next()
            .ok_or_else(|| {
                std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    format!("pbx {} has no address", config.pbx),
                )
            })?;
        let socket = Arc::new(UdpSocket::bind(config.listen).await?);
        let addr = socket.local_addr()?;
        let core = Arc::new(Mutex::new(Core::new(
            config.public_host.clone(),
            addr.port(),
            pbx,
        )));
        let egress = Arc::new(Egress {
            socket: socket.clone(),
            drop_every: AtomicU32::new(0),
            sent: AtomicU32::new(0),
        });
        let (state, out) = (core.clone(), egress.clone());
        let task = tokio::spawn(async move {
            let mut buf = vec![0u8; 65535];
            loop {
                let Ok((n, src)) = socket.recv_from(&mut buf).await else {
                    continue;
                };
                let answers = state.lock().unwrap().handle(&buf[..n], src, Instant::now());
                out.send_all(answers).await;
            }
        });
        let listener = tokio::net::TcpListener::bind(config.http_listen).await?;
        let http_addr = listener.local_addr()?;
        let host = &config.public_host;
        let own = if host.contains(':') && !host.starts_with('[') {
            format!("[{host}]:{}", addr.port())
        } else {
            format!("{host}:{}", addr.port())
        };
        let domain = config
            .pbx
            .rsplit_once(':')
            .map_or(config.pbx.as_str(), |(host, _)| host)
            .trim_matches(['[', ']'])
            .to_string();
        let wire = upstream::UpstreamWire::new(egress.socket.clone(), own.clone());
        core.lock().unwrap().set_wire(wire.clone());
        let wake = Wake::new(&config)?;
        let (wake_events, wake_inbox) = tokio::sync::mpsc::unbounded_channel();
        core.lock().unwrap().set_wake(wake_events);
        let wake_task = wake.spawn(core.clone(), egress.clone(), wake_inbox);
        let upstream = upstream::Upstream {
            pbx,
            domain,
            contact_host: own.clone(),
            wire,
        };
        let trusted = config::TrustedProxies::of(&config)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e))?;
        let enrol = enrol::Enrol::new(
            upstream,
            own,
            store::Store::open(&config.state_dir)?,
            core.clone(),
        );
        enrol.resume();
        let served = enrol.clone();
        let http_task = tokio::spawn(async move {
            let _ = axum::serve(
                listener,
                http::router(served, wake, trusted)
                    .into_make_service_with_connect_info::<std::net::SocketAddr>(),
            )
            .await;
        });
        Ok(Gateway {
            addr,
            task,
            core,
            egress,
            http_addr,
            wake_task,
            http_task,
            enrol,
        })
    }

    /// The address the enrolment API listens on.
    pub fn http_addr(&self) -> SocketAddr {
        self.http_addr
    }

    /// The address the gateway listens on for SIP.
    pub fn sip_addr(&self) -> SocketAddr {
        self.addr
    }

    /// Let `user` register: `ha1` is the hex MD5 of `user:realm:password` ([`digest::ha1`]).
    pub fn add_user(&self, user: &str, realm: &str, ha1: &str) {
        self.core.lock().unwrap().users.insert(
            user.to_string(),
            User {
                realm: realm.to_string(),
                ha1: ha1.to_string(),
            },
        );
    }

    /// Test switch: of every `n` packets the gateway would send, drop one; 0 is off. The one is
    /// not always the last of the `n`: a request, its forwarding and its answer are three
    /// packets, and a strict "every third" would drop the same one of them on every retry.
    pub fn set_drop_every(&self, n: u32) {
        self.egress.sent.store(0, Ordering::SeqCst);
        self.egress.drop_every.store(n, Ordering::SeqCst);
    }
}

impl Drop for Gateway {
    fn drop(&mut self) {
        self.task.abort();
        self.wake_task.abort();
        self.http_task.abort();
    }
}

#[cfg(test)]
mod tests {
    use super::drops;

    #[test]
    fn exactly_one_packet_of_each_window_is_dropped_and_not_always_the_same_place_in_it() {
        let dropped: Vec<u32> = (0..300).filter(|c| drops(*c, 3)).collect();
        assert_eq!(dropped.len(), 100);
        for window in 0..100u32 {
            assert_eq!(dropped.iter().filter(|c| **c / 3 == window).count(), 1);
        }
        let places: std::collections::HashSet<u32> = dropped.iter().map(|c| c % 3).collect();
        assert!(places.len() > 1, "{places:?}");
    }
}
