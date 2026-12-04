use tcp_core::bridge::*;
use tcp_core::model::{AddressType as A, HostType as H, ListType, NodeDataType as N, TargetType};
use tcp_core::validate::*;

const HASH: &str = "0123456789ABCDEF0123456789ABCDEF01234567";

#[test]
fn numeric_hash_and_character_tables() {
    for (text, expected) in [
        ("0", Some(0)),
        ("  +12 ", Some(12)),
        ("-1", Some(-1)),
        ("$FF", Some(255)),
        ("0xff", Some(255)),
        ("-0x1", Some(-1)),
        ("256", None),
        ("1.0", None),
        ("", None),
        ("9999999999999999999999", None),
    ] {
        assert_eq!(valid_int(text, -1, 255), expected, "{text}");
    }
    for (text, valid) in [
        ("1.5", true),
        ("0", true),
        ("2e2", true),
        ("-1", false),
        ("1,5", false),
        ("NaN", false),
        ("inf", false),
        ("", false),
    ] {
        assert_eq!(valid_float(text, 0.0, 200.0).is_some(), valid, "{text}");
    }
    assert!(valid_hash(HASH));
    for hash in [
        "",
        "123",
        &HASH.to_lowercase(),
        "G123456789ABCDEF0123456789ABCDEF01234567",
    ] {
        assert!(!valid_hash(hash), "{hash}");
    }
    assert!(valid_hash_len("AB09", 4));
    assert!(!valid_hash_len("AB09", 3));
    for (text, allowed, first, valid) in [
        ("", "", false, true),
        ("Ab_2", "_", false, true),
        ("_x", "_", false, true),
        ("2x", "_", false, false),
        ("2x", "", true, true),
        ("a-b", "", true, false),
        ("é", "", true, false),
        ("\u{8}", "", true, true),
    ] {
        assert_eq!(
            check_edit_string(text, allowed, first).is_ok(),
            valid,
            "{text}"
        );
    }
}

#[test]
fn address_socket_node_tables() {
    for (text, cidr, brackets, expected) in [
        ("1.2.3.4", false, false, A::IPv4),
        ("01.2.3.4", false, false, A::None),
        ("1.2.3.256", false, false, A::None),
        ("1.2.3", false, false, A::None),
        ("::", false, false, A::IPv6),
        ("2001:db8::1", false, false, A::IPv6),
        ("::ffff:192.0.2.1", false, false, A::None),
        ("[::1]", false, false, A::None),
        ("[::1]", false, true, A::IPv6),
        ("::1", false, true, A::None),
        ("[::1]/128", true, true, A::IPv6Cidr),
        ("2001:db8::/0", true, false, A::IPv6Cidr),
        ("1.2.3.4/32", true, false, A::IPv4Cidr),
        ("1.2.3.4/33", true, false, A::None),
        ("1.2.3.4/0", false, false, A::None),
        ("::1/129", true, false, A::None),
        ("1.2.3.4/$10", true, false, A::IPv4Cidr),
        ("::1/64/2", true, false, A::None),
        ("1:::2", false, false, A::None),
    ] {
        assert_eq!(valid_address(text, cidr, brackets), expected, "{text}");
    }
    for (text, expected) in [
        ("1.2.3.4:1", A::IPv4),
        ("[::1]:65535", A::IPv6),
        ("::1:80", A::None),
        ("1.2.3.4:0", A::None),
        ("1.2.3.4:65536", A::None),
        ("example.com:80", A::None),
        ("1.2.3.4", A::None),
        ("[::1]:$50", A::IPv6),
    ] {
        assert_eq!(valid_socket(text), expected, "{text}");
    }
    for (text, expected) in [
        (HASH, Some(N::Hash)),
        ("de", Some(N::Code)),
        ("{DE}", Some(N::Code)),
        ("??", Some(N::Code)),
        ("{xx}", None),
        ("1.2.3.4", Some(N::IPv4)),
        ("1.2.3.4/24", Some(N::IPv4Cidr)),
        ("[::1]", None),
        ("", None),
        ("a", None),
    ] {
        assert_eq!(valid_node(text), expected, "{text}");
    }
    assert_eq!(classify_node("not-an-ip"), Some(N::IPv4));
    assert_eq!(classify_node("xx"), Some(N::Code));
}

