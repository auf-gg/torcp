//! Constants and static tables from `ConstData.pas` and defaults from `Main.FormCreate`.

use crate::model::IpRangeType;
pub use crate::model::{COUNTRY_CODES, DEFAULT_COUNTRY_ID, MAX_COUNTRIES};

pub const BR: &str = "\r\n";
pub const TAB: &str = "\t";
pub const SELECT_CHAR: char = '★';
pub const FAVERR_CHAR: char = '☆';
pub const BOTH_CHAR: char = '✿';
pub const EXCLUDE_CHAR: char = '✖';
pub const NONE_CHAR: char = '-';
pub const INFINITY_CHAR: char = '∞';
pub const BRIDGES_BOT: &str = "GetBridgesBot";
pub const BRIDGES_EMAIL: &str = "bridges@torproject.org";
pub const BRIDGES_SITE: &str = "https://bridges.torproject.org/bridges";
pub const CHECK_URL: &str = "https://check.torproject.org";
pub const DOWNLOAD_URL: &str = "https://www.torproject.org/download/languages";
pub const METRICS_URL: &str = "https://metrics.torproject.org/rs.html";
pub const GITHUB_URL: &str = "https://github.com/abysshint/tor-control-panel";
pub const DEFAULT_ENTRY_COUNTRIES: &str =
    "{bg},{ch},{cz},{de},{fi},{fr},{gb},{hr},{lt},{lu},{nl},{no},{pl},{ro},{se}";
pub const DEFAULT_MIDDLE_COUNTRIES: &str = "{at},{bg},{ch},{cz},{de},{dk},{fi},{fr},{gb},{hr},{hu},{it},{lt},{lu},{md},{nl},{no},{pl},{ro},{se}";
pub const DEFAULT_EXIT_COUNTRIES: &str = "{at},{ch},{de},{fr},{lu},{nl},{no},{pl},{ro},{se}";
pub const DEFAULT_ROUTERS_FILTER_DATA: &str = "15;-1;739;-1;10;0;0;0;";
pub const DEFAULT_CUSTOM_EXIT_POLICY: &str = "accept *:80,accept *:443,reject *:*";
pub const DEFAULT_ALLOWED_PORTS: &str = "80,443";
pub const DEFAULT_PORT: &str = "80";
pub const LOOPBACK_ADDRESS: &str = "127.0.0.1";
pub const CURRENT_CONFIG_VERSION: u32 = 17;
pub const MAX_SPEED_DATA_LENGTH: usize = 24 * 60 * 60;
pub const BUFSIZE: usize = 1024 * 1024;
pub const MAX_TOTALS: usize = 7;
pub const MAX_URLS_TO_OPEN: usize = 10;
pub const CIRCUIT_FILTER_DEFAULT: u32 = 262143;
pub const CIRCUIT_FILTER_MAX: u32 = 262143;
pub const ROUTER_FILTER_DEFAULT: u32 = 15;
pub const ROUTER_FILTER_MAX: u32 = 15;
pub const SHOW_NODES_FILTER_DEFAULT: u32 = 739;
pub const SHOW_NODES_FILTER_MAX: u32 = 16352;
pub const TPL_MENU_DEFAULT: u32 = 7;
pub const TPL_MENU_MAX: u32 = 7;
pub const L1_NUM_GUARDS: u32 = 2;
pub const L2_NUM_GUARDS: u32 = 4;
pub const L3_NUM_GUARDS: u32 = 8;
pub const PLOT_INTERVALS: [u32; 9] = [60, 300, 900, 1800, 3600, 10800, 21600, 43200, 86400];
pub const BRIDGE_DISTRIBUTIONS: [&str; 5] = ["any", "https", "email", "settings", "none"];
pub const LOG_LEVELS: [&str; 5] = ["debug", "info", "notice", "warn", "err"];
pub const POLICY_TYPES: [&str; 4] = ["accept", "reject", "accept6", "reject6"];
pub const MASK_TYPES: [&str; 4] = ["*", "*4", "*6", "private"];
pub const GEO_IP_DIRS: [&str; 4] = [
    "%UserDir%",
    "%ProgramDir%/Data/",
    "%ProgramDir%/Data/Tor/",
    "%ProgramDir%/",
];
pub const TRANSPORT_DIRS: [&str; 4] = [
    "%ProgramDir%/Tor/Pluggable_Transports/",
    "%ProgramDir%/Tor/PluggableTransports/",
    "%ProgramDir%/Tor/",
    "%ProgramDir%/",
];
pub const TOR_DIRS: [&str; 2] = ["%ProgramDir%/Tor/", "%ProgramDir%/"];

