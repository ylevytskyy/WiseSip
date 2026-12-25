//! The video of one call: two UDP sockets of their own (RTP and RTCP, never the audio's), and a
//! thread that runs the sans-IO [`VideoStream`] on them. Encoding and decoding take whole
//! milliseconds, so they run on that thread, away from the audio tick and the SIP timers.

use crate::client::Ids;
use crate::gate::SendGate;
use crate::live::{VideoFeed, VideoIo};
use crate::media::{
    FarEnd, Heard, KeysFailed, Mark, MediaSession, SourceLock, first_sequence, rtcp_address,
};
use crate::srtp::{Arrived, Protection, Srtp, SrtpProvider, StreamKeys};
use std::{
    io,
    net::{IpAddr, SocketAddr},
    str::FromStr,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};
use tokio::sync::{oneshot, watch};
use wisesip_sdp::{Direction, VideoNegotiated};
use wisesip_video::{Camera, VideoStats, VideoStream, VideoStreamConfig};

/// The environment variable that names a file to which a call writes the video it receives, as
/// an Annex B stream.
pub const DUMP_ENV: &str = "WISESIP_VIDEO_DUMP";

/// The file of the capture named by [`DUMP_ENV`], buffered (the stream flushes once per picture). A path
/// that cannot be created is a warning on stderr and no capture: a test aid never ends the call.
fn open_capture(path: &std::path::Path) -> Option<Box<dyn io::Write + Send>> {
    match std::fs::File::create(path) {
        Ok(file) => Some(Box::new(io::BufWriter::new(file))),
        Err(e) => {
            eprintln!(
                "warning: {DUMP_ENV} {}: {e}; the call goes on without a capture",
                path.display()
            );
            None
        }
    }
}

/// How long the video thread rests when it found nothing to do. Short against the 15 fps
/// picture interval and the 20 ms RTCP poll.
const IDLE: Duration = Duration::from_millis(1);

/// How often the DTLS handshake is looked at: that is when what was lost is sent again.
const HANDSHAKE_STEP: Duration = Duration::from_millis(20);

/// The most datagrams read from one socket in one pass of the loop, so that a flood on a port
/// cannot keep the thread from sending, from its reports, or from stopping.
const READS_PER_PASS: usize = 32;

/// Where the video we send comes from, as given on the command line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VideoSource {
    /// No video: the call is audio only.
    #[default]
    None,
    /// The synthetic camera: picture n carries counter n.
    Camera,
}

impl FromStr for VideoSource {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "none" => Ok(VideoSource::None),
            "camera" => Ok(VideoSource::Camera),
            _ => Err(format!("video source {s:?}: expected none or camera")),
        }
    }
}

/// The video settings of a call, as given on the command line.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VideoOptions {
    pub source: VideoSource,
    /// A keyframe every this many pictures.
    pub keyframe_interval: u32,
    /// Loss simulation at the receiver: percent of packets dropped, the seed of the generator,
    /// and the window of received stream time, in seconds, in which they may be dropped.
    pub loss_percent: f64,
    pub loss_seed: u64,
    pub loss_from_secs: f64,
    pub loss_until_secs: f64,
}

impl Default for VideoOptions {
    /// No video; the call settings of [`VideoStreamConfig::new`] otherwise.
    fn default() -> Self {
        let cfg = VideoStreamConfig::new(0, 0, "");
        VideoOptions {
            source: VideoSource::None,
            keyframe_interval: cfg.keyframe_interval,
            loss_percent: cfg.loss_percent,
            loss_seed: cfg.loss_seed,
            loss_from_secs: cfg.loss_from_secs,
            loss_until_secs: cfg.loss_until_secs,
        }
    }
}

impl VideoOptions {
    /// True when the call offers or accepts video.
    pub fn enabled(&self) -> bool {
        self.source != VideoSource::None
    }

    /// The stream's configuration: the call settings with these options on top.
    pub fn stream_config(
        &self,
        payload_type: u8,
        ssrc: u32,
        cname: impl Into<String>,
    ) -> VideoStreamConfig {
        VideoStreamConfig {
            keyframe_interval: self.keyframe_interval,
            loss_percent: self.loss_percent,
            loss_seed: self.loss_seed,
            loss_from_secs: self.loss_from_secs,
            loss_until_secs: self.loss_until_secs,
            ..VideoStreamConfig::new(payload_type, ssrc, cname)
        }
    }
}

