//! The passwords of TURN servers stay in the phone: no log line of any level and no event has them.
//! The log is the whole program's, so this test is alone in it.

mod common;
#[path = "common/ice.rs"]
mod ice;
#[path = "../../wisesip-core/tests/scripted/log.rs"]
#[allow(dead_code)]
mod log;

use ice::*;
use wisesip::types::*;
use wisesip::*;
use wisesip_core::Transport;
use wisesip_testproxy::TestProxy;

#[test]
fn no_log_line_and_no_event_has_the_password_of_a_server() {
    let log = log::Log::default();
    tracing::subscriber::set_global_default(log.clone()).unwrap();
    let runtime = runtime();
    let proxy = TestProxy::start(0).unwrap();
    let mut told = String::new();
    for transport in [Transport::Udp, Transport::Tcp] {
        let relay = relay(&runtime, transport);
        let right = access(&relay);
        let wrong = WsIceServer {
            password: c"wrong-word".as_ptr(),
            ..right
        };
        for (server, status) in [(&right, 404), (&wrong, 0)] {
            let servers = [&raw const *server];
            let given = Given::udp(proxy.addr().port(), WS_ICE_RELAY_ONLY, &servers);
            let phone = given.registered();
            for _ in 0..2 {
                assert_eq!(phone.dial("1009", false).0, WS_OK);
                let ended = phone.wait_change(WS_CHANGE_ENDED).call.unwrap();
                assert_eq!(ended.sip_status, status, "{ended:?}");
                phone.seen.log.lock().unwrap().retain(|event| {
                    told += &format!("{event:?}\n");
                    event.change != WS_CHANGE_ENDED
                });
                let list = [&raw const *server];
                let again = unsafe { ws_phone_set_ice_servers(phone.phone, list.as_ptr(), 1) };
                assert_eq!(again, WS_OK);
            }
        }
        // One that no phone takes.
        let refused = WsIceServer {
            host: c"turn:example.org".as_ptr(),
            ..right
        };
        let given = Given::udp(proxy.addr().port(), WS_ICE_ON, &[&refused]).start();
        assert_eq!(given.0, WS_ERR_INVALID_ARGUMENT);
    }
    let logged = log.text();
    // The log is heard: it says why there was no relay.
    let refused = "refused the username or the password";
    assert_eq!(logged.matches(refused).count(), 4, "{logged}");
    assert!(told.contains("relay"), "{told}");
    for word in ["secret-word", "wrong-word"] {
        assert!(!logged.contains(word), "{logged}");
        assert!(!told.contains(word), "{told}");
    }
}
