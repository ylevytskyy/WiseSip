//! `wisesip message` and the message lines of `wisesip listen --accept`.

use super::AccountArgs;
use clap::{ArgGroup, Args};
use std::{path::PathBuf, process::ExitCode};
use tokio::pin;
use wisesip_core::{
    AudioFeed, DEFAULT_ANSWER_TIMEOUT, DEFAULT_MEDIA_TIMEOUT, Phone, PhoneConfig, PhoneEvent,
    PhoneMedia, VideoFeed,
};
use wisesip_crypto::sha256;
use wisesip_sip::pager::MediaType;

/// `wisesip message`: send one message and say how it went.
#[derive(Args)]
#[command(group(ArgGroup::new("body").required(true).multiple(false).args(["text", "file"])))]
pub struct MessageArgs {
    /// Extension, user or `sip:` URI to send to.
    #[arg(long)]
    to: String,
    /// The text to send, as UTF-8 `text/plain`.
    #[arg(long)]
    text: Option<String>,
    /// A file whose bytes are the body (with `--type`).
    #[arg(long, requires = "kind")]
    file: Option<PathBuf>,
    /// The Content-Type of the file, such as `application/octet-stream`.
    #[arg(long = "type", requires = "file")]
    kind: Option<String>,
    #[command(flatten)]
    account: AccountArgs,
}

/// Send the message: exit 0 on a 2xx, 1 on a refusal or a failure, 2 on a setup error.
pub async fn send(args: MessageArgs) -> ExitCode {
    let (kind, body) = match payload(
        args.text.as_deref(),
        args.file.as_ref(),
        args.kind.as_deref(),
    ) {
        Ok(payload) => payload,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(2);
        }
    };
    let (client, account) = match super::connect(args.account).await {
        Ok(connected) => connected,
        Err(code) => return code,
    };
    match client.send_message(&account, &args.to, &kind, &body).await {
        Ok(accepted) => {
            println!("{}", sent_line(accepted.status));
            ExitCode::SUCCESS
        }
        Err(e) => {
            println!("{}", failed_line(e.status, &e.reason));
            ExitCode::FAILURE
        }
    }
}

/// `wisesip listen --accept`: register on a Phone, which takes MESSAGEs of the `accept` types,
/// and print each one until stopped. Calls that come in are declined.
pub async fn listen(account: AccountArgs, accept: &[String]) -> ExitCode {
    let mut types = Vec::new();
    for kind in accept {
        match MediaType::parse(kind) {
            Ok(kind) => types.push(kind),
            Err(e) => {
                eprintln!("--accept {kind}: {e}");
                return ExitCode::from(2);
            }
        }
    }
    let (client, account) = match super::connect(account).await {
        Ok(connected) => connected,
        Err(code) => return code,
    };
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
        message_types: types,
    };
    let (phone, mut events) = Phone::start(client, config, media);
    let stop = super::stop_signal();
    pin!(stop);
    let mut stopping = false;
    let mut code = ExitCode::SUCCESS;
    loop {
        let event = tokio::select! {
            event = events.recv() => event,
            () = &mut stop, if !stopping => {
                stopping = true;
                phone.stop();
                continue;
            }
        };
        match event {
            None | Some(PhoneEvent::Stopped) => break,
            Some(PhoneEvent::Registered { expires }) => {
                println!("REGISTERED expires={expires}");
                println!("LISTENING");
            }
            Some(PhoneEvent::RegistrationFailed { status, reason }) => {
                let status = status.map_or("none".to_string(), |s| s.to_string());
                println!("REGISTER failed: {status} {}", one_line(&reason));
                code = ExitCode::FAILURE;
            }
            Some(PhoneEvent::RegistrationLost { .. }) => {
                println!("REGISTRATION LOST");
                code = ExitCode::FAILURE;
            }
            Some(PhoneEvent::Incoming { call, from, .. }) => {
                println!("INCOMING from={}", one_line(&from));
                let _ = phone.decline(call);
            }
            Some(PhoneEvent::MessageReceived {
                from,
                content_type,
                body,
                ..
            }) => {
                for line in received_lines(&from, &content_type, &body) {
                    println!("{line}");
                }
            }
            Some(_) => {}
        }
    }
    code
}

/// The content type and body a `message` command sends: `text` as UTF-8 `text/plain`, or the
/// bytes of `file` with the type `kind`.
pub fn payload(
    text: Option<&str>,
    file: Option<&PathBuf>,
    kind: Option<&str>,
) -> Result<(MediaType, Vec<u8>), String> {
    match (text, file) {
        (Some(text), None) => {
            let kind = MediaType::parse("text/plain; charset=UTF-8").map_err(|e| e.to_string())?;
            Ok((kind, text.as_bytes().to_vec()))
        }
        (None, Some(path)) => {
            let kind = kind.ok_or("--file needs --type")?;
            let kind = MediaType::parse(kind).map_err(|e| format!("--type: {e}"))?;
            let body = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
            Ok((kind, body))
        }
        _ => Err("give exactly one of --text and --file".into()),
    }
}

