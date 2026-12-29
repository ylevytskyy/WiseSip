//! The audio of one call: two UDP sockets (RTP and RTCP), a 20 ms tick, and where the audio
//! comes from and goes to. The stream itself is sans-IO, in `wisesip-audio`.

use crate::client::Ids;
use crate::gate::{OwnedGate, SendGate};
use crate::gather::{Keeper, Kept};
use crate::ice::{IcePair, IceStream, Route, Turn};
use crate::line::Came;
use crate::live::{AudioFeed, AudioTap, tap_of_call, tap_received};
use crate::network::Family;
use crate::path::{Change, Health, Next, Path, Standing};
use crate::socket::{MediaSocket, Waiting};
use crate::srtp::{Arrived, Protection, Srtp, SrtpProvider, StreamKeys};
use crate::state::CallId;
use crate::video::VideoHandle;
use std::{
    fmt, io,
    net::{IpAddr, SocketAddr},
    path::PathBuf,
    str::FromStr,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::{
    sync::{mpsc, oneshot, watch},
    task::JoinHandle,
};
use wisesip_audio::{
    Law,
    stream::{AudioStream, AudioStreamConfig, FRAME_SAMPLES, StreamStats},
    tone::Tone,
    wav,
};
use wisesip_ice::Role;
use wisesip_sdp::{AgreedKeys, AudioFormat, Direction, IceDescription, IceKind, Negotiated};

/// The only sample rate there is before other codecs arrive.
const SAMPLE_RATE: u32 = 8000;
const FRAME: Duration = Duration::from_millis(20);
/// The most datagrams read at one tick, so that a flood cannot keep the stream from sending.
const READS_PER_TICK: usize = 32;
/// The level of a test tone: a quarter of full scale.
const TONE_AMPLITUDE: i16 = 8000;
/// How long a call may go without one RTP or RTCP packet from the far end before it is ended.
pub const DEFAULT_MEDIA_TIMEOUT: Duration = Duration::from_secs(30);

/// Where the audio we send comes from, as given on the command line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AudioSourceSpec {
    /// Silence.
    Null,
    /// A sine tone of this many hertz.
    Tone(u32),
    /// A WAV file (8 kHz, mono, 16-bit), played once and followed by silence.
    File(PathBuf),
}

/// Where the audio we receive goes, as given on the command line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AudioSinkSpec {
    /// Nowhere.
    Null,
    /// A WAV file (8 kHz, mono, 16-bit), written when the call ends.
    File(PathBuf),
}

/// A source or sink that cannot be used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioSetupError(String);

impl fmt::Display for AudioSetupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for AudioSetupError {}

fn file_spec(s: &str) -> Option<PathBuf> {
    s.strip_prefix("file:")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
}

impl FromStr for AudioSourceSpec {
    type Err = AudioSetupError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        if s == "null" {
            return Ok(AudioSourceSpec::Null);
        }
        if let Some(path) = file_spec(s) {
            return Ok(AudioSourceSpec::File(path));
        }
        // A tone has to stay below half the sample rate.
        s.strip_prefix("tone:")
            .and_then(|hz| hz.parse().ok())
            .filter(|hz| (1..SAMPLE_RATE / 2).contains(hz))
            .map(AudioSourceSpec::Tone)
            .ok_or_else(|| {
                AudioSetupError(format!(
                    "audio source {s:?}: expected null, tone:<1-3999 Hz> or file:<path.wav>"
                ))
            })
    }
}

impl FromStr for AudioSinkSpec {
    type Err = AudioSetupError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        if s == "null" {
            return Ok(AudioSinkSpec::Null);
        }
        file_spec(s).map(AudioSinkSpec::File).ok_or_else(|| {
            AudioSetupError(format!(
                "audio sink {s:?}: expected null or file:<path.wav>"
            ))
        })
    }
}

/// An opened audio source: one 20 ms frame per call.
#[derive(Debug)]
pub enum AudioSource {
    Null,
    Tone(Tone),
    Samples {
        samples: Vec<i16>,
        position: usize,
    },
    /// Samples pushed by the application as they are captured; silence when none are queued.
    Live(AudioFeed),
}

impl AudioSource {
    /// Open `spec`. A file is read whole and must be 8 kHz mono 16-bit WAV.
    pub fn open(spec: &AudioSourceSpec) -> Result<AudioSource, AudioSetupError> {
        match spec {
            AudioSourceSpec::Null => Ok(AudioSource::Null),
            AudioSourceSpec::Tone(hz) => Ok(AudioSource::Tone(Tone::new(
                *hz,
                SAMPLE_RATE,
                TONE_AMPLITUDE,
            ))),
            AudioSourceSpec::File(path) => {
                let refuse = |why: String| AudioSetupError(format!("{}: {why}", path.display()));
                let bytes = std::fs::read(path).map_err(|e| refuse(e.to_string()))?;
                let wav = wav::parse(&bytes).map_err(|e| refuse(e.to_string()))?;
                if wav.sample_rate != SAMPLE_RATE {
                    return Err(refuse(format!(
                        "{} Hz, but {SAMPLE_RATE} Hz is required",
                        wav.sample_rate
                    )));
                }
                Ok(AudioSource::Samples {
                    samples: wav.samples,
                    position: 0,
                })
            }
        }
    }

    fn next_frame(&mut self) -> [i16; FRAME_SAMPLES] {
        let mut frame = [0i16; FRAME_SAMPLES];
        match self {
            AudioSource::Null => {}
            AudioSource::Tone(tone) => tone.fill(&mut frame),
            AudioSource::Live(feed) => frame = feed.next_frame(),
            AudioSource::Samples { samples, position } => {
                let rest = &samples[(*position).min(samples.len())..];
                let n = rest.len().min(FRAME_SAMPLES);
                frame[..n].copy_from_slice(&rest[..n]);
                *position += n;
            }
        }
        frame
    }
}

/// An opened audio sink. A file sink keeps the call in memory (16 kB per second) and writes
/// the WAV file when the call ends.
pub enum AudioSink {
    Null,
    File {
        path: PathBuf,
        samples: Vec<i16>,
    },
    /// Every frame received is handed to the tap, on the audio task.
    Live(AudioTap),
}

