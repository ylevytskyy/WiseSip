//! SIP over TLS through the C functions only, against a TLS registrar made on the spot: a test
//! CA and server certificate from `openssl`, and a registrar that is a few lines of `python3`.

mod common;

use common::*;
use std::{
    ffi::{CString, c_void},
    io::{BufRead, BufReader},
    mem::offset_of,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    ptr,
    sync::atomic::{AtomicU32, Ordering},
};
use wisesip::types::*;
use wisesip::*;

const REGISTRAR: &str = "import socket, ssl, sys, threading\n\nctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)\nctx.load_cert_chain(sys.argv[1], sys.argv[2])\nlistener = socket.socket()\nlistener.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)\nlistener.bind((\"127.0.0.1\", 0))\nlistener.listen(8)\nprint(listener.getsockname()[1], flush=True)\n\n\ndef answer(request):\n    out = [\"SIP/2.0 200 OK\"]\n    for line in request.split(\"\\r\\n\")[1:]:\n        name = line.split(\":\")[0].lower()\n        if name in (\"via\", \"from\", \"call-id\", \"cseq\", \"contact\"):\n            out.append(line)\n        elif name == \"to\":\n            out.append(line if \"tag=\" in line else line + \";tag=registrar\")\n    out += [\"Expires: 300\", \"Content-Length: 0\", \"\", \"\"]\n    return \"\\r\\n\".join(out).encode()\n\n\ndef serve(raw):\n    try:\n        conn = ctx.wrap_socket(raw, server_side=True)\n    except Exception:\n        raw.close()\n        return\n    pending = b\"\"\n    try:\n        while True:\n            data = conn.recv(4096)\n            if not data:\n                return\n            pending += data\n            while b\"\\r\\n\\r\\n\" in pending:\n                head, pending = pending.split(b\"\\r\\n\\r\\n\", 1)\n                conn.sendall(answer(head.decode(errors=\"replace\")))\n    except Exception:\n        pass\n    finally:\n        conn.close()\n\n\nwhile True:\n    raw, _ = listener.accept()\n    threading.Thread(target=serve, args=(raw,), daemon=True).start()\n";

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
struct Registrar {
    directory: PathBuf,
    child: Child,
    port: u16,
}

impl Registrar {
    fn start(name: &str) -> Registrar {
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
    fn ca_file(&self) -> String {
        self.directory.join("ca.pem").to_str().unwrap().to_string()
    }
}

impl Drop for Registrar {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.directory);
    }
}

fn tls_config<'a>(port: u16, ca_file: Option<&'a str>) -> Config<'a> {
    Config {
        user: "1001",
        domain: "127.0.0.1",
        port,
        transport: WS_TRANSPORT_TLS,
        outbound_proxy: None,
        ca_file,
    }
}

fn failure(side: &Side) -> String {
    side.wait_for("a failed registration", |log| {
        log.iter().any(|e| e.registration.state == WS_REG_FAILED)
    });
    side.log()
        .into_iter()
        .find(|e| e.registration.state == WS_REG_FAILED)
        .unwrap()
        .registration
        .reason
}

#[test]
fn a_phone_with_the_test_ca_registers_over_tls() {
    let registrar = Registrar::start("good");
    let ca = registrar.ca_file();
    let mut phone = Side::start_with(&tls_config(registrar.port, Some(&ca)));
    phone.wait_registered();
    assert_eq!(phone.stop(), WS_OK);
}

#[test]
fn a_ca_that_did_not_sign_the_certificate_fails_the_registration_naming_the_unknown_issuer() {
    let registrar = Registrar::start("server");
    let other = Registrar::start("other");
    let wrong = other.ca_file();
    let phone = Side::start_with(&tls_config(registrar.port, Some(&wrong)));
    let reason = failure(&phone);
    assert!(
        reason.starts_with("cannot reach the server: ") && reason.contains("unknown issuer"),
        "{reason}"
    );
}

#[test]
fn a_ca_file_that_is_empty_text_means_the_os_roots_which_do_not_know_the_test_ca() {
    let registrar = Registrar::start("empty");
    let phone = Side::start_with(&tls_config(registrar.port, Some("")));
    assert!(failure(&phone).contains("unknown issuer"));
}

#[test]
fn a_ca_file_that_cannot_be_read_fails_the_registration_naming_the_file() {
    let registrar = Registrar::start("missing");
    let phone = Side::start_with(&tls_config(registrar.port, Some("/nonexistent/ca.pem")));
    let reason = failure(&phone);
    assert!(reason.contains("/nonexistent/ca.pem"), "{reason}");
}

#[test]
fn a_struct_size_that_ends_before_ca_file_reads_it_as_null() {
    let registrar = Registrar::start("short");
    let ca = CString::new(registrar.ca_file()).unwrap();
    let (user, password, domain) = (
        CString::new("1001").unwrap(),
        CString::new("secret").unwrap(),
        CString::new("127.0.0.1").unwrap(),
    );
    // The CA is in the struct, but the caller's struct ends before it: it is not read, so only
    // the OS roots are trusted and the test CA is unknown.
    let config = WsPhoneConfig {
        struct_size: offset_of!(WsPhoneConfig, ca_file) as u32,
        transport: WS_TRANSPORT_TLS,
        user: user.as_ptr(),
        password: password.as_ptr(),
        domain: domain.as_ptr(),
        port: registrar.port,
        reserved: 0,
        playback_rate: 0,
        outbound_proxy: ptr::null(),
        ca_file: ca.as_ptr(),
        bridge: ptr::null_mut(),
        tone_hz: 0,
        message_types: std::ptr::null(),
        e2e_key: std::ptr::null(),
        e2e_state: std::ptr::null(),
        e2e_state_len: 0,
    };
    let seen: std::sync::Arc<Seen> = Default::default();
    let callbacks = WsCallbacks {
        struct_size: size_of::<WsCallbacks>() as u32,
        reserved: 0,
        context: std::sync::Arc::as_ptr(&seen) as *mut c_void,
        on_event: Some(on_event),
        on_audio: None,
        on_video: None,
    };
    let mut phone: *mut WsPhone = ptr::null_mut();
    assert_eq!(
        unsafe { ws_phone_start(&config, &callbacks, &mut phone) },
        WS_OK
    );
    let side = Side { phone, seen };
    assert!(failure(&side).contains("unknown issuer"));
}
