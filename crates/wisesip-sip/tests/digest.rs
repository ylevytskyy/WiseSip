//! Digest authentication (RFC 7616, RFC 2617 form, SIP usage).
//!
//! Vector sources: RFC 7616 section 3.9.1 (MD5 and SHA-256 responses). RFC Errata ID 4495
//! (verified, editorial) only clarifies that the example password is "Circle of Life" with a
//! lower-case "o"; the published `response` values are computed with that password, so no
//! expected value is changed. The SIP vectors were computed independently with a reference
//! hash library over the RFC formulas.

use wisesip_sip::digest::{
    Algorithm, Credentials, DigestChallenge, DigestError, Qop, authorize, authorize_raw,
    parse_challenge,
};
use wisesip_sip::{Method, Uri};

const RFC_NONCE: &str = "7ypf/xlj9XXwfDPEoM4URrv/xwf94BcCAzFZH4GiTo0v";
const RFC_OPAQUE: &str = "FQhe/qaU925kfnzjCev0ciny7QMkPqMAFRtzCUYo5tdS";
const RFC_CNONCE: &str = "f2/wE4q74E6zIJEtWaHKaf5wv/H5QzzpXusqGemxURZJ";

fn mufasa() -> Credentials {
    Credentials {
        username: "Mufasa".into(),
        password: "Circle of Life".into(),
    }
}

fn rfc_challenge(algorithm: &str) -> String {
    format!(
        "Digest realm=\"http-auth@example.org\", qop=\"auth, auth-int\", algorithm={algorithm}, \
         nonce=\"{RFC_NONCE}\", opaque=\"{RFC_OPAQUE}\""
    )
}

#[test]
fn rfc7616_md5_example_gives_the_published_response() {
    let ch = parse_challenge(&rfc_challenge("MD5")).unwrap();
    let got = authorize_raw(&ch, &mufasa(), "GET", "/dir/index.html", RFC_CNONCE, 1).unwrap();
    let want = format!(
        "Digest username=\"Mufasa\", realm=\"http-auth@example.org\", nonce=\"{RFC_NONCE}\", \
         uri=\"/dir/index.html\", algorithm=MD5, \
         response=\"8ca523f5e9506fed4657c9700eebdbec\", opaque=\"{RFC_OPAQUE}\", \
         qop=auth, nc=00000001, cnonce=\"{RFC_CNONCE}\""
    );
    assert_eq!(got, want);
}

#[test]
fn rfc7616_sha256_example_gives_the_published_response() {
    let ch = parse_challenge(&rfc_challenge("SHA-256")).unwrap();
    let got = authorize_raw(&ch, &mufasa(), "GET", "/dir/index.html", RFC_CNONCE, 1).unwrap();
    let want = format!(
        "Digest username=\"Mufasa\", realm=\"http-auth@example.org\", nonce=\"{RFC_NONCE}\", \
         uri=\"/dir/index.html\", algorithm=SHA-256, \
         response=\"753927fa0e85d155564e2e272a28d1802ca10daf4496794697cf8db5856cb6c1\", \
         opaque=\"{RFC_OPAQUE}\", qop=auth, nc=00000001, cnonce=\"{RFC_CNONCE}\""
    );
    assert_eq!(got, want);
}

fn sip_creds() -> Credentials {
    Credentials {
        username: "1001".into(),
        password: "test1001".into(),
    }
}