impl fmt::Debug for AudioSink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AudioSink::Null => f.write_str("Null"),
            AudioSink::File { path, samples } => f
                .debug_struct("File")
                .field("path", path)
                .field("samples", &samples.len())
                .finish(),
            AudioSink::Live(_) => f.write_str("Live(..)"),
        }
    }
}

impl AudioSink {
    /// Open `spec`. A file is created at once, so an unwritable path fails before the call.
    pub fn create(spec: &AudioSinkSpec) -> Result<AudioSink, AudioSetupError> {
        match spec {
            AudioSinkSpec::Null => Ok(AudioSink::Null),
            AudioSinkSpec::File(path) => {
                std::fs::write(path, wav::write(SAMPLE_RATE, &[]))
                    .map_err(|e| AudioSetupError(format!("{}: {e}", path.display())))?;
                Ok(AudioSink::File {
                    path: path.clone(),
                    samples: Vec::new(),
                })
            }
        }
    }

    /// The same for `call`: its tap is told so ([`tapped_call`](crate::live::tapped_call)).
    pub(crate) fn of_call(self, call: Option<CallId>) -> AudioSink {
        match (self, call) {
            (AudioSink::Live(tap), Some(call)) => {
                AudioSink::Live(Arc::new(move |frame| tap_of_call(call, || tap(frame))))
            }
            (sink, _) => sink,
        }
    }

    fn write(&mut self, frame: &[i16; FRAME_SAMPLES]) {
        match self {
            AudioSink::Null => {}
            AudioSink::File { samples, .. } => samples.extend_from_slice(frame),
            AudioSink::Live(tap) => tap(frame),
        }
    }

    fn finish(self) {
        if let AudioSink::File { path, samples } = self
            && let Err(e) = std::fs::write(&path, wav::write(SAMPLE_RATE, &samples))
        {
            tracing::warn!("{}: could not write the recording: {e}", path.display());
        }
    }
}

/// When a stream last received a datagram on either of its sockets. The receive paths set it
/// for a datagram from the locked source address, before any parsing; a datagram from another
/// address and anything we send never does.
#[derive(Debug, Clone)]
pub(crate) struct Heard {
    base: Instant,
    /// Milliseconds after `base` plus one; zero while nothing has arrived.
    millis: Arc<AtomicU64>,
}

impl Heard {
    pub(crate) fn new() -> Heard {
        Heard {
            base: Instant::now(),
            millis: Arc::new(AtomicU64::new(0)),
        }
    }

    /// A datagram has just arrived.
    pub(crate) fn mark(&self) {
        let elapsed = self.base.elapsed().as_millis() as u64;
        self.millis.store(elapsed + 1, Ordering::Release);
    }

    /// The time of the latest datagram, `None` if there was none.
    pub(crate) fn last(&self) -> Option<Instant> {
        match self.millis.load(Ordering::Acquire) {
            0 => None,
            millis => Some(self.base + Duration::from_millis(millis - 1)),
        }
    }
}

/// The one address a socket takes datagrams from: the first it hears from that sends a valid
/// packet. A datagram from any other address is foreign: counted, and nothing more; so is one
/// that is no packet of the socket's kind while the lock is not set. One exception: a valid
/// packet from the address the SDP names (`expected`) moves a lock that sits elsewhere to it,
/// once; a PBX behind address translation sends its first packets from a socket of its own
/// before it has heard us, and the stream it then sends from its named address is the call's.
/// A spoofed valid packet from `expected` can take that lock too, but for SRTP; ICE has none. A
/// re-INVITE that moves the far end's address releases the lock, and the next valid packet
/// sets it again.
#[derive(Debug, Default)]
pub(crate) struct SourceLock {
    locked: Option<SocketAddr>,
    foreign: u64,
}

impl SourceLock {
    /// Whether a datagram from `from` may be used. While the socket is not locked, the first
    /// one for which `is_packet` says yes (it parses as RTP, or as RTCP) locks it to its source.
    pub(crate) fn admit(
        &mut self,
        from: SocketAddr,
        expected: SocketAddr,
        is_packet: impl FnOnce() -> bool,
    ) -> bool {
        let takes_lock = match self.locked {
            Some(locked) if locked == from => return true,
            None => true,
            Some(_) => from == expected,
        };
        if takes_lock && is_packet() {
            self.locked = Some(from);
            return true;
        }
        self.foreign += 1;
        false
    }

    /// [`admit`](Self::admit), unless ICE has said whether it knows `from`: the far end may use any
    /// address that ICE has of it.
    pub(crate) fn admit_by(
        &mut self,
        known: Option<bool>,
        from: SocketAddr,
        expected: SocketAddr,
        is_packet: impl FnOnce() -> bool,
    ) -> bool {
        let Some(known) = known else {
            return self.admit(from, expected, is_packet);
        };
        let known = known && is_packet();
        self.foreign += u64::from(!known);
        known
    }

    /// The far end's address changed: the next valid packet sets the lock again.
    pub(crate) fn release(&mut self) {
        self.locked = None;
    }

    /// How many datagrams were dropped for coming from another address.
    pub(crate) fn foreign(&self) -> u64 {
        self.foreign
    }
}

/// Decides when a call has been silent for too long: no RTP and no RTCP packet from the far
/// end, on any stream, for `limit`. A call that never hears anything is timed from the answer.
#[derive(Debug, Clone, Copy)]
pub(crate) struct SilenceGuard {
    limit: Duration,
    answered_at: Instant,
}

impl SilenceGuard {
    pub(crate) fn new(limit: Duration, answered_at: Instant) -> SilenceGuard {
        SilenceGuard { limit, answered_at }
    }

    /// The call is live again at `at` (a hold ended): what was heard before that no longer
    /// counts, and silence is timed from `at`.
    pub(crate) fn restart(&mut self, at: Instant) {
        self.answered_at = at;
    }

    /// When the call goes silent for good unless something arrives first: `None` when the
    /// limit is zero or the call is `held`. This is the one place that says whether the limit
    /// applies; a call that is on hold passes `held`. A call of which nothing goes out any more,
    /// since it is `stuck`, ends after as long, held or not, and whatever arrives.
    pub(crate) fn deadline(
        &self,
        heard: Option<Instant>,
        held: bool,
        stuck: Option<Instant>,
    ) -> Option<Instant> {
        if self.limit.is_zero() {
            return None;
        }
        let quiet = heard.map_or(self.answered_at, |at| at.max(self.answered_at));
        let since = (!held).then_some(quiet).into_iter().chain(stuck).min();
        since.map(|since| since + self.limit)
    }
}

