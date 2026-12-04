//! Main.pas runtime/UI boundary; only presentation data lives here, domain types stay in model.

use std::sync::{Arc, mpsc};

use tcp_core::model::SpeedSample;

use crate::widgets::{grid::GridRow, log_view::LogLine};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ConnectionState {
    #[default]
    Stopped,
    Connecting(u8),
    Running,
}

#[derive(Clone, Debug)]
pub struct ClientStatus {
    pub state: ConnectionState,
    pub version: String,
    pub exit_ip: String,
    pub country: String,
    pub profile: String,
    pub received: u64,
    pub sent: u64,
    /// `lbStatusSocksAddr` / `lbStatusHttpAddr`; empty = disabled.
    pub socks: String,
    pub http: String,
    /// Local exit-chain SOCKS listener while active (`StartExitChain`).
    pub exit_chain: String,
    /// All-time traffic counter (`TotalDL`/`TotalUL`); `None` when disabled.
    pub totals: Option<Totals>,
    /// Relay/bridge mode details (`UpdateServerInfo`); `None` in client mode.
    pub server: Option<ServerInfo>,
}

/// `lbServerExternalIp`, `lbFingerprint`, `lbBridge`, UPnP result.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ServerInfo {
    pub address: String,
    pub fingerprint: String,
    /// Full bridge line to share (`miServerCopyBridgeIPv4.Hint`), bridge mode only.
    pub bridge_line: String,
    pub upnp: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Totals {
    pub received: u64,
    pub sent: u64,
    /// Unix time the counter was started/reset (`TotalStartDate`).
    pub since: i64,
}

