//! Relay data logic from `ChangeRouters`, `ChangeFilter`, `ShowRouters`,
//! `ShowFilter`, `RouterInNodesList`, `SetNodes`, `CheckRouterFlags`,
//! `CalculateFilterNodes`/`CalculateTotalNodes` and node-list editing/cleanup.
//!
//! No settings or torrc files are read here: callers supply plain options.

mod export;
mod filter;
mod persistence;
mod selection;

pub use export::*;
pub use filter::*;
pub use selection::*;

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    fmt,
    net::{IpAddr, Ipv4Addr},
    str::FromStr,
};

use ipnet::Ipv4Net;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::{
    consensus::{ConsensusData, DescriptorData, derive_params, valid_fingerprint},
    geoip::GeoIpDb,
    model::{
        BridgeInfo, BridgeKind, CountryId, DEFAULT_COUNTRY_ID, GeoIpInfo, MAX_COUNTRIES, NodeType,
        NodeTypes, Ping, PortInfo, PortState, RouterFlags as F, RouterId, RouterInfo,
        RouterParams as P, country_code, country_id,
    },
};

pub const ROLES: NodeTypes = NodeTypes::ENTRY
    .union(NodeTypes::MIDDLE)
    .union(NodeTypes::EXIT);

#[derive(Debug, Error)]
pub enum RouterError {
    #[error("invalid node entry: {0}")]
    InvalidNode(String),
    #[error("invalid relay query: {0}")]
    InvalidQuery(String),
    #[error("network cache I/O: {0}")]
    Io(#[from] std::io::Error),
    #[error("network cache TOML: {0}")]
    CacheDecode(#[from] toml::de::Error),
    #[error("network cache TOML: {0}")]
    CacheEncode(#[from] toml::ser::Error),
    #[error("invalid network cache: {0}")]
    InvalidCache(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum NodeEntry {
    Hash(RouterId),
    Ipv4(Ipv4Addr),
    Cidr(Ipv4Net),
    Country(CountryId),
}

impl FromStr for NodeEntry {
    type Err = RouterError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let value = value.trim();
        if valid_fingerprint(value) {
            return Ok(Self::Hash(value.to_ascii_uppercase()));
        }
        if let Ok(ip) = value.parse::<Ipv4Addr>() {
            return Ok(Self::Ipv4(ip));
        }
        // TODO(integrate): use tcp_core::net for shared CIDR normalization.
        if let Ok(net) = value.parse::<Ipv4Net>() {
            return Ok(Self::Cidr(net.trunc()));
        }
        let code = value
            .strip_prefix('{')
            .and_then(|v| v.strip_suffix('}'))
            .unwrap_or(value);
        if let Some(id) = country_id(code) {
            return Ok(Self::Country(id));
        }
        Err(RouterError::InvalidNode(value.to_owned()))
    }
}

impl fmt::Display for NodeEntry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Hash(id) => id.fmt(f),
            Self::Ipv4(ip) => ip.fmt(f),
            Self::Cidr(net) => net.fmt(f),
            Self::Country(id) => write!(f, "{{{}}}", country_code(*id)),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct RouterDb {
    pub routers: HashMap<RouterId, RouterInfo>,
    pub bridges: HashMap<RouterId, BridgeInfo>,
    pub network_cache: HashMap<IpAddr, GeoIpInfo>,
    pub country_filter: BTreeMap<CountryId, NodeTypes>,
    pub nodes: HashMap<NodeEntry, NodeTypes>,
    pub recommended_versions: BTreeSet<String>,
    pub versions: BTreeSet<String>,
}

#[derive(Debug, Clone)]
pub struct BridgeOverride {
    pub fingerprint: Option<RouterId>,
    pub address: IpAddr,
    pub port: u16,
    pub transport: String,
    pub params: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CountryTotals {
    pub relays: u32,
    pub guards: u32,
    pub exits: u32,
    pub bridges: u32,
    pub alive: u32,
    pub ping_count: u32,
    pub ping_sum: u64,
}

impl CountryTotals {
    pub fn average_ping(&self) -> Option<u16> {
        (self.ping_count != 0)
            .then(|| (self.ping_sum as f64 / self.ping_count as f64).round_ties_even() as u16)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NodeCounts {
    pub entry: usize,
    pub middle: usize,
    pub exit: usize,
    pub exclude: usize,
    pub favorites: usize,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct ConversionOptions {
    pub enabled: bool,
    pub ipv4: bool,
    pub cidr: bool,
    pub country: bool,
    pub ignore_exclude: bool,
    /// The Delphi Ctrl modifier inverts conversion for non-hash entries.
    pub invert: bool,
}

impl ConversionOptions {
    fn converts(self, entry: &NodeEntry, kind: NodeType) -> bool {
        if matches!(entry, NodeEntry::Hash(_)) {
            return false;
        }
        let enabled = self.enabled
            && match entry {
                NodeEntry::Ipv4(_) => self.ipv4,
                NodeEntry::Cidr(_) => self.cidr,
                NodeEntry::Country(_) => self.country,
                NodeEntry::Hash(_) => false,
            }
            && (kind != NodeType::Exclude || !self.ignore_exclude);
        enabled != self.invert
    }
}

pub fn check_router_flags(kind: NodeType, router: &RouterInfo) -> bool {
    if router.flags.contains(F::BRIDGE) && !router.flags.contains(F::RELAY) {
        return false;
    }
    match kind {
        NodeType::Entry => router.flags.contains(F::GUARD),
        NodeType::Exit => router.flags.contains(F::EXIT) && !router.flags.contains(F::BAD_EXIT),
        _ => true,
    }
}

impl RouterDb {
    pub fn country(&self, ip: IpAddr) -> CountryId {
        self.network_cache
            .get(&ip)
            .map(|info| info.country)
            .unwrap_or(DEFAULT_COUNTRY_ID)
    }

    pub fn router_country(&self, router: &RouterInfo) -> CountryId {
        router
            .ipv4
            .map(|ip| self.country(ip.into()))
            .unwrap_or(DEFAULT_COUNTRY_ID)
    }

    /// Refresh only country data, retaining scanner ping and port results.
    pub fn refresh_geoip(&mut self, geoip: &GeoIpDb) {
        for router in self.routers.values() {
            for ip in router
                .ipv4
                .map(IpAddr::V4)
                .into_iter()
                .chain(router.ipv6.map(IpAddr::V6))
            {
                self.network_cache.entry(ip).or_insert_with(unknown_geoip);
            }
        }
        for (ip, info) in &mut self.network_cache {
            info.country = geoip.lookup(*ip);
        }
    }

    pub fn port_state(&self, ip: IpAddr, port: u16) -> PortState {
        self.network_cache
            .get(&ip)
            .and_then(|i| i.ports.iter().find(|p| p.port == port))
            .map(|p| p.state)
            .unwrap_or_default()
    }

    pub fn set_port_state(&mut self, ip: IpAddr, port: u16, state: PortState) {
        if port == 0 {
            return;
        }
        let info = self.network_cache.entry(ip).or_insert_with(unknown_geoip);
        if let Some(value) = info.ports.iter_mut().find(|p| p.port == port) {
            value.state = state;
        } else {
            info.ports.push(PortInfo { port, state });
        }
    }

    /// Missing relays are removed and marked dead; native cached bridges survive.
    /// Protected sockets are currently used fallback directories.
    pub fn apply_consensus(
        &mut self,
        data: ConsensusData,
        protected_sockets: &HashSet<(Ipv4Addr, u16)>,
    ) {
        let had_routers = !self.routers.is_empty();
        let mut routers = data.routers;
        for (id, old) in &self.routers {
            if !routers.contains_key(id) {
                if !old.flags.contains(F::RELAY) && self.bridges.contains_key(id) {
                    routers.insert(id.clone(), old.clone());
                } else if let Some(ip) = old.ipv4
                    && !protected_sockets.contains(&(ip, old.ipv4_port))
                {
                    let info = self
                        .network_cache
                        .entry(ip.into())
                        .or_insert_with(unknown_geoip);
                    if let Some(port) = info.ports.iter_mut().find(|p| p.port == old.ipv4_port) {
                        port.state = PortState::Dead;
                    } else {
                        info.ports.push(PortInfo {
                            port: old.ipv4_port,
                            state: PortState::Dead,
                        });
                    }
                }
            } else if let Some(router) = routers.get_mut(id) {
                router.params.remove(P::ALIVE);
            }
        }
        for (id, router) in &routers {
            if had_routers
                && !self.routers.contains_key(id)
                && let Some(ip) = router.ipv4
            {
                self.set_port_state(ip.into(), router.ipv4_port, PortState::None);
            }
        }
        self.recommended_versions = data.recommended_versions;
        self.versions = data.versions;
        for (id, bridge) in &mut self.bridges {
            if let Some(router) = routers.get_mut(id) {
                if router.flags.contains(F::RELAY) {
                    router.flags.insert(F::BRIDGE);
                    router.params.insert(P::BRIDGE);
                    bridge.router = router.clone();
                    bridge.kind = BridgeKind::Relay;
                }
            } else {
                bridge.router.flags.remove(F::RELAY);
                if bridge.kind == BridgeKind::Relay {
                    bridge.router.flags.insert(F::NO_BRIDGE_RELAY);
                }
            }
            derive_params(&mut bridge.router, &self.recommended_versions);
            routers.insert(id.clone(), bridge.router.clone());
        }
        self.routers = routers;
    }

    pub fn apply_descriptors(&mut self, data: DescriptorData, overrides: &[BridgeOverride]) {
        for descriptor in data.descriptors.into_iter().filter(|d| d.bridge) {
            let id = descriptor.fingerprint;
            let mut router = self
                .routers
                .get(&id)
                .filter(|r| r.flags.contains(F::RELAY))
                .cloned()
                .unwrap_or(descriptor.router.clone());
            router.flags.insert(F::BRIDGE);
            router.params.insert(P::BRIDGE);
            router.bandwidth = router.bandwidth.max(descriptor.router.bandwidth);
            let previous = self.bridges.get(&id);
            // Prefer matching fingerprint, then router IPv4/IPv6, then source.
            let mut chosen = None;
            for rank in 0..4 {
                chosen = overrides
                    .iter()
                    .filter(|b| b.port != 0)
                    .filter(|b| match rank {
                        0 => b
                            .fingerprint
                            .as_ref()
                            .is_some_and(|hash| hash.eq_ignore_ascii_case(&id)),
                        1 => {
                            b.fingerprint.is_none()
                                && router.ipv4.map(IpAddr::V4) == Some(b.address)
                        }
                        2 => {
                            b.fingerprint.is_none()
                                && router.ipv6.map(IpAddr::V6) == Some(b.address)
                        }
                        _ => b.fingerprint.is_none() && descriptor.source == Some(b.address),
                    })
                    .max_by_key(|b| port_rank(self.port_state(b.address, b.port)));
                if chosen.is_some() {
                    break;
                }
            }
            let (transport, params) = if let Some(option) = chosen {
                router.ipv4_port = option.port;
                if router.ipv6.is_some() {
                    router.ipv6_port = option.port;
                }
                (option.transport.clone(), option.params.clone())
            } else if let Some(old) = previous {
                router.ipv4_port = old.router.ipv4_port;
                if router.ipv6.is_some() {
                    router.ipv6_port = old.router.ipv6_port;
                }
                (old.transport.clone(), old.params.clone())
            } else {
                (String::new(), String::new())
            };
            let source = descriptor
                .source
                .filter(|ip| {
                    Some(*ip) != router.ipv4.map(IpAddr::V4)
                        && Some(*ip) != router.ipv6.map(IpAddr::V6)
                        && documentation_address(*ip)
                })
                .map(|ip| ip.to_string())
                .unwrap_or_default();
            let kind = if router.flags.contains(F::RELAY) {
                BridgeKind::Relay
            } else {
                BridgeKind::Native
            };
            self.bridges.insert(
                id.clone(),
                BridgeInfo {
                    router: router.clone(),
                    kind,
                    source,
                    transport,
                    params,
                },
            );
            self.routers.insert(id, router);
        }
    }

    pub fn entry_matches(
        &self,
        entry: &NodeEntry,
        id: &str,
        router: &RouterInfo,
        skip_countries: bool,
    ) -> bool {
        match entry {
            NodeEntry::Hash(hash) => hash == id,
            NodeEntry::Ipv4(ip) => router.ipv4 == Some(*ip),
            NodeEntry::Cidr(net) => router.ipv4.is_some_and(|ip| net.contains(&ip)),
            NodeEntry::Country(country) => {
                !skip_countries && self.router_country(router) == *country
            }
        }
    }

    pub fn matching_entries(
        &self,
        id: &str,
        router: &RouterInfo,
        kind: NodeType,
        include_ipv6_country: bool,
    ) -> Vec<NodeEntry> {
        let mask = node_mask(kind);
        self.nodes.iter().filter(|(entry, types)| types.intersects(mask) && (
            self.entry_matches(entry, id, router, false) ||
            (include_ipv6_country && matches!(entry, NodeEntry::Country(cc) if router.ipv6.is_some_and(|ip| self.country(ip.into()) == *cc)))
        )).map(|(entry, _)| entry.clone()).collect()
    }

    pub fn router_in_nodes_list(
        &self,
        id: &str,
        router: &RouterInfo,
        kind: NodeType,
        skip_countries: bool,
    ) -> bool {
        let mask = node_mask(kind);
        let contains = |entry| {
            self.nodes
                .get(&entry)
                .is_some_and(|types| types.intersects(mask))
        };
        if contains(NodeEntry::Hash(id.to_owned()))
            || (!skip_countries && contains(NodeEntry::Country(self.router_country(router))))
        {
            return true;
        }
        let Some(ip) = router.ipv4 else { return false };
        if contains(NodeEntry::Ipv4(ip)) {
            return true;
        }
        // TODO(integrate): use tcp_core::net radix lookup; at most 33 hash probes.
        (0..=32).any(|prefix| {
            Ipv4Net::new(ip, prefix)
                .ok()
                .is_some_and(|net| contains(NodeEntry::Cidr(net.trunc())))
        })
    }

    pub fn add_node(
        &mut self,
        entry: NodeEntry,
        kind: NodeType,
        conversion: ConversionOptions,
        avoid_incorrect: bool,
    ) {
        if kind == NodeType::None {
            return;
        }
        if conversion.converts(&entry, kind) {
            let hashes: Vec<_> = self
                .routers
                .iter()
                .filter(|(id, router)| self.entry_matches(&entry, id, router, false))
                .filter(|(id, router)| {
                    kind == NodeType::Exclude
                        || !avoid_incorrect
                        || (check_router_flags(kind, router)
                            && !self.router_in_nodes_list(id, router, NodeType::Exclude, false))
                })
                .map(|(id, _)| NodeEntry::Hash(id.clone()))
                .collect();
            for hash in hashes {
                self.add_direct(hash, kind);
            }
        } else {
            self.add_direct(entry, kind);
        }
    }

    fn add_direct(&mut self, entry: NodeEntry, kind: NodeType) {
        let types = self.nodes.entry(entry.clone()).or_default();
        if types.contains(NodeTypes::EXCLUDE) || kind == NodeType::Exclude {
            *types = NodeTypes::empty();
        }
        types.insert(NodeTypes::from(kind));
        if kind == NodeType::Exclude
            && let NodeEntry::Country(cc) = entry
        {
            self.country_filter.remove(&cc);
        }
    }

    pub fn remove_nodes(
        &mut self,
        entries: &[NodeEntry],
        kind: NodeType,
        conversion: ConversionOptions,
    ) {
        let hashes: Vec<_> = self
            .routers
            .iter()
            .filter(|(id, router)| {
                entries.iter().any(|entry| {
                    conversion.converts(entry, kind) && self.entry_matches(entry, id, router, false)
                })
            })
            .map(|(id, _)| NodeEntry::Hash(id.clone()))
            .collect();
        for entry in entries.iter().chain(hashes.iter()) {
            if kind == NodeType::None {
                self.nodes.remove(entry);
            } else if let Some(types) = self.nodes.get_mut(entry) {
                types.remove(node_mask(kind));
            }
        }
        self.nodes.retain(|_, types| !types.is_empty());
    }

    /// Toggle the fingerprint, or remove all covering entries (after the caller's
    /// confirmation) if the selection originated in an IP/range/country rule.
    pub fn toggle_router(&mut self, id: &str, kind: NodeType, conversion: ConversionOptions) {
        let Some(router) = self.routers.get(id) else {
            return;
        };
        let entries = self.matching_entries(id, router, kind, true);
        if entries.is_empty() {
            if kind != NodeType::Exclude && !check_router_flags(kind, router) {
                return;
            }
            self.add_direct(NodeEntry::Hash(id.to_owned()), kind);
        } else {
            self.remove_nodes(&entries, kind, conversion);
        }
    }

    pub fn toggle_country(&mut self, cc: CountryId, kind: NodeType) {
        if cc as usize >= MAX_COUNTRIES
            || !matches!(
                kind,
                NodeType::Entry | NodeType::Middle | NodeType::Exit | NodeType::Exclude
            )
        {
            return;
        }
        let entry = NodeEntry::Country(cc);
        if kind == NodeType::Exclude {
            if self
                .nodes
                .get(&entry)
                .is_some_and(|t| t.contains(NodeTypes::EXCLUDE))
            {
                self.nodes.remove(&entry);
            } else {
                self.add_direct(entry, kind);
            }
            self.country_filter.remove(&cc);
        } else {
            if self
                .nodes
                .get(&entry)
                .is_some_and(|t| t.contains(NodeTypes::EXCLUDE))
            {
                self.nodes.remove(&entry);
                self.country_filter.remove(&cc);
            }
            self.country_filter
                .entry(cc)
                .or_default()
                .toggle(NodeTypes::from(kind));
        }
    }

    pub fn calculate_filter_nodes(&mut self) -> NodeCounts {
        let mut count = NodeCounts::default();
        for cc in 0..MAX_COUNTRIES as u8 {
            if self
                .nodes
                .get(&NodeEntry::Country(cc))
                .is_some_and(|t| t.contains(NodeTypes::EXCLUDE))
            {
                count.exclude += 1;
                self.country_filter.remove(&cc);
            } else if let Some(types) = self.country_filter.get(&cc) {
                count_types(&mut count, *types);
            }
        }
        count
    }

    pub fn calculate_total_nodes(&mut self) -> NodeCounts {
        self.nodes.retain(|_, types| !types.is_empty());
        let mut count = NodeCounts::default();
        for types in self.nodes.values() {
            count_types(&mut count, *types);
        }
        count
    }

    pub fn country_totals(
        &mut self,
        exclude_native_bridges: bool,
    ) -> BTreeMap<CountryId, CountryTotals> {
        let mut totals = BTreeMap::<CountryId, CountryTotals>::new();
        for router in self.routers.values_mut() {
            let cached = router
                .ipv4
                .and_then(|ip| self.network_cache.get(&ip.into()));
            let country = cached.map(|c| c.country).unwrap_or(DEFAULT_COUNTRY_ID);
            let alive = cached.is_some_and(|c| {
                c.ports
                    .iter()
                    .any(|p| p.port == router.ipv4_port && p.state == PortState::Alive)
            });
            router.params.set(P::ALIVE, alive);
            let total = totals.entry(country).or_default();
            if !exclude_native_bridges || router.flags.contains(F::RELAY) {
                total.relays += 1;
                total.guards += u32::from(router.flags.contains(F::GUARD));
                total.exits += u32::from(router.flags.contains(F::EXIT));
                total.alive += u32::from(alive);
                if let Some(GeoIpInfo {
                    ping: Ping::Ms(ms), ..
                }) = cached
                    && *ms > 0
                {
                    total.ping_count += 1;
                    total.ping_sum += u64::from(*ms);
                }
            }
            total.bridges += u32::from(router.flags.contains(F::BRIDGE));
        }
        totals
    }

    pub fn clear_absent(&mut self, preserve_excludes: bool, exclude_native_bridges: bool) {
        if self.routers.is_empty() {
            return;
        }
        let totals = self.country_totals(exclude_native_bridges);
        let absent: Vec<_> = self
            .nodes
            .keys()
            .filter(|entry| {
                if let NodeEntry::Country(cc) = entry {
                    !self.network_cache.is_empty() && totals.get(cc).is_none_or(|t| t.relays == 0)
                } else {
                    !self
                        .routers
                        .iter()
                        .any(|(id, router)| self.entry_matches(entry, id, router, false))
                }
            })
            .cloned()
            .collect();
        for entry in absent {
            if preserve_excludes
                && self
                    .nodes
                    .get(&entry)
                    .is_some_and(|t| t.contains(NodeTypes::EXCLUDE))
            {
                self.nodes.insert(entry, NodeTypes::EXCLUDE);
            } else {
                self.nodes.remove(&entry);
            }
        }
    }

    pub fn clear_incorrect(&mut self, conversion: ConversionOptions) {
        if self.routers.is_empty() {
            return;
        }
        let mut remove = HashSet::new();
        for (entry, types) in &self.nodes {
            let NodeEntry::Cidr(child) = entry else {
                continue;
            };
            for prefix in 0..child.prefix_len() {
                let Ok(parent) = Ipv4Net::new(child.network(), prefix) else {
                    continue;
                };
                let parent = NodeEntry::Cidr(parent.trunc());
                let Some(parent_types) = self.nodes.get(&parent) else {
                    continue;
                };
                if parent_types.contains(NodeTypes::EXCLUDE) || parent_types == types {
                    remove.insert(entry.clone());
                } else if types.contains(NodeTypes::EXCLUDE) {
                    remove.insert(parent);
                }
            }
        }
        self.nodes.retain(|entry, _| !remove.contains(entry));
        let entries: Vec<_> = self.nodes.iter().map(|(e, t)| (e.clone(), *t)).collect();
        for (entry, types) in entries {
            if conversion.converts(
                &entry,
                if types.contains(NodeTypes::EXCLUDE) {
                    NodeType::Exclude
                } else {
                    NodeType::None
                },
            ) {
                for kind in [
                    NodeType::Entry,
                    NodeType::Middle,
                    NodeType::Exit,
                    NodeType::Exclude,
                ] {
                    if types.contains(NodeTypes::from(kind)) {
                        self.add_node(
                            entry.clone(),
                            kind,
                            ConversionOptions {
                                enabled: true,
                                ipv4: true,
                                cidr: true,
                                country: true,
                                ..Default::default()
                            },
                            false,
                        );
                    }
                }
                self.nodes.remove(&entry);
            }
        }
        let mut updated = self.nodes.clone();
        for (entry, types) in &self.nodes {
            let country_excluded = !matches!(entry, NodeEntry::Country(_))
                && self.routers.iter().any(|(id, router)| {
                    self.entry_matches(entry, id, router, false)
                        && self
                            .nodes
                            .get(&NodeEntry::Country(self.router_country(router)))
                            .is_some_and(|t| t.contains(NodeTypes::EXCLUDE))
                });
            if country_excluded {
                updated.remove(entry);
                continue;
            }
            if types.contains(NodeTypes::EXCLUDE) {
                updated.insert(entry.clone(), NodeTypes::EXCLUDE);
                continue;
            }
            let mut valid = *types;
            for (id, router) in &self.routers {
                if !self.entry_matches(entry, id, router, false) {
                    continue;
                }
                if self.router_in_nodes_list(id, router, NodeType::Exclude, false)
                    || !check_router_flags(NodeType::Middle, router)
                {
                    valid = NodeTypes::empty();
                }
                for kind in [NodeType::Entry, NodeType::Exit] {
                    if !check_router_flags(kind, router) {
                        valid.remove(NodeTypes::from(kind));
                    }
                }
            }
            updated.insert(entry.clone(), valid);
        }
        updated.retain(|_, types| !types.is_empty());
        self.nodes = updated;
    }
}

fn node_mask(kind: NodeType) -> NodeTypes {
    if kind == NodeType::Favorites {
        ROLES
    } else {
        kind.into()
    }
}

fn count_types(count: &mut NodeCounts, types: NodeTypes) {
    count.entry += usize::from(types.contains(NodeTypes::ENTRY));
    count.middle += usize::from(types.contains(NodeTypes::MIDDLE));
    count.exit += usize::from(types.contains(NodeTypes::EXIT));
    count.exclude += usize::from(types.contains(NodeTypes::EXCLUDE));
    count.favorites += usize::from(types != NodeTypes::EXCLUDE && !types.is_empty());
}

fn unknown_geoip() -> GeoIpInfo {
    GeoIpInfo {
        country: DEFAULT_COUNTRY_ID,
        ..GeoIpInfo::default()
    }
}

fn port_rank(state: PortState) -> u8 {
    match state {
        PortState::Fake => 0,
        PortState::Dead => 1,
        PortState::None => 2,
        PortState::Alive => 3,
    }
}

// TODO(integrate): use tcp_core::net reserved-range classification.
fn documentation_address(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => ip.is_documentation(),
        IpAddr::V6(ip) => (u128::from(ip) >> 96) == 0x20010db8,
    }
}
