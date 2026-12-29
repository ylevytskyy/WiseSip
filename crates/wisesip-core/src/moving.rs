//! A call that goes on when its phone does, from another network. The connection that SIP takes has
//! been replaced by then; the call finds itself new sockets, asks the servers what they are seen as,
//! and has [`Reoffers`] tell the far end in a re-INVITE. The streams change over with its answer.

use crate::client::{Client, FarPlace};
use crate::driver::Driver;
use crate::follow::Connection;
use crate::gather::together;
use crate::hold::{Reoffers, Stays};
use crate::ice::{Ice, name, name_video};
use crate::line::Patience;
use crate::media::{MediaHandle, MediaSession};
use crate::path::Standing;
use crate::video::VideoHandle;
use std::{
    future::{Future, pending},
    io,
    net::{IpAddr, SocketAddr},
    pin::Pin,
    time::Duration,
};
use tokio::sync::watch;
use wisesip_ice::Role;
use wisesip_sdp::{LocalAudio, LocalVideo};
use wisesip_sip::{Uri, call::Call};

/// How long after a search for new sockets that failed the next one begins.
const AGAIN: Duration = Duration::from_secs(1);

/// Where a call can go on: sockets of each stream, and how a description names them.
pub(crate) struct NewPlace {
    pub(crate) audio: (MediaSession, LocalAudio),
    pub(crate) video: Option<(MediaSession, LocalVideo)>,
}

/// What a call hears of its phone's connection.
pub(crate) enum News {
    /// It is gone, and another may come.
    Lost,
    /// Another one took its place, on which the server is at `now`; `before` it was there.
    Moved {
        now: SocketAddr,
        before: Option<SocketAddr>,
    },
    /// The streams can go on there.
    Found(Box<NewPlace>),
}

type Finding<'a> = Pin<Box<dyn Future<Output = NewPlace> + Send + 'a>>;

/// What tells a call that its phone is in another network.
pub(crate) struct Moves<'a> {
    /// `None` for a phone that never goes to another network.
    connection: Option<watch::Receiver<Connection>>,
    told: Connection,
    /// Where the server was before the next move.
    server: Option<SocketAddr>,
    finding: Option<Finding<'a>>,
}

impl Moves<'_> {
    pub(crate) fn new(driver: &Driver) -> Self {
        let mut connection = driver.follows().then(|| driver.connection());
        let told = connection.as_mut().map(|now| *now.borrow_and_update());
        let registrar = driver.registrar();
        let server = *registrar.lock().unwrap_or_else(|e| e.into_inner());
        Moves {
            connection,
            told: told.unwrap_or_default(),
            server,
            finding: None,
        }
    }

    /// The call that new sockets are looked for is over.
    pub(crate) fn call_over(&mut self) {
        self.finding = None;
    }

    /// The next news. Nothing is lost when this is dropped before.
    pub(crate) async fn next(&mut self) -> News {
        loop {
            tokio::select! {
                // A place that was found before the last move is none.
                biased;
                now = changed(&mut self.connection) => {
                    let before = std::mem::replace(&mut self.told, now);
                    let moved = now.moves != before.moves;
                    if now.lost && (moved || !before.lost) {
                        self.finding = None;
                        return News::Lost;
                    }
                    if let Some(server) = now.server.filter(|_| moved) {
                        self.finding = None;
                        let before = self.server.replace(server);
                        return News::Moved { now: server, before };
                    }
                }
                place = found(&mut self.finding) => {
                    self.finding = None;
                    return News::Found(Box::new(place));
                }
            }
        }
    }
}

async fn changed(connection: &mut Option<watch::Receiver<Connection>>) -> Connection {
    if let Some(connection) = connection
        && connection.changed().await.is_ok()
    {
        return *connection.borrow_and_update();
    }
    pending().await
}

async fn found(finding: &mut Option<Finding<'_>>) -> NewPlace {
    match finding {
        Some(finding) => finding.await,
        None => pending().await,
    }
}

/// Ready when no stream looks for a way any more: a far end may not take a new start of ICE before.
async fn checks_over(streams: Vec<watch::Receiver<Standing>>) {
    for mut stream in streams {
        // One that has ended looks for nothing.
        let _ = stream.wait_for(|now| !now.is_looking()).await;
    }
}