impl Default for ClientStatus {
    fn default() -> Self {
        Self {
            state: ConnectionState::Stopped,
            version: String::new(),
            exit_ip: String::new(),
            country: String::new(),
            profile: "User".into(),
            received: 0,
            sent: 0,
            socks: String::new(),
            http: String::new(),
            exit_chain: String::new(),
            totals: None,
            server: None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GridKind {
    Relays,
    Countries,
    Circuits,
    CircuitInfo,
    Streams,
    StreamInfo,
}

pub enum AppEvent {
    Status(Box<ClientStatus>),
    Rows {
        kind: GridKind,
        revision: u64,
        rows: Vec<GridRow>,
    },
    /// Per-circuit detail rows, delivered together with `Rows { kind: Circuits, .. }`.
    CircuitDetails(std::collections::HashMap<String, crate::ui::CircuitDetail>),
    Traffic(SpeedSample),
    Log(LogLine),
    TrayReady(bool),
    /// The runtime changed settings itself (node lists, hashed password…): refresh the
    /// Options panel's applied state and draft.
    SettingsChanged(Box<tcp_core::settings::Settings>),
    /// `miAutoClear`: tor is starting and the log view should be emptied.
    ClearLog,
    /// "Change node lists" menu data for one relay.
    NodeMenu(Box<tcp_core::routers::NodeMenu>),
    /// Text for the clipboard and a short confirmation.
    Clipboard { text: String, note: String },
    /// Scanner progress text; `None` = no scan running.
    Scan(Option<String>),
    /// Exit proxy check result text keyed by `exit_proxy_key` (`host:port:user`).
    ExitProxyCheck { key: String, text: String },
    Command(AppCommand),
    Error(String),
}

#[derive(Clone, Debug, PartialEq)]
pub enum AppCommand {
    Start,
    Stop,
    ChangeCircuit,
    CloseCircuit(String),
    RefreshRelays,
    /// Relays panel filter bar (`SetRoutersFilter`, `edRoutersQuery`, `cbxRoutersCountry`).
    RelaysFilter(RelaysFilterView),
    /// Add/remove relays to a favourites or exclude list (`AddToNodesListClick`,
    /// `RemoveFromNodeListClick`).
    /// `btnExitProxyCheck`: check every exit proxy through tor.
    CheckExitProxies,
    /// `ScannerMenuClick`: ping / availability scan of relays (`ids` for `Selected`).
    Scan {
        scan_type: tcp_core::model::ScanType,
        purpose: tcp_core::model::ScanPurpose,
        ids: Vec<String>,
    },
    /// `miStopScanClick`.
    StopScan,
    /// Circuits panel view options (`miCircuitFilter`, `miHideCircuitsWithoutStreams`,
    /// `miAlwaysShowExitCircuit`).
    CircuitsView {
        purpose_filter: u32,
        hide_without_streams: bool,
        always_show_exit: bool,
    },
    /// `miDestroyStreams`: close the given stream ids.
    CloseStreams(Vec<String>),
    /// `miDestroyExitCircuits`.
    DestroyExitCircuits,
    /// `miResetTotalsCounter`.
    ResetTotals,
    /// `miCacheOperations` / `miResetGuards`, after the user confirmed it.
    Maintenance(Maintenance),
    /// Interface-only settings changed outside the Options panel (window and panel
    /// menus); the runtime copies only those fields, never options that reach torrc.
    SaveUiSettings(Box<tcp_core::settings::Settings>),
    /// `InsertExtractMenu`/`ExtractDataClick`: copy relay data in a format.
    Extract {
        ids: Vec<String>,
        format: tcp_core::routers::ExtractFormat,
    },
    /// `RoutersAutoSelectClick`.
    AutoSelect,
    /// Add node-list entries (fingerprints, IPv4, CIDR, `{cc}`) to a list, or remove
    /// them (`kind: None` removes them from every list). `invert` is Delphi's Ctrl:
    /// the opposite of the convert-to-hashes setting.
    NodeAction {
        entries: Vec<String>,
        kind: tcp_core::model::NodeType,
        add: bool,
        invert: bool,
    },
    /// Ask for the "Change node lists" menu data of one relay.
    NodeMenu(String),
    /// `miClearRouters`.
    ClearLists(ClearLists),
    /// `SelectNodeAsBridge`: use this bridge line as the preferred bridge.
    UseAsBridge(String),
    /// `DisableBridges`: turn off the preferred bridge only, or bridges altogether.
    DisableBridges { preferred_only: bool },
    ApplyOptions,
    /// Options panel "Apply": validated settings to persist and write into torrc.
    ApplySettings(Box<tcp_core::settings::Settings>),
    ToggleVisible,
    ShowPanel(crate::ui::Panel),
    Exit,
}

/// What the Relays panel filter bar selects.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct RelaysFilterView {
    pub guard: bool,
    pub exit: bool,
    pub fast: bool,
    pub stable: bool,
    pub hsdir: bool,
    pub alive: bool,
    pub reverse: bool,
    /// `None` = all countries, `Some("*")` = countries of the Filter tab, else a code.
    pub country: Option<String>,
    pub min_weight_mib: u32,
    /// `USER_QUERY_*`: 0 hash, 1 nickname, 2 IPv4, 3 IPv6, 6 version, 7 ping, 8 transport.
    pub query_type: u8,
    pub query: String,
    /// Show only relays in a favourites/exclude list.
    pub list: Option<tcp_core::model::NodeType>,
}

/// Runtime adapters enqueue work here; implementations must never block the UI thread.
pub trait CommandSink: Send {
    fn send(&self, command: AppCommand);
    /// Blocking: stop tor and persist state, waiting at most `timeout`. Called on exit.
    fn shutdown(&self, timeout: std::time::Duration) {
        let _ = timeout;
    }
}

pub type Waker = Arc<dyn Fn() + Send + Sync>;

/// Clone this into runtime tasks. `send` wakes eframe even while the window is hidden.
#[derive(Clone)]
pub struct EventSink {
    sender: mpsc::Sender<AppEvent>,
    wake: Waker,
}

impl EventSink {
    /// Wake the GUI without an event (runtime producers that use their own channels).
    pub fn wake(&self) {
        (self.wake)();
    }

    /// Returns `false` when the GUI is gone (the event is dropped).
    pub fn send(&self, event: AppEvent) -> bool {
        if self.sender.send(event).is_err() {
            return false;
        }
        (self.wake)();
        true
    }
}

pub fn event_channel(wake: Waker) -> (EventSink, mpsc::Receiver<AppEvent>) {
    let (sender, receiver) = mpsc::channel();
    (EventSink { sender, wake }, receiver)
}

/// Cache and state operations of the circuit menu (`mnChangeCircuit`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Maintenance {
    /// `SIGNAL CLEARDNSCACHE`.
    ClearDnsCache,
    /// Delete tor's cached consensus and descriptors (tor stopped).
    ClearServerCache,
    /// `ClearBridgesCache`: all cached bridges or only the unnecessary ones (tor stopped).
    ClearBridgesCache { all: bool },
    ClearPingCache,
    ClearAliveCache,
    ClearUnusedNetworkCache,
    ResetScannerSchedule,
    /// Remove guard records from tor's state file (restarts a running tor).
    ResetGuards(tcp_tor::control::GuardType),
}

/// Files of tor's directory cache removed by `miClearServerCacheClick`, plus the
/// microdescriptor files tor uses by default.
pub const SERVER_CACHE_FILES: &[&str] = &[
    "cached-consensus",
    "cached-consensus.tmp",
    "cached-descriptors",
    "cached-descriptors.new",
    "cached-descriptors.tmp",
    "cached-descriptors.new.tmp",
    "cached-microdesc-consensus",
    "cached-microdesc-consensus.tmp",
    "cached-microdescs",
    "cached-microdescs.new",
];

/// What `miClearRouters` removes from the node lists.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClearLists {
    Types(tcp_core::model::NodeTypes),
    /// `miClearRoutersIncorrect`.
    Incorrect,
    /// `miClearRoutersAbsent`; `preserve_excludes` keeps entries of the exclude list.
    Absent { preserve_excludes: bool },
}