/// The first sequence number of a stream, from `random`: in the lower half, so that packets lost
/// at the start cannot hide a rollover from the far end (RFC 3711 section 3.3.1).
pub(crate) fn first_sequence(random: u64) -> u16 {
    random as u16 >> 1
}

/// The sockets of one call's audio, bound before the offer or answer names their port.
#[derive(Debug)]
pub struct MediaSession {
    rtp: MediaSocket,
    waiting: Waiting,
    rtcp: MediaSocket,
    srtp: Option<Srtp>,
    /// Our side of ICE, if we offered or answered with one.
    ice: Option<(IceDescription, Role)>,
    /// Keeps the router's mappings of the sockets, and the relay, until the media starts.
    keeper: Option<Keeper>,
    /// Nothing goes to the far end, or comes from it, but through the relay.
    relay_only: bool,
    /// The stream may have to go on from other sockets.
    pub(crate) may_move: bool,
}

impl MediaSession {
    /// Bind an even port for RTP and the next one for RTCP (RFC 3550 section 11) on `local`.
    pub async fn bind(local: IpAddr) -> io::Result<MediaSession> {
        let ([rtp, rtcp], waiting) = MediaSocket::bind(local)?;
        Ok(MediaSession {
            rtp,
            waiting,
            rtcp,
            srtp: None,
            ice: None,
            keeper: None,
            relay_only: false,
            may_move: false,
        })
    }

    /// Have two ports on `address` as well, for ICE: our address of the other family. Without them
    /// the call goes on with one family.
    pub(crate) fn beside(self, address: Option<IpAddr>) -> MediaSession {
        let Some(address) = address else {
            return self;
        };
        let (mut ports, mut waiting) = ([self.rtp, self.rtcp], self.waiting);
        if let Err(e) = MediaSocket::join(&mut ports, &mut waiting, address) {
            tracing::info!("no ports on {address} for the media: {e}");
        }
        let [rtp, rtcp] = ports;
        MediaSession {
            rtp,
            waiting,
            rtcp,
            ..self
        }
    }

    /// Encrypt with `provider` when keys are agreed. Without it such a session sends nothing.
    pub fn with_srtp(self, provider: Arc<dyn SrtpProvider>) -> MediaSession {
        self.with_plugins(Srtp {
            srtp: provider,
            dtls: None,
        })
    }

    pub(crate) fn with_plugins(mut self, plugins: Srtp) -> MediaSession {
        self.srtp = Some(plugins);
        self
    }

    /// Look for the way to the far end with `ice`, as our description has it, if theirs has one too.
    pub(crate) fn with_ice(mut self, ice: Option<IceDescription>, role: Role) -> MediaSession {
        self.ice = ice.map(|ice| (ice, role));
        self
    }

    /// The sockets of RTP and of RTCP, to ask for their public addresses before the media starts.
    pub(crate) fn sockets(&self) -> [MediaSocket; 2] {
        [self.rtp.clone(), self.rtcp.clone()]
    }

    /// Go on with what `keeper` has kept, once the media starts.
    pub(crate) fn keeping(mut self, keeper: Keeper, relay_only: bool) -> MediaSession {
        self.keeper = Some(keeper);
        self.relay_only = relay_only;
        self
    }

    /// What the stream's datagrams go through when `agreed` was negotiated for it with `far`.
    pub(crate) fn protection(&self, agreed: Option<&AgreedKeys>, far: FarEnd) -> Protection {
        let mut protection = Protection::new(agreed, self.srtp.as_ref(), far.remote);
        protection.share_port(far.rtcp_mux);
        protection
    }

    /// Whether the way to the far end may be another than its description says, or has to be kept.
    pub(crate) fn needs_path(&self) -> bool {
        self.ice.is_some() || self.keeper.is_some() || self.relay_only || self.may_move
    }

    /// The way of this stream to `far`, whose side of ICE is `theirs`, and the pair that ICE chooses.
    pub(crate) fn into_path(
        self,
        stream: &'static str,
        far: FarEnd,
        theirs: Option<&IceDescription>,
    ) -> (Path, watch::Receiver<Standing>) {
        let answered = matches!(self.ice, Some((_, Role::Controlled)));
        let route = self.ice.as_ref().zip(theirs);
        let route = route.and_then(|((ours, role), far)| {
            Route::new(ours, *role, far, self.rtp.nat64().is_some())
                .inspect_err(|e| tracing::warn!("no ICE for {stream}: {e}"))
                .ok()
        });
        if self.ice.is_some() && route.is_none() {
            let remote = far.remote;
            tracing::info!("{stream} goes without ICE: the far end's is at {remote}");
        }
        let through_relay = self.leads_through_relay(far.remote);
        let (standing, stands) = watch::channel(Standing::begun(route.is_some()));
        let path = Path {
            stream,
            rtp: self.rtp,
            waiting: self.waiting,
            rtcp: self.rtcp,
            keeper: self.keeper,
            kept: Kept::default(),
            route,
            previous: None,
            awaits_contact: answered,
            without: false,
            removed: false,
            role: None,
            described: None,
            through_relay,
            relay_only: self.relay_only,
            strays: Arc::default(),
            standing,
            remote: far.remote,
            muxed: far.rtcp_mux,
        };
        (path, stands)
    }

    /// Whether the media takes the relay to a far end at `remote` that has no ICE. Where the
    /// description names the relay because we have nothing of the far end's family, it has to.
    fn leads_through_relay(&self, remote: SocketAddr) -> bool {
        let family = Family::of(remote.ip());
        let relayed = |(ours, _): &(IceDescription, Role)| {
            let mut relays = ours
                .candidates
                .iter()
                .filter(|c| c.kind == IceKind::Relayed);
            relays.any(|c| Family::of(c.address.ip()) == family)
        };
        let needs_relay = !self.rtp.has(family);
        let has_relay = self.ice.as_ref().is_some_and(relayed);
        self.relay_only || (needs_relay && has_relay)
    }

