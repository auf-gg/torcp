//! `LoadNetworkCache`/`SaveNetworkCache` and `LoadBridgesCache`/`SaveBridgesCache`, with
//! validated TOML and atomic replacement.
//!
//! The on-disk format stores two-letter country codes, never [`CountryId`] indices, so a
//! change of the country table cannot silently re-map cached addresses.

use std::{fs, path::Path};

use crate::model::{CountryId, PortInfo, country_code, country_id};
use crate::paths::atomic_write;

use super::*;

const CACHE_VERSION: u8 = 2;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct NetworkCache {
    version: u8,
    addresses: BTreeMap<IpAddr, CachedAddress>,
}

/// Persisted form of [`GeoIpInfo`].
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CachedAddress {
    country: String,
    ping: Ping,
    #[serde(default)]
    ports: Vec<PortInfo>,
}

impl From<&GeoIpInfo> for CachedAddress {
    fn from(info: &GeoIpInfo) -> Self {
        Self {
            country: country_code(info.country).to_owned(),
            ping: info.ping,
            ports: info.ports.clone(),
        }
    }
}

impl CachedAddress {
    fn into_info(self) -> Result<GeoIpInfo, RouterError> {
        let country: CountryId = country_id(&self.country).ok_or_else(|| {
            RouterError::InvalidCache(format!("unknown country code {:?}", self.country))
        })?;
        Ok(GeoIpInfo { country, ping: self.ping, ports: self.ports })
    }
}

impl RouterDb {
    /// A bad cache never partially replaces the currently loaded cache.
    pub fn load_network_cache(&mut self, path: impl AsRef<Path>) -> Result<bool, RouterError> {
        let text = match fs::read_to_string(path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(e.into()),
        };
        let cache: NetworkCache = toml::from_str(&text)?;
        if cache.version != CACHE_VERSION {
            return Err(RouterError::InvalidCache("unsupported version".into()));
        }
        let mut addresses = HashMap::with_capacity(cache.addresses.len());
        for (ip, entry) in cache.addresses {
            let info = entry.into_info()?;
            validate(&info)?;
            addresses.insert(ip, info);
        }
        self.network_cache = addresses.into_iter().collect();
        Ok(true)
    }

    pub fn save_network_cache(&self, path: impl AsRef<Path>) -> Result<(), RouterError> {
        let mut addresses = BTreeMap::new();
        for (ip, info) in &self.network_cache {
            validate(info)?;
            addresses.insert(*ip, CachedAddress::from(info));
        }
        let cache = NetworkCache { version: CACHE_VERSION, addresses };
        let text = toml::to_string(&cache)?;
        atomic_write(path.as_ref(), text.as_bytes())?;
        Ok(())
    }
}

const BRIDGES_CACHE_VERSION: u8 = 1;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct BridgesCache {
    version: u8,
    #[serde(default)]
    bridges: BTreeMap<RouterId, CachedBridge>,
}

/// One `BridgesDic` entry (Delphi line `hash|name|ipv4[,ipv6]|port|bw|version|kind|v2dir|…`).
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CachedBridge {
    name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ipv4: Option<Ipv4Addr>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ipv6: Option<std::net::Ipv6Addr>,
    port: u16,
    #[serde(default)]
    bandwidth: u32,
    #[serde(default)]
    version: String,
    /// `BRIDGE_NATIVE`: the bridge is not a public relay.
    #[serde(default)]
    native: bool,
    #[serde(default)]
    v2dir: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    transport: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    params: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    source: String,
}

impl CachedBridge {
    /// `LoadBridgesCache` for one record; `None` when it does not form a valid bridge line.
    fn into_info(self, id: &str) -> Option<BridgeInfo> {
        let ipv4 = self.ipv4?;
        let line = format!("{} {ipv4}:{} {id} {}", self.transport, self.port, self.params);
        if !crate::validate::valid_bridge(line.trim()) {
            return None;
        }
        let mut flags = F::BRIDGE;
        if self.v2dir {
            flags |= F::V2DIR;
        }
        let mut params = P::BRIDGE;
        if self.ipv6.is_some() {
            params |= P::REACHABLE_IPV6;
        }
        let router = RouterInfo {
            name: self.name,
            ipv4: Some(ipv4),
            ipv6: self.ipv6,
            ipv4_port: self.port,
            ipv6_port: if self.ipv6.is_some() { self.port } else { 0 },
            flags,
            version: self.version,
            bandwidth: self.bandwidth,
            params,
        };
        let source = self
            .source
            .parse::<IpAddr>()
            .ok()
            .filter(|ip| crate::net::ip_in_reserved_ranges(*ip, crate::net::IpRangeType::Doc))
            .map(|ip| ip.to_string())
            .unwrap_or_default();
        Some(BridgeInfo {
            router,
            kind: if self.native { BridgeKind::Native } else { BridgeKind::Relay },
            source,
            transport: self.transport,
            params: self.params,
        })
    }
}

impl From<&BridgeInfo> for CachedBridge {
    fn from(b: &BridgeInfo) -> Self {
        Self {
            name: b.router.name.clone(),
            ipv4: b.router.ipv4,
            ipv6: b.router.ipv6,
            port: b.router.ipv4_port,
            bandwidth: b.router.bandwidth,
            version: b.router.version.clone(),
            native: b.kind == BridgeKind::Native,
            v2dir: b.router.flags.contains(F::V2DIR),
            transport: b.transport.clone(),
            params: b.params.clone(),
            source: b.source.clone(),
        }
    }
}

