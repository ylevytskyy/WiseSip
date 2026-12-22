//! A TLS registrar made on the spot: a test CA and server certificate from `openssl`, and a
//! registrar that is a few lines of `python3`. It answers every request with 200 and keeps it.

use std::{
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::atomic::{AtomicU32, Ordering},
    time::{Duration, Instant},
};

const REGISTRAR: &str = include_str!("registrar.py");

static NEXT: AtomicU32 = AtomicU32::new(0);

fn run(directory: &Path, program: &str, args: &[&str]) {
    let output = Command::new(program)
        .args(args)
        .current_dir(directory)
        .output()
        .unwrap_or_else(|e| panic!("{program} starts: {e}"));
    assert!(
        output.status.success(),
        "{program} {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// A test CA, and a TLS registrar on `127.0.0.1` whose certificate it signed.
pub struct Registrar {
    directory: PathBuf,
    child: Child,
    pub port: u16,
}

impl Registrar {
    pub fn start(name: &str) -> Registrar {
        let directory = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!(
            "tls-{}-{}-{name}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory).unwrap();
        let d = directory.as_path();
        let curve = "ec_paramgen_curve:prime256v1";
        run(
            d,
            "openssl",
            &[
                "req",
                "-x509",
                "-newkey",
                "ec",
                "-pkeyopt",
                curve,
                "-nodes",
                "-keyout",
                "ca.key",
                "-out",
                "ca.pem",
                "-subj",
                &format!("/CN=Test CA {name}"),
                "-days",
                "2",
                "-addext",
                "basicConstraints=critical,CA:TRUE",
                "-addext",
                "keyUsage=critical,keyCertSign",
            ],
        );
        run(
            d,
            "openssl",
            &[
                "req",
                "-newkey",
                "ec",
                "-pkeyopt",
                curve,
                "-nodes",
                "-keyout",
                "server.key",
                "-out",
                "server.csr",
                "-subj",
                "/CN=localhost",
            ],
        );
        std::fs::write(
            d.join("server.ext"),
            "subjectAltName=IP:127.0.0.1,DNS:localhost\nbasicConstraints=CA:FALSE\nextendedKeyUsage=serverAuth\n",
        )
        .unwrap();
        run(
            d,
            "openssl",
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
                "-out",
                "server.pem",
                "-days",
                "2",
                "-extfile",
                "server.ext",
            ],
        );
        std::fs::write(d.join("registrar.py"), REGISTRAR).unwrap();
        let mut child = Command::new("python3")
            .args(["-I", "registrar.py", "server.pem", "server.key"])
            .current_dir(d)
            .stdout(Stdio::piped())
            .spawn()
            .expect("python3 starts");
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        let port = line.trim().parse().expect("the registrar prints its port");
        Registrar {
            directory,
            child,
            port,
        }
    }

    /// The PEM file of the CA that signed the registrar's certificate.
    pub fn ca_file(&self) -> String {
        self.directory.join("ca.pem").to_str().unwrap().to_string()
    }

    /// The session description of the first INVITE it was sent.
    pub fn first_offer(&self) -> String {
        let deadline = Instant::now() + super::WAIT;
        loop {
            let log = std::fs::read(self.directory.join("requests.log")).unwrap_or_default();
            let log = String::from_utf8(log).expect("the requests are text");
            if let Some((invite, _)) = log
                .split_inclusive('\0')
                .filter_map(|request| request.split_once('\0'))
                .find(|(request, _)| request.starts_with("INVITE "))
            {
                let (_, offer) = invite.split_once("\r\n\r\n").expect("a whole request");
                return offer.to_string();
            }
            assert!(Instant::now() < deadline, "no INVITE; got: {log}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Drop for Registrar {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.directory);
    }
}
