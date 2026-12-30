//! The runtime controller: the non-UI half of `TTcp` — `StartTor`, `StopTor`,
//! `RestartTor`, `ControlPortConnect`, `TReadPipeThread.UpdateLog`, `tmTrafficTimer`,
//! `UpdateConnectProgress`, `LoadConsensus`/`LoadDescriptors`, `ShowRouters`,
//! `ShowCircuits`, `SendDataThroughProxy` (exit IP/country) and `ApplyOptions`
//! persistence. One tokio task owns all state; the GUI talks to it through
//! [`AppCommand`]s and receives [`AppEvent`]s.

mod rows;
pub use rows::CIRCUIT_CATEGORIES;
mod scan;

use std::fs::{File, OpenOptions};
use std::io::{BufReader, Write};
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use tokio::sync::{mpsc, oneshot, watch};

use tcp_core::apply::{ApplyEnv, ApplyError, apply_settings_with};
use tcp_core::geoip::GeoIpDb;
use tcp_core::model::{SpeedSample, country_code};
use tcp_core::paths::Paths;
use tcp_core::routers::{RouterDb, RoutersFilterState};
use tcp_core::settings::Settings;
use tcp_core::torrc::{ConfigError, ConfigFile, ConfigFlags};
use tcp_tor::control::{
    CircuitState, ClientStatus as TorClientStatus, ControlClient, ControlConfig, ControlError,
    ControlHandle, ControlUpdates, CookieIdentity, Event as ControlEvent, InfoValue, TorEvent,
    control_events,
};
use tcp_tor::exit_proxy::{
    ExitProxyCheckState, ExitProxyEvent, ExitProxyHandle, ExitProxyInfo, check_result_text, exit_proxy_key,
};
use tcp_tor::net::{CheckProxy, NetEvent, NetHandle};
use tcp_tor::process::{ExitReason, LogSeverity, ProcessEvent, TorHandle, TorLaunch, TorProcess};

use crate::i18n_shim::tr;
use crate::ui::proxies::proxy_info;
use crate::update;
use crate::view_model::{
    AppCommand, AppEvent, ClientStatus, CommandSink, ConnectionState, EventSink, GridKind, ProxyCheck, Update,
};
use crate::widgets::log_view::{LogLevel, LogLine};

/// The GUI-side handle: implements [`CommandSink`] by queueing into the controller task.
pub struct Runtime {
    tx: mpsc::UnboundedSender<Message>,
}

enum Message {
    Command(AppCommand),
    Shutdown(std::sync::mpsc::Sender<()>),
}

impl CommandSink for Runtime {
    fn send(&self, command: AppCommand) {
        let _ = self.tx.send(Message::Command(command));
    }

    fn shutdown(&self, timeout: Duration) {
        let (ack, done) = std::sync::mpsc::channel();
        if self.tx.send(Message::Shutdown(ack)).is_ok() {
            let _ = done.recv_timeout(timeout);
        }
    }
}

/// Starts the controller on `handle`.
pub fn start(handle: &tokio::runtime::Handle, sink: EventSink, paths: Paths, settings: Settings) -> Runtime {
    let (tx, rx) = mpsc::unbounded_channel();
    handle.spawn(async move {
        let mut controller = Controller::new(sink, paths, settings);
        controller.run(rx).await;
    });
    Runtime { tx }
}

type Connect = Result<(ControlHandle, mpsc::Receiver<ControlEvent>), ControlError>;
/// Restarts in a row before tor is given up; the pauses are 2, 4, 8, 16 and 32 seconds.
const MAX_RESTARTS: u32 = 5;
/// A tor that worked this long is healthy: its next failure starts a new row of restarts.
const STABLE_UPTIME: Duration = Duration::from_secs(300);

type CacheLoad = Result<tcp_core::consensus::TorCache, String>;

struct Controller {
    sink: EventSink,
    waker: tcp_tor::Waker,
    paths: Paths,
    settings: Settings,
    status: ClientStatus,
    tor: Option<TorHandle>,
    process_rx: Option<mpsc::Receiver<ProcessEvent>>,
    connect_rx: Option<oneshot::Receiver<Connect>>,
    control: Option<ControlHandle>,
    control_rx: Option<mpsc::Receiver<ControlEvent>>,
    updates: Option<watch::Receiver<ControlUpdates>>,
    previous_cookie: Option<CookieIdentity>,
    net: NetHandle,
    net_rx: mpsc::Receiver<NetEvent>,
    circuits: CircuitState,
    circuits_dirty: bool,
    revision: u64,
    db: RouterDb,
    geoip: Arc<GeoIpDb>,
    geoip_rx: Option<oneshot::Receiver<GeoIpDb>>,
    cache_rx: Option<oneshot::Receiver<CacheLoad>>,
    relay_filter: tcp_core::routers::RelayFilter,
    log_file: Option<File>,
    stopping: bool,
    /// Automatic restarts since tor last worked for [`STABLE_UPTIME`] or the user started it.
    restarts: u32,
    /// tor failed and is started again at this time.
    restart_at: Option<std::time::Instant>,
    tor_version: Option<String>,
    last_bandwidth: Option<(u64, u64)>,
    /// Session counters already added to the all-time totals.
    totals_seen: (u64, u64),
    totals_dirty: bool,
    last_totals_save: std::time::Instant,
    exit_proxy: Option<ExitProxyHandle>,
    exit_rx: Option<mpsc::Receiver<ExitProxyEvent>>,
    server_address: String,
    upnp_status: String,
    server_info_pending: bool,
    schedule: tcp_tor::scanner::ScanSchedule,
    scanner: Option<tcp_tor::scanner::ScannerHandle>,
    scan_rx: Option<mpsc::Receiver<tcp_tor::scanner::ScanEvent>>,
    scan_progress: Option<watch::Receiver<tcp_tor::scanner::ScanProgress>>,
    scan_total: usize,
    scan_selection: std::collections::HashSet<String>,
    relays_dirty: bool,
    auto_select_pending: bool,
    last_auto_scan: std::time::Instant,
    last_update_check: Option<std::time::Instant>,
    /// Bridge lines written by the last apply (`SaveBridgesData`).
    active_bridges: Vec<String>,
    /// A bridge was marked dead by `CheckDirFetches`: re-apply bridges (`BridgesRecalculate`).
    bridges_recalculate: bool,
    last_bridges_apply: std::time::Instant,
    last_circuits_publish: std::time::Instant,
    /// `Routers/CurrentFilter` as last set by the Relays panel.
    relay_filter_state: RoutersFilterState,
    /// `LastNewDescriptorsDate`: mtime of `cached-descriptors.new` at the last load.
    new_descriptors_date: Option<SystemTime>,
}

impl Controller {
    fn new(sink: EventSink, paths: Paths, settings: Settings) -> Self {
        let relay_filter_state = RoutersFilterState::parse(&settings.routers.current_filter);
        let wake_sink = sink.clone();
        let waker: tcp_tor::Waker = Arc::new(move || wake_sink.wake());
        let (net, net_rx) = NetHandle::new(waker.clone());
        let status = ClientStatus { profile: paths.profile.clone(), ..ClientStatus::default() };
        Self {
            sink,
            waker,
            paths,
            settings,
            status,
            tor: None,
            process_rx: None,
            connect_rx: None,
            control: None,
            control_rx: None,
            updates: None,
            previous_cookie: None,
            net,
            net_rx,
            circuits: CircuitState::new(),
            circuits_dirty: false,
            revision: 0,
            db: RouterDb::default(),
            geoip: Arc::default(),
            geoip_rx: None,
            cache_rx: None,
            relay_filter: tcp_core::routers::RelayFilter::default(),
            log_file: None,
            stopping: false,
            restarts: 0,
            restart_at: None,
            tor_version: None,
            last_bandwidth: None,
            totals_seen: (0, 0),
            totals_dirty: false,
            last_totals_save: std::time::Instant::now(),
            exit_proxy: None,
            exit_rx: None,
            server_address: String::new(),
            upnp_status: String::new(),
            server_info_pending: false,
            schedule: tcp_tor::scanner::ScanSchedule::new(),
            scanner: None,
            scan_rx: None,
            scan_progress: None,
            scan_total: 0,
            scan_selection: Default::default(),
            relays_dirty: false,
            auto_select_pending: false,
            last_auto_scan: std::time::Instant::now(),
            last_update_check: None,
            active_bridges: Vec::new(),
            bridges_recalculate: false,
            last_bridges_apply: std::time::Instant::now(),
            relay_filter_state,
            last_circuits_publish: std::time::Instant::now(),
            new_descriptors_date: None,
        }
    }

    fn emit(&self, event: AppEvent) {
        let _ = self.sink.send(event);
    }

    fn notice(&self, text: impl Into<String>) {
        self.emit(AppEvent::Error(text.into()));
    }

    /// Red icon until tor works again or is started again.
    fn set_failed(&mut self, failed: bool) {
        if self.status.failed != failed {
            self.status.failed = failed;
            self.publish_status();
        }
    }

    fn publish_status(&self) {
        self.emit(AppEvent::Status(Box::new(self.status.clone())));
    }

