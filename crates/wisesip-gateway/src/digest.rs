//! The server side of SIP Digest (MD5): the gateway keeps HA1, never the password.

use std::{fmt::Write as _, io::Read};

use wisesip_crypto::md5;

fn hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(s, "{b:02x}");
    }
    s
}

fn md5_hex(text: &str) -> String {
    hex(&md5(text.as_bytes()))
}

/// HA1 of RFC 2617: MD5 of `user:realm:password`, in lower-case hex.
pub fn ha1(user: &str, realm: &str, password: &str) -> String {
    md5_hex(&format!("{user}:{realm}:{password}"))
}

/// A fresh nonce: 16 bytes of the operating system's random source, in hex.
pub fn fresh_nonce() -> std::io::Result<String> {
    let mut bytes = [0u8; 16];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(hex(&bytes))
}

/// The value of a `WWW-Authenticate` header asking for MD5 digest with `qop=auth`.
pub fn challenge(realm: &str, nonce: &str) -> String {
    format!("Digest realm=\"{realm}\", nonce=\"{nonce}\", algorithm=MD5, qop=\"auth\"")
}

/// The fields of an `Authorization` header the check needs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Authorization {
    pub username: String,
    pub realm: String,
    pub nonce: String,
    pub uri: String,
    pub response: String,
    pub algorithm: Option<String>,
    pub qop: Option<String>,
    pub nc: Option<String>,
    pub cnonce: Option<String>,
}

/// Parse `Digest name=value, name="quoted", ...`; `None` when it is not Digest or malformed.
pub fn parse_authorization(value: &str) -> Option<Authorization> {
    let value = value.trim();
    let (scheme, rest) = value.split_once(char::is_whitespace)?;
    if !scheme.eq_ignore_ascii_case("Digest") {
        return None;
    }
    let mut out = Authorization::default();
    let mut chars = rest.trim().chars().peekable();
    loop {
        while chars.next_if(|c| c.is_whitespace() || *c == ',').is_some() {}
        if chars.peek().is_none() {
            break;
        }
        let mut name = String::new();
        while let Some(c) = chars.next_if(|c| *c != '=') {
            name.push(c);
        }
        chars.next()?; // the '='
        let mut val = String::new();
        if chars.next_if_eq(&'"').is_some() {
            loop {
                match chars.next()? {
                    '\\' => val.push(chars.next()?),
                    '"' => break,
                    c => val.push(c),
                }
            }
        } else {
            while let Some(c) = chars.next_if(|c| *c != ',') {
                val.push(c);
            }
            val = val.trim().to_string();
        }
        match name.trim().to_ascii_lowercase().as_str() {
            "username" => out.username = val,
            "realm" => out.realm = val,
            "nonce" => out.nonce = val,
            "uri" => out.uri = val,
            "response" => out.response = val,
            "algorithm" => out.algorithm = Some(val),
            "qop" => out.qop = Some(val.to_ascii_lowercase()),
            "nc" => out.nc = Some(val),
            "cnonce" => out.cnonce = Some(val),
            _ => {}
        }
    }
    (!out.username.is_empty() && !out.nonce.is_empty() && !out.response.is_empty()).then_some(out)
}

/// True when `auth.response` is what MD5 digest gives for `method` and `ha1`.
pub fn verify(auth: &Authorization, method: &str, ha1: &str) -> bool {
    if auth
        .algorithm
        .as_deref()
        .is_some_and(|a| !a.eq_ignore_ascii_case("MD5"))
    {
        return false;
    }
    let a2 = md5_hex(&format!("{method}:{}", auth.uri));
    let expected = match auth.qop.as_deref() {
        None => md5_hex(&format!("{ha1}:{}:{a2}", auth.nonce)),
        Some("auth") => {
            let (Some(nc), Some(cnonce)) = (&auth.nc, &auth.cnonce) else {
                return false;
            };
            md5_hex(&format!("{ha1}:{}:{nc}:{cnonce}:auth:{a2}", auth.nonce))
        }
        Some(_) => return false,
    };
    same(
        expected.as_bytes(),
        auth.response.to_ascii_lowercase().as_bytes(),
    )
}

/// Equality that does not stop at the first difference.
fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use wisesip_sip::digest::{Credentials, authorize_raw, parse_challenge};

    #[test]
    fn ha1_is_the_md5_of_user_realm_and_password_as_in_rfc_2617() {
        // RFC 2617 section 3.5 example: Mufasa, testrealm@host.com, "Circle Of Life".
        assert_eq!(
            ha1("Mufasa", "testrealm@host.com", "Circle Of Life"),
            "939e7578ed9e3c518a452acee763bce9"
        );
    }

    #[test]
    fn what_the_client_answers_to_our_challenge_verifies_and_a_wrong_password_or_method_does_not() {
        let nonce = fresh_nonce().unwrap();
        assert_eq!(nonce.len(), 32);
        assert_ne!(nonce, fresh_nonce().unwrap());
        let parsed = parse_challenge(&challenge("r.test", &nonce)).unwrap();
        let answer = |password: &str| {
            let creds = Credentials {
                username: "a".into(),
                password: password.into(),
            };
            let header =
                authorize_raw(&parsed, &creds, "REGISTER", "sip:pbx", "cnonce1", 1).unwrap();
            parse_authorization(&header).unwrap()
        };
        let good = ha1("a", "r.test", "secret");
        let auth = answer("secret");
        assert_eq!(
            (auth.username.as_str(), auth.nonce.as_str()),
            ("a", nonce.as_str())
        );
        assert!(verify(&auth, "REGISTER", &good));
        assert!(!verify(&answer("other"), "REGISTER", &good));
        assert!(!verify(&auth, "INVITE", &good));
    }

    #[test]
    fn an_authorization_that_is_not_digest_or_lacks_its_fields_is_refused() {
        assert!(parse_authorization("Basic dXNlcjpwdw==").is_none());
        assert!(parse_authorization("Digest username=\"a\"").is_none());
        assert!(
            parse_authorization("Digest username=\"a\", nonce=\"n\", response=\"r\"").is_some()
        );
    }
}
