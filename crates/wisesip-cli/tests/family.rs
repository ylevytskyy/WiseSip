//! Which family the CLI takes for SIP over UDP.

use std::{
    net::{SocketAddr, UdpSocket},
    process::{Child, Command, Stdio},
    time::Duration,
};

/// Ends the program when the test is over.
struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn listen(domain: &str, port: u16) -> Running {
    let program = Command::new(env!("CARGO_BIN_EXE_wisesip"))
        .args(["listen", "--auto-answer", "--user", "a", "--password", "b"])
        .args(["--domain", domain, "--port", &port.to_string()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    Running(program.unwrap())
}

/// The first request that comes to `socket`, and from where.
fn request(socket: &UdpSocket) -> (String, SocketAddr) {
    socket
        .set_read_timeout(Some(Duration::from_secs(20)))
        .unwrap();
    let mut buf = [0; 2000];
    let (len, from) = socket.recv_from(&mut buf).expect("nothing came");
    (String::from_utf8(buf[..len].to_vec()).unwrap(), from)
}

#[test]
fn a_server_that_only_ipv6_leads_to_gets_an_ipv6_client() {
    let server = UdpSocket::bind("[::1]:0").unwrap();
    let _client = listen("::1", server.local_addr().unwrap().port());
    let (register, from) = request(&server);
    assert_eq!(from.ip().to_string(), "::1");
    assert!(register.starts_with("REGISTER sip:[::1] SIP/2.0\r\n"));
    let contact = register.lines().find(|l| l.starts_with("Contact:"));
    let at = format!("@[::1]:{}", from.port());
    assert!(contact.is_some_and(|c| c.contains(&at)), "{register}");
}

#[test]
fn a_server_with_both_gets_an_ipv4_client() {
    // `localhost` is at both addresses, and somebody is at this port of both.
    let (four, six) = loop {
        let four = UdpSocket::bind("127.0.0.1:0").unwrap();
        let port = four.local_addr().unwrap().port();
        if let Ok(six) = UdpSocket::bind(("::1", port)) {
            break (four, six);
        }
    };
    let _client = listen("localhost", four.local_addr().unwrap().port());
    let (_, from) = request(&four);
    assert_eq!(from.ip().to_string(), "127.0.0.1");
    six.set_nonblocking(true).unwrap();
    assert!(six.recv_from(&mut [0; 100]).is_err());
}
