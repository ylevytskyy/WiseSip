//! HTTP/SIP Digest authentication (RFC 7616, RFC 2617 form, RFC 3261 section 22).
//!
//! Supports MD5 and SHA-256 with `qop=auth` or no qop. `-sess` variants, SHA-512-256 (RFC 8760),
//! `auth-int`, `userhash` and `charset` are refused with [`DigestError::Unsupported`].

use std::fmt::Write as _;

use wisesip_crypto::{md5, sha256};

use crate::message::{Challenge, Headers, Method, Uri};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Algorithm {
    Md5,
    Sha256,
}

impl Algorithm {
    fn token(self) -> &'static str {
        match self {
            Algorithm::Md5 => "MD5",
            Algorithm::Sha256 => "SHA-256",
        }
    }

    fn hex(self, data: &str) -> String {
        let bytes = data.as_bytes();
        match self {
            Algorithm::Md5 => to_hex(&md5(bytes)),
            Algorithm::Sha256 => to_hex(&sha256(bytes)),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Qop {
    Auth,
    AuthInt,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DigestChallenge {
    pub realm: String,
    pub nonce: String,
    pub opaque: Option<String>,
    pub algorithm: Algorithm,
    pub qop: Vec<Qop>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DigestError {
    #[error("malformed digest challenge: {0}")]
    Malformed(String),
    #[error("unsupported digest feature: {0}")]
    Unsupported(String),
    #[error("{0} contains a control character")]
    ControlCharacter(&'static str),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Credentials {
    pub username: String,
    pub password: String,
}

/// Unsupported algorithms are kept apart from the typed `Algorithm`, so they are refused when
/// parsing rather than silently treated as MD5.
impl TryFrom<&Challenge> for DigestChallenge {
    type Error = DigestError;

    fn try_from(ch: &Challenge) -> Result<Self, DigestError> {
        if !ch.scheme.eq_ignore_ascii_case("Digest") {
            return Err(DigestError::Unsupported(format!("scheme {}", ch.scheme)));
        }
        let required = |name: &str| {
            ch.param(name)
                .map(str::to_string)
                .ok_or_else(|| DigestError::Malformed(format!("missing {name}")))
        };
        let realm = required("realm")?;
        let nonce = required("nonce")?;
        let algorithm = match ch.param("algorithm") {
            None => Algorithm::Md5,
            Some(a) if a.eq_ignore_ascii_case("MD5") => Algorithm::Md5,
            Some(a) if a.eq_ignore_ascii_case("SHA-256") => Algorithm::Sha256,
            Some(a) => return Err(DigestError::Unsupported(format!("algorithm {a}"))),
        };
        let qop = ch
            .param("qop")
            .map(|list| {
                list.split(',')
                    .filter_map(|t| match t.trim().to_ascii_lowercase().as_str() {
                        "auth" => Some(Qop::Auth),
                        "auth-int" => Some(Qop::AuthInt),
                        _ => None,
                    })
                    .collect()
            })
            .unwrap_or_default();
        Ok(DigestChallenge {
            realm,
            nonce,
            opaque: ch.param("opaque").map(str::to_string),
            algorithm,
            qop,
        })
    }
}

/// Parse the value of one `WWW-Authenticate` or `Proxy-Authenticate` header.
pub fn parse_challenge(value: &str) -> Result<DigestChallenge, DigestError> {
    let mut headers = Headers::new();
    headers.push("WWW-Authenticate", value);
    let challenges = headers
        .www_authenticate()
        .map_err(|e| DigestError::Malformed(e.to_string()))?;
    match challenges.as_slice() {
        [one] => DigestChallenge::try_from(one),
        _ => Err(DigestError::Malformed("expected one challenge".into())),
    }
}

/// Build the `Authorization` (or `Proxy-Authorization`) header value for any method and
/// request-target given as text.
pub fn authorize_raw(
    ch: &DigestChallenge,
    creds: &Credentials,
    method: &str,
    uri: &str,
    cnonce: &str,
    nc: u32,
) -> Result<String, DigestError> {
    let ha1 = ch.algorithm.hex(&format!(
        "{}:{}:{}",
        creds.username, ch.realm, creds.password
    ));
    authorize_ha1_raw(ch, &creds.username, &ha1, method, uri, cnonce, nc)
}

/// Like [`authorize_raw`], from HA1 (the hash of `username:realm:password` in the challenge's
/// algorithm, lower-case hex) instead of the password, so a holder of HA1 can answer without
/// ever having the password.
pub fn authorize_ha1_raw(
    ch: &DigestChallenge,
    username: &str,
    ha1: &str,
    method: &str,
    uri: &str,
    cnonce: &str,
    nc: u32,
) -> Result<String, DigestError> {
    // Every value below lands inside the header line: a control character would split it.
    let checked = [
        ("username", username),
        ("realm", ch.realm.as_str()),
        ("nonce", ch.nonce.as_str()),
        ("opaque", ch.opaque.as_deref().unwrap_or("")),
        ("uri", uri),
        ("cnonce", cnonce),
    ];
    if let Some((field, _)) = checked.iter().find(|(_, v)| has_control_char(v)) {
        return Err(DigestError::ControlCharacter(field));
    }
    let use_qop = if ch.qop.is_empty() {
        false
    } else if ch.qop.contains(&Qop::Auth) {
        true
    } else {
        return Err(DigestError::Unsupported("qop auth-int only".into()));
    };
    let alg = ch.algorithm;
    let a2 = alg.hex(&format!("{method}:{uri}"));
    let nc_text = format!("{nc:08x}");
    let response = if use_qop {
        alg.hex(&format!("{ha1}:{}:{nc_text}:{cnonce}:auth:{a2}", ch.nonce))
    } else {
        alg.hex(&format!("{ha1}:{}:{a2}", ch.nonce))
    };
    let mut out = format!(
        "Digest username=\"{}\", realm=\"{}\", nonce=\"{}\", uri=\"{}\", algorithm={}, \
         response=\"{response}\"",
        quote(username),
        quote(&ch.realm),
        quote(&ch.nonce),
        quote(uri),
        alg.token(),
    );
    if let Some(opaque) = &ch.opaque {
        let _ = write!(out, ", opaque=\"{}\"", quote(opaque));
    }
    if use_qop {
        let _ = write!(
            out,
            ", qop=auth, nc={nc_text}, cnonce=\"{}\"",
            quote(cnonce)
        );
    }
    Ok(out)
}

/// SIP form of [`authorize_raw`]: the digest `uri` is the request-URI.
pub fn authorize(
    ch: &DigestChallenge,
    creds: &Credentials,
    method: &Method,
    uri: &Uri,
    cnonce: &str,
    nc: u32,
) -> Result<String, DigestError> {
    authorize_raw(ch, creds, method.as_str(), uri.as_str(), cnonce, nc)
}

/// True for any byte below 0x20 or DEL, which cannot appear in a header value we build.
pub fn has_control_char(s: &str) -> bool {
    s.bytes().any(|b| b < 0x20 || b == 0x7f)
}

/// Escape for a quoted-string. The hash input stays unescaped, as RFC 7616 section 3.4 requires.
fn quote(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

fn to_hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(s, "{b:02x}");
    }
    s
}