/// Text from the far end on one line: control characters become `?`.
fn one_line(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { '?' } else { c })
        .collect()
}

pub fn sent_line(status: u16) -> String {
    format!("MESSAGE sent {status}")
}

pub fn failed_line(status: Option<u16>, reason: &str) -> String {
    let status = status.map_or("none".to_string(), |s| s.to_string());
    format!("MESSAGE failed {status} {}", one_line(reason))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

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

/// The lines a received message prints: one with the sender, type, size and SHA-256, and for a
/// `text/*` type a second one with the text.
pub fn received_lines(from: &str, content_type: &str, body: &[u8]) -> Vec<String> {
    let essence = MediaType::parse(content_type)
        .map(|m| m.essence())
        .unwrap_or_else(|_| one_line(content_type));
    let mut lines = vec![format!(
        "MESSAGE from={} type={} bytes={} sha256={}",
        one_line(from),
        essence,
        body.len(),
        hex(&sha256(body))
    )];
    if essence.starts_with("text/") {
        lines.push(format!(
            "TEXT {}",
            json_string(&String::from_utf8_lossy(body))
        ));
    }
    lines
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_goes_as_utf8_text_plain() {
        let (kind, body) = payload(Some("привіт 👋"), None, None).unwrap();
        assert_eq!(kind.to_string(), "text/plain; charset=UTF-8");
        assert_eq!(body, "привіт 👋".as_bytes());
    }

    #[test]
    fn a_file_goes_with_the_type_given() {
        let path = std::env::temp_dir().join(format!("wisesip-msg-{}.bin", std::process::id()));
        std::fs::write(&path, [0u8, 255, 7]).unwrap();
        let (kind, body) = payload(None, Some(&path), Some("Application/Octet-Stream")).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert_eq!(kind.essence(), "application/octet-stream");
        assert_eq!(body, vec![0u8, 255, 7]);
    }

    #[test]
    fn a_file_without_a_type_is_refused() {
        let path = PathBuf::from("/nonexistent");
        assert!(payload(None, Some(&path), None).is_err());
    }

    #[test]
    fn the_result_lines_read_as_the_plan_says() {
        assert_eq!(sent_line(200), "MESSAGE sent 200");
        assert_eq!(
            failed_line(Some(415), "Unsupported Media Type"),
            "MESSAGE failed 415 Unsupported Media Type"
        );
        assert_eq!(
            failed_line(None, "timed out\nx"),
            "MESSAGE failed none timed out?x"
        );
    }

    #[test]
    fn a_text_message_prints_a_header_line_and_a_json_escaped_text_line() {
        let lines = received_lines(
            "sip:1201@pbx",
            "text/plain; charset=UTF-8",
            "a\"b\\\n\u{1}ї".as_bytes(),
        );
        assert_eq!(lines.len(), 2);
        assert!(
            lines[0].starts_with("MESSAGE from=sip:1201@pbx type=text/plain bytes=8 sha256="),
            "{}",
            lines[0]
        );
        assert_eq!(lines[1], "TEXT \"a\\\"b\\\\\\n\\u0001ї\"");
    }

    #[test]
    fn a_binary_message_prints_one_line_with_the_known_sha256() {
        let lines = received_lines("sip:1202@pbx", "application/octet-stream", b"abc");
        assert_eq!(
            lines,
            vec![
                "MESSAGE from=sip:1202@pbx type=application/octet-stream bytes=3 sha256=ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
            ]
        );
    }

    const ACCOUNT: [&str; 6] = ["--user", "a", "--password", "b", "--domain", "d"];

    fn parse(command: &[&str]) -> Result<crate::Cli, clap::Error> {
        use clap::Parser;
        crate::Cli::try_parse_from(
            ["wisesip"]
                .into_iter()
                .chain(command.iter().copied())
                .chain(ACCOUNT),
        )
    }

    #[test]
    fn the_message_command_takes_a_text_or_a_file_with_its_type() {
        assert!(parse(&["message", "--to", "1202", "--text", "hi"]).is_ok());
        assert!(parse(&["message", "--to", "1202", "--file", "f", "--type", "a/b"]).is_ok());
        assert!(
            parse(&[
                "message",
                "--to",
                "1202",
                "--transport",
                "tcp",
                "--text",
                "hi"
            ])
            .is_ok()
        );
        assert!(parse(&["message", "--to", "1202"]).is_err());
        assert!(parse(&["message", "--to", "1202", "--file", "f"]).is_err());
        assert!(
            parse(&[
                "message", "--to", "1202", "--text", "hi", "--file", "f", "--type", "a/b"
            ])
            .is_err()
        );
    }

    #[test]
    fn listen_takes_each_accept_type_and_keeps_them_in_order() {
        let cli = parse(&[
            "listen",
            "--reject",
            "603",
            "--accept",
            "text/plain",
            "--accept",
            "application/octet-stream",
        ])
        .unwrap();
        let crate::Command::Listen { accept, .. } = cli.command else {
            panic!("not listen")
        };
        assert_eq!(accept, ["text/plain", "application/octet-stream"]);
    }
}
