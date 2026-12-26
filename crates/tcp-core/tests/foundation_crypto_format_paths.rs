use std::cmp::Ordering;
use std::fs;
use std::path::Path;
use tcp_core::crypto::*;
use tcp_core::format::*;
use tcp_core::paths::*;

#[test]
fn tor_s2k_independently_computed_vectors() {
    // Python reference, independent of Rust implementation:
    // m = salt + password.encode('utf-8')
    // digest = hashlib.sha1((m * ((65536 + len(m)-1)//len(m)))[:65536]).hexdigest()
    for (password, salt, encoded) in [
        (
            "password",
            *b"\x00\x01\x02\x03\x04\x05\x06\x07",
            "16:000102030405060760C87497E84D0A8CD37709BE12A1947FF1D4B54538",
        ),
        (
            "tést",
            *b"12345678",
            "16:313233343536373860E647D2CE1B326AE3D0F81CB32AADDDE5FE99B8FE",
        ),
    ] {
        assert_eq!(get_password_hash_with_salt(password, &salt), encoded);
        assert!(verify_password_hash(password, encoded));
        assert!(!verify_password_hash("wrong", encoded));
    }
    assert!(get_password_hash("").is_empty());
    let hash = get_password_hash("hello");
    assert_eq!(hash.len(), 61);
    assert!(verify_password_hash("hello", &hash));
    assert!(!verify_password_hash("x", "16:00"));
    assert!(!verify_password_hash("x", "bad"));
    for length in [0, 1, 8, 1024] {
        let random = random_string(length);
        assert_eq!(random.len(), length);
        assert!(random.bytes().all(|c| c.is_ascii_alphanumeric()));
    }
}

#[test]
fn hex_and_stored_password_compatibility() -> Result<(), Box<dyn std::error::Error>> {
    assert_eq!(bytes_to_hex(&[0, 0xab, 0xff]), "00ABFF");
    assert_eq!(hex_to_bytes("00abFF")?, [0, 0xab, 0xff]);
    assert!(hex_to_bytes("0").is_err());
    assert!(hex_to_bytes("GG").is_err());
    assert_eq!(str_to_hex("Aé"), "41E9");
    assert_eq!(hex_to_str("41E9F")?, "Aé");
    let encoded = crypt("password123!", "True");
    // Python: ''.join(f'{ord(c)+ord("True"[i%4])-48:02X}' for i,c in enumerate("password123!"))
    assert_eq!(encoded, "94A3B8A89BB1B79955747856");
    assert_eq!(decrypt(&encoded, "True")?, "password123!");
    assert_eq!(crypt("", "True"), "");
    assert_eq!(decrypt("AB", "")?, "");
    Ok(())
}

