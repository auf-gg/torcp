use std::fs;
use tcp_core::torrc::*;

fn flags() -> ConfigFlags {
    ConfigFlags::empty()
}

#[test]
fn option_parser_spacing_case_comments_and_index() {
    for (line, name, comment) in [
        ("  SocksPort 9050 # note", "SocksPort", false),
        ("## SocksPort 1", "SocksPort", true),
        ("# # SocksPort 1", "#", true),
        ("SocksPort\t1", "SocksPort", false),
        ("\tSocksPort 1", "", false),
        (" #", "", true),
    ] {
        assert_eq!(
            get_option_name(line, true),
            (name.into(), comment),
            "{line}"
        );
    }
    for (line, option, comments, only, expected) in [
        (
            "  sOcKsPoRt 9050 # note",
            "SocksPort",
            false,
            false,
            Some("9050"),
        ),
        ("SocksPort", "SocksPort", false, true, None),
        ("SocksPort ", "SocksPort", false, true, Some("")),
        ("SocksPort ", "SocksPort", false, false, None),
        ("SocksPort\t1", "SocksPort", false, false, None),
        ("##SocksPort 1", "SocksPort", true, false, Some("1")),
        ("# SocksPort 1", "SocksPort", false, false, None),
        ("# # SocksPort 1", "SocksPort", true, false, None),
        ("SocksPortion 1", "SocksPort", false, true, None),
        (
            "HiddenServicePort 80 127.0.0.1:80",
            "HiddenServicePort 80",
            false,
            false,
            Some("127.0.0.1:80"),
        ),
        ("Name \"a#b\"", "Name", false, false, Some("\"a")),
    ] {
        assert_eq!(
            try_get_option(line, option, comments, only),
            expected,
            "{line}"
        );
    }
    let config = ConfigFile::from_text("# Foo 1\nfOO 2\nFoo\t3\n");
    assert_eq!(config.option_index()["foo"].len(), 3);
}

#[test]
fn exact_round_trip_and_multi_value_flags() -> Result<(), ConfigError> {
    for text in [
        "",
        "# comments\r\n\r\nBridge one\r\nBridge two\r\n",
        "\n\n",
        "Foo 1",
        "Foo 1\r\nBar 2\n# trailing",
    ] {
        assert_eq!(ConfigFile::from_text(text).to_text(), text);
    }
    let text = "# Header\n\n# Bridge commented\nbRIDGE first # related\nBridge second\nUnrelated value # KEEP\n\n";
    let mut config = ConfigFile::from_text(text);
    assert_eq!(config.get("BRIDGE", "default", flags())?, "first");
    assert_eq!(config.get_all("bridge", flags())?, ["first", "second"]);
    assert_eq!(
        config.get_all("bridge", ConfigFlags::FIND_COMMENTS)?,
        ["commented", "first", "second"]
    );
    assert_eq!(config.get("bridge", "0", ConfigFlags::EXIST_CHECK)?, "1");
    assert_eq!(config.get("absent", "0", ConfigFlags::EXIST_CHECK)?, "0");
    config.set("Bridge", "changed", flags())?;
    assert_eq!(
        config.to_text(),
        "# Header\n\n# Bridge commented\nBridge changed\nBridge second\nUnrelated value # KEEP\n\n"
    );
    config.delete(&["bridge"], flags())?;
    assert_eq!(config.get_all("Bridge", flags())?, Vec::<String>::new());
    assert!(config.to_text().contains("# Bridge commented\n"));
    config.delete(&["bridge"], ConfigFlags::FIND_COMMENTS)?;
    assert!(!config.to_text().contains("Bridge"));
    Ok(())
}

#[test]
fn setting_comments_defaults_and_parameter_deletion() -> Result<(), ConfigError> {
    let mut config = ConfigFile::from_text("# Foo 0\nFoo 1\nFoo 2\nKeep 3");
    config.set("FOO", "4", ConfigFlags::FIND_COMMENTS)?;
    assert_eq!(config.get_all("foo", flags())?, ["4", "1", "2"]);
    config.set("Foo", "", flags())?;
    assert_eq!(config.get_all("foo", flags())?, ["1", "2"]);
    config.set("SafeLogging", "1", flags())?;
    assert!(!config.to_text().contains("SafeLogging"));
    config.set("safelogging", "1", flags())?; // Defaults dictionary, unlike index, is case-sensitive.
    assert!(config.to_text().contains("safelogging 1"));
    let mut config = ConfigFile::from_text(
        "# HiddenServicePort 80 1.2.3.4:80\nHiddenServicePort 80 1.2.3.4:80\nHiddenServicePort 443 1.2.3.4:443\nOther x\n",
    );
    config.delete(&["HiddenServicePort 80"], ConfigFlags::PARAM_WITH_SPACE)?;
    assert_eq!(
        config.get_all("HiddenServicePort", flags())?,
        ["443 1.2.3.4:443"]
    );
    config.delete(
        &["HiddenServicePort 80"],
        ConfigFlags::PARAM_WITH_SPACE | ConfigFlags::FIND_COMMENTS,
    )?;
    assert_eq!(
        config.to_text(),
        "HiddenServicePort 443 1.2.3.4:443\nOther x\n"
    );
    config.add_all("HiddenServicePort", &[], flags())?;
    assert_eq!(config.to_text(), "Other x\n");
    config.add("Foo", "one", flags())?;
    config.add_all("Foo", &["".into(), "two".into()], flags())?;
    assert_eq!(config.get_all("Foo", flags())?, ["one", "two"]);
    assert!(config.set("Foo", "bad\ninjected", flags()).is_err());
    Ok(())
}