    async fn run(&mut self, mut commands: mpsc::UnboundedReceiver<Message>) {
        self.startup().await;
        let mut tick = tokio::time::interval(Duration::from_millis(500));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                message = commands.recv() => match message {
                    Some(Message::Command(command)) => self.command(command).await,
                    Some(Message::Shutdown(ack)) => {
                        self.shutdown().await;
                        let _ = ack.send(());
                        return;
                    }
                    None => break,
                },
                Some(event) = recv_opt(&mut self.process_rx) => self.process_event(event).await,
                Some(result) = once_opt(&mut self.connect_rx) => self.connected(result).await,
                Some(event) = recv_opt(&mut self.control_rx) => self.control_event(event).await,
                Some(()) = changed_opt(&mut self.updates) => self.updates_changed().await,
                Some(event) = self.net_rx.recv() => self.net_event(event),
                Some(event) = recv_opt(&mut self.exit_rx) => self.exit_proxy_event(event),
                Some(event) = recv_opt(&mut self.scan_rx) => self.scan_event(event),
                Some(db) = once_opt(&mut self.geoip_rx) => {
                    self.geoip = Arc::new(db);
                    self.emit(AppEvent::GeoIp(self.geoip.clone()));
                    self.db.refresh_geoip(&self.geoip);
                    self.publish_relays();
                }
                Some(result) = once_opt(&mut self.cache_rx) => self.cache_loaded(result),
                _ = tick.tick() => self.tick().await,
            }
        }
        self.shutdown().await;
    }

    // ---- startup / settings -------------------------------------------------------

    async fn startup(&mut self) {
        self.refresh_totals_status();
        self.status.socks = self.socks_text();
        self.status.http = self.http_text();
        self.publish_status();
        if let Err(e) = self.paths.create_directories() {
            self.notice(format!("{}: {e}", tr("gui.err.dirs", "Cannot create profile directories")));
        }
        // GeoIP files load off the async workers (≈200k lines each).
        let v4 = self.paths.find_geoip("geoip");
        let v6 = self.paths.find_geoip("geoip6");
        let (tx, rx) = oneshot::channel();
        self.geoip_rx = Some(rx);
        let waker = self.waker.clone();
        tokio::task::spawn_blocking(move || {
            let mut db = GeoIpDb::default();
            if let Some(p) = v4.and_then(|p| File::open(p).ok())
                && let Err(e) = db.load_ipv4(BufReader::new(p))
            {
                tracing::warn!("geoip: {e}");
            }
            if let Some(p) = v6.and_then(|p| File::open(p).ok())
                && let Err(e) = db.load_ipv6(BufReader::new(p))
            {
                tracing::warn!("geoip6: {e}");
            }
            let _ = tx.send(db);
            waker();
        });
        if self.settings.main.use_network_cache {
            let _ = self.db.load_network_cache(&self.paths.network_cache_file);
        }
        if let Err(e) = self.db.load_bridges_cache(&self.paths.bridges_cache_file) {
            tracing::warn!("bridges cache: {e}");
        }
        self.load_node_lists();
        if self.settings.routers.load_cached_routers_on_startup {
            self.load_tor_cache();
        }
        if let Some(exe) = self.paths.find_tor() {
            let info = tcp_tor::process::resolve_tor_version(
                &exe,
                Some(&self.paths.tor_state_file),
                &self.settings.main.tor_file_id,
                Duration::from_secs(10),
            )
            .await;
            if info.version != "0.0.0.0" && !info.version.is_empty() {
                self.status.version = info.version.clone();
                self.tor_version = Some(info.version);
            }
            self.publish_status();
        } else {
            self.notice(tr("gui.err.no_tor", "tor executable not found (Tor folder next to the program or tor in PATH)"));
        }
        if self.settings.main.connect_on_startup {
            self.start_tor().await;
        }
    }

    fn socks_text(&self) -> String {
        let n = &self.settings.network;
        if n.use_socks || n.use_exit_chain { format!("{}:{}", n.socks_host, n.socks_port) } else { String::new() }
    }

    fn http_text(&self) -> String {
        let n = &self.settings.network;
        if n.use_http_tunnel { format!("{}:{}", n.http_tunnel_host, n.http_tunnel_port) } else { String::new() }
    }

    fn apply_env(&self) -> ApplyEnv {
        ApplyEnv {
            paths: Some(self.paths.clone()),
            tor_version: self.tor_version.clone(),
            geoip_v4: self.paths.find_geoip("geoip"),
            geoip_v6: self.paths.find_geoip("geoip6"),
            tor_running: self.control.is_some(),
            file_bridges: self.file_bridges(),
            favorite_guards: None,
            tor_exe: self.paths.find_tor(),
        }
    }

    /// `LoadBridgesFromFile`: one bridge per line, with or without a leading `Bridge `.
    fn file_bridges(&self) -> Option<Vec<String>> {
        let n = &self.settings.network;
        if n.bridges_type != tcp_core::settings::BridgesType::File || n.bridges_file_name.trim().is_empty() {
            return None;
        }
        let path = self.paths.get_real_dir(n.bridges_file_name.trim());
        let text = std::fs::read_to_string(&path).ok()?;
        Some(
            text.lines()
                .map(str::trim)
                .filter(|l| !l.is_empty() && !l.starts_with('#'))
                .map(|l| l.strip_prefix("Bridge ").unwrap_or(l).trim().to_owned())
                .collect(),
        )
    }

    /// `ApplyOptions` → torrc. Returns `false` (after telling the user) on failure.
    fn write_torrc(&mut self) -> bool {
        let path = self.paths.torrc_file.clone();
        let mut torrc = match ConfigFile::load(&path) {
            Ok(t) => t,
            Err(ConfigError::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => {
                let mut t = ConfigFile::default();
                t.file_name = Some(path.clone());
                t
            }
            Err(e) => {
                self.notice(format!("torrc: {e}"));
                return false;
            }
        };
        let env = self.apply_env();
        match apply_settings_with(&self.settings, &mut torrc, &env, Some(&self.db)) {
            Ok(outcome) => {
                self.settings.main.hashed_control_password = outcome.hashed_control_password;
                self.active_bridges = outcome.bridges;
                for w in &outcome.warnings {
                    self.notice(issue_text(w));
                }
            }
            Err(ApplyError::Invalid(issues)) => {
                let text = issues.iter().map(issue_text).collect::<Vec<_>>().join("; ");
                self.notice(text);
                return false;
            }
            Err(ApplyError::Config(e)) => {
                self.notice(format!("torrc: {e}"));
                return false;
            }
        }
        if let Err(e) = torrc.save_to(&path, ConfigFlags::empty()) {
            self.notice(format!("torrc: {e}"));
            return false;
        }
        true
    }

    fn save_settings(&self) {
        if let Err(e) = self.settings.save(&self.paths.settings_file) {
            self.notice(format!("settings.toml: {e}"));
        }
    }

    async fn apply_new_settings(&mut self, settings: Settings) {
        // The runtime owns the traffic totals and scan dates; the GUI copy may be stale.
        let status = self.settings.status.clone();
        let scanner = self.settings.scanner.clone();
        let current_filter = std::mem::take(&mut self.settings.routers.current_filter);
        let old_chain = exit_chain(&self.settings);
        self.settings = settings;
        // The Relays panel owns the current filter (it never goes through Options).
        self.settings.routers.current_filter = current_filter;
        self.settings.status.total_dl = status.total_dl;
        self.settings.status.total_ul = status.total_ul;
        self.settings.status.total_start_date = status.total_start_date;
        self.settings.scanner.last_full_scan_date = scanner.last_full_scan_date;
        self.settings.scanner.last_partial_scan_date = scanner.last_partial_scan_date;
        self.settings.scanner.last_partial_scans_counts = scanner.last_partial_scans_counts;
        self.refresh_totals_status();
        self.load_node_lists();
        self.publish_relays();
        self.status.socks = self.socks_text();
        self.status.http = self.http_text();
        if let Some(handle) = &self.exit_proxy {
            let n = &self.settings.network;
            handle.set_tor_socks(&n.socks_host, n.socks_port as u16);
            handle.set_list(exit_proxy_list(&self.settings));
        }
        let chain = exit_chain(&self.settings);
        if self.status.state == ConnectionState::Running && chain != old_chain {
            if chain.is_some() {
                self.start_exit_chain_soon();
            } else if let Some(handle) = &self.exit_proxy {
                handle.stop_server().await;
                self.status.exit_chain.clear();
            }
        }
        if self.control.is_some() {
            self.server_info_pending = true;
        } else {
            self.update_server_info();
        }
        // Program settings are always kept; torrc is only rewritten when the tor
        // options are valid (write_torrc already told the user why not). A rejected
        // torrc also keeps tor from starting with stale or unsafe options.
        let torrc_ok = self.write_torrc();
        self.save_settings();
        if torrc_ok
            && let Some(control) = &self.control
                && let Err(e) = control.signal("RELOAD").await
            {
                self.notice(format!("SIGNAL RELOAD: {e}"));
            }
        self.publish_status();
    }

    /// Settings node lists → `RouterDb::nodes` / `country_filter` (`LoadNodesList`,
    /// `LoadRoutersCountries`).
    fn load_node_lists(&mut self) {
        use tcp_core::model::{NodeTypes, country_id};
        use tcp_core::routers::NodeEntry;
        self.db.nodes.clear();
        let r = &self.settings.routers;
        for (list, kind) in [
            (&r.entry_nodes, NodeTypes::ENTRY),
            (&r.middle_nodes, NodeTypes::MIDDLE),
            (&r.exit_nodes, NodeTypes::EXIT),
            (&r.exclude_nodes, NodeTypes::EXCLUDE),
        ] {
            for token in list.split(',').map(str::trim).filter(|t| !t.is_empty()) {
                if let Ok(entry) = token.parse::<NodeEntry>() {
                    *self.db.nodes.entry(entry).or_default() |= kind;
                }
            }
        }
        self.db.country_filter.clear();
        let f = &self.settings.filter;
        for (list, kind) in [
            (&f.entry_nodes, NodeTypes::ENTRY),
            (&f.middle_nodes, NodeTypes::MIDDLE),
            (&f.exit_nodes, NodeTypes::EXIT),
        ] {
            for token in list.split(',') {
                let code = token.trim().trim_start_matches('{').trim_end_matches('}');
                if let Some(id) = country_id(code) {
                    *self.db.country_filter.entry(id).or_default() |= kind;
                }
            }
        }
    }

    /// `RouterDb::nodes` → settings strings (`SaveNodesList`).
    fn store_node_lists(&mut self) {
        use tcp_core::model::NodeTypes;
        let mut lists: [Vec<String>; 4] = Default::default();
        for (entry, kinds) in &self.db.nodes {
            for (i, kind) in [NodeTypes::ENTRY, NodeTypes::MIDDLE, NodeTypes::EXIT, NodeTypes::EXCLUDE]
                .into_iter()
                .enumerate()
            {
                if kinds.contains(kind) {
                    lists[i].push(entry.to_string());
                }
            }
        }
        for list in &mut lists {
            list.sort();
        }
        let r = &mut self.settings.routers;
        let [entry, middle, exit, exclude] = lists;
        r.entry_nodes = entry.join(",");
        r.middle_nodes = middle.join(",");
        r.exit_nodes = exit.join(",");
        r.exclude_nodes = exclude.join(",");
    }

    /// `LoadRoutersFilterData` → filter: the used bridges and fallback directories
    /// come from the current settings.
    fn update_relay_filter(&mut self) {
        let state = &self.relay_filter_state;
        let mut filter = match state.to_filter() {
            Ok(filter) => filter,
            Err(_) => RoutersFilterState { query_text: String::new(), ..state.clone() }.to_filter().unwrap_or_default(),
        };
        if filter.selected_bridges_only {
            filter.selected_bridges = self
                .active_bridges
                .iter()
                .filter_map(|line| tcp_core::bridge::parse_bridge(line).ok())
                .filter(|b| !b.hash.is_empty())
                .map(|b| b.hash.to_ascii_uppercase())
                .collect();
        }
        if filter.fallback_dirs_only {
            let l = &self.settings.lists;
            let list = match l.fallback_dirs_type {
                tcp_core::settings::FallbackDirsType::Builtin => {
                    tcp_core::settings::BuiltinDefaults::get().fallback_dirs.clone()
                }
                tcp_core::settings::FallbackDirsType::User => self.settings.fallback_dirs.clone(),
            };
            filter.fallback_sockets = list
                .iter()
                .filter_map(|line| tcp_core::bridge::parse_fallback_dir(line.trim()).ok())
                .map(|f| (f.ipv4, f.ipv4_port))
                .collect();
        }
        self.relay_filter = filter;
    }

    /// Apply settings changed by a menu and send them back to the Options panel.
    async fn apply_and_publish(&mut self, settings: Settings) {
        self.apply_new_settings(settings).await;
        self.emit(AppEvent::SettingsChanged(Box::new(self.settings.clone())));
    }

    /// `ClearRouters`, `miClearRoutersIncorrectClick`, `miClearRoutersAbsentClick`.
    async fn clear_lists(&mut self, what: crate::view_model::ClearLists) {
        use crate::view_model::ClearLists as C;
        let r = &self.settings.routers;
        match what {
            C::Types(types) => self.db.clear_node_types(types),
            C::Incorrect => {
                let conversion = tcp_core::routers::ConversionOptions {
                    enabled: r.enable_convert_nodes_on_incorrect_clear,
                    ipv4: r.convert_ip_nodes,
                    cidr: r.convert_cidr_nodes,
                    country: r.convert_country_nodes,
                    ignore_exclude: r.ignore_convert_exclude_nodes,
                    invert: false,
                };
                self.db.clear_incorrect(conversion);
            }
            C::Absent { preserve_excludes } => {
                let native = self.settings.filter.exclude_bridges_when_counting;
                self.db.clear_absent(preserve_excludes, native);
            }
        }
        self.store_node_lists();
        let settings = self.settings.clone();
        self.apply_and_publish(settings).await;
    }

    /// `AddToNodesListClick` / `RemoveFromNodeListClick` with the `ConvertNodes` options.
    async fn node_action(&mut self, entries: Vec<String>, kind: tcp_core::model::NodeType, add: bool, invert: bool) {
        use tcp_core::routers::{ConversionOptions, NodeEntry};
        let r = &self.settings.routers;
        let conversion = ConversionOptions {
            enabled: if add { r.enable_convert_nodes_on_add_to_nodes_list } else { r.enable_convert_nodes_on_remove_from_nodes_list },
            ipv4: r.convert_ip_nodes,
            cidr: r.convert_cidr_nodes,
            country: r.convert_country_nodes,
            ignore_exclude: r.ignore_convert_exclude_nodes,
            invert,
        };
        let entries: Vec<NodeEntry> = entries.iter().filter_map(|e| e.parse().ok()).collect();
        if add {
            let avoid = r.avoid_adding_incorrect_nodes;
            for entry in entries {
                self.db.add_node(entry, kind, conversion, avoid);
            }
        } else {
            self.db.remove_nodes(&entries, kind, conversion);
        }
        self.store_node_lists();
        // Turning a list on when the user puts relays into it (Delphi enables the list label).
        let l = &mut self.settings.lists;
        match kind {
            tcp_core::model::NodeType::Entry if add => l.use_favorites_entry = 1,
            tcp_core::model::NodeType::Middle if add => l.use_favorites_middle = 1,
            tcp_core::model::NodeType::Exit if add => l.use_favorites_exit = 1,
            tcp_core::model::NodeType::Exclude if add => l.use_exclude_nodes = 1,
            _ => {}
        }
        let settings = self.settings.clone();
        self.apply_new_settings(settings).await;
        self.emit(AppEvent::SettingsChanged(Box::new(self.settings.clone())));
    }

    // ---- commands ----------------------------------------------------------------

    async fn command(&mut self, command: AppCommand) {
        match command {
            AppCommand::CheckUpdate => self.check_update(true),
            AppCommand::InstallUpdate(version) => self.install_update(version),
            AppCommand::Start => {
                if self.tor.is_some() {
                    self.stop_tor().await;
                } else {
                    self.restarts = 0;
                    self.start_tor().await;
                }
            }
            AppCommand::Stop => self.stop_tor().await,
            AppCommand::ChangeCircuit => {
                if let Some(control) = self.control.clone() {
                    match control.new_identity().await {
                        Ok(_) => {
                            self.status.exit_ip.clear();
                            self.status.country.clear();
                            self.status.country_code.clear();
                            self.publish_status();
                            self.check_exit_soon();
                        }
                        Err(e) => self.notice(format!("NEWNYM: {e}")),
                    }
                }
            }
            AppCommand::CloseCircuit(id) => {
                if let Some(control) = self.control.clone()
                    && let Err(e) = control.close_circuit(&id, false).await {
                        self.notice(format!("CLOSECIRCUIT {id}: {e}"));
                    }
            }
            AppCommand::RefreshRelays => {
                if self.tor.is_some() || self.settings.routers.load_cached_routers_on_startup {
                    self.load_tor_cache();
                } else {
                    self.publish_relays();
                }
            }
            AppCommand::RelaysFilter(state) => {
                self.settings.routers.current_filter = state.encode();
                self.relay_filter_state = state;
                self.update_relay_filter();
                self.publish_relays();
            }
            AppCommand::NodeAction { entries, kind, add, invert } => self.node_action(entries, kind, add, invert).await,
            AppCommand::ClearLists(what) => self.clear_lists(what).await,
            AppCommand::UseAsBridge(line) => {
                let mut settings = self.settings.clone();
                let n = &mut settings.network;
                n.use_bridges = true;
                n.use_preferred_bridge = true;
                n.preferred_bridge = line;
                self.apply_and_publish(settings).await;
            }
            AppCommand::DisableBridges { preferred_only } => {
                let mut settings = self.settings.clone();
                if preferred_only {
                    settings.network.use_preferred_bridge = false;
                } else {
                    settings.network.use_bridges = false;
                }
                self.apply_and_publish(settings).await;
            }
            AppCommand::NodeMenu(id) => {
                if let Some(menu) = self.db.node_menu(&id) {
                    self.emit(AppEvent::NodeMenu(Box::new(menu)));
                }
            }
            AppCommand::CheckExitProxies(key) => self.check_exit_proxies(key.as_deref()),
            AppCommand::Scan { scan_type, purpose, ids } => self.request_scan(scan_type, purpose, ids),
            AppCommand::StopScan => self.stop_scan(),
            AppCommand::AutoSelect => self.auto_select().await,
            AppCommand::CircuitsView { purpose_filter, hide_without_streams, always_show_exit } => {
                let c = &mut self.settings.circuits;
                c.purpose_filter = tcp_core::settings::SettingMask(purpose_filter);
                c.hide_circuits_without_streams = hide_without_streams;
                c.always_show_exit_circuit = always_show_exit;
                self.save_settings();
                self.publish_circuits();
            }
            AppCommand::CloseStreams(ids) => {
                if let Some(control) = self.control.clone()
                    && let Err(e) = control.close_streams(&ids).await {
                        self.notice(format!("CLOSESTREAM: {e}"));
                    }
            }
            AppCommand::CloseCircuitStreams(circuit) => {
                let ids: Vec<String> = self
                    .circuits
                    .streams
                    .iter()
                    .filter(|(_, s)| s.circuit_id == circuit)
                    .map(|(id, _)| id.clone())
                    .collect();
                if !ids.is_empty()
                    && let Some(control) = self.control.clone()
                    && let Err(e) = control.close_streams(&ids).await
                {
                    self.notice(format!("CLOSESTREAM: {e}"));
                }
            }
            AppCommand::RefreshCircuits => self.publish_circuits(),
            AppCommand::Extract { ids, format } => self.extract(&ids, format),
            AppCommand::SaveUiSettings(ui) => {
                let m = &mut self.settings.main;
                m.minimize_on_event = ui.main.minimize_on_event;
                m.minimize_to_tray = ui.main.minimize_to_tray;
                m.stay_on_top = ui.main.stay_on_top;
                let log = &mut self.settings.log;
                let reopen = (log.write_log_file, log.separate_type) != (ui.log.write_log_file, ui.log.separate_type);
                log.auto_clear = ui.log.auto_clear;
                log.auto_scroll = ui.log.auto_scroll;
                log.word_wrap = ui.log.word_wrap;
                log.use_lines_limit = ui.log.use_lines_limit;
                log.lines_limit = ui.log.lines_limit;
                log.log_auto_del_type = ui.log.log_auto_del_type;
                log.scroll_bars = ui.log.scroll_bars;
                log.separate_type = ui.log.separate_type;
                log.write_log_file = ui.log.write_log_file;
                if self.settings.exit_proxies != ui.exit_proxies {
                    self.settings.exit_proxies = ui.exit_proxies.clone();
                    if let Some(handle) = &self.exit_proxy {
                        handle.set_list(exit_proxy_list(&self.settings));
                    }
                }
                self.settings.scanner.manual_ping_measure = ui.scanner.manual_ping_measure;
                self.settings.scanner.manual_detect_alive_nodes = ui.scanner.manual_detect_alive_nodes;
                self.settings.network.check_ip_proxy_type = ui.network.check_ip_proxy_type;
                let (r, u) = (&mut self.settings.routers, &ui.routers);
                let flags_hint = r.routers_show_flags_hint != u.routers_show_flags_hint;
                r.load_cached_routers_on_startup = u.load_cached_routers_on_startup;
                r.routers_show_flags_hint = u.routers_show_flags_hint;
                r.disable_selection_un_suitable_as_bridge = u.disable_selection_un_suitable_as_bridge;
                r.enable_convert_nodes_on_incorrect_clear = u.enable_convert_nodes_on_incorrect_clear;
                r.enable_convert_nodes_on_add_to_nodes_list = u.enable_convert_nodes_on_add_to_nodes_list;
                r.enable_convert_nodes_on_remove_from_nodes_list = u.enable_convert_nodes_on_remove_from_nodes_list;
                r.convert_ip_nodes = u.convert_ip_nodes;
                r.convert_cidr_nodes = u.convert_cidr_nodes;
                r.convert_country_nodes = u.convert_country_nodes;
                r.ignore_convert_exclude_nodes = u.ignore_convert_exclude_nodes;
                r.avoid_adding_incorrect_nodes = u.avoid_adding_incorrect_nodes;
                r.disable_filters_on_user_query = u.disable_filters_on_user_query;
                r.disable_filters_on_authority_or_bridge = u.disable_filters_on_authority_or_bridge;
                r.default_filter = u.default_filter.clone();
                if flags_hint {
                    self.relays_dirty = true;
                }
                let (c, u) = (&mut self.settings.circuits, &ui.circuits);
                let events = (c.show_circuits_traffic, c.show_streams_traffic) != (u.show_circuits_traffic, u.show_streams_traffic);
                let redraw = (c.show_port_along_with_ip, c.circuits_show_flags_hint) != (u.show_port_along_with_ip, u.circuits_show_flags_hint);
                c.select_exit_circuit_when_it_changes = u.select_exit_circuit_when_it_changes;
                c.show_circuits_traffic = u.show_circuits_traffic;
                c.show_streams_traffic = u.show_streams_traffic;
                c.show_streams_info = u.show_streams_info;
                c.circuits_show_flags_hint = u.circuits_show_flags_hint;
                c.show_port_along_with_ip = u.show_port_along_with_ip;
                c.update_interval = u.update_interval;
                self.settings.status.current_traffic_period = ui.status.current_traffic_period;
                if self.settings.status.enable_totals_counter != ui.status.enable_totals_counter {
                    self.settings.status.enable_totals_counter = ui.status.enable_totals_counter;
                    self.refresh_totals_status();
                    self.publish_status();
                }
                if redraw {
                    self.circuits_dirty = true;
                }
                // ShowTrafficSelect: subscribe to CIRC_BW / STREAM_BW only when shown.
                if events && let Some(control) = self.control.clone() {
                    let list = tcp_tor::control::control_events(
                        self.settings.server.server_mode != tcp_core::settings::ServerMode::Disabled,
                        self.settings.circuits.show_circuits_traffic,
                        self.settings.circuits.show_streams_traffic,
                    );
                    if let Err(e) = control.command(format!("SETEVENTS {} NEWCONSENSUS", list.join(" "))).await {
                        self.notice(format!("SETEVENTS: {e}"));
                    }
                }
                if reopen && self.tor.is_some() {
                    self.open_log_file();
                }
                self.save_settings();
            }
            AppCommand::Maintenance(op) => self.maintenance(op).await,
            AppCommand::ResetTotals => {
                let st = &mut self.settings.status;
                st.total_dl = 0;
                st.total_ul = 0;
                st.total_start_date = scan::now_unix();
                self.save_settings();
                self.refresh_totals_status();
                self.publish_status();
            }
            AppCommand::DestroyExitCircuits => {
                if let Some(control) = self.control.clone()
                    && let Err(e) = control.destroy_exit_circuits(&self.circuits).await {
                        self.notice(format!("CLOSECIRCUIT: {e}"));
                    }
            }
            AppCommand::ApplySettings(settings) => self.apply_new_settings(*settings).await,
            AppCommand::ApplyOptions => {
                let settings = self.settings.clone();
                self.apply_new_settings(settings).await;
            }
            AppCommand::ToggleVisible | AppCommand::ShowPanel(_) | AppCommand::Exit => {}
        }
    }

    // ---- tor lifecycle -------------------------------------------------------------

    async fn start_tor(&mut self) {
        if self.tor.is_some() {
            return;
        }
        // Every early return below is a failed start.
        self.restart_at = None;
        self.status.state = ConnectionState::Stopped;
        self.status.failed = true;
        self.publish_status();
        let Some(exe) = self.paths.find_tor() else {
            self.notice(tr("gui.err.no_tor", "tor executable not found (Tor folder next to the program or tor in PATH)"));
            return;
        };
        if !self.write_torrc() {
            return;
        }
        self.prepare_logs();
        self.open_log_file();
        let (tx, rx) = mpsc::channel(256);
        let mut launch = TorLaunch::new(exe, self.paths.torrc_file.clone());
        launch.working_dir = Some(self.paths.user_dir.clone());
        match TorProcess::start(launch, tx, self.waker.clone()).await {
            Ok(handle) => {
                let started = handle.started_at();
                self.tor = Some(handle);
                self.process_rx = Some(rx);
                self.stopping = false;
                self.status.state = ConnectionState::Connecting(0);
                self.status.failed = false;
                self.publish_status();
                self.connect_control(started);
            }
            Err(e) => self.notice(format!("{}: {e}", tr("gui.err.start", "Cannot start tor"))),
        }
    }

    fn connect_control(&mut self, started: SystemTime) {
        let address = SocketAddr::from(([127, 0, 0, 1], self.settings.main.control_port as u16));
        let mut config = match self.settings.main.auth_method {
            tcp_core::settings::AuthMethod::Password if !self.settings.main.control_password.is_empty() => {
                let mut c = ControlConfig::cookie(address, PathBuf::new());
                c.authentication =
                    tcp_tor::control::Authentication::Password(self.settings.main.control_password.clone());
                c
            }
            _ => ControlConfig::cookie(address, self.paths.tor_data_dir.join("control_auth_cookie")),
        };
        config.events = control_events(
            self.settings.server.server_mode != tcp_core::settings::ServerMode::Disabled,
            self.settings.circuits.show_circuits_traffic,
            self.settings.circuits.show_streams_traffic,
        );
        config.events.push("NEWCONSENSUS".into());
        config.timeout = Duration::from_secs(60);
        config.cookie_not_before = Some(started);
        config.previous_cookie = self.previous_cookie.clone();
        let (tx, rx) = oneshot::channel();
        self.connect_rx = Some(rx);
        let waker = self.waker.clone();
        tokio::spawn(async move {
            let result = ControlClient::connect(config, waker.clone()).await;
            let _ = tx.send(result);
            waker();
        });
    }

    async fn connected(&mut self, result: Connect) {
        match result {
            Ok((control, events)) => {
                if let Some(tor) = &self.tor {
                    tor.set_connected(true);
                }
                self.previous_cookie = control.cookie_identity().cloned();
                self.updates = Some(control.updates());
                self.control_rx = Some(events);
                if let Ok(values) = control.get_info(&["version"]).await {
                    for v in values {
                        if let InfoValue::Version(v) = v {
                            self.status.version = v.split_whitespace().next().unwrap_or(&v).to_owned();
                        }
                    }
                }
                if let Ok(snapshot) = control.snapshot().await {
                    self.circuits.replace_snapshot(&snapshot);
                    self.circuits_dirty = true;
                }
                self.control = Some(control);
                self.publish_status();
            }
            Err(e) => {
                if !self.stopping {
                    self.notice(format!("{}: {e}", tr("gui.err.control", "Control port connection failed")));
                    self.stop_tor().await;
                    self.set_failed(true);
                }
            }
        }
    }

    async fn stop_tor(&mut self) {
        let restarting = self.restart_at.take().is_some();
        let Some(tor) = self.tor.take() else {
            if restarting {
                self.after_stop();
            }
            return;
        };
        self.stopping = true;
        let control = self.control.take();
        let result = tor
            .stop_graceful(|| async move {
                let accepted = match control {
                    Some(c) => c.signal("HALT").await.is_ok(),
                    None => false,
                };
                tracing::debug!("SIGNAL HALT accepted: {accepted}");
                accepted
            })
            .await;
        if let Err(e) = result {
            self.notice(format!("tor: {e}"));
        }
        self.drain_process_logs(&tor);
        self.after_stop();
    }

    fn after_stop(&mut self) {
        if let Some(handle) = self.exit_proxy.take() {
            tokio::spawn(async move { handle.shutdown().await });
        }
        self.exit_rx = None;
        self.status.exit_chain.clear();
        self.server_address.clear();
        self.process_rx = None;
        self.connect_rx = None;
        self.control = None;
        self.control_rx = None;
        self.updates = None;
        self.circuits.clear();
        self.circuits_dirty = true;
        self.last_bandwidth = None;
        self.totals_seen = (0, 0);
        self.status.state = ConnectionState::Stopped;
        self.status.failed = false;
        self.status.exit_ip.clear();
        self.status.country.clear();
        self.status.country_code.clear();
        self.publish_status();
        self.publish_circuits();
        if self.settings.main.use_network_cache {
            let _ = self.db.save_network_cache(&self.paths.network_cache_file);
        }
    }

    /// `RestartTor`: tor stopped by itself after `uptime`. Unlike Delphi, gives up in the end.
    fn restart_later(&mut self, error: String, uptime: Duration) {
        if uptime >= STABLE_UPTIME {
            self.restarts = 0;
        }
        self.status.failed = true;
        let mut text = error;
        if self.settings.main.restart_on_control_fail && self.restarts < MAX_RESTARTS {
            self.restarts += 1;
            self.restart_at = Some(std::time::Instant::now() + Duration::from_secs(1 << self.restarts));
            // Not `Stopped`: the button has to offer to cancel the restart.
            self.status.state = ConnectionState::Connecting(0);
            let attempt = tr("gui.restarting", "Restarting, attempt %s of %s");
            let attempt = tcp_core::i18n::format_placeholders(&attempt, &[&self.restarts, &MAX_RESTARTS]);
            text = format!("{text}. {attempt}");
        }
        self.publish_status();
        self.log(LogSeverity::Warn, text.clone(), SystemTime::now());
        self.notice(text);
    }

    async fn shutdown(&mut self) {
        self.stop_tor().await;
        self.save_settings();
    }

    async fn process_event(&mut self, event: ProcessEvent) {
        match event {
            ProcessEvent::LogsAvailable => {
                if let Some(tor) = self.tor.clone() {
                    self.drain_process_logs(&tor);
                }
            }
            ProcessEvent::ConfigError => {
                self.notice(tr("236", "Error parsing torrc configuration file, see log for details"));
            }
            ProcessEvent::Exited(info) => {
                let mut uptime = Duration::ZERO;
                if let Some(tor) = self.tor.take() {
                    self.drain_process_logs(&tor);
                    uptime = tor.started_at().elapsed().unwrap_or_default();
                }
                self.after_stop();
                if self.stopping {
                    return;
                }
                let error = format!("{} ({:?})", tr("gui.err.exited", "tor exited"), info.reason);
                if info.reason == ExitReason::ConfigError {
                    self.notice(error);
                    self.set_failed(true);
                } else {
                    self.restart_later(error, uptime);
                }
            }
            ProcessEvent::Started { .. } => {}
        }
    }

    // ---- logs ------------------------------------------------------------------------

    /// `TorLogFile := GetLogFileName(SeparateType)`; appended to while tor runs.
    fn open_log_file(&mut self) {
        self.log_file = None;
        let log = &self.settings.log;
        if !log.write_log_file || std::fs::create_dir_all(&self.paths.logs_dir).is_err() {
            return;
        }
        let path = tcp_core::format::get_log_file_name(&self.paths.logs_dir, log.separate_type.delphi_index());
        self.log_file = OpenOptions::new().create(true).append(true).open(path).ok();
    }

    /// `StartTor`: `DeleteFiles(LogsDir + '*.log', LogAutoDelHours * 3600)` and `miAutoClear`.
    fn prepare_logs(&mut self) {
        if let Some(hours) = self.settings.log.log_auto_del_type.hours() {
            self.log_file = None;
            tcp_core::paths::delete_old_files(&self.paths.logs_dir, "log", Duration::from_secs(hours * 3600));
        }
        // After a failure the log shows its reason.
        if self.settings.log.auto_clear && self.restarts == 0 {
            self.emit(AppEvent::ClearLog);
        }
    }

    fn drain_process_logs(&mut self, tor: &TorHandle) {
        let batch = tor.drain_logs();
        for line in batch.lines {
            self.log(line.severity, line.text, line.received);
        }
    }

    fn log(&mut self, severity: LogSeverity, text: String, at: SystemTime) {
        let level = match severity {
            LogSeverity::Debug => LogLevel::Debug,
            LogSeverity::Info => LogLevel::Info,
            LogSeverity::Notice | LogSeverity::Unknown => LogLevel::Notice,
            LogSeverity::Warn => LogLevel::Warn,
            LogSeverity::Err => LogLevel::Error,
        };
        let time = clock_time(at);
        let text = strip_tor_prefix(&text).to_owned();
        if let Some(file) = &mut self.log_file {
            let _ = writeln!(file, "{time} {text}");
        }
        // Bootstrap progress also arrives as log text before the control port is up.
        if let Some(p) = text.find("Bootstrapped ").and_then(|i| {
            text[i + 13..].split('%').next().and_then(|n| n.trim().parse::<u8>().ok())
        }) {
            self.bootstrap(p);
        }
        self.emit(AppEvent::Log(LogLine { time, level, text }));
    }

    // ---- control events ----------------------------------------------------------------

    async fn control_event(&mut self, event: ControlEvent) {
        match event {
            ControlEvent::Tor(event) => {
                match &event {
                    TorEvent::StatusClient(TorClientStatus::Bootstrap { progress, severity, .. }) => {
                        self.bootstrap(*progress);
                        // Tor reports a connection problem as a warning about the current step.
                        self.set_failed(matches!(severity.as_str(), "WARN" | "ERR"));
                    }
                    TorEvent::StatusClient(TorClientStatus::CircuitNotEstablished { .. }) => self.set_failed(true),
                    TorEvent::StatusClient(TorClientStatus::CircuitEstablished) => self.set_failed(false),
                    TorEvent::NewConsensus { .. } => self.load_tor_cache(),
                    _ => {}
                }
                let changes = self.circuits.apply(&event);
                if changes.circuits || changes.streams {
                    self.circuits_dirty = true;
                }
                if let Some(exit) = changes.user_stream_exit {
                    if self.settings.circuits.select_exit_circuit_when_it_changes
                        && self.circuits.exit_circuit.as_ref() != Some(&exit.circuit_id)
                    {
                        self.emit(AppEvent::SelectCircuit(exit.circuit_id.clone()));
                    }
                    self.circuits.exit_circuit = Some(exit.circuit_id.clone());
                    if let Some(fp) = exit.exit_fingerprint {
                        self.show_exit(&fp);
                    }
                }
                if changes.exit_circuit_closed {
                    self.check_exit_soon();
                }
                if let Some(stream) = changes.new_dir_fetch {
                    self.check_dir_fetch(&stream);
                }
            }
            ControlEvent::LogsAvailable => {
                if let Some(control) = &self.control {
                    let events = control.drain_logs();
                    for e in events {
                        if let TorEvent::Log { severity, message } = e {
                            use tcp_tor::control::LogSeverity as S;
                            let severity = match severity {
                                S::Debug => LogSeverity::Debug,
                                S::Info => LogSeverity::Info,
                                S::Notice => LogSeverity::Notice,
                                S::Warn => LogSeverity::Warn,
                                S::Err => LogSeverity::Err,
                            };
                            self.log(severity, message, SystemTime::now());
                        }
                    }
                }
            }
            ControlEvent::Disconnected(reason) => {
                self.control = None;
                self.control_rx = None;
                self.updates = None;
                // A crash of tor closes the connection first, its exit is noticed later.
                if !self.stopping && let Some(tor) = &self.tor {
                    let uptime = tor.started_at().elapsed().unwrap_or_default();
                    self.stop_tor().await;
                    let error = format!("{}: {reason}", tr("gui.err.control_lost", "Control connection lost"));
                    self.restart_later(error, uptime);
                }
            }
            ControlEvent::Connected => {}
        }
    }

    /// `TControlThread.CheckDirFetches`: bridges that keep failing directory fetches are
    /// marked dead so the next bridge recalculation drops them.
    fn check_dir_fetch(&mut self, stream: &str) {
        let n = &self.settings.network;
        if !(n.use_bridges && n.exclude_unsuitable_bridges) {
            return;
        }
        let policy = DirPolicy { settings: &self.settings, db: &self.db, bridges: &self.active_bridges };
        match self.circuits.check_dir_fetch(stream, 0, &policy) {
            tcp_tor::control::DirFetchOutcome::TransportBridgeDead { host, port } => {
                self.mark_bridge(&host, port, tcp_core::model::PortState::Dead)
            }
            tcp_tor::control::DirFetchOutcome::Exhausted { host, port, reserved } => {
                let state = if reserved { tcp_core::model::PortState::Fake } else { tcp_core::model::PortState::Dead };
                self.mark_bridge(&host, port, state);
            }
            _ => {}
        }
    }

    fn mark_bridge(&mut self, host: &str, port: u16, state: tcp_core::model::PortState) {
        if let Ok(ip) = host.trim_start_matches('[').trim_end_matches(']').parse::<IpAddr>() {
            self.db.set_port_state(ip, port, state);
            self.bridges_recalculate = true;
            self.log(LogSeverity::Notice, format!("{}: {host}:{port}", tr("gui.bridge.dead", "Bridge excluded after failed directory fetches")), SystemTime::now());
        }
    }

    /// `TotalDL`/`TotalUL`: grow the all-time counter by the session delta.
    fn add_totals(&mut self, read: u64, written: u64) {
        let (seen_read, seen_written) = self.totals_seen;
        // A new tor session restarts the counters from zero.
        let (dr, dw) = if read < seen_read || written < seen_written {
            (read, written)
        } else {
            (read - seen_read, written - seen_written)
        };
        self.totals_seen = (read, written);
        let st = &mut self.settings.status;
        if !st.enable_totals_counter || (dr == 0 && dw == 0) {
            return;
        }
        if st.total_start_date == 0 {
            st.total_start_date = scan::now_unix();
        }
        st.total_dl = st.total_dl.saturating_add(dr.min(i64::MAX as u64) as i64);
        st.total_ul = st.total_ul.saturating_add(dw.min(i64::MAX as u64) as i64);
        self.totals_dirty = true;
        self.refresh_totals_status();
    }

    fn refresh_totals_status(&mut self) {
        let st = &self.settings.status;
        self.status.totals = st.enable_totals_counter.then(|| crate::view_model::Totals {
            received: st.total_dl.max(0) as u64,
            sent: st.total_ul.max(0) as u64,
            since: st.total_start_date,
        });
    }

    fn bootstrap(&mut self, progress: u8) {
        if self.tor.is_none() {
            return;
        }
        let next = if progress >= 100 { ConnectionState::Running } else { ConnectionState::Connecting(progress) };
        if next == self.status.state {
            return;
        }
        let became_running = next == ConnectionState::Running && self.status.state != ConnectionState::Running;
        self.status.state = next;
        self.publish_status();
        if became_running {
            self.load_tor_cache();
            self.check_exit_soon();
            if self.settings.network.use_exit_chain {
                self.start_exit_chain_soon();
            }
            self.server_info_pending = true;
            // First automatic scan check shortly after the consensus is loaded.
            self.last_auto_scan = std::time::Instant::now() - scan::AUTO_SCAN_CHECK + Duration::from_secs(15);
        }
    }

    async fn updates_changed(&mut self) {
        let Some(updates) = &mut self.updates else { return };
        let snapshot = updates.borrow_and_update().clone();
        if let Some(TorEvent::Bandwidth { read, written }) = snapshot.bandwidth {
            self.emit(AppEvent::Traffic(SpeedSample {
                down: read.min(u64::from(u32::MAX)) as u32,
                up: written.min(u64::from(u32::MAX)) as u32,
            }));
            self.last_bandwidth = Some((read, written));
        }
        if let Some(TorEvent::StatusClient(TorClientStatus::Bootstrap { progress, .. })) = snapshot.bootstrap {
            self.bootstrap(progress);
        }
        self.add_totals(snapshot.session_read, snapshot.session_written);
        if (self.status.received, self.status.sent) != (snapshot.session_read, snapshot.session_written) {
            self.status.received = snapshot.session_read;
            self.status.sent = snapshot.session_written;
            self.publish_status();
        }
        if snapshot.resync_needed
            && let Some(control) = self.control.clone()
                && let Ok(snapshot) = control.snapshot().await {
                    self.circuits.replace_snapshot(&snapshot);
                    self.circuits_dirty = true;
                }
    }

    // ---- exit ip / country -------------------------------------------------------------

    /// `TSendHttpThread`: check the exit through tor's SOCKS or HTTP tunnel port, as
    /// chosen by `CheckIpProxyType` (auto prefers SOCKS).
    fn check_exit_soon(&self) {
        if let Some(proxy) = self.tor_proxy() {
            let url = self.settings.user_overrides_check_url();
            self.net.send_data_through_proxy(proxy, url);
        }
    }

    fn tor_proxy(&self) -> Option<CheckProxy> {
        use tcp_core::settings::CheckIpProxyType;
        let n = &self.settings.network;
        let socks = (n.use_socks || n.use_exit_chain)
            .then(|| CheckProxy::Socks(SocketAddr::new(local_host(&n.socks_host), n.socks_port as u16)));
        let http = n
            .use_http_tunnel
            .then(|| CheckProxy::HttpTunnel(SocketAddr::new(local_host(&n.http_tunnel_host), n.http_tunnel_port as u16)));
        match n.check_ip_proxy_type {
            CheckIpProxyType::Http => http.or(socks),
            CheckIpProxyType::Auto | CheckIpProxyType::Socks => socks.or(http),
        }
    }

    // ---- updates of the program --------------------------------------------------------

    /// The proxy of a connected tor, for [`crate::update`].
    fn update_proxy(&self) -> Option<String> {
        let proxy = self.tor_proxy().filter(|_| self.status.state == ConnectionState::Running)?;
        Some(match proxy {
            // The name gives the downloads a circuit of their own.
            CheckProxy::Socks(address) => format!("socks5h://torcp-update:0@{address}"),
            CheckProxy::HttpTunnel(address) => format!("http://{address}"),
        })
    }

    /// Without `manual` only through tor and at most every six hours.
    fn check_update(&mut self, manual: bool) {
        const INTERVAL: Duration = Duration::from_secs(6 * 3600);
        let proxy = self.update_proxy();
        let due = self.last_update_check.is_none_or(|last| last.elapsed() >= INTERVAL);
        if !manual && !(update::SUPPORTED && self.settings.main.check_updates && proxy.is_some() && due) {
            return;
        }
        self.last_update_check = Some(std::time::Instant::now());
        let install = !manual && self.settings.main.install_updates && self.can_update();
        let folder = update::folder(&self.paths);
        let sink = self.sink.clone();
        tokio::task::spawn_blocking(move || {
            let error = |e| AppEvent::Error(format!("{}: {e}", tr("gui.update.failed", "Update failed")));
            let _ = match update::check(proxy.as_deref()) {
                Ok(Some(version)) if install && !update::downloaded(&folder, &version) => {
                    if let Err(e) = update::download(proxy.as_deref(), &version, &folder, |_| ()) {
                        tracing::warn!("update: {e}");
                        return;
                    }
                    let _ = sink.send(AppEvent::Update(Update::Available(version.clone())));
                    let text = tr("gui.update.ready", "Version %s is downloaded and will be installed at the next start.");
                    sink.send(AppEvent::Error(tcp_core::i18n::format_placeholders(&text, &[&version])))
                }
                Ok(Some(version)) => sink.send(AppEvent::Update(Update::Available(version))),
                Ok(None) if manual => {
                    sink.send(AppEvent::Error(tr("gui.update.latest", "This is the latest version of the program.")))
                }
                Err(e) if manual => sink.send(error(e)),
                Err(e) => {
                    tracing::debug!("update: {e}");
                    return;
                }
                Ok(None) => return,
            };
        });
    }

    fn can_update(&self) -> bool {
        tcp_core::paths::is_directory_writable(&self.paths.program_dir)
    }

    fn install_update(&mut self, version: String) {
        if !self.can_update() {
            let text = tr("gui.update.readonly", "The program folder is read-only. Install version %s by hand: %s");
            let page = format!("{}/latest", update::RELEASES);
            return self.notice(tcp_core::i18n::format_placeholders(&text, &[&version, &page]));
        }
        self.last_update_check = Some(std::time::Instant::now());
        let (proxy, folder, sink) = (self.update_proxy(), update::folder(&self.paths), self.sink.clone());
        tokio::task::spawn_blocking(move || {
            if !update::downloaded(&folder, &version) {
                let mut shown = None;
                let result = update::download(proxy.as_deref(), &version, &folder, |percent| {
                    if shown.replace(percent) != Some(percent) {
                        let _ = sink.send(AppEvent::Update(Update::Downloading(version.clone(), percent)));
                    }
                });
                if let Err(e) = result {
                    let _ = sink.send(AppEvent::Update(Update::Available(version)));
                    let _ = sink.send(AppEvent::Error(format!("{}: {e}", tr("gui.update.failed", "Update failed"))));
                    return;
                }
            }
            update::NOW.store(true, std::sync::atomic::Ordering::Relaxed);
            let _ = sink.send(AppEvent::Command(AppCommand::Exit));
        });
    }

    fn show_exit(&mut self, fingerprint: &str) {
        let Some(router) = self.db.routers.get(fingerprint) else { return };
        let Some(ip) = router.ipv4.map(IpAddr::V4).or(router.ipv6.map(IpAddr::V6)) else { return };
        let code = country_code(self.geoip.lookup(ip));
        self.status.exit_ip = ip.to_string();
        self.status.country = tr(code, code);
        self.status.country_code = code.to_owned();
        self.publish_status();
    }

    fn net_event(&mut self, event: NetEvent) {
        match event {
            NetEvent::CheckFinished(Err(e)) => tracing::debug!("exit check failed: {e}"),
            NetEvent::DnsExternalAddress(Ok(ip)) => {
                self.server_address = ip;
                self.update_server_info();
            }
            NetEvent::DnsExternalAddress(Err(e)) => tracing::debug!("OpenDNS: {e}"),
            NetEvent::PortForwarding(reports) => {
                let ok = reports.iter().filter(|r| r.ok).count();
                self.upnp_status = if reports.is_empty() {
                    tr("gui.upnp.none", "no private interface or gateway")
                } else {
                    format!("{ok}/{} {}", reports.len(), tr("gui.upnp.mapped", "ports forwarded"))
                };
                self.update_server_info();
            }
            _ => {}
        }
    }

    /// `GetServerInfo`: external address (tor's guess or OpenDNS) and port forwarding.
    async fn get_server_info(&mut self) {
        let server = &self.settings.server;
        if server.server_mode == tcp_core::settings::ServerMode::Disabled {
            self.status.server = None;
            return;
        }
        if server.use_open_dns && !server.use_open_dns_only_when_unknown {
            self.net.query_dns_external_address();
        } else if let Some(control) = self.control.clone() {
            if let Ok(values) = control.get_info(&["address"]).await {
                for v in values {
                    if let InfoValue::Address(ip) = v {
                        self.server_address = ip;
                    }
                }
            }
            if self.server_address.is_empty() && server.use_open_dns {
                self.net.query_dns_external_address();
            }
        }
        if server.use_upnp {
            let interfaces = tcp_tor::net::interfaces::get_local_interfaces(false, true);
            let transport_port = (server.server_mode == tcp_core::settings::ServerMode::Bridge
                && !server.bridge_type.trim().is_empty())
            .then_some(server.transport_port as u16);
            self.net.init_port_forwarding(tcp_tor::net::PortForwardingRequest {
                interfaces,
                or_port: server.or_port as u16,
                transport_port,
                test: false,
                tor_stopped: self.control.is_none(),
                timeout: Duration::from_secs(10),
            });
        }
        self.update_server_info();
    }

    /// `UpdateServerInfo`: fingerprint file, external address and the shareable bridge line.
    fn update_server_info(&mut self) {
        let server = &self.settings.server;
        if server.server_mode == tcp_core::settings::ServerMode::Disabled {
            self.status.server = None;
            self.publish_status();
            return;
        }
        let fingerprint = std::fs::read_to_string(self.paths.tor_data_dir.join("fingerprint"))
            .ok()
            .and_then(|t| t.split_whitespace().nth(1).map(str::to_owned))
            .filter(|f| tcp_core::validate::valid_hash(f))
            .unwrap_or_default();
        let mut bridge_line = String::new();
        if server.server_mode == tcp_core::settings::ServerMode::Bridge
            && !fingerprint.is_empty()
            && self.server_address.parse::<std::net::Ipv4Addr>().is_ok()
        {
            let transport = server.bridge_type.trim();
            bridge_line = if transport.is_empty() {
                format!("{}:{} {fingerprint}", self.server_address, server.or_port)
            } else {
                let mut line = format!("{transport} {}:{} {fingerprint}", self.server_address, server.transport_port);
                if transport == "obfs4"
                    && let Some(cert) = bridge_cert(&self.paths.tor_data_dir) {
                        line.push(' ');
                        line.push_str(&cert);
                    }
                line
            };
        }
        self.status.server = Some(crate::view_model::ServerInfo {
            address: self.server_address.clone(),
            fingerprint,
            bridge_line,
            upnp: self.upnp_status.clone(),
        });
        self.publish_status();
    }

    /// `ExtractDataClick` with the `Extractor` options.
    fn extract(&mut self, ids: &[String], format: tcp_core::routers::ExtractFormat) {
        use tcp_core::settings::ExtractDelimiterType;
        let ex = &self.settings.extractor;
        let delimiter = match ex.extract_delimiter_type {
            ExtractDelimiterType::Comma => ",",
            ExtractDelimiterType::Newline => "\n",
            ExtractDelimiterType::Auto => match format {
                tcp_core::routers::ExtractFormat::Hash | tcp_core::routers::ExtractFormat::CountryCode => ",",
                _ => "\n",
            },
        };
        let options = tcp_core::routers::ExtractOptions {
            delimiter: delimiter.to_owned(),
            remove_duplicates: ex.remove_duplicate_on_extract,
            bracket_country_codes: ex.format_codes_on_extract,
            bracket_ipv6: ex.format_ipv6_on_extract,
            ..Default::default()
        };
        let mut text = self.db.extract(ids, format, &options, |cc| {
            let code = tcp_core::model::country_code(cc);
            tr(code, code)
        });
        if ex.sort_on_extract && delimiter == "\n" && format != tcp_core::routers::ExtractFormat::Csv {
            let mut lines: Vec<&str> = text.lines().collect();
            lines.sort_by(|a, b| tcp_core::format::compare_natural_text(a, b, false));
            text = lines.join("\n");
        }
        let count = text.lines().filter(|l| !l.is_empty()).count();
        self.emit(AppEvent::Clipboard {
            note: format!("{}: {count}", tr("gui.extract.copied", "Copied to clipboard")),
            text,
        });
    }

    /// `miCacheOperations` and `SetResetGuards`.
    async fn maintenance(&mut self, op: crate::view_model::Maintenance) {
        use crate::view_model::Maintenance as M;
        match op {
            M::ClearDnsCache => {
                if let Some(control) = &self.control
                    && let Err(e) = control.signal("CLEARDNSCACHE").await
                {
                    self.notice(format!("SIGNAL CLEARDNSCACHE: {e}"));
                }
            }
            M::ClearServerCache => {
                if self.tor.is_some() {
                    return;
                }
                let dir = &self.paths.tor_data_dir;
                for name in crate::view_model::SERVER_CACHE_FILES {
                    let _ = std::fs::remove_file(dir.join(name));
                }
                let _ = std::fs::remove_dir_all(dir.join("diff-cache"));
            }
            M::ClearBridgesCache { all } => {
                if self.tor.is_some() {
                    return;
                }
                let dir = &self.paths.tor_data_dir;
                let _ = std::fs::remove_file(dir.join("cached-descriptors"));
                let _ = std::fs::remove_file(dir.join("cached-descriptors.new"));
                let keep = (!all).then(|| {
                    let n = &self.settings.network;
                    let file = self.file_bridges();
                    let mut lines = if n.bridges_type == tcp_core::settings::BridgesType::Builtin {
                        Vec::new()
                    } else {
                        tcp_core::apply::bridge_lines(&self.settings, file.as_deref())
                    };
                    lines.push(n.preferred_bridge.clone());
                    lines
                        .iter()
                        .filter_map(|line| tcp_core::bridge::parse_bridge(line).ok())
                        .filter(|b| !b.hash.is_empty())
                        .map(|b| b.hash.to_ascii_uppercase())
                        .collect::<std::collections::HashSet<_>>()
                });
                self.db.clear_bridges_cache(keep.as_ref());
                self.publish_relays();
                self.write_torrc();
                self.save_network_cache_if_stopped();
                if let Err(e) = self.db.save_bridges_cache(&self.paths.bridges_cache_file) {
                    self.notice(format!("bridges cache: {e}"));
                }
            }
            M::ClearPingCache | M::ClearAliveCache => {
                let ping = op == M::ClearPingCache;
                self.db.clear_scanner_cache(ping);
                self.publish_relays();
                let n = &self.settings.network;
                if ping
                    && n.use_bridges
                    && n.use_bridges_limit
                    && n.bridges_priority == tcp_core::settings::BridgesPriority::Ping
                {
                    self.reload_torrc().await;
                }
                self.save_network_cache_if_stopped();
            }
            M::ClearUnusedNetworkCache => {
                let file = self.file_bridges();
                let listed: Vec<(IpAddr, u16)> = tcp_core::apply::bridge_lines(&self.settings, file.as_deref())
                    .iter()
                    .filter_map(|line| tcp_core::bridge::parse_bridge(line).ok())
                    .map(|b| (b.ip, b.port))
                    .collect();
                self.db.clear_unused_network_cache(&listed);
                self.publish_relays();
                if self.settings.main.use_network_cache {
                    let _ = self.db.save_network_cache(&self.paths.network_cache_file);
                }
            }
            M::ResetScannerSchedule => {
                let s = &mut self.settings.scanner;
                s.last_full_scan_date = 0;
                s.last_partial_scan_date = 0;
                s.last_partial_scans_counts = s.partial_scans_counts;
                self.save_settings();
            }
            M::ResetGuards(kind) => {
                // RestartTor(1): stop, edit the state file, start again.
                let running = self.tor.is_some();
                if running {
                    self.stop_tor().await;
                }
                let state = self.paths.tor_data_dir.join("state");
                match tcp_tor::control::reset_guards(&state, kind, true).await {
                    Ok(count) => tracing::debug!("reset {count} guard records"),
                    Err(e) => self.notice(format!("{}: {e}", tr("496", "Reset guard nodes"))),
                }
                if running {
                    self.start_tor().await;
                }
            }
        }
    }

    /// Rewrite torrc and let a running tor reload it.
    async fn reload_torrc(&mut self) {
        if self.write_torrc()
            && let Some(control) = &self.control
            && let Err(e) = control.signal("RELOAD").await
        {
            self.notice(format!("SIGNAL RELOAD: {e}"));
        }
    }

    fn save_network_cache_if_stopped(&self) {
        if self.tor.is_none() && self.settings.main.use_network_cache {
            let _ = self.db.save_network_cache(&self.paths.network_cache_file);
        }
    }

    // ---- exit chain (ExitProxy.pas / StartExitChain) ------------------------------------

    fn exit_proxy_handle(&mut self) -> ExitProxyHandle {
        if let Some(h) = &self.exit_proxy {
            return h.clone();
        }
        let (tx, rx) = mpsc::channel(64);
        let handle = ExitProxyHandle::new(tx, self.waker.clone(), tokio::runtime::Handle::current());
        let n = &self.settings.network;
        handle.set_tor_socks(&n.socks_host, n.socks_port as u16);
        handle.set_list(exit_proxy_list(&self.settings));
        self.exit_proxy = Some(handle.clone());
        self.exit_rx = Some(rx);
        handle
    }

    fn start_exit_chain_soon(&mut self) {
        let handle = self.exit_proxy_handle();
        let host = self.settings.network.exit_chain_host.clone();
        let port = self.settings.network.exit_chain_port as u16;
        let sink = self.sink.clone();
        tokio::spawn(async move {
            match handle.start_server(&host, port).await {
                Ok(addr) => {
                    let _ = sink.send(AppEvent::Error(format!(
                        "{}: {addr}",
                        tr("gui.exit_chain.started", "Exit chain started")
                    )));
                }
                Err(e) => {
                    let _ = sink.send(AppEvent::Error(format!("{}: {e}", tr("709", "Exit chain"))));
                }
            }
        });
        self.status.exit_chain = format!("{}:{}", self.settings.network.exit_chain_host, port);
        self.publish_status();
    }

    /// `key`: one proxy; otherwise the whole list.
    fn check_exit_proxies(&mut self, key: Option<&str>) {
        if self.control.is_none() {
            self.notice(tr("gui.err.not_running", "Start Tor first"));
            return;
        }
        let handle = self.exit_proxy_handle();
        let host = "check.torproject.org";
        for info in exit_proxy_list(&self.settings) {
            if key.is_none_or(|key| key == exit_proxy_key(&info)) {
                handle.check(&info, host, 443);
            }
        }
    }

    fn exit_proxy_event(&mut self, event: ExitProxyEvent) {
        let Some(handle) = &self.exit_proxy else { return };
        let keys: Vec<String> = match event {
            ExitProxyEvent::CheckChanged { key, .. } => vec![key],
            ExitProxyEvent::Resync => exit_proxy_list(&self.settings).iter().map(exit_proxy_key).collect(),
        };
        for key in keys {
            let Some(result) = handle.check_result(&key) else { continue };
            let text = check_result_text(&result, &|id| tr(id, id), &|ms| format!("{ms} {}", tr("gui.ms", "ms")));
            let check = ProxyCheck { text, failed: result.state == ExitProxyCheckState::Fail, ip: result.ip };
            self.emit(AppEvent::ExitProxyCheck { key, check });
        }
    }

    // ---- relays ------------------------------------------------------------------------

    fn new_descriptors_mtime(&self) -> Option<SystemTime> {
        std::fs::metadata(self.paths.tor_data_dir.join("cached-descriptors.new")).and_then(|m| m.modified()).ok()
    }

    fn load_tor_cache(&mut self) {
        if self.cache_rx.is_some() {
            return;
        }
        self.new_descriptors_date = self.new_descriptors_mtime();
        tracing::debug!("loading tor cache");
        let dir = self.paths.tor_data_dir.clone();
        let (tx, rx) = oneshot::channel();
        self.cache_rx = Some(rx);
        let waker = self.waker.clone();
        tokio::task::spawn_blocking(move || {
            let result = tcp_core::consensus::load_tor_cache(&dir).map_err(|e| e.to_string());
            let _ = tx.send(result);
            waker();
        });
    }

    fn cache_loaded(&mut self, result: CacheLoad) {
        match result {
            Ok(cache) => {
                if let Some(consensus) = cache.consensus {
                    self.db.apply_consensus(consensus, &Default::default());
                }
                let overrides = self.bridge_overrides();
                self.db.apply_descriptors(cache.descriptors, &overrides);
                if let Err(e) = self.db.save_bridges_cache(&self.paths.bridges_cache_file) {
                    tracing::warn!("bridges cache: {e}");
                }
                self.db.refresh_geoip(&self.geoip);
                self.publish_relays();
                self.circuits_dirty = true;
            }
            Err(e) => tracing::warn!("tor cache: {e}"),
        }
    }

    /// Configured bridge lines, so descriptors keep their transport and parameters.
    fn bridge_overrides(&self) -> Vec<tcp_core::routers::BridgeOverride> {
        let file = self.file_bridges();
        tcp_core::apply::bridge_lines(&self.settings, file.as_deref())
            .iter()
            .filter_map(|line| tcp_core::bridge::parse_bridge(line).ok())
            .map(|b| tcp_core::routers::BridgeOverride {
                fingerprint: (!b.hash.is_empty()).then(|| b.hash.to_ascii_uppercase()),
                address: b.ip,
                port: b.port,
                transport: b.transport,
                params: b.params,
            })
            .collect()
    }

    fn next_revision(&mut self) -> u64 {
        self.revision += 1;
        self.revision
    }

    fn publish_relays(&mut self) {
        let revision = self.next_revision();
        // CalculateTotals also refreshes each router's ALIVE parameter, which the relay rows show.
        let totals = self.db.country_totals(self.settings.filter.exclude_bridges_when_counting);
        let rows = rows::relay_rows(&self.db, &self.geoip, &self.relay_filter, self.settings.routers.routers_show_flags_hint);
        self.emit(AppEvent::Rows { kind: GridKind::Relays, revision, rows });
        let rows = rows::country_rows(&totals);
        self.emit(AppEvent::Rows { kind: GridKind::Countries, revision, rows });
    }

    fn publish_circuits(&mut self) {
        self.circuits_dirty = false;
        self.last_circuits_publish = std::time::Instant::now();
        let revision = self.next_revision();
        let c = &self.settings.circuits;
        let view = rows::CircuitView {
            purpose_filter: c.purpose_filter.0,
            hide_without_streams: c.hide_circuits_without_streams,
            always_show_exit: c.always_show_exit_circuit,
            port_with_ip: c.show_port_along_with_ip,
            flags_hint: c.circuits_show_flags_hint,
        };
        let (rows, details) = rows::circuit_rows(&self.circuits, &self.db, &self.geoip, view);
        let totals = (self.circuits.circuits.len(), self.circuits.streams.len());
        self.emit(AppEvent::CircuitDetails(details, totals));
        self.emit(AppEvent::Rows { kind: GridKind::Circuits, revision, rows });
    }

    async fn tick(&mut self) {
        self.check_update(false);
        if self.restart_at.is_some_and(|at| at <= std::time::Instant::now()) {
            self.start_tor().await;
        }
        // miCircuitsUpdateSpeed: 500/1000/4000 ms, 0 = only "Refresh".
        let interval = self.settings.circuits.update_interval;
        if self.circuits_dirty
            && interval > 0
            && self.last_circuits_publish.elapsed() >= Duration::from_millis(interval as u64)
        {
            self.publish_circuits();
        }
        self.scan_progress_tick();
        if self.relays_dirty {
            self.relays_dirty = false;
            self.publish_relays();
        }
        if self.server_info_pending {
            self.server_info_pending = false;
            self.get_server_info().await;
        }
        if self.auto_select_pending {
            self.auto_select_pending = false;
            self.auto_select().await;
        }
        // tmConsensusTimer: bridge descriptors tor journaled since the last load.
        if self.control.is_some() && self.settings.network.use_bridges && self.cache_rx.is_none() {
            let date = self.new_descriptors_mtime();
            if date.is_some() && date != self.new_descriptors_date {
                self.load_tor_cache();
            }
        }
        if self.totals_dirty && self.last_totals_save.elapsed() >= Duration::from_secs(300) {
            self.totals_dirty = false;
            self.last_totals_save = std::time::Instant::now();
            self.save_settings();
        }
        if self.bridges_recalculate && self.last_bridges_apply.elapsed() >= Duration::from_secs(10) {
            self.bridges_recalculate = false;
            self.last_bridges_apply = std::time::Instant::now();
            if self.write_torrc()
                && let Some(control) = &self.control {
                    let _ = control.signal("RELOAD").await;
                }
        }
        if self.last_auto_scan.elapsed() >= scan::AUTO_SCAN_CHECK {
            self.last_auto_scan = std::time::Instant::now();
            self.auto_scan_tick();
        }
    }
}

