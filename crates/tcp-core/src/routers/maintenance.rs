//! Network cache operations of the "Cache operations" menu: `ClearScannerCacheClick`
//! and `miClearUnusedNetworkCacheClick` (Main.pas ~19591, ~10739).

use super::*;

impl RouterDb {
    /// `ClearScannerCacheClick`: forget measured pings (`ping`) or probed ports.
    pub fn clear_scanner_cache(&mut self, ping: bool) {
        for info in self.network_cache.values_mut() {
            if ping {
                info.ping = Ping::None;
            } else {
                info.ports.clear();
            }
        }
    }

    /// `miClearUnusedNetworkCacheClick`: drop addresses no known relay or listed bridge
    /// (`extra`) uses, and port results for ports none of them listens on.
    pub fn clear_unused_network_cache(&mut self, extra: &[(IpAddr, u16)]) {
        let mut used: HashMap<IpAddr, HashSet<u16>> = HashMap::new();
        for router in self.routers.values() {
            if let Some(ip) = router.ipv4 {
                used.entry(IpAddr::V4(ip)).or_default().insert(router.ipv4_port);
            }
            if let Some(ip) = router.ipv6 {
                used.entry(IpAddr::V6(ip)).or_default().insert(router.ipv6_port);
            }
        }
        for (ip, port) in extra {
            used.entry(*ip).or_default().insert(*port);
        }
        self.network_cache.retain(|ip, info| {
            let Some(ports) = used.get(ip) else { return false };
            info.ports.retain(|p| ports.contains(&p.port));
            true
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{PortInfo, PortState};

    fn info(ping: Ping, ports: &[u16]) -> GeoIpInfo {
        GeoIpInfo {
            ping,
            ports: ports.iter().map(|&port| PortInfo { port, state: PortState::Alive }).collect(),
            ..GeoIpInfo::default()
        }
    }

    #[test]
    fn scanner_cache_and_unused_entries_are_cleared() {
        let used: IpAddr = "192.0.2.1".parse().unwrap();
        let bridge: IpAddr = "192.0.2.2".parse().unwrap();
        let stale: IpAddr = "192.0.2.3".parse().unwrap();
        let mut db = RouterDb::default();
        db.routers.insert(
            "A".repeat(40),
            RouterInfo { ipv4: Some("192.0.2.1".parse().unwrap()), ipv4_port: 443, ..RouterInfo::default() },
        );
        for ip in [used, bridge, stale] {
            db.network_cache.insert(ip, info(Ping::Ms(50), &[443, 9001]));
        }
        db.clear_unused_network_cache(&[(bridge, 9001)]);
        assert!(!db.network_cache.contains_key(&stale));
        assert_eq!(db.network_cache[&used].ports.len(), 1);
        assert_eq!(db.network_cache[&used].ports[0].port, 443);
        assert_eq!(db.network_cache[&bridge].ports[0].port, 9001);

        db.clear_scanner_cache(true);
        assert!(db.network_cache.values().all(|i| i.ping == Ping::None && !i.ports.is_empty()));
        db.clear_scanner_cache(false);
        assert!(db.network_cache.values().all(|i| i.ports.is_empty()));
    }
}