#[test]
fn checked_values_reset_invalid_active_but_not_comments() -> Result<(), ConfigError> {
    let mut config = ConfigFile::from_text("# Foo bad\nFoo 999\nSafeLogging 2\nBar $10\n");
    assert_eq!(config.get_integer("Foo", 4, 1, 10, flags())?, 4);
    assert!(config.to_text().contains("Foo 4"));
    assert!(config.get_boolean("SafeLogging", true, flags())?);
    assert!(!config.to_text().contains("SafeLogging"));
    assert_eq!(config.get_integer("Bar", 1, 0, 20, flags())?, 16);
    assert_eq!(
        config.get_integer("Foo", 8, 0, 10, ConfigFlags::FIND_COMMENTS)?,
        8
    );
    assert!(config.to_text().starts_with("# Foo bad"));
    assert_eq!(
        config.get_typed("Foo", "", flags(), ParamType::Integer { min: 0, max: 1 })?,
        ""
    );
    assert_eq!(config.get_all("Foo", flags())?, Vec::<String>::new());
    Ok(())
}

#[test]
fn encoding_atomic_save_blank_line_flags_and_recovery() -> Result<(), Box<dyn std::error::Error>> {
    let dir = std::env::temp_dir().join(format!(
        "tcp-foundation-torrc-{:016x}",
        rand::random::<u64>()
    ));
    fs::create_dir(&dir)?;
    let path = dir.join("torrc");
    let backup = dir.join("torrc.backup");
    let mut config = ConfigFile::load(&path)?;
    config.add("Foo", "1", ConfigFlags::AUTO_SAVE)?;
    assert_eq!(fs::read_to_string(&path)?, "Foo 1\n");
    fs::write(&path, b"Foo externally-edited\n")?;
    assert!(matches!(config.save(flags()), Err(ConfigError::Conflict)));
    assert_eq!(fs::read_to_string(&path)?, "Foo externally-edited\n");
    let mut left = ConfigFile::load(&path)?;
    let mut right = ConfigFile::load(&path)?;
    left.set("Foo", "left", flags())?;
    right.set("Foo", "right", flags())?;
    let barrier = std::sync::Barrier::new(2);
    let (left, right) = std::thread::scope(|scope| {
        let left = scope.spawn(|| { barrier.wait(); left.save(flags()) });
        let right = scope.spawn(|| { barrier.wait(); right.save(flags()) });
        (left.join(), right.join())
    });
    let left = left.map_err(|_| "left save thread panicked")?;
    let right = right.map_err(|_| "right save thread panicked")?;
    assert!(matches!((&left, &right), (Ok(()), Err(ConfigError::Conflict)) | (Err(ConfigError::Conflict), Ok(()))));
    for (bytes, encoding) in [
        (
            b"\xef\xbb\xbf# UTF8\r\n\r\nFoo 1".to_vec(),
            FileEncoding::Utf8Bom,
        ),
        (b"Foo 1\n".to_vec(), FileEncoding::Utf8),
        (
            [
                vec![0xff, 0xfe],
                "Foo 1\n"
                    .encode_utf16()
                    .flat_map(u16::to_le_bytes)
                    .collect(),
            ]
            .concat(),
            FileEncoding::Utf16Le,
        ),
        (
            [
                vec![0xfe, 0xff],
                "Foo 1\n"
                    .encode_utf16()
                    .flat_map(u16::to_be_bytes)
                    .collect(),
            ]
            .concat(),
            FileEncoding::Utf16Be,
        ),
    ] {
        fs::write(&path, &bytes)?;
        let mut config = ConfigFile::load(&path)?;
        assert_eq!(config.encoding, encoding);
        config.save(flags())?;
        assert_eq!(fs::read(&path)?, bytes);
    }
    let mut config = ConfigFile::from_text("\n\n# Keep\n\nFoo 1\n\n");
    config.save_to(&path, ConfigFlags::DELETE_BLANK_LINES)?;
    assert_eq!(fs::read_to_string(&path)?, "\n# Keep\nFoo 1\n");
    fs::write(&path, b"\xffBAD")?;
    assert!(ConfigFile::load(&path).is_err());
    fs::write(&path, b"")?;
    fs::write(&backup, b"# restore\nFoo 2\n")?;
    check_file_encoding(&path, &backup, None)?;
    assert_eq!(fs::read(&path)?, b"\xef\xbb\xbf# restore\nFoo 2\n");
    fs::remove_file(&path)?;
    check_file_encoding(&path, &backup, None)?;
    assert!(path.exists());
    fs::write(&path, [0xe9])?;
    check_file_encoding(&path, &backup, Some(encoding_rs::WINDOWS_1252))?;
    assert_eq!(fs::read(&path)?, "\u{feff}é".as_bytes());
    assert!(decode_config(&[0xff, 0xfe, 0]).is_err());
    assert!(decode_config(&[0xff, 0xfe, 0, 0xd8]).is_err());
    fs::remove_dir_all(dir)?;
    Ok(())
}