#[test]
fn byte_format_natural_sort_plural_and_downsample() -> Result<(), Box<dyn std::error::Error>> {
    let labels = ["B", "KB", "MB", "GB", "TB"];
    for (bytes, expected) in [
        (0.0, "0.0 B"),
        (1024.0, "1024.0 B"),
        (1536.0, "1.5 KB"),
        (-1.0, "-1.0 B"),
    ] {
        assert_eq!(bytes_format(bytes, &labels), expected);
    }
    for (text, expected) in [
        ("1.5 KB", 1536),
        ("2 MB", 2097152),
        ("2.5 B", 2),
        ("bad KB", 0),
        ("1 unknown", 0),
        ("100", 0),
    ] {
        assert_eq!(format_size_to_bytes(text, &labels), expected);
    }
    for (a, b, expected) in [
        ("x2", "x10", Ordering::Less),
        ("x02", "x2", Ordering::Equal),
        ("Ab2", "ab2", Ordering::Equal),
        ("1", "a", Ordering::Less),
        ("x", "x0", Ordering::Less),
        ("", "", Ordering::Equal),
        ("x999999999999999", "x999999999", Ordering::Equal),
    ] {
        assert_eq!(compare_natural_text(a, b, false), expected, "{a} vs {b}");
    }
    assert_ne!(compare_natural_text("A", "a", true), Ordering::Equal);
    assert!(check_file_version("0.4.8.10-alpha", "0.4.8.9"));
    assert!(!check_file_version("0.4.8.9", "0.4.8.10"));
    assert_eq!(comp_flags_asc("10|other", "2|other"), Ordering::Greater);
    assert_eq!(comp_int_asc("bad", "0"), Ordering::Equal);
    let forms = ["s", "one", "few", "many"];
    for (number, word) in [
        (0, "many"),
        (1, "one"),
        (2, "few"),
        (4, "few"),
        (5, "many"),
        (11, "many"),
        (14, "many"),
        (21, "one"),
        (22, "few"),
        (101, "one"),
        (112, "many"),
        (-1, "many"),
    ] {
        assert_eq!(
            translate_time(number, forms, true, false),
            format!("{number} {word}")
        );
    }
    assert_eq!(translate_time(5, forms, false, true), "s");
    let data: Vec<_> = (0..100)
        .map(|i| [i as f64, if i == 50 { 100.0 } else { 0.0 }])
        .collect();
    for threshold in [0, 1, 2, 100, 101] {
        assert_eq!(sample_down(&data, threshold), data);
    }
    for threshold in 3..100 {
        let sampled = sample_down(&data, threshold);
        assert_eq!(sampled.len(), threshold);
        assert_eq!(sampled.first(), data.first());
        assert_eq!(sampled.last(), data.last());
        assert!(sampled.windows(2).all(|w| w[0][0] < w[1][0]));
    }
    assert!(sample_down(&data, 10).contains(&[50.0, 100.0]));
    let date = chrono::NaiveDate::parse_from_str("2026-12-04", "%Y-%m-%d")?;
    assert_eq!(
        get_log_file_name_at(Path::new("logs"), 0, date),
        Path::new("logs/console.log")
    );
    assert_eq!(
        get_log_file_name_at(Path::new("logs"), 1, date),
        Path::new("logs/2026-12.log")
    );
    assert_eq!(
        get_log_file_name_at(Path::new("logs"), 2, date),
        Path::new("logs/2026-12-1W.log")
    );
    assert_eq!(
        get_log_file_name_at(Path::new("logs"), 3, date),
        Path::new("logs/2026-12-04.log")
    );
    // Friday 1 Jan 2027 is in the last ISO week of December; Wednesday 31 Mar 2027 in
    // the first week of April (Delphi WeekOfTheMonth).
    let week = |d: &str| {
        let date = chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d").unwrap();
        get_log_file_name_at(Path::new(""), 2, date)
    };
    assert_eq!(week("2027-01-01"), Path::new("2027-01-5W.log"));
    assert_eq!(week("2027-03-31"), Path::new("2027-03-1W.log"));
    assert_eq!(week("2027-03-29"), Path::new("2027-03-1W.log"));
    assert_eq!(week("2027-03-28"), Path::new("2027-03-4W.log"));
    Ok(())
}

#[test]
fn list_group_order_and_deduplication() {
    let mut hosts: Vec<String> = ["example.com", "::1", "10.0.0.10", "10.0.0.2"]
        .map(str::to_owned)
        .into();
    sort_hosts_list(&mut hosts, SortOrder::Ascending);
    assert_eq!(hosts, ["10.0.0.2", "10.0.0.10", "::1", "example.com"]);
    sort_hosts_list(&mut hosts, SortOrder::Descending);
    assert_eq!(hosts, ["example.com", "::1", "10.0.0.10", "10.0.0.2"]);
    let mut nodes: Vec<String> = [
        "F".repeat(40),
        "10.0.0.2".into(),
        "10.0.0.0/8".into(),
        "de".into(),
        "at".into(),
    ]
    .into();
    sort_nodes_list(&mut nodes, SortOrder::Ascending);
    assert_eq!(&nodes[..4], ["at", "de", "10.0.0.0/8", "10.0.0.2"]);
    let mut duplicate: Vec<_> = ["a", "A", "a", "b", "A"].map(str::to_string).into();
    delete_duplicates_from_list(&mut duplicate);
    assert_eq!(duplicate, ["a", "A", "b"]);
    let mut adjacent: Vec<_> = ["a", "a", "b", "a"].map(str::to_string).into();
    delete_duplicates_from_sorted_array(&mut adjacent);
    assert_eq!(adjacent, ["a", "b", "a"]);
}

