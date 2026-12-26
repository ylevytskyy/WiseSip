//! What the servers give a call's audio before its description goes out: our public addresses and a
//! relay. One task asks for both and keeps them until the media starts, however long a phone rings.

use crate::client::Leaving;
use crate::lookup::lookup;
use crate::stun::random_transaction;
use std::{
    collections::VecDeque,
    fmt, io,
    net::SocketAddr,
    pin::{Pin, pin},
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{net::UdpSocket, sync::oneshot, task::JoinHandle, time::sleep_until};
use wisesip_ice::{
    Allocation, Binding, Builder, Class, Received, Step, Timing, Turn, TurnConfig, TurnError,
    TurnState, TurnStep, stun::BINDING,
};

/// How long the servers may hold up an offer or an answer, their names included.
const GATHERING: Duration = Duration::from_secs(1);
/// A router forgets a flow that nothing goes through; no usual one does so sooner than 30 s.
const KEPT_ALIVE_EVERY: Duration = Duration::from_secs(15);
/// How long we try to give a relay back. One that is not given back ends by itself.
const LEAVING: Duration = Duration::from_secs(2);
/// Datagrams of the far end that wait for the media to start.
const MAX_EARLY: usize = 128;
/// Any datagram fits: on Windows, one that does not is an error, and anyone can send it.
const LARGEST: usize = 65_535;

/// A TURN server (RFC 8656), which passes audio on where nothing goes directly. Over UDP.
#[derive(Clone, PartialEq, Eq)]
pub struct TurnServer {
    pub host: String,
    pub port: u16,
    pub username: String,
    pub password: String,
}

/// The password stays out of logs and error output.
impl fmt::Debug for TurnServer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TurnServer")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("username", &self.username)
            .field("password", &"<hidden>")
            .finish()
    }
}

/// The servers that help the calls of a client through NATs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IceServers {
    /// Host and port of the server that is asked for our public address. Without one the TURN
    /// server tells it.
    pub stun: Option<(String, u16)>,
    pub turn: Option<TurnServer>,
}

/// Where a datagram goes, and whether the relay takes it there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Way {
    pub(crate) to: SocketAddr,
    pub(crate) relayed: bool,
}

/// A relayed address for each of the sockets of a call's audio: component 1 is RTP, 2 is RTCP.
struct Relay {
    server: SocketAddr,
    turns: [Turn; 2],
    /// It was said that the relay is lost.
    told: bool,
}

impl Relay {
    fn new(server: SocketAddr, access: &TurnServer, now: Instant) -> Relay {
        let turn = || {
            let config = TurnConfig {
                username: access.username.clone(),
                password: access.password.clone(),
                transactions: Box::new(random_transaction),
                timing: Timing::default(),
            };
            Turn::new(config, now)
        };
        Relay {
            server,
            turns: [turn(), turn()],
            told: false,
        }
    }

    fn turn(&mut self, component: u8) -> &mut Turn {
        &mut self.turns[usize::from(component != 1)]
    }

    fn allocations(&self) -> Option<[Allocation; 2]> {
        Some([self.turns[0].allocation()?, self.turns[1].allocation()?])
    }

    fn failure(&self) -> Option<&TurnError> {
        self.turns.iter().find_map(|turn| match turn.state() {
            TurnState::Failed(why) => Some(why),
            _ => None,
        })
    }

    fn release(&mut self, now: Instant) {
        for turn in &mut self.turns {
            turn.release(now);
        }
    }

    fn is_over(&self) -> bool {
        self.turns
            .iter()
            .all(|turn| matches!(turn.state(), TurnState::Released | TurnState::Failed(_)))
    }
}

/// What came before the media started.
pub(crate) struct Early {
    pub(crate) component: u8,
    pub(crate) relayed: bool,
    pub(crate) from: SocketAddr,
    pub(crate) datagram: Vec<u8>,
}

/// What has to go on as long as the call does: packets that keep the routers' mappings, and the
/// relay. It has no sockets: whoever reads them drives it.
#[derive(Default)]
pub(crate) struct Kept {
    /// The servers that get a packet now and then.
    alive: Vec<SocketAddr>,
    next: Option<Instant>,
    due: VecDeque<(u8, SocketAddr, Vec<u8>)>,
    relay: Option<Relay>,
    early: VecDeque<Early>,
    /// A phone that stops waits for this: the relay may have to be given back.
    _leaving: Option<Leaving>,
}