/// What a video stream did in a call, and the configuration it ran with.
#[derive(Debug, Clone, PartialEq)]
pub struct VideoReport {
    pub stats: VideoStats,
    pub config: VideoStreamConfig,
    /// Datagrams dropped on the two sockets for coming from another address than the locked one.
    pub foreign: u64,
}

impl VideoReport {
    /// The `video_*` fields of the end-of-call line, each `name=value`, separated by spaces. A
    /// statistic that is absent prints `none`.
    pub fn fields(&self) -> String {
        let s = &self.stats;
        let some = |value: Option<u64>| value.map_or_else(|| "none".to_string(), |v| v.to_string());
        [
            ("rtp_sent", s.rtp_sent.to_string()),
            ("rtp_received", s.rtp_received.to_string()),
            ("bytes_sent", s.bytes_sent.to_string()),
            ("frames_encoded", s.frames_encoded.to_string()),
            ("keyframes_sent", s.keyframes_sent.to_string()),
            ("frames_decoded", s.frames_decoded.to_string()),
            ("counter_first", some(s.counter_first.map(u64::from))),
            ("counter_last", some(s.counter_last.map(u64::from))),
            ("counter_missing", s.counter_missing.to_string()),
            (
                "counter_missing_settled",
                s.counter_missing_settled.to_string(),
            ),
            ("pli_sent", s.pli_sent.to_string()),
            ("pli_after_drop", s.pli_after_drop.to_string()),
            ("pli_received", s.pli_received.to_string()),
            ("fir_received", s.fir_received.to_string()),
            ("loss_dropped", s.loss_dropped.to_string()),
            ("loss_window", s.loss_window.to_string()),
            ("recovery_ms", some(s.recovery_ms)),
        ]
        .iter()
        .map(|(name, value)| format!("video_{name}={value}"))
        .collect::<Vec<_>>()
        .join(" ")
    }
}

/// The sockets of one call's video, bound before the offer or answer names their port.
#[derive(Debug)]
pub struct VideoSession {
    media: MediaSession,
}

impl VideoSession {
    /// Bind an even port for RTP and the next one for RTCP on `local`.
    pub async fn bind(local: IpAddr) -> io::Result<VideoSession> {
        Ok(VideoSession {
            media: MediaSession::bind(local).await?,
        })
    }

    /// Encrypt the stream with `provider` when keys are agreed for it.
    pub fn with_srtp(self, provider: Arc<dyn SrtpProvider>) -> VideoSession {
        VideoSession {
            media: self.media.with_srtp(provider),
        }
    }

    pub(crate) fn with_plugins(self, plugins: Srtp) -> VideoSession {
        VideoSession {
            media: self.media.with_plugins(plugins),
        }
    }

    /// The RTP port, for the session description.
    pub fn local_port(&self) -> u16 {
        self.media.local_port()
    }

    /// Start the stream as agreed in `negotiated`, with `source` as the camera, until the
    /// handle is stopped.
    pub fn start(
        self,
        negotiated: &VideoNegotiated,
        source: VideoSource,
        options: &VideoOptions,
        cname: String,
    ) -> io::Result<VideoHandle> {
        self.start_with(negotiated, source, options, cname, VideoIo::default())
    }

    /// [`start_with`](VideoSession::start_with) of the video of a call: no picture that the feed
    /// was given before this is sent, and nothing at all once `gate`, which the call's streams
    /// share, is closed.
    pub(crate) fn start_in_call(
        self,
        negotiated: &VideoNegotiated,
        source: VideoSource,
        options: &VideoOptions,
        cname: String,
        io: VideoIo,
        gate: SendGate,
    ) -> io::Result<VideoHandle> {
        if let Some(feed) = &io.feed {
            feed.begin();
        }
        self.start_through(negotiated, source, options, cname, io, gate)
    }

    /// [`start`](VideoSession::start) with live ends: with a feed in `io`, the thread sends the
    /// feed's newest picture, at the stream's rate and only when a new one has arrived, instead
    /// of the synthetic one; with a tap, every picture received is handed to it, on the thread.
    pub fn start_with(
        self,
        negotiated: &VideoNegotiated,
        source: VideoSource,
        options: &VideoOptions,
        cname: String,
        io: VideoIo,
    ) -> io::Result<VideoHandle> {
        let gate = SendGate::default();
        self.start_through(negotiated, source, options, cname, io, gate)
    }

