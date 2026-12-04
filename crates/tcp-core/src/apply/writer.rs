//! torrc writers, one per Delphi `Save*` routine called from `ApplyOptions`:
//! `CheckRequiredFiles(AutoSave)`, auth/log/`SetSettings(..., SaveTor)` lines,
//! `SaveProxyPorts`, `SaveReachableAddresses`, `SaveProxyData`, `SaveFallbackDirsData`,
//! `SaveBridgesData` + `SetTransportsList` + `SaveTransportsData`, `SetNodes`,
//! `SaveServerOptions`/`SetServerPort`, `SavePaddingOptions`, `SaveConfluxOptions`,
//! `SaveHiddenServices`, `SaveTrackHostExits`.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use crate::bridge::parse_bridge;
use crate::crypto;
use crate::format::check_file_version;
use crate::net::{extract_domain, format_host};
use crate::settings::*;
use crate::torrc::{ConfigError, ConfigFile, ConfigFlags};
use crate::validate::{HostOptions, valid_host};

use super::ApplyEnv;

const F: ConfigFlags = ConfigFlags::empty();

/// tor features gated by version (`LoadOptions`: `SupportCircuitPadding`, ...).
#[derive(Debug, Clone, Copy)]
pub struct TorSupport {
    pub circuit_padding: bool,
    pub vanguards_lite: bool,
    pub conflux: bool,
    pub bridge_distribution_settings: bool,
}

impl TorSupport {
    pub fn from_version(version: Option<&str>) -> Self {
        // Unknown version: assume a current tor (the panel requires >= 0.4.0.5 anyway).
        let v = version.unwrap_or("9.9.9.9");
        Self {
            circuit_padding: check_file_version(v, "0.4.1.1"),
            vanguards_lite: check_file_version(v, "0.4.7.1"),
            conflux: check_file_version(v, "0.4.8.1"),
            bridge_distribution_settings: check_file_version(v, "0.4.9.1"),
        }
    }
}

fn flag(value: bool) -> &'static str {
    if value { "1" } else { "0" }
}

fn path_str(path: &Path) -> String {
    let s = path.to_string_lossy().into_owned();
    s.trim_end_matches(['/', '\\']).to_owned()
}

fn host_is_valid(host: &str) -> bool {
    valid_host(host, HostOptions { allow_ip: true, ..HostOptions::default() }).is_some()
}

/// `CheckRequiredFiles(True)`: data dirs and GeoIP files.
pub fn files(torrc: &mut ConfigFile, env: &ApplyEnv) -> Result<(), ConfigError> {
    if let Some(paths) = &env.paths {
        torrc.set("DataDirectory", &path_str(&paths.tor_data_dir), F)?;
        torrc.set("ClientOnionAuthDir", &path_str(&paths.onion_auth_dir), F)?;
    }
    match &env.geoip_v4 {
        Some(p) => torrc.set("GeoIPFile", &path_str(p), F)?,
        None => torrc.delete(&["GeoIPFile"], F)?,
    }
    match &env.geoip_v6 {
        Some(p) => torrc.set("GeoIPv6File", &path_str(p), F)?,
        None => torrc.delete(&["GeoIPv6File"], F)?,
    }
    torrc.delete(&["DisableNetwork"], F)
}

/// Control-port authentication (ApplyOptions 9970–10005). Returns the new hashed password
/// to remember in settings (`Main/HashedControlPassword`).
pub fn control_auth(settings: &Settings, torrc: &mut ConfigFile) -> Result<String, ConfigError> {
    let main = &settings.main;
    let mut hashed = main.hashed_control_password.clone();
    let use_password = main.auth_method == AuthMethod::Password && !main.control_password.is_empty();
    if use_password {
        let verifies = !hashed.is_empty() && crypto::verify_password_hash(&main.control_password, &hashed);
        if !verifies {
            hashed = crypto::get_password_hash(&main.control_password);
        }
        torrc.set("HashedControlPassword", &hashed, F)?;
        torrc.delete(&["CookieAuthentication"], F)?;
    } else {
        torrc.set("CookieAuthentication", "1", F)?;
        torrc.delete(&["HashedControlPassword"], F)?;
    }
    torrc.set("ControlPort", &format!("127.0.0.1:{}", main.control_port), F)?;
    Ok(hashed)
}

