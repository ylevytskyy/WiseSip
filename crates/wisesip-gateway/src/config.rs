//! The gateway's configuration file.

use std::{
    net::{IpAddr, SocketAddr},
    path::PathBuf,
};

use serde::Deserialize;

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GatewayConfig {
    /// Address and port the gateway listens on for SIP (UDP).
    pub listen: SocketAddr,
    /// What apps and the PBX reach the gateway as: a host name or address, without a port.
    pub public_host: String,
    /// The PBX, `host:port`.
    pub pbx: String,
    /// Where the gateway keeps what it must remember: the enrolled devices.
    pub state_dir: PathBuf,
    /// Address and port of the enrolment API (plain HTTP; TLS is the reverse proxy's job).
    pub http_listen: SocketAddr,
    /// Where each push goes as a JSON POST: `http://host:port/path` (the push sender, or a
    /// customer's own service). Without it a call to a sleeping app gets 480 at once.
    #[serde(default)]
    pub push_url: Option<String>,
    /// How long a call to a sleeping app waits for the app to register, in seconds.
    #[serde(default = "default_wake_timeout")]
    pub wake_timeout: u64,
    /// Addresses or CIDRs (`"172.18.0.0/16"`, `"192.0.2.1"`) of the reverse proxies whose
    /// X-Forwarded-For the enrolment API believes. Unset: a loopback or private peer is believed
    /// (the shipped compose, where the peer is Caddy). Set: only the listed peers are.
    #[serde(default)]
    pub trusted_proxies: Option<Vec<String>>,
}

/// Which TCP peers of the enrolment API may say, in X-Forwarded-For, who the client is.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TrustedProxies {
    /// `None`: loopback and private ranges; `Some`: exactly these (address, prefix length).
    listed: Option<Vec<(IpAddr, u8)>>,
}

impl TrustedProxies {
    pub fn parse(entries: &[String]) -> Result<TrustedProxies, String> {
        let mut listed = Vec::new();
        for entry in entries {
            let (addr, bits) = match entry.split_once('/') {
                Some((addr, bits)) => (addr, Some(bits)),
                None => (entry.as_str(), None),
            };
            let ip: IpAddr = addr
                .trim()
                .parse()
                .map_err(|_| format!("trusted_proxies: {entry:?} is not an address or CIDR"))?;
            let most = if ip.is_ipv4() { 32 } else { 128 };
            let bits = match bits {
                None => most,
                Some(b) => b
                    .trim()
                    .parse::<u8>()
                    .ok()
                    .filter(|b| *b <= most)
                    .ok_or_else(|| format!("trusted_proxies: {entry:?} has a bad prefix length"))?,
            };
            listed.push((ip, bits));
        }
        Ok(TrustedProxies {
            listed: Some(listed),
        })
    }

    /// From the config: unset gives the default (private ranges).
    pub fn of(config: &GatewayConfig) -> Result<TrustedProxies, String> {
        config
            .trusted_proxies
            .as_deref()
            .map_or(Ok(TrustedProxies::default()), TrustedProxies::parse)
    }

    /// Whether `peer` is a proxy whose X-Forwarded-For is believed.
    pub fn trusts(&self, peer: IpAddr) -> bool {
        let raw = peer;
        let peer = peer.to_canonical();
        match &self.listed {
            None => match peer {
                IpAddr::V4(v4) => v4.is_loopback() || v4.is_private(),
                IpAddr::V6(v6) => v6.is_loopback() || (v6.segments()[0] & 0xfe00) == 0xfc00,
            },
            // An entry is matched against the peer as the socket reports it and as the IPv4 address it
            // maps, so an entry written either way (`10.0.0.0/8` or `::ffff:10.0.0.0/104`) works.
            Some(list) => list
                .iter()
                .any(|(net, bits)| in_net(peer, *net, *bits) || in_net(raw, *net, *bits)),
        }
    }
}

/// The identity the per-source limits count: an IPv4-mapped IPv6 address is its IPv4 address, and an
/// IPv6 address is its /64, because one subscriber holds a whole /64 and addresses inside it cost
/// an attacker nothing.
pub fn source_key(ip: IpAddr) -> IpAddr {
    match ip.to_canonical() {
        IpAddr::V6(v6) => IpAddr::V6((u128::from(v6) & (u128::MAX << 64)).into()),
        v4 => v4,
    }
}

fn in_net(ip: IpAddr, net: IpAddr, bits: u8) -> bool {
    match (ip, net) {
        (IpAddr::V4(a), IpAddr::V4(b)) => {
            let mask = u32::MAX.checked_shl(32 - u32::from(bits)).unwrap_or(0);
            u32::from(a) & mask == u32::from(b) & mask
        }
        (IpAddr::V6(a), IpAddr::V6(b)) => {
            let mask = u128::MAX.checked_shl(128 - u32::from(bits)).unwrap_or(0);
            u128::from(a) & mask == u128::from(b) & mask
        }
        _ => false,
    }
}

/// The seconds a call waits for a sleeping app.
pub const DEFAULT_WAKE_TIMEOUT: u64 = 25;

fn default_wake_timeout() -> u64 {
    DEFAULT_WAKE_TIMEOUT
}

impl GatewayConfig {
    pub fn from_toml(text: &str) -> Result<GatewayConfig, String> {
        let config: GatewayConfig = toml::from_str(text).map_err(|e| e.to_string())?;
        TrustedProxies::of(&config)?;
        Ok(config)
    }

