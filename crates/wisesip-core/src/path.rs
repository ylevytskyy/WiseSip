//! The way that the datagrams of one stream take: its two sockets, ICE if both ends have it, and
//! the relay if there is one. Audio and video have one each, and do with what comes what they like.

use crate::gate::SendGate;
use crate::gather::{Act, Keeper, Kept, Out, Way};
use crate::ice::{IcePair, Moved, Restart, Route, Turn, is_stun};
use crate::line::Came;
use crate::media::{FarEnd, Mark, rtcp_address};
use crate::socket::{MediaSocket, Waiting};
use std::{
    io,
    net::SocketAddr,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc as thread,
    },
    time::{Duration, Instant},
};
use tokio::{
    sync::{mpsc, oneshot, watch},
    time::MissedTickBehavior,
};
use wisesip_ice::{Received, Role};
use wisesip_sdp::IceChosen;

/// Where a stream's RTP, and its DTLS handshake, can go now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Reach {
    /// `None`: nowhere yet. ICE is still looking, or the relay is not ready.
    pub(crate) to: Option<SocketAddr>,
    /// ICE says who the far end is and where, and not its description.
    pub(crate) ice: bool,
    /// ICE has tried everything in vain. Only the far end can begin again.
    pub(crate) given_up: bool,
}

/// The app is told when a far end with ICE has not answered for so long, or no way was found.
const NO_ANSWER: Duration = Duration::from_secs(15);
/// We answered with ICE, and the far end's shows no sign of life. It may have none: whoever changed
/// the address in our answer made it do without. So we do without too, after so long, or sooner when
/// it sends media from the address in its description.
const NO_CONTACT: Duration = Duration::from_secs(3);
const NO_CONTACT_BUT_MEDIA: Duration = Duration::from_secs(1);

/// How a stream does with ICE. Without it, this never changes.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Standing {
    /// What was chosen for RTP.
    pub(crate) pair: Option<IcePair>,
    pub(crate) health: Health,
    /// Nothing of ours goes out since then, or could at any time, and only the far end can change
    /// that.
    pub(crate) stuck: Option<Instant>,
    /// What a description of ours says of the chosen pairs; `None` while it names all candidates.
    pub(crate) chosen: Option<IceChosen>,
    /// ICE leads the stream, or is to find it a way.
    pub(crate) ice: bool,
    /// The far end has taken the stream out of the call.
    pub(crate) removed: bool,
}

impl Standing {
    /// Of a stream that begins, with ICE or without.
    pub(crate) fn begun(ice: bool) -> Standing {
        Standing {
            ice,
            ..Standing::default()
        }
    }

