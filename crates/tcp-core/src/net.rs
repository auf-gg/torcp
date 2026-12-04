//! `ClassData` IPv4/IPv6 radix trees; `Functions` address, socket, domain and reserved-range helpers.

use std::collections::HashSet;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::LazyLock;

pub use crate::model::IpRangeType;
use crate::model::{AddressType, NodeTypes};
pub use ipnet::{IpNet, Ipv4Net, Ipv6Net};
use thiserror::Error;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum NetError {
    #[error("invalid IP address or CIDR: {0}")]
    InvalidCidr(String),
    #[error("wrong address family")]
    AddressFamily,
}

pub fn parse_cidr(cidr: &str) -> Result<IpNet, NetError> {
    let (ip, prefix) = cidr
        .split_once('/')
        .ok_or_else(|| NetError::InvalidCidr(cidr.into()))?;
    let ip = ip
        .parse::<IpAddr>()
        .map_err(|_| NetError::InvalidCidr(cidr.into()))?;
    let max = if ip.is_ipv4() { 32 } else { 128 };
    let prefix = crate::validate::valid_int(prefix, 0, max)
        .ok_or_else(|| NetError::InvalidCidr(cidr.into()))? as u8;
    IpNet::new(ip, prefix)
        .map(|n| n.trunc())
        .map_err(|_| NetError::InvalidCidr(cidr.into()))
}