/// Settings, relays and current bridges as seen by `CheckDirFetches`.
struct DirPolicy<'a> {
    settings: &'a Settings,
    db: &'a RouterDb,
    bridges: &'a [String],
}

impl tcp_tor::control::DirFetchPolicy for DirPolicy<'_> {
    fn max_fails(&self) -> u32 {
        self.settings.network.max_dir_fails.clamp(0, u32::MAX as i64) as u32
    }

    fn is_transport_bridge(&self, relay_hash: &str, bridge_key: &str) -> bool {
        let is_relay = self
            .db
            .routers
            .get(relay_hash)
            .is_some_and(|r| r.flags.contains(tcp_core::model::RouterFlags::RELAY));
        is_relay
            && self.bridges.iter().any(|line| {
                tcp_core::bridge::parse_bridge(line).is_ok_and(|b| {
                    !b.transport.is_empty() && format!("{}|{}", b.ip, b.port) == bridge_key
                })
            })
    }

    fn is_reserved(&self, ip: &str) -> bool {
        ip.parse::<IpAddr>()
            .is_ok_and(|ip| tcp_core::net::ip_in_reserved_ranges(ip, tcp_core::model::IpRangeType::Doc))
    }
}

/// Address to reach a listener bound to `host` (`GetHost`); wildcard binds and names
/// fall back to the loopback address.
fn local_host(host: &str) -> IpAddr {
    match host.trim().trim_start_matches('[').trim_end_matches(']').parse::<IpAddr>() {
        Ok(ip) if !ip.is_unspecified() => ip,
        Ok(IpAddr::V6(_)) => IpAddr::V6(std::net::Ipv6Addr::LOCALHOST),
        _ => IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
    }
}