    /// ICE has not found a way, but may well do so.
    pub(crate) fn is_looking(&self) -> bool {
        let failed = self.stuck.is_some() || self.health == Health::Failed;
        self.ice && self.pair.is_none() && !failed
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Health {
    #[default]
    Fine,
    /// The far end has not answered for [`NO_ANSWER`].
    Interrupted,
    /// No way was found in [`NO_ANSWER`].
    Failed,
}

/// What a change of the far end's description means for a stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Change {
    /// It is at another address now.
    pub(crate) moved: bool,
    /// There is no ICE any more: the address in the description counts again.
    pub(crate) ended: bool,
}

impl Change {
    /// A session refresh, or a hold, changes nothing. Nor does an address in a description when ICE
    /// has its own.
    pub(crate) fn of(had_ice: bool, before: SocketAddr, far: Option<FarEnd>) -> Change {
        let ended = had_ice && far.is_some_and(|new| !new.ice);
        let described = !had_ice || ended;
        Change {
            moved: described && far.is_some_and(|new| new.remote != before),
            ended,
        }
    }
}

/// What came next: how much, on which socket.
pub(crate) enum Next {
    Datagram(u8, usize, SocketAddr),
    Came(Came),
}

pub(crate) struct Path {
    /// `audio` or `video`, for the log.
    pub(crate) stream: &'static str,
    pub(crate) rtp: MediaSocket,
    /// The sockets of `rtp` once more.
    pub(crate) waiting: Waiting,
    pub(crate) rtcp: MediaSocket,
    /// Has kept the relay, and the routers' mappings, until [`begin`](Self::begin).
    pub(crate) keeper: Option<Keeper>,
    pub(crate) kept: Kept,
    /// With ICE: it says where the far end is, and `remote` does not.
    pub(crate) route: Option<Route>,
    /// The far end began ICE again, and this is good until `route` has a pair.
    pub(crate) previous: Option<Route>,
    /// We answered, and wait for the far end's ICE to show itself: see [`NO_CONTACT`].
    pub(crate) awaits_contact: bool,
    /// It did not. Until `route` has a pair after all, the stream goes on as without ICE.
    pub(crate) without: bool,
    /// The far end took the stream out of the call.
    pub(crate) removed: bool,
    /// The role that we had in its ICE then, for when it comes back.
    pub(crate) role: Option<Role>,
    /// When media first came from where the far end's description has it, or from anywhere `without`
    /// ICE.
    pub(crate) described: Option<Instant>,
    /// Without ICE the far end is reached through the relay.
    pub(crate) through_relay: bool,
    /// Nothing goes to the far end, or comes from it, but through the relay.
    pub(crate) relay_only: bool,
    /// What came past the relay when nothing may.
    pub(crate) strays: Arc<AtomicU64>,
    pub(crate) standing: watch::Sender<Standing>,
    /// Where the far end's description has it.
    pub(crate) remote: SocketAddr,
    /// RTCP has the port of RTP.
    pub(crate) muxed: bool,
}

impl Path {
    /// The way of `component`, which without ICE leads to the described address: with ICE, there is
    /// none before it has found it. A stream that the far end has removed has none either.
    pub(crate) fn way(&self, component: u8) -> Option<Way> {
        if self.removed {
            return None;
        }
        let described = match component {
            1 => self.remote,
            _ => rtcp_address(self.remote, false),
        };
        let relayed = self.through_relay;
        match self.live() {
            Some(route) => route.to(component),
            None if relayed && !self.kept.reaches(component, described) => None,
            None => Some(Way {
                to: described,
                relayed,
            }),
        }
    }

    /// The start of ICE that says where the stream goes now.
    fn live(&self) -> Option<&Route> {
        let newest = self.route.as_ref()?;
        match &self.previous {
            _ if newest.pair().is_some() => Some(newest),
            Some(previous) => Some(previous),
            None => (!self.without).then_some(newest),
        }
    }

    pub(crate) fn reach(&self) -> Reach {
        let live = self.live();
        Reach {
            to: self.way(1).map(|way| way.to),
            ice: live.is_some(),
            given_up: live.is_some_and(|route| route.has_failed() || route.is_lost()),
        }
    }

    /// With ICE: whether `from` is the far end.
    pub(crate) fn knows(&self, from: SocketAddr) -> Option<bool> {
        self.live()?;
        let mut routes = self.route.iter().chain(&self.previous);
        Some(routes.any(|route| route.knows(from)))
    }

    fn socket(&self, component: u8) -> &MediaSocket {
        match component {
            1 => &self.rtp,
            _ => &self.rtcp,
        }
    }

    /// Take over what was kept until now. What the far end has sent meanwhile is given back, with
    /// its component.
    pub(crate) async fn begin(&mut self) -> Vec<(u8, Vec<u8>, SocketAddr)> {
        if let Some(keeper) = self.keeper.take() {
            self.kept = keeper.hand_over().await;
        }
        self.permit();
        match &self.route {
            Some(route) => {
                if !route.has_rtcp() {
                    self.kept.release(2);
                }
            }
            None if !self.through_relay => {
                self.kept.release(1);
                self.kept.release(2);
            }
            None => {}
        }
        self.keep().await;
        let mut media = Vec::new();
        for early in self.kept.take_early() {
            if self
                .admit(early.component, early.relayed, &early.datagram, early.from)
                .await
            {
                media.push((early.component, early.datagram, early.from));
            }
        }
        media
    }