/// `SetSettings('Main', <control>, ini, True)` lines and the log level.
pub fn main_options(settings: &Settings, torrc: &mut ConfigFile) -> Result<(), ConfigError> {
    let m = &settings.main;
    let level = match settings.log.log_level {
        LogLevel::Debug => "debug",
        LogLevel::Info => "info",
        LogLevel::Notice => "notice",
        LogLevel::Warn => "warn",
        LogLevel::Err => "err",
    };
    torrc.set("Log", &format!("{level} stdout"), F)?;
    torrc.set("SafeLogging", flag(settings.log.safe_logging), F)?;
    torrc.set("MaxCircuitDirtiness", &m.max_circuit_dirtiness.to_string(), F)?;
    torrc.set("NewCircuitPeriod", &m.new_circuit_period.to_string(), F)?;
    torrc.set("SocksTimeout", &m.socks_timeout.to_string(), F)?;
    torrc.set("CircuitBuildTimeout", &m.circuit_build_timeout.to_string(), F)?;
    torrc.set("MaxClientCircuitsPending", &m.max_client_circuits_pending.to_string(), F)?;
    torrc.set("LearnCircuitBuildTimeout", flag(m.learn_circuit_build_timeout), F)?;
    torrc.set("EnforceDistinctSubnets", flag(m.enforce_distinct_subnets), F)?;
    torrc.set("StrictNodes", flag(m.strict_nodes), F)?;
    torrc.set("AvoidDiskWrites", flag(m.avoid_disk_writes), F)
}

/// `SaveProxyPorts` for SOCKSPort and HTTPTunnelPort (the exit chain forces SOCKS on).
pub fn proxy_ports(settings: &Settings, torrc: &mut ConfigFile) -> Result<(), ConfigError> {
    let n = &settings.network;
    let use_socks = n.use_socks || n.use_exit_chain;
    let entries = [
        ("SOCKSPort", use_socks, &n.socks_host, n.socks_port),
        ("HTTPTunnelPort", n.use_http_tunnel, &n.http_tunnel_host, n.http_tunnel_port),
    ];
    for (name, enabled, host, port) in entries {
        if enabled {
            let host = if host.trim().is_empty() { "127.0.0.1" } else { host.trim() };
            torrc.set(name, &format!("{}:{port}", format_host(host, true)), F)?;
        } else {
            torrc.delete(&[name], F)?;
        }
    }
    Ok(())
}

/// `LoadPortsMapFromStr`: normalised, sorted, de-duplicated port/range tokens.
pub fn parse_ports_list(data: &str) -> Vec<String> {
    let mut out: Vec<(u16, String)> = Vec::new();
    for token in data.split([',', ' ']).map(str::trim).filter(|t| !t.is_empty()) {
        if let Ok(p) = token.parse::<u16>() {
            if p >= 1 {
                out.push((p, p.to_string()));
            }
        } else if let Some((a, b)) = token.split_once('-')
            && let (Ok(a), Ok(b)) = (a.trim().parse::<u16>(), b.trim().parse::<u16>())
                && a >= 1 && b >= 1 {
                    let (lo, hi) = if a > b { (b, a) } else { (a, b) };
                    out.push((lo, format!("{lo}-{hi}")));
                }
    }
    out.sort_by(|x, y| x.0.cmp(&y.0).then_with(|| x.1.cmp(&y.1)));
    out.dedup_by(|a, b| a.1 == b.1);
    out.into_iter().map(|(_, s)| s).collect()
}

/// `SaveReachableAddresses(ini)`.
pub fn reachable_addresses(settings: &Settings, torrc: &mut ConfigFile) -> Result<(), ConfigError> {
    torrc.delete(&["ReachableAddresses"], F)?;
    let ports = parse_ports_list(&settings.network.reachable_addresses);
    if settings.network.use_reachable_addresses && !ports.is_empty() {
        let value = ports.iter().map(|p| format!("*:{p}")).collect::<Vec<_>>().join(",");
        torrc.set("ReachableAddresses", &value, F)?;
    }
    Ok(())
}

