//! `wisesip-gateway doctor`: checks a deployment before it is trusted with calls.
//!
//! One line per check, `OK` or `FAIL`, and for a failure what to do about it. The password of
//! `--password` is never printed.

use std::{net::SocketAddr, path::Path, time::Duration};

use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpStream, UdpSocket},
    time::{Instant, timeout},
};
use wisesip_core::{Account, Client, Driver, Transport, UdpTransport};

use crate::GatewayConfig;

/// How long the PBX has to answer the OPTIONS.
const PBX_WAIT: Duration = Duration::from_secs(3);
/// How long the push sender has to answer `GET /healthz`.
const SENDER_WAIT: Duration = Duration::from_secs(3);
/// How long the registration check waits for the PBX, in all.
const REGISTER_WAIT: Duration = Duration::from_secs(10);

/// What the doctor says about one check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub ok: bool,
    pub text: String,
}

impl Line {
    fn ok(check: &str, what: impl std::fmt::Display) -> Line {
        Line {
            ok: true,
            text: format!("OK   {check}: {what}"),
        }
    }

    fn fail(check: &str, what: impl std::fmt::Display, todo: &str) -> Line {
        Line {
            ok: false,
            text: format!("FAIL {check}: {what}. {todo}"),
        }
    }
}

/// Every check, in order. A config that does not parse ends the list: nothing else can be told.
pub async fn run(config_path: &Path, login: Option<(String, String)>) -> Vec<Line> {
    let config = match GatewayConfig::load(config_path) {
        Ok(config) => config,
        Err(error) => {
            return vec![Line::fail(
                "config",
                error,
                "Fix the file: every key of gateway.example.toml is spelled as there, and none is left out except push_url and wake_timeout",
            )];
        }
    };
    let mut lines = vec![Line::ok("config", config_path.display())];
    lines.push(check_state_dir(&config.state_dir));
    lines.push(check_sip_port(config.listen).await);
    lines.push(check_pbx(&config.pbx).await);
    lines.push(check_sender(config.push_url.as_deref()).await);
    if let Some((user, password)) = login {
        lines.push(check_registration(&config.pbx, &user, &password).await);
    }
    lines
}

fn check_state_dir(dir: &Path) -> Line {
    let probe = dir.join(".doctor-probe");
    let tried = std::fs::create_dir_all(dir)
        .and_then(|()| std::fs::write(&probe, b"probe"))
        .and_then(|()| std::fs::remove_file(&probe));
    match tried {
        Ok(()) => Line::ok("state_dir", format!("{} is writable", dir.display())),
        Err(error) => Line::fail(
            "state_dir",
            format!("{} is not writable ({error})", dir.display()),
            "Make the directory, or the volume mounted there, writable by the user the gateway runs as",
        ),
    }
}

async fn check_sip_port(listen: SocketAddr) -> Line {
    match UdpSocket::bind(listen).await {
        Ok(_) => Line::ok("SIP port", format!("udp {listen} can be bound")),
        Err(error) => Line::fail(
            "SIP port",
            format!("udp {listen} cannot be bound ({error})"),
            "Stop what uses the port (a gateway that is already running, a PBX), or change listen",
        ),
    }
}

async fn check_pbx(pbx: &str) -> Line {
    let todo = "Check pbx in the config, that the PBX is up, and that its SIP port is open to this host (UDP)";
    let addr = match tokio::net::lookup_host(pbx).await.map(|mut a| a.next()) {
        Ok(Some(addr)) => addr,
        Ok(None) | Err(_) => {
            return Line::fail("PBX", format!("{pbx} has no address"), todo);
        }
    };
    match options(addr).await {
        Ok(status) => Line::ok("PBX", format!("{pbx} answered OPTIONS with {status}")),
        Err(error) => Line::fail("PBX", format!("{pbx} ({addr}): {error}"), todo),
    }
}

/// An OPTIONS to `addr`, sent once a second for three seconds: the status line of the answer.
async fn options(addr: SocketAddr) -> Result<String, String> {
    let any: SocketAddr = if addr.is_ipv4() {
        ([0, 0, 0, 0], 0).into()
    } else {
        "[::]:0".parse().unwrap()
    };
    let socket = UdpSocket::bind(any).await.map_err(|e| e.to_string())?;
    // Connected, so that the refusal of a closed port comes back as an error at once.
    socket.connect(addr).await.map_err(|e| e.to_string())?;
    let local = socket.local_addr().map_err(|e| e.to_string())?;
    let sent_by = local.port();
    let request = format!(
        "OPTIONS sip:{addr} SIP/2.0\r\nVia: SIP/2.0/UDP 0.0.0.0:{sent_by};branch=z9hG4bKdoctor{sent_by};rport\r\nMax-Forwards: 70\r\nFrom: <sip:doctor@invalid>;tag=doctor{sent_by}\r\nTo: <sip:{addr}>\r\nCall-ID: doctor-{sent_by}@invalid\r\nCSeq: 1 OPTIONS\r\nContent-Length: 0\r\n\r\n"
    );
    let end = Instant::now() + PBX_WAIT;
    let mut buf = vec![0u8; 4096];
    while Instant::now() < end {
        socket
            .send(request.as_bytes())
            .await
            .map_err(|e| e.to_string())?;
        let wait = Duration::from_secs(1).min(end - Instant::now());
        match timeout(wait, socket.recv(&mut buf)).await {
            Ok(Ok(n)) => {
                let head = String::from_utf8_lossy(&buf[..n]);
                let first = head.lines().next().unwrap_or("");
                return if first.starts_with("SIP/2.0 ") {
                    Ok(first.trim_start_matches("SIP/2.0 ").to_string())
                } else {
                    Err(format!("it answered something that is not SIP ({first:?})"))
                };
            }
            Ok(Err(error)) => return Err(format!("nothing listens there ({error})")),
            Err(_) => {}
        }
    }
    Err("no answer within 3 s".into())
}