    /// Let the far end's candidates through the relay.
    fn permit(&mut self) {
        for (component, far) in self.route.iter().flat_map(Route::far) {
            self.kept.permit(*component, *far);
        }
    }

    /// Send what keeps the relay and the routers' mappings.
    pub(crate) async fn keep(&mut self) {
        match self.live().map(|route| [1, 2].map(|c| route.to(c))) {
            Some(ways) => {
                for (component, way) in (1..).zip(ways) {
                    if let Some(way) = way.filter(|way| way.relayed) {
                        self.kept.bind(component, way.to);
                    }
                }
            }
            None if self.through_relay => {
                self.kept.bind(1, self.remote);
                if !self.muxed {
                    self.kept.bind(2, rtcp_address(self.remote, false));
                }
            }
            None => {}
        }
        while let Act::Send(component, to, datagram) = self.kept.poll(Instant::now()) {
            let _ = self.socket(component).send_to(&datagram, to).await;
        }
    }

    /// Go on with ICE, if there is any.
    pub(crate) async fn look_for_a_way(&mut self) {
        for route in self.route.iter_mut().chain(&mut self.previous) {
            while let Some((component, way, datagram)) = route.next() {
                let socket = match component {
                    _ if way.relayed => {
                        self.kept.send(component, way.to, &datagram);
                        continue;
                    }
                    1 => &self.rtp,
                    _ => &self.rtcp,
                };
                let _ = socket.send_to(&datagram, way.to).await;
            }
        }
        if self.route.is_some() {
            self.take_stock(Instant::now());
            self.keep().await;
        }
    }

    /// See what has become of ICE by `now`, and tell the call.
    fn take_stock(&mut self, now: Instant) {
        let Some(route) = &self.route else {
            // Its removal makes nothing better: that is told once it is back and has a way.
            let before = self.standing.borrow().health;
            let standing = Standing {
                removed: self.removed,
                health: if self.removed { before } else { Health::Fine },
                ..Standing::default()
            };
            if *self.standing.borrow() != standing {
                self.standing.send_replace(standing);
            }
            return;
        };
        let stream = self.stream;
        let pair = route.pair();
        if pair.is_some() || self.previous.as_ref().is_some_and(Route::is_lost) {
            self.previous = None;
        }
        if pair.is_some() || route.has_contact() {
            self.awaits_contact = false;
        }
        let since = |since: Instant| now.saturating_duration_since(since);
        if self.awaits_contact
            && (since(route.began) >= NO_CONTACT
                || self
                    .described
                    .is_some_and(|at| since(at) >= NO_CONTACT_BUT_MEDIA))
        {
            tracing::info!("the far end does no ICE: {stream} goes to {}", self.remote);
            (self.awaits_contact, self.without) = (false, true);
        }
        self.without &= pair.is_none();
        let live = self.live();
        let answered = live.and_then(Route::answered);
        let before = self.standing.borrow().clone();
        let health = match answered {
            Some(at) if since(at) < NO_ANSWER => Health::Fine,
            Some(_) => Health::Interrupted,
            None if self.without && self.described.is_some() => Health::Fine,
            None if since(route.began) >= NO_ANSWER => Health::Failed,
            None => before.health,
        };
        let stuck = live.and_then(|route| match route.is_lost() {
            true => before.stuck.or(Some(now)),
            false => route.has_failed().then_some(route.began),
        });
        if pair != before.pair
            && let Some(pair) = pair
        {
            tracing::info!("ICE chose {} to {} for {stream}", pair.local, pair.remote);
        }
        if stuck.is_some() && before.stuck.is_none() {
            tracing::warn!("ICE has no way to the far end: no {stream} goes out");
        }
        let standing = Standing {
            pair,
            health,
            stuck,
            chosen: route.chosen(),
            ice: live.is_some(),
            removed: false,
        };
        if standing != before {
            self.standing.send_replace(standing);
        }
    }

    /// Tell a far end that may have begun ICE again what was chosen.
    pub(crate) fn affirm(&mut self) {
        self.route.iter_mut().for_each(Route::affirm);
    }

