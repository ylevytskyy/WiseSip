//! `wisesip chat`: end-to-end encrypted text on the command line.
//!
//! This file takes nothing from the rest of the binary (the `chat_lines` test includes it).

use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    process::ExitCode,
    time::Duration,
};
use tokio::sync::mpsc;
use wisesip_core::peer::registrar_peer;
use wisesip_core::{
    Account, AudioFeed, Client, DEFAULT_ANSWER_TIMEOUT, DEFAULT_MEDIA_TIMEOUT, E2E_MESSAGE_TYPES,
    E2E_PENDING_MAX, E2eEngine, E2eEvent, E2eMessageId, IdentityKey, Phone, PhoneConfig,
    PhoneEvent, PhoneMedia, SecureEvent, SecurePhone, VideoFeed, default_message_types,
};
use wisesip_e2e_vodozemac::VodozemacCipher;
use wisesip_sip::pager::MediaType;

/// `text` as a JSON string literal; non-ASCII characters stay as they are.
fn json_string(text: &str) -> String {
    let mut out = String::from('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Text from the far end that sits on one line unquoted: control characters become `?`.
fn one_line(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { '?' } else { c })
        .collect()
}

fn id(message: &E2eMessageId) -> u64 {
    message.0
}

/// The line an engine event prints, or none for an event that is not told (`StateChanged`).
pub fn event_line(event: &E2eEvent) -> Option<String> {
    Some(match event {
        E2eEvent::TextReceived {
            from,
            message,
            text,
        } => format!(
            "TEXT from={} id={} {}",
            one_line(from),
            id(message),
            json_string(text)
        ),
        E2eEvent::Sent { message, status } => format!("SENT {} {status}", id(message)),
        E2eEvent::Delivered { message } => format!("DELIVERED {}", id(message)),
        E2eEvent::Failed { message, reason } => {
            format!("FAILED {} {}", id(message), json_string(reason))
        }
        E2eEvent::PeerTrusted {
            peer,
            safety_number,
            ..
        } => format!("TRUSTED {} {}", one_line(peer), one_line(safety_number)),
        E2eEvent::KeyChanged {
            peer,
            safety_number,
            ..
        } => format!("KEYCHANGED {} {}", one_line(peer), one_line(safety_number)),
        E2eEvent::Undecryptable { from } => format!("UNDECRYPTABLE {}", one_line(from)),
        E2eEvent::StateChanged => return None,
    })
}

/// What a line on stdin asks for.
#[derive(PartialEq, Eq)]
pub enum Command {
    Send { to: String, text: String },
    Accept { peer: String, number: String },
    Reject { peer: String, number: String },
    Safety { peer: String },
    Quit,
}

/// `Debug` leaves the text of a send out: a `{:?}` or a failing `assert_eq!` must not print plaintext.
impl std::fmt::Debug for Command {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Command::Send { to, .. } => f
                .debug_struct("Send")
                .field("to", to)
                .field("text", &"<omitted>")
                .finish(),
            Command::Accept { peer, number } => f
                .debug_struct("Accept")
                .field("peer", peer)
                .field("number", number)
                .finish(),
            Command::Reject { peer, number } => f
                .debug_struct("Reject")
                .field("peer", peer)
                .field("number", number)
                .finish(),
            Command::Safety { peer } => f.debug_struct("Safety").field("peer", peer).finish(),
            Command::Quit => f.write_str("Quit"),
        }
    }
}

/// One command line: `SEND <to> <text>`, `ACCEPT <peer> <safety number>`, `REJECT <peer> <safety
/// number>`, `SAFETY <peer>` or `QUIT`. The text and the safety number are the rest of the line.
pub fn parse_command(line: &str) -> Result<Command, String> {
    let line = line.strip_suffix('\n').unwrap_or(line);
    let line = line.strip_suffix('\r').unwrap_or(line);
    let mut words = line.splitn(3, ' ');
    let name = words.next().unwrap_or_default();
    let first = words.next().filter(|w| !w.is_empty());
    let rest = words.next().map(str::trim).filter(|w| !w.is_empty());
    match (name, first, rest) {
        ("SEND", Some(to), Some(text)) => Ok(Command::Send {
            to: to.into(),
            text: words_after(line, 2).unwrap_or(text).into(),
        }),
        ("ACCEPT", Some(peer), Some(number)) => Ok(Command::Accept {
            peer: peer.into(),
            number: number.into(),
        }),
        ("REJECT", Some(peer), Some(number)) => Ok(Command::Reject {
            peer: peer.into(),
            number: number.into(),
        }),
        ("SAFETY", Some(peer), None) => Ok(Command::Safety { peer: peer.into() }),
        ("QUIT", None, None) => Ok(Command::Quit),
        ("SEND" | "ACCEPT" | "REJECT" | "SAFETY" | "QUIT", ..) => {
            Err(format!("incomplete command {name}"))
        }
        _ => Err("unknown command".into()),
    }
}

