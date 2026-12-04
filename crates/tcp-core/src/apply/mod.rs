//! Settings → torrc: the non-UI half of `ApplyOptions` (Main.pas ~9849–10212) and the
//! `Save*`/`Check*` helpers it calls (see [`writer`] for the per-routine mapping).
//!
//! Program settings (`settings.toml`) are the source; torrc lines are derived from them on
//! every apply, leaving unrelated user lines and comments untouched. The panel never
//! sends `SAVECONF`.

pub mod bridges;
pub mod writer;

use std::path::PathBuf;

use thiserror::Error;

use crate::paths::Paths;
use crate::settings::{ServerMode, Settings};
use crate::torrc::{ConfigError, ConfigFile};

pub use writer::{TorSupport, bridge_lines, parse_ports_list, resolve_handler, used_transports};

/// Facts about the environment that influence which torrc lines are written.
#[derive(Debug, Clone, Default)]
pub struct ApplyEnv {
    pub paths: Option<Paths>,
    /// `tor --version` result, e.g. `"0.4.8.18"`; `None` when unknown.
    pub tor_version: Option<String>,
    pub geoip_v4: Option<PathBuf>,
    pub geoip_v6: Option<PathBuf>,
    /// Whether tor is currently running (changes then need `SIGNAL RELOAD`).
    pub tor_running: bool,
    /// Bridges read from the user's bridges file (`BridgesType::File`).
    pub file_bridges: Option<Vec<String>>,
    /// Number of favourite entry relays (`CheckVanguards`); `None` = relay list not loaded.
    pub favorite_guards: Option<usize>,
    /// The tor executable in use: transports shipped next to it (Tor Expert Bundle layout
    /// `tor/pluggable_transports/`) are found too.
    pub tor_exe: Option<PathBuf>,
}

/// Where a validation problem is shown in the Options panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OptionsTab {
    General,
    Network,
    Filter,
    Server,
    HiddenServices,
    Lists,
    Other,
}

/// One validation finding (Delphi: `GoToInvalidOption(tab, msg, control)`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Issue {
    pub tab: OptionsTab,
    /// Settings path from SETTINGS_MAP.md, e.g. `"network.socks_port"`.
    pub field: Option<String>,
    /// i18n string id (see `assets/i18n/ru.toml`) or a symbolic id, and its arguments.
    pub message_id: String,
    pub args: Vec<String>,
    /// `true` blocks saving; `false` is a warning/confirmation the GUI may ask about.
    pub blocking: bool,
}

/// Symbolic (non-numeric) `Issue::message_id`s; the GUI translates them as `gui.issue.<id>`.
pub const ISSUE_IDS: &[&str] = &[
    "hs_no_ports",
    "invalid_bridge",
    "invalid_hs_name",
    "invalid_port",
    "no_bridges",
    "proxy_address_required",
    "similar_ports",
    "transport_handler_missing",
];