    /// The next datagram that waits in the RTP socket now, though the runtime may not have seen it.
    pub(crate) fn next_waiting(&self, buf: &mut [u8]) -> Option<(usize, SocketAddr)> {
        self.waiting.read(buf)
    }

    /// Wait for what comes next. Nothing is lost when this is given up.
    pub(crate) async fn next(&mut self, rtp: &mut [u8], rtcp: &mut [u8]) -> Next {
        tokio::select! {
            Ok((n, from)) = self.rtp.recv_from(rtp) => Next::Datagram(1, n, from),
            Ok((n, from)) = self.rtcp.recv_from(rtcp) => Next::Datagram(2, n, from),
            Some(came) = self.kept.came.recv() => Next::Came(came),
        }
    }

    /// Take what came on the socket of `component`, from the relay or from anybody else. What is
    /// left for the stream, and who sent it.
    pub(crate) async fn arrived<'a>(
        &mut self,
        component: u8,
        datagram: &'a [u8],
        from: SocketAddr,
    ) -> Option<(&'a [u8], SocketAddr)> {
        let (data, from, relayed) = match self.kept.receive(component, from, datagram) {
            Received::Data { peer, data } => (data, peer, true),
            Received::Handled => {
                self.keep().await;
                return None;
            }
            Received::Other => (datagram, from, false),
        };
        let admitted = self.admit(component, relayed, data, from).await;
        admitted.then_some((data, from))
    }

    /// Take what came over the connection to a relay, as [`arrived`](Self::arrived) does.
    pub(crate) async fn came(&mut self, came: Came) -> Option<(u8, Vec<u8>, SocketAddr)> {
        let Some((component, from, data)) = self.kept.take(came) else {
            self.keep().await;
            return None;
        };
        let admitted = self.admit(component, true, &data, from).await;
        admitted.then_some((component, data, from))
    }

    /// Whether what `from` sent to `component`, through the relay when `relayed`, is for the stream:
    /// it is not when it is ICE's, or came a way that nothing may take.
    async fn admit(
        &mut self,
        component: u8,
        relayed: bool,
        datagram: &[u8],
        from: SocketAddr,
    ) -> bool {
        if self.relay_only && !relayed {
            self.strays.fetch_add(1, Ordering::Relaxed);
            return false;
        }
        // With one port for both, nothing of the call comes to the other.
        if component == 2 && self.muxed {
            return false;
        }
        if self.route.is_none() || !is_stun(datagram) {
            // A far end that does ICE has shown that before it sends any.
            if self.without || from == self.remote {
                self.described.get_or_insert_with(Instant::now);
            }
            return true;
        }
        let one = self.previous.is_none();
        for route in self.route.iter_mut().chain(&mut self.previous) {
            if one || route.is_for(datagram) {
                route.receive(component, relayed, from, datagram);
            }
        }
        self.look_for_a_way().await;
        false
    }

    /// Go on with what a re-INVITE says of the far end, or without a word of it, and what that means
    /// for ICE. What has come to new sockets of ours already is given back, as by
    /// [`begin`](Self::begin).
    pub(crate) async fn direct(
        &mut self,
        far: Option<FarEnd>,
        muxed: bool,
        turn: Option<Turn>,
    ) -> Vec<(u8, Vec<u8>, SocketAddr)> {
        self.role = self.route.as_ref().map(Route::role).or(self.role);
        let over = match &turn {
            Some(Turn::Over) => true,
            Some(Turn::Moved(moved)) => moved.over,
            _ => false,
        };
        if over || far.is_some_and(|new| !new.ice) {
            // Where only the relay led to the far end, it still does.
            self.through_relay |= self.way(1).is_some_and(|way| way.relayed);
            (self.route, self.previous, self.without) = (None, None, false);
        }
        self.removed = over || (self.removed && far.is_none());
        self.remote = far.map_or(self.remote, |new| new.remote);
        self.muxed = muxed;
        let moves = matches!(turn, Some(Turn::Moved(_)));
        let restart = match turn {
            Some(Turn::Again(restart)) => Some(*restart),
            Some(Turn::Moved(moved)) => {
                let Moved { media, theirs, .. } = *moved;
                let ours = media.take_over(self);
                ours.zip(theirs)
                    .map(|(ours, theirs)| Restart { ours, theirs })
            }
            _ => None,
        };
        if let Some(Restart { ours, theirs }) = restart
            && let Some(role) = self.role
        {
            match Route::new(&ours, role, &theirs, self.rtp.nat64().is_some()) {
                Ok(new) => {
                    let old = self.route.replace(new);
                    // One that has no pair yet is no better than the new one.
                    self.previous = old
                        .filter(|old| old.pair().is_some())
                        .or(self.previous.take());
                    self.permit();
                }
                Err(e) => tracing::warn!("no new start of ICE for {}: {e}", self.stream),
            }
        }
        let early = match moves {
            true => self.begin().await,
            false => Vec::new(),
        };
        self.affirm();
        self.take_stock(Instant::now());
        self.keep().await;
        early
    }