async fn check_sender(push_url: Option<&str>) -> Line {
    let Some(url) = push_url else {
        return Line::fail(
            "push sender",
            "push_url is not set",
            "Set push_url to the push sender (http://push-sender:8787/v1/push) or to your own push service; without it a call to a sleeping app is refused",
        );
    };
    let todo = "Start the push sender (docker compose up -d push-sender), and check that push_url names its host and port";
    let Some((host, port)) = host_port(url) else {
        return Line::fail(
            "push sender",
            format!("push_url {url:?} is not an http://host:port/path URL"),
            "Use plain http:// to the push sender; TLS is not spoken on this hop",
        );
    };
    match timeout(SENDER_WAIT, healthz(&host, port)).await {
        Ok(Ok((200, body))) => Line::ok(
            "push sender",
            format!("{host}:{port} /healthz answered {}", body.trim()),
        ),
        Ok(Ok((status, _))) => Line::fail(
            "push sender",
            format!("{host}:{port} /healthz answered {status}, not 200"),
            "Is this the push sender? A push service of your own must answer GET /healthz with 200",
        ),
        Ok(Err(error)) => Line::fail("push sender", format!("{host}:{port}: {error}"), todo),
        Err(_) => Line::fail(
            "push sender",
            format!("{host}:{port} did not answer in 3 s"),
            todo,
        ),
    }
}

/// The host and the port of `http://host[:port][/path]`.
fn host_port(url: &str) -> Option<(String, u16)> {
    let rest = url.strip_prefix("http://")?;
    let authority = rest.split('/').next()?;
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) if !host.ends_with(']') || host.starts_with('[') => {
            (host, port.parse::<u16>().ok()?)
        }
        _ => (authority, 80),
    };
    let host = host.trim_matches(['[', ']']);
    (!host.is_empty()).then(|| (host.to_string(), port))
}

/// `GET /healthz`: the status and the body.
async fn healthz(host: &str, port: u16) -> std::io::Result<(u16, String)> {
    let mut stream = TcpStream::connect((host, port)).await?;
    let authority = if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    };
    stream
        .write_all(
            format!("GET /healthz HTTP/1.1\r\nHost: {authority}\r\nConnection: close\r\n\r\n")
                .as_bytes(),
        )
        .await?;
    let mut answer = Vec::new();
    let mut chunk = [0u8; 1024];
    while answer.len() < 16 * 1024 {
        let n = stream.read(&mut chunk).await?;
        if n == 0 {
            break;
        }
        answer.extend_from_slice(&chunk[..n]);
    }
    let text = String::from_utf8_lossy(&answer);
    let status = text
        .lines()
        .next()
        .and_then(|l| l.split(' ').nth(1))
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidData, "no HTTP status line")
        })?;
    let body = text.split_once("\r\n\r\n").map_or("", |(_, b)| b);
    Ok((status, body.to_string()))
}

async fn check_registration(pbx: &str, user: &str, password: &str) -> Line {
    let todo = "Check the user and the password at the PBX, and that the PBX accepts a registration from this host";
    let (host, port) = match pbx.rsplit_once(':') {
        Some((host, port)) => match port.parse::<u16>() {
            Ok(port) => (host.trim_matches(['[', ']']).to_string(), port),
            Err(_) => (pbx.to_string(), 5060),
        },
        None => (pbx.to_string(), 5060),
    };
    let bound = UdpTransport::bind(([0, 0, 0, 0], 0).into()).await;
    let transport = match bound {
        Ok(transport) => transport,
        Err(error) => return Line::fail("registration", format!("no UDP socket ({error})"), todo),
    };
    let client = Client::new(Driver::start(transport));
    let account = Account {
        outbound_proxy: None,
        user: user.to_string(),
        password: password.to_string(),
        domain: host,
        port,
        transport: Transport::Udp,
    };
    match timeout(REGISTER_WAIT, client.keep_registered(account)).await {
        Ok(Ok(handle)) => match handle.unregister().await {
            Ok(()) => Line::ok(
                "registration",
                format!("{user} registered at {pbx} and was removed again"),
            ),
            Err(error) => Line::fail(
                "registration",
                format!("{user} registered, but removing it failed ({error})"),
                "The registration expires by itself; check that the PBX answers a REGISTER with Expires: 0",
            ),
        },
        Ok(Err(error)) => Line::fail("registration", format!("{user} at {pbx}: {error}"), todo),
        Err(_) => Line::fail(
            "registration",
            format!("{user} at {pbx}: no answer within 10 s"),
            todo,
        ),
    }
}
