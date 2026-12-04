//! `Languages.pas`: LoadStr, LoadLns, TranslateArray, TranslateTime and GetLangList.
//! Country codes are string IDs too. External TOML files override embedded languages.
//! Unlike Delphi's Russian rule for every locale, English uses singular only for 1.
//! Other locales retain Delphi's array/form selection; negative times use magnitude.

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::{Arc, OnceLock, RwLock},
};

use serde::{Deserialize, Serialize};
use thiserror::Error;

const BUILTINS: [(&str, &str); 5] = [
    ("ru", include_str!("../../../assets/i18n/ru.toml")),
    ("en", include_str!("../../../assets/i18n/en.toml")),
    ("de", include_str!("../../../assets/i18n/de.toml")),
    ("es", include_str!("../../../assets/i18n/es.toml")),
    ("zh", include_str!("../../../assets/i18n/zh.toml")),
];

#[derive(Debug, Error)]
pub enum Error {
    #[error("cannot read language {path}: {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("invalid language TOML: {0}")]
    Toml(#[from] toml::de::Error),
    #[error("unknown language: {0}")]
    UnknownLanguage(String),
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LanguageInfo {
    pub name: String,
    pub locale: u16,
    pub translator: String,
    /// Extraction coverage, before Russian fallbacks were inserted.
    pub missing_ids: Vec<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct Catalog {
    meta: LanguageInfo,
    arrays: BTreeMap<String, Vec<String>>,
    #[serde(flatten)]
    strings: BTreeMap<String, String>,
}

fn russian() -> &'static Catalog {
    static RU: OnceLock<Catalog> = OnceLock::new();
    // Assets are tested at build time; retain a usable empty catalog if damaged.
    RU.get_or_init(|| toml::from_str(BUILTINS[0].1).unwrap_or_default())
}

#[derive(Debug, Clone)]
pub struct Lang {
    pub code: String,
    catalog: Catalog,
}

impl Default for Lang {
    fn default() -> Self {
        Self {
            code: "ru".into(),
            catalog: russian().clone(),
        }
    }
}

impl Lang {
    pub fn builtin(code: &str) -> Result<Self, Error> {
        let text = BUILTINS
            .iter()
            .find(|(id, _)| *id == code)
            .ok_or_else(|| Error::UnknownLanguage(code.into()))?
            .1;
        Self::from_toml(code, text)
    }

    pub fn from_toml(code: &str, text: &str) -> Result<Self, Error> {
        let mut catalog: Catalog = toml::from_str(text)?;
        for (name, defaults) in &russian().arrays {
            let values = catalog.arrays.entry(name.clone()).or_default();
            values.resize(defaults.len(), String::new());
            for (value, default) in values.iter_mut().zip(defaults) {
                if value.trim().is_empty() {
                    value.clone_from(default);
                }
            }
        }
        Ok(Self {
            code: code.into(),
            catalog,
        })
    }

    pub fn load(path: impl AsRef<Path>) -> Result<Self, Error> {
        let path = path.as_ref();
        let text = fs::read_to_string(path).map_err(|source| Error::Io {
            path: path.into(),
            source,
        })?;
        Self::from_toml(
            path.file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("external"),
            &text,
        )
    }

    /// External `<code>.toml` wins; malformed external files return an error.
    pub fn select(code: &str, directory: Option<&Path>) -> Result<Self, Error> {
        if let Some(directory) = directory {
            let path = directory.join(format!("{code}.toml"));
            // Do not let a language name escape the language directory.
            if Path::new(code).components().count() != 1 || code.contains(['/', '\\']) {
                return Err(Error::UnknownLanguage(code.into()));
            }
            match fs::metadata(&path) {
                Ok(_) => return Self::load(path),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(source) => return Err(Error::Io { path, source }),
            }
        }
        Self::builtin(code)
    }

    pub fn info(&self) -> &LanguageInfo {
        &self.catalog.meta
    }

    pub fn tr<'a>(&'a self, id: &'a str) -> &'a str {
        self.catalog
            .strings
            .get(id)
            .filter(|s| !s.is_empty())
            .or_else(|| russian().strings.get(id))
            .map(String::as_str)
            .unwrap_or(id)
    }

    pub fn ids(&self) -> impl Iterator<Item = &str> {
        self.catalog.strings.keys().map(String::as_str)
    }

    /// Delphi array identifiers, e.g. `RoutersHeader`, `SecondTime`, `Prefixes`.
    pub fn array(&self, name: &str) -> &[String] {
        self.catalog
            .arrays
            .get(name)
            .filter(|v| !v.is_empty())
            .or_else(|| russian().arrays.get(name))
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    pub fn headers(&self, name: &str) -> &[String] {
        self.array(name)
    }

    pub fn prefixes(&self) -> &[String] {
        self.array("Prefixes")
    }

    pub fn colon(&self) -> &'static str {
        if matches!(self.info().locale, 1028 | 2052 | 3076) {
            "："
        } else {
            ":"
        }
    }

    pub fn colon_space(&self) -> &'static str {
        if self.colon() == ":" { ": " } else { "：" }
    }

    pub fn translate_time(&self, n: i64, unit: TimeUnit, abbr: bool) -> String {
        format!("{n} {}", self.time_word(n, unit, abbr))
    }

    pub fn time_word(&self, n: i64, unit: TimeUnit, abbr: bool) -> &str {
        let n = n.unsigned_abs();
        let index = if abbr {
            0
        } else if self.code == "en" || self.info().locale == 1033 {
            if n == 1 { 1 } else { 3 }
        } else {
            match (n % 100, n % 10) {
                (11..=19, _) | (_, 0 | 5..=9) => 3,
                (_, 1) => 1,
                _ => 2,
            }
        };
        self.array(unit.array_name())
            .get(index)
            .map(String::as_str)
            .or_else(|| {
                russian()
                    .arrays
                    .get(unit.array_name())
                    .and_then(|v| v.get(index))
                    .map(String::as_str)
            })
            .unwrap_or("")
    }

    pub fn format(&self, id: &str, args: &[&dyn std::fmt::Display]) -> String {
        format_placeholders(self.tr(id), args)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimeUnit {
    Millisecond,
    Second,
    Minute,
    Hour,
    Day,
    Week,
    Month,
    Year,
}

impl TimeUnit {
    pub fn array_name(self) -> &'static str {
        match self {
            Self::Millisecond => "MillisecondTime",
            Self::Second => "SecondTime",
            Self::Minute => "MinuteTime",
            Self::Hour => "HourTime",
            Self::Day => "DayTime",
            Self::Week => "WeekTime",
            Self::Month => "MonthTime",
            Self::Year => "YearTime",
        }
    }
}

/// Delphi Format's `%s`, `%d`, `%%` and zero-based `%0:s`/`%1:d`.
/// Missing arguments and unsupported conversions remain visible, never panic.
pub fn format_placeholders(text: &str, args: &[&dyn std::fmt::Display]) -> String {
    let mut result = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut next = 0;
    while let Some(c) = chars.next() {
        if c != '%' {
            result.push(c);
            continue;
        }
        if chars.peek() == Some(&'%') {
            chars.next();
            result.push('%');
            continue;
        }
        let mut spec = String::from("%");
        let mut digits = String::new();
        while chars.peek().is_some_and(char::is_ascii_digit) {
            if let Some(c) = chars.next() {
                digits.push(c);
                spec.push(c);
            }
        }
        let index = if chars.peek() == Some(&':') {
            chars.next();
            spec.push(':');
            digits.parse::<usize>().ok()
        } else if digits.is_empty() {
            Some(next)
        } else {
            None
        };
        if let Some(c) = chars.next() {
            spec.push(c);
            if matches!(c, 's' | 'd' | 'S' | 'D')
                && let Some(index) = index
                && let Some(value) = args.get(index)
            {
                result.push_str(&value.to_string());
                next = index.saturating_add(1);
                continue;
            }
        }
        result.push_str(&spec);
    }
    result
}

pub fn available_languages(directory: Option<&Path>) -> Result<Vec<(String, LanguageInfo)>, Error> {
    let mut languages = BTreeMap::new();
    for (code, _) in BUILTINS {
        languages.insert(code.into(), Lang::builtin(code)?.catalog.meta);
    }
    if let Some(directory) = directory {
        let entries = match fs::read_dir(directory) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(languages.into_iter().collect());
            }
            Err(source) => {
                return Err(Error::Io {
                    path: directory.into(),
                    source,
                });
            }
        };
        for entry in entries {
            let entry = entry.map_err(|source| Error::Io {
                path: directory.into(),
                source,
            })?;
            let path = entry.path();
            if path.extension().is_some_and(|s| s == "toml") {
                let lang = Lang::load(path)?;
                languages.insert(lang.code, lang.catalog.meta);
            }
        }
    }
    Ok(languages.into_iter().collect())
}

fn global() -> &'static RwLock<Arc<Lang>> {
    static LANG: OnceLock<RwLock<Arc<Lang>>> = OnceLock::new();
    LANG.get_or_init(|| RwLock::new(Arc::new(Lang::default())))
}

/// Snapshot once per GUI frame to avoid locking for each label.
pub fn current() -> Arc<Lang> {
    global()
        .read()
        .unwrap_or_else(|poison| poison.into_inner())
        .clone()
}

pub fn set_language(lang: Lang) {
    *global()
        .write()
        .unwrap_or_else(|poison| poison.into_inner()) = Arc::new(lang);
}

pub fn tr(id: &str) -> String {
    current().tr(id).to_owned()
}
