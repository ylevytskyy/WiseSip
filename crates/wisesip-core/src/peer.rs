//! The far end of an end-to-end chat: a peer's normalised SIP address.

use crate::e2e::E2eError;
use wisesip_sip::uri_host;

/// The longest target or address accepted.
const TARGET_MAX: usize = 256;

/// The peer a SIP address or a bare user names: `user@host` (the host lower-case, the user part
/// as given: SIP user parts are case-sensitive), without scheme, display
/// name, port, parameters or headers. A bare user (no `@`, no scheme) gets `domain`.
///
/// Both a `to` the app typed and the `From` of a received message go through here, so a session,
/// a trust entry and a rate limit all name a peer the same way. Anything that is not one user at
/// one host (control characters, spaces, angle brackets, a URI without a user) is
/// `E2eError::InvalidPeer`.
pub fn normalise_peer(target: &str, domain: &str) -> Result<String, E2eError> {
    let target = target.trim();
    if target.is_empty() || target.len() > TARGET_MAX {
        return Err(E2eError::InvalidPeer);
    }
    // The address itself: inside angle brackets after a display name, else the whole target.
    let addr = match after_angle(target) {
        Some(inner) => &inner[..inner.find('>').ok_or(E2eError::InvalidPeer)?],
        None => target,
    };
    let (user, host) = match addr.split_once('@') {
        Some((head, host)) => {
            let user = strip_scheme(head).1;
            // A password or parameters after the user are not part of the peer.
            (&user[..user.find([';', ':']).unwrap_or(user.len())], host)
        }
        None => match strip_scheme(addr) {
            // "sip:host" names no user; a bare user has no scheme.
            (true, _) => return Err(E2eError::InvalidPeer),
            (false, user) => (user, &uri_host(domain)[..]),
        },
    };
    let host = host_of(host).ok_or(E2eError::InvalidPeer)?;
    let user_ok = !user.is_empty()
        && user
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_.!~*'()&=+$,%".contains(c));
    if !user_ok {
        return Err(E2eError::InvalidPeer);
    }
    Ok(format!("{user}@{}", host.to_lowercase()))
}

/// The peer a MESSAGE names as its sender after the registrar source check: the user part of its
/// `From` as `normalise_peer` reads it, at `domain` (this account's own) whatever host the `From`
/// names. The PBX relays a sender's `From` as that sender spelled its own server, so the host says
/// nothing about who the peer is; only the registrar vouches for the user.
pub fn registrar_peer(from: &str, domain: &str) -> Result<String, E2eError> {
    let named = normalise_peer(from, domain)?;
    let user = named
        .rsplit_once('@')
        .map_or(named.as_str(), |(user, _)| user);
    normalise_peer(user, domain)
}

/// The text after the `<` that opens the address of a name-addr. A `<` inside a quoted display
/// name (where `\` escapes the next character) is part of the name, which the sender chooses.
pub(crate) fn after_angle(value: &str) -> Option<&str> {
    let (mut quoted, mut escaped) = (false, false);
    for (i, c) in value.char_indices() {
        match c {
            _ if escaped => escaped = false,
            '\\' if quoted => escaped = true,
            '"' => quoted = !quoted,
            '<' if !quoted => return Some(&value[i + 1..]),
            _ => {}
        }
    }
    None
}

/// `(true, rest)` when `text` starts with `sip:` or `sips:` (any case); `(false, text)` otherwise.
fn strip_scheme(text: &str) -> (bool, &str) {
    for scheme in ["sips:", "sip:"] {
        if let Some(head) = text.get(..scheme.len())
            && head.eq_ignore_ascii_case(scheme)
        {
            return (true, &text[scheme.len()..]);
        }
    }
    (false, text)
}