/// What to do now.
pub(crate) enum Act {
    /// Send this from the socket of the component, and ask again at once.
    Send(u8, SocketAddr, Vec<u8>),
    Wait(Option<Instant>),
}

impl Kept {
    pub(crate) fn poll(&mut self, now: Instant) -> Act {
        if self.next.is_some_and(|next| next <= now) {
            self.next = Some(now + KEPT_ALIVE_EVERY);
            for server in &self.alive {
                for component in [1, 2] {
                    let indication = Builder::new(Class::Indication, BINDING, random_transaction());
                    if let Ok(indication) = indication.finish(None, true) {
                        self.due.push_back((component, *server, indication));
                    }
                }
            }
        }
        if let Some((component, to, datagram)) = self.due.pop_front() {
            return Act::Send(component, to, datagram);
        }
        let mut wait = self.next;
        if let Some(relay) = &mut self.relay {
            for (component, turn) in (1..).zip(&mut relay.turns) {
                match turn.poll(now) {
                    TurnStep::Send(datagram) => {
                        return Act::Send(component, relay.server, datagram);
                    }
                    TurnStep::Wait(until) => wait = wait.into_iter().chain(until).min(),
                }
            }
            if !relay.told
                && let Some(why) = relay.failure()
            {
                tracing::warn!("no relay for this call: {why}");
                relay.told = true;
            }
        }
        Act::Wait(wait)
    }

    /// Take a datagram that came to the socket of `component`, if it is from the relay.
    pub(crate) fn receive<'a>(
        &mut self,
        component: u8,
        from: SocketAddr,
        datagram: &'a [u8],
    ) -> Received<'a> {
        match &mut self.relay {
            Some(relay) if relay.server == from => {
                relay.turn(component).receive(datagram, Instant::now())
            }
            _ => Received::Other,
        }
    }

    /// What to send, and where, for `packet` to go `way` from the socket of `component`. None when
    /// it needs the relay, and that would not take it there, or not yet.
    pub(crate) fn frame(
        &mut self,
        component: u8,
        way: Way,
        packet: Vec<u8>,
    ) -> Option<(SocketAddr, Vec<u8>)> {
        if !way.relayed {
            return Some((way.to, packet));
        }
        let relay = self.relay.as_mut()?;
        let framed = relay.turn(component).wrap(way.to, &packet)?;
        Some((relay.server, framed))
    }

    /// Send `datagram` to `to` through the relay as soon as it will take it.
    pub(crate) fn send(&mut self, component: u8, to: SocketAddr, datagram: &[u8]) {
        if let Some(relay) = &mut self.relay {
            relay.turn(component).send(to, datagram, Instant::now());
        }
    }

    /// Let `from` send to us through the relay.
    pub(crate) fn permit(&mut self, component: u8, from: SocketAddr) {
        if let Some(relay) = &mut self.relay {
            relay.turn(component).permit(from.ip(), Instant::now());
        }
    }

    /// Exchange media with `far` through the relay.
    pub(crate) fn bind(&mut self, component: u8, far: SocketAddr) {
        self.permit(component, far);
        if let Some(relay) = &mut self.relay {
            relay.turn(component).bind(far, Instant::now());
        }
    }

    /// Whether the relay takes datagrams to `to` by now.
    pub(crate) fn reaches(&self, component: u8, to: SocketAddr) -> bool {
        self.relay
            .as_ref()
            .is_some_and(|relay| relay.turns[usize::from(component != 1)].is_permitted(to.ip()))
    }

    /// Give back what the relay has for `component`.
    pub(crate) fn release(&mut self, component: u8) {
        if let Some(relay) = &mut self.relay {
            relay.turn(component).release(Instant::now());
        }
    }

    pub(crate) fn take_early(&mut self) -> VecDeque<Early> {
        std::mem::take(&mut self.early)
    }

    /// The call is over: give the relay back. Done when the server has said yes, or soon.
    pub(crate) async fn leave(mut self, sockets: [Arc<UdpSocket>; 2]) {
        let end = Instant::now() + LEAVING;
        self.next = None;
        self.due.clear();
        let Some(relay) = &mut self.relay else {
            return;
        };
        relay.release(Instant::now());
        let mut buffers = [vec![0; LARGEST], vec![0; LARGEST]];
        loop {
            let wake = self.send_due(&sockets).await.map_or(end, |at| at.min(end));
            if self.relay.as_ref().is_none_or(Relay::is_over) || Instant::now() >= end {
                return;
            }
            if let Some((component, len, from)) = arrival(&sockets, &mut buffers, wake).await {
                let datagram = &buffers[usize::from(component - 1)][..len];
                let _ = self.receive(component, from, datagram);
            }
        }
    }

    /// Send all there is to send now. When to come back?
    async fn send_due(&mut self, sockets: &[Arc<UdpSocket>; 2]) -> Option<Instant> {
        loop {
            match self.poll(Instant::now()) {
                Act::Send(component, to, datagram) => {
                    let socket = &sockets[usize::from(component - 1)];
                    let _ = socket.send_to(&datagram, to).await;
                }
                Act::Wait(until) => return until,
            }
        }
    }
}

