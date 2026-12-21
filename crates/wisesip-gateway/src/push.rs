//! Sending a push: the gateway hands each push to a sender as a small JSON POST.
//!
//! The POST is hand-written HTTP/1.1 over a TCP connection (plain HTTP only: the sender runs on
//! the same host, and a customer's own push service is reached through a proxy of theirs if it
//! needs TLS).

use std::{
    io,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use serde::Serialize;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    time::timeout,
};

use crate::store::Platform;

/// How long one attempt to deliver a push may take, from connecting to the status line.
const ATTEMPT: Duration = Duration::from_secs(3);
/// The largest answer head read.
const MAX_HEAD: usize = 16 * 1024;

/// One push. No `Debug`: it holds a device token.
#[derive(Clone, Serialize)]
pub struct Push {
    pub platform: Platform,
    pub token: String,
    pub topic: Option<String>,
    pub sandbox: bool,
    /// The SIP Call-ID of the INVITE that waits for the app.
    pub call_id: String,
    pub caller: String,
    pub caller_name: String,
    pub video: bool,
    pub sent_at_ms: u64,
}

impl Push {
    /// The milliseconds since the epoch, for `sent_at_ms`.
    pub fn now_ms() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum PushError {
    /// The sender says the device token is no longer valid (410).
    TokenInvalid,
    /// Anything else: an unreachable sender, a timeout, a status other than 2xx.
    Failed(String),
}

pub trait PushSender: Send + Sync + 'static {
    fn send(&self, push: &Push) -> impl Future<Output = Result<(), PushError>> + Send;
}

/// POSTs the push as JSON to `push_url`: 3 s for each attempt, one more attempt after a failure
/// (but none after a 410).
pub struct WebhookSender {
    host: String,
    port: u16,
    path: String,
}

impl WebhookSender {
    /// `url` is `http://host[:port][/path]`.
    pub fn new(url: &str) -> Result<WebhookSender, String> {
        let rest = url
            .strip_prefix("http://")
            .ok_or_else(|| format!("push_url {url:?} is not an http:// URL"))?;
        let (authority, path) = match rest.find('/') {
            Some(at) => (&rest[..at], rest[at..].to_string()),
            None => (rest, "/".to_string()),
        };
        let (host, port) = match authority.rsplit_once(':') {
            Some((host, port)) if !host.ends_with(']') || host.starts_with('[') => (
                host,
                port.parse::<u16>()
                    .map_err(|_| format!("push_url {url:?} has a bad port"))?,
            ),
            _ => (authority, 80),
        };
        let host = host.trim_matches(['[', ']']);
        if host.is_empty() || path.bytes().any(|b| b <= b' ' || b == 0x7f) {
            return Err(format!("push_url {url:?} is not usable"));
        }
        Ok(WebhookSender {
            host: host.to_string(),
            port,
            path,
        })
    }

    async fn attempt(&self, body: &[u8]) -> io::Result<u16> {
        let mut stream = TcpStream::connect((self.host.as_str(), self.port)).await?;
        let authority = if self.host.contains(':') {
            format!("[{}]:{}", self.host, self.port)
        } else {
            format!("{}:{}", self.host, self.port)
        };
        let head = format!(
            "POST {} HTTP/1.1\r\nHost: {authority}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            self.path,
            body.len()
        );
        stream.write_all(head.as_bytes()).await?;
        stream.write_all(body).await?;
        let mut answer = Vec::new();
        let mut chunk = [0u8; 1024];
        while !answer.windows(2).any(|w| w == b"\r\n") && answer.len() < MAX_HEAD {
            let n = stream.read(&mut chunk).await?;
            if n == 0 {
                break;
            }
            answer.extend_from_slice(&chunk[..n]);
        }
        let line = String::from_utf8_lossy(&answer);
        line.lines()
            .next()
            .and_then(|l| l.split(' ').nth(1))
            .and_then(|s| s.parse().ok())
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "no HTTP status line"))
    }
}

impl PushSender for WebhookSender {
    async fn send(&self, push: &Push) -> Result<(), PushError> {
        let body = serde_json::to_vec(push).map_err(|e| PushError::Failed(e.to_string()))?;
        let mut last = String::new();
        for _ in 0..2 {
            match timeout(ATTEMPT, self.attempt(&body)).await {
                Ok(Ok(200..=299)) => return Ok(()),
                Ok(Ok(410)) => return Err(PushError::TokenInvalid),
                Ok(Ok(status)) => last = format!("the sender answered {status}"),
                Ok(Err(error)) => last = format!("the sender: {error}"),
                Err(_) => last = "the sender did not answer in 3 s".into(),
            }
        }
        Err(PushError::Failed(last))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_push_url_names_a_host_a_port_and_a_path_and_only_plain_http_is_taken() {
        let sender = WebhookSender::new("http://127.0.0.1:8787/v1/push").unwrap();
        assert_eq!(
            (sender.host.as_str(), sender.port, sender.path.as_str()),
            ("127.0.0.1", 8787, "/v1/push")
        );
        let bare = WebhookSender::new("http://push.example").unwrap();
        assert_eq!(
            (bare.host.as_str(), bare.port, bare.path.as_str()),
            ("push.example", 80, "/")
        );
        let v6 = WebhookSender::new("http://[::1]:9/p").unwrap();
        assert_eq!((v6.host.as_str(), v6.port), ("::1", 9));
        assert!(WebhookSender::new("https://push.example/").is_err());
        assert!(WebhookSender::new("http://h:notaport/").is_err());
        assert!(WebhookSender::new("http:///x").is_err());
    }
}