/// What follows the first `n` single-space separators of `line`, unchanged (a text keeps its own
/// spaces, also at its end).
fn words_after(line: &str, n: usize) -> Option<&str> {
    let mut rest = line;
    for _ in 0..n {
        rest = &rest[rest.find(' ')? + 1..];
    }
    Some(rest)
}

pub fn error_line(reason: &str) -> String {
    format!("ERROR {}", json_string(reason))
}

pub fn safety_line(peer: &str, number: Option<&str>) -> String {
    format!("SAFETY {} {}", one_line(peer), number.unwrap_or("none"))
}

/// The 32-byte state key from its 64 hex characters. The refusal never holds the value.
pub fn parse_key(value: &str) -> Result<[u8; 32], String> {
    let refused = || "the E2E key must be 64 hex characters (0-9, a-f)".to_string();
    let bytes = value.as_bytes();
    if bytes.len() != 64 || !bytes.iter().all(u8::is_ascii_hexdigit) {
        return Err(refused());
    }
    let mut key = [0u8; 32];
    for (out, pair) in key.iter_mut().zip(bytes.chunks(2)) {
        let digits = std::str::from_utf8(pair).map_err(|_| refused())?;
        *out = u8::from_str_radix(digits, 16).map_err(|_| refused())?;
    }
    Ok(key)
}

/// Replace the file at `path` with `bytes` so that a crash leaves the old file or the new one:
/// a temporary file in the same directory, written and fsynced, then renamed over `path`
/// (and the directory fsynced).
pub fn save_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "no file name"))?;
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let temp = dir.join(format!(
        ".{}.tmp{}",
        name.to_string_lossy(),
        std::process::id()
    ));
    let _ = fs::remove_file(&temp);
    let written = (|| {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut file = options.open(&temp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp, path)
    })();
    match written {
        Ok(()) => {
            if let Ok(dir) = File::open(dir) {
                let _ = dir.sync_all();
            }
            Ok(())
        }
        Err(e) => {
            let _ = fs::remove_file(&temp);
            Err(e)
        }
    }
}

/// The engine from `path` (sealed with `key`), or a new one, saved at once, when there is no file.
/// A file that does not open is an error: it is never overwritten.
fn load_engine(path: &Path, key: &[u8; 32], domain: &str) -> Result<E2eEngine, String> {
    match fs::read(path) {
        Ok(blob) => {
            let (cipher, extra) = VodozemacCipher::import(&blob, key)
                .map_err(|e| format!("cannot open the E2E state {}: {e:?}", path.display()))?;
            E2eEngine::import(Box::new(cipher), &extra, domain)
                .map_err(|e| format!("cannot open the E2E state {}: {e:?}", path.display()))
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            let engine = E2eEngine::new(Box::new(VodozemacCipher::new()), domain);
            save_atomic(path, &engine.export(key))
                .map_err(|e| format!("cannot save the E2E state {}: {e}", path.display()))?;
            Ok(engine)
        }
        Err(e) => Err(format!("cannot read the E2E state {}: {e}", path.display())),
    }
}

/// The identities a `KEYCHANGED` line named and nobody has accepted or rejected yet, oldest first.
/// Each peer keeps at most [`E2E_PENDING_MAX`], the number the Core keeps: the oldest is dropped.
#[derive(Default)]
pub struct Pending {
    list: Vec<(String, String, IdentityKey)>,
}

impl Pending {
    pub fn insert(&mut self, peer: &str, number: &str, identity: IdentityKey) {
        self.remove(peer, number);
        self.list.push((peer.into(), number.into(), identity));
        let of_peer = |p: &String| p == peer;
        while self.list.iter().filter(|(p, ..)| of_peer(p)).count() > E2E_PENDING_MAX {
            if let Some(oldest) = self.list.iter().position(|(p, ..)| of_peer(p)) {
                self.list.remove(oldest);
            }
        }
    }

    /// The identity a `KEYCHANGED` line named, by peer (any host: only the user counts) and safety number.
    pub fn find(&self, peer: &str, number: &str) -> Option<(String, IdentityKey)> {
        self.list.iter().find_map(|(p, n, identity)| {
            // The host of a peer is ignored: both names go to the same domain.
            let same_peer = registrar_peer(p, "host").ok().is_some_and(|stored| {
                registrar_peer(peer, "host").is_ok_and(|typed| typed == stored)
            });
            (same_peer && n == number).then(|| (p.clone(), *identity))
        })
    }

    pub fn remove(&mut self, peer: &str, number: &str) {
        self.list.retain(|(p, n, _)| !(p == peer && n == number));
    }
}

