//! Who is registered at the gateway, and where.

use std::{
    collections::HashMap,
    net::SocketAddr,
    time::{Duration, Instant},
};

/// The longest registration the gateway grants, in seconds.
pub const MAX_EXPIRES: u32 = 120;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Binding {
    pub id: u64,
    /// The address the REGISTER came from: where requests for the user are sent.
    pub addr: SocketAddr,
    /// The Contact URI of the app, which stays hidden from the PBX.
    pub contact: String,
    pub expires_at: Instant,
}

#[derive(Debug, Default)]
pub struct Bindings {
    next_id: u64,
    by_user: HashMap<String, Binding>,
}

impl Bindings {
    /// Bind `user`; a binding from the same address with the same contact keeps its id. Returns
    /// the binding and the seconds granted (the ask, at most [`MAX_EXPIRES`]).
    pub fn set(
        &mut self,
        user: &str,
        addr: SocketAddr,
        contact: &str,
        asked: u32,
        now: Instant,
    ) -> (Binding, u32) {
        let granted = asked.min(MAX_EXPIRES);
        let expires_at = now + Duration::from_secs(u64::from(granted));
        let id = match self.by_user.get(user) {
            Some(old) if old.addr == addr && old.contact == contact => old.id,
            _ => {
                self.next_id += 1;
                self.next_id
            }
        };
        let binding = Binding {
            id,
            addr,
            contact: contact.to_string(),
            expires_at,
        };
        self.by_user.insert(user.to_string(), binding.clone());
        (binding, granted)
    }

    pub fn remove(&mut self, user: &str) {
        self.by_user.remove(user);
    }

    pub fn get(&self, user: &str, now: Instant) -> Option<&Binding> {
        self.by_user.get(user).filter(|b| b.expires_at > now)
    }

    /// Whether `user` has a binding that has not lapsed.
    pub fn is_live(&self, user: &str, now: Instant) -> bool {
        self.get(user, now).is_some()
    }

    /// The user whose live binding sits at `addr`.
    pub fn user_at(&self, addr: SocketAddr, now: Instant) -> Option<&str> {
        self.by_user
            .iter()
            .find(|(_, b)| b.addr == addr && b.expires_at > now)
            .map(|(user, _)| user.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn addr(port: u16) -> SocketAddr {
        SocketAddr::from(([127, 0, 0, 1], port))
    }

    #[test]
    fn a_binding_lasts_at_most_the_cap_and_ends_at_expiry_or_removal() {
        let now = Instant::now();
        let mut table = Bindings::default();
        let (binding, granted) = table.set("a", addr(1), "sip:a@h:1", 3600, now);
        assert_eq!(granted, MAX_EXPIRES);
        assert_eq!(table.get("a", now).map(|b| b.id), Some(binding.id));
        assert_eq!(table.user_at(addr(1), now), Some("a"));
        let later = now + Duration::from_secs(u64::from(MAX_EXPIRES) + 1);
        assert!(table.get("a", later).is_none());
        assert!(table.user_at(addr(1), later).is_none());
        table.set("a", addr(1), "sip:a@h:1", 30, now);
        table.remove("a");
        assert!(table.get("a", now).is_none());
    }

    #[test]
    fn a_refresh_from_the_same_place_keeps_the_id_and_a_new_place_gets_a_new_one() {
        let now = Instant::now();
        let mut table = Bindings::default();
        let (first, _) = table.set("a", addr(1), "sip:a@h:1", 60, now);
        let (again, _) = table.set("a", addr(1), "sip:a@h:1", 60, now);
        let (moved, _) = table.set("a", addr(2), "sip:a@h:2", 60, now);
        assert_eq!(first.id, again.id);
        assert_ne!(first.id, moved.id);
    }
}
