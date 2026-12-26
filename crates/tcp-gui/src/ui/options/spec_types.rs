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
    pub fn text(self) -> String {
        use tcp_core::i18n::TimeUnit;
        let lang = tcp_core::i18n::current();
        let prefix = |i: usize| lang.prefixes().get(i).cloned().unwrap_or_default();
        let per_second = |i: usize| format!("{}/{}", prefix(i), crate::i18n_shim::tr("180", "s"));
        match self {
            Self::Seconds => lang.time_word(0, TimeUnit::Second, true).to_owned(),
            Self::Milliseconds => lang.time_word(0, TimeUnit::Millisecond, true).to_owned(),
            Self::Hours => lang.time_word(0, TimeUnit::Hour, true).to_owned(),
            Self::Count => crate::i18n_shim::tr("470", "pcs"),
            Self::MiB => prefix(2),
            Self::KiBps => per_second(1),
            Self::MiBps => per_second(2),
        }
    }
}

/// A place on an options page in Main.dfm units (pixels at 96 DPI).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bounds {
    pub left: i16,
    pub top: i16,
    pub width: i16,
    pub height: i16,
}

impl Bounds {
    pub const fn new(left: i16, top: i16, width: i16, height: i16) -> Self {
        Self { left, top, width, height }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Field {
    pub tab: Tab,
    /// TOML path in `Settings`, e.g. `network.socks_port`.
    pub path: &'static str,
    pub kind: Kind,
    /// String ID of the label/caption; `=` starts a literal caption.
    pub label_id: &'static str,
    /// Original Delphi control name.
    pub control: &'static str,
    pub bounds: Bounds,
    /// String ID of the `TextHint` (placeholder) of an edit or memo.
    pub hint_id: &'static str,
}

/// A `TGroupBox`.
#[derive(Clone, Copy, Debug)]
pub struct Group {
    pub tab: Tab,
    pub title_id: &'static str,
    pub bounds: Bounds,
}

#[derive(Clone, Copy, Debug)]
pub enum Text {
    Id(&'static str),
    Unit(Unit),
}

/// A `TLabel` with a constant caption.
#[derive(Clone, Copy, Debug)]
pub struct Label {
    pub tab: Tab,
    pub text: Text,
    /// `taRightJustify`: the text ends at the right edge of `bounds`.
    pub right: bool,
    /// Path of the field it belongs to: both are disabled together. Empty for a caption.
    pub field: &'static str,
    pub bounds: Bounds,
}
