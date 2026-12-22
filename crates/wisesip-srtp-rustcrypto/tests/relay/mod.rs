//! What the loopback tests share: a provider that keeps what it encrypts, and a relay that keeps
//! every datagram.

use std::{
    io,
    net::SocketAddr,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{net::UdpSocket, time::Instant};
use wisesip_core::{SrtpError, SrtpKeys, SrtpProvider, SrtpSession, SrtpSuite};
use wisesip_sdp::{CryptoSuite, InlineKey, NegotiatedCrypto};
use wisesip_srtp_rustcrypto::RustCryptoSrtp;

pub type Packets = Arc<Mutex<Vec<Vec<u8>>>>;

/// The real provider, keeping what it was given to encrypt.
pub struct Recording(pub Packets);
pub struct RecordingSession(Box<dyn SrtpSession>, Packets);

impl SrtpProvider for Recording {
    fn session(&self, keys: &SrtpKeys) -> Box<dyn SrtpSession> {
        Box::new(RecordingSession(
            RustCryptoSrtp.session(keys),
            self.0.clone(),
        ))
    }
    fn generate_keys(&self, suite: SrtpSuite) -> io::Result<SrtpKeys> {
        RustCryptoSrtp.generate_keys(suite)
    }
}

impl SrtpSession for RecordingSession {
    fn rekeyed(&self, keys: &SrtpKeys) -> Box<dyn SrtpSession> {
        Box::new(RecordingSession(self.0.rekeyed(keys), self.1.clone()))
    }
    fn protect_rtp(&mut self, packet: &mut Vec<u8>) -> Result<(), SrtpError> {
        self.1.lock().unwrap().push(packet[12..].to_vec());
        self.0.protect_rtp(packet)
    }
    fn unprotect_rtp(&mut self, packet: &mut Vec<u8>) -> Result<(), SrtpError> {
        self.0.unprotect_rtp(packet)
    }
    fn protect_rtcp(&mut self, packet: &mut Vec<u8>) -> Result<(), SrtpError> {
        self.1.lock().unwrap().push(packet[8..].to_vec());
        self.0.protect_rtcp(packet)
    }
    fn unprotect_rtcp(&mut self, packet: &mut Vec<u8>) -> Result<(), SrtpError> {
        self.0.unprotect_rtcp(packet)
    }
}

/// An even port and the one above it.
pub async fn pair() -> (Arc<UdpSocket>, Arc<UdpSocket>) {
    loop {
        let rtp = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let port = rtp.local_addr().unwrap().port();
        if port % 2 == 0
            && let Ok(rtcp) = UdpSocket::bind(("127.0.0.1", port + 1)).await
        {
            return (Arc::new(rtp), Arc::new(rtcp));
        }
    }
}

/// Everything that comes in on `from` goes out of `to` to `target`, and into `wire`.
pub fn forward(from: Arc<UdpSocket>, to: Arc<UdpSocket>, target: SocketAddr, wire: Packets) {
    tokio::spawn(async move {
        let mut buf = [0u8; 2048];
        while let Ok((n, _)) = from.recv_from(&mut buf).await {
            wire.lock().unwrap().push(buf[..n].to_vec());
            let _ = to.send_to(&buf[..n], target).await;
        }
    });
}

pub fn key(first: u8) -> InlineKey {
    InlineKey {
        master_key: [first; 16],
        master_salt: [first + 1; 14],
    }
}

pub fn keys(suite: CryptoSuite, local: u8, remote: u8) -> Option<NegotiatedCrypto> {
    Some(NegotiatedCrypto {
        suite,
        local: key(local),
        remote: key(remote),
    })
}

pub fn port_of(port: u16) -> SocketAddr {
    ([127, 0, 0, 1], port).into()
}

pub async fn until(what: &str, done: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(15);
    while !done() {
        assert!(Instant::now() < deadline, "no {what}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

pub fn contains(datagram: &[u8], part: &[u8]) -> bool {
    datagram.windows(part.len()).any(|w| w == part)
}

/// The sequence number of the first RTP packet that comes in on `socket`.
pub async fn first_sequence(socket: &UdpSocket) -> u16 {
    let mut buf = [0u8; 2048];
    let heard = tokio::time::timeout(Duration::from_secs(15), socket.recv_from(&mut buf));
    heard.await.expect("no packet").unwrap();
    u16::from_be_bytes([buf[2], buf[3]])
}
