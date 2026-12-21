//! `wisesip-testproxy [--port <n>]`: a registrar and proxy that runs until it is killed.

use std::io::Write;
use wisesip_testproxy::TestProxy;

fn main() {
    let mut args = std::env::args().skip(1);
    let mut port = 0u16;
    while let Some(arg) = args.next() {
        match (arg.as_str(), args.next().map(|v| v.parse::<u16>())) {
            ("--port", Some(Ok(n))) => port = n,
            _ => {
                eprintln!("usage: wisesip-testproxy [--port <n>]");
                std::process::exit(2);
            }
        }
    }
    let proxy = match TestProxy::start(port) {
        Ok(proxy) => proxy,
        Err(e) => {
            eprintln!("wisesip-testproxy: cannot bind port {port}: {e}");
            std::process::exit(1);
        }
    };
    println!("LISTENING {}", proxy.addr().port());
    let _ = std::io::stdout().flush();
    loop {
        std::thread::park();
    }
}