    /// Have `path` go on from these sockets, as without ICE, and give back what it had. Our side of
    /// ICE is returned.
    pub(crate) fn take_over(self, path: &mut Path) -> Option<IceDescription> {
        path.through_relay = self.leads_through_relay(path.remote);
        path.relay_only = self.relay_only;
        path.waiting = self.waiting;
        path.keeper = self.keeper;
        let rtp = std::mem::replace(&mut path.rtp, self.rtp);
        let rtcp = std::mem::replace(&mut path.rtcp, self.rtcp);
        let kept = std::mem::take(&mut path.kept);
        tokio::spawn(kept.leave([rtp, rtcp]));
        (path.route, path.previous, path.described) = (None, None, None);
        (path.awaits_contact, path.without) = (false, false);
        self.ice.map(|(ours, _)| ours)
    }

    /// The RTP port, for the session description.
    pub fn local_port(&self) -> u16 {
        self.rtp.port()
    }

    /// Where RTP and RTCP come, in SIP's family, where we have `address`, and then in the other one.
    pub(crate) fn hosts(&self, address: IpAddr) -> Vec<[SocketAddr; 2]> {
        let ports = [&self.rtp, &self.rtcp];
        let first = ports.map(|port| SocketAddr::new(address, port.port()));
        let second = self.rtp.beside().zip(self.rtcp.beside());
        let second = second.map(|(rtp, rtcp)| [rtp, rtcp]);
        std::iter::once(first).chain(second).collect()
    }

    /// Whether the phone has an address of this `family` of its own for the stream.
    pub(crate) fn has(&self, family: Family) -> bool {
        self.rtp.has(family)
    }

    /// Whether the phone can only get to IPv4 through the network's NAT64.
    pub(crate) fn lacks_ipv4(&self) -> bool {
        self.rtp.lacks_ipv4()
    }

    /// The two sockets as blocking-free std sockets (RTP, RTCP), for a thread of their own.
    pub(crate) fn into_std(self) -> io::Result<(std::net::UdpSocket, std::net::UdpSocket)> {
        Ok((self.rtp.into_std()?, self.rtcp.into_std()?))
    }

    /// [`start`](Self::start) of the media of a call: nothing that a live source was given
    /// before this is sent, and nothing at all once `gate`, which the call's streams share, is
    /// closed.
    pub(crate) fn start_in_call(
        self,
        negotiated: &Negotiated,
        source: AudioSource,
        sink: AudioSink,
        cname: String,
        gate: SendGate,
    ) -> MediaHandle {
        if let AudioSource::Live(feed) = &source {
            feed.begin();
        }
        self.start_through(negotiated, source, sink, cname, gate)
    }

    /// Start sending and receiving as agreed in `negotiated`: one frame from `source` out and
    /// one frame into `sink` every 20 ms, until the handle is stopped.
    pub fn start(
        self,
        negotiated: &Negotiated,
        source: AudioSource,
        sink: AudioSink,
        cname: String,
    ) -> MediaHandle {
        self.start_through(negotiated, source, sink, cname, SendGate::default())
    }

    fn start_through(
        self,
        negotiated: &Negotiated,
        source: AudioSource,
        sink: AudioSink,
        cname: String,
        gate: SendGate,
    ) -> MediaHandle {
        let ids = Ids::new();
        let random = || u64::from_str_radix(&ids.next(), 16).unwrap_or(1);
        let stream = AudioStream::new(
            AudioStreamConfig {
                law: match negotiated.format {
                    AudioFormat::Pcmu => Law::Mu,
                    AudioFormat::Pcma => Law::A,
                },
                payload_type: negotiated.payload_type,
                event_payload_type: negotiated.event_payload_type,
                ssrc: random() as u32,
                first_sequence: first_sequence(random()),
                first_timestamp: random() as u32,
                cname,
            },
            Instant::now(),
        );
        let (stop, stopped) = oneshot::channel();
        let (commands, command_rx) = mpsc::unbounded_channel();
        let heard = Heard::new();
        let sent = Arc::new(AtomicU64::new(0));
        let (failed, keys_failed) = watch::channel(false);
        let sending = matches!(
            negotiated.direction,
            Direction::SendRecv | Direction::SendOnly
        );
        let far = FarEnd {
            remote: negotiated.remote,
            rtcp_mux: negotiated.rtcp_mux,
            ice: negotiated.ice.is_some(),
        };
        let protection = self.protection(negotiated.crypto.as_ref(), far);
        let far = FarEnd {
            rtcp_mux: protection.is_muxed(),
            ..far
        };
        let (path, standing) = self.into_path("audio", far, negotiated.ice.as_ref());
        let run = Run {
            path,
            failed,
            heard: heard.clone(),
            sent: sent.clone(),
            gate: gate.clone(),
            commands: command_rx,
            protection,
            stream,
            source,
            sink,
            rtp_lock: SourceLock::default(),
            rtcp_lock: SourceLock::default(),
            sending,
            flowing: sending,
        };
        MediaHandle {
            keys_failed: KeysFailed(keys_failed),
            standing,
            stop,
            commands,
            heard,
            sent,
            gate: OwnedGate(gate),
            task: tokio::spawn(run.until(stopped)),
        }
    }
}

/// What the call asks of the audio task while it runs.
#[derive(Debug)]
pub(crate) enum MediaCommand {
    /// Queue these characters (`0-9 * # A-D`) to go out as RFC 4733 events.
    Dtmf(String),
    /// Send, or stop sending, media from now on, to `far` if given. Answered with the
    /// counters at the moment the change took effect.
    Direct {
        sending: bool,
        far: Option<FarEnd>,
        /// The keys of an encrypted stream, changed or not.
        keys: Option<StreamKeys>,
        /// What becomes of ICE.
        turn: Option<Turn>,
        applied: oneshot::Sender<Mark>,
    },
    /// Our hold goes out, or was refused.
    Holding(bool),
    /// The far end has our answer to its re-INVITE.
    Acknowledged,
    /// Answer with the stream's counters as they are now.
    Snapshot(oneshot::Sender<StreamStats>),
}

/// A stream's counters at the moment a change of direction took effect.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Mark {
    /// RTP packets handed to the socket so far (digits included).
    pub sent: u64,
    /// RTP packets received and accepted so far.
    pub received: u64,
    /// Pictures decoded so far; always 0 for audio.
    pub decoded: u64,
}