/// `SaveProxyData`: upstream proxy tor connects through.
pub fn upstream_proxy(settings: &Settings, torrc: &mut ConfigFile) -> Result<(), ConfigError> {
    torrc.delete(
        &[
            "Socks4Proxy",
            "Socks5Proxy",
            "Socks5ProxyUsername",
            "Socks5ProxyPassword",
            "HTTPProxy",
            "HTTPProxyAuthenticator",
            "HTTPSProxy",
            "HTTPSProxyAuthenticator",
        ],
        F,
    )?;
    let n = &settings.network;
    let address = extract_domain(n.proxy_address.trim(), false);
    if !n.use_proxy || !host_is_valid(&address) {
        return Ok(());
    }
    let target = format!("{}:{}", format_host(&address, true), n.proxy_port);
    let (user, pass) = (n.proxy_user.trim(), n.proxy_password.trim());
    let creds = !user.is_empty() && !pass.is_empty();
    match n.proxy_type {
        ProxyType::Socks4 => torrc.set("Socks4Proxy", &target, F)?,
        ProxyType::Socks5 => {
            torrc.set("Socks5Proxy", &target, F)?;
            if creds {
                torrc.set("Socks5ProxyUsername", user, F)?;
                torrc.set("Socks5ProxyPassword", pass, F)?;
            }
        }
        ProxyType::Https => {
            torrc.set("HTTPSProxy", &target, F)?;
            if creds {
                torrc.set("HTTPSProxyAuthenticator", &format!("{user}:{pass}"), F)?;
            }
        }
    }
    Ok(())
}

/// `SaveFallbackDirsData`: user or builtin `FallbackDir` lines.
pub fn fallback_dirs(settings: &Settings, torrc: &mut ConfigFile) -> Result<(), ConfigError> {
    torrc.delete(&["FallbackDir"], F)?;
    if !settings.lists.use_fallback_dirs {
        return Ok(());
    }
    let list: Vec<String> = match settings.lists.fallback_dirs_type {
        FallbackDirsType::Builtin => BuiltinDefaults::get().fallback_dirs.clone(),
        FallbackDirsType::User => settings.fallback_dirs.clone(),
    };
    let list: Vec<String> = list
        .into_iter()
        .map(|l| l.trim().to_owned())
        .filter(|l| crate::validate::valid_fallback_dir(l))
        .collect();
    torrc.add_all("FallbackDir", &list, F)
}

/// The bridge lines that will be used (`SaveBridgesData` minus the network-cache based
/// `ExcludeUnsuitableBridges`, which needs relay data and is applied by the GUI layer).
pub fn bridge_lines(settings: &Settings, file_bridges: Option<&[String]>) -> Vec<String> {
    let n = &settings.network;
    let preferred = n.preferred_bridge.trim();
    if n.use_preferred_bridge && crate::validate::valid_bridge(preferred) {
        return vec![preferred.to_owned()];
    }
    let source: Vec<String> = match n.bridges_type {
        BridgesType::Builtin => {
            BuiltinDefaults::get().bridges.get(&n.bridges_list).cloned().unwrap_or_default()
        }
        BridgesType::User => settings.bridges.clone(),
        BridgesType::File => file_bridges.map(<[String]>::to_vec).unwrap_or_default(),
    };
    let mut seen = BTreeSet::new();
    let mut lines: Vec<String> = source
        .into_iter()
        .map(|l| l.trim().to_owned())
        .filter(|l| crate::validate::valid_bridge(l) && seen.insert(l.clone()))
        .collect();
    if n.use_bridges_limit && n.bridges_limit > 0 {
        if n.bridges_priority == BridgesPriority::Random {
            use rand::seq::SliceRandom;
            lines.shuffle(&mut rand::rng());
        }
        lines.truncate(n.bridges_limit as usize);
    }
    lines
}