/// `GetBridgeCert`: `cert=… iat-mode=…` from lyrebird's `obfs4_bridgeline.txt`.
fn bridge_cert(data_dir: &std::path::Path) -> Option<String> {
    let text = std::fs::read_to_string(data_dir.join("pt_state").join("obfs4_bridgeline.txt")).ok()?;
    text.lines().rev().find_map(|line| line.find("cert=").map(|p| line[p..].trim().to_owned()))
}

fn exit_proxy_list(settings: &Settings) -> Vec<ExitProxyInfo> {
    settings.exit_proxies.iter().map(proxy_info).filter(|p| !p.host.is_empty()).collect()
}

/// Where the chain port listens; `None` when it is off.
fn exit_chain(settings: &Settings) -> Option<(String, u16)> {
    let n = &settings.network;
    n.use_exit_chain.then(|| (n.exit_chain_host.clone(), n.exit_chain_port as u16))
}

fn issue_text(issue: &tcp_core::apply::Issue) -> String {
    let id = &issue.message_id;
    let text = if id.chars().all(|c| c.is_ascii_digit()) {
        tr(id, id)
    } else {
        tr(&format!("gui.issue.{id}"), id)
    };
    if issue.args.is_empty() { text } else { format!("{text} ({})", issue.args.join(", ")) }
}