    fn start_through(
        self,
        negotiated: &VideoNegotiated,
        source: VideoSource,
        options: &VideoOptions,
        cname: String,
        io: VideoIo,
        gate: SendGate,
    ) -> io::Result<VideoHandle> {
        let ids = Ids::new();
        let random = || u64::from_str_radix(&ids.next(), 16).unwrap_or(1);
        let mut config = options.stream_config(negotiated.payload_type, random() as u32, cname);
        config.first_sequence = first_sequence(random());
        config.first_timestamp = random() as u32;
        let mut stream = VideoStream::new(config, Instant::now()).map_err(io::Error::other)?;
        // A capture for tests: the pictures received, as Annex B, in the file this names.
        if let Some(path) = std::env::var_os(DUMP_ENV)
            && let Some(capture) = open_capture(path.as_ref())
        {
            stream.dump_received(capture);
        }
        if let Some(tap) = io.tap {
            stream.on_picture(Box::new(move |frame| tap(frame)));
        }
        let protection = self.media.protection(
            negotiated.crypto.as_ref(),
            FarEnd {
                remote: negotiated.remote,
                rtcp_mux: negotiated.rtcp_mux,
                ice: false,
            },
        );
        let (rtp, rtcp) = self.media.into_std()?;
        let stop = Arc::new(AtomicBool::new(false));
        let heard = Heard::new();
        let sent = Arc::new(AtomicU64::new(0));
        let (commands, command_rx) = mpsc::channel();
        let (failed, keys_failed) = watch::channel(false);
        let can_send = source == VideoSource::Camera || io.feed.is_some();
        let sending = can_send
            && matches!(
                negotiated.direction,
                Direction::SendRecv | Direction::SendOnly
            );
        let run = Run {
            heard: heard.clone(),
            sent: sent.clone(),
            gate,
            commands: command_rx,
            rtp,
            rtcp,
            protection,
            stream,
            rtp_lock: SourceLock::default(),
            rtcp_lock: SourceLock::default(),
            remote: negotiated.remote,
            can_send,
            feed: io.feed,
            feed_off: false,
            sending,
            flowing: sending,
            failed,
            stop: stop.clone(),
        };
        let thread = std::thread::Builder::new()
            .name("wisesip-video".into())
            .spawn(move || run.run())?;
        Ok(VideoHandle {
            stop,
            heard,
            sent,
            commands,
            keys_failed: KeysFailed(keys_failed),
            thread: Some(thread),
        })
    }
}

/// A running video stream.
#[derive(Debug)]
pub struct VideoHandle {
    stop: Arc<AtomicBool>,
    heard: Heard,
    /// RTP packets handed to the socket, counted by the thread after each send.
    sent: Arc<AtomicU64>,
    commands: mpsc::Sender<VideoCommand>,
    pub(crate) keys_failed: KeysFailed,
    thread: Option<JoinHandle<Box<VideoReport>>>,
}

/// What the call asks of the video thread while it runs.
#[derive(Debug)]
enum VideoCommand {
    /// Send, or stop sending, pictures from now on, to `far` if given. Answered with the
    /// counters at the moment the change took effect.
    Direct {
        sending: bool,
        far: Option<FarEnd>,
        /// The keys of an encrypted stream, changed or not.
        keys: Option<StreamKeys>,
        /// The call is encrypted, whether or not this stream has keys.
        encrypted: bool,
        applied: oneshot::Sender<Mark>,
    },
    /// Our hold goes out, or was refused.
    Holding(bool),
    /// The far end has our answer to its re-INVITE.
    Acknowledged,
    /// Answer with the stream's counters as they are now.
    Snapshot(oneshot::Sender<VideoStats>),
}

impl VideoHandle {
    /// When the latest RTP or RTCP datagram arrived, `None` if none has.
    pub(crate) fn last_heard(&self) -> Option<Instant> {
        self.heard.last()
    }

    /// RTP packets the thread has handed to the socket so far.
    pub(crate) fn rtp_sent(&self) -> u64 {
        self.sent.load(Ordering::Acquire)
    }