/// Transport names a bridge list needs (`SetTransportsList`).
pub fn used_transports(bridges: &[String]) -> BTreeSet<String> {
    bridges
        .iter()
        .filter_map(|b| parse_bridge(b).ok())
        .map(|b| b.transport)
        .filter(|t| !t.is_empty())
        .collect()
}

/// Resolves a transport handler to a file. `find` is `Paths::find_transport`; on Linux a
/// Windows `*.exe` name also tries the name without the extension.
pub fn resolve_handler(handler: &str, find: &dyn Fn(&str) -> Option<PathBuf>) -> Option<PathBuf> {
    let direct = Path::new(handler);
    if direct.is_absolute() && direct.is_file() {
        return Some(direct.to_path_buf());
    }
    if let Some(found) = find(handler) {
        return Some(found);
    }
    if !cfg!(windows)
        && let Some(stem) = handler.strip_suffix(".exe") {
            return find(stem);
        }
    None
}

/// `SaveBridgesData` (torrc part) + `SaveTransportsData`.
pub fn bridges_and_transports(
    settings: &Settings,
    torrc: &mut ConfigFile,
    bridges: &[String],
    find: &dyn Fn(&str) -> Option<PathBuf>,
    support: TorSupport,
    warnings: &mut Vec<super::Issue>,
) -> Result<(), ConfigError> {
    torrc.delete(
        &[
            "Bridge",
            "UseBridges",
            "ClientTransportPlugin",
            "ServerTransportPlugin",
            "ServerTransportListenAddr",
            "ServerTransportOptions",
            "ExtORPort",
        ],
        F,
    )?;
    let use_bridges = settings.network.use_bridges && !bridges.is_empty();
    torrc.set("UseBridges", flag(use_bridges), F)?;
    if use_bridges {
        torrc.add_all("Bridge", bridges, F)?;
    }
    let used = used_transports(bridges);
    let server_mode_bridge = settings.server.server_mode == ServerMode::Bridge;
    let server_transport = settings.server.bridge_type.trim();
    for t in &settings.transports {
        if t.state == TransportState::Disabled {
            continue;
        }
        let file = resolve_handler(&t.handler, find);
        let params = if t.params_enabled && !t.params.trim().is_empty() {
            format!(" {}", t.params.trim())
        } else {
            String::new()
        };
        if t.kind != TransportKind::Server && use_bridges {
            let names: Vec<&str> =
                t.names.iter().map(String::as_str).filter(|n| used.contains(*n)).collect();
            if !names.is_empty() {
                match &file {
                    Some(f) => torrc.add(
                        "ClientTransportPlugin",
                        &format!("{} exec {}{params}", names.join(","), path_str(f)),
                        F,
                    )?,
                    None => warnings.push(super::Issue {
                        tab: super::OptionsTab::Network,
                        field: Some("transports".into()),
                        message_id: "transport_handler_missing".into(),
                        args: vec![t.handler.clone()],
                        blocking: false,
                    }),
                }
            }
        }
        if t.kind != TransportKind::Client
            && server_mode_bridge
            && t.names.iter().any(|n| n == server_transport)
            && let Some(f) = &file {
                torrc.set(
                    "ServerTransportPlugin",
                    format!("{server_transport} exec {}{params}", path_str(f)).trim(),
                    F,
                )?;
                if settings.server.use_server_transport_options
                    && let Some(opts) = settings.server_transport_options.get(server_transport)
                        && !opts.trim().is_empty() {
                            torrc.set(
                                "ServerTransportOptions",
                                &format!("{server_transport} {}", opts.trim()),
                                F,
                            )?;
                        }
                torrc.set(
                    "ServerTransportListenAddr",
                    &format!("{server_transport} 0.0.0.0:{}", settings.server.transport_port),
                    F,
                )?;
                torrc.set("ExtORPort", "auto", F)?;
            }
    }
    let _ = support;
    Ok(())
}

/// Node strings for the favourites lists (`Routers/EntryNodes`, ...), validated.
fn node_list(raw: &str) -> String {
    raw.split([',', '\n', '\r', ' '])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .filter(|s| crate::validate::valid_node(s).is_some())
        .collect::<Vec<_>>()
        .join(",")
}

