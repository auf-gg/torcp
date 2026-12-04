//! Network and bridge cache operations of the "Cache operations" menu:
//! `ClearScannerCacheClick`, `miClearUnusedNetworkCacheClick` and `ClearBridgesCache`
//! (Main.pas ~19591, ~10739, ~20990).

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

impl RouterDb {
    /// `ClearRouters`: drop `types` from every node-list entry (`FAVORITES` means the
    /// Entry, Middle and Exit lists).
    pub fn clear_node_types(&mut self, types: NodeTypes) {
        let mask = if types.contains(NodeTypes::FAVORITES) { ROLES | types } else { types };
        for entry_types in self.nodes.values_mut() {
            entry_types.remove(mask);
        }
        self.nodes.retain(|_, t| !t.is_empty());
    }

    /// `ClearBridgesCache`. `keep: None` forgets every cached bridge; otherwise only the
    /// unnecessary ones: relay bridges not in `keep` (the user's bridge list), relay
    /// bridges gone from the consensus, and bridges whose port was found dead.
    pub fn clear_bridges_cache(&mut self, keep: Option<&HashSet<RouterId>>) {
        let remove: Vec<RouterId> = match keep {
            None => self.bridges.keys().cloned().collect(),
            Some(keep) => self
                .bridges
                .iter()
                .filter(|(id, bridge)| {
                    let unneeded = match self.routers.get(*id) {
                        Some(router) => router.flags.contains(F::RELAY) && !keep.contains(*id),
                        None => bridge.kind == BridgeKind::Relay,
                    };
                    unneeded
                        || bridge.router.ipv4.is_some_and(|ip| {
                            self.port_state(ip.into(), bridge.router.ipv4_port) == PortState::Dead
                        })
                })
                .map(|(id, _)| id.clone())
                .collect(),
        };
        for id in remove {
            self.bridges.remove(&id);
            let Some(router) = self.routers.get_mut(&id) else { continue };
            if router.flags.contains(F::RELAY) {
                router.flags.remove(F::BRIDGE);
                router.params.remove(P::BRIDGE);
            } else {
                if keep.is_none()
                    && let Some(ip) = router.ipv4
                {
                    let port = router.ipv4_port;
                    self.set_port_state(ip.into(), port, PortState::None);
                }
                self.routers.remove(&id);
            }
        }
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

    #[test]
    fn unnecessary_and_all_bridges_are_cleared() {
        let bridge = |kind, flags| BridgeInfo {
            router: RouterInfo {
                ipv4: Some("192.0.2.7".parse().unwrap()),
                ipv4_port: 443,
                flags,
                ..RouterInfo::default()
            },
            kind,
            ..BridgeInfo::default()
        };
        let (listed, relay, native, gone) = ("A".repeat(40), "B".repeat(40), "C".repeat(40), "D".repeat(40));
        let mut db = RouterDb::default();
        db.bridges.insert(listed.clone(), bridge(BridgeKind::Relay, F::BRIDGE | F::RELAY));
        db.bridges.insert(relay.clone(), bridge(BridgeKind::Relay, F::BRIDGE | F::RELAY));
        db.bridges.insert(native.clone(), bridge(BridgeKind::Native, F::BRIDGE));
        db.bridges.insert(gone.clone(), bridge(BridgeKind::Relay, F::BRIDGE));
        for id in [&listed, &relay, &native] {
            db.routers.insert(id.clone(), db.bridges[id].router.clone());
        }
        let keep: HashSet<RouterId> = [listed.clone()].into();
        db.clear_bridges_cache(Some(&keep));
        let left: BTreeSet<_> = db.bridges.keys().cloned().collect();
        assert_eq!(left, [listed.clone(), native.clone()].into());
        assert!(!db.routers[&relay].flags.contains(F::BRIDGE));

        db.clear_bridges_cache(None);
        assert!(db.bridges.is_empty());
        assert!(!db.routers.contains_key(&native) && db.routers.contains_key(&listed));
    }
}