#[test]
fn host_options_and_label_boundaries() {
    let default = HostOptions::default();
    for (host, expected) in [
        ("example.com", Some(H::Domain)),
        ("EXAMPLE.COM", None),
        ("a.bb.cc", Some(H::Domain)),
        ("a.b", None),
        ("localhost", None),
        ("-ab.cd", None),
        ("ab-.cd", None),
        ("ab.cd.", None),
        ("ab.onion", None),
        ("ab.exit", None),
        (".example.com", None),
        ("1.2.3.4", Some(H::IPv4)),
        ("::1", Some(H::IPv6)),
        ("[::1]", None),
        ("a..bb.cc", Some(H::Domain)),
    ] {
        assert_eq!(valid_host(host, default), expected, "{host}");
    }
    assert!(valid_host(&format!("{}.com", "a".repeat(63)), default).is_some());
    assert!(valid_host(&format!("{}.com", "a".repeat(64)), default).is_none());
    assert!(
        valid_host(
            &format!(
                "{}.{}.{}.{}.com",
                "a".repeat(63),
                "a".repeat(63),
                "a".repeat(63),
                "a".repeat(63)
            ),
            default
        )
        .is_none()
    );
    let root = HostOptions {
        allow_root_domain: true,
        ..default
    };
    assert_eq!(valid_host(".", root), Some(H::Root));
    assert_eq!(valid_host(".example.com", root), Some(H::Root));
    assert_eq!(
        valid_host(
            "1.2.3.4",
            HostOptions {
                allow_ip: false,
                ..default
            }
        ),
        None
    );
    assert_eq!(
        valid_host(
            "ab.onion",
            HostOptions {
                deny_special_domains: false,
                ..default
            }
        ),
        Some(H::Domain)
    );
    assert_eq!(
        valid_host(
            "[::1]",
            HostOptions {
                require_brackets: true,
                ..default
            }
        ),
        Some(H::IPv6)
    );
}

#[test]
fn bridges_round_trip_and_delphi_extension_rules() -> Result<(), Box<dyn std::error::Error>> {
    for line in [
        "1.2.3.4:443".to_string(),
        format!("1.2.3.4:443 {HASH}"),
        format!("obfs4 [2001:db8::1]:443 {HASH} cert=abc iat-mode=0"),
        "webtunnel 192.0.2.1:443 url=https://example.com/xyz ver=0.0.1".into(),
        "snowflake 192.0.2.3:1 url=https://example.com/ front=example.com".into(),
        "obfs4 1.2.3.4:1".into(),
        // Delphi validates only the first parameter; opaque transport extensions are retained.
        "obfs4 1.2.3.4:1 cert=x arbitrary".into(),
    ] {
        assert!(valid_bridge(&line), "{line}");
        let parsed = parse_bridge(&line)?;
        assert_eq!(parsed.to_string(), line);
        assert_eq!(parsed, parse_bridge(&parsed.to_string())?);
    }
    for line in [
        "",
        "obfs4",
        "1bad 1.2.3.4:80",
        "obfs4  1.2.3.4:80",
        "obfs4 1.2.3.4:80 bad",
        "1.2.3.4:80 bad",
        "obfs4 [::1]:0 x=y",
        "obfs4 1.2.3.4:1 a=b|c",
    ] {
        assert!(!valid_bridge(line), "{line}");
        assert!(parse_bridge(line).is_err());
    }
    assert!(valid_bridge_with_registry("custom 1.2.3.4:80", &["custom"]));
    assert!(!valid_bridge_with_registry("custom 1.2.3.4:80", &["obfs4"]));
    for (text, expected) in [
        ("a=b", true),
        ("a=b=c", true),
        ("=b", false),
        ("a=", false),
        ("ab", false),
        ("a=b=", false),
    ] {
        assert_eq!(valid_key_value(text), expected);
    }
    assert!(valid_transport("_custom2"));
    assert!(!valid_transport("2custom"));
    assert!(!valid_transport("with-dash"));
    Ok(())
}

#[test]
fn fallback_and_policy_tables() -> Result<(), Box<dyn std::error::Error>> {
    for line in [
        format!("1.2.3.4 orport=443 id={HASH}"),
        format!("id={HASH} 1.2.3.4:80 ipv6=[::1]:9001 weight=0.5 orport=443"),
    ] {
        let fallback = parse_fallback_dir(&line)?;
        assert_eq!(parse_fallback_dir(&fallback.to_string())?, fallback);
        assert!(valid_fallback_dir(&line));
    }
    for line in [
        format!("1.2.3.4 id={HASH}"),
        format!("1.2.3.4 orport=0 id={HASH}"),
        format!("1.2.3.4 orport=1 id={HASH} orport=2"),
        format!("1.2.3.4  orport=1 id={HASH}"),
        format!("1.2.3.4 orport=1 id={HASH} unknown=x"),
        format!("1.2.3.4 orport=1 id={HASH} ipv6=1.2.3.4:80"),
        format!("1.2.3.4 orport=1 id={HASH} weight=-1"),
        format!("1.2.3.4 orport=1 id={HASH} weight=1,5"),
    ] {
        assert!(!valid_fallback_dir(&line), "{line}");
    }
    for (line, expected) in [
        ("accept *", true),
        ("accept *:80", true),
        ("reject private:*", true),
        ("reject *4:443-80", true), // Delphi does not require ascending port ranges.
        ("accept6 *6:80-443", true),
        ("reject6 [2001:db8::]/32:*", true),
        ("accept6 1.2.3.4:80", false),
        ("accept6 1.2.3.4/24:80", true), // Original checks raw IPv4, not IPv4 CIDR here.
        ("accept6 *4:80", false),
        ("reject6 private:80", false),
        ("ACCEPT *:80", false),
        ("accept  *:80", false),
        ("accept *:0", false),
        ("reject *:1-2-3", false),
        ("accept ::1:80", false),
        ("accept [::1]:65535", true),
        ("accept 1.2.3.4/33:80", false),
        ("accept *:", false),
    ] {
        assert_eq!(valid_policy(line), expected, "{line}");
    }
    Ok(())
}