impl Issue {
    fn new(tab: OptionsTab, field: &str, message_id: &str, args: Vec<String>, blocking: bool) -> Self {
        debug_assert!(
            message_id.bytes().all(|b| b.is_ascii_digit()) || ISSUE_IDS.contains(&message_id),
            "add {message_id:?} to ISSUE_IDS"
        );
        Self { tab, field: Some(field.into()), message_id: message_id.into(), args, blocking }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ApplyOutcome {
    /// tor must be restarted for the change to take effect.
    pub restart_required: bool,
    /// tor is running and should receive `SIGNAL RELOAD` after the torrc save.
    pub reload_required: bool,
    pub warnings: Vec<Issue>,
    /// Hashed control password to remember in `main.hashed_control_password`.
    pub hashed_control_password: String,
    /// Bridge lines actually written (for counters/UI).
    pub bridges: Vec<String>,
}

#[derive(Debug, Error)]
pub enum ApplyError {
    #[error("invalid options")]
    Invalid(Vec<Issue>),
    #[error(transparent)]
    Config(#[from] ConfigError),
}

/// L1/L2/L3 guard counts of `CheckVanguards`.
const L1_NUM_GUARDS: usize = 2;
const L2_NUM_GUARDS: usize = 4;
const L3_NUM_GUARDS: usize = 8;

/// `ApplyOptions` validation pass (`CheckSimilarPorts`, `CheckNetworkOptions`,
/// `CheckHsPorts`, `CheckVanguards`, ...). Never mutates anything.
pub fn validate(settings: &Settings, env: &ApplyEnv) -> Vec<Issue> {
    use OptionsTab::*;
    let mut issues = Vec::new();
    let n = &settings.network;
    let m = &settings.main;

    // CheckSimilarPorts: every enabled local listener needs its own port.
    let mut ports: Vec<(&str, i64)> = vec![("main.control_port", m.control_port)];
    if n.use_socks || n.use_exit_chain {
        ports.push(("network.socks_port", n.socks_port));
    }
    if n.use_http_tunnel {
        ports.push(("network.http_tunnel_port", n.http_tunnel_port));
    }
    if n.use_exit_chain {
        ports.push(("network.exit_chain_port", n.exit_chain_port));
    }
    if settings.server.server_mode != ServerMode::Disabled {
        ports.push(("server.or_port", settings.server.or_port));
    }
    for (i, (field, port)) in ports.iter().enumerate() {
        if !(1..=65535).contains(port) {
            issues.push(Issue::new(General, field, "invalid_port", vec![port.to_string()], true));
        }
        if ports[..i].iter().any(|(_, p)| p == port) {
            issues.push(Issue::new(Network, field, "similar_ports", vec![port.to_string()], true));
        }
    }

    if n.use_proxy && n.proxy_address.trim().is_empty() {
        issues.push(Issue::new(Network, "network.proxy_address", "proxy_address_required", vec![], true));
    }
    if n.use_bridges && n.use_preferred_bridge && !crate::validate::valid_bridge(n.preferred_bridge.trim()) {
        issues.push(Issue::new(Network, "network.preferred_bridge", "invalid_bridge", vec![], true));
    }
    if n.use_bridges && bridge_lines(settings, env.file_bridges.as_deref()).is_empty() {
        issues.push(Issue::new(Network, "network.use_bridges", "no_bridges", vec![], false));
    }

    // CheckNetworkOptions: a relay behind proxy/bridges/reachable addresses (string 261).
    if settings.server.server_mode != ServerMode::Disabled
        && (n.use_reachable_addresses || n.use_proxy || n.use_bridges)
    {
        issues.push(Issue::new(Server, "server.server_mode", "261", vec![], false));
    }

    // CheckHsTable / CheckHsPorts.
    let mut names = std::collections::BTreeSet::new();
    for hs in &settings.hidden_services {
        let name = hs.name.trim();
        if name.is_empty() || name.contains(['/', '\\']) || !names.insert(name.to_lowercase()) {
            issues.push(Issue::new(HiddenServices, "hidden_services", "invalid_hs_name", vec![name.into()], true));
        }
        if hs.enabled && hs.ports.is_empty() {
            issues.push(Issue::new(HiddenServices, "hidden_services", "hs_no_ports", vec![name.into()], true));
        }
        for p in &hs.ports {
            if !(1..=65535).contains(&p.real_port) || !(1..=65535).contains(&p.virtual_port) {
                issues.push(Issue::new(HiddenServices, "hidden_services", "invalid_port", vec![name.into()], true));
            }
        }
    }

    // CheckVanguards (string 161: requires %d favourite entry nodes, found %d).
    if settings.lists.use_hidden_service_vanguards {
        use crate::settings::VanguardLayerType::*;
        let need = match settings.lists.vanguard_layer_type {
            Second => L1_NUM_GUARDS + L2_NUM_GUARDS,
            Third => L1_NUM_GUARDS + L3_NUM_GUARDS,
            SecondAndThird => L1_NUM_GUARDS + L2_NUM_GUARDS + L3_NUM_GUARDS,
            Auto => 0,
        };
        if let Some(found) = env.favorite_guards
            && need > 0 && found < need {
                issues.push(Issue::new(
                    Lists,
                    "lists.vanguard_layer_type",
                    "161",
                    vec![need.to_string(), found.to_string()],
                    false,
                ));
            }
    }
    issues
}

/// Write every torrc option derived from `settings` into `torrc` (in memory; the caller
/// saves with `ConfigFile::save` and handles `ConfigError::Conflict`).
pub fn apply_settings(
    settings: &Settings,
    torrc: &mut ConfigFile,
    env: &ApplyEnv,
) -> Result<ApplyOutcome, ApplyError> {
    apply_settings_with(settings, torrc, env, None)
}

/// [`apply_settings`] with the relay database, so bridge selection can use scan results,
/// consensus data, bridge descriptors and the exclude list.
pub fn apply_settings_with(
    settings: &Settings,
    torrc: &mut ConfigFile,
    env: &ApplyEnv,
    relays: Option<&crate::routers::RouterDb>,
) -> Result<ApplyOutcome, ApplyError> {
    let all = validate(settings, env);
    let blocking: Vec<Issue> = all.iter().filter(|i| i.blocking).cloned().collect();
    if !blocking.is_empty() {
        return Err(ApplyError::Invalid(blocking));
    }
    let mut outcome = ApplyOutcome {
        warnings: all,
        reload_required: env.tor_running,
        ..ApplyOutcome::default()
    };
    let support = TorSupport::from_version(env.tor_version.as_deref());
    let paths = env.paths.clone();
    let tor_dir = env.tor_exe.as_ref().and_then(|e| e.parent().map(std::path::Path::to_path_buf));
    let find = move |name: &str| {
        paths.as_ref().and_then(|p| p.find_transport(name)).or_else(|| {
            let dir = tor_dir.as_ref()?;
            ["pluggable_transports", "PluggableTransports", "Pluggable_Transports", ""]
                .iter()
                .map(|sub| dir.join(sub).join(name))
                .find(|p| p.is_file())
        })
    };

    writer::files(torrc, env)?;
    outcome.hashed_control_password = writer::control_auth(settings, torrc)?;
    writer::main_options(settings, torrc)?;
    writer::proxy_ports(settings, torrc)?;
    writer::reachable_addresses(settings, torrc)?;
    writer::upstream_proxy(settings, torrc)?;
    writer::fallback_dirs(settings, torrc)?;
    let mut bridges = bridge_lines(settings, env.file_bridges.as_deref());
    if settings.network.exclude_unsuitable_bridges {
        let transports = available_transports(settings, &find);
        let reachable = settings.network.use_reachable_addresses.then(|| reachable_ports(settings));
        let checks = bridges::BridgeChecks {
            transports: &transports,
            reachable_ports: reachable.as_ref().filter(|p| !p.is_empty()),
            relays,
        };
        bridges = bridges::exclude_unsuitable(&bridges, &checks);
    }
    if settings.network.use_bridges_limit || settings.network.use_preferred_bridge {
        bridges = bridges::limit(&bridges, settings, relays);
    }
    if settings.network.use_bridges && bridges.is_empty() {
        // Delphi silently turned bridges off; connecting directly when the user asked for
        // bridges is unsafe for censored users, so refuse instead.
        return Err(ApplyError::Invalid(vec![Issue::new(
            OptionsTab::Network,
            "network.use_bridges",
            "no_bridges",
            vec![],
            true,
        )]));
    }
    writer::bridges_and_transports(settings, torrc, &bridges, &find, support, &mut outcome.warnings)?;
    outcome.bridges = bridges;
    writer::nodes(settings, torrc, support)?;
    writer::server(settings, torrc, support)?;
    writer::padding(settings, torrc, support)?;
    writer::conflux(settings, torrc, support)?;
    writer::hidden_services(settings, torrc, env.paths.as_ref().map(|p| p.services_dir.as_path()))?;
    writer::track_host_exits(settings, torrc)?;
    Ok(outcome)
}

/// Client transports that are enabled and whose handler exists (`TTransportInfo.State`).
fn available_transports(
    settings: &Settings,
    find: &dyn Fn(&str) -> Option<PathBuf>,
) -> std::collections::BTreeSet<String> {
    use crate::settings::{TransportKind, TransportState};
    settings
        .transports
        .iter()
        .filter(|t| t.state != TransportState::Disabled && t.kind != TransportKind::Server)
        .filter(|t| resolve_handler(&t.handler, find).is_some())
        .flat_map(|t| t.names.iter().cloned())
        .collect()
}

/// `ReachablePortsMap`.
fn reachable_ports(settings: &Settings) -> std::collections::HashSet<u16> {
    parse_ports_list(&settings.network.reachable_addresses)
        .iter()
        .flat_map(|t| match t.split_once('-') {
            Some((a, b)) => match (a.parse::<u16>(), b.parse::<u16>()) {
                (Ok(a), Ok(b)) => (a..=b).collect::<Vec<_>>(),
                _ => Vec::new(),
            },
            None => t.parse().map(|p| vec![p]).unwrap_or_default(),
        })
        .collect()
}

/// Read tor-owned values back from torrc into the settings draft. Settings are the
/// source of truth for derived lines, so only the values a user may have edited by hand
/// in torrc and that have a settings counterpart are imported.
pub fn load_from_torrc(settings: &mut Settings, torrc: &mut ConfigFile) -> Result<(), ApplyError> {
    use crate::torrc::ConfigFlags;
    let f = ConfigFlags::empty();
    let int = |torrc: &mut ConfigFile, key: &str, current: i64| -> Result<i64, ApplyError> {
        let v = torrc.get(key, "", f)?;
        Ok(v.split_whitespace().next().and_then(|s| s.parse().ok()).unwrap_or(current))
    };
    let m = &mut settings.main;
    m.max_circuit_dirtiness = int(torrc, "MaxCircuitDirtiness", m.max_circuit_dirtiness)?;
    m.new_circuit_period = int(torrc, "NewCircuitPeriod", m.new_circuit_period)?;
    m.socks_timeout = int(torrc, "SocksTimeout", m.socks_timeout)?;
    m.circuit_build_timeout = int(torrc, "CircuitBuildTimeout", m.circuit_build_timeout)?;
    m.max_client_circuits_pending = int(torrc, "MaxClientCircuitsPending", m.max_client_circuits_pending)?;
    Ok(())
}

#[cfg(test)]
mod tests;
