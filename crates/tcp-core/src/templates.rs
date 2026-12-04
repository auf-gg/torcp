//! Node-selection templates: `miSaveTemplateClick` (Main.pas ~20574) and the template part
//! of `FilterLoadClick` (~10941). A template stores the filter mode, the Entry/Middle/Exit
//! countries and the favourite/excluded node lists; `Filter/TplSave` and `Filter/TplLoad`
//! masks choose which parts are saved and loaded (1 countries, 2 favourites, 4 excludes).
//!
//! Stored value (as in Delphi): `name;mode;entry;middle;exit;favEntry;favMiddle;favExit;exclude`
//! where country lists hold bare codes (`de,fr`) and node lists hold node strings.

use crate::settings::{FilterMode, SettingMask, Settings};

pub const TPL_COUNTRIES: u32 = 1;
pub const TPL_ROUTERS: u32 = 2;
pub const TPL_EXCLUDES: u32 = 4;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Template {
    pub name: String,
    pub filter_mode: Option<FilterMode>,
    pub entry_countries: String,
    pub middle_countries: String,
    pub exit_countries: String,
    pub favorites_entry: String,
    pub favorites_middle: String,
    pub favorites_exit: String,
    pub exclude: String,
}

fn mode_index(mode: FilterMode) -> u8 {
    match mode {
        FilterMode::None => 0,
        FilterMode::Countries => 1,
        FilterMode::Favorites => 2,
    }
}

fn mode_from(index: &str) -> Option<FilterMode> {
    Some(match index.trim() {
        "0" => FilterMode::None,
        "1" => FilterMode::Countries,
        "2" => FilterMode::Favorites,
        _ => return None,
    })
}

/// `{de},{fr}` ↔ `de,fr`.
fn bare_codes(list: &str) -> String {
    list.split(',')
        .map(|c| c.trim().trim_start_matches('{').trim_end_matches('}').to_lowercase())
        .filter(|c| !c.is_empty())
        .collect::<Vec<_>>()
        .join(",")
}

fn braced_codes(list: &str) -> String {
    list.split(',')
        .map(str::trim)
        .filter(|c| !c.is_empty())
        .map(|c| format!("{{{}}}", c.trim_start_matches('{').trim_end_matches('}')))
        .collect::<Vec<_>>()
        .join(",")
}

impl Template {
    /// Template names cannot contain `;` (Delphi string 255).
    pub fn valid_name(name: &str) -> bool {
        !name.trim().is_empty() && !name.contains(';')
    }

    pub fn parse(value: &str) -> Option<Self> {
        let parts: Vec<&str> = value.split(';').collect();
        if parts.len() < 9 || parts[0].trim().is_empty() {
            return None;
        }
        Some(Self {
            name: parts[0].to_owned(),
            filter_mode: mode_from(parts[1]),
            entry_countries: parts[2].to_owned(),
            middle_countries: parts[3].to_owned(),
            exit_countries: parts[4].to_owned(),
            favorites_entry: parts[5].to_owned(),
            favorites_middle: parts[6].to_owned(),
            favorites_exit: parts[7].to_owned(),
            exclude: parts[8].to_owned(),
        })
    }

    pub fn encode(&self) -> String {
        [
            self.name.clone(),
            self.filter_mode.map(|m| mode_index(m).to_string()).unwrap_or_default(),
            self.entry_countries.clone(),
            self.middle_countries.clone(),
            self.exit_countries.clone(),
            self.favorites_entry.clone(),
            self.favorites_middle.clone(),
            self.favorites_exit.clone(),
            self.exclude.clone(),
        ]
        .join(";")
    }

    /// `miSaveTemplateClick`: capture the parts selected by `Filter/TplSave`.
    pub fn capture(name: &str, settings: &Settings) -> Self {
        let mask = settings.filter.tpl_save.0;
        let f = &settings.filter;
        let r = &settings.routers;
        let mut t = Self {
            name: name.trim().to_owned(),
            filter_mode: Some(f.filter_mode),
            ..Self::default()
        };
        if mask & TPL_COUNTRIES != 0 {
            t.entry_countries = bare_codes(&f.entry_nodes);
            t.middle_countries = bare_codes(&f.middle_nodes);
            t.exit_countries = bare_codes(&f.exit_nodes);
        }
        if mask & TPL_ROUTERS != 0 {
            t.favorites_entry = r.entry_nodes.clone();
            t.favorites_middle = r.middle_nodes.clone();
            t.favorites_exit = r.exit_nodes.clone();
        }
        if mask & TPL_EXCLUDES != 0 {
            t.exclude = r.exclude_nodes.clone();
        }
        t
    }