/// What a stopped media session leaves: the stream's counters and the digits it carried.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MediaEnd {
    pub stats: StreamStats,
    /// The digits sent, in order.
    pub dtmf_sent: String,
    /// The digits received, in order.
    pub dtmf_received: String,
    /// Datagrams dropped on the two sockets for coming from another address than the locked one.
    pub foreign: u64,
}

/// Tells when a stream has no keys and will have none.
#[derive(Debug, Clone)]
pub(crate) struct KeysFailed(pub(crate) watch::Receiver<bool>);

impl KeysFailed {
    /// Never ready for a stream that is or may still be all right.
    async fn wait(mut self) {
        if self.0.wait_for(|failed| *failed).await.is_err() {
            std::future::pending().await
        }
    }

    /// Ready when one of these streams will have no keys.
    pub(crate) async fn any(audio: Option<KeysFailed>, video: Option<KeysFailed>) {
        let wait = |stream: Option<KeysFailed>| async {
            match stream {
                Some(stream) => stream.wait().await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            () = wait(audio) => {}
            () = wait(video) => {}
        }
    }
}

/// A running media session.
#[derive(Debug)]
pub struct MediaHandle {
    stop: oneshot::Sender<()>,
    commands: mpsc::UnboundedSender<MediaCommand>,
    heard: Heard,
    /// RTP packets handed to the socket, counted by the task after each send.
    sent: Arc<AtomicU64>,
    gate: OwnedGate,
    pub(crate) keys_failed: KeysFailed,
    /// How the stream does with ICE.
    pub(crate) standing: watch::Receiver<Standing>,
    task: JoinHandle<MediaEnd>,
}

impl MediaHandle {
    /// When the latest RTP or RTCP datagram arrived, `None` if none has.
    pub(crate) fn last_heard(&self) -> Option<Instant> {
        self.heard.last()
    }

    /// RTP packets the task has handed to the socket so far.
    pub(crate) fn rtp_sent(&self) -> u64 {
        self.sent.load(Ordering::Acquire)
    }

    /// Have the task send, or stop sending, from now on, to `far` if given and with
    /// `keys` if the stream is encrypted, and what `turn` ICE takes. Returns when the
    /// change has taken effect: a task told to stop has sent its last packet by then. `None`
    /// when the task is gone.
    pub(crate) async fn direct(
        &self,
        sending: bool,
        far: Option<FarEnd>,
        keys: Option<StreamKeys>,
        turn: Option<Turn>,
    ) -> Option<Mark> {
        let (applied, done) = oneshot::channel();
        self.commands
            .send(MediaCommand::Direct {
                sending,
                far,
                keys,
                turn,
                applied,
            })
            .ok()?;
        done.await.ok()
    }

    /// Our hold goes out, or was refused: see [`Protection::holding`].
    pub(crate) fn holding(&self, held: bool) {
        let _ = self.commands.send(MediaCommand::Holding(held));
    }

    /// The far end has our answer to its re-INVITE: see [`Protection::acknowledged`].
    pub(crate) fn acknowledged(&self) {
        let _ = self.commands.send(MediaCommand::Acknowledged);
    }

    /// The stream's counters now. `None` when the task is gone.
    pub(crate) async fn snapshot(&self) -> Option<StreamStats> {
        let (reply, done) = oneshot::channel();
        self.commands.send(MediaCommand::Snapshot(reply)).ok()?;
        done.await.ok()
    }

    /// Queue `digits` to go out as RFC 4733 events. Nothing is sent when no `telephone-event`
    /// payload type was agreed or a character is not a digit; the report shows what went out.
    pub(crate) fn send_dtmf(&self, digits: &str) {
        let _ = self.commands.send(MediaCommand::Dtmf(digits.to_string()));
    }

    /// The end of the call begins: none of its streams sends an RTP packet from the return on.
    /// This waits for no callback. What the far end sends is still received, and counted, and
    /// the reports (RTCP) go on, until the streams are stopped.
    pub(crate) fn end_sending(&self) {
        self.gate.0.close();
    }

    /// Stop the audio, write the recording if there is one, and return the stream's counters.
    pub async fn stop(self) -> StreamStats {
        self.finish().await.stats
    }

    /// [`stop`](MediaHandle::stop), with the digits sent and received too.
    pub async fn finish(self) -> MediaEnd {
        self.end_sending();
        let _ = self.stop.send(());
        self.task.await.unwrap_or_default()
    }
}

/// Where the far end receives a stream, and whether RTCP has the same port (RFC 5761).
#[derive(Debug, Clone, Copy)]
pub(crate) struct FarEnd {
    pub(crate) remote: SocketAddr,
    pub(crate) rtcp_mux: bool,
    /// ICE says where, and not `remote`.
    pub(crate) ice: bool,
}

/// What a call tells the app of ICE.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum IceNews {
    Connected(IcePair),
    Interrupted(IceStream),
    Failed(IceStream),
    Restored(IceStream),
}

/// Follows how the streams of a call do with ICE.
#[derive(Debug, Clone)]
pub(crate) struct IceWatch {
    streams: Vec<Watched>,
}

#[derive(Debug, Clone)]
struct Watched {
    stream: IceStream,
    standing: watch::Receiver<Standing>,
    /// As it was at the last [`IceWatch::changed`].
    told: Standing,
}

impl Watched {
    fn new(stream: IceStream, standing: &watch::Receiver<Standing>) -> Watched {
        let (standing, told) = (standing.clone(), Standing::begun(standing.borrow().ice));
        Watched {
            stream,
            standing,
            told,
        }
    }

    /// Never ready for a stream that has ended.
    async fn changed(stream: Option<&mut Watched>) {
        if let Some(it) = stream
            && it.standing.changed().await.is_ok()
        {
            return;
        }
        std::future::pending().await
    }
}

impl IceWatch {
    pub(crate) fn new(audio: &MediaHandle, video: Option<&VideoHandle>) -> IceWatch {
        let audio = Watched::new(IceStream::Audio, &audio.standing);
        let video = video.map(|video| Watched::new(IceStream::Video, &video.standing));
        IceWatch {
            streams: [audio].into_iter().chain(video).collect(),
        }
    }

