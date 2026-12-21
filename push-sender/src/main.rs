//! `wisesip-push-sender --config <file>`: takes the Push Gateway's JSON POST and sends it to Apple or Google.
//! `wisesip-push-sender test-push --config <file> --platform apns|fcm --token <t> [--topic <bundle id>] [--sandbox]`
//! sends one push for a made-up call and prints the vendor's answer.
//!
//! Secrets (the APNs key, the Google service-account key, device tokens, the tokens made from them) are
//! never printed, logged or put into an answer: the types that hold them have no `Debug`, and the
//! errors that leave this program say only what the vendor said.

mod apns;
mod config;
mod fcm;
mod logging;

use std::{sync::Arc, time::Duration};

use axum::{
    Json, Router,
    extract::State,
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post},
};
use config::Config;
use serde::Deserialize;
use serde_json::json;

/// The gateway's push, as `wisesip-gateway` writes it (extra fields, such as `sent_at_ms`, are ignored).
/// No `Debug`: it holds a device token.
#[derive(Deserialize)]
pub struct PushRequest {
    /// `apns`, `fcm` or `webhook` (the last is not this program's).
    pub platform: String,
    pub token: String,
    /// APNs: the app's bundle id.
    #[serde(default)]
    pub topic: Option<String>,
    #[serde(default)]
    pub sandbox: bool,
    /// The SIP Call-ID of the INVITE that waits for the app.
    pub call_id: String,
    pub caller: String,
    #[serde(default)]
    pub caller_name: String,
    #[serde(default)]
    pub video: bool,
}

/// Why a push was not sent. The text never holds a secret.
pub enum SendError {
    /// The vendor says the device token is no longer valid (answered 410).
    TokenInvalid,
    /// The request itself is wrong (answered 400).
    BadRequest(String),
    /// That platform has no settings in the config (answered 503).
    NotConfigured(&'static str),
    /// The vendor refused, or could not be reached (answered 502).
    Refused(String),
}

impl IntoResponse for SendError {
    fn into_response(self) -> Response {
        let (status, error) = match self {
            SendError::TokenInvalid => (
                StatusCode::GONE,
                "the device token is no longer valid".to_string(),
            ),
            SendError::BadRequest(why) => (StatusCode::BAD_REQUEST, why),
            SendError::NotConfigured(platform) => (
                StatusCode::SERVICE_UNAVAILABLE,
                format!("{platform} is not configured"),
            ),
            SendError::Refused(why) => (StatusCode::BAD_GATEWAY, why),
        };
        (status, Json(json!({ "error": error }))).into_response()
    }
}

struct Senders {
    apns: Option<apns::Apns>,
    fcm: Option<fcm::Fcm>,
    timeout: Duration,
}

impl Senders {
    fn new(config: &Config) -> Result<Senders, String> {
        let client = http_client(config)?;
        Ok(Senders {
            apns: config
                .apns
                .as_ref()
                .map(|c| apns::Apns::new(c, client.clone()))
                .transpose()?,
            fcm: config
                .fcm
                .as_ref()
                .map(|c| fcm::Fcm::new(c, client.clone()))
                .transpose()?,
            timeout: Duration::from_millis(config.vendor_timeout_ms),
        })
    }