    /// Have the thread send, or stop sending, from now on, to `far` if given and with `keys`
    /// if the stream is encrypted. In a call that is `encrypted`, a stream without keys takes
    /// nothing plain any more. Returns when the change has taken effect: a thread told to stop
    /// has sent its last packet by then. A stream that has no camera never sends. `None` when
    /// the thread is gone.
    pub(crate) async fn direct(
        &self,
        sending: bool,
        far: Option<FarEnd>,
        keys: Option<StreamKeys>,
        encrypted: bool,
    ) -> Option<Mark> {
        let (applied, done) = oneshot::channel();
        self.commands
            .send(VideoCommand::Direct {
                sending,
                far,
                keys,
                encrypted,
                applied,
            })
            .ok()?;
        done.await.ok()
    }

    /// Our hold goes out, or was refused: see [`Protection::holding`].
    pub(crate) fn holding(&self, held: bool) {
        let _ = self.commands.send(VideoCommand::Holding(held));
    }

    /// The far end has our answer to its re-INVITE: see [`Protection::acknowledged`].
    pub(crate) fn acknowledged(&self) {
        let _ = self.commands.send(VideoCommand::Acknowledged);
    }

    /// The stream's counters now. `None` when the thread is gone.
    pub(crate) async fn snapshot(&self) -> Option<VideoStats> {
        let (reply, done) = oneshot::channel();
        self.commands.send(VideoCommand::Snapshot(reply)).ok()?;
        done.await.ok()
    }

    /// Stop the video and return the stream's counters and configuration.
    pub async fn stop(mut self) -> Option<Box<VideoReport>> {
        self.stop.store(true, Ordering::Release);
        let thread = self.thread.take()?;
        tokio::task::spawn_blocking(move || thread.join())
            .await
            .ok()?
            .ok()
    }
}

impl Drop for VideoHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

struct Run {
    heard: Heard,
    sent: Arc<AtomicU64>,
    gate: SendGate,
    commands: mpsc::Receiver<VideoCommand>,
    rtp: std::net::UdpSocket,
    rtcp: std::net::UdpSocket,
    protection: Protection,
    stream: VideoStream,
    rtp_lock: SourceLock,
    rtcp_lock: SourceLock,
    remote: SocketAddr,
    /// Whether there is a camera to send from.
    can_send: bool,
    /// The live camera, if there is one: the synthetic one is not used then.
    feed: Option<VideoFeed>,
    /// The feed is disabled and the stream paused for it.
    feed_off: bool,
    sending: bool,
    /// We send, and there are the keys for it: the stream is not paused.
    flowing: bool,
    failed: watch::Sender<bool>,
    stop: Arc<AtomicBool>,
}

/// Send the packets of a picture, until `stop` is set or `gate` closed: a picture that was being
/// encoded when the video was stopped is not sent, nor is the rest of one that is being sent.
/// Each packet goes through the gate by itself, so that closing it waits for one at most.
fn send_until<P: AsRef<[u8]>>(
    stop: &AtomicBool,
    gate: &SendGate,
    packets: impl IntoIterator<Item = P>,
    mut send: impl FnMut(&[u8]),
) {
    for packet in packets {
        if stop.load(Ordering::Acquire) || gate.pass(|| send(packet.as_ref())).is_none() {
            return;
        }
    }
}

impl Run {
    /// Pause or resume the stream after a change of direction or keys: the picture after it is a
    /// keyframe.
    fn flow(&mut self) {
        let flowing = self.sending && self.protection.is_ready();
        if self.flowing && !flowing {
            self.stream.pause(Instant::now());
        } else if !self.flowing && flowing {
            self.stream.resume(Instant::now());
            // No picture from the hold, or from before there were keys, is sent after it.
            if let Some(feed) = &self.feed {
                feed.begin();
            }
        }
        self.flowing = flowing;
    }

    /// Go on with the DTLS handshake, if there is one.
    fn handshake(&mut self, arrived: Option<(&[u8], SocketAddr)>) {
        for (datagram, to) in self.protection.handshake(arrived, Instant::now()) {
            let _ = self.rtp.send_to(&datagram, to);
        }
        self.failed.send_if_modified(|failed| {
            let changed = self.protection.has_failed() && !*failed;
            *failed |= changed;
            changed
        });
        // Under keys that replace others the far end may have missed pictures: begin with a whole one.
        if self.protection.take_new_keys() && self.flowing {
            self.stream.pause(Instant::now());
            self.flowing = false;
        }
        self.flow();
    }

