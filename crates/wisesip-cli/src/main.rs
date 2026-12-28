#[cfg(feature = "e2e")]
mod chat;
mod conference;
mod encryption;
mod message;

use clap::{ArgGroup, Args, Parser, Subcommand, ValueEnum};
use std::{
    net::{Ipv4Addr, Ipv6Addr, SocketAddr},
    path::{Path, PathBuf},
    process::ExitCode,
    str::FromStr,
    sync::Arc,
    time::Duration,
};
use tokio::sync::mpsc;
use wisesip_core::{
    Account, AudioSinkSpec, AudioSourceSpec, CallError, CallOptions, CallProgress, CallReport,
    Client, DEFAULT_ANSWER_TIMEOUT, DEFAULT_MEDIA_TIMEOUT, Driver, EndReason, Ice, IcePair,
    ListenError, ListenOptions, ListenProgress, Refusal, RegisterError, SessionTimerConfig,
    TcpTransport, TlsProvider, Transport, TurnServer, UdpTransport, VideoOptions, VideoSource,
    stun::{DEFAULT_STUN_PORT, Timing, public_address_from},
};

/// The smallest session interval RFC 4028 allows on the wire.
const MIN_SE: u32 = 90;

/// RFC 8656 section 3.1, for a name that says nothing else.
const DEFAULT_TURN_TLS_PORT: u16 = 5349;

/// The most seconds a time flag takes: a day. A larger number would overflow the clock.
const MAX_SECONDS: u64 = 86_400;

/// A number of seconds, at most a day.
fn seconds(s: &str) -> Result<u64, String> {
    let seconds: u64 = s.parse().map_err(|e| format!("{s:?}: {e}"))?;
    if seconds <= MAX_SECONDS {
        Ok(seconds)
    } else {
        Err(format!("{seconds}: at most {MAX_SECONDS} seconds (a day)"))
    }
}

fn stun_server(s: &str) -> Result<(String, u16), String> {
    server_or(s, DEFAULT_STUN_PORT)
}

fn turn_tls_server(s: &str) -> Result<(String, u16), String> {
    server_or(s, DEFAULT_TURN_TLS_PORT)
}

/// `host`, `host:port`, an IPv6 address, or `[address]:port`.
fn server_or(s: &str, default_port: u16) -> Result<(String, u16), String> {
    let wrong = || format!("{s:?}: not host or host:port");
    let (host, port) = if let Some(rest) = s.strip_prefix('[') {
        let (host, port) = rest.split_once(']').ok_or_else(wrong)?;
        match port {
            "" => (host, None),
            _ => (host, Some(port.strip_prefix(':').ok_or_else(wrong)?)),
        }
    } else if s.matches(':').count() > 1 {
        (s, None)
    } else {
        s.split_once(':')
            .map_or((s, None), |(host, port)| (host, Some(port)))
    };
    let port = match port {
        None => default_port,
        Some(port) => port.parse().ok().filter(|p| *p != 0).ok_or_else(wrong)?,
    };
    if host.is_empty() {
        return Err(wrong());
    }
    Ok((host.to_owned(), port))
}

#[derive(Parser)]
#[command(name = "wisesip", about = "Headless SIP video client")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Report which test tones a WAV file holds, one line per window.
    Tones {
        file: PathBuf,
        /// Frequencies to look for, in Hz, separated by commas.
        #[arg(long, value_delimiter = ',', required = true)]
        hz: Vec<u32>,
        /// Start of the part to analyse, in milliseconds.
        #[arg(long, default_value_t = 0)]
        from_ms: u64,
        /// End of the part to analyse, in milliseconds (default: the end of the file).
        #[arg(long)]
        to_ms: Option<u64>,
        /// Length of each window, in milliseconds.
        #[arg(long, default_value_t = 500, value_parser = clap::value_parser!(u64).range(1..))]
        window_ms: u64,
    },
    /// Register several accounts on one Bridge, answer every call and merge and split them on a timetable.
    Conference(conference::ConferenceArgs),
    /// Ask a STUN server for the address this device has on the internet.
    Stun {
        /// The server as `host` or `host:port` (default port: 3478); an IPv6 address with a port
        /// goes in brackets.
        #[arg(value_parser = stun_server)]
        server: (String, u16),
    },
    /// Register an account with a SIP registrar.
    Register {
        #[arg(long)]
        user: String,
        #[arg(long)]
        password: String,
        #[arg(long)]
        domain: String,
        /// Server port (default: 5060, or 5061 for `--transport tls`).
        #[arg(long)]
        port: Option<u16>,
        #[arg(long, value_enum, default_value_t = TransportArg::Udp)]
        transport: TransportArg,
        /// PEM file of the certificate authority to trust for `--transport tls` (default: the
        /// operating system's roots).
        #[arg(long)]
        ca_file: Option<PathBuf>,
    },
    /// Register, call a target, stay in the call for a while, then hang up.
    Call {
        /// Extension or user to call.
        target: String,
        /// Seconds to stay in the call before hanging up.
        #[arg(long, value_parser = seconds)]
        duration: u64,
        /// Cancel the call if it is still unanswered this many seconds after the first
        /// provisional response.
        #[arg(long, value_parser = seconds)]
        cancel_after: Option<u64>,
        #[command(flatten)]
        account: AccountArgs,
        #[command(flatten)]
        audio: AudioArgs,
        #[command(flatten)]
        video: VideoArgs,
        #[command(flatten)]
        liveness: LivenessArgs,
        #[command(flatten)]
        dtmf: DtmfArgs,
        #[command(flatten)]
        hold: HoldArgs,
    },
    /// Register an account and send one message (a SIP MESSAGE) to a target.
    Message(message::MessageArgs),
    /// Register and chat with end-to-end encrypted text: commands on stdin, one line per event on stdout.
    Chat(ChatArgs),
    /// Register and wait for incoming calls.
    #[command(group(
        ArgGroup::new("mode")
            .required(true)
            .multiple(false)
            .args(["auto_answer", "reject"])
    ))]
    Listen {
        /// Answer every incoming call without asking.
        #[arg(long)]
        auto_answer: bool,
        /// Seconds a call rings before it is answered (with --auto-answer).
        #[arg(long, conflicts_with = "reject", default_value_t = 0, value_parser = seconds)]
        answer_after: u64,
        /// Refuse every incoming call with this status.
        #[arg(long, value_enum)]
        reject: Option<RejectArg>,
        /// Seconds a call rings before it is refused (with --reject).
        #[arg(long, conflicts_with = "auto_answer", default_value_t = 0, value_parser = seconds)]
        reject_after: u64,
        /// Exit after this many calls have ended.
        #[arg(long)]
        max_calls: Option<u32>,
        /// Take messages of this media type and print each one (repeatable). Only these types are
        /// taken, so give `text/plain` too for text. The phone then runs as a message listener:
        /// calls are declined, and `--auto-answer` is refused.
        #[arg(long)]
        accept: Vec<String>,
        #[command(flatten)]
        account: AccountArgs,
        #[command(flatten)]
        audio: AudioArgs,
        #[command(flatten)]
        video: VideoArgs,
        #[command(flatten)]
        liveness: LivenessArgs,
        #[command(flatten)]
        dtmf: DtmfArgs,
        #[command(flatten)]
        hold: HoldArgs,
    },
}

/// The statuses `listen --reject` can answer with.
#[derive(Clone, Copy, ValueEnum)]
enum RejectArg {
    #[value(name = "486")]
    Busy,
    #[value(name = "603")]
    Decline,
}

impl RejectArg {
    fn refusal(self) -> Refusal {
        match self {
            RejectArg::Busy => Refusal::Busy,
            RejectArg::Decline => Refusal::Decline,
        }
    }
}

#[derive(Args)]
struct AccountArgs {
    #[arg(long)]
    user: String,
    #[arg(long)]
    password: String,
    #[arg(long)]
    domain: String,
    /// Server port (default: 5060, or 5061 for `--transport tls`).
    #[arg(long)]
    port: Option<u16>,
    #[arg(long, value_enum, default_value_t = TransportArg::Udp)]
    transport: TransportArg,
    /// PEM file of the certificate authority to trust for `--transport tls` and `--turn-tls`
    /// (default: the operating system's roots).
    #[arg(long)]
    ca_file: Option<PathBuf>,
    #[command(flatten)]
    encryption: encryption::EncryptionArgs,
    /// Look for the way to the far end with ICE, for the audio and the video.
    #[arg(long, value_enum, default_value_t)]
    ice: IceArg,
    /// STUN server to ask for this device's public address before a call, as `host` or
    /// `host:port` (default port: 3478). Needs `--ice on`.
    #[arg(long, value_parser = stun_server)]
    stun: Option<(String, u16)>,
    #[command(flatten)]
    turn: TurnArgs,
}

