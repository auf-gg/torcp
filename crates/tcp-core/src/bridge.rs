//! `TryParseBridge`, `TryParseFallbackDir`, `TryParseTarget`, `GetBridgeIp` and bridge/fallback formatting.

use std::collections::HashMap;
use std::fmt;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::str::FromStr;
use thiserror::Error;

pub use crate::model::{Bridge, FallbackDir, Target, TargetType};
use crate::model::{BridgeInfo, GeoIpInfo, PortState, RouterFlags, RouterInfo};
use crate::net::{IpRangeType, ip_in_reserved_ranges, try_parse_socket};
use crate::validate::{valid_bridge, valid_float, valid_hash, valid_int};

#[derive(Debug, Error, PartialEq, Eq)]
pub enum ParseError {
    #[error("invalid bridge line")]
    Bridge,
    #[error("invalid fallback directory line")]
    FallbackDir,
    #[error("invalid stream target")]
    Target,
}

pub fn parse_bridge(line: &str) -> Result<Bridge, ParseError> {
    if !valid_bridge(line) {
        return Err(ParseError::Bridge);
    }
    let parts: Vec<_> = line.split(' ').collect();
    let index = if try_parse_socket(parts[0]).is_some() {
        0
    } else {
        1
    };
    let socket = try_parse_socket(parts[index]).ok_or(ParseError::Bridge)?;
    let mut after = index + 1;
    let hash = parts
        .get(after)
        .filter(|h| valid_hash(h))
        .copied()
        .unwrap_or_default();
    if !hash.is_empty() {
        after += 1;
    }
    Ok(Bridge {
        ip: socket.ip(),
        port: socket.port(),
        hash: hash.into(),
        transport: if index == 1 {
            parts[0].into()
        } else {
            String::new()
        },
        params: parts[after..].join(" ").trim().into(),
    })
}

impl FromStr for Bridge {
    type Err = ParseError;
    fn from_str(line: &str) -> Result<Self, Self::Err> {
        parse_bridge(line)
    }
}

impl fmt::Display for Bridge {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if !self.transport.is_empty() {
            write!(f, "{} ", self.transport)?;
        }
        write!(f, "{}", SocketAddr::new(self.ip, self.port))?;
        if !self.hash.is_empty() {
            write!(f, " {}", self.hash)?;
        }
        if !self.params.is_empty() {
            write!(f, " {}", self.params)?;
        }
        Ok(())
    }
}

pub fn parse_fallback_dir(line: &str) -> Result<FallbackDir, ParseError> {
    let parts: Vec<_> = line.split(' ').collect();
    if parts.len() < 3 {
        return Err(ParseError::FallbackDir);
    }
    let mut ipv4 = None;
    let mut ipv6 = None;
    let mut or_port = None;
    let mut hash = None;
    let mut weight = None;
    let mut dir_port = 0;
    for part in parts {
        if let Some((key, value)) = part.split_once('=') {
            match key {
                "orport" if or_port.is_none() => {
                    or_port =
                        Some(valid_int(value, 1, 65535).ok_or(ParseError::FallbackDir)? as u16);
                }
                "id" if hash.is_none() && valid_hash(value) => {
                    hash = Some(value.to_owned());
                }
                "ipv6" if ipv6.is_none() => {
                    let socket = try_parse_socket(value).ok_or(ParseError::FallbackDir)?;
                    if !socket.is_ipv6() {
                        return Err(ParseError::FallbackDir);
                    }
                    ipv6 = Some(socket);
                }
                "weight" if weight.is_none() => {
                    weight =
                        Some(valid_float(value, 0.0, f64::MAX).ok_or(ParseError::FallbackDir)?);
                }
                _ => return Err(ParseError::FallbackDir),
            }
        } else if ipv4.is_none() {
            if let Ok(ip) = part.parse::<Ipv4Addr>() {
                ipv4 = Some(ip);
            } else {
                let socket = try_parse_socket(part).ok_or(ParseError::FallbackDir)?;
                let IpAddr::V4(ip) = socket.ip() else {
                    return Err(ParseError::FallbackDir);
                };
                ipv4 = Some(ip);
                dir_port = socket.port();
            }
        } else {
            return Err(ParseError::FallbackDir);
        }
    }
    Ok(FallbackDir {
        hash: hash.ok_or(ParseError::FallbackDir)?,
        ipv4: ipv4.ok_or(ParseError::FallbackDir)?,
        ipv6: ipv6.and_then(|s| {
            if let IpAddr::V6(ip) = s.ip() {
                Some(ip)
            } else {
                None
            }
        }),
        ipv4_port: or_port.ok_or(ParseError::FallbackDir)?,
        ipv6_port: ipv6.map(|s| s.port()).unwrap_or(0),
        dir_port,
        weight: weight.unwrap_or(1.0),
    })
}

impl FromStr for FallbackDir {
    type Err = ParseError;
    fn from_str(line: &str) -> Result<Self, Self::Err> {
        parse_fallback_dir(line)
    }
}
impl fmt::Display for FallbackDir {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.ipv4)?;
        if self.dir_port != 0 {
            write!(f, ":{}", self.dir_port)?;
        }
        write!(f, " orport={} id={}", self.ipv4_port, self.hash)?;
        if let Some(ip) = self.ipv6 {
            write!(f, " ipv6=[{ip}]:{}", self.ipv6_port)?;
        }
        if self.weight != 1.0 {
            write!(f, " weight={}", self.weight)?;
        }
        Ok(())
    }
}