/// Drops tor's own `Mon DD HH:MM:SS.mmm [severity] ` prefix: the panel shows its own
/// time and level columns (Delphi `UpdateLog` does the same).
fn strip_tor_prefix(line: &str) -> &str {
    let bytes = line.as_bytes();
    let looks_dated = bytes.len() > 20
        && bytes[3] == b' '
        && bytes[6] == b' '
        && bytes[9] == b':'
        && bytes[12] == b':';
    if looks_dated
        && let Some(end) = line.find("] ")
            && line[..end].contains(" [") {
                return &line[end + 2..];
            }
    line
}

fn clock_time(at: SystemTime) -> String {
    chrono::DateTime::<chrono::Local>::from(at).format("%H:%M:%S").to_string()
}

async fn recv_opt<T>(rx: &mut Option<mpsc::Receiver<T>>) -> Option<T> {
    match rx {
        Some(rx) => rx.recv().await,
        None => std::future::pending().await,
    }
}

async fn once_opt<T>(rx: &mut Option<oneshot::Receiver<T>>) -> Option<T> {
    let Some(inner) = rx else { return std::future::pending().await };
    let result = inner.await.ok();
    *rx = None;
    result
}

async fn changed_opt<T>(rx: &mut Option<watch::Receiver<T>>) -> Option<()> {
    match rx {
        Some(rx) => match rx.changed().await {
            Ok(()) => Some(()),
            Err(_) => std::future::pending().await,
        },
        None => std::future::pending().await,
    }
}

