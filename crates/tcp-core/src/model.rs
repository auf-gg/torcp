//! Shared domain types used by every crate (core parsers, the tor runtime and the GUI).
//!
//! These mirror the Delphi records in `source/Main.pas` (`TRouterInfo`, `TCircuitInfo`,
//! `TStreamInfo`, `TGeoIpInfo`, ...) and the enums/sets in `source/ConstData.pas`.
//! Keep this file the single source of truth for cross-crate data shapes; extend it
//! rather than redefining equivalents elsewhere.

use std::net::{Ipv4Addr, Ipv6Addr};
use std::time::SystemTime;

use bitflags::bitflags;
use serde::{Deserialize, Serialize};

/// Relay fingerprint: 40 upper-case hex characters (`TRouterInfo` dictionary key).
pub type RouterId = String;
/// Control-port circuit / stream identifiers are opaque decimal strings.
pub type CircuitId = String;
pub type StreamId = String;
/// Index into [`COUNTRY_CODES`]; [`DEFAULT_COUNTRY_ID`] means "unknown" (`??`).
/// In-memory only: anything persisted (caches, settings) stores the two-letter code,
/// never the index, so reordering the table cannot corrupt saved data.
pub type CountryId = u8;

pub const MAX_COUNTRIES: usize = 252;
pub const DEFAULT_COUNTRY_ID: CountryId = 249;

/// `CountryCodes` from ConstData.pas. Order matters: indices are persisted (filters, caches).
pub const COUNTRY_CODES: [&str; MAX_COUNTRIES] = [
    "au", "at", "az", "ax", "al", "dz", "as", "ai", "ao", "ad", "aq", "ag", "ar", "am", "aw",
    "af", "bs", "bd", "bb", "bh", "bz", "by", "be", "bj", "bm", "bg", "bo", "bq", "ba", "bw",
    "br", "io", "bn", "bf", "bi", "bt", "vu", "va", "gb", "hu", "ve", "vg", "vi", "um", "tl",
    "vn", "ga", "gy", "ht", "gm", "gh", "gp", "gt", "gf", "gn", "gw", "de", "gg", "gi", "hn",
    "hk", "ps", "gd", "gl", "gr", "ge", "gu", "dk", "cd", "je", "dj", "dm", "do", "eg", "zm",
    "zw", "ye", "il", "in", "id", "jo", "iq", "ir", "ie", "is", "es", "it", "cv", "kz", "kh",
    "cm", "ca", "qa", "ke", "cy", "kg", "ki", "cn", "kp", "cc", "co", "km", "cr", "ci", "cu",
    "kw", "cw", "la", "lv", "ls", "lr", "lb", "ly", "lt", "li", "lu", "mu", "mr", "mg", "yt",
    "mo", "mk", "mw", "my", "ml", "mv", "mt", "ma", "mq", "mh", "mx", "fm", "mz", "md", "mc",
    "mn", "ms", "mm", "na", "nr", "np", "ne", "ng", "nl", "ni", "nu", "nz", "nc", "no", "ae",
    "om", "bv", "im", "nf", "cx", "ky", "ck", "pn", "sh", "pk", "pw", "pa", "pg", "py", "pe",
    "pl", "pt", "pr", "cg", "kr", "re", "ru", "rw", "ro", "eh", "sv", "ws", "sm", "st", "sa",
    "sz", "mp", "sc", "bl", "sn", "mf", "pm", "vc", "kn", "lc", "rs", "sg", "sx", "sy", "sk",
    "si", "sb", "so", "sd", "sr", "us", "sl", "tj", "tw", "th", "tz", "tc", "tg", "tk", "to",
    "tt", "tv", "tn", "tm", "tr", "ug", "uz", "ua", "wf", "uy", "fo", "fj", "ph", "fi", "fk",
    "fr", "pf", "tf", "hm", "hr", "cf", "td", "me", "cz", "cl", "ch", "se", "sj", "lk", "ec",
    "gq", "er", "ee", "et", "za", "gs", "ss", "jm", "jp", "??", "eu", "ap",
];

/// Country index for a lower-case two-letter code, or `None`.
pub fn country_id(code: &str) -> Option<CountryId> {
    let code = code.trim().to_ascii_lowercase();
    COUNTRY_CODES.iter().position(|c| *c == code).map(|i| i as CountryId)
}

pub fn country_code(id: CountryId) -> &'static str {
    COUNTRY_CODES.get(id as usize).copied().unwrap_or("??")
}