#[test]
fn sip_register_with_qop_auth_formats_nc_as_eight_hex_digits() {
    let ch = parse_challenge(r#"Digest realm="asterisk", nonce="1234abcd", qop="auth""#).unwrap();
    let got = authorize(
        &ch,
        &sip_creds(),
        &Method::Register,
        &Uri::new("sip:127.0.0.1:5070"),
        "0a4f113b",
        1,
    )
    .unwrap();
    assert_eq!(
        got,
        "Digest username=\"1001\", realm=\"asterisk\", nonce=\"1234abcd\", \
         uri=\"sip:127.0.0.1:5070\", algorithm=MD5, \
         response=\"721d964ffa2d49522ebe64fe47a20725\", qop=auth, nc=00000001, \
         cnonce=\"0a4f113b\""
    );
}

#[test]
fn nc_is_lower_case_hex_padded_to_eight_digits() {
    let ch = parse_challenge(r#"Digest realm="asterisk", nonce="1234abcd", qop="auth""#).unwrap();
    let got = authorize_raw(
        &ch,
        &sip_creds(),
        "REGISTER",
        "sip:127.0.0.1:5070",
        "c",
        0xabc,
    )
    .unwrap();
    assert!(got.contains("nc=00000abc,"), "{got}");
}

#[test]
fn sip_register_without_qop_uses_the_rfc2617_form() {
    let ch = parse_challenge(r#"Digest realm="asterisk", nonce="1234abcd""#).unwrap();
    let got = authorize(
        &ch,
        &sip_creds(),
        &Method::Register,
        &Uri::new("sip:127.0.0.1:5070"),
        "ignored",
        1,
    )
    .unwrap();
    assert_eq!(
        got,
        "Digest username=\"1001\", realm=\"asterisk\", nonce=\"1234abcd\", \
         uri=\"sip:127.0.0.1:5070\", algorithm=MD5, \
         response=\"0da7a84d67668bc7231cc5c1ff735d21\""
    );
}

#[test]
fn sip_register_sha256_with_qop_auth() {
    let ch = parse_challenge(
        r#"Digest realm="asterisk", nonce="1234abcd", qop="auth", algorithm=SHA-256"#,
    )
    .unwrap();
    let got = authorize_raw(
        &ch,
        &sip_creds(),
        "REGISTER",
        "sip:127.0.0.1:5070",
        "0a4f113b",
        1,
    )
    .unwrap();
    assert!(
        got.contains(
            "response=\"465573f3c8ca94558b325fc09c05c3799a1bb9aee4da4a3cfaed51781604bd58\""
        ),
        "{got}"
    );
    assert!(got.contains("algorithm=SHA-256,"), "{got}");
}

#[test]
fn sha256_without_qop_matches_the_reference() {
    let ch =
        parse_challenge(r#"Digest realm="asterisk", nonce="1234abcd", algorithm=SHA-256"#).unwrap();
    let got = authorize_raw(&ch, &sip_creds(), "REGISTER", "sip:127.0.0.1:5070", "x", 1).unwrap();
    assert!(
        got.contains(
            "response=\"3ae07f16fa586129e36d8499c39f66c9f5d7a292d8e0adcfcff97247a908a3e7\""
        ),
        "{got}"
    );
}

#[test]
fn opaque_is_echoed_quoted_and_algorithm_unquoted() {
    let ch =
        parse_challenge(r#"Digest realm="asterisk", nonce="n", opaque="op aque", algorithm=MD5"#)
            .unwrap();
    let got = authorize_raw(&ch, &sip_creds(), "REGISTER", "sip:h", "c", 1).unwrap();
    assert!(got.contains(", opaque=\"op aque\""), "{got}");
    assert!(got.contains(", algorithm=MD5,"), "{got}");
}

#[test]
fn quoted_algorithm_in_the_challenge_is_accepted() {
    let ch = parse_challenge(r#"Digest realm="r", nonce="n", algorithm="sha-256""#).unwrap();
    assert_eq!(ch.algorithm, Algorithm::Sha256);
}

#[test]
fn missing_algorithm_means_md5() {
    let ch = parse_challenge(r#"Digest realm="r", nonce="n""#).unwrap();
    assert_eq!(ch.algorithm, Algorithm::Md5);
}

#[test]
fn parse_challenge_reads_every_field() {
    let ch = parse_challenge(&rfc_challenge("SHA-256")).unwrap();
    assert_eq!(
        ch,
        DigestChallenge {
            realm: "http-auth@example.org".into(),
            nonce: RFC_NONCE.into(),
            opaque: Some(RFC_OPAQUE.into()),
            algorithm: Algorithm::Sha256,
            qop: vec![Qop::Auth, Qop::AuthInt],
        }
    );
}

#[test]
fn try_from_generic_challenge_matches_parse_challenge() {
    let mut headers = wisesip_sip::Headers::new();
    headers.push("WWW-Authenticate", rfc_challenge("MD5"));
    let generic = headers.www_authenticate().unwrap();
    let typed = DigestChallenge::try_from(&generic[0]).unwrap();
    assert_eq!(typed, parse_challenge(&rfc_challenge("MD5")).unwrap());
}

#[test]
fn a_non_digest_scheme_is_unsupported() {
    let err = parse_challenge(r#"Basic realm="r""#).unwrap_err();
    assert!(matches!(err, DigestError::Unsupported(_)), "{err:?}");
}

#[test]
fn a_challenge_without_nonce_is_malformed() {
    let err = parse_challenge(r#"Digest realm="r""#).unwrap_err();
    assert!(matches!(err, DigestError::Malformed(_)), "{err:?}");
}

#[test]
fn a_challenge_without_realm_is_malformed() {
    let err = parse_challenge(r#"Digest nonce="n""#).unwrap_err();
    assert!(matches!(err, DigestError::Malformed(_)), "{err:?}");
}

#[test]
fn unparseable_text_is_malformed() {
    let err = parse_challenge("Digest realm=").unwrap_err();
    assert!(matches!(err, DigestError::Malformed(_)), "{err:?}");
}

#[test]
fn an_unsupported_algorithm_is_refused_when_authorizing() {
    for alg in ["MD5-sess", "SHA-256-sess", "SHA-512-256"] {
        let text = format!(r#"Digest realm="r", nonce="n", algorithm={alg}"#);
        let refused = match parse_challenge(&text) {
            Err(e) => e,
            Ok(ch) => authorize_raw(&ch, &sip_creds(), "REGISTER", "sip:h", "c", 1).unwrap_err(),
        };
        assert!(
            matches!(refused, DigestError::Unsupported(_)),
            "{alg}: {refused:?}"
        );
    }
}

#[test]
fn qop_auth_int_only_is_refused_when_authorizing() {
    let refused = match parse_challenge(r#"Digest realm="r", nonce="n", qop="auth-int""#) {
        Err(e) => e,
        Ok(ch) => authorize_raw(&ch, &sip_creds(), "REGISTER", "sip:h", "c", 1).unwrap_err(),
    };
    assert!(
        matches!(refused, DigestError::Unsupported(_)),
        "{refused:?}"
    );
}

#[test]
fn auth_is_chosen_when_offered_beside_auth_int() {
    let ch = parse_challenge(r#"Digest realm="r", nonce="n", qop="auth-int,auth""#).unwrap();
    let got = authorize_raw(&ch, &sip_creds(), "REGISTER", "sip:h", "c", 1).unwrap();
    assert!(got.contains(", qop=auth, "), "{got}");
}

#[test]
fn authorize_refuses_control_characters_in_every_header_value() {
    let ok_ch = parse_challenge(&rfc_challenge("MD5")).unwrap();
    for bad in ["x\r\nInjected: 1", "x\ny", "x\0y", "x\u{7f}y"] {
        let mut nonce = ok_ch.clone();
        nonce.nonce = bad.into();
        let mut realm = ok_ch.clone();
        realm.realm = bad.into();
        let mut opaque = ok_ch.clone();
        opaque.opaque = Some(bad.into());
        for (what, ch) in [("nonce", nonce), ("realm", realm), ("opaque", opaque)] {
            let got = authorize_raw(&ch, &mufasa(), "GET", "/x", RFC_CNONCE, 1);
            assert!(
                matches!(&got, Err(DigestError::ControlCharacter(f)) if *f == what),
                "{what}: {got:?}"
            );
        }
        let mut creds = mufasa();
        creds.username = bad.into();
        let got = authorize_raw(&ok_ch, &creds, "GET", "/x", RFC_CNONCE, 1);
        assert!(
            matches!(got, Err(DigestError::ControlCharacter("username"))),
            "{got:?}"
        );
        let got = authorize_raw(&ok_ch, &mufasa(), "GET", bad, RFC_CNONCE, 1);
        assert!(
            matches!(got, Err(DigestError::ControlCharacter("uri"))),
            "{got:?}"
        );
        let got = authorize_raw(&ok_ch, &mufasa(), "GET", "/x", bad, 1);
        assert!(
            matches!(got, Err(DigestError::ControlCharacter("cnonce"))),
            "{got:?}"
        );
    }
}