trait SettingsExt {
    fn user_overrides_check_url(&self) -> String;
}

impl SettingsExt for Settings {
    fn user_overrides_check_url(&self) -> String {
        "https://check.torproject.org".to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bridge_cert_reads_the_last_cert_line() {
        let dir = std::env::temp_dir().join(format!("tcp-cert-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("pt_state")).unwrap();
        std::fs::write(
            dir.join("pt_state").join("obfs4_bridgeline.txt"),
            "# comment\nBridge obfs4 <IP ADDRESS>:<PORT> <FINGERPRINT> cert=AbC+/x iat-mode=0\n",
        )
        .unwrap();
        assert_eq!(bridge_cert(&dir).as_deref(), Some("cert=AbC+/x iat-mode=0"));
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(bridge_cert(&dir), None);
    }

    /// A tor that always crashes is started a few times and then given up.
    #[cfg(unix)]
    #[tokio::test]
    async fn crashing_tor_is_restarted_a_few_times() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("tcp-restart-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let tor = dir.join("tor");
        std::fs::write(&tor, "#!/bin/sh\nexit 1\n").unwrap();
        std::fs::set_permissions(&tor, std::fs::Permissions::from_mode(0o755)).unwrap();
        let paths = Paths::from_dirs(&dir.join("torcp"), &dir.join("Data"), "User").unwrap();
        paths.create_directories().unwrap();
        let (sink, _events) = crate::view_model::event_channel(Arc::new(|| {}));
        let mut c = Controller::new(sink, paths, Settings::default());
        async fn crash(c: &mut Controller) {
            while c.tor.is_some() {
                let event = recv_opt(&mut c.process_rx).await.unwrap();
                c.process_event(event).await;
            }
        }

        c.command(AppCommand::Start).await;
        for attempt in 1..=MAX_RESTARTS {
            crash(&mut c).await;
            assert_eq!(c.restarts, attempt);
            assert_eq!(c.status.state, ConnectionState::Connecting(0));
            c.tick().await;
            assert!(c.tor.is_none(), "waits before the restart");
            c.restart_at = Some(std::time::Instant::now());
            c.tick().await;
            assert!(c.tor.is_some());
        }
        crash(&mut c).await;
        assert!(c.restart_at.is_none() && c.status.failed);
        assert_eq!(c.status.state, ConnectionState::Stopped);

        // The user starts it again and cancels the restart.
        c.command(AppCommand::Start).await;
        crash(&mut c).await;
        assert_eq!(c.restarts, 1);
        c.command(AppCommand::Stop).await;
        assert!(c.restart_at.is_none() && !c.status.failed);
        assert_eq!(c.status.state, ConnectionState::Stopped);

        // A tor that worked for long gets all attempts again.
        c.restarts = MAX_RESTARTS;
        c.restart_later("tor exited".into(), STABLE_UPTIME);
        assert_eq!(c.restarts, 1);
        c.settings.main.restart_on_control_fail = false;
        c.command(AppCommand::Stop).await;
        c.restart_later("tor exited".into(), STABLE_UPTIME);
        assert!(c.restart_at.is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn tor_log_prefix_is_stripped() {
        assert_eq!(
            strip_tor_prefix("Dec 04 12:53:36.267 [notice] Bootstrapped 5% (conn)"),
            "Bootstrapped 5% (conn)"
        );
        assert_eq!(strip_tor_prefix("plain text"), "plain text");
    }
}
