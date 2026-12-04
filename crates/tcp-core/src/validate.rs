//! `Functions.Valid*` and non-VCL `CheckEditString` validation.

use crate::consts::{MASK_TYPES, POLICY_TYPES};
pub use crate::model::HostType;
use crate::model::{AddressType, ListType, NodeDataType, country_id};
use crate::net::{BracketsType, has_brackets, is_ipv4, is_ipv6};
use thiserror::Error;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum ValidationError {
    #[error("a number cannot be the first character")]
    NumberFirst,
    #[error("invalid character: {0}")]
    Character(char),
}

pub fn check_edit_string(
    text: &str,
    user_symbols: &str,
    allow_numbers_first: bool,
) -> Result<(), ValidationError> {
    if !allow_numbers_first && text.starts_with(|c: char| c.is_ascii_digit()) {
        return Err(ValidationError::NumberFirst);
    }
    for c in text.chars() {
        if !c.is_ascii_alphanumeric() && c != '\u{8}' && !user_symbols.contains(c) {
            return Err(ValidationError::Character(c));
        }
    }
    Ok(())
}

/// Delphi's `TryStrToInt64` accepts decimal and `$`/`0x` hexadecimal.
pub fn valid_int(text: &str, min: i64, max: i64) -> Option<i64> {
    let text = text.trim();
    let (negative, unsigned) = if let Some(rest) = text.strip_prefix('-') {
        (true, rest)
    } else {
        (false, text.strip_prefix('+').unwrap_or(text))
    };
    let hex = unsigned
        .strip_prefix('$')
        .or_else(|| unsigned.strip_prefix("0x"))
        .or_else(|| unsigned.strip_prefix("0X"));
    let value = if let Some(hex) = hex {
        let value = i128::from_str_radix(hex, 16).ok()?;
        i64::try_from(if negative { -value } else { value }).ok()?
    } else {
        text.parse::<i64>().ok()?
    };
    (min <= value && value <= max).then_some(value)
}

pub fn valid_float(text: &str, min: f64, max: f64) -> Option<f64> {
    if text.contains(',') {
        return None;
    }
    let value = text.trim().parse::<f64>().ok()?;
    (value.is_finite() && min <= value && value <= max).then_some(value)
}

pub fn valid_hash_len(hash: &str, length: usize) -> bool {
    hash.len() == length
        && hash
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'A'..=b'F').contains(&c))
}
pub fn valid_hash(hash: &str) -> bool {
    valid_hash_len(hash, 40)
}

