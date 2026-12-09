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

/// The unit label Main.dfm puts right of a number (`lbSeconds1`, `lbSpeed4`, …).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unit {
    None,
    Seconds,
    Milliseconds,
    Hours,
    Count,
    MiB,
    KiBps,
    MiBps,
}

impl Unit {
    /// The caption as Languages.pas writes it: abbreviated time words, `470`, size prefixes.
    pub fn text(self) -> Option<String> {
        use tcp_core::i18n::TimeUnit;
        let lang = tcp_core::i18n::current();
        let prefix = |i: usize| lang.prefixes().get(i).cloned().unwrap_or_default();
        let per_second = |i: usize| format!("{}/{}", prefix(i), crate::i18n_shim::tr("180", "s"));
        Some(match self {
            Self::None => return None,
            Self::Seconds => lang.time_word(0, TimeUnit::Second, true).to_owned(),
            Self::Milliseconds => lang.time_word(0, TimeUnit::Millisecond, true).to_owned(),
            Self::Hours => lang.time_word(0, TimeUnit::Hour, true).to_owned(),
            Self::Count => crate::i18n_shim::tr("470", "pcs"),
            Self::MiB => prefix(2),
            Self::KiBps => per_second(1),
            Self::MiBps => per_second(2),
        })
    }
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
    pub unit: Unit,
    /// String ID of the `TextHint` (placeholder) of an edit or memo.
    pub hint_id: &'static str,
}
