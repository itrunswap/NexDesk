use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};

/// The relay's mutex protects this list of confirmed permissions, keyed by IP.
#[derive(Default)]
pub(crate) struct PermissionMap {
    confirmed: HashMap<IpAddr, SocketAddr>,
}

impl PermissionMap {
    pub(crate) fn new() -> PermissionMap {
        Self::default()
    }

    pub(crate) fn insert(&mut self, addr: SocketAddr) {
        self.confirmed.insert(addr.ip(), addr);
    }

    pub(crate) fn contains(&self, addr: SocketAddr) -> bool {
        self.confirmed.contains_key(&addr.ip())
    }

    pub(crate) fn addrs(&self) -> Vec<SocketAddr> {
        self.confirmed.values().copied().collect()
    }
}
