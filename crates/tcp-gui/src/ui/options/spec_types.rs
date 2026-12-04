//! Types of the generated options table (`spec.rs`).

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    General,
    Network,
    Filter,
    Server,
    HiddenServices,
    Lists,
    Other,
}

#[derive(Clone, Copy, Debug)]
pub enum Kind {
    Bool,
    Int { min: i64, max: i64 },
    Text,
    /// A `TMemo` stored as a comma-separated string.
    Multiline,
    /// A combobox: stable serde names plus the Delphi `LoadList` string ID for labels.
    Choice { list_id: &'static str, choices: &'static [&'static str] },
}

#[derive(Clone, Copy, Debug)]
pub struct Field {
    pub tab: Tab,
    /// Delphi group box name (`gb*`), used for grouping.
    pub group: &'static str,
    /// String ID of the group box caption.
    pub group_id: &'static str,
    /// TOML path in `Settings`, e.g. `network.socks_port`.
    pub path: &'static str,
    pub kind: Kind,
    /// String ID of the label/caption.
    pub label_id: &'static str,
    /// Original Delphi control name (for reference/debugging).
    pub control: &'static str,
}