    fn take_rtp(&mut self, datagram: &[u8], from: SocketAddr) {
        // What does not decrypt is as if it had not come: not heard, and no lock.
        if let Some(packet) = self.protection.open_rtp(datagram)
            && self.rtp_lock.admit(from, self.remote, || {
                wisesip_rtp::RtpPacket::parse(&packet).is_ok()
            })
        {
            self.heard.mark();
            let _ = self.stream.handle_rtp(&packet, Instant::now());
        }
    }

    fn take_rtcp(&mut self, datagram: &[u8], from: SocketAddr) {
        let expected = rtcp_address(self.remote, self.protection.is_muxed());
        if let Some(packet) = self.protection.open_rtcp(datagram)
            && self
                .rtcp_lock
                .admit(from, expected, || wisesip_rtp::parse_rtcp(&packet).is_ok())
        {
            self.heard.mark();
            let _ = self.stream.handle_rtcp(&packet, Instant::now());
        }
    }

    fn run(mut self) -> Box<VideoReport> {
        let fps = self.stream.config().fps.max(1);
        let interval = Duration::from_secs(1) / fps;
        let mut next_picture = Instant::now();
        let mut counter = 0u32;
        let mut next_step = Instant::now();
        let mut buf = [0u8; 2048];
        self.flow();
        while !self.stop.load(Ordering::Acquire) {
            let mut busy = false;
            while let Ok(command) = self.commands.try_recv() {
                match command {
                    VideoCommand::Holding(held) => self.protection.holding(held),
                    VideoCommand::Acknowledged => self.protection.acknowledged(),
                    VideoCommand::Snapshot(reply) => {
                        let _ = reply.send(self.stream.stats());
                    }
                    VideoCommand::Direct {
                        sending,
                        far,
                        keys,
                        encrypted,
                        applied,
                    } => {
                        self.sending = sending && self.can_send;
                        // A session refresh, or a hold, moves nothing: the lock stays.
                        let moved = far.is_some_and(|new| new.remote != self.remote);
                        self.remote = far.map_or(self.remote, |new| new.remote);
                        if let Some(keys) = keys {
                            self.protection.reinvited(&keys, moved, self.remote);
                        } else if encrypted {
                            self.protection.end_plain();
                        }
                        let other_port =
                            far.is_some_and(|new| self.protection.share_port(new.rtcp_mux));
                        if moved {
                            self.rtp_lock.release();
                        }
                        if moved || other_port {
                            self.rtcp_lock.release();
                        }
                        self.flow();
                        let stats = self.stream.stats();
                        let _ = applied.send(Mark {
                            sent: self.sent.load(Ordering::Acquire),
                            received: stats.rtp_received,
                            decoded: stats.frames_decoded,
                        });
                    }
                }
            }
            for _ in 0..READS_PER_PASS {
                if self.stop.load(Ordering::Acquire) {
                    break;
                }
                let Ok((n, from)) = self.rtp.recv_from(&mut buf) else {
                    break;
                };
                busy = true;
                match self.protection.kind_of(&buf[..n]) {
                    Arrived::Rtp => self.take_rtp(&buf[..n], from),
                    Arrived::Rtcp => self.take_rtcp(&buf[..n], from),
                    Arrived::Dtls => self.handshake(Some((&buf[..n], from))),
                }
            }
            for _ in 0..READS_PER_PASS {
                if self.stop.load(Ordering::Acquire) {
                    break;
                }
                let Ok((n, from)) = self.rtcp.recv_from(&mut buf) else {
                    break;
                };
                busy = true;
                // With one port for both, nothing of the call comes here.
                if !self.protection.is_muxed() {
                    self.take_rtcp(&buf[..n], from);
                }
            }
            if Instant::now() >= next_step {
                self.handshake(None);
                next_step = Instant::now() + HANDSHAKE_STEP;
            }
            let now = Instant::now();
            // After the end of the call has begun no picture is encoded, nor counted.
            if self.flowing && now >= next_picture && !self.gate.is_closed() {
                let picture = match &self.feed {
                    None => Some(Camera::frame(counter)),
                    Some(feed) => {
                        let (enabled, newest) = feed.take();
                        // A camera turned off is a pause; turned on, a resume: the next
                        // picture is a keyframe.
                        if !enabled && !self.feed_off {
                            self.stream.pause(now);
                        } else if enabled && self.feed_off {
                            self.stream.resume(now);
                        }
                        self.feed_off = !enabled;
                        newest
                    }
                };
                if let Some(picture) = picture {
                    match self.stream.send_frame(&picture) {
                        Ok(packets) => {
                            send_until(&self.stop, &self.gate, packets, |packet| {
                                let sealed = self.protection.seal_rtp(packet.to_vec());
                                if sealed.is_some_and(|sealed| {
                                    self.rtp.send_to(&sealed, self.remote).is_ok()
                                }) {
                                    self.sent.fetch_add(1, Ordering::AcqRel);
                                }
                            });
                        }
                        Err(e) => tracing::warn!("video: picture {counter} not sent: {e}"),
                    }
                    counter = counter.wrapping_add(1);
                    // A thread that fell behind sends the next picture now, not a burst to catch up.
                    next_picture = (next_picture + interval).max(now);
                    busy = true;
                }
            }
            // Whatever the stream has to send, at once: reports and any feedback.
            for report in self.stream.poll_rtcp(Instant::now()).into_iter() {
                let muxed = self.protection.is_muxed();
                if let Some(report) = self.protection.seal_rtcp(report) {
                    let socket = if muxed { &self.rtp } else { &self.rtcp };
                    let _ = socket.send_to(&report, rtcp_address(self.remote, muxed));
                }
            }
            if !busy {
                std::thread::sleep(IDLE);
            }
        }
        Box::new(VideoReport {
            stats: self.stream.stats(),
            config: self.stream.config().clone(),
            foreign: self.rtp_lock.foreign() + self.rtcp_lock.foreign(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_packet_of_a_picture_is_sent_once_the_video_is_stopped() {
        let stop = AtomicBool::new(false);
        let gate = SendGate::default();
        let mut sent = Vec::new();
        send_until(&stop, &gate, [[1u8], [2], [3]], |packet| {
            sent.push(packet[0]);
            // The stop comes while the first packet goes out.
            stop.store(true, Ordering::Release);
        });
        assert_eq!(sent, [1]);
        // It came while the picture was encoded.
        send_until(&stop, &gate, [[4u8]], |packet| sent.push(packet[0]));
        assert_eq!(sent, [1]);
        stop.store(false, Ordering::Release);
        send_until(&stop, &gate, [[5u8], [6]], |packet| sent.push(packet[0]));
        assert_eq!(sent, [1, 5, 6]);
    }

    #[test]
    fn no_packet_of_a_picture_is_sent_once_the_end_of_the_call_has_begun() {
        let gate = SendGate::default();
        let mut sent = Vec::new();
        // The end begins between the first packet and the second.
        let packets = (1..=3u8).inspect(|n| {
            if *n == 2 {
                gate.close();
            }
        });
        send_until(
            &AtomicBool::new(false),
            &gate,
            packets.map(|n| [n]),
            |packet| sent.push(packet[0]),
        );
        assert_eq!(sent, [1]);
    }

    #[test]
    fn a_capture_path_that_cannot_be_created_gives_no_capture_and_does_not_stop_the_call() {
        let bad = std::env::temp_dir()
            .join("wisesip-no-such-directory")
            .join("capture.h264");
        assert!(open_capture(&bad).is_none());
    }

    #[test]
    fn a_capture_path_that_can_be_created_gives_a_capture_that_reaches_the_file_after_a_flush() {
        let path =
            std::env::temp_dir().join(format!("wisesip-capture-{}.h264", std::process::id()));
        let mut capture = open_capture(&path).expect("a capture");
        io::Write::write_all(&mut capture, b"\0\0\0\x01abc").expect("written");
        io::Write::flush(&mut capture).expect("flushed");
        assert_eq!(std::fs::read(&path).expect("the file"), b"\0\0\0\x01abc");
        std::fs::remove_file(&path).ok();
    }
}