    /// `FilterLoadClick` for a template: load the parts selected by `Filter/TplLoad`;
    /// with `NotLoadEmptyTplData` empty parts keep the current values.
    pub fn apply(&self, settings: &mut Settings) {
        let mask = settings.filter.tpl_load.0;
        let skip_empty = settings.filter.not_load_empty_tpl_data;
        let set = |target: &mut String, value: String| {
            if !(skip_empty && value.is_empty()) {
                *target = value;
            }
        };
        if let Some(mode) = self.filter_mode {
            settings.filter.filter_mode = mode;
        }
        if mask & TPL_COUNTRIES != 0 {
            let f = &mut settings.filter;
            set(&mut f.entry_nodes, braced_codes(&self.entry_countries));
            set(&mut f.middle_nodes, braced_codes(&self.middle_countries));
            set(&mut f.exit_nodes, braced_codes(&self.exit_countries));
        }
        let r = &mut settings.routers;
        if mask & TPL_ROUTERS != 0 {
            set(&mut r.entry_nodes, self.favorites_entry.clone());
            set(&mut r.middle_nodes, self.favorites_middle.clone());
            set(&mut r.exit_nodes, self.favorites_exit.clone());
        }
        if mask & TPL_EXCLUDES != 0 {
            set(&mut r.exclude_nodes, self.exclude.clone());
        }
    }
}

/// Templates stored in settings, newest first: `(key, template)`.
pub fn list(settings: &Settings) -> Vec<(String, Template)> {
    let mut out: Vec<(String, Template)> = settings
        .templates
        .iter()
        .filter_map(|(k, v)| Template::parse(v).map(|t| (k.clone(), t)))
        .collect();
    out.sort_by(|a, b| b.0.cmp(&a.0));
    out
}

/// Stores `template` under a fresh key (Unix time, as Delphi; bumped on collision).
pub fn save(settings: &mut Settings, template: &Template, now: i64) -> String {
    let mut key = now;
    while settings.templates.contains_key(&key.to_string()) {
        key += 1;
    }
    let key = key.to_string();
    settings.templates.insert(key.clone(), template.encode());
    key
}

/// Masks default to "everything" (`TPL_MENU_DEFAULT`).
pub fn default_mask() -> SettingMask {
    SettingMask(TPL_COUNTRIES | TPL_ROUTERS | TPL_EXCLUDES)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capture_encode_parse_apply_round_trip() {
        let mut s = Settings::default();
        s.filter.filter_mode = FilterMode::Favorites;
        s.filter.entry_nodes = "{de},{fr}".into();
        s.routers.exit_nodes = "0123456789ABCDEF0123456789ABCDEF01234567".into();
        s.routers.exclude_nodes = "{ru},192.0.2.1".into();
        let t = Template::capture("work", &s);
        assert_eq!(t.entry_countries, "de,fr");
        let parsed = Template::parse(&t.encode()).expect("parse");
        assert_eq!(parsed, t);

        let mut other = Settings::default();
        other.routers.middle_nodes = "keep".into();
        parsed.apply(&mut other);
        assert_eq!(other.filter.filter_mode, FilterMode::Favorites);
        assert_eq!(other.filter.entry_nodes, "{de},{fr}");
        assert_eq!(other.routers.exit_nodes, s.routers.exit_nodes);
        assert_eq!(other.routers.exclude_nodes, "{ru},192.0.2.1");
        // NotLoadEmptyTplData keeps lists the template does not have.
        assert_eq!(other.routers.middle_nodes, "keep");
    }

    #[test]
    fn masks_limit_saved_and_loaded_parts() {
        let mut s = Settings::default();
        s.filter.tpl_save = SettingMask(TPL_EXCLUDES);
        s.routers.entry_nodes = "{de}".into();
        s.routers.exclude_nodes = "{ru}".into();
        let t = Template::capture("x", &s);
        assert!(t.entry_countries.is_empty() && t.favorites_entry.is_empty());
        assert_eq!(t.exclude, "{ru}");
        assert!(!Template::valid_name("a;b"));
        let key = save(&mut s, &t, 100);
        assert_eq!(save(&mut s, &t, 100), "101");
        assert_eq!(list(&s)[1].0, key);
    }
}
