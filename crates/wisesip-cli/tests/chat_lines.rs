//! The lines `wisesip chat` prints for fixed events, and the commands it reads. The module under
//! test is included from the binary's source: the crate has no library target.
#![cfg(feature = "e2e")]

#[allow(dead_code)]
#[path = "../src/chat.rs"]
mod chat;

use wisesip_core::{E2eEvent, E2eMessageId, IdentityKey};

fn line(event: E2eEvent) -> Option<String> {
    chat::event_line(&event)
}

const NUMBER: &str = "12345 67890 12345 67890 12345 67890 12345 67890 12345 67890 12345 67890";

#[test]
fn a_text_prints_its_peer_and_id_and_the_text_json_escaped_on_one_line() {
    let got = line(E2eEvent::TextReceived {
        from: "1202@127.0.0.1".into(),
        message: E2eMessageId(7),
        text: "say \"hi\"\nпривіт 👋 \\ end".into(),
    });
    assert_eq!(
        got.as_deref(),
        Some(r#"TEXT from=1202@127.0.0.1 id=7 "say \"hi\"\nпривіт 👋 \\ end""#)
    );
}

#[test]
fn sent_delivered_and_failed_lines_carry_the_message_id() {
    assert_eq!(
        line(E2eEvent::Sent {
            message: E2eMessageId(3),
            status: 200
        })
        .as_deref(),
        Some("SENT 3 200")
    );
    assert_eq!(
        line(E2eEvent::Delivered {
            message: E2eMessageId(3)
        })
        .as_deref(),
        Some("DELIVERED 3")
    );
    assert_eq!(
        line(E2eEvent::Failed {
            message: E2eMessageId(4),
            reason: "no \"key\"\nin time".into()
        })
        .as_deref(),
        Some(r#"FAILED 4 "no \"key\"\nin time""#)
    );
}

#[test]
fn trust_key_change_and_undecryptable_lines_name_the_peer() {
    assert_eq!(
        line(E2eEvent::PeerTrusted {
            peer: "1202@127.0.0.1".into(),
            identity: IdentityKey([1; 32]),
            safety_number: NUMBER.into()
        })
        .as_deref(),
        Some(format!("TRUSTED 1202@127.0.0.1 {NUMBER}").as_str())
    );
    assert_eq!(
        line(E2eEvent::KeyChanged {
            peer: "1202@127.0.0.1".into(),
            identity: IdentityKey([2; 32]),
            safety_number: NUMBER.into()
        })
        .as_deref(),
        Some(format!("KEYCHANGED 1202@127.0.0.1 {NUMBER}").as_str())
    );
    assert_eq!(
        line(E2eEvent::Undecryptable {
            from: "1202@127.0.0.1".into()
        })
        .as_deref(),
        Some("UNDECRYPTABLE 1202@127.0.0.1")
    );
}

#[test]
fn a_state_change_prints_nothing() {
    assert_eq!(line(E2eEvent::StateChanged), None);
}

use chat::Command;

#[test]
fn commands_are_read_one_per_line_with_the_text_and_the_safety_number_whole() {
    assert_eq!(
        chat::parse_command("SEND 1202 hello  there \"you\""),
        Ok(Command::Send {
            to: "1202".into(),
            text: "hello  there \"you\"".into()
        })
    );
    assert_eq!(
        chat::parse_command(&format!("ACCEPT 1202 {NUMBER}")),
        Ok(Command::Accept {
            peer: "1202".into(),
            number: NUMBER.into()
        })
    );
    assert_eq!(
        chat::parse_command(&format!("REJECT 1202 {NUMBER}")),
        Ok(Command::Reject {
            peer: "1202".into(),
            number: NUMBER.into()
        })
    );
    assert_eq!(
        chat::parse_command("SAFETY 1202"),
        Ok(Command::Safety {
            peer: "1202".into()
        })
    );
    assert_eq!(chat::parse_command("QUIT"), Ok(Command::Quit));
    assert_eq!(chat::parse_command("QUIT\r"), Ok(Command::Quit));
}

#[test]
fn a_command_that_is_unknown_or_incomplete_is_an_error_line() {
    for bad in [
        "",
        "HELLO",
        "SEND",
        "SEND 1202",
        "ACCEPT 1202",
        "SAFETY",
        "send 1202 hi",
    ] {
        assert!(chat::parse_command(bad).is_err(), "{bad:?}");
    }
    assert_eq!(chat::error_line("no \"way\""), r#"ERROR "no \"way\"""#);
    assert_eq!(
        chat::safety_line("1202@127.0.0.1", None),
        "SAFETY 1202@127.0.0.1 none"
    );
    assert_eq!(
        chat::safety_line("1202@127.0.0.1", Some(NUMBER)),
        format!("SAFETY 1202@127.0.0.1 {NUMBER}")
    );
}

#[test]
fn the_key_is_64_hex_characters_and_a_refusal_never_shows_it() {
    let good = "00ff".repeat(16);
    let key = chat::parse_key(&good).unwrap();
    assert_eq!(key[0], 0x00);
    assert_eq!(key[1], 0xff);
    assert_eq!(key.len(), 32);
    for bad in [
        "abcd".repeat(15),
        "zz".repeat(32),
        format!("{good}00"),
        String::new(),
    ] {
        let message = chat::parse_key(&bad).unwrap_err();
        assert!(bad.is_empty() || !message.contains(&bad), "{message}");
    }
}

#[test]
fn saving_writes_a_temp_file_next_to_the_state_and_renames_it_leaving_nothing_behind() {
    let dir = std::env::temp_dir().join(format!("wisesip-chat-save-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let state = dir.join("a.state");
    chat::save_atomic(&state, b"first").unwrap();
    assert_eq!(std::fs::read(&state).unwrap(), b"first");
    chat::save_atomic(&state, b"second, longer").unwrap();
    assert_eq!(std::fs::read(&state).unwrap(), b"second, longer");
    let names: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    assert_eq!(names, ["a.state"]);
    // A directory that does not exist is an error and creates nothing.
    assert!(chat::save_atomic(&dir.join("no/such/dir/a.state"), b"x").is_err());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn control_characters_in_a_text_and_in_a_reason_are_escaped_as_unicode() {
    // ESC, DEL and a C1 control (CSI, U+009B) must never reach the terminal raw.
    let got = line(E2eEvent::TextReceived {
        from: "1202@127.0.0.1".into(),
        message: E2eMessageId(1),
        text: "\x1b[2Jx\u{7f}y\u{9b}z".into(),
    });
    assert_eq!(
        got.as_deref(),
        Some(r#"TEXT from=1202@127.0.0.1 id=1 "\u001b[2Jx\u007fy\u009bz""#)
    );
    let failed = line(E2eEvent::Failed {
        message: E2eMessageId(2),
        reason: "\x1b[2J\u{7f}\u{9b}".into(),
    });
    assert_eq!(
        failed.as_deref(),
        Some(r#"FAILED 2 "\u001b[2J\u007f\u009b""#)
    );
    assert_eq!(
        chat::error_line("\x1b[2J\u{7f}\u{9b}"),
        r#"ERROR "\u001b[2J\u007f\u009b""#
    );
}

#[cfg(unix)]
#[test]
fn the_saved_state_file_is_private_to_the_owner_also_when_it_replaces_a_looser_one() {
    use std::os::unix::fs::PermissionsExt;
    let dir = std::env::temp_dir().join(format!("wisesip-chat-mode-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let state = dir.join("a.state");
    let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    chat::save_atomic(&state, b"first").unwrap();
    assert_eq!(mode(&state), 0o600);
    // The temporary file is renamed over the state, so a looser old file does not stay loose.
    std::fs::set_permissions(&state, std::fs::Permissions::from_mode(0o644)).unwrap();
    chat::save_atomic(&state, b"second").unwrap();
    assert_eq!(mode(&state), 0o600);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_peer_keeps_at_most_eight_pending_identities_and_the_oldest_is_dropped() {
    let mut pending = chat::Pending::default();
    for n in 0..10u8 {
        pending.insert(
            "1202@127.0.0.1",
            &format!("number {n}"),
            IdentityKey([n; 32]),
        );
    }
    pending.insert("1203@127.0.0.1", "number 0", IdentityKey([99; 32]));
    // The two oldest of 1202 are gone; the other eight and the other peer stay.
    assert_eq!(pending.find("1202", "number 0"), None);
    assert_eq!(pending.find("1202", "number 1"), None);
    for n in 2..10u8 {
        assert_eq!(
            pending.find("1202", &format!("number {n}")),
            Some(("1202@127.0.0.1".to_string(), IdentityKey([n; 32])))
        );
    }
    assert_eq!(
        pending.find("1203@127.0.0.1", "number 0"),
        Some(("1203@127.0.0.1".to_string(), IdentityKey([99; 32])))
    );
    // A decided identity is removed and then is not found.
    pending.remove("1202@127.0.0.1", "number 5");
    assert_eq!(pending.find("1202", "number 5"), None);
}

#[test]
fn a_decision_typed_with_another_host_finds_the_pending_identity() {
    let mut pending = chat::Pending::default();
    pending.insert("1202@pbx.lan", "number 1", IdentityKey([1; 32]));
    assert_eq!(
        pending.find("1202@other.host", "number 1"),
        Some(("1202@pbx.lan".to_string(), IdentityKey([1; 32])))
    );
    assert_eq!(
        pending.find("sip:1202@10.0.0.5", "number 1"),
        Some(("1202@pbx.lan".to_string(), IdentityKey([1; 32])))
    );
    assert_eq!(pending.find("1203@pbx.lan", "number 1"), None);
}

#[test]
fn a_send_command_prints_no_plaintext_through_debug() {
    let command = chat::Command::Send {
        to: "1202".into(),
        text: "the secret plaintext".into(),
    };
    let shown = format!("{command:?}");
    assert!(!shown.contains("secret"), "plaintext in {shown}");
    assert!(
        shown.contains("1202"),
        "the recipient is still shown: {shown}"
    );
}
