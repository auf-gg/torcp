//! Languages.pas extraction, fallback, formatting and TranslateTime regressions.
use std::{collections::BTreeSet, error::Error};
use tcp_core::i18n::{self, Lang, TimeUnit, format_placeholders};

#[test]
fn all_languages_parse_have_the_same_ids_and_report_coverage() -> Result<(), Box<dyn Error>> {
    let ru = Lang::builtin("ru")?;
    let ids: BTreeSet<_> = ru.ids().collect();
    assert_eq!(ids.len(), 890);
    for code in ["ru", "en", "de", "es", "zh"] {
        let lang = Lang::builtin(code)?;
        assert_eq!(lang.ids().collect::<BTreeSet<_>>(), ids, "{code}");
        eprintln!(
            "{code}: {} untranslated IDs: {:?}",
            lang.info().missing_ids.len(),
            lang.info().missing_ids
        );
        assert_eq!(lang.headers("RoutersHeader").len(), 10);
        assert_eq!(lang.prefixes().len(), 7);
        assert_ne!(lang.tr("au"), "au");
        assert_ne!(lang.tr("734"), "734");
    }
    assert_eq!(Lang::builtin("en")?.tr("au"), "Australia");
    assert_eq!(Lang::builtin("ru")?.tr("au"), "Австралия");
    assert_eq!(Lang::builtin("en")?.tr("103"), "Change\r\nCircuit");
    assert_eq!(Lang::builtin("zh")?.colon_space(), "：");
    assert_eq!(Lang::builtin("de")?.colon_space(), ": ");
    Ok(())
}

#[test]
fn placeholders_are_safe_and_delphi_compatible() -> Result<(), Box<dyn Error>> {
    assert_eq!(
        format_placeholders("%s: %d%%", &[&"done", &25]),
        "done: 25%"
    );
    assert_eq!(
        format_placeholders("%1:s %0:d %s", &[&7, &"seven"]),
        "seven 7 seven"
    );
    assert_eq!(format_placeholders("%d %s %x %", &[&3]), "3 %s %x %");
    assert_eq!(format_placeholders("中文 %s", &[&"Tor"]), "中文 Tor");
    assert_eq!(
        Lang::builtin("en")?.format("321", &[&3, &42]),
        "Shown: 3 of 42"
    );
    Ok(())
}

#[test]
fn time_pluralization_ru_and_en() -> Result<(), Box<dyn Error>> {
    let ru = Lang::builtin("ru")?;
    let en = Lang::builtin("en")?;
    for (n, word) in [
        (0, "секунд"),
        (1, "секунда"),
        (2, "секунды"),
        (5, "секунд"),
        (11, "секунд"),
        (21, "секунда"),
        (22, "секунды"),
        (111, "секунд"),
    ] {
        assert_eq!(
            ru.translate_time(n, TimeUnit::Second, false),
            format!("{n} {word}")
        );
    }
    for n in [0, 2, 5, 11, 21, 101] {
        assert_eq!(
            en.translate_time(n, TimeUnit::Second, false),
            format!("{n} seconds")
        );
    }
    assert_eq!(en.translate_time(1, TimeUnit::Second, false), "1 second");
    assert_eq!(en.translate_time(21, TimeUnit::Second, true), "21 sec");
    assert_eq!(
        ru.translate_time(-21, TimeUnit::Second, false),
        "-21 секунда"
    );
    Ok(())
}

#[test]
fn external_languages_fallback_arrays_and_selection() -> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("en.toml");
    std::fs::write(
        &file,
        r#"
"100" = "Launch"
"101" = ""
[arrays]
RoutersHeader = ["Custom", ""]
[meta]
name = "Custom English"
locale = 1033
translator = "Test"
"#,
    )?;
    let custom = Lang::select("en", Some(dir.path()))?;
    assert_eq!(custom.tr("100"), "Launch");
    assert_eq!(custom.tr("101"), "Запуск...");
    assert_eq!(custom.tr("missing-id"), "missing-id");
    assert_eq!(custom.headers("RoutersHeader")[0], "Custom");
    assert_eq!(custom.headers("RoutersHeader")[1], "IPv4 адрес");
    assert_eq!(custom.headers("RoutersHeader").len(), 10);
    assert_eq!(i18n::available_languages(Some(dir.path()))?.len(), 5);
    assert!(Lang::select("../en", Some(dir.path())).is_err());
    assert_eq!(Lang::select("de", Some(dir.path()))?.info().locale, 1031);
    std::fs::write(file, "invalid = [")?;
    assert!(Lang::select("en", Some(dir.path())).is_err());
    Ok(())
}

#[test]
fn global_language_snapshot_can_be_retained_across_switches() -> Result<(), Box<dyn Error>> {
    i18n::set_language(Lang::builtin("en")?);
    let snapshot = i18n::current();
    i18n::set_language(Lang::builtin("ru")?);
    assert_eq!(snapshot.tr("100"), "Start");
    assert_eq!(i18n::tr("100"), "Старт");
    Ok(())
}
