//! Datagram framing: start line, headers, body.

use bytes::Bytes;

use crate::message::{
    Headers, Method, ParseError, Request, Response, SipMessage, Uri, content_length_of,
};

/// RFC 3261 `token` characters.
pub(crate) fn is_token(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-.!%*_+`'~".contains(&b))
}

const WS: [char; 2] = [' ', '\t'];

/// Parse one datagram into a message.
///
/// Framing follows RFC 3261 section 18.3 for datagrams: with a Content-Length the body is exactly
/// that many octets (fewer present is an error, extra trailing octets are ignored); without one it
/// is everything after the blank line (a datagram that ends after its last header line has an
/// empty body). Header lines are unfolded and split into name and value;
/// values are only interpreted by the typed accessors on [`Headers`]. Start lines and headers must
/// be UTF-8; the body is raw bytes.
pub fn parse(bytes: &[u8]) -> Result<SipMessage, ParseError> {
    let leading = bytes
        .windows(2)
        .step_by(2)
        .take_while(|w| *w == b"\r\n")
        .count()
        * 2;
    let data = &bytes[leading..];
    // A datagram that stops right after its last header line (RFC 4475 `baddn`) has no body;
    // accepting it is lenient, and any Content-Length above zero still fails below.
    let (end, body_start) = match data.windows(4).position(|w| w == b"\r\n\r\n") {
        Some(end) => (end, end + 4),
        None if data.ends_with(b"\r\n") => (data.len() - 2, data.len()),
        None => return Err(ParseError::MissingHeaderTerminator),
    };
    let head = std::str::from_utf8(&data[..end]).map_err(|_| ParseError::InvalidUtf8)?;
    let body = &data[body_start..];

    let mut lines: Vec<String> = Vec::new();
    for line in head.split("\r\n") {
        if line.starts_with(WS) {
            // Line folding: CRLF followed by white space continues the previous header.
            if lines.len() < 2 {
                return Err(ParseError::InvalidHeaderLine);
            }
            let last = lines.last_mut().expect("checked non-empty");
            last.push(' ');
            last.push_str(line.trim_start_matches(WS));
        } else {
            lines.push(line.to_string());
        }
    }

    let mut headers = Headers::new();
    for line in &lines[1..] {
        let (name, value) = line.split_once(':').ok_or(ParseError::InvalidHeaderLine)?;
        let name = name.trim_end_matches(WS);
        if !is_token(name) {
            return Err(ParseError::InvalidHeaderLine);
        }
        headers.push(name, value.trim_matches(WS));
    }

    let body = match content_length_of(&headers)? {
        Some(declared) if declared > body.len() => {
            return Err(ParseError::BodyTooShort {
                declared,
                available: body.len(),
            });
        }
        Some(declared) => Bytes::copy_from_slice(&body[..declared]),
        None => Bytes::copy_from_slice(body),
    };

    let start = lines[0].as_str();
    if let Some(rest) = start.strip_prefix("SIP/") {
        let rest = rest
            .strip_prefix("2.0")
            .ok_or(ParseError::UnsupportedVersion)?;
        let rest = rest.strip_prefix(' ').ok_or(ParseError::InvalidStartLine)?;
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        if digits == 0 {
            return Err(ParseError::InvalidStartLine);
        }
        let status = match rest[..digits].parse::<u16>() {
            Ok(code) if digits == 3 && (100..=699).contains(&code) => code,
            _ => return Err(ParseError::InvalidStatusCode),
        };
        let reason = match &rest[digits..] {
            "" => "",
            tail => tail.strip_prefix(' ').ok_or(ParseError::InvalidStartLine)?,
        };
        return Ok(SipMessage::Response(Response {
            status,
            reason: reason.to_string(),
            headers,
            body,
        }));
    }

    let parts: Vec<&str> = start.split(' ').collect();
    let [method, uri, version] = parts.as_slice() else {
        return Err(ParseError::InvalidStartLine);
    };
    if !is_token(method) {
        return Err(ParseError::InvalidStartLine);
    }
    match *version {
        "SIP/2.0" => {}
        v if v.starts_with("SIP/") => return Err(ParseError::UnsupportedVersion),
        _ => return Err(ParseError::InvalidStartLine),
    }
    let uri = Uri::checked(uri).ok_or(ParseError::InvalidStartLine)?;
    Ok(SipMessage::Request(Request {
        method: Method::from_token(method),
        uri,
        headers,
        body,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req(raw: &str) -> Result<SipMessage, ParseError> {
        parse(raw.as_bytes())
    }

    #[test]
    fn a_request_gives_method_uri_headers_and_body() {
        let m = req("OPTIONS sip:a@b SIP/2.0\r\nVia: x\r\nl: 2\r\n\r\nhiEXTRA").unwrap();
        let SipMessage::Request(r) = m else {
            panic!("not a request")
        };
        assert_eq!(r.method, Method::Options);
        assert_eq!(r.uri.as_str(), "sip:a@b");
        assert_eq!(
            r.headers.iter().collect::<Vec<_>>(),
            vec![("Via", "x"), ("l", "2")]
        );
        assert_eq!(&r.body[..], b"hi");
    }

    #[test]
    fn a_response_gives_status_and_reason() {
        let m = req("SIP/2.0 401 Unauthorized\r\n\r\n").unwrap();
        let SipMessage::Response(r) = m else {
            panic!("not a response")
        };
        assert_eq!((r.status, r.reason.as_str()), (401, "Unauthorized"));
    }

    #[test]
    fn folded_header_lines_are_joined_with_one_space() {
        let m =
            req("OPTIONS sip:a@b SIP/2.0\r\nSubject: one\r\n \t two\r\n\tthree\r\n\r\n").unwrap();
        assert_eq!(m.headers().get("Subject"), Some("one two three"));
    }

    #[test]
    fn blank_lines_before_the_start_line_are_ignored() {
        assert!(req("\r\n\r\nOPTIONS sip:a@b SIP/2.0\r\n\r\n").is_ok());
    }

    #[test]
    fn a_datagram_with_no_end_of_headers_is_rejected() {
        assert_eq!(
            req("OPTIONS sip:a@b SIP/2.0\r\nVia: x"),
            Err(ParseError::MissingHeaderTerminator)
        );
        assert_eq!(req(""), Err(ParseError::MissingHeaderTerminator));
    }

    #[test]
    fn headers_that_are_not_utf8_are_rejected() {
        let raw = b"OPTIONS sip:a@b SIP/2.0\r\nX: \xff\r\n\r\n";
        assert_eq!(parse(raw), Err(ParseError::InvalidUtf8));
    }

    #[test]
    fn status_codes_outside_100_to_699_are_rejected() {
        for code in ["99", "700", "0200", "20"] {
            assert_eq!(
                req(&format!("SIP/2.0 {code} X\r\n\r\n")),
                Err(ParseError::InvalidStatusCode),
                "{code}"
            );
        }
        assert!(req("SIP/2.0 699 X\r\n\r\n").is_ok());
        assert!(req("SIP/2.0 100\r\n\r\n").is_ok());
    }

    #[test]
    fn a_header_line_without_a_colon_or_with_a_bad_name_is_rejected() {
        assert_eq!(
            req("OPTIONS sip:a@b SIP/2.0\r\nnocolon\r\n\r\n"),
            Err(ParseError::InvalidHeaderLine)
        );
        assert_eq!(
            req("OPTIONS sip:a@b SIP/2.0\r\nBad Name: x\r\n\r\n"),
            Err(ParseError::InvalidHeaderLine)
        );
        assert_eq!(
            req("OPTIONS sip:a@b SIP/2.0\r\n x\r\n\r\n"),
            Err(ParseError::InvalidHeaderLine)
        );
    }

    #[test]
    fn a_body_shorter_than_content_length_is_reported_with_both_sizes() {
        assert_eq!(
            req("OPTIONS sip:a@b SIP/2.0\r\nl: 5\r\n\r\nabc"),
            Err(ParseError::BodyTooShort {
                declared: 5,
                available: 3
            })
        );
    }

    #[test]
    fn a_request_uri_needs_a_scheme_and_no_brackets() {
        for uri in ["<sip:a@b>", "a@b", "sip:", ":x", "1sip:a"] {
            assert_eq!(
                req(&format!("OPTIONS {uri} SIP/2.0\r\n\r\n")),
                Err(ParseError::InvalidStartLine),
                "{uri}"
            );
        }
    }
}
