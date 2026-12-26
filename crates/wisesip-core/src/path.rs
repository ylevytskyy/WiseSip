//! The way that the datagrams of one stream take: its two sockets, ICE if both ends have it, and
//! the relay if there is one. Audio and video have one each, and do with what comes what they like.

use crate::gate::SendGate;
use crate::gather::{Act, Keeper, Kept, Out, Way};
use crate::ice::{IcePair, Route, is_stun};
use crate::line::Came;
use crate::media::{FarEnd, Mark, rtcp_address};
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
    net::UdpSocket,
    sync::{mpsc, oneshot, watch},
    time::MissedTickBehavior,
};
use wisesip_ice::Received;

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
    pub(crate) rtp: Arc<UdpSocket>,
    /// The socket of `rtp` once more, to read what is there now. The runtime only knows what was
    /// there when it looked last, and that is long ago when this process stood still since.
    pub(crate) waiting: std::net::UdpSocket,
    pub(crate) rtcp: Arc<UdpSocket>,
    /// Has kept the relay, and the routers' mappings, until [`begin`](Self::begin).
    pub(crate) keeper: Option<Keeper>,
    pub(crate) kept: Kept,
    /// With ICE: it says where the far end is, and `remote` does not.
    pub(crate) route: Option<Route>,
    /// Without ICE the far end is reached through the relay.
    pub(crate) through_relay: bool,
    /// Nothing goes to the far end, or comes from it, but through the relay.
    pub(crate) relay_only: bool,
    /// What came past the relay when nothing may.
    pub(crate) strays: Arc<AtomicU64>,
    /// ICE has given up, unless the far end begins again.
    pub(crate) no_way: bool,
    pub(crate) paired: watch::Sender<Option<IcePair>>,
    /// Where the far end's description has it.
    pub(crate) remote: SocketAddr,
    /// RTCP has the port of RTP.
    pub(crate) muxed: bool,
}

impl Path {
    /// The way of `component`, which without ICE leads to the described address: with ICE, there is
    /// none before it has found it.
    pub(crate) fn way(&self, component: u8) -> Option<Way> {
        let described = match component {
            1 => self.remote,
            _ => rtcp_address(self.remote, false),
        };
        let relayed = self.through_relay;
        match &self.route {
            Some(route) => route.to(component),
            None if relayed && !self.kept.reaches(component, described) => None,
            None => Some(Way {
                to: described,
                relayed,
            }),
        }
    }

    pub(crate) fn reach(&self) -> Reach {
        Reach {
            to: self.way(1).map(|way| way.to),
            ice: self.route.is_some(),
            given_up: self.no_way,
        }
    }

    /// With ICE: whether `from` is the far end.
    pub(crate) fn knows(&self, from: SocketAddr) -> Option<bool> {
        self.route.as_ref().map(|route| route.knows(from))
    }

    fn socket(&self, component: u8) -> &UdpSocket {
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
        match &self.route {
            Some(route) => {
                for (component, far) in route.far() {
                    self.kept.permit(*component, *far);
                }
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

    /// Send what keeps the relay and the routers' mappings.
    pub(crate) async fn keep(&mut self) {
        match &self.route {
            Some(route) => {
                for component in [1, 2] {
                    if let Some(way) = route.to(component).filter(|way| way.relayed) {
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
        let Some(route) = &mut self.route else {
            return;
        };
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
        let pair = route.pair();
        let new = self.paired.send_if_modified(|told| {
            let new = pair != *told;
            *told = pair;
            new
        });
        let stream = self.stream;
        if new && let Some(pair) = pair {
            tracing::info!("ICE chose {} to {} for {stream}", pair.local, pair.remote);
        }
        let failed = route.has_failed();
        if failed && !self.no_way {
            tracing::warn!("ICE found no way to the far end: no {stream} goes out");
        }
        self.no_way = failed;
        self.keep().await;
    }

    /// The next datagram that waits in the RTP socket now, though the runtime may not have seen it.
    pub(crate) fn next_waiting(&self, buf: &mut [u8]) -> Option<(usize, SocketAddr)> {
        self.waiting.recv_from(buf).ok()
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
        match &mut self.route {
            Some(route) if is_stun(datagram) => route.receive(component, relayed, from, datagram),
            _ => return true,
        }
        self.look_for_a_way().await;
        false
    }

    /// Go on with what a re-INVITE says of the far end, or without a word of it.
    pub(crate) async fn direct(&mut self, far: Option<FarEnd>, muxed: bool) {
        if Change::of(self.route.is_some(), self.remote, far).ended {
            // Where only the relay led to the far end, it still does.
            self.through_relay |= self.way(1).is_some_and(|way| way.relayed);
            self.route = None;
            self.no_way = false;
        }
        self.remote = far.map_or(self.remote, |new| new.remote);
        self.muxed = muxed;
        self.keep().await;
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
        while self.rtp.writable().await.is_ok() {
            // Nothing may wait inside the gate.
            let sent = gate.pass(|| {
                if let Some(make) = make.take() {
                    made = make().and_then(|packet| self.kept.frame(1, way, packet));
                }
                match &made {
                    Some(Out::Datagram(to, packet)) => self.rtp.try_send_to(packet, *to),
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
    Direct(Option<FarEnd>, bool, Mark, oneshot::Sender<Mark>),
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
        mark: Mark,
        applied: oneshot::Sender<Mark>,
    ) {
        let order = Order::Direct(far, muxed, mark, applied);
        let _ = self.orders.blocking_send(order);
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
            Order::Direct(far, muxed, mark, applied) => {
                self.path.direct(far, muxed).await;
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
        let (path, _pair) = session.unwrap().into_path("video", to, None);
        let (gate, stop) = (SendGate::default(), Arc::new(AtomicBool::new(false)));
        let link = Link::new(path, gate.clone(), stop.clone(), Arc::default());
        let sent = async || {
            let (applied, mark) = oneshot::channel();
            tokio::task::block_in_place(|| link.direct(None, true, Mark::default(), applied));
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