/// `TNodeType`. Discriminants match the Delphi `*_ID` constants (persisted).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum NodeType {
    None = 0,
    Entry = 1,
    Middle = 2,
    Exit = 3,
    Exclude = 4,
    Favorites = 5,
    FallbackDir = 7,
}

bitflags! {
    /// `TNodeTypes` (set of TNodeType).
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
    pub struct NodeTypes: u8 {
        const ENTRY = 1 << 0;
        const MIDDLE = 1 << 1;
        const EXIT = 1 << 2;
        const EXCLUDE = 1 << 3;
        const FAVORITES = 1 << 4;
        const FALLBACK_DIR = 1 << 5;
    }
}

impl From<NodeType> for NodeTypes {
    fn from(t: NodeType) -> Self {
        match t {
            NodeType::None => NodeTypes::empty(),
            NodeType::Entry => NodeTypes::ENTRY,
            NodeType::Middle => NodeTypes::MIDDLE,
            NodeType::Exit => NodeTypes::EXIT,
            NodeType::Exclude => NodeTypes::EXCLUDE,
            NodeType::Favorites => NodeTypes::FAVORITES,
            NodeType::FallbackDir => NodeTypes::FALLBACK_DIR,
        }
    }
}

/// `TAddressType`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum AddressType {
    #[default]
    None,
    IPv4,
    IPv6,
    IPv4Cidr,
    IPv6Cidr,
}

/// `TNodeDataType`: how an entry of a node list (EntryNodes, ExcludeNodes, ...) is expressed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum NodeDataType {
    #[default]
    None,
    Hash,
    IPv4,
    IPv4Cidr,
    /// Country code in curly braces, e.g. `{de}`.
    Code,
}

/// `TListType`: what a multi-line list control contains (drives validation/sorting).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum ListType {
    #[default]
    None,
    Host,
    Hash,
    Policy,
    Bridge,
    Node,
    Socket,
    Transport,
    FallbackDir,
}

bitflags! {
    /// `TRouterFlags`: consensus flags of a relay.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
    pub struct RouterFlags: u16 {
        const AUTHORITY = 1 << 0;
        const BAD_EXIT = 1 << 1;
        const EXIT = 1 << 2;
        const FAST = 1 << 3;
        const GUARD = 1 << 4;
        const HSDIR = 1 << 5;
        const STABLE = 1 << 6;
        const V2DIR = 1 << 7;
        const BRIDGE = 1 << 8;
        const RELAY = 1 << 9;
        const MIDDLE_ONLY = 1 << 10;
        const NO_BRIDGE_RELAY = 1 << 11;
    }
}

bitflags! {
    /// `TRouterInfo.Params`: derived per-relay properties (`ROUTER_*` constants, persisted).
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
    pub struct RouterParams: u16 {
        const MIDDLE_ONLY = 1;
        const BAD_EXIT = 2;
        const NOT_RECOMMENDED = 4;
        const UNSTABLE = 8;
        const HS_DIR = 16;
        const REACHABLE_IPV6 = 32;
        const AUTHORITY = 64;
        const SUPPORT_CONFLUX = 128;
        const ALIVE = 256;
        const BRIDGE = 512;
    }
}

/// `TRouterInfo`: one relay (or bridge) as known from consensus + descriptors.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct RouterInfo {
    pub name: String,
    pub ipv4: Option<Ipv4Addr>,
    pub ipv6: Option<Ipv6Addr>,
    pub ipv4_port: u16,
    pub ipv6_port: u16,
    pub flags: RouterFlags,
    pub version: String,
    /// Consensus weight / measured bandwidth in KB/s as shown in the "Weight" column.
    pub bandwidth: u32,
    pub params: RouterParams,
}

/// Bridge origin (`TBridgeInfo.Kind`): `BRIDGE_RELAY` / `BRIDGE_NATIVE`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum BridgeKind {
    #[default]
    Relay,
    Native,
}

/// `TBridgeInfo`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct BridgeInfo {
    pub router: RouterInfo,
    pub kind: BridgeKind,
    pub source: String,
    pub transport: String,
    pub params: String,
}

/// Port probe result stored per address (`TPortInfo`). `value` uses `PORT_*` semantics.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct PortInfo {
    pub port: u16,
    pub state: PortState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum PortState {
    Fake,
    Dead,
    #[default]
    None,
    Alive,
}

/// Ping value: `None` = not measured (`PING_NONE`), `Some(-1)`-style dead is [`Ping::Dead`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum Ping {
    #[default]
    None,
    Dead,
    Ms(u16),
}