/// `SetNodes`.
pub fn nodes(settings: &Settings, torrc: &mut ConfigFile, support: TorSupport) -> Result<(), ConfigError> {
    torrc.delete(&["HSLayer2Nodes", "HSLayer3Nodes", "VanguardsLiteEnabled"], F)?;
    let f = &settings.filter;
    let r = &settings.routers;
    let l = &settings.lists;
    let filter_entry = node_list(&f.entry_nodes);
    let filter_middle = node_list(&f.middle_nodes);
    let filter_exit = node_list(&f.exit_nodes);
    let fav = |raw: &str, enabled: i64| if enabled != 0 { node_list(raw) } else { String::new() };
    let fav_entry = fav(&r.entry_nodes, l.use_favorites_entry);
    let fav_middle = fav(&r.middle_nodes, l.use_favorites_middle);
    let fav_exit = fav(&r.exit_nodes, l.use_favorites_exit);

    if l.use_hidden_service_vanguards {
        let vanguards = node_list(&r.entry_nodes)
            .split(',')
            .filter(|s| !s.is_empty() && !s.starts_with('{'))
            .collect::<Vec<_>>()
            .join(",");
        match l.vanguard_layer_type {
            VanguardLayerType::Second => torrc.set("HSLayer2Nodes", &vanguards, F)?,
            VanguardLayerType::Third => torrc.set("HSLayer3Nodes", &vanguards, F)?,
            VanguardLayerType::SecondAndThird => {
                torrc.set("HSLayer2Nodes", &vanguards, F)?;
                torrc.set("HSLayer3Nodes", &vanguards, F)?;
            }
            VanguardLayerType::Auto => {}
        }
    } else if support.vanguards_lite {
        torrc.set("VanguardsLiteEnabled", "0", F)?;
    }

    let use_bridges = settings.network.use_bridges;
    let set_or_delete = |torrc: &mut ConfigFile, key: &str, value: &str| {
        if value.is_empty() { torrc.delete(&[key], F) } else { torrc.set(key, value, F) }
    };
    match f.filter_mode {
        FilterMode::None => torrc.delete(&["EntryNodes", "MiddleNodes", "ExitNodes"], F)?,
        FilterMode::Countries => {
            if use_bridges {
                torrc.delete(&["EntryNodes"], F)?;
            } else {
                set_or_delete(torrc, "EntryNodes", &filter_entry)?;
            }
            set_or_delete(torrc, "MiddleNodes", &filter_middle)?;
            set_or_delete(torrc, "ExitNodes", &filter_exit)?;
        }
        FilterMode::Favorites => {
            let pick = |fav: &String, filter: &String| {
                if f.replace_disabled_favorites_with_countries && fav.is_empty() {
                    filter.clone()
                } else {
                    fav.clone()
                }
            };
            if use_bridges {
                torrc.delete(&["EntryNodes"], F)?;
            } else {
                set_or_delete(torrc, "EntryNodes", &pick(&fav_entry, &filter_entry))?;
            }
            set_or_delete(torrc, "MiddleNodes", &pick(&fav_middle, &filter_middle))?;
            set_or_delete(torrc, "ExitNodes", &pick(&fav_exit, &filter_exit))?;
        }
    }
    let exclude = if l.use_exclude_nodes == 1 { node_list(&r.exclude_nodes) } else { String::new() };
    set_or_delete(torrc, "ExcludeNodes", &exclude)?;
    torrc.delete(&["ExcludeExitNodes"], F)
}