pub const RESERVED_RANGES: [(&str, IpRangeType); 20] = [
    ("0.0.0.0/8", IpRangeType::Any),
    ("10.0.0.0/8", IpRangeType::Private),
    ("127.0.0.0/8", IpRangeType::Loopback),
    ("100.64.0.0/10", IpRangeType::Private),
    ("169.254.0.0/16", IpRangeType::LinkLocal),
    ("172.16.0.0/12", IpRangeType::Private),
    ("192.168.0.0/16", IpRangeType::Private),
    ("192.0.2.0/24", IpRangeType::Doc),
    ("198.18.0.0/15", IpRangeType::Benchmark),
    ("198.51.100.0/24", IpRangeType::Doc),
    ("203.0.113.0/24", IpRangeType::Doc),
    ("233.252.0.0/24", IpRangeType::Doc),
    ("::/128", IpRangeType::Any),
    ("::1/128", IpRangeType::Loopback),
    ("2001:2::/48", IpRangeType::Benchmark),
    ("2001:db8::/32", IpRangeType::Doc),
    ("3fff::/20", IpRangeType::Doc),
    ("fc00::/7", IpRangeType::Private),
    ("fe80::/10", IpRangeType::LinkLocal),
    ("fec0::/10", IpRangeType::Private),
];

/// The dictionary is deliberately case-sensitive, unlike the torrc option index.
pub const TOR_DEFAULTS: [(&str, &str); 26] = [
    ("MaxCircuitDirtiness", "600"),
    ("SocksTimeout", "120"),
    ("CircuitBuildTimeout", "60"),
    ("NewCircuitPeriod", "30"),
    ("MaxClientCircuitsPending", "32"),
    ("AvoidDiskWrites", "0"),
    ("TrackHostExitsExpire", "1800"),
    ("LearnCircuitBuildTimeout", "1"),
    ("SafeLogging", "1"),
    ("UseBridges", "0"),
    ("BridgeDistribution", "any"),
    ("DirCache", "1"),
    ("Nickname", "Unnamed"),
    ("PublishServerDescriptor", "1"),
    ("DirReqStatistics", "1"),
    ("HiddenServiceStatistics", "1"),
    ("EnforceDistinctSubnets", "1"),
    ("AssumeReachable", "0"),
    ("StrictNodes", "0"),
    ("ConnectionPadding", "auto"),
    ("ReducedConnectionPadding", "0"),
    ("CircuitPadding", "1"),
    ("ReducedCircuitPadding", "0"),
    ("DisableNetwork", "0"),
    ("ConfluxEnabled", "auto"),
    ("ConfluxClientUX", "throughput"),
];

pub const CIRCUIT_PURPOSES: [(&str, i32); 15] = [
    ("GENERAL", 0),
    ("HS_CLIENT_HSDIR", 1),
    ("HS_CLIENT_INTRO", 2),
    ("HS_CLIENT_REND", 3),
    ("HS_SERVICE_HSDIR", 4),
    ("HS_SERVICE_INTRO", 5),
    ("HS_SERVICE_REND", 6),
    ("HS_VANGUARDS", 7),
    ("PATH_BIAS_TESTING", 8),
    ("TESTING", 9),
    ("CIRCUIT_PADDING", 10),
    ("MEASURE_TIMEOUT", 11),
    ("CONTROLLER", 38),
    ("CONFLUX_LINKED", 39),
    ("CONFLUX_UNLINKED", 40),
];
pub const CIRCUIT_STATUSES: [(&str, i32); 6] = [
    ("LAUNCHED", 12),
    ("BUILT", 13),
    ("GUARD_WAIT", 14),
    ("EXTENDED", 15),
    ("FAILED", 16),
    ("CLOSED", 17),
];
pub const CIRCUIT_STATUSES_MINOR: [(&str, i32); 2] =
    [("PURPOSE_CHANGED", 46), ("CANNIBALIZED", 47)];