#[derive(Args, Default)]
#[command(group = ArgGroup::new("turn_server").args(["turn", "turn_tcp", "turn_tls"]).multiple(true))]
struct TurnArgs {
    /// TURN server that passes media on where nothing goes directly, over UDP, as `host` or
    /// `host:port` (default port: 3478). Needs `--ice on` or `--ice relay`.
    #[arg(long, value_parser = stun_server, requires_all = ["turn_user", "turn_password"])]
    turn: Option<(String, u16)>,
    /// The same over TCP, for networks that block UDP: asked when no answer comes over UDP.
    #[arg(long, value_parser = stun_server, requires_all = ["turn_user", "turn_password"])]
    turn_tcp: Option<(String, u16)>,
    /// The same over TLS (default port: 5349). The certificate must be for this host, and from an
    /// authority in `--ca-file` or among the operating system's roots.
    #[arg(long, value_parser = turn_tls_server, requires_all = ["turn_user", "turn_password"])]
    turn_tls: Option<(String, u16)>,
    #[arg(long, requires = "turn_server")]
    turn_user: Option<String>,
    #[arg(long, requires = "turn_server")]
    turn_password: Option<String>,
}

impl TurnArgs {
    /// The first of the options that names a server.
    fn option(&self) -> Option<&'static str> {
        let options = [
            (&self.turn, "--turn"),
            (&self.turn_tcp, "--turn-tcp"),
            (&self.turn_tls, "--turn-tls"),
        ];
        let mut given = options.into_iter().filter(|(server, _)| server.is_some());
        given.next().map(|(_, option)| option)
    }

    fn servers(self) -> Vec<TurnServer> {
        let (Some(username), Some(password)) = (self.turn_user, self.turn_password) else {
            return Vec::new();
        };
        let servers = [
            (self.turn, Transport::Udp),
            (self.turn_tcp, Transport::Tcp),
            (self.turn_tls, Transport::Tls),
        ];
        let given = servers.into_iter().filter_map(|(server, transport)| {
            let (host, port) = server?;
            Some(TurnServer {
                host,
                port,
                transport,
                username: username.clone(),
                password: password.clone(),
            })
        });
        given.collect()
    }
}

#[derive(Args)]
struct ChatArgs {
    #[command(flatten)]
    account: AccountArgs,
    /// The file that holds the E2E state (created when it does not exist), sealed with the key.
    #[arg(long)]
    state: PathBuf,
    /// The environment variable that holds the key: 64 hex characters. The key is never an argument.
    #[arg(long, default_value = "WISESIP_E2E_KEY")]
    state_key_env: String,
}

#[derive(Args)]
struct AudioArgs {
    /// `null`, `tone:<hz>` or `file:<path.wav>`.
    #[arg(long, default_value = "null")]
    audio_source: String,
    /// `null` or `file:<path.wav>`.
    #[arg(long, default_value = "null")]
    audio_sink: String,
}

impl AudioArgs {
    /// The source and sink, or exit code 2 with the reason printed.
    fn specs(&self) -> Result<(AudioSourceSpec, AudioSinkSpec), ExitCode> {
        let usage = |e: wisesip_core::AudioSetupError| {
            eprintln!("{e}");
            ExitCode::from(2)
        };
        Ok((
            self.audio_source.parse().map_err(usage)?,
            self.audio_sink.parse().map_err(usage)?,
        ))
    }
}

#[derive(Args)]
struct LivenessArgs {
    /// Seconds without an RTP or RTCP packet from the far end after which the call is ended
    /// with a BYE; 0 turns it off.
    #[arg(long, default_value_t = DEFAULT_MEDIA_TIMEOUT.as_secs(), value_parser = seconds)]
    media_timeout: u64,
    /// Session interval in seconds (RFC 4028) to ask for and to take up; 0 turns the session
    /// timer off, and 1 to 89 is refused: the protocol's floor is 90.
    #[arg(long, default_value_t = DEFAULT_SESSION_EXPIRES, value_parser = session_expires_seconds)]
    session_expires: u32,
}

/// The session interval when the flag is not given.
const DEFAULT_SESSION_EXPIRES: u32 = 1800;

/// 0, or an interval of at least the 90 seconds that RFC 4028 section 4 allows.
fn session_expires_seconds(s: &str) -> Result<u32, String> {
    let seconds: u32 = s.parse().map_err(|e| format!("{s:?}: {e}"))?;
    if seconds == 0 || seconds >= MIN_SE {
        Ok(seconds)
    } else {
        Err(format!(
            "{seconds}: the session interval is 0 (off) or at least {MIN_SE} seconds"
        ))
    }
}

impl LivenessArgs {
    fn media_timeout(&self) -> Duration {
        Duration::from_secs(self.media_timeout)
    }

    /// The timer to ask for: none when the flag is 0.
    fn session_timer(&self) -> Option<SessionTimerConfig> {
        (self.session_expires > 0).then(|| SessionTimerConfig::new(self.session_expires))
    }
}

#[derive(Args)]
struct DtmfArgs {
    /// Digits to send as RFC 4733 events, from `0-9 * # A-D`.
    #[arg(long, value_parser = dtmf_digits)]
    dtmf: Option<String>,
    /// Seconds after the answer at which the digits go out.
    #[arg(long, default_value_t = 1, value_parser = seconds)]
    dtmf_at: u64,
}

/// One or more characters of `0-9 * # A-D`.
fn dtmf_digits(s: &str) -> Result<String, String> {
    if !s.is_empty()
        && s.chars()
            .all(|c| matches!(c, '0'..='9' | '*' | '#' | 'A'..='D'))
    {
        Ok(s.to_string())
    } else {
        Err(format!("{s:?}: expected one or more of 0-9 * # A-D"))
    }
}

impl DtmfArgs {
    fn digits(&self) -> String {
        self.dtmf.clone().unwrap_or_default()
    }

    fn at(&self) -> Duration {
        Duration::from_secs(self.dtmf_at)
    }
}

#[derive(Args)]
struct HoldArgs {
    /// Seconds after the answer at which we put the call on hold; without it we never do.
    #[arg(long, value_parser = seconds)]
    hold_at: Option<u64>,
    /// Seconds the call stays on hold, from the far end's 200 to our hold until our resume goes out.
    #[arg(long, default_value_t = 3, value_parser = seconds)]
    hold_for: u64,
}

impl HoldArgs {
    fn at(&self) -> Option<Duration> {
        self.hold_at.map(Duration::from_secs)
    }

    fn length(&self) -> Duration {
        Duration::from_secs(self.hold_for)
    }
}

#[derive(Args)]
struct VideoArgs {
    /// `none` (audio only) or `camera` (the synthetic test camera).
    #[arg(long, default_value = "none", value_parser = VideoSource::from_str)]
    video_source: VideoSource,
    /// A keyframe every this many pictures.
    #[arg(long, default_value_t = VideoOptions::default().keyframe_interval)]
    video_keyframe_interval: u32,
    /// Percent of received video packets to drop, from 0 to 100.
    #[arg(long, default_value_t = 0.0, value_parser = percent)]
    video_loss: f64,
    /// Seed of the generator that picks the dropped packets.
    #[arg(long, default_value_t = 0)]
    video_loss_seed: u64,
    /// Start of the loss window, in seconds of received stream time.
    #[arg(long, default_value_t = 0.0)]
    video_loss_from: f64,
    /// End of the loss window, in seconds of received stream time.
    #[arg(long, default_value_t = 0.0)]
    video_loss_until: f64,
}

/// A loss between 0 and 100 percent.
fn percent(s: &str) -> Result<f64, String> {
    s.parse::<f64>()
        .ok()
        .filter(|p| (0.0..=100.0).contains(p))
        .ok_or_else(|| format!("{s:?}: expected a percentage from 0 to 100"))
}

