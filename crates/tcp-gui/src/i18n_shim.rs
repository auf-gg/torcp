//! Languages.pas `TransStr`/`Load`: GUI strings by Delphi string ID through
//! `tcp_core::i18n`, with the caller's default for IDs the catalogs don't have
//! (`gui.*` port-only strings come from `assets/gui-strings.toml`).

use std::collections::HashMap;

/// Language code (`ru`, `en`, …) for a Windows locale id stored in `Main/Language`.
pub fn language_for_locale(locale: i64) -> String {
    tcp_core::i18n::available_languages(None)
        .ok()
        .and_then(|langs| {
            langs.into_iter().find(|(_, info)| i64::from(info.locale) == locale).map(|(code, _)| code)
        })
        .unwrap_or_else(|| "ru".to_owned())
}

/// `GetLangList` default: the OS language when a translation exists, Russian for
/// Ukrainian/Belarusian systems, otherwise English.
pub fn system_language_locale() -> i64 {
    let tag = sys_locale::get_locale().unwrap_or_default();
    system_language_for_tag(&tag)
}

fn system_language_for_tag(tag: &str) -> i64 {
    let langs = tcp_core::i18n::available_languages(None).unwrap_or_default();
    let find = |code: &str| langs.iter().find(|(c, _)| c == code).map(|(_, info)| i64::from(info.locale));
    let primary = tag.split(['-', '_', '.']).next().unwrap_or_default().to_ascii_lowercase();
    let code = match primary.as_str() {
        "uk" | "be" => "ru",
        other => other,
    };
    find(code).or_else(|| find("en")).unwrap_or(1049)
}

/// `FormatSettings.DecimalSeparator`: Delphi's `FloatToStrF` (in `BytesFormat`) writes the
/// OS locale's separator, not the interface language's, so "0,0 Б" on a Russian system.
pub fn decimal_separator() -> char {
    static SEPARATOR: std::sync::LazyLock<char> =
        std::sync::LazyLock::new(|| decimal_separator_for_tag(&sys_locale::get_locale().unwrap_or_default()));
    *SEPARATOR
}

/// CLDR decimal separators: a comma for these languages, minus the regions that use a
/// point (Swiss German and Italian, Spanish of the Americas).
fn decimal_separator_for_tag(tag: &str) -> char {
    const COMMA: &[&str] = &[
        "af", "az", "be", "bg", "bs", "ca", "cs", "da", "de", "el", "es", "et", "eu", "fi", "fo", "fr", "gl",
        "hr", "hu", "hy", "id", "is", "it", "ka", "kk", "ky", "lt", "lv", "mk", "mn", "nb", "nl", "nn", "no",
        "pl", "pt", "ro", "ru", "sk", "sl", "sq", "sr", "sv", "tr", "uk", "uz", "vi",
    ];
    const POINT_REGIONS: &[(&str, &[&str])] = &[
        ("de", &["ch", "li"]),
        ("it", &["ch"]),
        ("es", &["mx", "us", "pr", "do", "gt", "hn", "ni", "pa", "sv", "419"]),
    ];
    let mut parts = tag.split(['-', '_', '.', '@']).map(str::to_ascii_lowercase);
    let language = parts.next().unwrap_or_default();
    let region = parts.find(|p| p.len() == 2 || p.len() == 3 && p.bytes().all(|b| b.is_ascii_digit()));
    let point_region = POINT_REGIONS
        .iter()
        .any(|(lang, regions)| *lang == language && region.as_deref().is_some_and(|r| regions.contains(&r)));
    if COMMA.contains(&language.as_str()) && !point_region { ',' } else { '.' }
}

/// Switches the global language if `locale` differs from the current one.
pub fn apply_language(locale: i64) {
    let code = language_for_locale(locale);
    if tcp_core::i18n::current().code != code
        && let Ok(lang) = tcp_core::i18n::Lang::select(&code, None) {
            tcp_core::i18n::set_language(lang);
        }
}

/// Port-only `gui.*` strings: id → language code → text (`assets/gui-strings.toml`).
static GUI_STRINGS: std::sync::LazyLock<HashMap<String, HashMap<String, String>>> =
    std::sync::LazyLock::new(|| {
        toml::from_str(include_str!("../assets/gui-strings.toml")).expect("valid gui-strings.toml")
    });

