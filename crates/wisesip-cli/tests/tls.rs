//! "wisesip register --transport tls" against an in-test TLS registrar: openssl s_server with
//! certificates made on the spot by a test CA, its stdin and stdout carrying the SIP messages.

#![cfg_attr(not(feature = "tls"), allow(dead_code))]

use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    time::Duration,
};

fn openssl(dir: &Path, args: &[&str]) {
    let out = Command::new("openssl")
        .args(args)
        .current_dir(dir)
        .output()
        .expect("openssl is installed");
    assert!(out.status.success(), "openssl {args:?}: {out:?}");
}

/// A fresh directory holding a CA (ca.pem) and a server certificate for 127.0.0.1 signed by it.
struct Pki {
    dir: PathBuf,
}

impl Pki {
    fn new(label: &str) -> Pki {
        let dir =
            std::env::temp_dir().join(format!("wisesip-cli-tls-{}-{label}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        openssl(
            &dir,
            &[
                "ecparam",
                "-name",
                "prime256v1",
                "-genkey",
                "-noout",
                "-out",
                "ca.key",
            ],
        );
        openssl(
            &dir,
            &[
                "req",
                "-x509",
                "-new",
                "-key",
                "ca.key",
                "-days",
                "2",
                "-subj",
                &format!("/CN=Test CA {label}"),
                "-addext",
                "basicConstraints=critical,CA:TRUE",
                "-addext",
                "keyUsage=critical,keyCertSign",
                "-out",
                "ca.pem",
            ],
        );
        openssl(
            &dir,
            &[
                "ecparam",
                "-name",
                "prime256v1",
                "-genkey",
                "-noout",
                "-out",
                "server.key",
            ],
        );
        openssl(
            &dir,
            &[
                "req",
                "-new",
                "-key",
                "server.key",
                "-subj",
                "/CN=server",
                "-out",
                "server.csr",
            ],
        );
        std::fs::write(dir.join("ext.cnf"), "subjectAltName=IP:127.0.0.1\n").unwrap();
        openssl(
            &dir,
            &[
                "x509",
                "-req",
                "-in",
                "server.csr",
                "-CA",
                "ca.pem",
                "-CAkey",
                "ca.key",
                "-CAcreateserial",
                "-days",
                "2",
                "-extfile",
                "ext.cnf",
                "-out",
                "server.pem",
            ],
        );
        Pki { dir }
    }

    fn path(&self, name: &str) -> String {
        self.dir.join(name).to_string_lossy().into_owned()
    }
}

impl Drop for Pki {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// A TLS registrar that answers the first request it reads with 200 and then lingers.
struct Registrar {
    child: std::process::Child,
    port: u16,
}

impl Registrar {
    fn start(pki: &Pki) -> Registrar {
        let port = free_port();
        let mut child = Command::new("openssl")
            .args(["s_server", "-quiet", "-accept", &port.to_string()])
            .args([
                "-cert",
                &pki.path("server.pem"),
                "-key",
                &pki.path("server.key"),
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("openssl s_server starts");
        let mut stdout = child.stdout.take().unwrap();
        let mut stdin = child.stdin.take().unwrap();
        std::thread::spawn(move || {
            let (mut seen, mut buf) = (Vec::new(), [0u8; 4096]);
            while !seen.windows(4).any(|w| w == b"\r\n\r\n") {
                match stdout.read(&mut buf) {
                    Ok(0) | Err(_) => return,
                    Ok(n) => seen.extend_from_slice(&buf[..n]),
                }
            }
            let request = String::from_utf8_lossy(&seen).into_owned();
            let mut reply = String::from("SIP/2.0 200 OK\r\n");
            for line in request.lines() {
                let name = line.split(':').next().unwrap_or("").to_ascii_lowercase();
                match name.as_str() {
                    "via" | "from" | "call-id" | "cseq" => reply += &format!("{line}\r\n"),
                    "to" => reply += &format!("{line};tag=srv\r\n"),
                    _ => {}
                }
            }
            reply += "Expires: 300\r\nContent-Length: 0\r\n\r\n";
            let _ = stdin.write_all(reply.as_bytes());
            let _ = stdin.flush();
            std::thread::sleep(Duration::from_secs(5));
        });
        // Wait until it listens.
        for _ in 0..100 {
            if std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        Registrar { child, port }
    }
}

impl Drop for Registrar {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn register(port: u16, extra: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_wisesip"))
        .args([
            "register",
            "--user",
            "1001",
            "--password",
            "pw",
            "--domain",
            "127.0.0.1",
        ])
        .args(["--port", &port.to_string(), "--transport", "tls"])
        .args(extra)
        .output()
        .unwrap()
}

#[cfg(feature = "tls")]
#[test]
fn register_over_tls_with_the_test_ca_file_prints_the_registration() {
    let pki = Pki::new("ok");
    let registrar = Registrar::start(&pki);
    let out = register(registrar.port, &["--ca-file", &pki.path("ca.pem")]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{out:?}");
    assert!(stdout.contains("REGISTERED expires=300"), "{stdout}");
}

#[cfg(feature = "tls")]
#[test]
fn register_over_tls_with_a_wrong_ca_file_fails_naming_the_unknown_issuer() {
    let pki = Pki::new("good");
    let other = Pki::new("other");
    let registrar = Registrar::start(&pki);
    let out = register(registrar.port, &["--ca-file", &other.path("ca.pem")]);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "{out:?}");
    assert!(stderr.contains("comes from an unknown issuer"), "{stderr}");
}

#[cfg(not(feature = "tls"))]
#[test]
fn without_the_tls_feature_the_tls_transport_exits_2_with_no_provider() {
    let out = register(5071, &[]);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert!(stderr.contains("no TLS provider in this build"), "{stderr}");
}