/// The next datagram before `wake`: the component it came to, its length and its source.
async fn arrival(
    sockets: &[Arc<UdpSocket>; 2],
    buffers: &mut [Vec<u8>; 2],
    wake: Instant,
) -> Option<(u8, usize, SocketAddr)> {
    let [rtp, rtcp] = buffers;
    tokio::select! {
        got = sockets[0].recv_from(rtp) => got.ok().map(|(len, from)| (1, len, from)),
        got = sockets[1].recv_from(rtcp) => got.ok().map(|(len, from)| (2, len, from)),
        () = sleep_until(wake.into()) => None,
    }
}

/// What the servers gave, RTP first.
pub(crate) struct Gathered {
    pub(crate) public: Option<[SocketAddr; 2]>,
    pub(crate) relayed: Option<[Allocation; 2]>,
    pub(crate) keeper: Keeper,
}

/// The task that keeps what was gathered. Dropped, it gives the relay back.
pub(crate) struct Keeper {
    stop: Option<oneshot::Sender<()>>,
    task: Option<JoinHandle<Option<Kept>>>,
}

impl fmt::Debug for Keeper {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Keeper")
    }
}

impl Keeper {
    /// End the task, and go on with what it kept.
    pub(crate) async fn hand_over(mut self) -> Kept {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        match self.task.take() {
            Some(task) => task.await.ok().flatten().unwrap_or_default(),
            None => Kept::default(),
        }
    }
}

/// The search for what the servers give.
pub(crate) type Gathering = Pin<Box<dyn Future<Output = Gathered> + Send>>;

/// Ask `servers` for the public addresses of `sockets` and for a relay. What one of the sockets does
/// not get in time is left out for both: a far end could not be told of only one.
pub(crate) fn gather(
    sockets: [Arc<UdpSocket>; 2],
    servers: IceServers,
    leaving: Leaving,
) -> Gathering {
    let (stop, stopped) = oneshot::channel();
    let (ready, found) = oneshot::channel();
    let task = tokio::spawn(keep(sockets, servers, leaving, ready, stopped));
    let keeper = Keeper {
        stop: Some(stop),
        task: Some(task),
    };
    Box::pin(async move {
        let (public, relayed) = found.await.unwrap_or_default();
        Gathered {
            public,
            relayed,
            keeper,
        }
    })
}

type Found = (Option<[SocketAddr; 2]>, Option<[Allocation; 2]>);

/// The questions to the STUN server, one from each socket.
struct Questions {
    server: SocketAddr,
    open: [Option<Binding>; 2],
    public: [Option<SocketAddr>; 2],
}

impl Questions {
    fn new(server: SocketAddr, now: Instant) -> Questions {
        let ask = || Binding::new(server, random_transaction(), Timing::default(), now);
        Questions {
            server,
            open: [Some(ask()), Some(ask())],
            public: [None; 2],
        }
    }

    /// Send what is due, and say when more is.
    async fn send_due(&mut self, sockets: &[Arc<UdpSocket>; 2]) -> Result<Option<Instant>, String> {
        let mut wake = None;
        for (binding, socket) in self.open.iter_mut().zip(sockets) {
            let Some(binding) = binding else { continue };
            loop {
                match binding.poll(Instant::now()) {
                    Step::Send(request) => {
                        let sent = socket.send_to(request, self.server).await;
                        sent.map_err(|e| e.to_string())?;
                    }
                    Step::Wait(until) => {
                        wake = wake.into_iter().chain([until]).min();
                        break;
                    }
                    Step::TimedOut => return Err("the STUN server did not answer".to_string()),
                }
            }
        }
        Ok(wake)
    }

