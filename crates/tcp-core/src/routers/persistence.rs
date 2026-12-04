//! `LoadNetworkCache`/`SaveNetworkCache`, with validated TOML and atomic replacement.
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
