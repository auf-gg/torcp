//! ResetOptions/GetSettings default/range and atomic persistence regression tests.
use std::error::Error;
use tcp_core::settings::{BuiltinDefaults, Settings};

#[test]
fn defaults_round_trip_and_replace() -> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("settings.toml");
    let defaults = Settings::default();
    defaults.save(&path)?;
    let (loaded, warnings) = Settings::load(&path)?;
    assert_eq!(loaded, defaults);
    assert!(warnings.is_empty(), "{warnings:?}");
    let mut changed = defaults;
    changed.main.connect_on_startup = true;
    changed.server_transport_options.clear();
    changed
        .templates
        .insert("123".into(), "Example;1;{de};;".into());
    changed.save(&path)?;
    assert_eq!(Settings::load(&path)?.0, changed);
    assert_eq!(std::fs::read_dir(dir.path())?.count(), 1);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&path)?.permissions().mode() & 0o777,
            0o600
        );
    }
    Ok(())
}

#[test]
fn builtin_defaults_keep_raw_data() -> Result<(), Box<dyn Error>> {
    let defaults: BuiltinDefaults = toml::from_str(BuiltinDefaults::TOML)?;
    assert_eq!(&defaults, BuiltinDefaults::get());
    assert_eq!(defaults.bridges["obfs4"].len(), 12);
    assert_eq!(defaults.bridges["snowflake"].len(), 2);
    assert_eq!(defaults.fallback_dirs.len(), 30);
    assert_eq!(defaults.transports.len(), 5);
    assert!(defaults.bridges["obfs4"][0].contains("cert="));
    assert_eq!(Settings::default().network.exit_chain_port, 9070);
    assert_eq!(Settings::default().network.socks_port, 9050);
    assert_eq!(Settings::default().network.http_tunnel_port, 9080);
    assert_eq!(Settings::default().network.bridges_list, "obfs4");
    assert_eq!(
        Settings::default().user_overrides.download_url,
        "https://www.torproject.org/download/tor/"
    );
    Ok(())
}

#[test]
fn tolerant_loading_keeps_valid_neighbors() -> Result<(), Box<dyn Error>> {
    let (settings, warnings) = Settings::from_toml(
        r#"
future_key = "ignored"
[main]
connect_on_startup = true
control_port = 99999
auth_method = "not-an-enum"
strict_nodes = "true"
future_option = [1, 2]
[network]
socks_port = -1
exit_chain_port = 65535
[log]
lines_limit = 0
[future_section]
anything = false
"#,
    )?;
    let defaults = Settings::default();
    assert!(settings.main.connect_on_startup);
    assert_eq!(settings.main.control_port, defaults.main.control_port);
    assert_eq!(settings.main.auth_method, defaults.main.auth_method);
    assert_eq!(settings.main.strict_nodes, defaults.main.strict_nodes);
    assert_eq!(settings.network.socks_port, defaults.network.socks_port);
    assert_eq!(settings.network.exit_chain_port, 65535);
    assert_eq!(settings.log.lines_limit, defaults.log.lines_limit);
    assert_eq!(settings.server, defaults.server);
    assert_eq!(warnings.len(), 5);
    assert_eq!(Settings::from_toml("")?.0, defaults);
    assert!(Settings::from_toml("[main\n").is_err());
    let dir = tempfile::tempdir()?;
    assert_eq!(Settings::load(dir.path().join("missing.toml"))?.0, defaults);
    assert!(Settings::load(dir.path()).is_err());
    Ok(())
}

#[test]
fn circuit_refresh_accepts_only_the_delphi_menu_intervals() -> Result<(), Box<dyn Error>> {
    for interval in [0, 500, 1000, 4000] {
        let (settings, warnings) =
            Settings::from_toml(&format!("[circuits]\nupdate_interval = {interval}"))?;
        assert_eq!(settings.circuits.update_interval, interval);
        assert!(warnings.is_empty());
    }
    let (settings, warnings) = Settings::from_toml("[circuits]\nupdate_interval = 501")?;
    assert_eq!(settings.circuits.update_interval, 1000);
    assert_eq!(warnings.len(), 1);
    Ok(())
}

#[test]
fn each_declared_range_and_enum_is_enforced() -> Result<(), Box<dyn Error>> {
    let defaults = Settings::default();
    for spec in Settings::field_specs() {
        let mut bad = toml::Value::try_from(&defaults)?;
        let mut field = &mut bad;
        for part in spec.path.split('.') {
            field = field
                .get_mut(part)
                .ok_or("field spec has no matching setting")?;
        }
        *field = if spec.choices.is_empty() {
            toml::Value::Integer(spec.min - 1)
        } else {
            toml::Value::String("not-a-choice".into())
        };
        let (loaded, warnings) = Settings::from_toml(&toml::to_string(&bad)?)?;
        assert_eq!(loaded, defaults, "{}", spec.path);
        assert_eq!(warnings.len(), 1, "{}: {warnings:?}", spec.path);
        assert_eq!(warnings[0].path, spec.path);
    }
    Ok(())
}

#[test]
fn typed_collections_recover_per_field_and_retain_only_one_active_proxy()
-> Result<(), Box<dyn Error>> {
    let (settings, warnings) = Settings::from_toml(
        r#"
bridges = ["obfs4 raw cert=untouched", 42]
[[exit_proxies]]
host = "proxy.example"
port = 0
active = true
password = "do-not-log"
[[exit_proxies]]
host = "second.example"
active = true
[[transports]]
names = ["obfs4"]
handler = "lyrebird"
kind = "invalid"
[[hidden_services]]
name = "website"
version = 2
introduction_points = 50
[[hidden_services.ports]]
real_port = 0
virtual_port = 443
"#,
    )?;
    assert_eq!(settings.bridges[0], "obfs4 raw cert=untouched");
    assert_eq!(settings.bridges[1], "");
    assert_eq!(settings.exit_proxies[0].port, 1080);
    assert!(settings.exit_proxies[0].active);
    assert!(!settings.exit_proxies[1].active);
    assert_eq!(settings.hidden_services[0].version, 3);
    assert_eq!(settings.hidden_services[0].introduction_points, 3);
    assert_eq!(settings.hidden_services[0].ports[0].real_port, 80);
    assert_eq!(settings.hidden_services[0].ports[0].virtual_port, 443);
    assert!(!format!("{warnings:?}").contains("do-not-log"));
    assert_eq!(warnings.len(), 7);
    let (loaded, warnings) = Settings::from_toml(&toml::to_string(&settings)?)?;
    assert_eq!(loaded, settings);
    assert!(warnings.is_empty());
    Ok(())
}

#[test]
fn failed_save_does_not_truncate_previous_data() -> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("settings.toml");
    Settings::default().save(&path)?;
    let before = std::fs::read(&path)?;
    assert!(Settings::default().save(dir.path()).is_err());
    assert_eq!(std::fs::read(path)?, before);
    Ok(())
}
