//! Shared by the tests: a local HTTPS server that speaks HTTP/2 and plays Apple or Google, a certificate
//! made here for it, throwaway keys, and the sender program started as a child process.
#![allow(dead_code)]

use std::{
    net::{Ipv4Addr, SocketAddr},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU32, Ordering},
    },
    time::Duration,
};

use http_body_util::{BodyExt, Full};
use hyper::{Request, Response, body::Bytes, service::service_fn};
use hyper_util::rt::{TokioExecutor, TokioIo};
use p256::pkcs8::{EncodePrivateKey, EncodePublicKey, LineEnding};
use rcgen::{BasicConstraints, CertificateParams, DnType, IsCa, Issuer, KeyPair, SanType};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
    process::{Child, Command},
};
use tokio_rustls::{
    TlsAcceptor,
    rustls::{ServerConfig, pki_types::PrivateKeyDer},
};

/// A scratch directory under the system's temporary directory, removed when dropped.
pub struct Dir(pub PathBuf);

impl Dir {
    pub fn new() -> Dir {
        static N: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "wisesip-push-sender-test-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&path).expect("make the test directory");
        Dir(path)
    }

    pub fn file(&self, name: &str, content: &str) -> PathBuf {
        let path = self.0.join(name);
        std::fs::write(&path, content).expect("write a test file");
        path
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A certificate authority made for this test, and the server certificate it signed for 127.0.0.1.
pub struct Pki {
    pub ca_pem: String,
    cert: tokio_rustls::rustls::pki_types::CertificateDer<'static>,
    key: Vec<u8>,
}

impl Pki {
    pub fn new() -> Pki {
        let ca_key = KeyPair::generate().expect("CA key");
        let mut ca_params = CertificateParams::new(Vec::new()).expect("CA params");
        ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        ca_params
            .distinguished_name
            .push(DnType::CommonName, "wisesip push-sender test CA");
        let ca = ca_params.self_signed(&ca_key).expect("CA certificate");
        let leaf_key = KeyPair::generate().expect("server key");
        let mut leaf_params = CertificateParams::new(Vec::new()).expect("server params");
        leaf_params.subject_alt_names = vec![SanType::IpAddress(Ipv4Addr::LOCALHOST.into())];
        let issuer = Issuer::new(ca_params, ca_key);
        let leaf = leaf_params
            .signed_by(&leaf_key, &issuer)
            .expect("server certificate");
        Pki {
            ca_pem: ca.pem(),
            cert: leaf.der().clone(),
            key: leaf_key.serialize_der(),
        }
    }
}

/// One request the fake vendor received.
#[derive(Clone)]
pub struct Recorded {
    pub version: hyper::Version,
    pub method: String,
    pub path: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Recorded {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    pub fn json(&self) -> serde_json::Value {
        serde_json::from_slice(&self.body).expect("the body is JSON")
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

type Answer = dyn Fn(&Recorded) -> (u16, String) + Send + Sync;

/// A local HTTPS server (HTTP/2 only, as Apple's is) that records every request and answers with `answer`.
pub struct FakeVendor {
    pub addr: SocketAddr,
    requests: Arc<Mutex<Vec<Recorded>>>,
}

impl FakeVendor {
    pub async fn start(
        pki: &Pki,
        answer: impl Fn(&Recorded) -> (u16, String) + Send + Sync + 'static,
    ) -> FakeVendor {
        let mut config = ServerConfig::builder()
            .with_no_client_auth()
            .with_single_cert(
                vec![pki.cert.clone()],
                PrivateKeyDer::Pkcs8(pki.key.clone().into()),
            )
            .expect("server TLS config");
        config.alpn_protocols = vec![b"h2".to_vec()];
        let acceptor = TlsAcceptor::from(Arc::new(config));
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .expect("bind the fake vendor");
        let addr = listener.local_addr().expect("address");
        let requests = Arc::new(Mutex::new(Vec::new()));
        let answer: Arc<Answer> = Arc::new(answer);
        let seen = requests.clone();
        tokio::spawn(async move {
            loop {
                let Ok((tcp, _)) = listener.accept().await else {
                    return;
                };
                let acceptor = acceptor.clone();
                let seen = seen.clone();
                let answer = answer.clone();
                tokio::spawn(async move {
                    let Ok(tls) = acceptor.accept(tcp).await else {
                        return;
                    };
                    let service = service_fn(move |request: Request<hyper::body::Incoming>| {
                        let seen = seen.clone();
                        let answer = answer.clone();
                        async move {
                            let (head, body) = request.into_parts();
                            let body = body
                                .collect()
                                .await
                                .map(|b| b.to_bytes().to_vec())
                                .unwrap_or_default();
                            let recorded = Recorded {
                                version: head.version,
                                method: head.method.to_string(),
                                path: head.uri.path().to_string(),
                                headers: head
                                    .headers
                                    .iter()
                                    .map(|(n, v)| {
                                        (
                                            n.to_string(),
                                            String::from_utf8_lossy(v.as_bytes()).into_owned(),
                                        )
                                    })
                                    .collect(),
                                body,
                            };
                            let (status, reply) = answer(&recorded);
                            seen.lock().expect("lock").push(recorded);
                            Ok::<_, std::convert::Infallible>(
                                Response::builder()
                                    .status(status)
                                    .header("content-type", "application/json")
                                    .body(Full::new(Bytes::from(reply)))
                                    .expect("response"),
                            )
                        }
                    });
                    let _ = hyper::server::conn::http2::Builder::new(TokioExecutor::new())
                        .serve_connection(TokioIo::new(tls), service)
                        .await;
                });
            }
        });
        FakeVendor { addr, requests }
    }

    pub fn url(&self) -> String {
        format!("https://{}", self.addr)
    }

    pub fn requests(&self) -> Vec<Recorded> {
        self.requests.lock().expect("lock").clone()
    }
}

/// A throwaway APNs key: the `.p8` file written into `dir`, and the public key as PEM.
pub fn apns_key(dir: &Dir) -> (PathBuf, String) {
    use rsa::Generate as _;
    let key = p256::ecdsa::SigningKey::generate();
    let private = key.to_pkcs8_pem(LineEnding::LF).expect("private PEM");
    let public = key
        .verifying_key()
        .to_public_key_pem(LineEnding::LF)
        .expect("public PEM");
    (dir.file("AuthKey_TESTKEY123.p8", private.as_str()), public)
}

/// A throwaway Google service-account file whose `token_uri` is `token_uri`, and the public key as PEM.
pub fn service_account(dir: &Dir, token_uri: &str) -> (PathBuf, String) {
    use rsa::{
        Generate, PrivateKey,
        pkcs8::{EncodePrivateKey as _, EncodePublicKey as _},
    };
    let key = PrivateKey::generate();
    let private = key.to_pkcs8_pem(LineEnding::LF).expect("private PEM");
    let public = key
        .to_public_key()
        .to_public_key_pem(LineEnding::LF)
        .expect("public PEM");
    let json = serde_json::json!({
        "type": "service_account",
        "project_id": "test-project",
        "private_key_id": "0123456789abcdef",
        "private_key": private.as_str(),
        "client_email": "sender@test-project.iam.gserviceaccount.com",
        "token_uri": token_uri,
    });
    (dir.file("service-account.json", &json.to_string()), public)
}

/// The sender program, started with a config file and stopped when dropped.
pub struct Sender {
    pub addr: SocketAddr,
    child: Child,
    output: Arc<Mutex<String>>,
}

impl Sender {
    pub async fn start(dir: &Dir, config: &str) -> Sender {
        let path = dir.file("sender.toml", config);
        let mut child = Command::new(env!("CARGO_BIN_EXE_wisesip-push-sender"))
            .arg("--config")
            .arg(&path)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .expect("start the sender");
        let output = Arc::new(Mutex::new(String::new()));
        let mut stdout = BufReader::new(child.stdout.take().expect("stdout")).lines();
        let first = tokio::time::timeout(Duration::from_secs(15), stdout.next_line())
            .await
            .expect("the sender printed its address in time")
            .expect("read the sender's output")
            .expect("the sender printed a line");
        output.lock().expect("lock").push_str(&first);
        let seen = output.clone();
        tokio::spawn(async move {
            while let Ok(Some(line)) = stdout.next_line().await {
                seen.lock().expect("lock").push_str(&line);
            }
        });
        let mut stderr = BufReader::new(child.stderr.take().expect("stderr")).lines();
        let seen = output.clone();
        tokio::spawn(async move {
            while let Ok(Some(line)) = stderr.next_line().await {
                seen.lock().expect("lock").push_str(&line);
            }
        });
        let addr = first
            .strip_prefix("PUSH-SENDER LISTENING http=")
            .unwrap_or_else(|| panic!("unexpected first line: {first}"))
            .parse()
            .expect("an address");
        Sender {
            addr,
            child,
            output,
        }
    }

    /// Everything the program printed so far (both streams).
    pub fn output(&self) -> String {
        self.output.lock().expect("lock").clone()
    }

    pub async fn push(&self, json: &str) -> (u16, String) {
        http(self.addr, "POST", "/v1/push", Some(json)).await
    }

    pub async fn get(&self, path: &str) -> (u16, String) {
        http(self.addr, "GET", path, None).await
    }

    pub fn kill(&mut self) {
        let _ = self.child.start_kill();
    }
}

/// A plain HTTP/1.1 request, read to the end of the connection: (status, body).
pub async fn http(addr: SocketAddr, method: &str, path: &str, body: Option<&str>) -> (u16, String) {
    let mut stream = TcpStream::connect(addr)
        .await
        .expect("connect to the sender");
    let body = body.unwrap_or("");
    let request = format!(
        "{method} {path} HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(request.as_bytes()).await.expect("send");
    let mut answer = Vec::new();
    tokio::time::timeout(Duration::from_secs(20), stream.read_to_end(&mut answer))
        .await
        .expect("the sender answered in time")
        .expect("read the answer");
    let text = String::from_utf8_lossy(&answer).into_owned();
    let status = text
        .split(' ')
        .nth(1)
        .and_then(|s| s.parse().ok())
        .expect("a status line");
    let body = text
        .split_once("\r\n\r\n")
        .map(|(_, b)| b.to_string())
        .unwrap_or_default();
    (status, body)
}

/// Runs `wisesip-push-sender test-push --config <file> <args>`: (exit code, what it printed).
pub async fn test_push(dir: &Dir, config: &str, args: &[&str]) -> (i32, String) {
    let path = dir.file("test-push.toml", config);
    let out = Command::new(env!("CARGO_BIN_EXE_wisesip-push-sender"))
        .arg("test-push")
        .arg("--config")
        .arg(&path)
        .args(args)
        .kill_on_drop(true)
        .output()
        .await
        .expect("run test-push");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    (out.status.code().unwrap_or(-1), text)
}

pub fn path_str(path: &Path) -> String {
    path.to_str().expect("a UTF-8 path").to_string()
}

/// The gateway's JSON POST for a call, as `wisesip-gateway` writes it.
pub fn push_json(platform: &str, token: &str, topic: Option<&str>, sandbox: bool) -> String {
    serde_json::json!({
        "platform": platform,
        "token": token,
        "topic": topic,
        "sandbox": sandbox,
        "call_id": "a84b4c76e66710@gateway.example",
        "caller": "1073",
        "caller_name": "Alice Caller",
        "video": true,
        "sent_at_ms": 1_700_000_000_000u64,
    })
    .to_string()
}