    /// Ready when a stream does otherwise than at the last call, with what the app is told of that,
    /// which may be nothing. Nothing is lost when this is dropped before.
    pub(crate) async fn changed(&mut self) -> Vec<IceNews> {
        loop {
            let (mut other, mut news) = (false, Vec::new());
            for stream in &mut self.streams {
                let now = stream.standing.borrow_and_update().clone();
                if now != stream.told {
                    news.extend(tell(stream.stream, &stream.told, &now));
                    (other, stream.told) = (true, now);
                }
            }
            if other {
                return news;
            }
            let (audio, video) = self.streams.split_at_mut(1);
            tokio::select! {
                () = Watched::changed(audio.first_mut()) => {}
                () = Watched::changed(video.first_mut()) => {}
            }
        }
    }

    /// Since when nothing of the call goes out, on any stream, and only the far end can change that.
    /// Of a video without ICE there is nothing to say while the call is `held`, so that it does not
    /// count then; the audio always does.
    pub(crate) fn stuck(&self, held: bool) -> Option<Instant> {
        let counts = |stream: &&Watched| {
            let told = &stream.told;
            stream.stream == IceStream::Audio || (!told.removed && (told.ice || !held))
        };
        let each = self.streams.iter().filter(counts);
        let each = each.map(|stream| stream.told.stuck);
        each.collect::<Option<Vec<_>>>()?.into_iter().max()
    }
}

/// What the app is told when a stream that did as `before` does as `now`.
fn tell(stream: IceStream, before: &Standing, now: &Standing) -> Vec<IceNews> {
    let pair = now
        .pair
        .filter(|_| stream == IceStream::Audio && now.pair != before.pair);
    let health = (now.health != before.health).then_some(match now.health {
        Health::Fine => IceNews::Restored(stream),
        Health::Interrupted => IceNews::Interrupted(stream),
        Health::Failed => IceNews::Failed(stream),
    });
    pair.map(IceNews::Connected)
        .into_iter()
        .chain(health)
        .collect()
}

/// Where the reports of a stream go whose RTP goes to `remote`: there too when RTP and RTCP share
/// a port, else to the port above.
pub(crate) fn rtcp_address(remote: SocketAddr, muxed: bool) -> SocketAddr {
    let above = remote.port().wrapping_add(u16::from(!muxed));
    SocketAddr::new(remote.ip(), above)
}

struct Run {
    heard: Heard,
    sent: Arc<AtomicU64>,
    gate: SendGate,
    commands: mpsc::UnboundedReceiver<MediaCommand>,
    path: Path,
    protection: Protection,
    stream: AudioStream,
    source: AudioSource,
    sink: AudioSink,
    rtp_lock: SourceLock,
    rtcp_lock: SourceLock,
    sending: bool,
    /// We send, and there are the keys for it: the stream is not paused.
    flowing: bool,
    failed: watch::Sender<bool>,
}

impl Run {
    /// Pause or resume the stream after a change of direction or keys.
    fn flow(&mut self) {
        let flowing = self.sending && self.protection.is_ready() && self.path.way(1).is_some();
        if self.flowing && !flowing {
            self.stream.pause(Instant::now());
        } else if !self.flowing && flowing {
            self.stream.resume(Instant::now());
            // What was said on hold, or before there were keys, is not sent after it.
            if let AudioSource::Live(feed) = &self.source {
                feed.begin();
            }
        }
        self.flowing = flowing;
    }

    /// Take over what was kept until now, and what came meanwhile.
    async fn begin(&mut self) {
        for (component, datagram, from) in self.path.begin().await {
            self.take(component, &datagram, from).await;
        }
        self.flow();
    }

    /// Go on with the DTLS handshake, if there is one.
    async fn handshake(&mut self, arrived: Option<(&[u8], SocketAddr)>) {
        let reach = self.path.reach();
        for (datagram, to) in self.protection.handshake(arrived, reach, Instant::now()) {
            self.path.send_dtls(datagram, to).await;
        }
        self.failed.send_if_modified(|failed| {
            let changed = self.protection.has_failed() && !*failed;
            *failed |= changed;
            changed
        });
        // A relay may have another source under its new keys.
        if self.protection.take_new_keys() {
            self.stream.follow_next_source();
        }
        self.flow();
    }

    /// Take what came on the socket of `component`.
    async fn arrived(&mut self, component: u8, datagram: &[u8], from: SocketAddr) {
        match self.path.arrived(component, datagram, from).await {
            Some((data, from)) => self.take(component, data, from).await,
            None => self.flow(),
        }
    }

    /// Take what came over the connection to a relay.
    async fn came(&mut self, came: Came) {
        match self.path.came(came).await {
            Some((component, data, from)) => self.take(component, &data, from).await,
            None => self.flow(),
        }
    }

    /// Take what `from` sent to `component` of the stream.
    async fn take(&mut self, component: u8, datagram: &[u8], from: SocketAddr) {
        if component == 2 {
            self.take_rtcp(datagram, from);
            return;
        }
        match self.protection.kind_of(datagram) {
            Arrived::Rtp => self.take_rtp(datagram, from),
            Arrived::Rtcp => self.take_rtcp(datagram, from),
            Arrived::Dtls if self.path.knows(from) == Some(false) => {}
            Arrived::Dtls => self.handshake(Some((datagram, from))).await,
        }
    }

    fn take_rtp(&mut self, datagram: &[u8], from: SocketAddr) {
        // What does not decrypt is nobody's: it is not heard and takes no lock.
        if let Some(packet) = self.protection.open_rtp(datagram)
            && self
                .rtp_lock
                .admit_by(self.path.knows(from), from, self.path.remote, || {
                    wisesip_rtp::RtpPacket::parse(&packet).is_ok()
                })
        {
            self.heard.mark();
            let _ = self.stream.handle_rtp(&packet, Instant::now());
        }
    }

    fn take_rtcp(&mut self, datagram: &[u8], from: SocketAddr) {
        let expected = rtcp_address(self.path.remote, self.path.muxed);
        if let Some(packet) = self.protection.open_rtcp(datagram)
            && self
                .rtcp_lock
                .admit_by(self.path.knows(from), from, expected, || {
                    wisesip_rtp::parse_rtcp(&packet).is_ok()
                })
        {
            self.heard.mark();
            let _ = self.stream.handle_rtcp(&packet, Instant::now());
        }
    }

    /// Send `frame`, or the digit that is due instead, unless the end of the call has begun:
    /// then it does not count as sent either.
    async fn send(&mut self, frame: &[i16; FRAME_SAMPLES]) {
        let make = || self.protection.seal_rtp(self.stream.send_frame(frame));
        if self.path.send_rtp(&self.gate, make).await {
            self.sent.fetch_add(1, Ordering::AcqRel);
        }
    }

