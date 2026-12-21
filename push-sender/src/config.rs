//! The sender's settings: one TOML file. Nothing secret is in it, only the paths of the key files.

use std::path::{Path, PathBuf};

use serde::Deserialize;

/// Apple's production and development servers (HTTP/2 over TLS).
pub const APNS_PRODUCTION: &str = "https://api.push.apple.com";
pub const APNS_SANDBOX: &str = "https://api.sandbox.push.apple.com";
/// Google's FCM HTTP v1 host.
pub const FCM_ENDPOINT: &str = "https://fcm.googleapis.com";

/// The Push Gateway waits 3 s for each attempt, so the sender answers it before that.
const VENDOR_TIMEOUT_MS: u64 = 2700;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// Where the Push Gateway's JSON POST arrives. Keep it on localhost.
    #[serde(default = "default_listen")]
    pub listen: String,
    /// A PEM file of the one root certificate to trust for Apple and Google instead of the system's
    /// (for a test's own server, or a proxy that re-signs TLS). Absent: the system's roots.
    pub root_ca: Option<PathBuf>,
    /// How long one push may take at the vendor, token requests included.
    #[serde(default = "default_vendor_timeout_ms")]
    pub vendor_timeout_ms: u64,
    pub apns: Option<ApnsConfig>,
    pub fcm: Option<FcmConfig>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApnsConfig {
    /// The `.p8` file Apple gave out (a PKCS#8 PEM of a P-256 key).
    pub key_path: PathBuf,
    /// The 10-character key id.
    pub key_id: String,
    /// The 10-character team id.
    pub team_id: String,
    #[serde(default = "default_apns_endpoint")]
    pub endpoint: String,
    #[serde(default = "default_apns_sandbox_endpoint")]
    pub sandbox_endpoint: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FcmConfig {
    /// The service-account JSON file of the Firebase project.
    pub service_account_path: PathBuf,
    #[serde(default = "default_fcm_endpoint")]
    pub endpoint: String,
}

fn default_listen() -> String {
    "127.0.0.1:8787".into()
}
fn default_vendor_timeout_ms() -> u64 {
    VENDOR_TIMEOUT_MS
}
fn default_apns_endpoint() -> String {
    APNS_PRODUCTION.into()
}
fn default_apns_sandbox_endpoint() -> String {
    APNS_SANDBOX.into()
}
fn default_fcm_endpoint() -> String {
    FCM_ENDPOINT.into()
}

impl Config {
    pub fn load(path: &Path) -> Result<Config, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("cannot read the config {}: {e}", path.display()))?;
        toml::from_str(&text)
            .map_err(|e| format!("the config {} is not valid: {e}", path.display()))
    }
}