/// Register, load or create the state, and chat until `QUIT` or the end of stdin. Exit 0 after a
/// clean stop, 1 when the registration fails, 2 on a setup error.
pub async fn run(client: Client, account: Account, state: PathBuf, key: [u8; 32]) -> ExitCode {
    let engine = match load_engine(&state, &key, &account.domain) {
        Ok(engine) => engine,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(2);
        }
    };
    let mut message_types = default_message_types();
    for kind in E2E_MESSAGE_TYPES {
        if let Ok(kind) = MediaType::parse(kind) {
            message_types.push(kind);
        }
    }
    let media = PhoneMedia {
        audio_feed: AudioFeed::new(),
        audio_tap: None,
        video_feed: VideoFeed::new(),
        video_tap: None,
    };
    let config = PhoneConfig {
        account,
        media_timeout: DEFAULT_MEDIA_TIMEOUT,
        answer_timeout: DEFAULT_ANSWER_TIMEOUT,
        session_expires: None,
        message_types,
    };
    let (handle, events) = Phone::start(client, config, media);
    // Every StateChanged is saved here, before the phone sends anything that came after it. A state
    // that cannot be saved ends the process: going on would lose the ratchet.
    let save = {
        let state = state.clone();
        Box::new(move |engine: &E2eEngine| {
            if let Err(e) = save_atomic(&state, &engine.export(&key)) {
                println!("{}", error_line(&format!("state not saved: {e}")));
                std::process::exit(1);
            }
        })
    };
    let (secure, mut secure_events) = match SecurePhone::start(handle.clone(), events, engine, save)
    {
        Ok(started) => started,
        Err(e) => {
            eprintln!("cannot start E2E: {e:?}");
            return ExitCode::from(2);
        }
    };

    let (lines_tx, mut lines) = mpsc::unbounded_channel::<String>();
    std::thread::spawn(move || {
        for line in io::stdin().lines() {
            let Ok(line) = line else { break };
            if lines_tx.send(line).is_err() {
                return;
            }
        }
        let _ = lines_tx.send("QUIT".into());
    });

    let mut pending = Pending::default();
    let mut code = ExitCode::SUCCESS;
    let mut stopping = false;
    let deadline = tokio::time::sleep(Duration::from_secs(3_600 * 24 * 365));
    tokio::pin!(deadline);
    loop {
        tokio::select! {
            () = &mut deadline, if stopping => break,
            line = lines.recv(), if !stopping => {
                let Some(line) = line else { continue };
                match parse_command(&line) {
                    Err(reason) => println!("{}", error_line(&reason)),
                    Ok(Command::Quit) => {
                        stopping = true;
                        handle.stop();
                        deadline.as_mut().reset(tokio::time::Instant::now() + Duration::from_secs(5));
                    }
                    Ok(Command::Send { to, text }) => {
                        if let Err(e) = secure.send_text(&to, &text) {
                            println!("{}", error_line(&e.to_string()));
                        }
                    }
                    Ok(Command::Safety { peer }) => {
                        println!("{}", safety_line(&peer, secure.safety_number(&peer).as_deref()));
                    }
                    Ok(Command::Accept { peer, number }) => {
                        match pending.find(&peer, &number) {
                            None => println!("{}", error_line("no pending identity with that safety number")),
                            Some((full, identity)) => match secure.accept_identity(&full, &identity) {
                                Ok(()) => { pending.remove(&full, &number); }
                                Err(e) => println!("{}", error_line(&e.to_string())),
                            },
                        }
                    }
                    Ok(Command::Reject { peer, number }) => {
                        match pending.find(&peer, &number) {
                            None => println!("{}", error_line("no pending identity with that safety number")),
                            Some((full, identity)) => match secure.reject_identity(&full, &identity) {
                                Ok(()) => { pending.remove(&full, &number); }
                                Err(e) => println!("{}", error_line(&e.to_string())),
                            },
                        }
                    }
                }
            }
            event = secure_events.recv() => {
                let Some(event) = event else { break };
                match event {
                    SecureEvent::E2e(event) => {
                        if let E2eEvent::KeyChanged { peer, identity, safety_number } = &event {
                            pending.insert(peer, safety_number, *identity);
                        }
                        if let Some(line) = event_line(&event) {
                            println!("{line}");
                        }
                    }
                    SecureEvent::Phone(PhoneEvent::Registered { expires }) => {
                        println!("REGISTERED expires={expires}");
                    }
                    SecureEvent::Phone(PhoneEvent::RegistrationFailed { status, reason }) => {
                        let status = status.map_or("none".to_string(), |s| s.to_string());
                        println!("REGISTER failed: {status} {}", one_line(&reason));
                        code = ExitCode::FAILURE;
                    }
                    SecureEvent::Phone(PhoneEvent::RegistrationLost { .. }) => {
                        println!("REGISTRATION LOST");
                        code = ExitCode::FAILURE;
                    }
                    SecureEvent::Phone(PhoneEvent::Incoming { call, from, .. }) => {
                        println!("INCOMING from={}", one_line(&from));
                        let _ = handle.decline(call);
                    }
                    SecureEvent::Phone(PhoneEvent::Stopped) => break,
                    SecureEvent::Phone(_) => {}
                }
            }
        }
    }
    code
}
