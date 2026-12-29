//! `wisesip conference`: several accounts, each with its own Phone, on one Bridge. Every call is
//! answered; once every account has an active call the timed steps run (merge, split, hang up).
//! Each line of output carries the wall-clock time, so a recording of a far end can be cut at the
//! moments the routing changed (scripts/verify-multi-account.sh).

use super::{AccountArgs, TransportArg, connect, one_line, stop_signal, unix_ms};
use clap::Args;
use std::{
    path::PathBuf,
    process::ExitCode,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::{sync::mpsc, time::Instant};
use wisesip_audio::{stream::FRAME_SAMPLES, tone::Tone};
use wisesip_core::{
    Bridge, LegId, LegMode, Phone, PhoneConfig, PhoneEvent, PhoneHandle, PhoneMedia, VideoFeed,
};

/// How long the calls may take to all become active before the run gives up.
const CALLS_TIMEOUT: Duration = Duration::from_secs(120);
/// How long the calls may take to end after the hang-up.
const HANGUP_WAIT: Duration = Duration::from_secs(5);
/// How long the phones may take to unregister and stop.
const STOP_WAIT: Duration = Duration::from_secs(8);

#[derive(Args)]
pub struct ConferenceArgs {
    /// `<user>:<password>@<host>:<port>`; give it once per account.
    #[arg(long = "account", required = true, value_parser = AccountParser)]
    accounts: Vec<ConferenceAccount>,
    #[arg(long, value_enum, default_value_t = TransportArg::Udp)]
    transport: TransportArg,
    /// PEM file of the certificate authority to trust for `--transport tls`.
    #[arg(long)]
    ca_file: Option<PathBuf>,
    /// Frequency of the local microphone, in Hz.
    #[arg(long, default_value_t = 1000, value_parser = clap::value_parser!(u32).range(1..4000))]
    tone: u32,
    /// Milliseconds after every account's call is active at which all the calls are merged.
    #[arg(long)]
    merge_after_ms: Option<u64>,
    /// The account whose call is split from the conference (needs `--split-after-ms`).
    #[arg(long, requires = "split_after_ms")]
    split: Option<String>,
    /// Milliseconds after every account's call is active at which `--split` happens.
    #[arg(long, requires = "split")]
    split_after_ms: Option<u64>,
    /// Milliseconds after every account's call is active at which every call is hung up.
    #[arg(long)]
    hangup_after_ms: u64,
}

/// One `--account`.
#[derive(Clone, PartialEq, Eq)]
pub struct ConferenceAccount {
    user: String,
    password: String,
    host: String,
    port: u16,
}

/// `Debug` never shows the password.
impl std::fmt::Debug for ConferenceAccount {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ConferenceAccount")
            .field("user", &self.user)
            .field("password", &"<redacted>")
            .field("host", &self.host)
            .field("port", &self.port)
            .finish()
    }
}

/// The value parser of `--account`. Its refusal is a message of our own: clap's standard text for a
/// refused value repeats the value, which here holds a password.
#[derive(Clone)]
struct AccountParser;

impl clap::builder::TypedValueParser for AccountParser {
    type Value = ConferenceAccount;

    fn parse_ref(
        &self,
        cmd: &clap::Command,
        arg: Option<&clap::Arg>,
        value: &std::ffi::OsStr,
    ) -> Result<Self::Value, clap::Error> {
        let name = arg.map_or_else(|| "--account".to_string(), ToString::to_string);
        let refuse = |why: String| {
            cmd.clone().error(
                clap::error::ErrorKind::ValueValidation,
                format!("invalid value for '{name}': {why}"),
            )
        };
        let text = value
            .to_str()
            .ok_or_else(|| refuse("not valid UTF-8".to_string()))?;
        parse_account(text).map_err(refuse)
    }
}

/// `<user>:<password>@<host>:<port>`: the user ends at the first colon, the host starts after
/// the last at sign.
fn parse_account(s: &str) -> Result<ConferenceAccount, String> {
    // The text is not repeated: it holds the password.
    let bad = || "expected <user>:<password>@<host>:<port>".to_string();
    let (user, rest) = s.split_once(':').ok_or_else(bad)?;
    let (password, address) = rest.rsplit_once('@').ok_or_else(bad)?;
    let (host, port) = address.rsplit_once(':').ok_or_else(bad)?;
    let port: u16 = port.parse().map_err(|_| bad())?;
    if user.is_empty() || host.is_empty() {
        return Err(bad());
    }
    Ok(ConferenceAccount {
        user: user.to_string(),
        password: password.to_string(),
        host: host.to_string(),
        port,
    })
}