impl VideoArgs {
    fn options(&self) -> VideoOptions {
        VideoOptions {
            source: self.video_source,
            keyframe_interval: self.video_keyframe_interval,
            loss_percent: self.video_loss,
            loss_seed: self.video_loss_seed,
            loss_from_secs: self.video_loss_from,
            loss_until_secs: self.video_loss_until,
        }
    }
}

#[derive(Clone, Copy, Default, ValueEnum)]
enum IceArg {
    #[default]
    Off,
    On,
    /// All media through the TURN server, whose address is the only one that the far end is told.
    Relay,
}

#[derive(Clone, Copy, ValueEnum)]
enum TransportArg {
    Udp,
    Tcp,
    Tls,
}

fn ice_line(pair: IcePair) -> String {
    format!("ICE local={} remote={}", pair.local, pair.remote)
}

/// The port to connect to: the one asked for, else the transport's own (5060, 5061 for TLS).
fn port_for(port: Option<u16>, transport: TransportArg) -> u16 {
    port.unwrap_or(match transport {
        TransportArg::Tls => 5061,
        TransportArg::Udp | TransportArg::Tcp => 5060,
    })
}

/// How long the TCP connect and TLS handshake may take before the CLI gives up.
const TLS_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let cli = Cli::parse();
    match cli.command {
        Command::Tones {
            file,
            hz,
            from_ms,
            to_ms,
            window_ms,
        } => tones(&file, &hz, from_ms, to_ms, window_ms),
        Command::Stun {
            server: (host, port),
        } => match public_address_from(&host, port, Timing::default()).await {
            Ok(address) => {
                println!("public address {address}");
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("{e}");
                ExitCode::FAILURE
            }
        },
        Command::Conference(args) => conference::run(args).await,
        Command::Message(args) => message::send(args).await,
        Command::Chat(args) => chat(args).await,
        Command::Register {
            user,
            password,
            domain,
            port,
            transport,
            ca_file,
        } => {
            let account = AccountArgs {
                user,
                password,
                domain,
                port,
                transport,
                ca_file,
                encryption: Default::default(),
                ice: Default::default(),
                stun: None,
                turn: Default::default(),
            };
            register(account).await
        }
        Command::Call {
            target,
            duration,
            cancel_after,
            account,
            audio,
            video,
            liveness,
            dtmf,
            hold,
        } => match (account.transport, audio.specs()) {
            (_, Err(code)) => code,
            (_, Ok(audio)) => {
                call(
                    target,
                    (
                        Duration::from_secs(duration),
                        cancel_after.map(Duration::from_secs),
                    ),
                    (liveness.media_timeout(), liveness.session_timer()),
                    account,
                    audio,
                    video.options(),
                    (&dtmf, &hold),
                )
                .await
            }
        },
        Command::Listen {
            auto_answer,
            accept,
            account,
            ..
        } if !accept.is_empty() => {
            if auto_answer {
                eprintln!(
                    "--accept runs a message listener that declines calls: use --reject, not --auto-answer"
                );
                ExitCode::from(2)
            } else {
                message::listen(account, &accept).await
            }
        }
        Command::Listen {
            auto_answer,
            answer_after,
            reject,
            reject_after,
            max_calls,
            accept: _,
            account,
            audio,
            video,
            liveness,
            dtmf,
            hold,
        } => match audio.specs() {
            Err(code) => code,
            Ok((audio_source, audio_sink)) => {
                let options = ListenOptions {
                    auto_answer,
                    answer_after: Duration::from_secs(answer_after),
                    reject: reject.map(RejectArg::refusal),
                    reject_after: Duration::from_secs(reject_after),
                    max_calls,
                    audio_source,
                    audio_sink,
                    media_timeout: liveness.media_timeout(),
                    session_expires: liveness.session_timer(),
                    dtmf: dtmf.digits(),
                    dtmf_at: dtmf.at(),
                    hold_at: hold.at(),
                    hold_for: hold.length(),
                };
                listen(options, account, video.options()).await
            }
        },
    }
}

/// A client on the account's transport and the account itself, or the exit code for a setup
/// error: a fresh UDP socket, or a TCP connection to the registrar.
/// Print one `TONES` line per window of the WAV file: each frequency is 1 above `TONE_PRESENT`, 0
/// below `TONE_ABSENT`, and ? between. Only whole windows are reported.
fn tones(file: &Path, hz: &[u32], from_ms: u64, to_ms: Option<u64>, window_ms: u64) -> ExitCode {
    let wav = match std::fs::read(file)
        .map_err(|e| e.to_string())
        .and_then(|bytes| wisesip_audio::wav::parse(&bytes).map_err(|e| e.to_string()))
    {
        Ok(wav) => wav,
        Err(error) => {
            eprintln!("{}: {error}", file.display());
            return ExitCode::from(2);
        }
    };
    let per_ms = u64::from(wav.sample_rate) / 1000;
    let total_ms = wav.samples.len() as u64 / per_ms.max(1);
    let end_ms = to_ms.map_or(total_ms, |to| to.min(total_ms));
    let mut start = from_ms;
    while start + window_ms <= end_ms {
        let window =
            &wav.samples[(start * per_ms) as usize..((start + window_ms) * per_ms) as usize];
        let mut line = format!("TONES t={start}");
        for &tone_hz in hz {
            let power = wisesip_audio::tone::tone_power(window, tone_hz, wav.sample_rate);
            let mark = if power > wisesip_audio::tone::TONE_PRESENT {
                '1'
            } else if power < wisesip_audio::tone::TONE_ABSENT {
                '0'
            } else {
                '?'
            };
            line.push_str(&format!(" {tone_hz}={mark}"));
        }
        println!("{line}");
        start += window_ms;
    }
    ExitCode::SUCCESS
}

/// `wisesip chat`: exit 2 for a missing or bad key, a state that does not open or a connection that fails.
#[cfg(feature = "e2e")]
async fn chat(args: ChatArgs) -> ExitCode {
    let key = match std::env::var(&args.state_key_env) {
        Ok(value) => match chat::parse_key(&value) {
            Ok(key) => key,
            Err(e) => {
                eprintln!("{}: {e}", args.state_key_env);
                return ExitCode::from(2);
            }
        },
        Err(_) => {
            eprintln!("{} is not set", args.state_key_env);
            return ExitCode::from(2);
        }
    };
    let (client, account) = match connect(args.account).await {
        Ok(connected) => connected,
        Err(code) => return code,
    };
    chat::run(client, account, args.state, key).await
}

#[cfg(not(feature = "e2e"))]
async fn chat(_args: ChatArgs) -> ExitCode {
    eprintln!("no E2E plugin in this build");
    ExitCode::from(2)
}

async fn connect(args: AccountArgs) -> Result<(Client, Account), ExitCode> {
    let wrong = match (args.ice, args.turn.option()) {
        (IceArg::Off, Some(turn)) => Some(format!("{turn} needs --ice on or --ice relay")),
        (IceArg::Off | IceArg::Relay, _) if args.stun.is_some() => {
            Some("--stun needs --ice on".to_string())
        }
        (IceArg::Relay, None) => {
            Some("--ice relay needs --turn, --turn-tcp or --turn-tls".to_string())
        }
        _ => None,
    };
    if let Some(wrong) = wrong {
        eprintln!("{wrong}");
        return Err(ExitCode::from(2));
    }
    let setup = |what: &str, e: std::io::Error| {
        eprintln!("{what}: {e}");
        ExitCode::from(2)
    };
    let ca_file = args.ca_file.as_deref();
    let turn_tls = match args.turn.turn_tls {
        Some(_) => Some(tls_provider(ca_file).map_err(|e| setup("cannot use --turn-tls", e))?),
        None => None,
    };
    let transport = match args.transport {
        TransportArg::Udp => Transport::Udp,
        TransportArg::Tcp => Transport::Tcp,
        TransportArg::Tls => Transport::Tls,
    };
    let account = Account {
        outbound_proxy: None,
        user: args.user,
        password: args.password,
        domain: args.domain,
        port: port_for(args.port, args.transport),
        transport,
    };
    let driver = match transport {
        Transport::Udp => {
            let (host, port) = account.server();
            let socket = UdpTransport::bind(udp_address_for(&host, port).await)
                .await
                .map_err(|e| setup("cannot bind UDP socket", e))?;
            Driver::start(socket)
        }
        Transport::Tcp => {
            let (host, port) = account.server();
            let connection = TcpTransport::connect_host(&host, port)
                .await
                .map_err(|e| setup("cannot connect over TCP", e))?;
            Driver::start_tcp(connection)
        }
        Transport::Tls => {
            let (host, port) = account.server();
            let connection = connect_tls(&host, port, ca_file)
                .await
                .map_err(|e| setup("cannot connect over TLS", e))?;
            Driver::start_tls(connection)
        }
    };
    let ice = match args.ice {
        IceArg::Off => Ice::Off,
        IceArg::On => Ice::On,
        IceArg::Relay => Ice::RelayOnly,
    };
    let mut client = Client::new(driver).with_ice(ice);
    if let Some((host, port)) = args.stun {
        client = client.with_stun_server(host, port);
    }
    if let Some(provider) = turn_tls {
        client = client.with_turn_tls(provider);
    }
    for server in args.turn.servers() {
        client = client.with_turn_server(server);
    }
    let client = args.encryption.apply(client).map_err(|why| {
        eprintln!("{why}");
        ExitCode::from(2)
    })?;
    Ok((client, account))
}