    /// Send a packet of RTP that `make` gives, once and for all, unless `gate` is closed. Whether it
    /// went out.
    pub(crate) async fn send_rtp(
        &mut self,
        gate: &SendGate,
        make: impl FnOnce() -> Option<Vec<u8>>,
    ) -> bool {
        let Some(way) = self.way(1) else {
            return false;
        };
        // Made and encrypted once: a packet that has to wait for the socket goes out as it is.
        let (mut make, mut made) = (Some(make), None);
        let mut next = (!way.relayed).then_some(way.to);
        while self.rtp.writable(next).await.is_ok() {
            // Nothing may wait inside the gate.
            let sent = gate.pass(|| {
                if let Some(make) = make.take() {
                    made = make().and_then(|packet| self.kept.frame(1, way, packet));
                }
                match &made {
                    Some(Out::Datagram(to, packet)) => {
                        next = Some(*to);
                        self.rtp.try_send_to(packet, *to)
                    }
                    Some(Out::Taken) => Ok(0),
                    None => Err(io::Error::other("no keys for the packet, or no way")),
                }
            });
            match sent {
                Some(Err(e)) if e.kind() == io::ErrorKind::WouldBlock => {}
                Some(Ok(_)) => return true,
                Some(Err(_)) | None => return false,
            }
        }
        false
    }

    /// Send a report, if there is a way for it.
    pub(crate) async fn send_rtcp(&mut self, report: Vec<u8>) {
        let component = if self.muxed { 1 } else { 2 };
        if let Some(way) = self.way(component) {
            self.send_by(component, way, report).await;
        }
    }

    /// Send a datagram of the DTLS handshake, which [`reach`](Self::reach) has allowed, to `to`.
    pub(crate) async fn send_dtls(&mut self, datagram: Vec<u8>, to: SocketAddr) {
        if let Some(way) = self.way(1) {
            let to = if self.route.is_some() { way.to } else { to };
            self.send_by(1, Way { to, ..way }, datagram).await;
        }
    }

    async fn send_by(&mut self, component: u8, way: Way, datagram: Vec<u8>) {
        if let Some(Out::Datagram(to, datagram)) = self.kept.frame(component, way, datagram) {
            let _ = self.socket(component).send_to(&datagram, to).await;
        }
    }

    /// The call is over: give the relay back.
    pub(crate) async fn leave(self) {
        self.kept.leave([self.rtp, self.rtcp]).await;
    }
}

/// How often a [`Link`]'s path looks after itself.
const LOOK: Duration = Duration::from_millis(20);
/// The most datagrams read at one look, so that a flood cannot keep the stream from sending.
const READS_PER_LOOK: usize = 64;
/// How many datagrams wait each way between a thread and its path: a few big pictures.
const QUEUE: usize = 512;

/// What a path gives to the thread of its stream.
pub(crate) enum Arrival {
    /// A datagram for this component, who sent it, and with ICE whether that is the far end.
    Datagram(u8, Vec<u8>, SocketAddr, Option<bool>),
    /// Everything that had come by now has been given: it is time to look at the handshake.
    Looked,
}