pub fn ip_in_cidr(ip: IpAddr, cidr: IpNet) -> bool {
    cidr.contains(&ip)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CidrValuePair<T = NodeTypes> {
    pub cidr: IpNet,
    pub value: T,
}

#[derive(Debug, Clone)]
struct Node<T> {
    value: Option<T>,
    children: [Option<Box<Node<T>>>; 2],
}

impl<T> Default for Node<T> {
    fn default() -> Self {
        Self {
            value: None,
            children: [None, None],
        }
    }
}

/// Binary radix tree. BITS=0 accepts both families; 32/128 restricts the tree.
#[derive(Debug, Clone)]
pub struct RadixTree<T = NodeTypes, const BITS: u8 = 0> {
    roots: [Node<T>; 2],
    len: usize,
}

pub type Ipv4RadixTree<T = NodeTypes> = RadixTree<T, 32>;
pub type Ipv6RadixTree<T = NodeTypes> = RadixTree<T, 128>;

impl<T, const BITS: u8> Default for RadixTree<T, BITS> {
    fn default() -> Self {
        Self {
            roots: [Node::default(), Node::default()],
            len: 0,
        }
    }
}

fn ip_parts(ip: IpAddr) -> (usize, u128, u8) {
    match ip {
        IpAddr::V4(ip) => (0, u32::from(ip) as u128, 32),
        IpAddr::V6(ip) => (1, u128::from(ip), 128),
    }
}

fn network(bits: u128, width: u8, prefix: u8) -> IpNet {
    if width == 32 {
        IpNet::V4(Ipv4Net::new_assert(Ipv4Addr::from(bits as u32), prefix))
    } else {
        IpNet::V6(Ipv6Net::new_assert(Ipv6Addr::from(bits), prefix))
    }
}

impl<T, const BITS: u8> RadixTree<T, BITS> {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn len(&self) -> usize {
        self.len
    }
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    pub fn insert(&mut self, cidr: IpNet, value: T) -> Result<Option<T>, NetError> {
        let (family, ip, width) = ip_parts(cidr.network());
        if BITS != 0 && BITS != width {
            return Err(NetError::AddressFamily);
        }
        let mut node = &mut self.roots[family];
        for depth in 0..cidr.prefix_len() {
            let bit = ((ip >> (width - depth - 1)) & 1) as usize;
            node = node.children[bit].get_or_insert_with(|| Box::new(Node::default()));
        }
        let old = node.value.replace(value);
        if old.is_none() {
            self.len += 1;
        }
        Ok(old)
    }

    pub fn add_or_set_cidr(&mut self, cidr: &str, value: T) -> Result<(), NetError> {
        self.insert(parse_cidr(cidr)?, value).map(|_| ())
    }

    pub fn find_exact(&self, cidr: IpNet) -> Option<&T> {
        let (family, ip, width) = ip_parts(cidr.network());
        if BITS != 0 && BITS != width {
            return None;
        }
        let mut node = &self.roots[family];
        for depth in 0..cidr.prefix_len() {
            let bit = ((ip >> (width - depth - 1)) & 1) as usize;
            node = node.children[bit].as_deref()?;
        }
        node.value.as_ref()
    }

    pub fn find_exact_cidr(&self, cidr: &str) -> Option<&T> {
        self.find_exact(parse_cidr(cidr).ok()?)
    }

    pub fn find_best_match_ip(&self, ip: IpAddr) -> Option<&T> {
        let (family, ip, width) = ip_parts(ip);
        if BITS != 0 && BITS != width {
            return None;
        }
        let mut node = &self.roots[family];
        let mut best = node.value.as_ref();
        for depth in 0..width {
            let bit = ((ip >> (width - depth - 1)) & 1) as usize;
            let Some(next) = node.children[bit].as_deref() else {
                break;
            };
            node = next;
            if node.value.is_some() {
                best = node.value.as_ref();
            }
        }
        best
    }

    pub fn remove_cidr(&mut self, cidr: &str) -> bool {
        let Ok(cidr) = parse_cidr(cidr) else {
            return false;
        };
        self.remove(cidr).is_some()
    }

    pub fn remove(&mut self, cidr: IpNet) -> Option<T> {
        fn remove<T>(node: &mut Node<T>, ip: u128, width: u8, prefix: u8, depth: u8) -> Option<T> {
            if depth == prefix {
                return node.value.take();
            }
            let bit = ((ip >> (width - depth - 1)) & 1) as usize;
            let child = node.children[bit].as_deref_mut()?;
            let old = remove(child, ip, width, prefix, depth + 1);
            if child.value.is_none() && child.children.iter().all(Option::is_none) {
                node.children[bit] = None;
            }
            old
        }
        let (family, ip, width) = ip_parts(cidr.network());
        if BITS != 0 && BITS != width {
            return None;
        }
        let old = remove(&mut self.roots[family], ip, width, cidr.prefix_len(), 0);
        if old.is_some() {
            self.len -= 1;
        }
        old
    }
}

impl<T: Clone, const BITS: u8> RadixTree<T, BITS> {
    /// Broadest to most specific, as `FindAllMatchesIP`.
    pub fn find_all_matches_ip(&self, address: IpAddr) -> Vec<CidrValuePair<T>> {
        let (family, ip, width) = ip_parts(address);
        if BITS != 0 && BITS != width {
            return Vec::new();
        }
        let mut result = Vec::new();
        let mut node = &self.roots[family];
        for depth in 0..=width {
            if let Some(value) = &node.value {
                let cidr = IpNet::new(address, depth).map(|n| n.trunc());
                if let Ok(cidr) = cidr {
                    result.push(CidrValuePair {
                        cidr,
                        value: value.clone(),
                    });
                }
            }
            if depth == width {
                break;
            }
            let bit = ((ip >> (width - depth - 1)) & 1) as usize;
            let Some(next) = node.children[bit].as_deref() else {
                break;
            };
            node = next;
        }
        result
    }

    /// Preorder, zero branch before one branch; IPv4 before IPv6.
    pub fn enumerate_all_nodes(&self) -> Vec<CidrValuePair<T>> {
        fn visit<T: Clone>(
            node: &Node<T>,
            ip: u128,
            width: u8,
            depth: u8,
            out: &mut Vec<CidrValuePair<T>>,
        ) {
            if let Some(value) = &node.value {
                out.push(CidrValuePair {
                    cidr: network(ip, width, depth),
                    value: value.clone(),
                });
            }
            for (bit, child) in node.children.iter().enumerate() {
                if let Some(child) = child {
                    visit(
                        child,
                        ip | ((bit as u128) << (width - depth - 1)),
                        width,
                        depth + 1,
                        out,
                    );
                }
            }
        }
        let mut result = Vec::with_capacity(self.len);
        if BITS != 128 {
            visit(&self.roots[0], 0, 32, 0, &mut result);
        }
        if BITS != 32 {
            visit(&self.roots[1], 0, 128, 0, &mut result);
        }
        result
    }
}

impl<const BITS: u8> RadixTree<NodeTypes, BITS> {
    /// Exclusion dominates other flags; remove redundant children and conflicting parents.
    pub fn remove_incorrect_cidrs(&mut self) {
        for pair in self.enumerate_all_nodes() {
            if pair.value.contains(NodeTypes::EXCLUDE) {
                let _ = self.insert(pair.cidr, NodeTypes::EXCLUDE);
            }
        }
        let mut remove = HashSet::new();
        for child in self.enumerate_all_nodes() {
            for parent in self.find_all_matches_ip(child.cidr.network()) {
                if parent.cidr.prefix_len() >= child.cidr.prefix_len() {
                    continue;
                }
                if parent.value.contains(NodeTypes::EXCLUDE) || parent.value == child.value {
                    remove.insert(child.cidr);
                } else if child.value.contains(NodeTypes::EXCLUDE) {
                    remove.insert(parent.cidr);
                }
            }
        }
        for cidr in remove {
            self.remove(cidr);
        }
    }
}

static RESERVED: LazyLock<RadixTree<IpRangeType>> = LazyLock::new(|| {
    let mut tree = RadixTree::new();
    for (cidr, group) in crate::consts::RESERVED_RANGES {
        let _ = tree.add_or_set_cidr(cidr, group);
    }
    tree
});

pub fn ip_in_reserved_ranges(ip: IpAddr, range_type: IpRangeType) -> bool {
    RESERVED
        .find_best_match_ip(ip)
        .is_some_and(|group| range_type == IpRangeType::None || *group == range_type)
}

pub fn is_ipv4(ip: &str) -> bool {
    ip.parse::<Ipv4Addr>().is_ok()
}
pub fn is_ipv6(ip: &str) -> bool {
    // Delphi only accepts hexadecimal IPv6, not dotted IPv4-mapped notation.
    !ip.contains('.') && ip.parse::<Ipv6Addr>().is_ok()
}

/// Delphi's heuristic (not validation).
pub fn get_address_type(ip: &str) -> AddressType {
    if ip.contains(':') {
        AddressType::IPv6
    } else {
        AddressType::IPv4
    }
}

pub fn ip_to_mask(ip: Ipv4Addr, mask: u8) -> Result<Ipv4Net, NetError> {
    Ipv4Net::new(ip, mask)
        .map(|n| n.trunc())
        .map_err(|_| NetError::InvalidCidr(format!("{ip}/{mask}")))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BracketsType {
    Curly,
    Square,
    Round,
}

impl BracketsType {
    fn pair(self) -> (char, char) {
        match self {
            Self::Curly => ('{', '}'),
            Self::Square => ('[', ']'),
            Self::Round => ('(', ')'),
        }
    }
}

pub fn has_brackets(text: &str, kind: BracketsType) -> bool {
    let (a, b) = kind.pair();
    text.len() >= 2 && text.starts_with(a) && text.ends_with(b)
}

pub fn remove_brackets(text: &str, kind: BracketsType, trim_only: bool) -> String {
    let (a, b) = kind.pair();
    if trim_only {
        text.trim_matches([a, b]).into()
    } else {
        text.replace([a, b], "")
    }
}

pub fn format_host(host: &str, validate: bool) -> String {
    if host.is_empty() || (validate && !is_ipv6(host)) || has_brackets(host, BracketsType::Square) {
        host.into()
    } else {
        format!("[{host}]")
    }
}

pub fn get_host(host: &str) -> &str {
    match host {
        "0.0.0.0" => "127.0.0.1",
        "::" => "::1",
        _ => host,
    }
}

pub fn get_address_from_socket(socket: &str, keep_brackets: bool) -> String {
    let Some((host, _)) = socket.rsplit_once(':') else {
        return socket.into();
    };
    if keep_brackets {
        host.into()
    } else {
        remove_brackets(host, BracketsType::Square, true)
    }
}

pub fn get_port_from_socket(socket: &str) -> u16 {
    socket
        .rsplit(':')
        .next()
        .and_then(|p| crate::validate::valid_int(p, 0, 65535))
        .unwrap_or(0) as u16
}

pub fn try_parse_socket(socket: &str) -> Option<SocketAddr> {
    let (host, port) = socket.rsplit_once(':')?;
    let kind = crate::validate::valid_address(host, false, true);
    if !matches!(kind, AddressType::IPv4 | AddressType::IPv6) {
        return None;
    }
    let ip = host.trim_matches(['[', ']']).parse().ok()?;
    let port = crate::validate::valid_int(port, 1, 65535)? as u16;
    Some(SocketAddr::new(ip, port))
}

pub fn extract_domain(url: &str, has_port: bool) -> String {
    let lower = url.to_lowercase();
    let host = if let Some((_, after)) = lower.split_once('@') {
        after
    } else if let Some((_, after)) = lower.split_once("://") {
        after
    } else {
        &lower
    };
    let mut host = host.split('/').next().unwrap_or_default();
    if let Some(pos) = host.rfind(':') {
        if (host.starts_with('[') && host[..pos].ends_with(']'))
            || host.find(':') == Some(pos)
            || has_port
        {
            host = &host[..pos];
        }
        host = host.trim_matches(['[', ']']);
    }
    host.split(".$").next().unwrap_or_default().into()
}
