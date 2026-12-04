//! Bridge list selection: `ExcludeUnsuitableBridges` (Main.pas ~7660) and
//! `LimitBridgesList` (~7823) with `GetUniqueKey`/`GetSortCompareByPriority`.
//!
//! Relay data is optional: without a [`RouterDb`] (relay list not loaded yet) only the
//! checks that need no network knowledge (transport, reachable ports) apply, and
//! priorities fall back to list order, exactly like Delphi with empty dictionaries.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::net::IpAddr;

use ipnet::Ipv4Net;
use rand::seq::SliceRandom;

use crate::bridge::{Bridge, parse_bridge};
use crate::model::{NodeType, Ping, PortState, RouterFlags, country_code, DEFAULT_COUNTRY_ID};
use crate::routers::RouterDb;
use crate::settings::{BridgesPriority, BridgesUniqueType, Settings};

/// Facts `ExcludeUnsuitableBridges` needs besides the bridge lines.
pub struct BridgeChecks<'a> {
    /// Client transports that are enabled and whose handler was found (`T.State`).
    pub transports: &'a BTreeSet<String>,
    /// `ReachablePortsMap` when `ReachableAddresses` is enabled.
    pub reachable_ports: Option<&'a HashSet<u16>>,
    pub relays: Option<&'a RouterDb>,
}

fn bridge_id(bridge: &Bridge, db: Option<&RouterDb>) -> String {
    if !bridge.hash.is_empty() {
        return bridge.hash.to_uppercase();
    }
    // `GetRouterBySocket`: a vanilla bridge line without fingerprint that is a known relay.
    db.and_then(|db| {
        db.routers.iter().find_map(|(id, r)| {
            let same = match bridge.ip {
                IpAddr::V4(ip) => r.ipv4 == Some(ip) && r.ipv4_port == bridge.port,
                IpAddr::V6(ip) => r.ipv6 == Some(ip) && r.ipv6_port == bridge.port,
            };
            same.then(|| id.clone())
        })
    })
    .unwrap_or_default()
}

/// `ExcludeUnsuitableBridges`: keeps bridges whose transport works, whose port is
/// reachable, that are not known dead, that match the consensus when they are relays and
/// that are not excluded; an IPv6 line is dropped when the same bridge is usable on IPv4.
/// `(fingerprint, port, is_ipv6)` of a bridge known alive, for IPv4/IPv6 de-duplication.
type DedupeKey = (String, u16, bool);

pub fn exclude_unsuitable(lines: &[String], checks: &BridgeChecks<'_>) -> Vec<String> {
    let mut kept: Vec<(String, Option<DedupeKey>)> = Vec::new();
    for line in lines {
        let Ok(bridge) = parse_bridge(line) else { continue };
        if !bridge.transport.is_empty() && !checks.transports.contains(&bridge.transport) {
            continue;
        }
        if let Some(ports) = checks.reachable_ports
            && !ports.contains(&bridge.port) {
                continue;
            }
        let db = checks.relays;
        let cached = db.and_then(|db| db.network_cache.get(&bridge.ip));
        let port_state = cached
            .and_then(|c| c.ports.iter().find(|p| p.port == bridge.port))
            .map(|p| p.state)
            .unwrap_or_default();
        if port_state == PortState::Dead {
            continue;
        }
        let id = bridge_id(&bridge, db);
        let mut consensus_node = false;
        if let Some(router) = db.and_then(|db| db.routers.get(&id))
            && router.flags.contains(RouterFlags::RELAY) {
                let matches = match bridge.ip {
                    IpAddr::V4(ip) => router.ipv4 == Some(ip) && router.ipv4_port == bridge.port,
                    IpAddr::V6(ip) => router.ipv6 == Some(ip) && router.ipv6_port == bridge.port,
                };
                if !matches {
                    continue;
                }
                consensus_node = true;
            }
        if let Some(db) = db {
            let excluded = match db.routers.get(&id) {
                Some(router) => db.router_in_nodes_list(&id, router, NodeType::Exclude, false),
                None => {
                    let probe = crate::model::RouterInfo {
                        ipv4: match bridge.ip {
                            IpAddr::V4(ip) => Some(ip),
                            IpAddr::V6(_) => None,
                        },
                        ..Default::default()
                    };
                    db.router_in_nodes_list(&id, &probe, NodeType::Exclude, cached.is_none())
                }
            };
            if excluded {
                continue;
            }
        }
        let known = db.is_some_and(|db| db.bridges.contains_key(&id)) || consensus_node;
        let alive = port_state == PortState::Alive;
        let dedupe = (!id.is_empty() && alive && known).then(|| (id, bridge.port, bridge.ip.is_ipv6()));
        kept.push((line.clone(), dedupe));
    }
    let ipv4: HashSet<(String, u16)> = kept
        .iter()
        .filter_map(|(_, d)| d.as_ref().filter(|d| !d.2).map(|d| (d.0.clone(), d.1)))
        .collect();
    kept.into_iter()
        .filter(|(_, d)| !matches!(d, Some((id, port, true)) if ipv4.contains(&(id.clone(), *port))))
        .map(|(line, _)| line)
        .collect()
}

