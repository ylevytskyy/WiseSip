//! \`wisesip-gateway doctor\`: one line per check, \`OK\` or \`FAIL\`, and an exit code.

use std::{
    io::{Read, Write},
    net::{TcpListener, UdpSocket},
    path::{Path, PathBuf},
    process::Command,
    thread,
};
use wisesip_testproxy::TestProxy;

struct Dir(PathBuf);

impl Dir {
    fn new(tag: &str) -> Dir {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "wisesip-doctor-{tag}-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        Dir(dir)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A push sender stand-in: answers every request with the given status line and \`{}\`.
fn sender(status: &str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let status = status.to_string();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut buf = [0u8; 2048];
            let _ = stream.read(&mut buf);
            let _ = write!(
                stream,
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}"
            );
        }
    });
    format!("http://127.0.0.1:{port}/v1/push")
}

fn config(dir: &Path, pbx: &str, state_dir: &Path, push_url: &str) -> PathBuf {
    let path = dir.join("gateway.toml");
    std::fs::write(
        &path,
        format!(
            "listen = \"127.0.0.1:0\"\npublic_host = \"127.0.0.1\"\npbx = \"{pbx}\"\nstate_dir = \"{}\"\nhttp_listen = \"127.0.0.1:0\"\npush_url = \"{push_url}\"\n",
            state_dir.display()
        ),
    )
    .unwrap();
    path
}

/// Runs the doctor; the exit code and the lines it printed.
fn doctor(config: &Path, extra: &[&str]) -> (Option<i32>, Vec<String>) {
    let out = Command::new(env!("CARGO_BIN_EXE_wisesip-gateway"))
        .arg("doctor")
        .arg("--config")
        .arg(config)
        .args(extra)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    (
        out.status.code(),
        text.lines().map(str::to_string).collect(),
    )
}

fn line<'a>(lines: &'a [String], what: &str) -> &'a str {
    lines
        .iter()
        .find(|l| l.contains(what))
        .unwrap_or_else(|| panic!("no line about {what:?} in {lines:#?}"))
}

#[test]
fn a_good_config_with_a_pbx_that_answers_gives_ok_on_every_line_and_exit_0() {
    let dir = Dir::new("good");
    let pbx = TestProxy::start(0).unwrap();
    let cfg = config(
        &dir.0,
        &pbx.addr().to_string(),
        &dir.0.join("state"),
        &sender("200 OK"),
    );
    let (code, lines) = doctor(&cfg, &[]);
    for what in ["config", "state_dir", "SIP port", "PBX", "push sender"] {
        assert!(line(&lines, what).starts_with("OK"), "{lines:#?}");
    }
    assert!(lines.iter().all(|l| l.starts_with("OK")), "{lines:#?}");
    assert_eq!(code, Some(0), "{lines:#?}");
}

#[test]
fn a_closed_pbx_port_fails_the_pbx_line_which_names_the_address_and_the_exit_code_is_1() {
    let dir = Dir::new("closed");
    let closed = {
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        socket.local_addr().unwrap().to_string()
    };
    let cfg = config(&dir.0, &closed, &dir.0.join("state"), &sender("200 OK"));
    let (code, lines) = doctor(&cfg, &[]);
    let pbx = line(&lines, "PBX");
    assert!(
        pbx.starts_with("FAIL") && pbx.contains(&closed),
        "{lines:#?}"
    );
    assert!(line(&lines, "state_dir").starts_with("OK"), "{lines:#?}");
    assert_eq!(code, Some(1), "{lines:#?}");
}

#[test]
fn a_state_dir_that_cannot_be_written_fails_its_line_and_names_the_path() {
    let dir = Dir::new("state");
    let pbx = TestProxy::start(0).unwrap();
    // A directory below a regular file can be neither made nor written.
    let file = dir.0.join("a-file");
    std::fs::write(&file, b"x").unwrap();
    let state = file.join("state");
    let cfg = config(&dir.0, &pbx.addr().to_string(), &state, &sender("200 OK"));
    let (code, lines) = doctor(&cfg, &[]);
    let state_line = line(&lines, "state_dir");
    assert!(
        state_line.starts_with("FAIL") && state_line.contains(&state.display().to_string()),
        "{lines:#?}"
    );
    assert_eq!(code, Some(1), "{lines:#?}");
}

#[test]
fn a_push_sender_that_does_not_answer_healthz_with_200_or_is_not_there_fails_its_line() {
    let dir = Dir::new("sender");
    let pbx = TestProxy::start(0).unwrap();
    let bad = sender("500 Internal Server Error");
    let cfg = config(&dir.0, &pbx.addr().to_string(), &dir.0.join("state"), &bad);
    let (code, lines) = doctor(&cfg, &[]);
    assert!(
        line(&lines, "push sender").starts_with("FAIL"),
        "{lines:#?}"
    );
    assert_eq!(code, Some(1));

    let gone = {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        format!("http://{}/v1/push", l.local_addr().unwrap())
    };
    let cfg = config(&dir.0, &pbx.addr().to_string(), &dir.0.join("state"), &gone);
    let (code, lines) = doctor(&cfg, &[]);
    let sender_line = line(&lines, "push sender");
    assert!(
        sender_line.starts_with("FAIL") && sender_line.contains("127.0.0.1"),
        "{lines:#?}"
    );
    assert_eq!(code, Some(1));
}

#[test]
fn a_config_that_does_not_parse_is_one_fail_line_and_exit_1() {
    let dir = Dir::new("parse");
    let cfg = dir.0.join("gateway.toml");
    std::fs::write(&cfg, "listen = \"nonsense\"\n").unwrap();
    let (code, lines) = doctor(&cfg, &[]);
    assert!(line(&lines, "config").starts_with("FAIL"), "{lines:#?}");
    assert_eq!(code, Some(1));
}

#[test]
fn with_a_user_the_doctor_registers_at_the_pbx_and_removes_the_registration_and_a_refused_one_fails()
 {
    let dir = Dir::new("register");
    let pbx = TestProxy::start(0).unwrap();
    let cfg = config(
        &dir.0,
        &pbx.addr().to_string(),
        &dir.0.join("state"),
        &sender("200 OK"),
    );
    let (code, lines) = doctor(&cfg, &["--user", "1071", "--password", "secret"]);
    assert!(line(&lines, "registration").starts_with("OK"), "{lines:#?}");
    assert_eq!(code, Some(0), "{lines:#?}");
    let registers: Vec<String> = pbx
        .received()
        .into_iter()
        .filter(|m| m.starts_with("REGISTER"))
        .collect();
    assert!(
        registers.iter().any(|m| m.contains("Expires: 0")),
        "the registration was not removed: {registers:#?}"
    );
    assert!(
        lines.iter().all(|l| !l.contains("secret")),
        "the password is printed: {lines:#?}"
    );

    // The test PBX refuses every user whose name starts with 9.
    let (code, lines) = doctor(&cfg, &["--user", "9001", "--password", "secret"]);
    assert!(
        line(&lines, "registration").starts_with("FAIL"),
        "{lines:#?}"
    );
    assert_eq!(code, Some(1));
}