/// What the thread asks of the path, done in this order.
enum Order {
    Rtp(Vec<u8>),
    Rtcp(Vec<u8>),
    Dtls(Vec<u8>, SocketAddr),
    /// Go on with what a re-INVITE says, and then tell this mark, with what has been sent by then.
    Direct(
        Option<FarEnd>,
        bool,
        Option<Turn>,
        Mark,
        oneshot::Sender<Mark>,
    ),
    /// See [`Path::affirm`].
    Affirm,
}

/// The end of a [`Path`] that a stream with a thread of its own holds. A task of the runtime has the
/// path itself, so that ICE and the relay never wait for a picture. Dropped, it ends the path.
pub(crate) struct Link {
    pub(crate) arrivals: thread::Receiver<Arrival>,
    orders: mpsc::Sender<Order>,
    reach: watch::Receiver<Reach>,
    /// See [`Path::strays`].
    pub(crate) strays: Arc<AtomicU64>,
}

impl Link {
    /// Drive `path`. No RTP goes out once `gate` is closed or `stop` set; what does is counted in
    /// `sent`.
    pub(crate) fn new(
        path: Path,
        gate: SendGate,
        stop: Arc<AtomicBool>,
        sent: Arc<AtomicU64>,
    ) -> Link {
        let (to_thread, arrivals) = thread::sync_channel(QUEUE);
        let (orders, from_thread) = mpsc::channel(QUEUE);
        let (told, reach) = watch::channel(path.reach());
        let strays = path.strays.clone();
        let driven = Driven {
            path,
            gate,
            stop,
            sent,
            to_thread,
            orders: from_thread,
            told,
        };
        tokio::spawn(driven.run());
        Link {
            arrivals,
            orders,
            reach,
            strays,
        }
    }

    pub(crate) fn reach(&self) -> Reach {
        *self.reach.borrow()
    }

    // As with a socket, what there is no room for is lost.

    pub(crate) fn send_rtp(&self, packet: Vec<u8>) {
        let _ = self.orders.try_send(Order::Rtp(packet));
    }

    pub(crate) fn send_rtcp(&self, report: Vec<u8>) {
        let _ = self.orders.try_send(Order::Rtcp(report));
    }

    pub(crate) fn send_dtls(&self, datagram: Vec<u8>, to: SocketAddr) {
        let _ = self.orders.try_send(Order::Dtls(datagram, to));
    }

    /// Go on with what a re-INVITE says, once all that was sent before is out; `applied` then hears
    /// `mark`, with the number of packets sent.
    pub(crate) fn direct(
        &self,
        far: Option<FarEnd>,
        muxed: bool,
        turn: Option<Turn>,
        mark: Mark,
        applied: oneshot::Sender<Mark>,
    ) {
        let order = Order::Direct(far, muxed, turn, mark, applied);
        let _ = self.orders.blocking_send(order);
    }

    pub(crate) fn affirm(&self) {
        let _ = self.orders.try_send(Order::Affirm);
    }
}

/// What the task of a [`Link`] has.
struct Driven {
    path: Path,
    gate: SendGate,
    stop: Arc<AtomicBool>,
    sent: Arc<AtomicU64>,
    to_thread: thread::SyncSender<Arrival>,
    orders: mpsc::Receiver<Order>,
    told: watch::Sender<Reach>,
}

impl Driven {
    async fn run(mut self) {
        let mut tick = tokio::time::interval(LOOK);
        // Looks that were missed are not made up for: each stands for a while of silence.
        tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let (mut rtp, mut rtcp) = ([0u8; 2048], [0u8; 2048]);
        for (component, datagram, from) in self.path.begin().await {
            self.give(component, datagram, from);
        }
        loop {
            self.tell();
            tokio::select! {
                order = self.orders.recv() => match order {
                    Some(order) => self.obey(order).await,
                    None => break,
                },
                _ = tick.tick() => self.look(&mut rtp).await,
                next = self.path.next(&mut rtp, &mut rtcp) => match next {
                    Next::Datagram(1, n, from) => self.arrived(1, &rtp[..n], from).await,
                    Next::Datagram(component, n, from) => {
                        self.arrived(component, &rtcp[..n], from).await;
                    }
                    Next::Came(came) => self.came(came).await,
                },
            }
        }
        self.path.leave().await;
    }