    async fn send(&self, push: &PushRequest) -> Result<(), SendError> {
        let sending = async {
            match push.platform.as_str() {
                "apns" => match &self.apns {
                    Some(apns) => apns.send(push).await,
                    None => Err(SendError::NotConfigured("apns")),
                },
                "fcm" => match &self.fcm {
                    Some(fcm) => fcm.send(push).await,
                    None => Err(SendError::NotConfigured("fcm")),
                },
                other => Err(SendError::BadRequest(format!(
                    "the platform {other:?} is not sent by this program (apns or fcm)"
                ))),
            }
        };
        match tokio::time::timeout(self.timeout, sending).await {
            Ok(result) => result,
            Err(_) => Err(SendError::Refused(
                "the vendor did not answer in time".into(),
            )),
        }
    }
}

/// One HTTP client for both vendors: HTTP/2 over rustls, with the system's roots or the one in `root_ca`.
fn http_client(config: &Config) -> Result<reqwest::Client, String> {
    let mut builder = reqwest::Client::builder().connect_timeout(Duration::from_secs(2));
    if let Some(path) = &config.root_ca {
        let pem = std::fs::read(path)
            .map_err(|e| format!("cannot read root_ca {}: {e}", path.display()))?;
        let root = reqwest::Certificate::from_pem(&pem)
            .map_err(|_| format!("root_ca {} is not a PEM certificate", path.display()))?;
        builder = builder.tls_certs_only([root]);
    }
    builder
        .build()
        .map_err(|e| format!("cannot build the HTTP client: {e}"))
}

async fn push(
    State(senders): State<Arc<Senders>>,
    Json(push): Json<PushRequest>,
) -> Result<Json<serde_json::Value>, SendError> {
    match senders.send(&push).await {
        Ok(()) => Ok(Json(json!({}))),
        Err(error) => {
            if let SendError::Refused(why) = &error {
                tracing::warn!(platform = %push.platform, %why, "a push was refused");
            }
            Err(error)
        }
    }
}

async fn healthz(State(senders): State<Arc<Senders>>) -> Json<serde_json::Value> {
    let state = |on: bool| if on { "configured" } else { "absent" };
    Json(json!({ "apns": state(senders.apns.is_some()), "fcm": state(senders.fcm.is_some()) }))
}

fn usage() -> ! {
    eprintln!(
        "usage: wisesip-push-sender --config <file>\n       wisesip-push-sender test-push --config <file> --platform apns|fcm --token <token> [--topic <bundle id>] [--sandbox]"
    );
    std::process::exit(2);
}

#[tokio::main]
async fn main() {
    logging::init();
    let mut args = std::env::args().skip(1).peekable();
    let test_push = args.peek().is_some_and(|a| a == "test-push");
    if test_push {
        args.next();
    }
    let (mut config_path, mut platform, mut token, mut topic, mut sandbox) =
        (None, None, None, None, false);
    while let Some(flag) = args.next() {
        match flag.as_str() {
            "--config" => config_path = args.next(),
            "--platform" if test_push => platform = args.next(),
            "--token" if test_push => token = args.next(),
            "--topic" if test_push => topic = args.next(),
            "--sandbox" if test_push => sandbox = true,
            _ => usage(),
        }
    }
    let Some(config_path) = config_path else {
        usage()
    };
    let config = match Config::load(std::path::Path::new(&config_path)) {
        Ok(config) => config,
        Err(error) => {
            eprintln!("wisesip-push-sender: {error}");
            std::process::exit(2);
        }
    };
    let senders = match Senders::new(&config) {
        Ok(senders) => Arc::new(senders),
        Err(error) => {
            eprintln!("wisesip-push-sender: {error}");
            std::process::exit(2);
        }
    };

    if test_push {
        let (Some(platform), Some(token)) = (platform, token) else {
            usage()
        };
        let request = PushRequest {
            platform,
            token,
            topic,
            sandbox,
            call_id: "wisesip-test-push".into(),
            caller: "wisesip-test".into(),
            caller_name: "WiseSip test push".into(),
            video: false,
        };
        match senders.send(&request).await {
            Ok(()) => println!("OK: the vendor accepted the push"),
            Err(SendError::TokenInvalid) => {
                println!("FAIL: the vendor says this device token is no longer valid");
                std::process::exit(1);
            }
            Err(SendError::BadRequest(why) | SendError::Refused(why)) => {
                println!("FAIL: {why}");
                std::process::exit(1);
            }
            Err(SendError::NotConfigured(platform)) => {
                println!("FAIL: {platform} is not configured in {config_path}");
                std::process::exit(1);
            }
        }
        return;
    }

    let listener = match tokio::net::TcpListener::bind(&config.listen).await {
        Ok(listener) => listener,
        Err(error) => {
            eprintln!(
                "wisesip-push-sender: cannot listen on {}: {error}",
                config.listen
            );
            std::process::exit(1);
        }
    };
    let app = Router::new()
        .route("/healthz", get(healthz))
        .route("/v1/push", post(self::push))
        .with_state(senders);
    match listener.local_addr() {
        Ok(addr) => println!("PUSH-SENDER LISTENING http={addr}"),
        Err(error) => {
            eprintln!("wisesip-push-sender: {error}");
            std::process::exit(1);
        }
    }
    if let Err(error) = axum::serve(listener, app).await {
        eprintln!("wisesip-push-sender: {error}");
        std::process::exit(1);
    }
}