#[test]
fn targets_and_list_dispatch() -> Result<(), Box<dyn std::error::Error>> {
    for (line, kind) in [
        ("example.com:443".to_string(), TargetType::Normal),
        ("[::1]:80".into(), TargetType::Normal),
        ("abcdef.onion:80".into(), TargetType::Onion),
        (format!("example.com.${HASH}.exit:443"), TargetType::Exit),
        (format!("example.com.{HASH}.exit:443"), TargetType::Exit),
        ("example.com:opaque".into(), TargetType::Normal),
    ] {
        let target = parse_target(&line)?;
        assert_eq!(target.target_type, kind);
        assert_eq!(target.to_string(), line);
    }
    assert!(parse_target("missing-port").is_err());
    assert!(parse_target("bad.exit:80").is_err());
    for (text, kind, valid) in [
        ("anything", ListType::None, true),
        (".", ListType::Host, true),
        (HASH, ListType::Hash, true),
        ("reject *:*", ListType::Policy, true),
        ("1.2.3.4:80", ListType::Bridge, true),
        ("{de}", ListType::Node, true),
        ("[::1]:80", ListType::Socket, true),
        ("obfs4", ListType::Transport, true),
        ("invalid", ListType::FallbackDir, false),
    ] {
        assert_eq!(valid_data(text, kind, true), valid);
    }
    assert!(valid_data("not-an-ip", ListType::Node, false));
    Ok(())
}

#[test]
fn bridge_lookup_documentation_addresses_and_extract_formatting()
-> Result<(), Box<dyn std::error::Error>> {
    use std::collections::HashMap;
    use tcp_core::model::{BridgeInfo, GeoIpInfo, PortInfo, PortState, RouterInfo};
    let bridge = parse_bridge(&format!(
        "webtunnel 192.0.2.1:443 {HASH} url=https://example.com/"
    ))?;
    let mut bridges = HashMap::new();
    let routers = HashMap::new();
    let mut compatible = HashMap::new();
    let mut geoip = HashMap::new();
    assert_eq!(
        get_bridge_ip(&bridge, &bridges, &routers, &compatible, &geoip),
        None
    );
    geoip.insert(
        bridge.ip.to_string(),
        GeoIpInfo {
            ports: vec![PortInfo {
                port: 443,
                state: PortState::Fake,
            }],
            ..GeoIpInfo::default()
        },
    );
    assert_eq!(
        get_bridge_ip(&bridge, &bridges, &routers, &compatible, &geoip),
        Some(bridge.ip)
    );
    geoip.clear();
    let router = RouterInfo {
        ipv4: Some("8.8.8.8".parse()?),
        ipv4_port: 443,
        ipv6: Some("2001:4860:4860::8888".parse()?),
        ipv6_port: 9001,
        ..RouterInfo::default()
    };
    let info = BridgeInfo {
        router: router.clone(),
        source: "192.0.2.1".into(),
        transport: "webtunnel".into(),
        params: "url=https://example.com/".into(),
        ..BridgeInfo::default()
    };
    bridges.insert(HASH.to_owned(), info.clone());
    assert_eq!(
        get_bridge_ip(&bridge, &bridges, &routers, &compatible, &geoip),
        router.ipv4.map(std::net::IpAddr::V4)
    );
    let mut no_hash = bridge.clone();
    no_hash.hash.clear();
    compatible.insert(bridge.ip.to_string(), HASH.to_owned());
    assert_eq!(
        get_bridge_ip(&no_hash, &bridges, &routers, &compatible, &geoip),
        router.ipv4.map(std::net::IpAddr::V4)
    );
    let output =
        get_bridge_str(HASH, &router, Some(&info), false, false).ok_or("missing bridge")?;
    assert_eq!(
        output,
        format!("webtunnel 8.8.8.8:443 {HASH} url=https://example.com/")
    );
    assert_eq!(
        get_bridge_str(HASH, &router, Some(&info), false, true),
        Some(format!("webtunnel 8.8.8.8:443 {}...", &HASH[..30]))
    );
    assert_eq!(
        get_bridge_str(HASH, &router, None, true, false),
        Some(format!("[2001:4860:4860::8888]:9001 {HASH}"))
    );
    assert!(get_bridge_str(HASH, &router, Some(&info), true, false).is_none());
    assert_eq!(
        get_fallback_str(HASH, &router, true),
        Some(format!("8.8.8.8 orport=443 id={}.. ipv6=..", &HASH[..30]))
    );
    Ok(())
}