/// `TGeoIpInfo`: per-IP cache of country, ping and probed ports (persisted network cache).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GeoIpInfo {
    pub country: CountryId,
    pub ping: Ping,
    pub ports: Vec<PortInfo>,
}

impl Default for GeoIpInfo {
    /// Unknown country (`??`), not index 0 (which is `au`).
    fn default() -> Self {
        Self { country: DEFAULT_COUNTRY_ID, ping: Ping::None, ports: Vec::new() }
    }
}

/// `TFilterInfo`: per-country row of the "Filter" tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FilterInfo {
    pub country: CountryId,
    pub node_types: NodeTypes,
}

impl Default for FilterInfo {
    fn default() -> Self {
        Self { country: DEFAULT_COUNTRY_ID, node_types: NodeTypes::empty() }
    }
}

/// Control-port circuit purposes (`CircuitPurposes` in ConstData.pas).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum CircuitPurpose {
    #[default]
    General,
    HsClientHsDir,
    HsClientIntro,
    HsClientRend,
    HsServiceHsDir,
    HsServiceIntro,
    HsServiceRend,
    HsVanguards,
    PathBiasTesting,
    Testing,
    CircuitPadding,
    MeasureTimeout,
    Controller,
    ConfluxLinked,
    ConfluxUnlinked,
    /// A purpose this build does not know (newer tor). Delphi: `PurposeID = -1`.
    Unknown,
}

impl CircuitPurpose {
    pub const ALL: [(&'static str, CircuitPurpose); 15] = [
        ("GENERAL", Self::General),
        ("HS_CLIENT_HSDIR", Self::HsClientHsDir),
        ("HS_CLIENT_INTRO", Self::HsClientIntro),
        ("HS_CLIENT_REND", Self::HsClientRend),
        ("HS_SERVICE_HSDIR", Self::HsServiceHsDir),
        ("HS_SERVICE_INTRO", Self::HsServiceIntro),
        ("HS_SERVICE_REND", Self::HsServiceRend),
        ("HS_VANGUARDS", Self::HsVanguards),
        ("PATH_BIAS_TESTING", Self::PathBiasTesting),
        ("TESTING", Self::Testing),
        ("CIRCUIT_PADDING", Self::CircuitPadding),
        ("MEASURE_TIMEOUT", Self::MeasureTimeout),
        ("CONTROLLER", Self::Controller),
        ("CONFLUX_LINKED", Self::ConfluxLinked),
        ("CONFLUX_UNLINKED", Self::ConfluxUnlinked),
    ];

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.iter().find(|(k, _)| *k == s).map(|(_, v)| *v)
    }