/// `SaveServerOptions` + `SetServerPort`.
pub fn server(settings: &Settings, torrc: &mut ConfigFile, support: TorSupport) -> Result<(), ConfigError> {
    torrc.delete(
        &[
            "Nickname",
            "ContactInfo",
            "Address",
            "RelayBandwidthRate",
            "RelayBandwidthBurst",
            "MaxAdvertisedBandwidth",
            "MaxMemInQueues",
            "NumCPUs",
            "PublishServerDescriptor",
            "DirReqStatistics",
            "HiddenServiceStatistics",
            "AssumeReachable",
            "DirCache",
            "ORPort",
            "BridgeRelay",
            "BridgeDistribution",
            "ExitRelay",
            "ExitPolicy",
            "IPv6Exit",
            "ReducedExitPolicy",
            "MyFamily",
        ],
        F,
    )?;
    let s = &settings.server;
    if s.server_mode == ServerMode::Disabled {
        return Ok(());
    }
    torrc.set("Nickname", s.nickname.trim(), F)?;
    torrc.set("ContactInfo", s.contact_info.trim(), F)?;
    let or_flags = if s.listen_ipv6 { "" } else { " IPv4Only" };
    torrc.set("ORPort", &format!("{}{or_flags}", s.or_port), F)?;
    if s.use_address {
        for addr in s.address.split(',') {
            let addr = extract_domain(addr.trim().trim_start_matches('[').trim_end_matches(']'), false);
            if host_is_valid(&addr) {
                torrc.add("Address", &format_host(&addr, true), F)?;
            }
        }
    }
    if s.use_relay_bandwidth {
        torrc.set("RelayBandwidthRate", &format!("{} kb", s.relay_bandwidth_rate), F)?;
        torrc.set("RelayBandwidthBurst", &format!("{} kb", s.relay_bandwidth_burst), F)?;
        torrc.set("MaxAdvertisedBandwidth", &format!("{} kb", s.max_advertised_bandwidth), F)?;
    }
    if s.use_max_mem_in_queues {
        torrc.set("MaxMemInQueues", &format!("{} mb", s.max_mem_in_queues), F)?;
    }
    if s.use_num_cpus {
        torrc.set("NumCPUs", &s.num_cpus.to_string(), F)?;
    }
    match s.server_mode {
        ServerMode::Exit => {
            if s.listen_ipv6 && s.ipv6_exit {
                torrc.set("IPv6Exit", "1", F)?;
            }
            torrc.set("ExitRelay", "1", F)?;
            match s.exit_policy_type {
                ExitPolicyType::Reduced => torrc.set("ReducedExitPolicy", "1", F)?,
                ExitPolicyType::Custom => {
                    let policy = s
                        .custom_exit_policy
                        .split([',', '\n', '\r'])
                        .map(str::trim)
                        .filter(|p| !p.is_empty())
                        .collect::<Vec<_>>()
                        .join(",");
                    torrc.set("ExitPolicy", &policy, F)?;
                }
                ExitPolicyType::Default => {}
            }
        }
        ServerMode::Bridge => {
            let mut dist = match s.bridge_distribution {
                BridgeDistribution::Any => "any",
                BridgeDistribution::Https => "https",
                BridgeDistribution::Email => "email",
                BridgeDistribution::Settings => "settings",
                BridgeDistribution::None => "none",
            };
            if dist == "settings" && !support.bridge_distribution_settings {
                dist = "moat";
            }
            torrc.set("BridgeRelay", "1", F)?;
            torrc.set("BridgeDistribution", dist, F)?;
        }
        ServerMode::Relay => torrc.set("ExitRelay", "0", F)?,
        ServerMode::Disabled => {}
    }
    let family = s
        .my_family
        .split([',', '\n', '\r', ' '])
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join(",");
    if s.use_my_family && !family.is_empty() && s.server_mode != ServerMode::Bridge {
        torrc.set("MyFamily", &family, F)?;
    }
    torrc.set("PublishServerDescriptor", flag(s.publish_server_descriptor), F)?;
    torrc.set("DirReqStatistics", flag(s.dir_req_statistics), F)?;
    torrc.set("HiddenServiceStatistics", flag(s.hidden_service_statistics), F)?;
    torrc.set("DirCache", flag(s.dir_cache), F)?;
    torrc.set("AssumeReachable", flag(s.assume_reachable), F)
}

