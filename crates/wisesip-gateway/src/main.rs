//! `wisesip-gateway --config <file>`, and `wisesip-gateway doctor --config <file> [--user <u> --password <p>]`.

use wisesip_gateway::{Gateway, GatewayConfig, doctor};

const USAGE: &str = "usage: wisesip-gateway --config <file>\n       wisesip-gateway doctor --config <file> [--user <user> --password <password>]";

#[tokio::main(flavor = "current_thread")]
async fn main() {
    wisesip_gateway::logging::init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("doctor") {
        std::process::exit(run_doctor(&args[1..]).await);
    }
    let path = match args.as_slice() {
        [flag, path] if flag == "--config" => path.clone(),
        _ => {
            eprintln!("{USAGE}");
            std::process::exit(2);
        }
    };
    let config = match GatewayConfig::load(std::path::Path::new(&path)) {
        Ok(config) => config,
        Err(error) => {
            eprintln!("wisesip-gateway: {error}");
            std::process::exit(2);
        }
    };
    let gateway = match Gateway::start(config).await {
        Ok(gateway) => gateway,
        Err(error) => {
            eprintln!("wisesip-gateway: {error}");
            std::process::exit(1);
        }
    };
    println!("GATEWAY LISTENING sip={}", gateway.sip_addr().port());
    std::future::pending::<()>().await;
}

/// Runs the checks and prints a line for each; the exit code is 0 only when none failed.
async fn run_doctor(args: &[String]) -> i32 {
    let (mut config, mut user, mut password) = (None, None, None);
    let mut args = args.iter();
    while let Some(flag) = args.next() {
        let slot = match flag.as_str() {
            "--config" => &mut config,
            "--user" => &mut user,
            "--password" => &mut password,
            _ => {
                eprintln!("{USAGE}");
                return 2;
            }
        };
        match args.next() {
            Some(value) => *slot = Some(value.clone()),
            None => {
                eprintln!("{USAGE}");
                return 2;
            }
        }
    }
    let login = match (user, password) {
        (Some(user), Some(password)) => Some((user, password)),
        (None, None) => None,
        _ => {
            eprintln!("--user and --password go together\n{USAGE}");
            return 2;
        }
    };
    let Some(config) = config else {
        eprintln!("{USAGE}");
        return 2;
    };
    let lines = doctor::run(std::path::Path::new(&config), login).await;
    for line in &lines {
        println!("{}", line.text);
    }
    i32::from(lines.iter().any(|l| !l.ok))
}