pub const STREAM_PURPOSES: [(&str, i32); 5] = [
    ("DIR_FETCH", 26),
    ("DIR_UPLOAD", 27),
    ("DIRPORT_TEST", 28),
    ("DNS_REQUEST", 29),
    ("USER", 30),
];
pub const STREAM_STATUSES: [(&str, i32); 14] = [
    ("NEW", 18),
    ("NEWRESOLVE", 19),
    ("REMAP", 20),
    ("SENTCONNECT", 21),
    ("SENTRESOLVE", 22),
    ("SUCCEEDED", 23),
    ("FAILED", 16),
    ("CLOSED", 17),
    ("DETACHED", 24),
    ("CONTROLLER_WAIT", 25),
    ("XOFF_SENT", 41),
    ("XOFF_RECV", 42),
    ("XON_SENT", 43),
    ("XON_RECV", 44),
];
pub const CLIENT_PROTOCOLS: [(&str, i32); 8] = [
    ("SOCKS4", 31),
    ("SOCKS5", 32),
    ("TRANS", 33),
    ("NATD", 34),
    ("DNS", 35),
    ("HTTPCONNECT", 36),
    ("METRICS", 45),
    ("UNKNOWN", 37),
];
pub const DEFAULT_GRID_SORT_DATA: [(i32, i32); 10] = [
    (1, 2),
    (1, 3),
    (2, 2),
    (2, 6),
    (3, 2),
    (3, 0),
    (4, 2),
    (4, 0),
    (8, 2),
    (8, 0),
];
pub const DEFAULT_MEMO_SORT_DATA: [(i32, i32); 5] = [(1, 0), (2, 1), (3, 1), (5, 1), (4, 1)];