pub fn valid_address(address: &str, allow_cidr: bool, req_brackets: bool) -> AddressType {
    let (host, mask) = match address.split_once('/') {
        Some((host, mask)) if allow_cidr => (host, Some(mask)),
        Some(_) => return AddressType::None,
        None => (address, None),
    };
    let v4 = is_ipv4(host);
    let v6 = if req_brackets {
        has_brackets(host, BracketsType::Square) && is_ipv6(&host[1..host.len() - 1])
    } else {
        is_ipv6(host)
    };
    if !v4 && !v6 {
        return AddressType::None;
    }
    match mask {
        Some(mask) if valid_int(mask, 0, if v4 { 32 } else { 128 }).is_none() => AddressType::None,
        Some(_) if v4 => AddressType::IPv4Cidr,
        Some(_) => AddressType::IPv6Cidr,
        None if v4 => AddressType::IPv4,
        None => AddressType::IPv6,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HostOptions {
    pub allow_root_domain: bool,
    pub allow_ip: bool,
    pub require_brackets: bool,
    pub deny_special_domains: bool,
}
impl Default for HostOptions {
    fn default() -> Self {
        Self {
            allow_root_domain: false,
            allow_ip: true,
            require_brackets: false,
            deny_special_domains: true,
        }
    }
}

pub fn valid_host(host: &str, options: HostOptions) -> Option<HostType> {
    if options.allow_root_domain && host == "." {
        return Some(HostType::Root);
    }
    match valid_address(host, false, options.require_brackets) {
        AddressType::IPv4 => return options.allow_ip.then_some(HostType::IPv4),
        AddressType::IPv6 => return options.allow_ip.then_some(HostType::IPv6),
        _ => (),
    }
    if host.len() > 255 {
        return None;
    }
    let parts: Vec<_> = host.split('.').collect();
    if parts.len() < 2 {
        return None;
    }
    for (index, part) in parts.iter().enumerate() {
        if index == 0 && part.is_empty() {
            if options.allow_root_domain {
                continue;
            }
            return None;
        }
        if (index >= parts.len() - 2 && part.len() < 2) || part.len() > 63 {
            return None;
        }
        for (i, c) in part.bytes().enumerate() {
            let alnum = c.is_ascii_digit() || c.is_ascii_lowercase();
            if (!alnum && c != b'-') || ((i == 0 || i == part.len() - 1) && !alnum) {
                return None;
            }
        }
    }
    if options.deny_special_domains && matches!(parts.last(), Some(&"exit" | &"onion")) {
        return None;
    }
    Some(if host.starts_with('.') {
        HostType::Root
    } else {
        HostType::Domain
    })
}

pub fn valid_node(node: &str) -> Option<NodeDataType> {
    let code = node
        .strip_prefix('{')
        .and_then(|s| s.strip_suffix('}'))
        .unwrap_or(node);
    if code.len() == 2 && country_id(code).is_some() {
        return Some(NodeDataType::Code);
    }
    if node.len() == 40 {
        return valid_hash(node).then_some(NodeDataType::Hash);
    }
    match valid_address(node, true, true) {
        AddressType::IPv4 => Some(NodeDataType::IPv4),
        AddressType::IPv4Cidr => Some(NodeDataType::IPv4Cidr),
        _ => None,
    }
}

pub fn classify_node(node: &str) -> Option<NodeDataType> {
    match node.len() {
        0..=1 => None,
        2 => Some(NodeDataType::Code),
        40 => Some(NodeDataType::Hash),
        _ if has_brackets(node, BracketsType::Curly) => Some(NodeDataType::Code),
        _ if node.contains('/') => Some(NodeDataType::IPv4Cidr),
        _ => Some(NodeDataType::IPv4),
    }
}

pub fn valid_socket(socket: &str) -> AddressType {
    match crate::net::try_parse_socket(socket) {
        Some(socket) if socket.is_ipv4() => AddressType::IPv4,
        Some(_) => AddressType::IPv6,
        None => AddressType::None,
    }
}

pub fn valid_key_value(text: &str) -> bool {
    text.len() >= 3 && text.contains('=') && !text.starts_with('=') && !text.ends_with('=')
}

pub fn valid_transport(transport: &str) -> bool {
    !transport.is_empty() && check_edit_string(transport, "_", false).is_ok()
}

/// Strict mode uses the caller's transport registry, not a global mutable dictionary.
pub fn valid_transport_with_registry(transport: &str, registered: &[&str]) -> bool {
    !transport.is_empty() && registered.contains(&transport)
}

pub fn valid_bridge(bridge: &str) -> bool {
    valid_bridge_using(bridge, valid_transport)
}

pub fn valid_bridge_with_registry(bridge: &str, registered: &[&str]) -> bool {
    valid_bridge_using(bridge, |s| valid_transport_with_registry(s, registered))
}

fn valid_bridge_using(bridge: &str, transport: impl Fn(&str) -> bool) -> bool {
    if bridge.is_empty() || bridge.contains('|') {
        return false;
    }
    let parts: Vec<_> = bridge.split(' ').collect();
    if parts.len() == 1 {
        return valid_socket(parts[0]) != AddressType::None;
    }
    if transport(parts[0]) {
        valid_socket(parts[1]) != AddressType::None
            && (parts.len() == 2 || valid_hash(parts[2]) || valid_key_value(parts[2]))
    } else {
        // Delphi intentionally only checks the first parameter (transport extensions vary).
        valid_socket(parts[0]) != AddressType::None && valid_hash(parts[1])
    }
}

pub fn valid_fallback_dir(fallback: &str) -> bool {
    crate::bridge::parse_fallback_dir(fallback).is_ok()
}

pub fn valid_policy(policy: &str) -> bool {
    let parts: Vec<_> = policy.split(' ').collect();
    if parts.len() != 2 {
        return false;
    }
    let Some(kind) = POLICY_TYPES.iter().position(|p| *p == parts[0]) else {
        return false;
    };
    if parts[1] == "*" {
        return true;
    }
    let Some((address, port)) = parts[1].rsplit_once(':') else {
        return false;
    };
    if port != "*" {
        let ports: Vec<_> = port.split('-').collect();
        if ports.len() > 2 || ports.iter().any(|p| valid_int(p, 1, 65535).is_none()) {
            return false;
        }
    }
    match MASK_TYPES.iter().position(|p| *p == address) {
        Some(1 | 3) => kind <= 1,
        Some(_) => true,
        None => match valid_address(address, true, true) {
            AddressType::None => false,
            AddressType::IPv4 => kind <= 1,
            _ => true,
        },
    }
}

pub fn valid_data(text: &str, list_type: ListType, validate: bool) -> bool {
    match list_type {
        ListType::None => true,
        ListType::Host => valid_host(
            text,
            HostOptions {
                allow_root_domain: true,
                ..HostOptions::default()
            },
        )
        .is_some(),
        ListType::Hash => valid_hash(text),
        ListType::Policy => valid_policy(text),
        ListType::Bridge => valid_bridge(text),
        ListType::Node => if validate {
            valid_node(text)
        } else {
            classify_node(text)
        }
        .is_some(),
        ListType::Socket => valid_socket(text) != AddressType::None,
        ListType::Transport => valid_transport(text),
        ListType::FallbackDir => valid_fallback_dir(text),
    }
}