impl Client {
    /// Act on `news` of a call of `user` with `peer`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn move_call<'a>(
        &'a self,
        news: News,
        moves: &mut Moves<'a>,
        user: &str,
        call: &mut Call,
        peer: &mut SocketAddr,
        reoffers: &mut Reoffers,
        media: &MediaHandle,
        video: Option<&VideoHandle>,
    ) {
        match news {
            News::Lost => reoffers.lost(media, video),
            News::Moved {
                now: server,
                before,
            } => {
                // A far end that we talk to without the server is where it was.
                if self.driver.is_reliable() || Some(*peer) == before {
                    *peer = server;
                }
                let contact = self.driver.contact_addr(*peer);
                let parameters = self.contact_parameters();
                call.moved(Uri::new(format!("sip:{user}@{contact}{parameters}")));
                let streams = [Some(&media.standing), video.map(|video| &video.standing)];
                let checks = checks_over(streams.into_iter().flatten().cloned().collect());
                let stays = reoffers.arrived(media, video);
                moves.finding = Some(Box::pin(async move {
                    checks.await;
                    self.find_place(contact.ip(), stays).await
                }));
            }
            News::Found(place) => reoffers.go_to(*place),
        }
    }

    /// New sockets for the streams of a call, on a phone that is at `ours`. As long as it takes: a
    /// call that hears nothing ends by its own limit.
    async fn find_place(&self, ours: IpAddr, stays: Stays) -> NewPlace {
        loop {
            match self.try_place(ours, &stays).await {
                Ok(place) => return place,
                Err(e) => tracing::warn!("a call cannot go on from the new network yet: {e}"),
            }
            tokio::time::sleep(AGAIN).await;
        }
    }

    async fn try_place(&self, ours: IpAddr, stays: &Stays) -> io::Result<NewPlace> {
        let no_relay = || io::Error::other("there is no relay");
        let relay_only = self.ice == Ice::RelayOnly;
        let mut media = self.bind_media(ours).await?;
        let mut local = LocalAudio {
            address: ours,
            port: media.local_port(),
            ice: self.describe_ice(&media, ours)?,
            ..stays.audio.clone()
        };
        let mut video = None;
        if let Some(before) = &stays.video {
            let media = self.bind_media(ours).await?;
            let local = LocalVideo {
                port: media.local_port(),
                ice: self.describe_ice(&media, ours)?,
                ..before.clone()
            };
            video = Some((media, local));
        }
        // A far end with ICE says in its answer where it is now.
        let [far, video_far] = stays
            .far
            .map(|at| at.map(|remote| FarPlace { remote, ice: None }));
        let gathering = together(
            self.gather(&media, Patience::AUDIO, far),
            video
                .as_ref()
                .and_then(|(media, _)| self.gather(media, Patience::VIDEO, video_far)),
        );
        if let Some(gathering) = gathering {
            let found = gathering.await;
            if let Some(found) = found.audio {
                if !name(&mut local, &found, self.ice) {
                    return Err(no_relay());
                }
                media = media.keeping(found.keeper, relay_only);
            }
            if let Some((found, (media, mut local))) = found.video.zip(video.take()) {
                if !name_video(&mut local, &found, self.ice) {
                    return Err(no_relay());
                }
                video = Some((media.keeping(found.keeper, relay_only), local));
            }
        }
        // The role is the one that the stream has.
        let with_ice = |media: MediaSession, ice| media.with_ice(ice, Role::Controlling);
        Ok(NewPlace {
            audio: (with_ice(media, local.ice.clone()), local),
            video: video.map(|(media, local)| (with_ice(media, local.ice.clone()), local)),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::driver::Driver;
    use crate::follow::Wire;
    use crate::transport::UdpTransport;

    #[tokio::test]
    async fn the_server_is_known_from_moves_without_a_call_and_a_search_ends_with_its_call() {
        let wire = || async {
            UdpTransport::bind("127.0.0.1:0".parse().unwrap())
                .await
                .unwrap()
        };
        let driver = Driver::start(wire().await);
        driver.may_follow();
        let mut moves = Moves::new(&driver);
        let at = |port| SocketAddr::from(([127, 0, 0, 1], port));
        for (server, known) in [(at(1), None), (at(2), Some(at(1)))] {
            driver.replace(Wire::Udp(wire().await), server).await;
            let News::Moved { now, before } = moves.next().await else {
                panic!("not a move");
            };
            assert_eq!((now, before), (server, known));
        }

        let searching = std::sync::Arc::new(());
        let held = searching.clone();
        moves.finding = Some(Box::pin(async move {
            let _held = held;
            pending().await
        }));
        moves.call_over();
        assert_eq!(std::sync::Arc::strong_count(&searching), 1);
    }
}
