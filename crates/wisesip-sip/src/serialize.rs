use crate::message::{Headers, SipMessage};

fn write_headers(out: &mut Vec<u8>, headers: &Headers) {
    for (name, value) in headers.iter() {
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(b": ");
        out.extend_from_slice(value.as_bytes());
        out.extend_from_slice(b"\r\n");
    }
    out.extend_from_slice(b"\r\n");
}

impl SipMessage {
    /// Serialize to wire format: unfolded `Name: value` header lines, then the body.
    ///
    /// Headers and body are written as held; Content-Length is not recomputed, so a caller who
    /// builds a message sets it.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::new();
        match self {
            SipMessage::Request(r) => {
                out.extend_from_slice(
                    format!("{} {} SIP/2.0\r\n", r.method, r.uri.as_str()).as_bytes(),
                );
                write_headers(&mut out, &r.headers);
                out.extend_from_slice(&r.body);
            }
            SipMessage::Response(r) => {
                out.extend_from_slice(format!("SIP/2.0 {} {}\r\n", r.status, r.reason).as_bytes());
                write_headers(&mut out, &r.headers);
                out.extend_from_slice(&r.body);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use bytes::Bytes;

    use crate::message::{Headers, Method, Request, Response, SipMessage, Uri};
    use crate::parse;

    #[test]
    fn a_request_serializes_to_the_documented_wire_format() {
        let mut headers = Headers::new();
        headers.push("Via", "SIP/2.0/UDP h;branch=z9hG4bK1");
        headers.push("Content-Length", "2");
        let m = SipMessage::Request(Request {
            method: Method::Register,
            uri: Uri::new("sip:example.com"),
            headers,
            body: Bytes::from_static(b"hi"),
        });
        assert_eq!(
            m.to_bytes(),
            b"REGISTER sip:example.com SIP/2.0\r\nVia: SIP/2.0/UDP h;branch=z9hG4bK1\r\nContent-Length: 2\r\n\r\nhi"
        );
    }

    #[test]
    fn a_response_serializes_with_its_reason_even_when_empty() {
        let m = SipMessage::Response(Response {
            status: 100,
            reason: String::new(),
            headers: Headers::new(),
            body: Bytes::new(),
        });
        assert_eq!(m.to_bytes(), b"SIP/2.0 100 \r\n\r\n");
        assert_eq!(parse(&m.to_bytes()), Ok(m));
    }

    #[test]
    fn folded_input_serializes_unfolded_and_reparses_equal() {
        let first = parse(b"OPTIONS sip:a@b SIP/2.0\r\nSubject: one\r\n  two\r\n\r\n").unwrap();
        assert_eq!(
            first.to_bytes(),
            b"OPTIONS sip:a@b SIP/2.0\r\nSubject: one two\r\n\r\n"
        );
        assert_eq!(parse(&first.to_bytes()), Ok(first));
    }
}