/// A timed step, counted from the moment every account's call is active.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Step {
    Merge,
    Split(String),
    Hangup,
}

/// The steps in the order they run, each with its time in milliseconds.
fn plan(args: &ConferenceArgs) -> Result<Vec<(u64, Step)>, String> {
    let mut users: Vec<&str> = args.accounts.iter().map(|a| a.user.as_str()).collect();
    users.sort_unstable();
    if let Some(pair) = users.windows(2).find(|w| w[0] == w[1]) {
        return Err(format!("account {} is given twice", pair[0]));
    }
    let mut steps = Vec::new();
    if let Some(at) = args.merge_after_ms {
        if args.accounts.len() < 2 {
            return Err("--merge-after-ms needs two accounts".to_string());
        }
        steps.push((at, Step::Merge));
    }
    if let (Some(user), Some(at)) = (&args.split, args.split_after_ms) {
        if !args.accounts.iter().any(|a| &a.user == user) {
            return Err(format!("--split {user} is not one of the accounts"));
        }
        let merged_at = args
            .merge_after_ms
            .ok_or("--split needs --merge-after-ms")?;
        if at <= merged_at {
            return Err("--split-after-ms must be after --merge-after-ms".to_string());
        }
        steps.push((at, Step::Split(user.clone())));
    }
    if let Some(&(last, _)) = steps.last()
        && args.hangup_after_ms <= last
    {
        return Err("--hangup-after-ms must be after every other step".to_string());
    }
    steps.push((args.hangup_after_ms, Step::Hangup));
    Ok(steps)
}

/// A call that was active and ends before any hang-up was started: the far end hung up early.
fn ended_early(was_active: bool, hang_up_started: bool) -> bool {
    was_active && !hang_up_started
}

fn mode_name(mode: LegMode) -> &'static str {
    match mode {
        LegMode::Idle => "idle",
        LegMode::Held => "held",
        LegMode::Private => "private",
        LegMode::Merged => "merged",
    }
}

/// A line of output: `CONFERENCE <unix_ms> <what>`.
fn line(ms: u128, what: &str) -> String {
    format!("CONFERENCE {ms} {what}")
}

fn say(what: &str) {
    println!("{}", line(unix_ms(), what));
}

struct Member {
    user: String,
    leg: LegId,
    phone: PhoneHandle,
    active: bool,
    stopped: bool,
}

type Tagged = (usize, PhoneEvent, Vec<(LegId, LegMode)>);

/// Print the changes of mode the Bridge returned.
fn say_modes(members: &[Member], changes: &[(LegId, LegMode)]) {
    for (leg, mode) in changes {
        if let Some(m) = members.iter().find(|m| m.leg == *leg) {
            say(&format!("leg {} {}", m.user, mode_name(*mode)));
        }
    }
}

pub async fn run(args: ConferenceArgs) -> ExitCode {
    let steps = match plan(&args) {
        Ok(steps) => steps,
        Err(why) => {
            eprintln!("{why}");
            return ExitCode::from(2);
        }
    };
    let bridge = Bridge::new(Arc::new(|_| {}));
    let _clock = bridge.start_clock();
    let running = Arc::new(AtomicBool::new(true));
    let pump = {
        let (running, feed, hz) = (running.clone(), bridge.microphone(), args.tone);
        std::thread::spawn(move || {
            let mut tone = Tone::new(hz, 8000, 8000);
            let mut next = std::time::Instant::now();
            while running.load(Ordering::SeqCst) {
                let mut frame = [0i16; FRAME_SAMPLES];
                tone.fill(&mut frame);
                feed.push(&frame);
                next += Duration::from_millis(20);
                std::thread::sleep(next.saturating_duration_since(std::time::Instant::now()));
            }
        })
    };
    let code = drive(&args, steps, &bridge).await;
    running.store(false, Ordering::SeqCst);
    let _ = pump.join();
    code
}

