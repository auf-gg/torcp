use super::*;
use crate::settings::*;
use crate::torrc::ConfigFile;

fn env() -> ApplyEnv {
    ApplyEnv { tor_version: Some("0.4.8.18".into()), ..ApplyEnv::default() }
}

fn apply(settings: &Settings, torrc_text: &str) -> (String, ApplyOutcome) {
    let mut torrc = ConfigFile::from_text(torrc_text);
    let outcome = apply_settings(settings, &mut torrc, &env()).expect("apply");
    (torrc.to_text(), outcome)
}

fn lines(text: &str) -> Vec<&str> {
    text.lines().filter(|l| !l.trim().is_empty()).collect()
}

#[test]
fn defaults_produce_client_torrc_and_keep_user_lines() {
    let settings = Settings::default();
    let (text, outcome) = apply(&settings, "# my comment\nSomeUserOption 1\nSOCKSPort 1234\n");
    let l = lines(&text);
    assert!(l.contains(&"# my comment"));
    assert!(l.contains(&"SomeUserOption 1"));
    assert!(l.contains(&"SOCKSPort 127.0.0.1:9050"), "{text}");
    assert!(l.contains(&"ControlPort 127.0.0.1:9051"));
    assert!(l.contains(&"CookieAuthentication 1"));
    assert!(l.contains(&"Log notice stdout"));
    // Values equal to tor's defaults are not written (Delphi SetTorConfig semantics).
    assert!(!l.iter().any(|x| x.starts_with("ConfluxEnabled") || x.starts_with("UseBridges")));
    assert!(l.iter().any(|x| x.starts_with("ExitNodes {at},{ch}")));
    assert!(!l.iter().any(|x| x.starts_with("ORPort")));
    assert!(!outcome.reload_required);
}

#[test]
fn apply_is_idempotent() {
    let settings = Settings::default();
    let (first, _) = apply(&settings, "");
    let (second, _) = apply(&settings, &first);
    assert_eq!(first, second);
}

#[test]
fn similar_ports_block_apply() {
    let mut settings = Settings::default();
    settings.network.socks_port = settings.main.control_port;
    let mut torrc = ConfigFile::default();
    match apply_settings(&settings, &mut torrc, &env()) {
        Err(ApplyError::Invalid(issues)) => {
            assert!(issues.iter().any(|i| i.message_id == "similar_ports"))
        }
        other => panic!("expected invalid, got {other:?}"),
    }
}

#[test]
fn proxy_and_reachable_addresses() {
    let mut settings = Settings::default();
    settings.network.use_proxy = true;
    settings.network.proxy_type = ProxyType::Socks5;
    settings.network.proxy_address = "proxy.example.org".into();
    settings.network.proxy_port = 1081;
    settings.network.proxy_user = "u".into();
    settings.network.proxy_password = "p".into();
    settings.network.use_reachable_addresses = true;
    settings.network.reachable_addresses = "443, 80 , 9000-9001,80".into();
    let (text, _) = apply(&settings, "");
    let l = lines(&text);
    assert!(l.contains(&"Socks5Proxy proxy.example.org:1081"), "{text}");
    assert!(l.contains(&"Socks5ProxyUsername u"));
    assert!(l.contains(&"Socks5ProxyPassword p"));
    assert!(l.contains(&"ReachableAddresses *:80,*:443,*:9000-9001"), "{text}");
}

#[test]
fn builtin_bridges_with_limit_and_transport_warning() {
    let mut settings = Settings::default();
    settings.network.use_bridges = true;
    settings.network.bridges_type = BridgesType::Builtin;
    settings.network.bridges_list = "obfs4".into();
    settings.network.bridges_limit = 3;
    // Keep bridges whose transport program is missing (exclusion is tested below).
    settings.network.exclude_unsuitable_bridges = false;
    let (text, outcome) = apply(&settings, "");
    let bridges: Vec<_> = lines(&text).into_iter().filter(|l| l.starts_with("Bridge ")).collect();
    assert_eq!(bridges.len(), 3, "{text}");
    assert!(bridges.iter().all(|b| b.starts_with("Bridge obfs4 ")));
    assert!(lines(&text).contains(&"UseBridges 1"));
    // With bridges, EntryNodes must not be restricted by countries.
    assert!(!lines(&text).iter().any(|l| l.starts_with("EntryNodes")));
    // No handler binary in the test environment → warning, not a broken line.
    assert!(outcome.warnings.iter().any(|w| w.message_id == "transport_handler_missing"));
    assert!(!text.contains("ClientTransportPlugin"));
}

#[test]
fn hidden_service_block_and_exit_relay() {
    let mut settings = Settings::default();
    settings.hidden_services.push(HiddenServiceSettings {
        name: "web".into(),
        ports: vec![HiddenServicePort { address: "127.0.0.1".into(), real_port: 8080, virtual_port: 80 }],
        ..HiddenServiceSettings::default()
    });
    settings.server.server_mode = ServerMode::Exit;
    settings.server.exit_policy_type = ExitPolicyType::Custom;
    let paths = crate::paths::Paths::from_dirs(
        std::path::Path::new("/opt/tcp/tcp"),
        std::path::Path::new("/home/u/.config/tcp/User"),
        "User",
    )
    .expect("paths");
    let mut torrc = ConfigFile::default();
    let env = ApplyEnv { paths: Some(paths), ..env() };
    apply_settings(&settings, &mut torrc, &env).expect("apply");
    let text = torrc.to_text();
    let l = lines(&text);
    let dir = l.iter().position(|x| x.starts_with("HiddenServiceDir ")).expect("dir");
    assert!(l[dir].ends_with("web"), "{text}");
    assert_eq!(l[dir + 1], "HiddenServiceVersion 3");
    assert_eq!(l[dir + 2], "HiddenServicePort 80 127.0.0.1:8080");
    assert!(l.contains(&"ExitRelay 1"), "{text}");
    assert!(l.contains(&"ORPort 9001 IPv4Only"));
    assert!(l.contains(&"ExitPolicy accept *:80,accept *:443,reject *:*"));
    // Relays get no client padding options.
    assert!(!l.iter().any(|x| x.starts_with("ConnectionPadding")));
}

#[test]
fn password_auth_hashes_once() {
    let mut settings = Settings::default();
    settings.main.auth_method = AuthMethod::Password;
    settings.main.control_password = "secret".into();
    let (text, outcome) = apply(&settings, "");
    assert!(outcome.hashed_control_password.starts_with("16:"));
    assert!(text.contains(&format!("HashedControlPassword {}", outcome.hashed_control_password)));
    assert!(!text.contains("CookieAuthentication"));
    settings.main.hashed_control_password = outcome.hashed_control_password.clone();
    let (_, again) = apply(&settings, &text);
    assert_eq!(again.hashed_control_password, outcome.hashed_control_password);
}

#[test]
fn ports_list_normalisation() {
    assert_eq!(parse_ports_list("443,80, 1-0,x, 22-21,80"), vec!["21-22", "80", "443"]);
}

#[test]
fn bridges_without_working_transport_refuse_to_apply() {
    let mut settings = Settings::default();
    settings.network.use_bridges = true;
    settings.network.bridges_type = BridgesType::Builtin;
    settings.network.bridges_list = "obfs4".into();
    let mut torrc = ConfigFile::default();
    match apply_settings(&settings, &mut torrc, &env()) {
        Err(ApplyError::Invalid(issues)) => {
            assert!(issues.iter().any(|i| i.message_id == "no_bridges" && i.blocking))
        }
        other => panic!("expected no_bridges, got {other:?}"),
    }
}