    /// Whether the datagram was an answer; an error is the server's no.
    fn receive(
        &mut self,
        component: u8,
        from: SocketAddr,
        datagram: &[u8],
    ) -> Result<bool, String> {
        let at = usize::from(component - 1);
        let answer = self.open[at]
            .as_mut()
            .and_then(|binding| binding.receive(from, datagram));
        let Some(answer) = answer else {
            return Ok(false);
        };
        self.open[at] = None;
        self.public[at] = Some(answer.map_err(|e| e.to_string())?);
        Ok(true)
    }

    fn addresses(&self) -> Option<[SocketAddr; 2]> {
        Some([self.public[0]?, self.public[1]?])
    }
}

/// In a description, others would mean a call on hold or a stream that is refused.
fn is_usable(address: &SocketAddr) -> bool {
    !address.ip().is_unspecified() && !address.ip().is_multicast() && address.port() != 0
}

async fn server_at(host: &str, port: u16, ipv4: bool) -> io::Result<SocketAddr> {
    let found = lookup(host, port).await?;
    let server = found.into_iter().find(|a| a.is_ipv4() == ipv4);
    server
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no address of the socket's family"))
}

async fn keep(
    sockets: [Arc<UdpSocket>; 2],
    servers: IceServers,
    leaving: Leaving,
    ready: oneshot::Sender<Found>,
    mut stopped: oneshot::Receiver<()>,
) -> Option<Kept> {
    let deadline = Instant::now() + GATHERING;
    let ipv4 = sockets[0].local_addr().is_ok_and(|a| a.is_ipv4());
    let mut kept = Kept {
        _leaving: Some(leaving),
        ..Kept::default()
    };
    let mut ready = Some(ready);
    // What is still open, and why there is no public address.
    let (mut find_stun, mut find_turn) = (servers.stun.is_some(), servers.turn.is_some());
    let mut questions: Option<Questions> = None;
    let mut no_public: Option<String> = None;
    let mut stun = pin!(async {
        match &servers.stun {
            Some((host, port)) => server_at(host, *port, ipv4).await,
            None => std::future::pending().await,
        }
    });
    let mut turn = pin!(async {
        match &servers.turn {
            Some(server) => server_at(&server.host, server.port, ipv4).await,
            None => std::future::pending().await,
        }
    });
    let mut buffers = [vec![0; LARGEST], vec![0; LARGEST]];
    loop {
        let mut wake = kept.send_due(&sockets).await;
        if let Some(asked) = &mut questions {
            match asked.send_due(&sockets).await {
                Ok(until) => wake = wake.into_iter().chain(until).min(),
                Err(why) => (questions, no_public) = (None, Some(why)),
            }
        }
        if ready.is_some() {
            let relay = kept.relay.as_ref();
            let settled = !find_stun
                && !find_turn
                && questions.as_ref().is_none_or(|q| q.addresses().is_some())
                && relay.is_none_or(|r| r.allocations().is_some() || r.failure().is_some());
            if settled || Instant::now() >= deadline {
                if find_turn {
                    tracing::warn!("no relay for this call: the TURN server took too long");
                }
                if find_stun {
                    no_public = Some("the STUN server took too long".to_string());
                }
                (find_stun, find_turn) = (false, false);
                let found = conclude(&mut kept, questions.take(), no_public.take());
                if let Some(ready) = ready.take() {
                    let _ = ready.send(found);
                }
                continue;
            }
            wake = Some(wake.map_or(deadline, |at| at.min(deadline)));
        }
        // Without anything to do it sleeps until something comes.
        let wake = wake.unwrap_or_else(|| Instant::now() + KEPT_ALIVE_EVERY);
        tokio::select! {
            stop = &mut stopped => {
                return match stop {
                    Ok(()) => Some(kept),
                    Err(_) => {
                        kept.leave(sockets).await;
                        None
                    }
                };
            }
            found = &mut stun, if find_stun => {
                find_stun = false;
                match found {
                    Ok(server) => questions = Some(Questions::new(server, Instant::now())),
                    Err(e) => no_public = Some(e.to_string()),
                }
            }
            found = &mut turn, if find_turn => {
                find_turn = false;
                match (found, &servers.turn) {
                    (Ok(server), Some(access)) => {
                        kept.relay = Some(Relay::new(server, access, Instant::now()));
                    }
                    (Err(e), _) => tracing::warn!("no relay for this call: {e}"),
                    _ => {}
                }
            }
            came = arrival(&sockets, &mut buffers, wake) => {
                let Some((component, len, from)) = came else { continue };
                let datagram = &buffers[usize::from(component - 1)][..len];
                if let Some(asked) = &mut questions {
                    match asked.receive(component, from, datagram) {
                        Ok(true) => continue,
                        Ok(false) => {}
                        Err(why) => {
                            (questions, no_public) = (None, Some(why));
                            continue;
                        }
                    }
                }
                let (relayed, from, datagram) = match kept.receive(component, from, datagram) {
                    Received::Data { peer, data } => (true, peer, data),
                    Received::Handled => continue,
                    Received::Other => (false, from, datagram),
                };
                if kept.early.len() < MAX_EARLY {
                    let datagram = datagram.to_vec();
                    kept.early.push_back(Early { component, relayed, from, datagram });
                }
            }
        }
    }
}