    pub fn as_str(self) -> &'static str {
        Self::ALL.iter().find(|(_, v)| *v == self).map(|(k, _)| *k).unwrap_or("UNKNOWN")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CircuitStatus {
    Launched,
    Built,
    GuardWait,
    Extended,
    Failed,
    Closed,
}

impl CircuitStatus {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "LAUNCHED" => Self::Launched,
            "BUILT" => Self::Built,
            "GUARD_WAIT" => Self::GuardWait,
            "EXTENDED" => Self::Extended,
            "FAILED" => Self::Failed,
            "CLOSED" => Self::Closed,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum StreamPurpose {
    DirFetch,
    DirUpload,
    DirPortTest,
    DnsRequest,
    #[default]
    User,
}

impl StreamPurpose {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "DIR_FETCH" => Self::DirFetch,
            "DIR_UPLOAD" => Self::DirUpload,
            "DIRPORT_TEST" => Self::DirPortTest,
            "DNS_REQUEST" => Self::DnsRequest,
            "USER" => Self::User,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum StreamStatus {
    New,
    NewResolve,
    Remap,
    SentConnect,
    SentResolve,
    Succeeded,
    Failed,
    Closed,
    Detached,
    ControllerWait,
    XoffSent,
    XoffRecv,
    XonSent,
    XonRecv,
}

impl StreamStatus {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "NEW" => Self::New,
            "NEWRESOLVE" => Self::NewResolve,
            "REMAP" => Self::Remap,
            "SENTCONNECT" => Self::SentConnect,
            "SENTRESOLVE" => Self::SentResolve,
            "SUCCEEDED" => Self::Succeeded,
            "FAILED" => Self::Failed,
            "CLOSED" => Self::Closed,
            "DETACHED" => Self::Detached,
            "CONTROLLER_WAIT" => Self::ControllerWait,
            "XOFF_SENT" => Self::XoffSent,
            "XOFF_RECV" => Self::XoffRecv,
            "XON_SENT" => Self::XonSent,
            "XON_RECV" => Self::XonRecv,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum ClientProtocol {
    Socks4,
    Socks5,
    Trans,
    Natd,
    Dns,
    HttpConnect,
    Metrics,
    #[default]
    Unknown,
}

impl ClientProtocol {
    pub fn parse(s: &str) -> Self {
        match s {
            "SOCKS4" => Self::Socks4,
            "SOCKS5" => Self::Socks5,
            "TRANS" => Self::Trans,
            "NATD" => Self::Natd,
            "DNS" => Self::Dns,
            "HTTPCONNECT" => Self::HttpConnect,
            "METRICS" => Self::Metrics,
            _ => Self::Unknown,
        }
    }
}

bitflags! {
    /// `TBuildFlags` from CIRC events (`BUILD_FLAGS=`).
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
    pub struct BuildFlags: u8 {
        const ONE_HOP = 1 << 0;
        const INTERNAL = 1 << 1;
        const NEED_CAPACITY = 1 << 2;
        const NEED_UPTIME = 1 << 3;
    }
}

bitflags! {
    /// `CF_*` display/filter flags of a circuit (Circuits tab filter menu, persisted mask).
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
    pub struct CircuitFlags: u32 {
        const EXIT = 1;
        const INTERNAL = 2;
        const CONFLUX_LINKED = 4;
        const CONFLUX_UNLINKED = 8;
        const DIR_REQUEST = 16;
        const HIDDEN_SERVICE = 32;
        const VANGUARDS = 64;
        const REND = 128;
        const INTRO = 256;
        const CLIENT = 512;
        const SERVICE = 1024;
        const MEASURE_TIMEOUT = 2048;
        const CIRCUIT_PADDING = 4096;
        const TESTING = 8192;
        const PATH_BIAS_TESTING = 16384;
        const CONTROLLER = 32768;
        const OTHER = 65536;
    }
}

/// `TCircuitInfo`.
#[derive(Debug, Clone, PartialEq)]
pub struct CircuitInfo {
    pub build_flags: BuildFlags,
    pub purpose: CircuitPurpose,
    pub streams: u32,
    /// Relay fingerprints along the path, entry first.
    pub nodes: Vec<RouterId>,
    /// `TIME_CREATED` from the CIRC event; `None` when tor did not report it.
    pub created: Option<SystemTime>,
    pub bytes_read: u64,
    pub bytes_written: u64,
    pub flags: CircuitFlags,
}

/// `TStreamInfo`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamInfo {
    pub circuit_id: CircuitId,
    pub target: String,
    pub source_addr: String,
    pub dest_addr: String,
    pub purpose: StreamPurpose,
    pub protocol: ClientProtocol,
    pub bytes_read: u64,
    pub bytes_written: u64,
}

/// One second of traffic (`TSpeedData`), bytes per second.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SpeedSample {
    pub down: u32,
    pub up: u32,
}

/// `TScanType`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum ScanType {
    #[default]
    None,
    Ping,
    Alive,
    Both,
}

/// `TScanPurpose`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum ScanPurpose {
    #[default]
    None,
    New,
    Failed,
    UserBridges,
    UserFallbackDirs,
    All,
    NewAndFailed,
    NewAndAlive,
    NewAndBridges,
    Bridges,
    Guards,
    Alive,
    NewBridges,
    Auto,
    Selected,
}

/// `THostType`, returned by host validation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HostType {
    Domain,
    IPv4,
    IPv6,
    Root,
}

/// `TIPRangeType`; `None` queries membership in any reserved range.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IpRangeType {
    None,
    Any,
    Loopback,
    Private,
    Doc,
    LinkLocal,
    Benchmark,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TargetType {
    Normal,
    Exit,
    Onion,
}

/// Parsed `TBridge`; the address type is represented by `IpAddr`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bridge {
    pub ip: std::net::IpAddr,
    pub port: u16,
    pub hash: String,
    pub transport: String,
    pub params: String,
}

/// Parsed `TFallbackDir`.
#[derive(Debug, Clone, PartialEq)]
pub struct FallbackDir {
    pub hash: String,
    pub ipv4: Ipv4Addr,
    pub ipv6: Option<Ipv6Addr>,
    pub ipv4_port: u16,
    pub ipv6_port: u16,
    pub dir_port: u16,
    pub weight: f64,
}

/// Control-protocol targets retain the opaque port text, as Delphi did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub target_type: TargetType,
    pub hostname: String,
    pub port: String,
    pub hash: String,
    pub dollar_hash: bool,
}