    /// Tell the thread where its stream can go now.
    fn tell(&self) {
        let reach = self.path.reach();
        self.told.send_if_modified(|told| {
            let new = *told != reach;
            *told = reach;
            new
        });
    }

    fn give(&self, component: u8, datagram: Vec<u8>, from: SocketAddr) {
        let known = self.path.knows(from);
        let arrival = Arrival::Datagram(component, datagram, from, known);
        let _ = self.to_thread.try_send(arrival);
    }

    async fn arrived(&mut self, component: u8, datagram: &[u8], from: SocketAddr) {
        if let Some((data, from)) = self.path.arrived(component, datagram, from).await {
            self.give(component, data.to_vec(), from);
        }
    }

    async fn came(&mut self, came: Came) {
        if let Some((component, data, from)) = self.path.came(came).await {
            self.give(component, data, from);
        }
    }

    async fn look(&mut self, buf: &mut [u8]) {
        for _ in 0..READS_PER_LOOK {
            let Some((n, from)) = self.path.next_waiting(buf) else {
                break;
            };
            self.arrived(1, &buf[..n], from).await;
        }
        for _ in 0..READS_PER_LOOK {
            let Ok(came) = self.path.kept.came.try_recv() else {
                break;
            };
            self.came(came).await;
        }
        self.path.look_for_a_way().await;
        self.path.keep().await;
        self.tell();
        let _ = self.to_thread.try_send(Arrival::Looked);
    }

    async fn obey(&mut self, order: Order) {
        match order {
            Order::Rtp(_) if self.stop.load(Ordering::Acquire) => {}
            Order::Rtp(packet) => {
                if self.path.send_rtp(&self.gate, || Some(packet)).await {
                    self.sent.fetch_add(1, Ordering::AcqRel);
                }
            }
            Order::Rtcp(report) => self.path.send_rtcp(report).await,
            Order::Dtls(datagram, to) => self.path.send_dtls(datagram, to).await,
            Order::Affirm => self.path.affirm(),
            Order::Direct(far, muxed, turn, mark, applied) => {
                for (component, datagram, from) in self.path.direct(far, muxed, turn).await {
                    self.give(component, datagram, from);
                }
                let sent = self.sent.load(Ordering::Acquire);
                let _ = applied.send(Mark { sent, ..mark });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::MediaSession;
    use tokio::net::UdpSocket;

    /// A re-INVITE is told how many packets had gone out before it, and a closed gate or a stopped
    /// stream lets none out.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn only_what_went_out_is_counted() {
        let session = MediaSession::bind("127.0.0.1".parse().unwrap()).await;
        let far = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let to = FarEnd {
            remote: far.local_addr().unwrap(),
            rtcp_mux: true,
            ice: false,
        };
        let (path, _standing) = session.unwrap().into_path("video", to, None);
        let (gate, stop) = (SendGate::default(), Arc::new(AtomicBool::new(false)));
        let link = Link::new(path, gate.clone(), stop.clone(), Arc::default());
        let sent = async || {
            let (applied, mark) = oneshot::channel();
            tokio::task::block_in_place(|| link.direct(None, true, None, Mark::default(), applied));
            mark.await.unwrap().sent
        };
        for n in 0..3 {
            link.send_rtp(vec![0x80, n]);
        }
        assert_eq!(sent().await, 3);
        stop.store(true, Ordering::Release);
        link.send_rtp(vec![0x80, 3]);
        assert_eq!(sent().await, 3);
        stop.store(false, Ordering::Release);
        gate.close();
        link.send_rtp(vec![0x80, 4]);
        assert_eq!(sent().await, 3);
        link.send_rtcp(vec![0x80, 200]);
        let mut buf = [0u8; 8];
        for expected in [0, 1, 2, 200] {
            let (n, _) = far.recv_from(&mut buf).await.unwrap();
            assert_eq!(buf[..n], [0x80, expected]);
        }
    }
}