/// The time to gather is over: what there is, and only that is kept.
fn conclude(kept: &mut Kept, questions: Option<Questions>, no_public: Option<String>) -> Found {
    let relayed = kept.relay.as_ref().and_then(Relay::allocations);
    let relayed = relayed.filter(|both| {
        let usable = both.iter().all(|a| is_usable(&a.relayed));
        if !usable {
            tracing::warn!("no relay for this call: the TURN server gave {both:?}");
        }
        usable
    });
    if relayed.is_none()
        && let Some(relay) = &mut kept.relay
    {
        if relay.failure().is_none() && relay.allocations().is_none() {
            tracing::warn!("no relay for this call: the TURN server took too long");
        }
        relay.release(Instant::now());
    }
    let asked = questions.is_some() || no_public.is_some();
    let from_stun = questions.as_ref().and_then(Questions::addresses);
    let by_stun = from_stun.filter(|both| both.iter().all(is_usable));
    let from_turn = relayed.map(|both| both.map(|a| a.mapped));
    let by_turn = from_turn.filter(|both| both.iter().all(is_usable));
    let public = by_stun.or(by_turn);
    if public.is_none() && asked {
        let why = no_public.unwrap_or_else(|| match from_stun {
            Some(both) => format!("the STUN server gave {both:?}"),
            None => "the STUN server took too long".to_string(),
        });
        tracing::warn!("no public address for this call: {why}");
    }
    if let (Some(_), Some(questions)) = (by_stun, &questions) {
        kept.alive.push(questions.server);
    }
    if let (Some(_), Some(relay)) = (relayed, &kept.relay)
        && !kept.alive.contains(&relay.server)
    {
        kept.alive.push(relay.server);
    }
    if !kept.alive.is_empty() {
        kept.next = Some(Instant::now() + KEPT_ALIVE_EVERY);
    }
    (public, relayed)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What comes to the sockets before the media starts is there when it does, in its order.
    #[tokio::test]
    async fn what_comes_early_is_kept_up_to_a_limit() {
        let bind = async || Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let (rtp, rtcp, far) = (bind().await, bind().await, bind().await);
        let calls = tokio::sync::watch::Sender::new(1);
        let sockets = [rtp.clone(), rtcp.clone()];
        let leaving = Leaving(calls);
        let found = gather(sockets, IceServers::default(), leaving).await;
        assert!(found.public.is_none() && found.relayed.is_none());
        let to = rtcp.local_addr().unwrap();
        far.send_to(b"reports", to).await.unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;
        let to = rtp.local_addr().unwrap();
        for n in 0..=MAX_EARLY as u8 {
            far.send_to(&[n], to).await.unwrap();
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        let early = found.keeper.hand_over().await.take_early();
        assert_eq!(early.len(), MAX_EARLY);
        assert_eq!(
            (early[0].component, &early[0].datagram[..]),
            (2, &b"reports"[..])
        );
        for (n, early) in (0..).zip(early.iter().skip(1)) {
            assert_eq!((early.component, &early.datagram[..]), (1, &[n][..]));
            assert_eq!(
                (early.from, early.relayed),
                (far.local_addr().unwrap(), false)
            );
        }
    }
}