fn unique_key(by: BridgesUniqueType, bridge: &Bridge, id: &str, country: &str) -> Option<String> {
    Some(match by {
        BridgesUniqueType::None => return None,
        BridgesUniqueType::Hash => id.to_owned(),
        BridgesUniqueType::Ip => bridge.ip.to_string(),
        BridgesUniqueType::Country => country.to_owned(),
        BridgesUniqueType::Cidr24 | BridgesUniqueType::Cidr16 | BridgesUniqueType::Cidr8 => {
            let prefix = match by {
                BridgesUniqueType::Cidr24 => 24,
                BridgesUniqueType::Cidr16 => 16,
                _ => 8,
            };
            match bridge.ip {
                IpAddr::V4(ip) => Ipv4Net::new(ip, prefix).ok()?.trunc().to_string(),
                IpAddr::V6(ip) => ip.to_string(),
            }
        }
    })
}

/// `LimitBridgesList`: order by `BridgesPriority`, keep one bridge per unique key and at
/// most `bridges_limit` lines. Bandwidth/ping priorities fall back to list order when no
/// bridge has that data.
pub fn limit(lines: &[String], settings: &Settings, db: Option<&RouterDb>) -> Vec<String> {
    let n = &settings.network;
    struct Item {
        line: String,
        bridge: Bridge,
        id: String,
        country: String,
        ping: u32,
        bandwidth: u32,
    }
    let mut items: Vec<Item> = lines
        .iter()
        .filter_map(|line| {
            let bridge = parse_bridge(line).ok()?;
            let id = bridge_id(&bridge, db);
            let cached = db.and_then(|db| db.network_cache.get(&bridge.ip));
            let country = country_code(cached.map_or(DEFAULT_COUNTRY_ID, |c| c.country)).to_owned();
            let ping = match cached.map(|c| c.ping) {
                Some(Ping::Ms(ms)) => u32::from(ms),
                Some(Ping::Dead) => u32::MAX,
                _ => u32::from(u16::MAX),
            };
            let bandwidth = db.and_then(|db| db.bridges.get(&id)).map_or(0, |b| b.router.bandwidth);
            Some(Item { line: line.clone(), bridge, id, country, ping, bandwidth })
        })
        .collect();
    match n.bridges_priority {
        BridgesPriority::Bandwidth if items.iter().any(|i| i.bandwidth > 0) => {
            items.sort_by_key(|i| std::cmp::Reverse(i.bandwidth));
        }
        BridgesPriority::Ping if items.iter().any(|i| i.ping < u32::from(u16::MAX)) => {
            items.sort_by_key(|a| a.ping);
        }
        BridgesPriority::Random => items.shuffle(&mut rand::rng()),
        _ => {}
    }
    let max = if n.use_bridges_limit || n.use_preferred_bridge { n.bridges_limit.max(1) as usize } else { usize::MAX };
    let mut seen: HashMap<String, ()> = HashMap::new();
    let mut out = Vec::new();
    for item in items {
        if out.len() >= max {
            break;
        }
        if let Some(key) = unique_key(n.bridges_unique_type, &item.bridge, &item.id, &item.country)
            && seen.insert(key, ()).is_some() {
                continue;
            }
        out.push(item.line);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "obfs4 192.0.2.1:443 0123456789ABCDEF0123456789ABCDEF01234567 cert=x iat-mode=0";
    const B: &str = "obfs4 192.0.2.2:443 1123456789ABCDEF0123456789ABCDEF01234567 cert=x iat-mode=0";
    const C: &str = "webtunnel 192.0.2.3:443 2123456789ABCDEF0123456789ABCDEF01234567 url=https://example.org/x";

    fn lines() -> Vec<String> {
        [A, B, C].map(str::to_owned).to_vec()
    }

    #[test]
    fn missing_transport_and_unreachable_port_are_excluded() {
        let transports: BTreeSet<String> = ["obfs4".to_owned()].into();
        let ports: HashSet<u16> = [443].into();
        let checks = BridgeChecks { transports: &transports, reachable_ports: Some(&ports), relays: None };
        assert_eq!(exclude_unsuitable(&lines(), &checks), vec![A.to_owned(), B.to_owned()]);
        let ports: HashSet<u16> = [80].into();
        let checks = BridgeChecks { transports: &transports, reachable_ports: Some(&ports), relays: None };
        assert!(exclude_unsuitable(&lines(), &checks).is_empty());
    }

    #[test]
    fn dead_bridges_are_excluded() {
        let mut db = RouterDb::default();
        db.set_port_state("192.0.2.2".parse().unwrap(), 443, PortState::Dead);
        let transports: BTreeSet<String> = ["obfs4".to_owned(), "webtunnel".to_owned()].into();
        let checks = BridgeChecks { transports: &transports, reachable_ports: None, relays: Some(&db) };
        assert_eq!(exclude_unsuitable(&lines(), &checks), vec![A.to_owned(), C.to_owned()]);
    }

    #[test]
    fn limit_by_ping_and_unique_ip() {
        let mut settings = Settings::default();
        settings.network.use_bridges_limit = true;
        settings.network.bridges_limit = 2;
        settings.network.bridges_priority = BridgesPriority::Ping;
        let mut db = RouterDb::default();
        for (ip, ms) in [("192.0.2.1", 300u16), ("192.0.2.2", 50), ("192.0.2.3", 100)] {
            db.network_cache.entry(ip.parse().unwrap()).or_default().ping = Ping::Ms(ms);
        }
        assert_eq!(limit(&lines(), &settings, Some(&db)), vec![B.to_owned(), C.to_owned()]);
        // Without ping data the list order is kept.
        assert_eq!(limit(&lines(), &settings, None), vec![A.to_owned(), B.to_owned()]);
    }
}
