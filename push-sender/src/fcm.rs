//! Firebase Cloud Messaging, HTTP v1.
//!
//! Facts used (Google, "Using OAuth 2.0 for server to server applications" and Firebase's "Send a message
//! using the FCM HTTP v1 API", the `ErrorCode` and `AndroidMessagePriority` references): an access token is
//! asked for at the service account's `token_uri` with a form POST `grant_type=urn:ietf:params:oauth:grant-type:jwt-bearer`
//! and `assertion=<JWT>`, the JWT is RS256 with claims `iss` (the client email), `scope`
//! (`https://www.googleapis.com/auth/firebase.messaging`), `aud` (the token URI), `iat` and `exp` (at most an
//! hour after `iat`); the message goes to `POST https://fcm.googleapis.com/v1/projects/<id>/messages:send`
//! with `Authorization: Bearer <access token>`; `android.priority: HIGH` wakes a sleeping device and
//! `android.ttl: 0s` keeps FCM from storing the message; data values are strings; error `UNREGISTERED`
//! (HTTP 404) means the token is no longer valid.

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use jsonwebtoken::{Algorithm, EncodingKey, Header};
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::Mutex;

use crate::{PushRequest, SendError, config::FcmConfig};

const SCOPE: &str = "https://www.googleapis.com/auth/firebase.messaging";
const DEFAULT_TOKEN_URI: &str = "https://oauth2.googleapis.com/token";
/// The assertion lives 10 minutes (Google allows an hour).
const ASSERTION_LIFETIME: u64 = 600;
/// An access token is asked for again this long before it expires.
const MARGIN: Duration = Duration::from_secs(60);

/// The fields of the service-account file that this program uses. No `Debug`: it holds the private key.
#[derive(Deserialize)]
struct Account {
    project_id: String,
    private_key: String,
    client_email: String,
    #[serde(default)]
    private_key_id: Option<String>,
    #[serde(default)]
    token_uri: Option<String>,
}

#[derive(Serialize)]
struct Claims<'a> {
    iss: &'a str,
    scope: &'a str,
    aud: &'a str,
    iat: u64,
    exp: u64,
}

/// No `Debug`: it holds the signing key and the access token.
pub struct Fcm {
    client: Client,
    key: EncodingKey,
    key_id: Option<String>,
    client_email: String,
    token_uri: String,
    send_url: String,
    access: Mutex<Option<(String, Instant)>>,
}

impl Fcm {
    pub fn new(config: &FcmConfig, client: Client) -> Result<Fcm, String> {
        let path = &config.service_account_path;
        let text = std::fs::read_to_string(path).map_err(|e| {
            format!(
                "cannot read the service-account file {}: {e}",
                path.display()
            )
        })?;
        // The parser's own error is not shown: it may quote a value of the file.
        let account: Account = serde_json::from_str(&text).map_err(|_| {
            format!(
                "the service-account file {} is not the JSON Google gave out (project_id, private_key, client_email)",
                path.display()
            )
        })?;
        let key = EncodingKey::from_rsa_pem(account.private_key.as_bytes())
            .map_err(|_| format!("the private_key in {} is not an RSA PEM", path.display()))?;
        let project = account.project_id.trim();
        if project.is_empty()
            || !project.bytes().all(|b| {
                b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b':' || b == b'.'
            })
        {
            return Err(format!(
                "the project_id in {} is not usable",
                path.display()
            ));
        }
        Ok(Fcm {
            client,
            key,
            key_id: account.private_key_id,
            client_email: account.client_email,
            token_uri: account
                .token_uri
                .unwrap_or_else(|| DEFAULT_TOKEN_URI.into()),
            send_url: format!(
                "{}/v1/projects/{project}/messages:send",
                config.endpoint.trim_end_matches('/')
            ),
            access: Mutex::new(None),
        })
    }

    /// The access token: asked for once, handed out until a minute before it expires. Pushes that arrive
    /// together wait for the one lock, so they share one token.
    async fn access_token(&self) -> Result<String, SendError> {
        let mut cached = self.access.lock().await;
        if let Some((token, until)) = cached.as_ref()
            && Instant::now() < *until
        {
            return Ok(token.clone());
        }
        let mut header = Header::new(Algorithm::RS256);
        header.kid.clone_from(&self.key_id);
        let iat = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let claims = Claims {
            iss: &self.client_email,
            scope: SCOPE,
            aud: &self.token_uri,
            iat,
            exp: iat + ASSERTION_LIFETIME,
        };
        let assertion = jsonwebtoken::encode(&header, &claims, &self.key).map_err(|_| {
            SendError::Refused("the service-account key could not sign an assertion".into())
        })?;
        // A JWT is base64url and dots: nothing in it needs escaping in a form.
        let form = format!(
            "grant_type=urn%3Aietf%3Aparams%3Aoauth%3Agrant-type%3Ajwt-bearer&assertion={assertion}"
        );
        let response = self
            .client
            .post(&self.token_uri)
            .header("content-type", "application/x-www-form-urlencoded")
            .body(form)
            .send()
            .await
            .map_err(|e| {
                SendError::Refused(format!(
                    "Google's token endpoint could not be reached: {}",
                    e.without_url()
                ))
            })?;
        let status = response.status().as_u16();
        let body: Value = response.json().await.unwrap_or(Value::Null);
        let (Some(token), 200) = (body["access_token"].as_str(), status) else {
            let error = body["error"].as_str().unwrap_or_default();
            return Err(SendError::Refused(
                format!("Google's token endpoint answered {status} {error}")
                    .trim_end()
                    .to_string(),
            ));
        };
        let lifetime = Duration::from_secs(body["expires_in"].as_u64().unwrap_or(0));
        *cached = Some((
            token.to_string(),
            Instant::now() + lifetime.saturating_sub(MARGIN),
        ));
        Ok(token.to_string())
    }

    pub async fn send(&self, push: &PushRequest) -> Result<(), SendError> {
        if push.token.is_empty() {
            return Err(SendError::BadRequest(
                "an FCM push needs a registration token".into(),
            ));
        }
        let access = self.access_token().await?;
        let message = json!({ "message": {
            "token": push.token,
            "data": {
                "call_id": push.call_id,
                "caller": push.caller,
                "caller_name": push.caller_name,
                "video": push.video.to_string(),
            },
            "android": { "priority": "HIGH", "ttl": "0s" },
        }});
        let response = self
            .client
            .post(&self.send_url)
            .bearer_auth(&access)
            .json(&message)
            .send()
            .await
            .map_err(|e| {
                SendError::Refused(format!("FCM could not be reached: {}", e.without_url()))
            })?;
        let status = response.status().as_u16();
        if status == 200 {
            return Ok(());
        }
        let body: Value = response.json().await.unwrap_or(Value::Null);
        let error = &body["error"];
        let unregistered = error["details"]
            .as_array()
            .is_some_and(|d| d.iter().any(|d| d["errorCode"] == "UNREGISTERED"));
        if status == 404 && unregistered {
            return Err(SendError::TokenInvalid);
        }
        if status == 401 {
            // The access token was refused: ask for a new one with the next push.
            *self.access.lock().await = None;
        }
        let reason = error["status"].as_str().unwrap_or_default();
        Err(SendError::Refused(
            format!("FCM answered {status} {reason}")
                .trim_end()
                .to_string(),
        ))
    }
}