async fn drive(args: &ConferenceArgs, steps: Vec<(u64, Step)>, bridge: &Bridge) -> ExitCode {
    let (tx, mut rx) = mpsc::unbounded_channel::<Tagged>();
    let mut members: Vec<Member> = Vec::new();
    for (i, spec) in args.accounts.iter().enumerate() {
        let account = AccountArgs {
            user: spec.user.clone(),
            password: spec.password.clone(),
            domain: spec.host.clone(),
            port: Some(spec.port),
            transport: args.transport,
            ca_file: args.ca_file.clone(),
            encryption: Default::default(),
            ice: Default::default(),
            stun: None,
            turn: Default::default(),
        };
        let (client, account) = match connect(account).await {
            Ok(connected) => connected,
            Err(code) => {
                stop_all(&members);
                return code;
            }
        };
        let leg = bridge.add_leg();
        let media = PhoneMedia {
            audio_feed: leg.feed.clone(),
            audio_tap: Some(leg.tap.clone()),
            video_feed: VideoFeed::new(),
            video_tap: None,
        };
        let (phone, mut events) = Phone::start(
            client,
            PhoneConfig {
                account,
                media_timeout: wisesip_core::DEFAULT_MEDIA_TIMEOUT,
                answer_timeout: wisesip_core::DEFAULT_ANSWER_TIMEOUT,
                session_expires: None,
                message_types: wisesip_core::default_message_types(),
            },
            media,
        );
        bridge.attach(leg.id, phone.clone());
        // The Bridge sees each event of its phone before the event is reported, so a line for
        // the event comes before the lines for the routing it caused.
        let (bridge, tx, leg_id) = (bridge.clone(), tx.clone(), leg.id);
        tokio::spawn(async move {
            while let Some(event) = events.recv().await {
                let changes = bridge.phone_event(leg_id, &event);
                if tx.send((i, event, changes)).is_err() {
                    break;
                }
            }
        });
        members.push(Member {
            user: spec.user.clone(),
            leg: leg.id,
            phone,
            active: false,
            stopped: false,
        });
    }
    drop(tx);

    let started = Instant::now();
    let mut pending = steps.into_iter().collect::<std::collections::VecDeque<_>>();
    let mut t0: Option<Instant> = None;
    let mut hangup_deadline: Option<Instant> = None;
    let mut stop_deadline: Option<Instant> = None;
    let mut failed = false;
    let mut signalled = false;
    let stop = stop_signal();
    tokio::pin!(stop);
    loop {
        let next = [
            t0.and_then(|t| {
                pending
                    .front()
                    .map(|(ms, _)| t + Duration::from_millis(*ms))
            }),
            hangup_deadline,
            stop_deadline,
            t0.is_none().then_some(started + CALLS_TIMEOUT),
        ]
        .into_iter()
        .flatten()
        .min();
        let timer = async {
            match next {
                Some(at) => tokio::time::sleep_until(at).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            () = &mut stop, if !signalled => {
                signalled = true;
                pending.clear();
                hang_up_all(&members);
                hangup_deadline = Some(Instant::now() + HANGUP_WAIT);
            }
            tagged = rx.recv() => {
                let Some((i, event, changes)) = tagged else { break };
                match &event {
                    PhoneEvent::Registered { .. } => say(&format!("registered {}", members[i].user)),
                    PhoneEvent::RegistrationFailed { reason, .. }
                    | PhoneEvent::RegistrationLost { reason } => {
                        say(&format!("registration failed {} {}", members[i].user, one_line(reason)));
                        failed = true;
                        pending.clear();
                        hang_up_all(&members);
                        hangup_deadline = Some(Instant::now() + HANGUP_WAIT);
                    }
                    PhoneEvent::Incoming { call, .. } => {
                        if let Err(e) = members[i].phone.answer(*call, false) {
                            eprintln!("{}: cannot answer: {e:?}", members[i].user);
                        }
                    }
                    PhoneEvent::Answered { .. } => {
                        members[i].active = true;
                        say(&format!("call {} active", members[i].user));
                    }
                    PhoneEvent::Ended { .. } => {
                        let early = ended_early(members[i].active, hangup_deadline.is_some() || stop_deadline.is_some());
                        members[i].active = false;
                        say(&format!("call {} ended", members[i].user));
                        if early {
                            say(&format!("ended-early {}", members[i].user));
                            failed = true;
                            pending.clear();
                            hang_up_all(&members);
                            hangup_deadline = Some(Instant::now() + HANGUP_WAIT);
                        }
                    }
                    PhoneEvent::Stopped => members[i].stopped = true,
                    _ => {}
                }
                say_modes(&members, &changes);
                if t0.is_none() && members.iter().all(|m| m.active) {
                    t0 = Some(Instant::now());
                }
                if stop_deadline.is_some() && members.iter().all(|m| m.stopped) {
                    break;
                }
            }
            () = timer => {
                let now = Instant::now();
                if t0.is_none() && now >= started + CALLS_TIMEOUT {
                    say("calls did not all become active");
                    failed = true;
                    hang_up_all(&members);
                    hangup_deadline = Some(now + HANGUP_WAIT);
                    // Nothing is waited for any more: go on to stopping the phones.
                    t0 = Some(now);
                    pending.clear();
                }
                while let (Some(t), Some((ms, _))) = (t0, pending.front()) {
                    if now < t + Duration::from_millis(*ms) {
                        break;
                    }
                    let (_, step) = pending.pop_front().expect("front was Some");
                    failed |= !run_step(step, &members, bridge);
                    if pending.is_empty() {
                        hangup_deadline = Some(now + HANGUP_WAIT);
                    }
                }
                if stop_deadline.is_some_and(|at| now >= at) {
                    say("phones did not stop in time");
                    failed = true;
                    break;
                }
            }
        }
        if stop_deadline.is_none()
            && (hangup_deadline.is_some_and(|at| Instant::now() >= at)
                || (hangup_deadline.is_some() && members.iter().all(|m| !m.active)))
        {
            stop_all(&members);
            stop_deadline = Some(Instant::now() + STOP_WAIT);
            hangup_deadline = None;
        }
    }
    if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

/// Do one step; false when it failed.
fn run_step(step: Step, members: &[Member], bridge: &Bridge) -> bool {
    match step {
        Step::Merge => {
            let legs: Vec<LegId> = members.iter().map(|m| m.leg).collect();
            match bridge.merge(&legs) {
                Ok(changes) => {
                    say_modes(members, &changes);
                    say("merged");
                    true
                }
                Err(e) => {
                    say(&format!("merge failed {e:?}"));
                    false
                }
            }
        }
        Step::Split(user) => {
            let Some(member) = members.iter().find(|m| m.user == user) else {
                return false;
            };
            match bridge.split(member.leg) {
                Ok(changes) => {
                    say_modes(members, &changes);
                    say(&format!("split {user}"));
                    true
                }
                Err(e) => {
                    say(&format!("split failed {user} {e:?}"));
                    false
                }
            }
        }
        Step::Hangup => {
            hang_up_all(members);
            true
        }
    }
}

/// True the first time it is called with this flag: the hang-up is announced once.
fn first_hang_up(announced: &AtomicBool) -> bool {
    !announced.swap(true, Ordering::SeqCst)
}

static HANG_UP_ANNOUNCED: AtomicBool = AtomicBool::new(false);

/// Hang up every call. The first time, print `hanging-up` before the first hang-up: the judge ends the last phase there.
fn hang_up_all(members: &[Member]) {
    if first_hang_up(&HANG_UP_ANNOUNCED) {
        say("hanging-up");
    }
    for m in members {
        if let Some(call) = m.phone.current_call() {
            let _ = m.phone.hang_up(call);
        }
    }
}

fn stop_all(members: &[Member]) {
    for m in members {
        m.phone.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ConferenceAccount, Step, ended_early, first_hang_up, line, mode_name, parse_account, plan,
    };
    use crate::{Cli, Command};
    use clap::Parser;
    use std::sync::atomic::AtomicBool;
    use wisesip_core::LegMode;

    fn args(flags: &[&str]) -> Result<super::ConferenceArgs, String> {
        let base = [
            "wisesip",
            "conference",
            "--account",
            "1101:pw@127.0.0.1:5070",
            "--account",
            "1102:pw@127.0.0.1:5070",
        ];
        match Cli::try_parse_from(base.iter().chain(flags.iter())) {
            Ok(Cli {
                command: Command::Conference(a),
            }) => Ok(a),
            Ok(_) => Err("not conference".into()),
            Err(e) => Err(e.to_string()),
        }
    }

    #[test]
    fn an_account_is_user_password_host_port() {
        assert_eq!(
            parse_account("1101:p:w@x@pbx.example:5070"),
            Ok(ConferenceAccount {
                user: "1101".into(),
                password: "p:w@x".into(),
                host: "pbx.example".into(),
                port: 5070
            })
        );
        for bad in [
            "",
            "1101",
            "1101:pw",
            "1101:pw@host",
            "1101:pw@host:x",
            ":pw@h:1",
            "1101:pw@:5070",
        ] {
            assert!(parse_account(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_refused_account_does_not_echo_the_password() {
        const SECRET: &str = "s3cr3t-pw";
        for bad in [
            format!("1101:{SECRET}"),
            format!("1101:{SECRET}@host"),
            format!("1101:{SECRET}@host:x"),
            format!(":{SECRET}@h:1"),
            format!("1101:{SECRET}@:5070"),
        ] {
            let own = parse_account(&bad).unwrap_err();
            assert!(!own.contains(SECRET), "parse_account echoes it: {own}");
            let shown = Cli::try_parse_from(["wisesip", "conference", "--account", bad.as_str()])
                .err()
                .expect("refused")
                .to_string();
            assert!(
                !shown.contains(SECRET),
                "the command line error echoes it: {shown}"
            );
            assert!(shown.contains("--account"), "{shown}");
        }
    }

    #[test]
    fn debug_of_an_account_redacts_the_password() {
        let account = parse_account("1101:s3cr3t-pw@pbx.example:5070").unwrap();
        let shown = format!("{account:?} {:?}", vec![account.clone()]);
        assert!(!shown.contains("s3cr3t-pw"), "{shown}");
        assert!(
            shown.contains("1101") && shown.contains("pbx.example"),
            "{shown}"
        );
    }

    #[test]
    fn the_steps_run_in_time_order_and_bad_timings_are_refused() {
        let steps = plan(
            &args(&[
                "--merge-after-ms",
                "4000",
                "--split",
                "1102",
                "--split-after-ms",
                "8000",
                "--hangup-after-ms",
                "12000",
            ])
            .unwrap(),
        )
        .unwrap();
        assert_eq!(
            steps,
            vec![
                (4000, Step::Merge),
                (8000, Step::Split("1102".into())),
                (12000, Step::Hangup)
            ]
        );
        let refused = |flags: &[&str]| args(flags).and_then(|a| plan(&a));
        assert!(
            refused(&["--hangup-after-ms", "1000", "--split", "1102"]).is_err(),
            "split without its time"
        );
        assert!(
            refused(&[
                "--merge-after-ms",
                "4000",
                "--split",
                "1109",
                "--split-after-ms",
                "8000",
                "--hangup-after-ms",
                "12000"
            ])
            .is_err(),
            "unknown split account"
        );
        assert!(
            refused(&[
                "--merge-after-ms",
                "4000",
                "--split",
                "1102",
                "--split-after-ms",
                "3000",
                "--hangup-after-ms",
                "12000"
            ])
            .is_err(),
            "split before merge"
        );
        assert!(
            refused(&["--merge-after-ms", "4000", "--hangup-after-ms", "4000"]).is_err(),
            "hangup not last"
        );
        assert!(
            refused(&[
                "--split",
                "1102",
                "--split-after-ms",
                "3000",
                "--hangup-after-ms",
                "12000"
            ])
            .is_err(),
            "split without merge"
        );
        assert!(args(&[]).is_err(), "hangup time is required");
    }

    #[test]
    fn a_call_that_ends_before_the_hang_up_is_early() {
        assert!(ended_early(true, false));
        assert!(!ended_early(true, true), "our own hang-up");
        assert!(!ended_early(false, false), "never active");
        assert_eq!(line(5, "ended-early 1101"), "CONFERENCE 5 ended-early 1101");
    }

    #[test]
    fn the_hang_up_is_announced_once() {
        let announced = AtomicBool::new(false);
        assert!(first_hang_up(&announced), "the first hang-up is announced");
        assert!(!first_hang_up(&announced), "a later one is not");
        assert_eq!(line(7, "hanging-up"), "CONFERENCE 7 hanging-up");
    }

    #[test]
    fn every_line_carries_the_time_and_the_leg_modes_have_their_words() {
        assert_eq!(
            line(1700000000123, "leg 1101 held"),
            "CONFERENCE 1700000000123 leg 1101 held"
        );
        let words: Vec<_> = [
            LegMode::Idle,
            LegMode::Held,
            LegMode::Private,
            LegMode::Merged,
        ]
        .map(mode_name)
        .to_vec();
        assert_eq!(words, ["idle", "held", "private", "merged"]);
    }
}