    async fn until(mut self, mut stopped: oneshot::Receiver<()>) -> MediaEnd {
        let mut tick = tokio::time::interval(FRAME);
        let mut rtp = [0u8; 2048];
        let mut rtcp = [0u8; 2048];
        self.begin().await;
        loop {
            tokio::select! {
                // Stopped, or the handle was dropped.
                _ = &mut stopped => break,
                Some(command) = self.commands.recv() => match command {
                    MediaCommand::Dtmf(digits) => {
                        if let Err(e) = self.stream.queue_dtmf(&digits) {
                            tracing::warn!("digits not sent: {e}");
                        }
                    }
                    MediaCommand::Direct { sending, far, keys, turn, applied } => {
                        let Change { moved, ended } =
                            Change::of(self.path.reach().ice, self.path.remote, far);
                        if let Some(keys) = keys {
                            let remote = far.map_or(self.path.remote, |new| new.remote);
                            self.protection.reinvited(&keys, moved, remote);
                        }
                        let other_port =
                            far.is_some_and(|new| self.protection.share_port(new.rtcp_mux));
                        let muxed = self.protection.is_muxed();
                        let early = self.path.direct(far, muxed, turn).await;
                        if moved || ended {
                            self.rtp_lock.release();
                        }
                        if moved || ended || other_port {
                            self.rtcp_lock.release();
                        }
                        for (component, datagram, from) in early {
                            self.take(component, &datagram, from).await;
                        }
                        self.sending = sending;
                        self.flow();
                        let _ = applied.send(Mark {
                            sent: self.sent.load(Ordering::Acquire),
                            received: self.stream.stats().received,
                            decoded: 0,
                        });
                    }
                    MediaCommand::Holding(held) => self.protection.holding(held),
                    MediaCommand::Acknowledged => {
                        self.protection.acknowledged();
                        self.path.affirm();
                    }
                    MediaCommand::Snapshot(reply) => {
                        let _ = reply.send(self.stream.stats());
                    }
                },
                _ = tick.tick() => {
                    // Before the look at the handshake: packets that wait, because we are late, are
                    // no silence of the far end.
                    for _ in 0..READS_PER_TICK {
                        let Some((n, from)) = self.path.next_waiting(&mut rtp) else {
                            break;
                        };
                        self.arrived(1, &rtp[..n], from).await;
                    }
                    for _ in 0..READS_PER_TICK {
                        let Ok(came) = self.path.kept.came.try_recv() else {
                            break;
                        };
                        self.came(came).await;
                    }
                    self.path.look_for_a_way().await;
                    self.path.keep().await;
                    self.handshake(None).await;
                    let now = Instant::now();
                    let frame = self.source.next_frame();
                    if self.flowing {
                        self.send(&frame).await;
                    }
                    let frame = self.stream.pull_frame(now);
                    let received = self.stream.frame_arrival();
                    tap_received(received, || self.sink.write(&frame));
                    let report = self.stream.poll_rtcp(now);
                    if let Some(report) = report.and_then(|r| self.protection.seal_rtcp(r)) {
                        self.path.send_rtcp(report).await;
                    }
                }
                next = self.path.next(&mut rtp, &mut rtcp) => match next {
                    Next::Datagram(1, n, from) => self.arrived(1, &rtp[..n], from).await,
                    Next::Datagram(component, n, from) => {
                        self.arrived(component, &rtcp[..n], from).await;
                    }
                    Next::Came(came) => self.came(came).await,
                },
            }
        }
        let strays = self.path.strays.load(Ordering::Relaxed);
        tokio::spawn(self.path.leave());
        self.sink.finish();
        MediaEnd {
            stats: self.stream.stats(),
            dtmf_sent: self.stream.dtmf_sent().to_string(),
            dtmf_received: self.stream.dtmf_received().to_string(),
            foreign: self.rtp_lock.foreign() + self.rtcp_lock.foreign() + strays,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::live::{tapped_at, tapped_call};
    use std::{
        net::{Ipv4Addr, Ipv6Addr},
        sync::Mutex,
    };

    /// A call of which nothing goes out ends, though it is held, or hears something.
    #[test]
    fn a_stuck_call_ends_after_the_limit_and_nothing_ends_without_one() {
        let start = Instant::now();
        let at = |seconds| start + Duration::from_secs(seconds);
        let guard = SilenceGuard::new(Duration::from_secs(30), start);
        assert_eq!(guard.deadline(None, false, None), Some(at(30)));
        assert_eq!(guard.deadline(Some(at(9)), false, None), Some(at(39)));
        assert_eq!(guard.deadline(Some(at(9)), true, None), None);
        assert_eq!(guard.deadline(Some(at(9)), true, Some(at(5))), Some(at(35)));
        assert_eq!(
            guard.deadline(Some(at(9)), false, Some(at(5))),
            Some(at(35))
        );
        assert_eq!(
            guard.deadline(Some(at(1)), false, Some(at(5))),
            Some(at(31))
        );
        let none = SilenceGuard::new(Duration::ZERO, start);
        assert_eq!(none.deadline(None, false, Some(at(5))), None);
    }

    /// Audio whose way is lost ends the call unless the video still has one. On hold a video without
    /// ICE shows nothing, and one that the far end has removed never does.
    #[test]
    fn a_call_is_stuck_when_no_stream_of_it_can_go_on() {
        let at = Instant::now();
        let lost = Standing {
            ice: true,
            stuck: Some(at),
            ..Standing::default()
        };
        let well = Standing {
            ice: true,
            ..Standing::default()
        };
        let removed = Standing {
            removed: true,
            ..Standing::default()
        };
        let stuck = |audio: &Standing, video: &Standing| {
            let watched = |stream, told: &Standing| Watched {
                told: told.clone(),
                ..Watched::new(stream, &watch::channel(told.clone()).1)
            };
            let streams = vec![
                watched(IceStream::Audio, audio),
                watched(IceStream::Video, video),
            ];
            let watch = IceWatch { streams };
            [false, true].map(|held| watch.stuck(held).is_some())
        };
        let plain = Standing::default();
        assert_eq!(stuck(&lost, &lost), [true, true]);
        assert_eq!(stuck(&lost, &well), [false, false]);
        assert_eq!(stuck(&lost, &plain), [false, true]);
        assert_eq!(stuck(&lost, &removed), [true, true]);
        assert_eq!(stuck(&plain, &lost), [false, false]);
        assert_eq!(stuck(&plain, &plain), [false, false]);
        assert_eq!(stuck(&plain, &removed), [false, false]);
    }

    /// Each change is told once, and a new pair for the audio only.
    #[test]
    fn the_app_is_told_of_each_change_of_health_and_of_the_pair_of_the_audio() {
        let port = |port| SocketAddr::from(([127, 0, 0, 1], port));
        let pair = IcePair {
            local: port(1),
            remote: port(2),
        };
        let with = |health| Standing {
            pair: Some(pair),
            health,
            ..Standing::default()
        };
        let (audio, video) = (IceStream::Audio, IceStream::Video);
        let (none, fine) = (Standing::default(), with(Health::Fine));
        assert_eq!(tell(audio, &none, &fine), [IceNews::Connected(pair)]);
        assert_eq!(tell(video, &none, &fine), []);
        let gone = with(Health::Interrupted);
        assert_eq!(tell(video, &fine, &gone), [IceNews::Interrupted(video)]);
        assert_eq!(tell(audio, &gone, &fine), [IceNews::Restored(audio)]);
        let expired = Standing {
            stuck: Some(Instant::now()),
            ..gone.clone()
        };
        assert_eq!(tell(audio, &gone, &expired), []);
        let failed = Standing {
            health: Health::Failed,
            ..Standing::default()
        };
        assert_eq!(tell(audio, &none, &failed), [IceNews::Failed(audio)]);
        let both = [IceNews::Connected(pair), IceNews::Restored(audio)];
        assert_eq!(tell(audio, &failed, &fine), both);
    }

    /// The jitter buffer keeps the first packet for 60 ms, and what follows as long: a tap is
    /// told when a frame was received, and not only when it is played.
    #[test]
    fn a_stream_starts_in_the_lower_half_of_the_sequence_numbers() {
        assert_eq!(first_sequence(u64::MAX), 0x7FFF);
        assert_eq!(first_sequence(0x1_0002), 1);
    }

    #[tokio::test]
    async fn what_waits_is_read_before_the_runtime_has_seen_it() {
        let addresses: [IpAddr; 2] = [Ipv4Addr::LOCALHOST.into(), Ipv6Addr::LOCALHOST.into()];
        let session = MediaSession::bind(addresses[0]).await.unwrap();
        let session = session.beside(Some(addresses[1]));
        let hosts = session.hosts(addresses[0]);
        let far = addresses.map(|at| std::net::UdpSocket::bind((at, 0)).unwrap());
        let far_at = far.each_ref().map(|far| far.local_addr().unwrap());
        let to = FarEnd {
            remote: far_at[0],
            rtcp_mux: false,
            ice: false,
        };
        let (path, _standing) = session.into_path("audio", to, None);
        for ((far, at), [rtp, _]) in far.iter().zip(far_at).zip(hosts) {
            far.send_to(b"now", rtp).unwrap();
            // It may be on its way for a moment. Without an `await` the runtime does not look.
            let read = (0..1000).find_map(|_| {
                std::thread::sleep(Duration::from_millis(1));
                path.next_waiting(&mut [0; 8])
            });
            assert_eq!(read, Some((3, at)));
        }

        // Behind a NAT64 it is from the address that everybody else knows. The system has one of its
        // own for sockets of IPv6 that take IPv4 too.
        let session = MediaSession::bind(Ipv6Addr::UNSPECIFIED.into())
            .await
            .unwrap();
        let known = vec!["::ffff:192.0.0.170".parse().unwrap()];
        let network = crate::Network {
            ipv4_only: Some((Duration::ZERO, known)),
            ..Default::default()
        };
        let nat64 = network.nat64(Duration::from_secs(1)).await;
        session.rtp.translate(nat64.unwrap());
        let port = session.local_port();
        let (path, _standing) = session.into_path("audio", to, None);
        far[0].send_to(b"now", (addresses[0], port)).unwrap();
        let read = (0..1000).find_map(|_| {
            std::thread::sleep(Duration::from_millis(1));
            path.next_waiting(&mut [0; 8])
        });
        assert_eq!(read, Some((3, far_at[0])));
    }

    #[tokio::test]
    async fn a_tap_is_told_when_a_frame_came_before_it_waited_in_the_jitter_buffer() {
        let local: IpAddr = "127.0.0.1".parse().unwrap();
        let [a, b] = [
            MediaSession::bind(local).await,
            MediaSession::bind(local).await,
        ];
        let (a, b) = (a.unwrap(), b.unwrap());
        let to = |port| Negotiated {
            format: AudioFormat::Pcmu,
            payload_type: 0,
            remote: SocketAddr::new(local, port),
            direction: Direction::SendRecv,
            event_payload_type: None,
            crypto: None,
            rtcp_mux: false,
            ice: None,
        };
        type Told = Vec<(Option<CallId>, Duration)>;
        let told: Arc<Mutex<Told>> = Arc::default();
        let store = told.clone();
        let tap: AudioTap = Arc::new(move |frame| {
            if frame.iter().any(|s| *s != 0) {
                let waited = tapped_at().elapsed();
                store.lock().unwrap().push((tapped_call(), waited));
            }
        });
        let (to_a, to_b) = (to(a.local_port()), to(b.local_port()));
        let sink = AudioSink::Live(tap).of_call(Some(CallId(7)));
        let b = b.start(&to_a, AudioSource::Null, sink, "b@test".into());
        let tone = AudioSource::open(&AudioSourceSpec::Tone(440)).unwrap();
        let a = a.start(&to_b, tone, AudioSink::Null, "a@test".into());
        let deadline = Instant::now() + Duration::from_secs(10);
        while told.lock().unwrap().len() < 10 {
            assert!(Instant::now() < deadline, "no sound");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        a.stop().await;
        b.stop().await;
        let told = told.lock().unwrap();
        assert!(told.iter().all(|(call, _)| *call == Some(CallId(7))));
        // Those behind it may come late and wait less.
        assert!(told[0].1 >= Duration::from_millis(60), "{told:?}");
    }
}
