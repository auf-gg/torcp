//! Streaming ports of `LoadConsensusData` and `LoadDescriptorsData`.
//!
//! The Delphi cache is `cached-microdesc-consensus` plus
//! `cached-descriptors`/`cached-descriptors.new` (not `cached-microdescs`).
//! A full `cached-consensus` is accepted as a fallback. Incomplete records are
//! discarded rather than reusing fields from the preceding router.

use std::{
    collections::{BTreeSet, HashMap},
    fs::File,
    io::{self, BufRead, BufReader},
    net::{IpAddr, SocketAddr},
    path::{Path, PathBuf},
};

use base64::{
    Engine,
    engine::general_purpose::{STANDARD, STANDARD_NO_PAD},
};
use thiserror::Error;

use crate::model::{RouterFlags as F, RouterId, RouterInfo, RouterParams as P};

#[derive(Debug, Error)]
pub enum ConsensusError {
    #[error("Tor cache I/O: {0}")]
    Io(#[from] io::Error),
}

#[derive(Debug, Clone, Default)]
pub struct ConsensusData {
    pub routers: HashMap<RouterId, RouterInfo>,
    pub recommended_versions: BTreeSet<String>,
    pub versions: BTreeSet<String>,
    pub skipped_records: usize,
}

/// Non-UI bridge descriptor data; transport details come from user bridge options.
#[derive(Debug, Clone)]
pub struct Descriptor {
    pub fingerprint: RouterId,
    pub router: RouterInfo,
    pub bridge: bool,
    pub source: Option<IpAddr>,
}

#[derive(Debug, Clone, Default)]
pub struct DescriptorData {
    pub descriptors: Vec<Descriptor>,
    pub skipped_records: usize,
}

#[derive(Debug, Default)]
pub struct TorCache {
    /// `None` preserves the existing database when no consensus file exists.
    pub consensus: Option<ConsensusData>,
    pub descriptors: DescriptorData,
    pub consensus_path: Option<PathBuf>,
}

pub fn parse_consensus(reader: impl BufRead) -> Result<ConsensusData, ConsensusError> {
    let mut data = ConsensusData::default();
    let mut current: Option<(RouterId, RouterInfo)> = None;
    let mut has_weight = false;
    for line in reader.lines() {
        let line = line?;
        let line = line.trim_end();
        if line.starts_with("r ") || line == "directory-footer" {
            finish_router(&mut data, current.take(), has_weight);
            has_weight = false;
            if line == "directory-footer" {
                break;
            }
            current = parse_router_line(line);
            if current.is_none() {
                data.skipped_records += 1;
            }
            continue;
        }
        if let Some(versions) = line.strip_prefix("server-versions ") {
            data.recommended_versions.extend(
                versions
                    .split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned),
            );
        }
        let Some((_, router)) = current.as_mut() else {
            continue;
        };
        if let Some(address) = line.strip_prefix("a ") {
            set_ipv6(router, address);
        } else if let Some(flags) = line.strip_prefix("s ") {
            for flag in flags.split_whitespace() {
                router.flags.insert(match flag {
                    "Authority" => F::AUTHORITY,
                    "BadExit" => F::BAD_EXIT,
                    "Exit" => F::EXIT,
                    "Fast" => F::FAST,
                    "Guard" => F::GUARD,
                    "HSDir" => F::HSDIR,
                    "Stable" => F::STABLE,
                    "V2Dir" => F::V2DIR,
                    "MiddleOnly" => F::MIDDLE_ONLY,
                    _ => F::empty(),
                });
            }
        } else if let Some(version) = line.strip_prefix("v ") {
            router.version = version.strip_prefix("Tor ").unwrap_or(version).to_owned();
        } else if let Some(protocols) = line.strip_prefix("pr ") {
            router.params.set(
                P::SUPPORT_CONFLUX,
                protocols
                    .split_whitespace()
                    .any(|p| p.starts_with("Conflux=")),
            );
        } else if let Some(weights) = line.strip_prefix("w ")
            && let Some(weight) = weights
                .split_whitespace()
                .find_map(|w| w.strip_prefix("Bandwidth="))
                .and_then(|s| s.parse().ok())
        {
            router.bandwidth = weight;
            has_weight = true;
        }
    }
    finish_router(&mut data, current, has_weight);
    // Derive after reading all headers, so their ordering cannot affect flags.
    for router in data.routers.values_mut() {
        derive_params(router, &data.recommended_versions);
        data.versions.insert(router.version.clone());
    }
    Ok(data)
}

fn finish_router(
    data: &mut ConsensusData,
    current: Option<(RouterId, RouterInfo)>,
    complete: bool,
) {
    if let Some((id, router)) = current {
        if complete {
            data.routers.insert(id, router);
        } else {
            data.skipped_records += 1;
        }
    }
}

fn parse_router_line(line: &str) -> Option<(RouterId, RouterInfo)> {
    let fields: Vec<_> = line.split_whitespace().collect();
    // Full consensus includes a descriptor digest between identity and date.
    let ip_index = match fields.len() {
        8 => 5,
        9 => 6,
        _ => return None,
    };
    let identity = STANDARD_NO_PAD
        .decode(fields[2])
        .or_else(|_| STANDARD.decode(fields[2]))
        .ok()?;
    if identity.len() != 20 {
        return None;
    }
    let port = fields[ip_index + 1]
        .parse::<u16>()
        .ok()
        .filter(|p| *p != 0)?;
    Some((
        hex::encode_upper(identity),
        RouterInfo {
            name: fields[1].to_owned(),
            ipv4: Some(fields[ip_index].parse().ok()?),
            ipv4_port: port,
            flags: F::RELAY,
            ..RouterInfo::default()
        },
    ))
}

