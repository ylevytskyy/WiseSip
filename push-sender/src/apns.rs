//! Apple Push Notification service: HTTP/2 POST to `/3/device/<token>` with a provider token (an ES256 JWT).
//!
//! Facts used (Apple, "Sending notification requests to APNs", "Establishing a token-based connection to
//! APNs", "Handling notification responses from APNs"): hosts `api.push.apple.com` and
//! `api.sandbox.push.apple.com`; headers `authorization: bearer <jwt>`, `apns-topic` (the bundle id plus
//! `.voip` for a VoIP push), `apns-push-type: voip`, `apns-priority: 10` (at once), `apns-expiration: 0`
//! (try once, do not store); the JWT header has `alg: ES256` and `kid`, the claims `iss` (team id) and
//! `iat`; a token older than an hour is refused and one made more often than every 20 minutes too; status
//! 410 with reason `Unregistered` means the device token is no longer active for the topic.

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use jsonwebtoken::{Algorithm, EncodingKey, Header};
use reqwest::Client;
use serde::Serialize;
use serde_json::{Value, json};
use tokio::sync::Mutex;

use crate::{PushRequest, SendError, config::ApnsConfig};

/// A provider token is made again after 50 minutes: inside Apple's window of 20 to 60.
const RENEW_AFTER: Duration = Duration::from_secs(50 * 60);

#[derive(Serialize)]
struct Claims<'a> {
    iss: &'a str,
    iat: u64,
}

/// No `Debug`: it holds the signing key and the provider token.
pub struct Apns {
    client: Client,
    key: EncodingKey,
    key_id: String,
    team_id: String,
    endpoint: String,
    sandbox_endpoint: String,
    token: Mutex<Option<(String, Instant)>>,
}

impl Apns {
    pub fn new(config: &ApnsConfig, client: Client) -> Result<Apns, String> {
        let pem = std::fs::read(&config.key_path).map_err(|e| {
            format!(
                "cannot read the APNs key {}: {e}",
                config.key_path.display()
            )
        })?;
        let key = EncodingKey::from_ec_pem(&pem).map_err(|_| {
            format!(
                "the APNs key {} is not a P-256 PKCS#8 PEM (the .p8 file)",
                config.key_path.display()
            )
        })?;
        Ok(Apns {
            client,
            key,
            key_id: config.key_id.clone(),
            team_id: config.team_id.clone(),
            endpoint: config.endpoint.trim_end_matches('/').to_string(),
            sandbox_endpoint: config.sandbox_endpoint.trim_end_matches('/').to_string(),
            token: Mutex::new(None),
        })
    }

    /// The provider token: made once, handed out until it is 50 minutes old. Pushes that arrive together
    /// wait for the one lock, so they share one token.
    async fn provider_token(&self) -> Result<String, SendError> {
        let mut cached = self.token.lock().await;
        if let Some((jwt, made)) = cached.as_ref()
            && made.elapsed() < RENEW_AFTER
        {
            return Ok(jwt.clone());
        }
        let mut header = Header::new(Algorithm::ES256);
        header.typ = None; // Apple's header is alg and kid only
        header.kid = Some(self.key_id.clone());
        let iat = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let jwt = jsonwebtoken::encode(
            &header,
            &Claims {
                iss: &self.team_id,
                iat,
            },
            &self.key,
        )
        .map_err(|_| SendError::Refused("the APNs key could not sign a provider token".into()))?;
        *cached = Some((jwt.clone(), Instant::now()));
        Ok(jwt)
    }

    pub async fn send(&self, push: &PushRequest) -> Result<(), SendError> {
        if push.token.is_empty()
            || push.token.len() > 200
            || !push.token.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(SendError::BadRequest(
                "an APNs device token is a hexadecimal string".into(),
            ));
        }
        let Some(topic) = push.topic.as_deref().filter(|t| !t.is_empty()) else {
            return Err(SendError::BadRequest(
                "an APNs push needs the app's bundle id as topic".into(),
            ));
        };
        let topic = if topic.ends_with(".voip") {
            topic.to_string()
        } else {
            format!("{topic}.voip")
        };
        let endpoint = if push.sandbox {
            &self.sandbox_endpoint
        } else {
            &self.endpoint
        };
        let jwt = self.provider_token().await?;
        let payload = json!({ "wisesip": {
            "call_id": push.call_id,
            "caller": push.caller,
            "caller_name": push.caller_name,
            "video": push.video,
        }});
        let response = self
            .client
            .post(format!("{endpoint}/3/device/{}", push.token))
            .header("authorization", format!("bearer {jwt}"))
            .header("apns-topic", topic)
            .header("apns-push-type", "voip")
            .header("apns-priority", "10")
            .header("apns-expiration", "0")
            .json(&payload)
            .send()
            .await
            .map_err(|e| {
                SendError::Refused(format!("APNs could not be reached: {}", e.without_url()))
            })?;
        let status = response.status().as_u16();
        if status == 200 {
            return Ok(());
        }
        let body = response.text().await.unwrap_or_default();
        let reason = serde_json::from_str::<Value>(&body)
            .ok()
            .and_then(|v| v["reason"].as_str().map(str::to_string))
            .unwrap_or_default();
        match status {
            410 => Err(SendError::TokenInvalid),
            _ => {
                if reason == "ExpiredProviderToken" {
                    // Make a new provider token for the next push.
                    *self.token.lock().await = None;
                }
                Err(SendError::Refused(
                    format!("APNs answered {status} {reason}")
                        .trim_end()
                        .to_string(),
                ))
            }
        }
    }
}
