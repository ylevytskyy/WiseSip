//! ICE of a phone: the setting that it starts with, and its STUN and TURN servers, which the app may
//! replace.

use crate::{
    phone::{read_within, text},
    types::*,
};
use std::{mem::offset_of, net::IpAddr};
use wisesip_core::{Client, Ice, IceServers, Transport, TurnServer};

/// The value of `WsPhoneConfig.ice`, if it is one we know.
pub(crate) fn setting(ice: i32) -> Result<Ice, WsStatus> {
    match ice {
        WS_ICE_OFF => Ok(Ice::Off),
        WS_ICE_ON => Ok(Ice::On),
        WS_ICE_RELAY_ONLY => Ok(Ice::RelayOnly),
        _ => Err(WS_ERR_UNSUPPORTED),
    }
}

/// The `count` servers that `list` points to, copied.
pub(crate) unsafe fn servers(
    list: *const *const WsIceServer,
    count: usize,
) -> Result<IceServers, WsStatus> {
    let mut servers = IceServers::default();
    if count > 0 && list.is_null() {
        return Err(WS_ERR_INVALID_ARGUMENT);
    }
    for index in 0..count {
        let server = unsafe { list.add(index).read_unaligned() };
        match unsafe { read_server(server) }? {
            Server::Turn(turn) => servers.turn.push(turn),
            // The Core asks one.
            Server::Stun(..) if servers.stun.is_some() => return Err(WS_ERR_UNSUPPORTED),
            Server::Stun(host, port) => servers.stun = Some((host, port)),
        }
    }
    Ok(servers)
}

enum Server {
    Stun(String, u16),
    Turn(TurnServer),
}

unsafe fn read_server(server: *const WsIceServer) -> Result<Server, WsStatus> {
    const INVALID: WsStatus = WS_ERR_INVALID_ARGUMENT;
    if server.is_null() {
        return Err(INVALID);
    }
    let server = server.cast::<u8>();
    let size = unsafe { read_within::<u32>(server, u32::MAX, 0) }.unwrap_or(0);
    let string = |offset| {
        let pointer = unsafe { read_within(server, size, offset) }.ok_or(INVALID)?;
        unsafe { text(pointer) }.ok_or(INVALID)
    };
    // The last field first: a struct that ends before it is one that no header had.
    let password = unsafe {
        read_within::<*const std::ffi::c_char>(server, size, offset_of!(WsIceServer, password))
    };
    password.ok_or(INVALID)?;
    let kind = unsafe { read_within::<i32>(server, size, offset_of!(WsIceServer, kind)) };
    let transport = match kind.ok_or(INVALID)? {
        WS_ICE_SERVER_STUN => None,
        WS_ICE_SERVER_TURN_UDP => Some(Transport::Udp),
        WS_ICE_SERVER_TURN_TCP => Some(Transport::Tcp),
        WS_ICE_SERVER_TURN_TLS if cfg!(feature = "tls") => Some(Transport::Tls),
        _ => return Err(WS_ERR_UNSUPPORTED),
    };
    let host = string(offset_of!(WsIceServer, host))?;
    if !is_host(&host) {
        return Err(INVALID);
    }
    let port = unsafe { read_within::<u16>(server, size, offset_of!(WsIceServer, port)) };
    let port = match (port.ok_or(INVALID)?, transport) {
        (0, Some(Transport::Tls)) => 5349,
        (0, _) => 3478,
        (port, _) => port,
    };
    let Some(transport) = transport else {
        return Ok(Server::Stun(host, port));
    };
    let (username, password) = (
        string(offset_of!(WsIceServer, username))?,
        string(offset_of!(WsIceServer, password))?,
    );
    if username.is_empty() || password.is_empty() {
        return Err(INVALID);
    }
    Ok(Server::Turn(TurnServer {
        host,
        port,
        transport,
        username,
        password,
    }))
}

/// Whether it can be a server's: an address, or a name as DNS has it. A port, a scheme or a blank in
/// it is a mistake that would only be seen as a server that never answers.
fn is_host(host: &str) -> bool {
    let of_a_name = |b: u8| b.is_ascii_alphanumeric() || b"-._".contains(&b);
    host.parse::<IpAddr>().is_ok() || (1..=253).contains(&host.len()) && host.bytes().all(of_a_name)
}

/// `client` with this setting. The certificate of a TURN server over TLS is verified as that of the
/// registrar is, whatever the SIP goes over.
pub(crate) fn apply(
    client: Client,
    ice: Ice,
    servers: IceServers,
    ca_file: Option<&str>,
) -> Result<Client, String> {
    if ice == Ice::Off {
        return Ok(client);
    }
    #[cfg(feature = "tls")]
    let client = match crate::phone::tls_provider(ca_file) {
        Ok(provider) => client.with_turn_tls(std::sync::Arc::new(provider)),
        Err(why) if servers.turn.iter().any(|s| s.transport == Transport::Tls) => {
            return Err(format!("no TLS for the TURN server: {why}"));
        }
        // Nobody needs it now. A server that a later list has over TLS is not used, which is logged.
        Err(why) => {
            tracing::warn!("no TLS for TURN servers: {why}");
            client
        }
    };
    #[cfg(not(feature = "tls"))]
    let _ = ca_file;
    client.set_ice_servers(servers);
    Ok(client.with_ice(ice))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_port_of_zero_is_the_usual_one_of_the_way() {
        let port = |kind, port| {
            let server = WsIceServer {
                struct_size: size_of::<WsIceServer>() as u32,
                kind,
                host: c"example.org".as_ptr(),
                port,
                reserved: 0,
                username: c"anna".as_ptr(),
                password: c"secret-word".as_ptr(),
            };
            let servers = unsafe { servers([&raw const server].as_ptr(), 1) }.unwrap();
            let turn = servers.turn.first().map(|turn| turn.port);
            turn.or(servers.stun.map(|(_, port)| port)).unwrap()
        };
        for (kind, usual) in [
            (WS_ICE_SERVER_STUN, 3478),
            (WS_ICE_SERVER_TURN_UDP, 3478),
            (WS_ICE_SERVER_TURN_TCP, 3478),
            #[cfg(feature = "tls")]
            (WS_ICE_SERVER_TURN_TLS, 5349),
        ] {
            assert_eq!((port(kind, 0), port(kind, 443)), (usual, 443), "{kind}");
        }
    }
}