#[test]
fn paths_lock_atomic_replacement_and_private_permissions() -> Result<(), Box<dyn std::error::Error>>
{
    assert_eq!(
        profile_from_args(["x", "--profile=One", "--profile=Two"])?,
        "Two"
    );
    assert_eq!(profile_from_args(Vec::<String>::new())?, "User");
    for bad in [
        "",
        "../escape",
        "/absolute",
        "..",
        "a\\b",
        "a:",
        "bad\nname",
    ] {
        assert!(
            profile_from_args([format!("--profile={bad}")]).is_err(),
            "{bad}"
        );
    }
    let dir = std::env::temp_dir().join(format!(
        "tcp-foundation-paths-{:016x}",
        rand::random::<u64>()
    ));
    fs::create_dir(&dir)?;
    let user_root = dir.join("config");
    let exe = dir.join("torcp");
    let paths = Paths::for_profile(&exe, "User", &user_root)?;
    assert!(paths.portable);
    assert_eq!(paths.user_dir, dir.join("Data/User"));
    // An installed copy keeps new profiles out of its folder.
    fs::write(dir.join("uninstall.exe"), "")?;
    assert!(Paths::for_profile(&exe, "User", &user_root)?.portable);
    assert!(!Paths::for_profile(&exe, "Work", &user_root)?.portable);
    fs::create_dir_all(user_root.join("User"))?;
    let user_paths = Paths::for_profile(&exe, "User", &user_root)?;
    assert!(!user_paths.portable);
    user_paths.create_directories()?;
    assert_eq!(
        user_paths.consensus_file,
        user_root.join("User/tor/cached-microdesc-consensus")
    );
    assert_eq!(paths.get_real_dir("%pROGramDir%\\Tor\\"), dir.join("Tor"));
    assert_eq!(paths.get_real_dir("%USERDIR%/logs"), paths.logs_dir);
    let first = paths.lock_profile()?;
    assert!(matches!(
        paths.lock_profile(),
        Err(PathError::ProfileLocked)
    ));
    drop(first);
    let second = paths.lock_profile()?;
    drop(second);
    let path = dir.join("atomic");
    atomic_write_private(&path, b"first")?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(fs::metadata(&path)?.permissions().mode() & 0o777, 0o600);
        fs::set_permissions(&path, fs::Permissions::from_mode(0o640))?;
    }
    atomic_write(&path, b"second")?;
    assert_eq!(fs::read(&path)?, b"second");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(fs::metadata(&path)?.permissions().mode() & 0o777, 0o640);
    }
    std::thread::scope(|scope| {
        for byte in 0..8 {
            let path = &path;
            scope.spawn(move || {
                let data = vec![byte; 10000];
                assert!(atomic_write(path, &data).is_ok());
            });
        }
    });
    let data = fs::read(&path)?;
    assert_eq!(data.len(), 10000);
    assert!(data.iter().all(|b| *b == data[0]));
    assert!(atomic_write(&dir.join("missing/target"), b"x").is_err());
    assert!(atomic_write(&dir, b"x").is_err());
    fs::create_dir_all(dir.join("Tor"))?;
    let tor_name = if cfg!(windows) { "tor.exe" } else { "tor" };
    fs::write(dir.join("Tor").join(tor_name), b"fake tor")?;
    assert_eq!(paths.find_tor(), Some(dir.join("Tor").join(tor_name)));
    assert!(is_directory_writable(&dir));
    assert!(!is_directory_writable(&dir.join("does-not-exist")));
    fs::remove_dir_all(dir)?;
    Ok(())
}

#[test]
fn delete_old_files_honours_age_and_extension() {
    use std::fs;
    let dir = std::env::temp_dir().join(format!("tcp-logs-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(7200);
    for name in ["old.log", "new.log", "old.txt"] {
        fs::write(dir.join(name), b"x").unwrap();
    }
    for name in ["old.log", "old.txt"] {
        fs::File::options().write(true).open(dir.join(name)).unwrap().set_modified(old).unwrap();
    }
    let hour = std::time::Duration::from_secs(3600);
    assert_eq!(tcp_core::paths::delete_old_files(&dir, "log", hour), 1);
    assert!(dir.join("new.log").exists() && dir.join("old.txt").exists());
    assert_eq!(tcp_core::paths::delete_old_files(&dir, "log", std::time::Duration::ZERO), 1);
    assert!(!dir.join("new.log").exists());
    fs::remove_dir_all(&dir).unwrap();
}