/// What makes TLS connections, trusting `ca_file` or else the system roots.
#[cfg(feature = "tls")]
fn tls_provider(ca_file: Option<&Path>) -> std::io::Result<Arc<dyn TlsProvider>> {
    Ok(Arc::new(match ca_file {
        Some(path) => wisesip_tls_rustls::RustlsProvider::with_ca_file(path),
        None => wisesip_tls_rustls::RustlsProvider::system(),
    }?))
}

#[cfg(not(feature = "tls"))]
fn tls_provider(_ca_file: Option<&Path>) -> std::io::Result<Arc<dyn TlsProvider>> {
    Err(std::io::Error::other("no TLS provider in this build"))
}

/// Where to bind a UDP socket for the server at `host`: on IPv6 only when we have no way to an
/// address of IPv4. A name that is not found is left to whoever sends there.
async fn udp_address_for(host: &str, port: u16) -> SocketAddr {
    let found = tokio::net::lookup_host((host, port)).await;
    let found: Vec<SocketAddr> = found.map(Iterator::collect).unwrap_or_default();
    // To connect a UDP socket sends nothing, and fails without a way.
    let leads_to = |any: SocketAddr, server: SocketAddr| {
        any.is_ipv4() == server.is_ipv4()
            && std::net::UdpSocket::bind(any).is_ok_and(|socket| socket.connect(server).is_ok())
    };
    let ipv4 = SocketAddr::from((Ipv4Addr::UNSPECIFIED, 0));
    let ipv6 = SocketAddr::from((Ipv6Addr::UNSPECIFIED, 0));
    let mut each = [ipv4, ipv6].into_iter();
    let found = each.find(|any| found.iter().any(|server| leads_to(*any, *server)));
    found.unwrap_or(ipv4)
}

/// A TLS connection to the registrar, trusting `ca_file` or else the system roots. The connect
/// and handshake together get [`TLS_CONNECT_TIMEOUT`], so a stalled server cannot hang the CLI.
async fn connect_tls(
    host: &str,
    port: u16,
    ca_file: Option<&Path>,
) -> std::io::Result<wisesip_core::TlsTransport> {
    let provider = tls_provider(ca_file)?;
    tokio::time::timeout(
        TLS_CONNECT_TIMEOUT,
        wisesip_core::TlsTransport::connect_host(host, port, &*provider),
    )
    .await
    .map_err(|_| std::io::Error::new(std::io::ErrorKind::TimedOut, "timed out after 10 s"))?
}

fn print_register_error(e: &RegisterError) {
    match e {
        RegisterError::Rejected { status, reason } => {
            println!("REGISTER failed: {status} {}", one_line(reason))
        }
        RegisterError::AuthFailed { status } => {
            println!("REGISTER failed: {status} authentication failed")
        }
        other => println!("REGISTER failed: {other}"),
    }
}

async fn call(
    target: String,
    (duration, cancel_after): (Duration, Option<Duration>),
    (media_timeout, session_expires): (Duration, Option<SessionTimerConfig>),
    account: AccountArgs,
    (audio_source, audio_sink): (AudioSourceSpec, AudioSinkSpec),
    video: VideoOptions,
    (dtmf, hold): (&DtmfArgs, &HoldArgs),
) -> ExitCode {
    let (client, account) = match connect(account).await {
        Ok(connected) => connected,
        Err(code) => return code,
    };
    let options = CallOptions {
        target: target.clone(),
        duration,
        audio_source,
        audio_sink,
        media_timeout,
        dtmf: dtmf.digits(),
        dtmf_at: dtmf.at(),
        hold_at: hold.at(),
        hold_for: hold.length(),
        session_expires,
        cancel_after,
        answer_timeout: DEFAULT_ANSWER_TIMEOUT,
    };
    let (progress, mut steps) = mpsc::unbounded_channel();
    // True when one of our holds or resumes failed.
    let printer = tokio::spawn(async move {
        let mut hold_failed = false;
        while let Some(step) = steps.recv().await {
            match step {
                CallProgress::Registered { expires } => println!("REGISTERED expires={expires}"),
                CallProgress::Calling { .. } => println!("CALLING {target}"),
                CallProgress::Ringing => println!("RINGING"),
                CallProgress::Answered { format } => {
                    println!("ANSWERED codec={}", format.name());
                    println!("{}", call_answered_line(unix_ms()));
                }
                CallProgress::IceConnected(pair) => println!("{}", ice_line(pair)),
                CallProgress::IceInterrupted(stream) => println!("ICE interrupted stream={stream}"),
                CallProgress::IceFailed(stream) => println!("ICE failed stream={stream}"),
                CallProgress::IceRestored(stream) => println!("ICE restored stream={stream}"),
                CallProgress::RemoteHold => println!("REMOTE-HOLD"),
                CallProgress::RemoteResume => println!("REMOTE-RESUME"),
                CallProgress::Held => println!("HELD"),
                CallProgress::Resumed => println!("RESUMED"),
                CallProgress::HoldFailed { status } => {
                    hold_failed = true;
                    println!("HOLD FAILED {status}");
                }
                CallProgress::RefreshFailed { status } => {
                    hold_failed = true;
                    println!("{}", refresh_failed_line(status));
                }
            }
        }
        hold_failed
    });
    let result = client
        .call_with_video(account, options, video, progress)
        .await;
    client.settled().await;
    let hold_failed = printer.await.unwrap_or(false);
    match result {
        Ok(report) => {
            print_ended(&report);
            exit_after_hold(report.reason, hold_failed)
        }
        Err(e) => call_failed(e),
    }
}

/// The wall-clock time in milliseconds since the Unix epoch.
fn unix_ms() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis())
}

/// The line that says when our call was answered, on the clock `conference` prints.
fn call_answered_line(ms: u128) -> String {
    format!("CALL {ms} answered")
}

/// Say how a call that never got going ended, and the exit code for it: 0 for a call that was
/// cancelled as the flags asked, 1 for a failure nobody asked for, 2 for a usage error.
fn call_failed(error: CallError) -> ExitCode {
    match error {
        CallError::Register(e) => {
            print_register_error(&e);
            ExitCode::FAILURE
        }
        CallError::Rejected { status, reason } => {
            println!("FAILED {status} {}", one_line(&reason));
            ExitCode::FAILURE
        }
        CallError::Cancelled => {
            println!("CANCELLED");
            ExitCode::SUCCESS
        }
        CallError::HungUp => {
            println!("FAILED remote-bye");
            ExitCode::FAILURE
        }
        CallError::Timeout => {
            println!("FAILED timeout");
            ExitCode::FAILURE
        }
        CallError::Transport(e) => {
            eprintln!("transport error: {e}");
            println!("FAILED transport");
            ExitCode::FAILURE
        }
        CallError::Media(e) => {
            println!("FAILED media: {e}");
            ExitCode::FAILURE
        }
        CallError::Relay(why) => {
            println!("FAILED relay: {why}");
            ExitCode::FAILURE
        }
        CallError::InvalidCall(why) => {
            eprintln!("{why}");
            ExitCode::from(2)
        }
        CallError::Audio(e) => {
            eprintln!("{e}");
            ExitCode::from(2)
        }
    }
}