pub fn parse_target(line: &str) -> Result<Target, ParseError> {
    let (host, port) = line.rsplit_once(':').ok_or(ParseError::Target)?;
    let mut target = Target {
        target_type: TargetType::Normal,
        hostname: host.into(),
        port: port.into(),
        hash: String::new(),
        dollar_hash: false,
    };
    if let Some(host) = host.strip_suffix(".exit") {
        let (hostname, fingerprint) = host.rsplit_once('.').ok_or(ParseError::Target)?;
        target.dollar_hash = fingerprint.starts_with('$');
        let fingerprint = fingerprint.strip_prefix('$').unwrap_or(fingerprint);
        if fingerprint.len() != 40 {
            return Err(ParseError::Target);
        }
        target.hash = fingerprint.into();
        target.hostname = hostname.into();
        target.target_type = TargetType::Exit;
    } else if host.ends_with(".onion") {
        target.target_type = TargetType::Onion;
    }
    Ok(target)
}

impl FromStr for Target {
    type Err = ParseError;
    fn from_str(line: &str) -> Result<Self, Self::Err> {
        parse_target(line)
    }
}
impl fmt::Display for Target {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.hostname)?;
        if self.target_type == TargetType::Exit {
            write!(
                f,
                ".{}{}.exit",
                if self.dollar_hash { "$" } else { "" },
                self.hash
            )?;
        }
        write!(f, ":{}", self.port)
    }
}

/// The original dictionaries are explicit inputs; a synthetic documentation address has no IP.
pub fn get_bridge_ip(
    bridge: &Bridge,
    bridges: &HashMap<String, BridgeInfo>,
    routers: &HashMap<String, RouterInfo>,
    compatible_bridges: &HashMap<String, String>,
    geoip: &HashMap<String, GeoIpInfo>,
) -> Option<IpAddr> {
    let ip_text = bridge.ip.to_string();
    let id = if bridge.hash.is_empty() {
        compatible_bridges
            .get(&ip_text)
            .map(String::as_str)
            .unwrap_or_default()
    } else {
        &bridge.hash
    };
    let lookup = |router: &RouterInfo| {
        if bridge.ip.is_ipv4() && bridge.port == router.ipv4_port {
            router.ipv4.map(IpAddr::V4)
        } else if bridge.ip.is_ipv6() && bridge.port == router.ipv6_port {
            router.ipv6.map(IpAddr::V6)
        } else {
            None
        }
    };
    let resolved = if let Some(info) = bridges.get(id) {
        let ip = lookup(&info.router);
        if !info.source.is_empty() {
            return ip;
        }
        ip
    } else {
        routers
            .get(id)
            .filter(|r| r.flags.contains(RouterFlags::RELAY))
            .and_then(lookup)
    };
    if resolved == Some(bridge.ip) {
        return resolved;
    }
    let fake = geoip.get(&ip_text).is_some_and(|g| {
        g.ports
            .iter()
            .any(|p| p.port == bridge.port && p.state == PortState::Fake)
    });
    (fake || !ip_in_reserved_ranges(bridge.ip, IpRangeType::Doc)).then_some(bridge.ip)
}

pub fn get_bridge_str(
    id: &str,
    router: &RouterInfo,
    info: Option<&BridgeInfo>,
    ipv6: bool,
    preview: bool,
) -> Option<String> {
    let mut ip = if ipv6 {
        router.ipv6.map(IpAddr::V6)?
    } else {
        router.ipv4.map(IpAddr::V4)?
    };
    let mut port = if ipv6 {
        router.ipv6_port
    } else {
        router.ipv4_port
    };
    if let Some(info) = info.filter(|i| !i.source.is_empty()) {
        if ipv6 {
            ip = info.source.parse().ok()?;
            if ip_in_reserved_ranges(ip, IpRangeType::Doc) {
                return None;
            }
            port = info.router.ipv6_port;
        } else {
            port = info.router.ipv4_port;
        }
    }
    let hash = if preview {
        let suffix = if info.is_some_and(|i| !i.params.is_empty()) {
            "..."
        } else {
            ".."
        };
        format!("{}{suffix}", id.chars().take(30).collect::<String>())
    } else {
        id.into()
    };
    let bridge = Bridge {
        ip,
        port,
        hash,
        transport: info.map(|i| i.transport.clone()).unwrap_or_default(),
        params: if preview {
            String::new()
        } else {
            info.map(|i| i.params.clone()).unwrap_or_default()
        },
    };
    Some(bridge.to_string())
}

pub fn get_fallback_str(id: &str, router: &RouterInfo, preview: bool) -> Option<String> {
    let hash = if preview {
        format!("{}..", id.chars().take(30).collect::<String>())
    } else {
        id.into()
    };
    let fallback = FallbackDir {
        hash,
        ipv4: router.ipv4?,
        ipv6: router.ipv6,
        ipv4_port: router.ipv4_port,
        ipv6_port: router.ipv6_port,
        dir_port: 0,
        weight: 1.0,
    };
    if preview && fallback.ipv6.is_some() {
        Some(format!(
            "{} orport={} id={} ipv6=..",
            fallback.ipv4, fallback.ipv4_port, fallback.hash
        ))
    } else {
        Some(fallback.to_string())
    }
}