/// Translate `id`; fall back to English, then to `default`.
pub fn tr(id: &str, default: &str) -> String {
    if let Some(rest) = id.strip_prefix("gui.") {
        let lang = tcp_core::i18n::current();
        return GUI_STRINGS
            .get(rest)
            .and_then(|texts| texts.get(lang.code.as_str()).or_else(|| texts.get("en")))
            .cloned()
            .unwrap_or_else(|| default.to_owned());
    }
    let text = tcp_core::i18n::tr(id);
    if text == id || text.is_empty() { default.to_owned() } else { text }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn system_language_follows_get_lang_list() {
        assert_eq!(system_language_for_tag("ru-RU"), 1049);
        assert_eq!(system_language_for_tag("uk-UA"), 1049);
        assert_eq!(system_language_for_tag("de-AT"), 1031);
        assert_eq!(system_language_for_tag("fr-FR"), 1033);
        assert_eq!(system_language_for_tag(""), 1033);
        assert_eq!(language_for_locale(1031), "de");
    }

    #[test]
    fn decimal_separator_follows_the_os_locale() {
        for (tag, separator) in [
            ("ru-RU", ','),
            ("ru_RU.UTF-8", ','),
            ("de-DE", ','),
            ("de-CH", '.'),
            ("es-ES", ','),
            ("es-MX", '.'),
            ("es-419", '.'),
            ("en-US", '.'),
            ("zh-CN", '.'),
            ("", '.'),
        ] {
            assert_eq!(decimal_separator_for_tag(tag), separator, "{tag}");
        }
    }

    /// Every `"gui.*"` id in the sources has all five languages, and the English
    /// default written in the code matches the table.
    #[test]
    fn gui_strings_are_complete() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut used = std::collections::BTreeMap::<String, Option<String>>::new();
        let mut stack = vec![dir];
        while let Some(path) = stack.pop() {
            if path.is_dir() {
                stack.extend(std::fs::read_dir(&path).unwrap().map(|e| e.unwrap().path()));
                continue;
            }
            if path.extension().is_none_or(|e| e != "rs") || path.ends_with("i18n_shim.rs") {
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap();
            for (pos, _) in text.match_indices("\"gui.") {
                let rest = &text[pos + 5..];
                let Some(end) = rest.find('"') else { continue };
                let id = &rest[..end];
                if id.is_empty() || id.ends_with('.') || id.contains('{') {
                    continue;
                }
                let after = rest[end + 1..].trim_start();
                let default = after
                    .strip_prefix(',')
                    .map(str::trim_start)
                    .and_then(|a| a.strip_prefix('"'))
                    .and_then(|a| a.find('"').map(|e| a[..e].to_owned()));
                used.entry(id.to_owned()).or_insert(None).get_or_insert_with(String::new);
                if let Some(default) = default {
                    used.insert(id.to_owned(), Some(default));
                }
            }
        }
        // Built from data at run time.
        for id in ["accent.0", "accent.1", "accent.2"] {
            used.insert(id.into(), None);
        }
        for id in tcp_core::apply::ISSUE_IDS {
            used.insert(format!("issue.{id}"), None);
        }
        let mut problems = Vec::new();
        for (id, default) in &used {
            let Some(texts) = GUI_STRINGS.get(id) else {
                problems.push(format!("{id}: missing"));
                continue;
            };
            for lang in ["en", "ru", "de", "es", "zh"] {
                if texts.get(lang).is_none_or(|t| t.trim().is_empty()) {
                    problems.push(format!("{id}: no {lang}"));
                }
            }
            if let Some(default) = default.as_deref().filter(|d| !d.is_empty())
                && texts.get("en").map(String::as_str) != Some(default)
            {
                problems.push(format!("{id}: code default {default:?} != en"));
            }
        }
        for id in GUI_STRINGS.keys() {
            if !used.contains_key(id) {
                problems.push(format!("{id}: unused"));
            }
        }
        assert!(problems.is_empty(), "{problems:#?}");
    }
}