// Persisted identifiers and masks retain their Delphi numeric values.
pub const VG_AUTO: i32 = 0;
pub const VG_L2: i32 = 1;
pub const VG_L3: i32 = 2;
pub const VG_L2_L3: i32 = 3;
pub const STOP_NORMAL: i32 = 0;
pub const STOP_CONFIG_ERROR: i32 = 1;
pub const STOP_AUTH_ERROR: i32 = 2;
pub const STOP_HALT: i32 = 3;
pub const EXIT_NORMAL: i32 = 0;
pub const EXIT_INVALID_CONFIG_VERSION: i32 = 1;
pub const LP_OPTIONS: i32 = 0;
pub const LP_LOG: i32 = 1;
pub const LP_STATUS: i32 = 2;
pub const LP_CIRCUITS: i32 = 3;
pub const LP_ROUTERS: i32 = 4;
pub const TOTAL_RELAYS: i32 = 0;
pub const TOTAL_GUARDS: i32 = 1;
pub const TOTAL_EXITS: i32 = 2;
pub const TOTAL_PING_SUM: i32 = 3;
pub const TOTAL_PING_COUNTS: i32 = 4;
pub const TOTAL_ALIVES: i32 = 5;
pub const TOTAL_BRIDGES: i32 = 6;
pub const SORT_DATA_TYPE: i32 = 0;
pub const SORT_DATA_COL: i32 = 1;
pub const SORT_NONE: i32 = 0;
pub const SORT_ASC: i32 = 1;
pub const SORT_DESC: i32 = 2;
pub const PRIORITY_BY_ORDER: i32 = 0;
pub const PRIORITY_BANDWIDTH: i32 = 1;
pub const PRIORITY_BALANCED: i32 = 0;
pub const PRIORITY_WEIGHT: i32 = 1;
pub const PRIORITY_PING: i32 = 2;
pub const PRIORITY_RANDOM: i32 = 3;
pub const PRIORITY_THROUGHPUT: i32 = 0;
pub const PRIORITY_LATENCY: i32 = 1;
pub const UNIQUE_TYPE_NONE: i32 = 0;
pub const UNIQUE_TYPE_HASH: i32 = 1;
pub const UNIQUE_TYPE_IP: i32 = 2;
pub const UNIQUE_TYPE_CIDR_24: i32 = 3;
pub const UNIQUE_TYPE_CIDR_16: i32 = 4;
pub const UNIQUE_TYPE_CIDR_8: i32 = 5;
pub const UNIQUE_TYPE_COUNTRY: i32 = 6;
pub const CONFLUX_TYPE_AUTO: i32 = 0;
pub const CONFLUX_TYPE_ENABLED: i32 = 1;
pub const CONFLUX_TYPE_DISABLED: i32 = 2;
pub const BRIDGE_RELAY: i32 = 0;
pub const BRIDGE_NATIVE: i32 = 1;
pub const BRIDGES_TYPE_BUILTIN: i32 = 0;
pub const BRIDGES_TYPE_USER: i32 = 1;
pub const BRIDGES_TYPE_FILE: i32 = 2;
pub const BRIDGE_FILE_FORMAT_AUTO: i32 = 0;
pub const BRIDGE_FILE_FORMAT_COMPAT: i32 = 1;
pub const BRIDGE_FILE_FORMAT_NORMAL: i32 = 2;
pub const REQUEST_TYPE_VANILLA: i32 = 1;
pub const REQUEST_TYPE_OBFUSCATED: i32 = 2;
pub const REQUEST_TYPE_WEBTUNNEL: i32 = 3;
pub const FALLBACK_TYPE_BUILTIN: i32 = 0;
pub const FALLBACK_TYPE_USER: i32 = 1;
pub const TRANSPORT_CLIENT: i32 = 0;
pub const TRANSPORT_SERVER: i32 = 1;
pub const TRANSPORT_BOTH: i32 = 2;
pub const CONTROL_AUTH_COOKIE: i32 = 0;
pub const CONTROL_AUTH_PASSWORD: i32 = 1;
pub const MINIMIZE_ON_NONE: i32 = 0;
pub const MINIMIZE_ON_ALL: i32 = 1;
pub const MINIMIZE_ON_CLOSE: i32 = 2;
pub const MINIMIZE_ON_STARTUP: i32 = 3;
pub const PROXY_TYPE_SOCKS4: i32 = 0;
pub const PROXY_TYPE_SOCKS5: i32 = 1;
pub const PROXY_TYPE_HTTPS: i32 = 2;
pub const FILTER_TYPE_NONE: i32 = 0;
pub const FILTER_TYPE_COUNTRIES: i32 = 1;
pub const FILTER_TYPE_FAVORITES: i32 = 2;
pub const COUNTRY_TYPE_ALL: i32 = -1;
pub const COUNTRY_TYPE_FILTER: i32 = -2;
pub const NL_TYPE_ENTRY: i32 = 0;
pub const NL_TYPE_MIDDLE: i32 = 1;
pub const NL_TYPE_EXIT: i32 = 2;
pub const NL_TYPE_EXLUDE: i32 = 3;
pub const SERVER_MODE_NONE: i32 = 0;
pub const SERVER_MODE_RELAY: i32 = 1;
pub const SERVER_MODE_EXIT: i32 = 2;
pub const SERVER_MODE_BRIDGE: i32 = 3;
pub const HS_VERSION_3: i32 = 0;
pub const HS_STATE_ENABLED: i32 = 0;
pub const HS_STATE_DISABLED: i32 = 1;
pub const PT_STATE_AUTO: i32 = 0;
pub const PT_STATE_ENABLED: i32 = 1;
pub const PT_STATE_DISABLED: i32 = 2;
pub const AUTOSCAN_AUTO: i32 = 0;
pub const AUTOSCAN_NEW_AND_FAILED: i32 = 1;
pub const AUTOSCAN_NEW_AND_ALIVE: i32 = 2;
pub const AUTOSCAN_NEW_AND_BRIDGES: i32 = 3;
pub const AUTOSCAN_NEW: i32 = 4;
pub const AUTOSEL_SCAN_DISABLED: i32 = 0;
pub const AUTOSEL_SCAN_ANY: i32 = 1;
pub const AUTOSEL_SCAN_FULL: i32 = 2;
pub const AUTOSEL_SCAN_PARTIAL: i32 = 3;
pub const AUTOSEL_SCAN_NEW: i32 = 4;
pub const CONTROL_TYPE_MEMO: i32 = 0;
pub const CONTROL_TYPE_GRID: i32 = 1;
pub const PING_DEAD: i32 = -1;
pub const PING_NONE: i32 = 0;
pub const PORT_FAKE: i32 = -2;
pub const PORT_DEAD: i32 = -1;
pub const PORT_NONE: i32 = 0;
pub const PORT_ALIVE: i32 = 1;
pub const GRID_FILTER: i32 = 1;
pub const GRID_ROUTERS: i32 = 2;
pub const GRID_CIRCUITS: i32 = 3;
pub const GRID_STREAMS: i32 = 4;
pub const GRID_HS: i32 = 5;
pub const GRID_HS_PORTS: i32 = 6;
pub const GRID_CIRC_INFO: i32 = 7;
pub const GRID_STREAMS_INFO: i32 = 8;
pub const GRID_TRANSPORTS: i32 = 9;
pub const MEMO_NONE: i32 = 0;
pub const MEMO_BRIDGES: i32 = 1;
pub const MEMO_MY_FAMILY: i32 = 2;
pub const MEMO_TRACK_HOST_EXITS: i32 = 3;
pub const MEMO_FALLBACK_DIRS: i32 = 4;
pub const MEMO_NODES_LIST: i32 = 5;
pub const MEMO_EXIT_POLICY: i32 = 6;
pub const EXTRACT_PREVIEW: i32 = 0;
pub const EXTRACT_IPV4_PORT: i32 = 1;
pub const EXTRACT_IPV4_ADDR: i32 = 2;
pub const EXTRACT_IPV6_ADDR: i32 = 3;
pub const EXTRACT_HASH: i32 = 4;
pub const EXTRACT_IPV4_BRIDGE: i32 = 5;
pub const EXTRACT_IPV6_BRIDGE: i32 = 6;
pub const EXTRACT_FALLBACK_DIR: i32 = 7;
pub const EXTRACT_NICKNAME: i32 = 8;
pub const EXTRACT_COUNTRY_CODE: i32 = 9;
pub const EXTRACT_CSV: i32 = 10;
pub const EXTRACT_IPV4_SOCKET: i32 = 11;
pub const EXTRACT_IPV6_SOCKET: i32 = 12;
pub const EXTRACT_HOST: i32 = 13;
pub const EXTRACT_HOST_SOCKET: i32 = 14;
pub const EXTRACT_HOST_ROOT: i32 = 15;
pub const EXTRACT_IPV4_CIDR: i32 = 16;
pub const EXTRACT_IPV4_COUNTRY_CODE: i32 = 17;
pub const EXTRACT_IPV6_COUNTRY_CODE: i32 = 18;
pub const EXTRACT_IPV6_PORT: i32 = 19;
pub const OPTION_FORMAT_IPV6: i32 = 1;
pub const OPTION_SORT: i32 = 2;
pub const OPTION_REMOVE_DUPLICATES: i32 = 3;
pub const OPTION_FORMAT_CODES: i32 = 4;
pub const OPTION_SHOW_FULL_MENU: i32 = 5;
pub const DELIM_AUTO: i32 = 0;
pub const DELIM_NEW_LINE: i32 = 1;
pub const DELIM_COMMA: i32 = 2;
pub const FILTER_ID: i32 = 0;
pub const FILTER_FLAG: i32 = 1;
pub const FILTER_NAME: i32 = 2;
pub const FILTER_TOTAL: i32 = 3;
pub const FILTER_GUARD: i32 = 4;
pub const FILTER_EXIT: i32 = 5;
pub const FILTER_BRIDGE: i32 = 6;
pub const FILTER_ALIVE: i32 = 7;
pub const FILTER_PING: i32 = 8;
pub const FILTER_ENTRY_NODES: i32 = 9;
pub const FILTER_MIDDLE_NODES: i32 = 10;
pub const FILTER_EXIT_NODES: i32 = 11;
pub const FILTER_EXCLUDE_NODES: i32 = 12;
pub const ROUTER_ID: i32 = 0;
pub const ROUTER_NAME: i32 = 1;
pub const ROUTER_ADDR_IPV4: i32 = 2;
pub const ROUTER_COUNTRY_FLAG: i32 = 3;
pub const ROUTER_COUNTRY_NAME: i32 = 4;
pub const ROUTER_ADDR_IPV6: i32 = 5;
pub const ROUTER_WEIGHT: i32 = 6;
pub const ROUTER_PORT: i32 = 7;
pub const ROUTER_VERSION: i32 = 8;
pub const ROUTER_PING: i32 = 9;
pub const ROUTER_FLAGS: i32 = 10;
pub const ROUTER_ENTRY_NODES: i32 = 11;
pub const ROUTER_MIDDLE_NODES: i32 = 12;
pub const ROUTER_EXIT_NODES: i32 = 13;
pub const ROUTER_EXCLUDE_NODES: i32 = 14;
pub const CIRC_ID: i32 = 0;
pub const CIRC_PURPOSE: i32 = 1;
pub const CIRC_FLAGS: i32 = 2;
pub const CIRC_PARAMS: i32 = 3;
pub const CIRC_BYTES_READ: i32 = 4;
pub const CIRC_BYTES_WRITTEN: i32 = 5;
pub const CIRC_STREAMS: i32 = 6;
pub const STREAMS_ID: i32 = 0;
pub const STREAMS_TARGET: i32 = 1;
pub const STREAMS_TRACK: i32 = 2;
pub const STREAMS_COUNT: i32 = 3;
pub const STREAMS_BYTES_READ: i32 = 4;
pub const STREAMS_BYTES_WRITTEN: i32 = 5;
pub const HS_NAME: i32 = 0;
pub const HS_VERSION: i32 = 1;
pub const HS_INTRO_POINTS: i32 = 2;
pub const HS_MAX_STREAMS: i32 = 3;
pub const HS_PORTS_DATA: i32 = 4;
pub const HS_PREVIOUS_NAME: i32 = 5;
pub const HS_STATE: i32 = 6;
pub const HSP_INTERFACE: i32 = 0;
pub const HSP_REAL_PORT: i32 = 1;
pub const HSP_VIRTUAL_PORT: i32 = 2;
pub const CIRC_INFO_ID: i32 = 0;
pub const CIRC_INFO_NAME: i32 = 1;
pub const CIRC_INFO_ADDR_IPV4: i32 = 2;
pub const CIRC_INFO_COUNTRY_FLAG: i32 = 3;
pub const CIRC_INFO_COUNTRY_NAME: i32 = 4;
pub const CIRC_INFO_ADDR_IPV6: i32 = 5;
pub const CIRC_INFO_WEIGHT: i32 = 6;
pub const CIRC_INFO_PING: i32 = 7;
pub const STREAMS_INFO_ID: i32 = 0;
pub const STREAMS_INFO_SOURCE_ADDR: i32 = 1;
pub const STREAMS_INFO_DEST_ADDR: i32 = 2;
pub const STREAMS_INFO_PURPOSE: i32 = 3;
pub const STREAMS_INFO_BYTES_READ: i32 = 4;
pub const STREAMS_INFO_BYTES_WRITTEN: i32 = 5;
pub const PT_TRANSPORTS: i32 = 0;
pub const PT_HANDLER: i32 = 1;
pub const PT_PARAMS: i32 = 2;
pub const PT_PARAMS_STATE: i32 = 3;
pub const PT_TYPE: i32 = 4;
pub const PT_STATE: i32 = 5;
pub const PT_FILENAME: i32 = 6;
pub const ROUTER_MIDDLE_ONLY: i32 = 1;
pub const ROUTER_BAD_EXIT: i32 = 2;
pub const ROUTER_NOT_RECOMMENDED: i32 = 4;
pub const ROUTER_UNSTABLE: i32 = 8;
pub const ROUTER_HS_DIR: i32 = 16;
pub const ROUTER_REACHABLE_IPV6: i32 = 32;
pub const ROUTER_AUTHORITY: i32 = 64;
pub const ROUTER_SUPPORT_CONFLUX: i32 = 128;
pub const ROUTER_ALIVE: i32 = 256;
pub const ROUTER_BRIDGE: i32 = 512;
pub const GENERAL: i32 = 0;
pub const HS_CLIENT_HSDIR: i32 = 1;
pub const HS_CLIENT_INTRO: i32 = 2;
pub const HS_CLIENT_REND: i32 = 3;
pub const HS_SERVICE_HSDIR: i32 = 4;
pub const HS_SERVICE_INTRO: i32 = 5;
pub const HS_SERVICE_REND: i32 = 6;
pub const HS_VANGUARDS: i32 = 7;
pub const PATH_BIAS_TESTING: i32 = 8;
pub const TESTING: i32 = 9;
pub const CIRCUIT_PADDING: i32 = 10;
pub const MEASURE_TIMEOUT: i32 = 11;
pub const CONTROLLER_CIRCUIT: i32 = 38;
pub const CONFLUX_LINKED: i32 = 39;
pub const CONFLUX_UNLINKED: i32 = 40;
pub const LAUNCHED: i32 = 12;
pub const BUILT: i32 = 13;
pub const GUARD_WAIT: i32 = 14;
pub const EXTENDED: i32 = 15;
pub const FAILED: i32 = 16;
pub const CLOSED: i32 = 17;
pub const NEW: i32 = 18;
pub const NEWRESOLVE: i32 = 19;
pub const REMAP: i32 = 20;
pub const SENTCONNECT: i32 = 21;
pub const SENTRESOLVE: i32 = 22;
pub const SUCCEEDED: i32 = 23;
pub const DETACHED: i32 = 24;
pub const CONTROLLER_WAIT: i32 = 25;
pub const XOFF_SENT: i32 = 41;
pub const XOFF_RECV: i32 = 42;
pub const XON_SENT: i32 = 43;
pub const XON_RECV: i32 = 44;
pub const DIR_FETCH: i32 = 26;
pub const DIR_UPLOAD: i32 = 27;
pub const DIRPORT_TEST: i32 = 28;
pub const DNS_REQUEST: i32 = 29;
pub const USER: i32 = 30;
pub const SOCKS4: i32 = 31;
pub const SOCKS5: i32 = 32;
pub const TRANS: i32 = 33;
pub const NATD: i32 = 34;
pub const DNS: i32 = 35;
pub const HTTPCONNECT: i32 = 36;
pub const UNKNOWN: i32 = 37;
pub const METRICS: i32 = 45;
pub const PURPOSE_CHANGED: i32 = 46;
pub const CANNIBALIZED: i32 = 47;
pub const FILTER_MODE_NONE: i32 = 0;
pub const FILTER_MODE_COUNTRIES: i32 = 1;
pub const FILTER_MODE_FAVORITES: i32 = 2;
pub const FILTER_BY_BRIDGE: i32 = 25;
pub const FILTER_BY_ALIVE: i32 = 26;
pub const FILTER_BY_TOTAL: i32 = 27;
pub const FILTER_BY_GUARD: i32 = 28;
pub const FILTER_BY_EXIT: i32 = 29;
pub const FILTER_BY_QUERY: i32 = 30;
pub const USER_QUERY_HASH: i32 = 0;
pub const USER_QUERY_NICKNAME: i32 = 1;
pub const USER_QUERY_IPV4: i32 = 2;
pub const USER_QUERY_IPV6: i32 = 3;
pub const USER_QUERY_IPV4_PORT: i32 = 4;
pub const USER_QUERY_IPV6_PORT: i32 = 5;
pub const USER_QUERY_VERSION: i32 = 6;
pub const USER_QUERY_PING: i32 = 7;
pub const USER_QUERY_TRANSPORT: i32 = 8;
pub const RF_CURRENT_TYPES: i32 = 0;
pub const RF_PREVIOUS_TYPES: i32 = 1;
pub const RF_NODE_TYPES: i32 = 2;
pub const RF_COUNTRY: i32 = 3;
pub const RF_WEIGHT: i32 = 4;
pub const RF_CURRENT_CUSTOM: i32 = 5;
pub const RF_PREVIOUS_CUSTOM: i32 = 6;
pub const RF_QUERY_TYPE: i32 = 7;
pub const RF_QUERY_TEXT: i32 = 8;
pub const NONE_ID: i32 = 0;
pub const ENTRY_ID: i32 = 1;
pub const MIDDLE_ID: i32 = 2;
pub const EXIT_ID: i32 = 3;
pub const EXCLUDE_ID: i32 = 4;
pub const FAVORITES_ID: i32 = 5;
pub const BRIDGES_ID: i32 = 6;
pub const FALLBACK_DIR_ID: i32 = 7;
pub const CF_EXIT: i32 = 1;
pub const CF_INTERNAL: i32 = 2;
pub const CF_CONFLUX_LINKED: i32 = 4;
pub const CF_CONFLUX_UNLINKED: i32 = 8;
pub const CF_DIR_REQUEST: i32 = 16;
pub const CF_HIDDEN_SERVICE: i32 = 32;
pub const CF_VANGUARDS: i32 = 64;
pub const CF_REND: i32 = 128;
pub const CF_INTRO: i32 = 256;
pub const CF_CLIENT: i32 = 512;
pub const CF_SERVICE: i32 = 1024;
pub const CF_MEASURE_TIMEOUT: i32 = 2048;
pub const CF_CIRCUIT_PADDING: i32 = 4096;
pub const CF_TESTING: i32 = 8192;
pub const CF_PATH_BIAS_TESTING: i32 = 16384;
pub const CF_CONTROLLER: i32 = 32768;
pub const CF_OTHER: i32 = 65536;