/// `SavePaddingOptions`.
pub fn padding(settings: &Settings, torrc: &mut ConfigFile, support: TorSupport) -> Result<(), ConfigError> {
    torrc.delete(
        &["ConnectionPadding", "ReducedConnectionPadding", "CircuitPadding", "ReducedCircuitPadding"],
        F,
    )?;
    if settings.server.server_mode != ServerMode::Disabled {
        return Ok(());
    }
    match settings.main.connection_padding {
        ConnectionPadding::Auto => torrc.set("ConnectionPadding", "auto", F)?,
        ConnectionPadding::Enabled => torrc.set("ConnectionPadding", "1", F)?,
        ConnectionPadding::Reduced => torrc.set("ReducedConnectionPadding", "1", F)?,
        ConnectionPadding::Disabled => torrc.set("ConnectionPadding", "0", F)?,
    }
    if support.circuit_padding {
        match settings.main.circuit_padding {
            CircuitPadding::Enabled => torrc.set("CircuitPadding", "1", F)?,
            CircuitPadding::Reduced => torrc.set("ReducedCircuitPadding", "1", F)?,
            CircuitPadding::Disabled => torrc.set("CircuitPadding", "0", F)?,
        }
    }
    Ok(())
}

/// `SaveConfluxOptions`.
pub fn conflux(settings: &Settings, torrc: &mut ConfigFile, support: TorSupport) -> Result<(), ConfigError> {
    torrc.delete(&["ConfluxEnabled", "ConfluxClientUX"], F)?;
    if !support.conflux {
        return Ok(());
    }
    let m = &settings.main;
    match m.use_conflux {
        UseConflux::Auto => torrc.set("ConfluxEnabled", "auto", F)?,
        UseConflux::Enabled => torrc.set("ConfluxEnabled", "1", F)?,
        UseConflux::Disabled => torrc.set("ConfluxEnabled", "0", F)?,
    }
    if m.use_conflux != UseConflux::Disabled {
        let ux = match m.conflux_priority {
            ConfluxPriority::Throughput => "throughput",
            ConfluxPriority::Latency => "latency",
        };
        torrc.set("ConfluxClientUX", ux, F)?;
    }
    Ok(())
}

/// `SaveHiddenServices`: one grouped block per enabled service, in list order.
pub fn hidden_services(
    settings: &Settings,
    torrc: &mut ConfigFile,
    services_dir: Option<&Path>,
) -> Result<(), ConfigError> {
    torrc.delete(
        &[
            "HiddenServiceDir",
            "HiddenServiceVersion",
            "HiddenServicePort",
            "HiddenServiceNumIntroductionPoints",
            "HiddenServiceMaxStreams",
        ],
        F,
    )?;
    let Some(dir) = services_dir else { return Ok(()) };
    for hs in settings.hidden_services.iter().filter(|h| h.enabled && !h.name.trim().is_empty()) {
        torrc.add("HiddenServiceDir", &path_str(&dir.join(hs.name.trim())), F)?;
        torrc.add("HiddenServiceVersion", &hs.version.to_string(), F)?;
        for p in &hs.ports {
            let host = if p.address.trim().is_empty() { "127.0.0.1" } else { p.address.trim() };
            torrc.add(
                "HiddenServicePort",
                &format!("{} {}:{}", p.virtual_port, format_host(host, true), p.real_port),
                F,
            )?;
        }
        if hs.introduction_points != 3 {
            torrc.add("HiddenServiceNumIntroductionPoints", &hs.introduction_points.to_string(), F)?;
        }
        if (1..=65535).contains(&hs.max_streams) {
            torrc.add("HiddenServiceMaxStreams", &hs.max_streams.to_string(), F)?;
        }
    }
    Ok(())
}

/// `SaveTrackHostExits`.
pub fn track_host_exits(settings: &Settings, torrc: &mut ConfigFile) -> Result<(), ConfigError> {
    let hosts = settings
        .lists
        .track_host_exits
        .split([',', '\n', '\r', ' '])
        .map(str::trim)
        .filter(|h| !h.is_empty())
        .collect::<Vec<_>>()
        .join(",");
    if settings.lists.use_track_host_exits && !hosts.is_empty() {
        torrc.set("TrackHostExits", &hosts, F)?;
        torrc.set("TrackHostExitsExpire", &settings.lists.track_host_exits_expire.to_string(), F)
    } else {
        torrc.delete(&["TrackHostExits", "TrackHostExitsExpire"], F)
    }
}