impl RouterDb {
    /// `LoadBridgesCache`: invalid records are skipped like Delphi's malformed lines;
    /// an unreadable file or unknown version leaves the loaded bridges untouched.
    pub fn load_bridges_cache(&mut self, path: impl AsRef<Path>) -> Result<bool, RouterError> {
        let text = match fs::read_to_string(path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(e.into()),
        };
        let cache: BridgesCache = toml::from_str(&text)?;
        if cache.version != BRIDGES_CACHE_VERSION {
            return Err(RouterError::InvalidCache("unsupported bridges cache version".into()));
        }
        for (id, entry) in cache.bridges {
            let id = id.to_ascii_uppercase();
            if !crate::validate::valid_hash(&id) {
                continue;
            }
            if let Some(info) = entry.into_info(&id) {
                self.bridges.insert(id, info);
            }
        }
        Ok(true)
    }

    /// `SaveBridgesCache`: an empty bridge table deletes the file.
    pub fn save_bridges_cache(&self, path: impl AsRef<Path>) -> Result<(), RouterError> {
        let path = path.as_ref();
        if self.bridges.is_empty() {
            return match fs::remove_file(path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
                _ => Ok(()),
            };
        }
        let bridges = self.bridges.iter().map(|(id, b)| (id.clone(), CachedBridge::from(b))).collect();
        let text = toml::to_string(&BridgesCache { version: BRIDGES_CACHE_VERSION, bridges })?;
        atomic_write(path, text.as_bytes())?;
        Ok(())
    }
}

fn validate(info: &GeoIpInfo) -> Result<(), RouterError> {
    if info.country as usize >= MAX_COUNTRIES || matches!(info.ping, Ping::Ms(0)) {
        return Err(RouterError::InvalidCache("invalid country or zero ping".into()));
    }
    let mut ports = HashSet::new();
    if info.ports.iter().any(|p| p.port == 0 || !ports.insert(p.port)) {
        return Err(RouterError::InvalidCache("zero or duplicate port".into()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cache_stores_country_codes_and_round_trips() {
        let dir = std::env::temp_dir().join(format!("tcp-netcache-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("network-cache.toml");
        let mut db = RouterDb::default();
        let ip: IpAddr = "192.0.2.7".parse().unwrap();
        let de = country_id("de").unwrap();
        db.network_cache.insert(ip, GeoIpInfo { country: de, ping: Ping::Ms(42), ports: vec![] });
        db.save_network_cache(&path).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("country = \"de\""), "{text}");
        let mut loaded = RouterDb::default();
        assert!(loaded.load_network_cache(&path).unwrap());
        assert_eq!(loaded.network_cache.get(&ip).map(|i| i.country), Some(de));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn bridges_cache_round_trips_and_skips_bad_records() {
        let dir = std::env::temp_dir().join(format!("tcp-bridgecache-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("bridges-cache.toml");
        let id = "0123456789ABCDEF0123456789ABCDEF01234567".to_owned();
        let mut db = RouterDb::default();
        db.bridges.insert(
            id.clone(),
            BridgeInfo {
                router: RouterInfo {
                    name: "b1".into(),
                    ipv4: Some("192.0.2.5".parse().unwrap()),
                    ipv6: Some("2001:db8::5".parse().unwrap()),
                    ipv4_port: 443,
                    ipv6_port: 443,
                    flags: F::BRIDGE | F::V2DIR,
                    bandwidth: 1200,
                    version: "0.4.9.1".into(),
                    params: P::BRIDGE | P::REACHABLE_IPV6,
                },
                kind: BridgeKind::Native,
                source: "192.0.2.9".into(),
                transport: "obfs4".into(),
                params: "cert=AbC iat-mode=0".into(),
            },
        );
        db.save_bridges_cache(&path).unwrap();
        let mut text = fs::read_to_string(&path).unwrap();
        // A record without an IPv4 address cannot form a bridge line and is skipped.
        text.push_str("\n[bridges.FEDCBA9876543210FEDCBA9876543210FEDCBA98]\nname = \"x\"\nport = 1\n");
        fs::write(&path, text).unwrap();
        let mut loaded = RouterDb::default();
        assert!(loaded.load_bridges_cache(&path).unwrap());
        assert_eq!(loaded.bridges.len(), 1);
        assert_eq!(loaded.bridges[&id], db.bridges[&id]);

        RouterDb::default().save_bridges_cache(&path).unwrap();
        assert!(!path.exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn unknown_country_code_rejects_whole_cache() {
        let dir = std::env::temp_dir().join(format!("tcp-netcache-bad-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("network-cache.toml");
        fs::write(
            &path,
            "version = 2\n[addresses.\"192.0.2.1\"]\ncountry = \"zz\"\nping = \"None\"\n",
        )
        .unwrap();
        let mut db = RouterDb::default();
        assert!(db.load_network_cache(&path).is_err());
        assert!(db.network_cache.is_empty());
        fs::remove_dir_all(&dir).unwrap();
    }
}
