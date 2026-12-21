//! TLS for the Core, behind a provider trait: the Core cuts a TLS stream into SIP messages but
//! holds no crypto. A plugin crate implements [`TlsProvider`].

use crate::transport::{Datagrams, StreamTransport};
use std::{fmt, future::Future, io, net::SocketAddr, pin::Pin, time::Duration};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    net::TcpStream,
};

/// An encrypted byte stream, as a provider hands it over.
pub trait TlsStream: AsyncRead + AsyncWrite + Send + Unpin + 'static {}

impl<T: AsyncRead + AsyncWrite + Send + Unpin + 'static> TlsStream for T {}

/// Why a handshake failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TlsErrorKind {
    /// The server's certificate has expired (or is not valid yet).
    Expired,
    /// The certificate is for another name than the one connected to.
    WrongName,
    /// The certificate was issued by an authority that is not trusted.
    UnknownIssuer,
    /// Any other failure of the handshake.
    Handshake,
    /// The CA file cannot be read, or holds no usable certificate.
    CaFile,
    /// The connection failed while setting up.
    Io,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TlsError {
    pub kind: TlsErrorKind,
    /// What the TLS library said, for the log.
    pub detail: String,
}

impl fmt::Display for TlsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let sentence = match self.kind {
            TlsErrorKind::Expired => "the server's certificate has expired",
            TlsErrorKind::WrongName => "the server's certificate is for another name",
            TlsErrorKind::UnknownIssuer => "the server's certificate comes from an unknown issuer",
            TlsErrorKind::Handshake => "the TLS handshake failed",
            TlsErrorKind::CaFile => "the CA file cannot be used",
            TlsErrorKind::Io => "the connection failed during the TLS handshake",
        };
        if self.detail.is_empty() {
            f.write_str(sentence)
        } else {
            write!(f, "{sentence} ({})", self.detail)
        }
    }
}

impl std::error::Error for TlsError {}

impl From<TlsError> for io::Error {
    fn from(e: TlsError) -> io::Error {
        let kind = match e.kind {
            TlsErrorKind::Io => io::ErrorKind::ConnectionAborted,
            _ => io::ErrorKind::InvalidData,
        };
        io::Error::new(kind, e)
    }
}

/// A handshake in progress.
pub type TlsConnecting = Pin<Box<dyn Future<Output = Result<Box<dyn TlsStream>, TlsError>> + Send>>;

/// The TLS client side, supplied by a plugin.
pub trait TlsProvider: Send + Sync + 'static {
    /// Run the client handshake over `tcp`, verifying the server's certificate for
    /// `server_name`.
    fn connect(&self, server_name: &str, tcp: TcpStream) -> TlsConnecting;
}

/// A TLS connection to the registrar.
pub struct TlsTransport {
    inner: StreamTransport<Box<dyn TlsStream>>,
}

impl fmt::Debug for TlsTransport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TlsTransport")
            .field("peer", &self.inner.peer_addr())
            .finish_non_exhaustive()
    }
}

impl TlsTransport {
    /// Connect to `host`, trying each address it resolves to, and run the handshake through
    /// `provider`. The certificate is checked for the name `host`.
    pub async fn connect_host(
        host: &str,
        port: u16,
        provider: &dyn TlsProvider,
    ) -> io::Result<Self> {
        let tcp = TcpStream::connect((host, port)).await?;
        // Signalling messages are small and each one matters now.
        tcp.set_nodelay(true)?;
        let (local, peer) = (tcp.local_addr()?, tcp.peer_addr()?);
        let stream = provider.connect(host, tcp).await?;
        Ok(TlsTransport {
            inner: StreamTransport::new(stream, local, peer),
        })
    }

    /// How long one message may take to write before the connection counts as finished.
    pub fn with_write_timeout(mut self, write_timeout: Duration) -> Self {
        self.inner = self.inner.with_write_timeout(write_timeout);
        self
    }

    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.inner.local_addr()
    }

    pub fn peer_addr(&self) -> SocketAddr {
        self.inner.peer_addr()
    }
}

impl Datagrams for TlsTransport {
    async fn send_to(&self, bytes: &[u8], to: SocketAddr) -> io::Result<usize> {
        self.inner.send_to(bytes, to).await
    }

    async fn recv_from(&self, buf: &mut [u8]) -> io::Result<(usize, SocketAddr)> {
        self.inner.recv_from(buf).await
    }
}