fn set_ipv6(router: &mut RouterInfo, address: &str) {
    if let Ok(SocketAddr::V6(socket)) = address.parse::<SocketAddr>()
        && socket.port() != 0
    {
        router.ipv6 = Some(*socket.ip());
        router.ipv6_port = socket.port();
        router.params.insert(P::REACHABLE_IPV6);
    }
}

pub fn derive_params(router: &mut RouterInfo, recommended: &BTreeSet<String>) {
    for (param, enabled) in [
        (P::MIDDLE_ONLY, router.flags.contains(F::MIDDLE_ONLY)),
        (P::BAD_EXIT, router.flags.contains(F::BAD_EXIT)),
        (P::NOT_RECOMMENDED, !recommended.contains(&router.version)),
        (
            P::UNSTABLE,
            router.flags.contains(F::RELAY) && !router.flags.contains(F::STABLE),
        ),
        (P::HS_DIR, router.flags.contains(F::HSDIR)),
        (
            P::REACHABLE_IPV6,
            router.ipv6.is_some() && router.ipv6_port != 0,
        ),
        (P::AUTHORITY, router.flags.contains(F::AUTHORITY)),
        (P::BRIDGE, router.flags.contains(F::BRIDGE)),
    ] {
        router.params.set(param, enabled);
    }
}

pub fn parse_descriptors(
    reader: impl BufRead,
    recommended: &BTreeSet<String>,
) -> Result<DescriptorData, ConsensusError> {
    let mut data = DescriptorData::default();
    let mut source = None;
    let mut bridge = false;
    let mut pending_source = None;
    let mut pending_bridge = false;
    let mut current: Option<RouterInfo> = None;
    let mut fingerprint = None;
    for line in reader.lines() {
        let line = line?;
        if let Some(value) = line.strip_prefix("@source ") {
            pending_source = value.trim_matches('"').parse().ok();
        } else if let Some(purpose) = line.strip_prefix("@purpose ") {
            pending_bridge = purpose == "bridge";
        } else if let Some(value) = line.strip_prefix("router ") {
            if current.is_some() {
                data.skipped_records += 1;
            }
            source = pending_source.take();
            bridge = pending_bridge;
            pending_bridge = false;
            fingerprint = None;
            let fields: Vec<_> = value.split_whitespace().collect();
            current = (|| {
                if fields.len() < 5 {
                    return None;
                }
                Some(RouterInfo {
                    name: fields[0].to_owned(),
                    ipv4: Some(fields[1].parse().ok()?),
                    ipv4_port: fields[2].parse::<u16>().ok().filter(|p| *p != 0)?,
                    flags: if bridge { F::BRIDGE } else { F::empty() },
                    ..RouterInfo::default()
                })
            })();
            if current.is_none() {
                data.skipped_records += 1;
            }
        } else if line == "router-signature" {
            if let (Some(mut router), Some(id)) = (current.take(), fingerprint.take()) {
                derive_params(&mut router, recommended);
                data.descriptors.push(Descriptor {
                    fingerprint: id,
                    router,
                    bridge,
                    source,
                });
            } else {
                data.skipped_records += 1;
            }
            source = None;
            bridge = false;
        } else if let Some(router) = current.as_mut() {
            if let Some(value) = line.strip_prefix("or-address ") {
                set_ipv6(router, value);
            } else if let Some(value) = line.strip_prefix("platform Tor ") {
                router.version = value
                    .split_whitespace()
                    .next()
                    .unwrap_or_default()
                    .to_owned();
            } else if let Some(value) = line.strip_prefix("fingerprint ") {
                let id: String = value.split_whitespace().collect();
                fingerprint = valid_fingerprint(&id).then(|| id.to_ascii_uppercase());
            } else if let Some(value) = line.strip_prefix("bandwidth ") {
                if let Some(bytes) = value
                    .split_whitespace()
                    .nth(2)
                    .and_then(|s| s.parse::<u64>().ok())
                {
                    router.bandwidth = (bytes as f64 / 1024.0)
                        .round_ties_even()
                        .min(u32::MAX as f64) as u32;
                }
            } else if line == "tunnelled-dir-server" {
                router.flags.insert(F::V2DIR);
            } else if let Some(value) = line.strip_prefix("proto ") {
                router.params.set(
                    P::SUPPORT_CONFLUX,
                    value.split_whitespace().any(|p| p.starts_with("Conflux=")),
                );
            }
        }
    }
    if current.is_some() {
        data.skipped_records += 1;
    }
    Ok(data)
}

// TODO(integrate): use tcp_core::validate::valid_hash when the foundation lane lands.
pub(crate) fn valid_fingerprint(value: &str) -> bool {
    value.len() == 40 && value.bytes().all(|b| b.is_ascii_hexdigit())
}

pub fn load_tor_cache(directory: impl AsRef<Path>) -> Result<TorCache, ConsensusError> {
    let directory = directory.as_ref();
    let mut cache = TorCache::default();
    for name in ["cached-microdesc-consensus", "cached-consensus"] {
        let path = directory.join(name);
        match File::open(&path) {
            Ok(file) => {
                cache.consensus = Some(parse_consensus(BufReader::new(file))?);
                cache.consensus_path = Some(path);
                break;
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }
    let empty = BTreeSet::new();
    let recommended = cache
        .consensus
        .as_ref()
        .map(|c| &c.recommended_versions)
        .unwrap_or(&empty);
    for name in ["cached-descriptors", "cached-descriptors.new"] {
        match File::open(directory.join(name)) {
            Ok(file) => {
                let data = parse_descriptors(BufReader::new(file), recommended)?;
                cache.descriptors.descriptors.extend(data.descriptors);
                cache.descriptors.skipped_records += data.skipped_records;
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(cache)
}