/// The host of a host-and-more string (`host:5060;lr`), or `None` when it is not a plain host
/// name, IPv4 address or bracketed IPv6 address.
fn host_of(text: &str) -> Option<&str> {
    let host = if text.starts_with('[') {
        let end = text.find(']')? + 1;
        let (host, rest) = text.split_at(end);
        if !(rest.is_empty() || rest.starts_with([':', ';', '?'])) {
            return None;
        }
        if !host[1..end - 1]
            .chars()
            .all(|c| c.is_ascii_hexdigit() || c == ':' || c == '.')
        {
            return None;
        }
        host
    } else {
        let host = &text[..text.find([':', ';', '?']).unwrap_or(text.len())];
        if !host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.')
        {
            return None;
        }
        host
    };
    (host.len() > usize::from(host.starts_with('[')) * 2).then_some(host)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn peer(target: &str) -> Result<String, E2eError> {
        normalise_peer(target, "pbx.test")
    }

    #[test]
    fn a_bare_user_gets_the_account_domain() {
        assert_eq!(peer("1202").as_deref(), Ok("1202@pbx.test"));
        assert_eq!(
            normalise_peer("Alice", "PBX.Example").as_deref(),
            Ok("Alice@pbx.example")
        );
        // An address of IPv6 is written without its brackets there.
        assert_eq!(
            normalise_peer("7", "2001:DB8::1").as_deref(),
            Ok("7@[2001:db8::1]")
        );
    }

    #[test]
    fn the_user_part_keeps_its_case_and_only_the_host_is_lower_cased() {
        assert_eq!(peer("sip:Alice@PBX.Test").as_deref(), Ok("Alice@pbx.test"));
        assert_ne!(peer("Bob"), peer("bob"));
    }

    #[test]
    fn a_uri_loses_scheme_port_parameters_headers_and_case() {
        for target in [
            "sip:1202@pbx.test",
            "SIP:1202@PBX.Test:5060;transport=tcp?subject=x",
            "sips:1202@pbx.test;tag=a1",
            "<sip:1202@pbx.test>",
            "<sip:1202@pbx.test>;tag=abc",
            "\"Bob B\" <sip:1202@pbx.test:5070;lr>",
            "Bob <sip:1202@pbx.test>",
            "1202@pbx.test",
            "  1202@PBX.TEST  ",
            "sip:1202:secret@pbx.test",
        ] {
            assert_eq!(peer(target).as_deref(), Ok("1202@pbx.test"), "{target}");
        }
    }

    #[test]
    fn an_address_written_in_a_quoted_display_name_is_not_the_peer() {
        for target in [
            r#""x <sip:1001@pbx.test>" <sip:1202@pbx.test>;tag=a"#,
            r#""x \" <sip:1001@pbx.test>" <sip:1202@pbx.test>"#,
            r#""x \\" <sip:1202@pbx.test>"#,
        ] {
            assert_eq!(peer(target).as_deref(), Ok("1202@pbx.test"), "{target}");
            assert_eq!(
                registrar_peer(target, "pbx.test").as_deref(),
                Ok("1202@pbx.test"),
                "{target}"
            );
        }
        assert_eq!(
            peer(r#""x <sip:1001@pbx.test>"#),
            Err(E2eError::InvalidPeer)
        );
    }

    #[test]
    fn an_address_with_a_host_keeps_its_own_host_not_the_account_domain() {
        assert_eq!(
            normalise_peer("sip:1202@other.example", "pbx.test").as_deref(),
            Ok("1202@other.example")
        );
    }

    #[test]
    fn an_ipv6_host_keeps_its_brackets() {
        assert_eq!(
            peer("sip:7@[2001:DB8::1]:5060").as_deref(),
            Ok("7@[2001:db8::1]")
        );
    }

    #[test]
    fn what_is_not_one_user_at_one_host_is_an_invalid_peer() {
        let long = "a".repeat(300);
        for target in [
            "",
            "   ",
            "sip:",
            "sip:pbx.test",
            "sip:@pbx.test",
            "1202@",
            "@pbx.test",
            "12 02",
            "12\n02@pbx.test",
            "1202@pbx.test\r\nVia: x",
            "<sip:1202@pbx.test",
            "sip:1202@pbx.test>",
            "tel:+380501234567",
            "a@b@pbx.test",
            "sip:1202@[::1",
            "sip:1202@pb\"x.test",
            "1202@пбх.test",
            long.as_str(),
        ] {
            assert_eq!(peer(target), Err(E2eError::InvalidPeer), "{target:?}");
        }
        assert_eq!(normalise_peer("1202", ""), Err(E2eError::InvalidPeer));
    }
}