/// The exit code for a call that ended: 0 when it ended as the flags asked, 1 for an ending
/// nobody asked for (the far end went silent, or never acknowledged our answer).
fn exit_for_ending(reason: EndReason) -> ExitCode {
    match reason {
        EndReason::LocalBye | EndReason::RemoteBye => ExitCode::SUCCESS,
        EndReason::NoAck
        | EndReason::MediaTimeout
        | EndReason::SessionExpired
        | EndReason::NoMediaKeys => ExitCode::FAILURE,
    }
}

/// [`exit_for_ending`], and 1 too when one of our holds or resumes failed (`HOLD FAILED`): the
/// call did not go as the flags asked.
fn exit_after_hold(reason: EndReason, hold_failed: bool) -> ExitCode {
    if hold_failed {
        ExitCode::FAILURE
    } else {
        exit_for_ending(reason)
    }
}

/// The line for a session refresh that ended the call with `status`.
fn refresh_failed_line(status: u16) -> String {
    format!("REFRESH FAILED {status}")
}

fn print_ended(report: &CallReport) {
    println!("{}", ended_line(report));
}

/// The `ENDED` line: the audio fields, the video fields when the call had video, the hold
/// fields, the digits sent and received (`-` for none), the session fields, then the count of
/// foreign datagrams.
fn ended_line(report: &CallReport) -> String {
    report.ended_line()
}

/// The line for a call the listener refused; the caller's URI cannot break out of it.
fn rejected_line(status: u16, from: &str) -> String {
    format!("REJECTED {status} from={}", one_line(from))
}

/// The line for a call whose caller cancelled it before it was answered; the caller's URI cannot
/// break out of it.
fn cancelled_line(from: &str) -> String {
    format!("CANCELLED from={}", one_line(from))
}

/// Resolves on Ctrl-C or, on Unix, SIGTERM.
async fn stop_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        if let Ok(mut term) = signal(SignalKind::terminate()) {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = term.recv() => {}
            }
            return;
        }
    }
    let _ = tokio::signal::ctrl_c().await;
}

async fn listen(options: ListenOptions, account: AccountArgs, video: VideoOptions) -> ExitCode {
    let (client, account) = match connect(account).await {
        Ok(connected) => connected,
        Err(code) => return code,
    };
    let (progress, mut steps) = mpsc::unbounded_channel();
    // True when some call ended in a way nobody asked for.
    let printer = tokio::spawn(async move {
        let mut unwanted = false;
        let mut hold_failed = false;
        while let Some(step) = steps.recv().await {
            match step {
                ListenProgress::Registered { expires } => println!("REGISTERED expires={expires}"),
                ListenProgress::Listening => println!("LISTENING"),
                ListenProgress::Incoming { from } => {
                    println!("INCOMING from={}", one_line(&from))
                }
                ListenProgress::Answered { format } => println!("ANSWERED codec={}", format.name()),
                ListenProgress::IceConnected(pair) => println!("{}", ice_line(pair)),
                ListenProgress::IceInterrupted(stream) => {
                    println!("ICE interrupted stream={stream}")
                }
                ListenProgress::IceFailed(stream) => println!("ICE failed stream={stream}"),
                ListenProgress::IceRestored(stream) => println!("ICE restored stream={stream}"),
                ListenProgress::RemoteHold => println!("REMOTE-HOLD"),
                ListenProgress::RemoteResume => println!("REMOTE-RESUME"),
                ListenProgress::Held => println!("HELD"),
                ListenProgress::Resumed => println!("RESUMED"),
                ListenProgress::HoldFailed { status } => {
                    hold_failed = true;
                    println!("HOLD FAILED {status}");
                }
                ListenProgress::RefreshFailed { status } => {
                    hold_failed = true;
                    println!("{}", refresh_failed_line(status));
                }
                ListenProgress::Rejected { status, from } => {
                    println!("{}", rejected_line(status, &from))
                }
                ListenProgress::Cancelled { from } => println!("{}", cancelled_line(&from)),
                ListenProgress::Ended(report) => {
                    unwanted |= exit_after_hold(report.reason, hold_failed) == ExitCode::FAILURE;
                    hold_failed = false;
                    print_ended(&report);
                }
            }
        }
        unwanted
    });
    let result = client
        .listen_with_video(account, options, video, stop_signal(), progress)
        .await;
    client.settled().await;
    let unwanted = printer.await.unwrap_or(false);
    match result {
        Ok(()) if unwanted => ExitCode::FAILURE,
        Ok(()) => ExitCode::SUCCESS,
        Err(ListenError::Register(e)) => {
            print_register_error(&e);
            ExitCode::FAILURE
        }
        Err(ListenError::RegistrationLost(e)) => {
            eprintln!("{e}");
            println!("REGISTRATION LOST");
            ExitCode::FAILURE
        }
        Err(ListenError::Transport(e)) => {
            eprintln!("transport error: {e}");
            println!("FAILED transport");
            ExitCode::FAILURE
        }
        Err(ListenError::Audio(e)) => {
            eprintln!("{e}");
            ExitCode::from(2)
        }
    }
}

async fn register(account: AccountArgs) -> ExitCode {
    let (client, account) = match connect(account).await {
        Ok(connected) => connected,
        Err(code) => return code,
    };
    match client.register(account).await {
        Ok(registered) => {
            println!("REGISTERED expires={}", registered.expires);
            ExitCode::SUCCESS
        }
        Err(e) => {
            print_register_error(&e);
            ExitCode::FAILURE
        }
    }
}

