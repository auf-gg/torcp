//! Main.dfm panel layout and LastPlace/ViewState ownership.

pub mod options;
pub mod panels;
pub mod proxies;
pub mod relays;

use serde::{Deserialize, Serialize};

use crate::{
    i18n_shim::tr,
    widgets::grid::{GridRow, GridState},
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Panel {
    Options,
    Log,
    #[default]
    Status,
    Circuits,
    Relays,
    /// Not in Main.dfm: ExitProxyForm as a panel.
    Proxies,
}

impl Panel {
    pub const ALL: [Self; 6] = [
        Self::Options,
        Self::Log,
        Self::Status,
        Self::Circuits,
        Self::Relays,
        Self::Proxies,
    ];
    pub fn label(self) -> String {
        match self {
            Self::Options => tr("107", "Options"),
            Self::Log => tr("108", "Log"),
            Self::Status => tr("282", "Status"),
            Self::Circuits => tr("327", "Circuits"),
            Self::Relays => tr("323", "Relays"),
            Self::Proxies => tr("gui.proxy", "Proxy"),
        }
    }
    /// `sbShow*` image in `lsButtons`.
    pub fn icon(self) -> usize {
        use crate::icons::button;
        match self {
            Self::Options => button::OPTIONS,
            Self::Log => button::LOG,
            Self::Status => button::STATUS,
            Self::Circuits => button::CIRCUITS,
            Self::Relays => button::RELAYS,
            Self::Proxies => button::PROXY,
        }
    }
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub struct GridView {
    pub state: GridState,
    #[serde(skip)]
    pub rows: Vec<GridRow>,
    #[serde(skip)]
    pub revision: u64,
}

impl GridView {
    pub fn replace(&mut self, rows: Vec<GridRow>, revision: u64) {
        self.rows = rows;
        self.revision = revision;
    }
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub struct RelaysViewState {
    pub relays: GridView,
    pub countries: GridView,
    pub show_countries: bool,
    /// `Routers/CurrentFilter`, loaded from and saved to the settings.
    #[serde(skip)]
    pub filter: tcp_core::routers::RoutersFilterState,
    #[serde(skip)]
    pub scan: Option<String>,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub struct CircuitsViewState {
    pub circuits: GridView,
    pub path: GridView,
    pub streams: GridView,
    pub details: GridView,
    /// Path/streams/stream-info rows of every circuit; the panel shows the selected one.
    #[serde(skip)]
    pub by_circuit: std::collections::HashMap<String, CircuitDetail>,
    #[serde(skip)]
    pub shown: Option<(String, u64)>,
    /// `CircuitsDic.Count` and `TotalConnections` for lbCircuitsCount/lbStreamsCount.
    #[serde(skip)]
    pub totals: (usize, usize),
}

/// `ShowCircuitInfo`/`ShowStreams`/`ShowStreamsInfo` rows for one circuit.
#[derive(Clone, Debug, Default)]
pub struct CircuitDetail {
    pub path: Vec<crate::widgets::grid::GridRow>,
    pub streams: Vec<crate::widgets::grid::GridRow>,
    pub info: Vec<crate::widgets::grid::GridRow>,
    /// `lbCircuitPurpose`: the purpose column text.
    pub purpose: String,
    /// `lbCircuitInfoTime`: TIME_CREATED as Unix seconds.
    pub created: Option<i64>,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub struct StatusViewState {
    pub graph: crate::widgets::traffic::TrafficGraph,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ViewState {
    pub panel: Panel,
    pub options: options::OptionsViewState,
    pub status: StatusViewState,
    pub relays: RelaysViewState,
    pub circuits: CircuitsViewState,
    #[serde(skip)]
    pub proxies: proxies::ProxiesView,
    #[serde(skip)]
    pub log: crate::widgets::log_view::LogView,
}