    pub fn load(path: &std::path::Path) -> Result<GatewayConfig, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        GatewayConfig::from_toml(&text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: &str = "listen = \"0.0.0.0:1\"\npublic_host = \"h\"\npbx = \"p:1\"\nstate_dir = \"d\"\nhttp_listen = \"127.0.0.1:1\"\n";

    #[test]
    fn trusted_proxies_is_a_list_of_addresses_or_cidrs_and_anything_else_is_refused_at_load() {
        let set = GatewayConfig::from_toml(&format!(
            "{BASE}trusted_proxies = [\"172.18.0.0/16\", \"192.0.2.1\", \"fd00::/8\"]\n"
        ))
        .unwrap();
        assert_eq!(
            set.trusted_proxies.as_deref(),
            Some(
                &[
                    "172.18.0.0/16".to_string(),
                    "192.0.2.1".into(),
                    "fd00::/8".into()
                ][..]
            )
        );
        for bad in [
            "\"nope\"",
            "\"10.0.0.0/33\"",
            "\"10.0.0.0/x\"",
            "\"::1/129\"",
        ] {
            let text = format!("{BASE}trusted_proxies = [{bad}]\n");
            assert!(
                GatewayConfig::from_toml(&text).is_err(),
                "{bad} was accepted"
            );
        }
    }

    fn trusts(entries: &[&str], peer: &str) -> bool {
        let list: Vec<String> = entries.iter().map(|e| e.to_string()).collect();
        TrustedProxies::parse(&list)
            .unwrap()
            .trusts(peer.parse().unwrap())
    }

    #[test]
    fn an_ipv4_peer_seen_as_an_ipv4_mapped_ipv6_address_is_trusted_by_the_same_rules() {
        // A `[::]` listen reports every IPv4 peer as ::ffff:a.b.c.d.
        assert!(TrustedProxies::default().trusts("::ffff:10.0.0.5".parse().unwrap()));
        assert!(TrustedProxies::default().trusts("::ffff:127.0.0.1".parse().unwrap()));
        assert!(!TrustedProxies::default().trusts("::ffff:203.0.113.9".parse().unwrap()));
        assert!(trusts(&["172.18.0.0/16"], "::ffff:172.18.0.3"));
        assert!(!trusts(&["172.18.0.0/16"], "::ffff:172.19.0.3"));
    }

    #[test]
    fn an_entry_written_as_an_ipv4_mapped_or_whole_ipv6_range_still_trusts_mapped_peers() {
        assert!(trusts(&["::ffff:10.0.0.0/104"], "::ffff:10.0.0.5"));
        assert!(!trusts(&["::ffff:10.0.0.0/104"], "::ffff:11.0.0.5"));
        assert!(trusts(&["::ffff:0:0/96"], "::ffff:1.2.3.4"));
        assert!(trusts(&["::/0"], "::ffff:1.2.3.4"));
    }

    #[test]
    fn an_empty_list_trusts_nobody_a_slash_0_trusts_every_address_of_its_family_only() {
        assert!(!trusts(&[], "10.0.0.5"));
        assert!(!trusts(&[], "127.0.0.1"));
        assert!(trusts(&["0.0.0.0/0"], "203.0.113.9"));
        assert!(!trusts(&["0.0.0.0/0"], "2001:db8::1"));
        assert!(trusts(&["::/0"], "2001:db8::1"));
        assert!(!trusts(&["::/0"], "203.0.113.9"));
    }

    #[test]
    fn an_ipv6_cidr_matches_by_its_prefix() {
        assert!(trusts(&["fd00::/8"], "fd12:3456::1"));
        assert!(!trusts(&["fd00::/8"], "fe80::1"));
        assert!(trusts(&["2001:db8:1:2::/64"], "2001:db8:1:2:ffff::1"));
        assert!(!trusts(&["2001:db8:1:2::/64"], "2001:db8:1:3::1"));
        assert!(trusts(&["2001:db8::1"], "2001:db8::1"));
        assert!(!trusts(&["2001:db8::1"], "2001:db8::2"));
    }

    #[test]
    fn a_config_file_names_the_five_settings_the_push_settings_are_optional_and_nothing_else_is_accepted()
     {
        let ok = GatewayConfig::from_toml(
            "listen = \"0.0.0.0:5090\"\npublic_host = \"gw.example\"\npbx = \"pbx.example:5060\"\nstate_dir = \"/var/lib/gw\"\nhttp_listen = \"127.0.0.1:8080\"\n",
        )
        .unwrap();
        assert_eq!(ok.listen.port(), 5090);
        assert_eq!(ok.public_host, "gw.example");
        assert_eq!(ok.pbx, "pbx.example:5060");
        assert_eq!(ok.state_dir, PathBuf::from("/var/lib/gw"));
        assert_eq!(ok.http_listen.port(), 8080);
        assert_eq!((ok.push_url.as_deref(), ok.wake_timeout), (None, 25));
        let pushing = GatewayConfig::from_toml(
            "listen = \"0.0.0.0:5090\"\npublic_host = \"h\"\npbx = \"p:1\"\nstate_dir = \"d\"\nhttp_listen = \"127.0.0.1:1\"\npush_url = \"http://127.0.0.1:9/push\"\nwake_timeout = 7\n",
        )
        .unwrap();
        assert_eq!(
            (pushing.push_url.as_deref(), pushing.wake_timeout),
            (Some("http://127.0.0.1:9/push"), 7)
        );
        assert!(GatewayConfig::from_toml("listen = \"0.0.0.0:5090\"\n").is_err());
        assert_eq!(ok.trusted_proxies, None);
        assert!(
            GatewayConfig::from_toml(
                "listen = \"0.0.0.0:1\"\npublic_host = \"h\"\npbx = \"p:1\"\nstate_dir = \"d\"\nhttp_listen = \"127.0.0.1:1\"\nextra = 1\n"
            )
            .is_err()
        );
    }
}