/// Text from the far end, safe to print on one line of output: control characters (line
/// ends, escape sequences) become `?`, so it cannot pass for a line of ours.
fn one_line(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { '?' } else { c })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{
        Cli, Command, RejectArg, call_failed, cancelled_line, ended_line, exit_after_hold,
        exit_for_ending, one_line, port_for, refresh_failed_line, rejected_line,
    };
    use clap::Parser;
    use std::{process::ExitCode, time::Duration};
    use wisesip_core::{
        CallError, CallReport, EndReason, Refusal, SessionTimerConfig, StreamStats, VideoOptions,
        VideoReport, VideoSource, VideoStats,
    };

    const ACCOUNT: [&str; 6] = ["--user", "a", "--password", "b", "--domain", "d"];

    fn video_options(command: &[&str]) -> VideoOptions {
        let cli = Cli::try_parse_from(
            ["wisesip"]
                .into_iter()
                .chain(command.iter().copied())
                .chain(ACCOUNT),
        )
        .unwrap();
        match cli.command {
            Command::Call { video, .. } | Command::Listen { video, .. } => video.options(),
            Command::Register { .. }
            | Command::Tones { .. }
            | Command::Stun { .. }
            | Command::Conference(_)
            | Command::Message(_)
            | Command::Chat(_) => {
                panic!("this command has no video flags")
            }
        }
    }

    /// The port a register command with these flags would connect to.
    fn registered_port(flags: &[&str]) -> u16 {
        let cli = Cli::try_parse_from(
            ["wisesip", "register"]
                .into_iter()
                .chain(flags.iter().copied())
                .chain(ACCOUNT),
        )
        .unwrap();
        match cli.command {
            Command::Register {
                port, transport, ..
            } => port_for(port, transport),
            _ => panic!("not register"),
        }
    }

    #[test]
    fn a_stun_server_is_a_host_with_or_without_a_port() {
        for (given, host, port) in [
            ("stun.example.org", "stun.example.org", 3478),
            ("stun.example.org:5000", "stun.example.org", 5000),
            ("192.0.2.1", "192.0.2.1", 3478),
            ("192.0.2.1:5000", "192.0.2.1", 5000),
            ("2001:db8::1", "2001:db8::1", 3478),
            ("[2001:db8::1]", "2001:db8::1", 3478),
            ("[2001:db8::1]:5000", "2001:db8::1", 5000),
        ] {
            assert_eq!(
                super::stun_server(given),
                Ok((host.to_owned(), port)),
                "{given}"
            );
        }
    }

    #[test]
    fn the_answer_line_carries_the_time() {
        assert_eq!(
            super::call_answered_line(1700000000123),
            "CALL 1700000000123 answered"
        );
    }

    #[test]
    fn without_port_each_transport_uses_its_default_port() {
        assert_eq!(registered_port(&[]), 5060);
        assert_eq!(registered_port(&["--transport", "udp"]), 5060);
        assert_eq!(registered_port(&["--transport", "tcp"]), 5060);
        assert_eq!(registered_port(&["--transport", "tls"]), 5061);
    }

    #[test]
    fn an_explicit_port_wins_on_every_transport() {
        for transport in ["udp", "tcp", "tls"] {
            assert_eq!(
                registered_port(&["--transport", transport, "--port", "5071"]),
                5071
            );
        }
    }

    fn audio_report() -> CallReport {
        CallReport {
            reason: EndReason::LocalBye,
            duration: Duration::from_millis(3040),
            stats: StreamStats {
                sent: 150,
                received: 149,
                lost: 1,
                late: 2,
                dropped: 3,
                rtcp_sent: 4,
                rtcp_received: 5,
            },
            holds: 0,
            hold_ms: 0,
            hold_rtp_sent: 0,
            remote_holds: 0,
            remote_hold_rtp_sent: 0,
            rtp_received_after_resume: 0,
            video_decoded_after_resume: 0,
            dtmf_sent: String::new(),
            dtmf_received: String::new(),
            rtp_foreign: 0,
            session_expires: 0,
            session_refresher: wisesip_core::RefreshBy::None,
            session_refreshes_sent: 0,
            session_refreshes_received: 0,
            video: None,
        }
    }

    /// The hold fields of a report that saw no hold.
    const NO_HOLD: &str = "holds=0 hold_ms=0 hold_rtp_sent=0 remote_holds=0 \
         remote_hold_rtp_sent=0 rtp_received_after_resume=0 video_decoded_after_resume=0";

    /// The session fields of a report whose call ran no session timer.
    const NO_SESSION: &str = "session_expires=0 session_refresher=none \
         session_refreshes_sent=0 session_refreshes_received=0";

    #[test]
    fn the_session_fields_follow_the_digits_and_come_before_the_foreign_count() {
        let mut report = audio_report();
        report.session_expires = 90;
        report.session_refresher = wisesip_core::RefreshBy::Remote;
        report.session_refreshes_sent = 3;
        report.session_refreshes_received = 4;
        let line = ended_line(&report);
        assert!(
            line.ends_with(
                " dtmf_sent=- dtmf_received=- session_expires=90 session_refresher=remote \
                 session_refreshes_sent=3 session_refreshes_received=4 rtp_foreign=0"
            ),
            "{line}"
        );
        report.session_refresher = wisesip_core::RefreshBy::Local;
        assert!(ended_line(&report).contains(" session_refresher=local "));
    }

    #[test]
    fn an_expired_session_prints_its_reason_and_the_cli_exits_1() {
        let mut report = audio_report();
        report.reason = EndReason::SessionExpired;
        assert!(ended_line(&report).starts_with("ENDED reason=session-expired duration=3.0 "));
        assert_eq!(
            exit_for_ending(EndReason::SessionExpired),
            ExitCode::FAILURE
        );
        // Also when no hold failed before it.
        assert_eq!(
            exit_after_hold(EndReason::SessionExpired, false),
            ExitCode::FAILURE
        );
    }

    /// The session timer a `call` or `listen` command line asks for, or the usage error.
    fn session_timer(command: &[&str]) -> Result<Option<SessionTimerConfig>, clap::Error> {
        let cli = Cli::try_parse_from(
            ["wisesip"]
                .into_iter()
                .chain(command.iter().copied())
                .chain(ACCOUNT),
        )?;
        match cli.command {
            Command::Call { liveness, .. } | Command::Listen { liveness, .. } => {
                Ok(liveness.session_timer())
            }
            Command::Register { .. }
            | Command::Tones { .. }
            | Command::Stun { .. }
            | Command::Conference(_)
            | Command::Message(_)
            | Command::Chat(_) => {
                panic!("this command has no session timer")
            }
        }
    }

    #[test]
    fn the_session_timer_is_1800_seconds_with_min_se_90_unless_a_flag_says_otherwise() {
        let default = Some(SessionTimerConfig::new(1800));
        assert_eq!(
            session_timer(&["call", "1003", "--duration", "1"]).unwrap(),
            default
        );
        assert_eq!(
            session_timer(&["listen", "--auto-answer"]).unwrap(),
            default
        );
        assert_eq!(
            session_timer(&["call", "1003", "--duration", "1", "--session-expires", "90"]).unwrap(),
            Some(SessionTimerConfig::new(90))
        );
        assert_eq!(
            session_timer(&["listen", "--auto-answer", "--session-expires", "7200"]).unwrap(),
            Some(SessionTimerConfig::new(7200))
        );
        assert_eq!(SessionTimerConfig::new(90).min_se, 90);
    }

    #[test]
    fn a_session_expires_of_0_turns_the_timer_off() {
        assert_eq!(
            session_timer(&["call", "1003", "--duration", "1", "--session-expires", "0"]).unwrap(),
            None
        );
        assert_eq!(
            session_timer(&["listen", "--reject", "486", "--session-expires", "0"]).unwrap(),
            None
        );
    }

    #[test]
    fn a_session_expires_from_1_to_89_is_a_usage_error_with_exit_code_2() {
        for bad in ["1", "60", "89", "x", "-1"] {
            let error =
                session_timer(&["call", "1003", "--duration", "1", "--session-expires", bad])
                    .unwrap_err();
            assert_eq!(error.exit_code(), 2, "{bad}");
            let error =
                session_timer(&["listen", "--auto-answer", "--session-expires", bad]).unwrap_err();
            assert_eq!(error.exit_code(), 2, "{bad}");
        }
    }

    #[test]
    fn an_audio_only_ended_line_keeps_its_fields_and_their_order() {
        assert_eq!(
            ended_line(&audio_report()),
            format!(
                "ENDED reason=local-bye duration=3.0 rtp_sent=150 rtp_received=149 rtp_lost=1 \
                 rtp_late=2 rtp_dropped=3 rtcp_sent=4 rtcp_received=5 {NO_HOLD} \
                 dtmf_sent=- dtmf_received=- {NO_SESSION} rtp_foreign=0"
            )
        );
    }

    #[test]
    fn video_fields_follow_the_old_ones_on_the_ended_line() {
        let mut report = audio_report();
        let video = VideoReport {
            stats: VideoStats::default(),
            config: VideoOptions::default().stream_config(96, 1, "c"),
            foreign: 0,
        };
        let video_fields = video.fields();
        report.video = Some(Box::new(video));
        let old = ended_line(&audio_report());
        let old = old
            .strip_suffix(&format!(
                " {NO_HOLD} dtmf_sent=- dtmf_received=- {NO_SESSION} rtp_foreign=0"
            ))
            .unwrap();
        assert_eq!(
            ended_line(&report),
            format!(
                "{old} {video_fields} {NO_HOLD} dtmf_sent=- dtmf_received=- {NO_SESSION} \
                 rtp_foreign=0"
            )
        );
        assert!(video_fields.starts_with("video_rtp_sent=0 "));
    }

    #[test]
    fn the_digit_fields_close_the_ended_line_after_the_video_ones_and_show_a_dash_for_none() {
        assert!(ended_line(&audio_report()).ends_with(&format!(
            " rtcp_received=5 {NO_HOLD} dtmf_sent=- dtmf_received=- {NO_SESSION} rtp_foreign=0"
        )));
        let mut report = audio_report();
        report.dtmf_sent = "123#".into();
        report.dtmf_received = "*0AD".into();
        let video = VideoReport {
            stats: VideoStats::default(),
            config: VideoOptions::default().stream_config(96, 1, "c"),
            foreign: 0,
        };
        let video_fields = video.fields();
        report.video = Some(Box::new(video));
        let line = ended_line(&report);
        assert!(
            line.ends_with(&format!(
                "{video_fields} {NO_HOLD} dtmf_sent=123# dtmf_received=*0AD {NO_SESSION} \
                 rtp_foreign=0"
            )),
            "{line}"
        );
    }

    #[test]
    fn the_hold_fields_follow_the_video_ones_and_come_before_the_digits() {
        let mut report = audio_report();
        report.holds = 1;
        report.hold_ms = 3020;
        report.hold_rtp_sent = 4;
        report.remote_holds = 2;
        report.remote_hold_rtp_sent = 5;
        report.rtp_received_after_resume = 250;
        report.video_decoded_after_resume = 120;
        let video = VideoReport {
            stats: VideoStats::default(),
            config: VideoOptions::default().stream_config(96, 1, "c"),
            foreign: 0,
        };
        let video_fields = video.fields();
        report.video = Some(Box::new(video));
        let line = ended_line(&report);
        assert!(
            line.ends_with(&format!(
                "{video_fields} holds=1 hold_ms=3020 hold_rtp_sent=4 remote_holds=2 \
                 remote_hold_rtp_sent=5 rtp_received_after_resume=250 \
                 video_decoded_after_resume=120 dtmf_sent=- dtmf_received=- {NO_SESSION} \
                 rtp_foreign=0"
            )),
            "{line}"
        );
    }

    #[test]
    fn the_count_of_foreign_datagrams_is_the_last_field_of_the_ended_line() {
        let mut report = audio_report();
        report.rtp_foreign = 17;
        report.dtmf_sent = "1".into();
        let line = ended_line(&report);
        assert!(
            line.ends_with(&format!(
                " dtmf_sent=1 dtmf_received=- {NO_SESSION} rtp_foreign=17"
            )),
            "{line}"
        );
    }

    /// The digits and their time of a `call` or `listen` command line, or the usage error.
    fn dtmf(command: &[&str]) -> Result<(Option<String>, u64), clap::Error> {
        let cli = Cli::try_parse_from(
            ["wisesip"]
                .into_iter()
                .chain(command.iter().copied())
                .chain(ACCOUNT),
        )?;
        match cli.command {
            Command::Call { dtmf, .. } | Command::Listen { dtmf, .. } => {
                Ok((dtmf.dtmf.clone(), dtmf.dtmf_at))
            }
            Command::Register { .. }
            | Command::Tones { .. }
            | Command::Stun { .. }
            | Command::Conference(_)
            | Command::Message(_)
            | Command::Chat(_) => {
                panic!("this command has no digits")
            }
        }
    }

    #[test]
    fn dtmf_and_dtmf_at_are_flags_of_call_and_listen_and_the_time_defaults_to_one_second() {
        assert_eq!(
            dtmf(&["call", "1003", "--duration", "1"]).unwrap(),
            (None, 1)
        );
        assert_eq!(
            dtmf(&["call", "1003", "--duration", "1", "--dtmf", "123#"]).unwrap(),
            (Some("123#".into()), 1)
        );
        assert_eq!(
            dtmf(&[
                "listen",
                "--auto-answer",
                "--dtmf",
                "*0AD",
                "--dtmf-at",
                "9"
            ])
            .unwrap(),
            (Some("*0AD".into()), 9)
        );
    }

    #[test]
    fn digits_outside_0_9_star_hash_a_d_are_a_usage_error_with_exit_code_2() {
        for bad in ["12e", "a", "E", "1 2", "1,2", "", "#x", "١"] {
            let error = dtmf(&["call", "1003", "--duration", "1", "--dtmf", bad])
                .expect_err(&format!("{bad:?} is refused"));
            assert_eq!(error.exit_code(), 2, "{bad:?}");
            let error = dtmf(&["listen", "--auto-answer", "--dtmf", bad]).unwrap_err();
            assert_eq!(error.exit_code(), 2, "{bad:?}");
        }
        assert!(dtmf(&["call", "1003", "--duration", "1", "--dtmf-at", "x"]).is_err());
    }

    #[test]
    fn without_video_flags_the_call_is_audio_only() {
        let options = video_options(&["call", "1003", "--duration", "1"]);
        assert_eq!(options, VideoOptions::default());
        assert!(!options.enabled());
        assert!(!video_options(&["listen", "--auto-answer"]).enabled());
    }

    #[test]
    fn every_video_flag_of_call_and_listen_sets_the_option_it_names() {
        let flags = [
            "--video-source",
            "camera",
            "--video-keyframe-interval",
            "7",
            "--video-loss",
            "5",
            "--video-loss-seed",
            "42",
            "--video-loss-from",
            "1.5",
            "--video-loss-until",
            "2.5",
        ];
        let expected = VideoOptions {
            source: VideoSource::Camera,
            keyframe_interval: 7,
            loss_percent: 5.0,
            loss_seed: 42,
            loss_from_secs: 1.5,
            loss_until_secs: 2.5,
        };
        let call = [&["call", "1003", "--duration", "1"][..], &flags[..]].concat();
        assert_eq!(video_options(&call), expected);
        let listen = [&["listen", "--auto-answer"][..], &flags[..]].concat();
        assert_eq!(video_options(&listen), expected);
        // And the stream config takes each of them.
        let cfg = expected.stream_config(96, 1, "c");
        assert_eq!(
            (cfg.keyframe_interval, cfg.loss_percent, cfg.loss_seed),
            (7, 5.0, 42)
        );
        assert_eq!((cfg.loss_from_secs, cfg.loss_until_secs), (1.5, 2.5));
    }

    #[test]
    fn an_unknown_video_source_or_a_loss_beyond_100_percent_is_a_usage_error() {
        let args = |extra: &[&str]| {
            Cli::try_parse_from(
                ["wisesip", "listen", "--auto-answer"]
                    .into_iter()
                    .chain(extra.iter().copied())
                    .chain(ACCOUNT),
            )
            .is_err()
        };
        assert!(args(&["--video-source", "screen"]));
        assert!(args(&["--video-loss", "101"]));
        assert!(args(&["--video-loss", "-1"]));
        assert!(!args(&["--video-source", "none"]));
    }

    /// What `listen` was asked to do, or the usage error.
    fn listen_mode(extra: &[&str]) -> Result<(bool, u64, Option<Refusal>, u64), clap::Error> {
        let cli = Cli::try_parse_from(
            ["wisesip", "listen"]
                .into_iter()
                .chain(extra.iter().copied())
                .chain(ACCOUNT),
        )?;
        match cli.command {
            Command::Listen {
                auto_answer,
                answer_after,
                reject,
                reject_after,
                ..
            } => Ok((
                auto_answer,
                answer_after,
                reject.map(RejectArg::refusal),
                reject_after,
            )),
            _ => panic!("not a listen command"),
        }
    }

    /// The `--media-timeout` of a `call` or `listen` command line.
    fn media_timeout(command: &[&str]) -> Result<Duration, clap::Error> {
        let cli = Cli::try_parse_from(
            ["wisesip"]
                .into_iter()
                .chain(command.iter().copied())
                .chain(ACCOUNT),
        )?;
        match cli.command {
            Command::Call { liveness, .. } | Command::Listen { liveness, .. } => {
                Ok(liveness.media_timeout())
            }
            Command::Register { .. }
            | Command::Tones { .. }
            | Command::Stun { .. }
            | Command::Conference(_)
            | Command::Message(_)
            | Command::Chat(_) => {
                panic!("this command has no media timeout")
            }
        }
    }

    #[test]
    fn the_media_timeout_is_30_seconds_unless_a_flag_says_otherwise_on_call_and_listen() {
        assert_eq!(
            media_timeout(&["call", "1003", "--duration", "1"]).unwrap(),
            Duration::from_secs(30)
        );
        assert_eq!(
            media_timeout(&["listen", "--auto-answer"]).unwrap(),
            Duration::from_secs(30)
        );
        assert_eq!(
            media_timeout(&["call", "1003", "--duration", "1", "--media-timeout", "5"]).unwrap(),
            Duration::from_secs(5)
        );
        assert_eq!(
            media_timeout(&["listen", "--reject", "486", "--media-timeout", "0"]).unwrap(),
            Duration::ZERO
        );
        assert!(media_timeout(&["listen", "--auto-answer", "--media-timeout", "x"]).is_err());
    }

    #[test]
    fn a_media_timeout_prints_its_reason_and_the_cli_exits_1() {
        let mut report = audio_report();
        report.reason = EndReason::MediaTimeout;
        assert!(ended_line(&report).starts_with("ENDED reason=media-timeout duration=3.0 "));
        assert_eq!(exit_for_ending(EndReason::MediaTimeout), ExitCode::FAILURE);
        // What the flags asked for exits 0; a call nobody acknowledged is as before.
        assert_eq!(exit_for_ending(EndReason::LocalBye), ExitCode::SUCCESS);
        assert_eq!(exit_for_ending(EndReason::RemoteBye), ExitCode::SUCCESS);
        assert_eq!(exit_for_ending(EndReason::NoAck), ExitCode::FAILURE);
    }

    #[test]
    fn a_failed_hold_makes_the_exit_code_1_whatever_the_call_did_after() {
        // Ruling 4: HOLD FAILED is an ending nobody asked for, even when the call itself went
        // on to a BYE of ours or of the far end.
        for reason in [EndReason::LocalBye, EndReason::RemoteBye] {
            assert_eq!(exit_after_hold(reason, false), ExitCode::SUCCESS);
            assert_eq!(exit_after_hold(reason, true), ExitCode::FAILURE);
        }
        for reason in [EndReason::NoAck, EndReason::MediaTimeout] {
            assert_eq!(exit_after_hold(reason, false), ExitCode::FAILURE);
            assert_eq!(exit_after_hold(reason, true), ExitCode::FAILURE);
        }
    }

    #[test]
    fn listen_answers_or_refuses_and_needs_one_of_the_two() {
        assert!(listen_mode(&[]).is_err(), "neither is a usage error");
        assert_eq!(listen_mode(&["--auto-answer"]).unwrap(), (true, 0, None, 0));
        assert_eq!(
            listen_mode(&["--auto-answer", "--answer-after", "2"]).unwrap(),
            (true, 2, None, 0)
        );
        assert_eq!(
            listen_mode(&["--reject", "603", "--reject-after", "4"]).unwrap(),
            (false, 0, Some(Refusal::Decline), 4)
        );
        assert_eq!(
            listen_mode(&["--reject", "486"]).unwrap(),
            (false, 0, Some(Refusal::Busy), 0)
        );
    }

    #[test]
    fn listen_flags_that_do_not_fit_together_or_name_another_status_are_usage_errors() {
        let usage_error = |extra: &[&str]| {
            listen_mode(extra).is_err_and(|e| e.kind() != clap::error::ErrorKind::DisplayHelp)
        };
        assert!(usage_error(&["--reject", "500"]));
        assert!(usage_error(&["--auto-answer", "--reject", "486"]));
        assert!(usage_error(&["--reject", "486", "--answer-after", "1"]));
        assert!(usage_error(&["--auto-answer", "--reject-after", "1"]));
        // clap's usage errors exit with 2.
        assert_eq!(listen_mode(&[]).unwrap_err().exit_code(), 2);
    }

    #[test]
    fn a_refusal_prints_its_status_and_the_callers_uri_on_one_line() {
        assert_eq!(
            rejected_line(603, "sip:1001@h"),
            "REJECTED 603 from=sip:1001@h"
        );
        assert_eq!(
            rejected_line(486, "sip:1001@h\nENDED reason=x"),
            "REJECTED 486 from=sip:1001@h?ENDED reason=x"
        );
    }

    #[test]
    fn a_cancelled_call_prints_the_callers_uri_on_one_line() {
        assert_eq!(cancelled_line("sip:1001@h"), "CANCELLED from=sip:1001@h");
        assert_eq!(
            cancelled_line("sip:1001@h\nENDED reason=x"),
            "CANCELLED from=sip:1001@h?ENDED reason=x"
        );
    }

    /// The `--cancel-after` seconds of `wisesip call 1003 --duration 5 ...`.
    fn cancel_after(extra: &[&str]) -> Option<u64> {
        let cli = Cli::try_parse_from(
            ["wisesip", "call", "1003", "--duration", "5"]
                .into_iter()
                .chain(extra.iter().copied())
                .chain(ACCOUNT),
        )
        .unwrap();
        match cli.command {
            Command::Call { cancel_after, .. } => cancel_after,
            _ => panic!("not a call"),
        }
    }

    #[test]
    fn call_takes_cancel_after_in_seconds_and_does_not_cancel_without_it() {
        assert_eq!(cancel_after(&["--cancel-after", "1"]), Some(1));
        assert_eq!(cancel_after(&[]), None);
        assert!(
            Cli::try_parse_from(
                [
                    "wisesip",
                    "call",
                    "1003",
                    "--duration",
                    "5",
                    "--cancel-after",
                    "x"
                ]
                .into_iter()
                .chain(ACCOUNT)
            )
            .is_err()
        );
    }

    #[test]
    fn a_call_that_was_cancelled_exits_0_and_every_other_failure_exits_1() {
        // The caller did what its flags asked (ruling 4); a call nobody cancelled and that
        // failed did not.
        assert!(call_failed(CallError::Cancelled) == ExitCode::SUCCESS);
        assert!(call_failed(CallError::Timeout) == ExitCode::FAILURE);
        assert!(call_failed(CallError::HungUp) == ExitCode::FAILURE);
        let busy = CallError::Rejected {
            status: 486,
            reason: "Busy Here".into(),
        };
        assert!(call_failed(busy) == ExitCode::FAILURE);
    }

    /// Whether `call` and `listen` accept these flags.
    fn accepted(flags: &[&str]) -> [bool; 2] {
        let parse = |command: &[&str]| {
            Cli::try_parse_from(
                ["wisesip"]
                    .into_iter()
                    .chain(command.iter().copied())
                    .chain(flags.iter().copied())
                    .chain(ACCOUNT),
            )
            .is_ok()
        };
        [
            parse(&["call", "1003", "--duration", "1"]),
            parse(&["listen", "--auto-answer"]),
        ]
    }

    #[test]
    fn hold_at_and_hold_for_are_whole_seconds_on_call_and_listen() {
        assert_eq!(accepted(&["--hold-at", "3"]), [true, true]);
        assert_eq!(
            accepted(&["--hold-at", "3", "--hold-for", "5"]),
            [true, true]
        );
        assert_eq!(accepted(&["--hold-for", "0"]), [true, true]);
        for bad in [
            ["--hold-at", "x"],
            ["--hold-for", "-1"],
            ["--hold-at", "1.5"],
        ] {
            assert_eq!(accepted(&bad), [false, false], "{bad:?}");
        }
    }

    #[test]
    fn a_refresh_that_ended_the_call_prints_its_own_line_and_exits_1() {
        assert_eq!(refresh_failed_line(481), "REFRESH FAILED 481");
        assert_eq!(refresh_failed_line(408), "REFRESH FAILED 408");
        // As a failed hold does: the call did not go as the flags asked.
        assert_eq!(
            exit_after_hold(EndReason::LocalBye, true),
            ExitCode::FAILURE
        );
    }

    #[test]
    fn a_time_flag_above_a_day_is_a_usage_error_and_a_day_is_taken() {
        // Each flag with the rest of a command line that is valid without it.
        let call = ["call", "1003", "--duration", "1"];
        let listen = ["listen", "--auto-answer"];
        let reject = ["listen", "--reject", "486"];
        let flags: [(&[&str], &str); 8] = [
            (&call, "--media-timeout"),
            (&call, "--hold-at"),
            (&call, "--hold-for"),
            (&call, "--dtmf-at"),
            (&call, "--cancel-after"),
            (&listen, "--answer-after"),
            (&reject, "--reject-after"),
            (&["call", "1003"], "--duration"),
        ];
        let parse = |command: &[&str], flag: &str, value: &str| {
            Cli::try_parse_from(
                ["wisesip"]
                    .into_iter()
                    .chain(command.iter().copied())
                    .chain([flag, value])
                    .chain(ACCOUNT),
            )
            .map(|_| ())
        };
        for (command, flag) in flags {
            assert!(parse(command, flag, "86400").is_ok(), "{flag} 86400");
            for too_big in ["86401", "18446744073709551615"] {
                let error = parse(command, flag, too_big).expect_err(flag);
                assert_eq!(error.exit_code(), 2, "{flag} {too_big}");
                assert_eq!(
                    error.kind(),
                    clap::error::ErrorKind::ValueValidation,
                    "{flag} {too_big}"
                );
            }
        }
        // On listen too.
        assert!(parse(&listen, "--media-timeout", "86401").is_err());
        assert!(parse(&listen, "--hold-at", "86401").is_err());
    }

    #[test]
    fn text_from_the_far_end_cannot_start_a_line_of_its_own() {
        // A reason phrase or a From URI may carry a bare line feed or other control
        // characters; printed raw it could pass for an `ENDED` line of ours.
        assert_eq!(
            one_line("Busy\nENDED reason=remote-bye\r\x1b[2J\ttab"),
            "Busy?ENDED reason=remote-bye??[2J?tab"
        );
        assert_eq!(one_line("Not Found"), "Not Found");
    }
}
