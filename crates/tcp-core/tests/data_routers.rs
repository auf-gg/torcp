use std::{collections::HashSet, error::Error, io::Cursor, net::IpAddr};

use tcp_core::{
    consensus::parse_consensus,
    geoip::GeoIpDb,
    model::{
        GeoIpInfo, NodeType, NodeTypes as N, Ping, PortState, RouterFlags as F, RouterParams as P,
        country_id,
    },
    routers::*,
};

type Result<T = ()> = std::result::Result<T, Box<dyn Error>>;

fn database() -> Result<RouterDb> {
    let mut db = RouterDb::default();
    db.apply_consensus(
        parse_consensus(Cursor::new(include_str!("fixtures/data_consensus")))?,
        &HashSet::new(),
    );
    let mut geo = GeoIpDb::default();
    geo.load_ipv4(Cursor::new(include_str!("fixtures/data_geoip")))?;
    geo.load_ipv6(Cursor::new(include_str!("fixtures/data_geoip6")))?;
    db.refresh_geoip(&geo);
    Ok(db)
}

fn fingerprints(db: &RouterDb, filter: &RelayFilter) -> Vec<String> {
    db.filtered(filter)
        .iter()
        .map(|(id, _)| (*id).clone())
        .collect()
}

#[test]
fn type_filters_are_and_not_or_and_reverse_each_predicate() -> Result {
    let db = database()?;
    for (flags, reverse, expected) in [
        (F::empty(), false, vec![0, 1, 2]),
        (F::GUARD | F::EXIT, false, vec![0]),
        (F::GUARD | F::EXIT, true, vec![2]),
        (F::EXIT, false, vec![0, 1]),
        (F::AUTHORITY, false, vec![2]),
    ] {
        let filter = RelayFilter {
            types: TypeConditions {
                flags,
                reverse,
                ..Default::default()
            },
            ..Default::default()
        };
        assert_eq!(
            fingerprints(&db, &filter),
            expected
                .iter()
                .map(|i| format!("{i:X}").repeat(40))
                .collect::<Vec<_>>()
        );
    }
    let filter = RelayFilter {
        types: TypeConditions {
            recommended: true,
            ..Default::default()
        },
        ..Default::default()
    };
    assert_eq!(
        fingerprints(&db, &filter),
        vec!["0".repeat(40), "2".repeat(40)]
    );
    Ok(())
}

#[test]
fn queries_cover_all_fields_wildcards_classes_and_invalid_syntax() -> Result {
    let mut db = database()?;
    db.network_cache
        .get_mut(&"10.0.0.1".parse::<IpAddr>()?)
        .ok_or("missing IP")?
        .ping = Ping::Ms(40);
    db.network_cache
        .get_mut(&"10.0.1.1".parse::<IpAddr>()?)
        .ok_or("missing IP")?
        .ping = Ping::Dead;
    for (kind, text, expected) in [
        (QueryType::Nickname, "alp", vec![0]),
        (QueryType::Nickname, "[ab]*", vec![0, 1]),
        (QueryType::Nickname, "[!ab]*", vec![2]),
        (QueryType::Nickname, "?eta", vec![1]),
        (QueryType::Hash, "1111", vec![1]),
        (QueryType::Ipv4, "10.0.*", vec![0, 1]),
        (QueryType::Ipv6, "[2001:db8::1]", vec![0]),
        (QueryType::Ipv6, "-", vec![1, 2]),
        (QueryType::Ipv4Port, "80,442-444", vec![1, 2]),
        (QueryType::Ipv6Port, "9002", vec![0]),
        (QueryType::Version, "0.4.8", vec![0]),
        (QueryType::Ping, "50", vec![0]),
        (QueryType::Ping, "∞", vec![1]),
        (QueryType::Ping, "-", vec![2]),
        (QueryType::Ping, "-1", vec![]),
        (QueryType::Transport, "-", vec![]),
    ] {
        let filter = RelayFilter {
            query: UserQuery::parse(kind, text)?,
            ..Default::default()
        };
        assert_eq!(
            fingerprints(&db, &filter),
            expected
                .iter()
                .map(|i| format!("{i:X}").repeat(40))
                .collect::<Vec<_>>(),
            "{kind:?} {text}"
        );
    }
    for (kind, text) in [
        (QueryType::Nickname, "[abc"),
        (QueryType::Nickname, "[z-a]"),
        (QueryType::Ipv4Port, "65536"),
        (QueryType::Ipv4Port, "80-1"),
        (QueryType::Ipv4Port, "0"),
        (QueryType::Ping, "65536"),
        (QueryType::Ping, "unknown"),
    ] {
        assert!(UserQuery::parse(kind, text).is_err(), "{text}");
    }
    let registered = std::collections::BTreeSet::from(["obfs4".to_owned()]);
    assert!(
        UserQuery::parse(QueryType::Transport, "snow*")?
            .ok_or("query missing")?
            .with_transports(&registered)
            .is_err()
    );
    assert!(
        UserQuery::parse(QueryType::Transport, "obfs*")?
            .ok_or("query missing")?
            .with_transports(&registered)
            .is_ok()
    );
    Ok(())
}

#[test]
fn country_filter_state_totals_and_alive_reset() -> Result {
    let mut db = database()?;
    let de = country_id("de").ok_or("missing de")?;
    db.toggle_country(de, NodeType::Entry);
    assert_eq!(db.calculate_filter_nodes().entry, 1);
    let filter = RelayFilter {
        country: CountrySelection::Filter,
        ..Default::default()
    };
    assert_eq!(fingerprints(&db, &filter), vec!["0".repeat(40)]);
    db.toggle_country(de, NodeType::Exclude);
    assert!(!db.country_filter.contains_key(&de));
    assert_eq!(db.calculate_filter_nodes().exclude, 1);
    db.toggle_country(de, NodeType::Exit);
    assert!(!db.nodes.contains_key(&NodeEntry::Country(de)));
    assert_eq!(db.calculate_filter_nodes().exit, 1);
    let ip: IpAddr = "10.0.0.1".parse()?;
    db.network_cache.get_mut(&ip).ok_or("missing IP")?.ping = Ping::Ms(51);
    db.set_port_state(ip, 9001, PortState::Alive);
    let totals = db.country_totals(false);
    assert_eq!(totals[&de].relays, 1);
    assert_eq!(totals[&de].guards, 1);
    assert_eq!(totals[&de].average_ping(), Some(51));
    assert_eq!(totals[&de].alive, 1);
    assert!(db.routers[&"0".repeat(40)].params.contains(P::ALIVE));
    db.set_port_state(ip, 9001, PortState::Dead);
    db.country_totals(false);
    assert!(!db.routers[&"0".repeat(40)].params.contains(P::ALIVE));
    let all = db.filter_countries(&totals, &CountryFilterOptions::default(), |cc| {
        format!("{cc}")
    })?;
    assert_eq!(all.len(), 252);
    let matched = db.filter_countries(
        &totals,
        &CountryFilterOptions {
            hide_unused: true,
            already_started: true,
            query: "{dE}".into(),
        },
        |_| "Germany".into(),
    )?;
    assert_eq!(matched, vec![de]);
    Ok(())
}

#[test]
fn node_matching_add_remove_convert_and_counts() -> Result {
    let mut db = database()?;
    let id = "0".repeat(40);
    let entries = [
        (id.clone(), NodeType::Entry),
        ("10.0.0.1".into(), NodeType::Middle),
        ("10.0.0.100/24".into(), NodeType::Exit),
        ("{DE}".into(), NodeType::Entry),
    ];
    for (text, kind) in entries {
        db.add_node(text.parse()?, kind, ConversionOptions::default(), false);
    }
    let alpha = &db.routers[&id];
    for kind in [NodeType::Entry, NodeType::Middle, NodeType::Exit] {
        assert!(db.router_in_nodes_list(&id, alpha, kind, false));
    }
    assert_eq!(db.calculate_total_nodes().entry, 2);
    assert_eq!(
        "10.0.0.100/24".parse::<NodeEntry>()?.to_string(),
        "10.0.0.0/24"
    );
    assert!(db.router_in_nodes_list(&id, &db.routers[&id], NodeType::Entry, true));
    db.remove_nodes(
        &["{de}".parse()?],
        NodeType::Entry,
        ConversionOptions {
            enabled: true,
            country: true,
            ..Default::default()
        },
    );
    assert!(!db.router_in_nodes_list(&id, &db.routers[&id], NodeType::Entry, false));
    db.add_node(
        id.parse()?,
        NodeType::Exclude,
        ConversionOptions::default(),
        false,
    );
    assert_eq!(db.nodes[&id.parse()?], N::EXCLUDE);
    db.add_node(
        id.parse()?,
        NodeType::Middle,
        ConversionOptions::default(),
        false,
    );
    assert_eq!(db.nodes[&id.parse()?], N::MIDDLE);
    let mut converted = database()?;
    converted.add_node(
        "10.0.0.0/16".parse()?,
        NodeType::Exit,
        ConversionOptions {
            enabled: true,
            cidr: true,
            ..Default::default()
        },
        true,
    );
    assert_eq!(converted.nodes.len(), 1); // BadExit Beta is not added.
    assert!(converted.nodes.contains_key(&NodeEntry::Hash(id)));
    for invalid in ["invalid", "::1", "256.0.0.1", "10.0.0.1/33", "{ZZ}"] {
        assert!(invalid.parse::<NodeEntry>().is_err());
    }
    converted.toggle_router(
        &"2".repeat(40),
        NodeType::Entry,
        ConversionOptions::default(),
    );
    assert!(
        !converted
            .nodes
            .contains_key(&NodeEntry::Hash("2".repeat(40)))
    );
    Ok(())
}

#[test]
fn cleanup_absent_and_incorrect_with_conversion() -> Result {
    let mut db = database()?;
    for text in ["10.0.1.1", "10.0.0.0/16", "{de}"] {
        db.add_node(
            text.parse()?,
            NodeType::Entry,
            ConversionOptions::default(),
            false,
        );
        db.add_node(
            text.parse()?,
            NodeType::Exit,
            ConversionOptions::default(),
            false,
        );
    }
    db.clear_incorrect(ConversionOptions {
        enabled: true,
        ipv4: true,
        cidr: true,
        country: true,
        ..Default::default()
    });
    assert_eq!(db.nodes.len(), 1);
    assert_eq!(
        db.nodes[&NodeEntry::Hash("0".repeat(40))],
        N::ENTRY | N::EXIT
    );
    let absent = "F".repeat(40).parse::<NodeEntry>()?;
    db.add_node(
        absent.clone(),
        NodeType::Exclude,
        ConversionOptions::default(),
        false,
    );
    db.add_node(
        "192.0.2.1".parse()?,
        NodeType::Middle,
        ConversionOptions::default(),
        false,
    );
    db.clear_absent(true, false);
    assert_eq!(db.nodes.len(), 2);
    assert_eq!(db.nodes[&absent], N::EXCLUDE);
    db.clear_absent(false, false);
    assert_eq!(db.nodes.len(), 1);
    Ok(())
}

#[test]
fn incorrect_cleanup_normalizes_nested_ranges_and_redundant_country_excludes() -> Result {
    let mut db = database()?;
    for text in ["10.0.0.0/16", "10.0.0.0/24"] {
        db.add_node(
            text.parse()?,
            NodeType::Middle,
            ConversionOptions::default(),
            false,
        );
    }
    db.add_node(
        "10.0.1.0/24".parse()?,
        NodeType::Exclude,
        ConversionOptions::default(),
        false,
    );
    db.clear_incorrect(ConversionOptions::default());
    assert_eq!(db.nodes.len(), 1);
    assert_eq!(db.nodes[&"10.0.1.0/24".parse()?], N::EXCLUDE);
    db.nodes.clear();
    db.add_node(
        "{de}".parse()?,
        NodeType::Exclude,
        ConversionOptions::default(),
        false,
    );
    db.add_node(
        "0".repeat(40).parse()?,
        NodeType::Exclude,
        ConversionOptions::default(),
        false,
    );
    db.clear_incorrect(ConversionOptions::default());
    assert_eq!(db.nodes.len(), 1);
    assert!(db.nodes.contains_key(&"{de}".parse()?));
    Ok(())
}

#[test]
fn auto_select_priority_uniqueness_node_roles_and_reachable_ports() -> Result {
    for (by_role, expected_exit) in [(false, 0), (true, 1)] {
        let mut db = database()?;
        let options = AutoSelectOptions {
            min_bandwidth: 0,
            ping_only: false,
            priority: SelectionPriority::Weight,
            unique: UniqueBy::Ipv4,
            unique_by_node_type: by_role,
            entry_count: 1,
            exit_count: 1,
            middle_count: 1,
            fallback_dir_count: 1,
            ..Default::default()
        };
        let result = db.auto_select(&options);
        assert_eq!(result.entry, vec!["0".repeat(40)]);
        assert_eq!(result.exit.len(), expected_exit);
        assert_eq!(result.middle, vec!["1".repeat(40)]);
        assert_eq!(result.fallback_dirs, vec!["2".repeat(40)]);
        assert!(!db.nodes.values().any(|t| t.contains(N::FALLBACK_DIR)));
    }
    let mut db = database()?;
    let options = AutoSelectOptions {
        min_bandwidth: 0,
        ping_only: false,
        priority: SelectionPriority::Weight,
        enabled: N::ENTRY | N::FALLBACK_DIR,
        reachable_ports: HashSet::from([443]),
        ..Default::default()
    };
    let result = db.auto_select(&options);
    assert!(result.entry.is_empty());
    assert_eq!(result.fallback_dirs, vec!["1".repeat(40)]);
    Ok(())
}

#[test]
fn auto_select_ping_balanced_alive_country_and_conflux_restrictions() -> Result {
    let mut db = database()?;
    for (address, ms) in [("10.0.0.1", 50), ("10.0.1.1", 100), ("10.1.0.1", 20)] {
        db.network_cache
            .get_mut(&address.parse::<IpAddr>()?)
            .ok_or("missing IP")?
            .ping = Ping::Ms(ms);
    }
    let de = country_id("de").ok_or("missing de")?;
    db.country_filter.insert(de, ROLES);
    let options = AutoSelectOptions {
        min_bandwidth: 0,
        unique: UniqueBy::None,
        enabled: ROLES,
        unique_by_node_type: true,
        priority: SelectionPriority::Balanced,
        conflux_enabled: true,
        conflux_only: true,
        ..Default::default()
    };
    let result = db.auto_select(&options);
    assert_eq!(result.entry, vec!["0".repeat(40)]);
    assert_eq!(result.exit, vec!["0".repeat(40)]);
    assert!(result.middle.is_empty()); // Alpha is HSDir; other countries disabled.
    db.set_port_state("10.0.1.1".parse()?, 443, PortState::Alive);
    let result = db.auto_select(&options);
    assert!(result.entry.is_empty()); // A known alive relay exists; Alpha isn't alive.
    Ok(())
}

#[test]
fn filter_data_defaults_roundtrip_and_type_selector_restore() -> Result {
    let default = RoutersFilterState::default();
    assert_eq!(default.encode(), "15;-1;739;-1;10;0;0;0;");
    assert_eq!(RoutersFilterState::parse(""), default);
    let mut state = RoutersFilterState::parse("15;-1;739;56;10;999;999;4;80,443");
    assert_eq!(state.current_custom, 0);
    assert_eq!(state.previous_custom, 0);
    assert_eq!(state.query_type, QueryType::Ipv4Port);
    state.set_type(4, true, true);
    assert_eq!(state.current_types, 1);
    assert_eq!(state.node_types & (1 | 2 | 8 | 16 | 8192), 0);
    state.set_type(2, true, true);
    assert_eq!(state.current_types, 15);
    assert_eq!(RoutersFilterState::parse(&state.encode()), state);
    let filter = default.to_filter()?;
    assert!(filter.types.flags.contains(F::GUARD | F::EXIT));
    assert!(
        !filter
            .types
            .flags
            .intersects(F::FAST | F::STABLE | F::V2DIR)
    );
    let invalid = RoutersFilterState::parse("15;-1;739;-1;10;0;0;99;discard");
    assert_eq!(invalid.query_type, QueryType::Hash);
    assert!(invalid.query_text.is_empty());
    Ok(())
}

#[test]
fn tor_node_options_use_bridges_favorites_fallback_and_vanguards() -> Result {
    let mut db = database()?;
    let de = country_id("de").ok_or("missing de")?;
    db.country_filter.insert(de, ROLES);
    db.add_node(
        "0".repeat(40).parse()?,
        NodeType::Entry,
        ConversionOptions::default(),
        false,
    );
    let opts = TorNodeOptions {
        mode: FilterMode::Favorites,
        replace_disabled_with_countries: true,
        vanguard_layers: 3,
        ..Default::default()
    };
    let config = db.tor_node_options(&opts);
    assert_eq!(
        config["EntryNodes"].as_deref(),
        Some("0000000000000000000000000000000000000000")
    );
    assert_eq!(config["MiddleNodes"].as_deref(), Some("{de}"));
    assert_eq!(config["HSLayer2Nodes"], config["EntryNodes"]);
    assert!(config["ExcludeExitNodes"].is_none());
    assert!(
        db.tor_node_options(&TorNodeOptions {
            use_bridges: true,
            ..opts
        })["EntryNodes"]
            .is_none()
    );
    let config = db.tor_node_options(&TorNodeOptions {
        mode: FilterMode::Favorites,
        favorites_enabled: N::empty(),
        ..Default::default()
    });
    assert_eq!(
        config["EntryNodes"].as_deref(),
        Some("0000000000000000000000000000000000000000")
    );
    Ok(())
}

#[test]
fn extract_csv_and_dedup_formats() -> Result {
    let mut db = database()?;
    let id = "0".repeat(40);
    let opts = ExtractOptions::default();
    let ids = vec![id.clone(), id.clone(), "1".repeat(40)];
    assert_eq!(
        db.extract(&ids, ExtractFormat::Ipv4Port, &opts, |_| String::new()),
        "9001\n443"
    );
    assert_eq!(
        db.extract(
            &ids,
            ExtractFormat::Ipv4CountryCode,
            &opts,
            |_| String::new()
        ),
        "{de}\n{us}"
    );
    assert_eq!(
        db.extract(&ids, ExtractFormat::Ipv6Socket, &opts, |_| String::new()),
        "[2001:db8::1]:9002"
    );
    assert_eq!(
        db.extract(&ids, ExtractFormat::Ipv4Cidr, &opts, |_| String::new()),
        "10.0.0.0/16"
    );
    let fallback = db
        .fallback_string(&id, &db.routers[&id], false)
        .ok_or("missing fallback")?;
    assert!(fallback.contains("orport=9001"));
    assert!(fallback.contains("ipv6=[2001:db8::1]:9002"));
    db.routers.get_mut(&id).ok_or("missing relay")?.name = "A,\"B".into();
    let csv = db.router_csv_data(&id, &db.routers[&id], &opts, |_| "Country".into());
    assert!(csv.contains("\"A,\"\"B\""));
    assert!(csv.contains(",9001/9002,"));
    assert!(csv.contains(",Relay,Dead,"));
    Ok(())
}

#[test]
fn network_cache_atomic_roundtrip_empty_save_and_bad_load_is_transactional() -> Result {
    let mut db = database()?;
    db.network_cache
        .get_mut(&"10.0.0.1".parse::<IpAddr>()?)
        .ok_or("missing IP")?
        .ping = Ping::Ms(31);
    db.set_port_state("10.0.0.1".parse()?, 9001, PortState::Alive);
    db.set_port_state("2001:db8::1".parse()?, 9002, PortState::Fake);
    let temp = std::env::temp_dir().join(format!(
        "tcp-data-cache-{}-{}.toml",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos()
    ));
    db.save_network_cache(&temp)?;
    let mut restored = RouterDb::default();
    assert!(restored.load_network_cache(&temp)?);
    assert_eq!(restored.network_cache, db.network_cache);
    std::fs::write(&temp, "version = 99\n[addresses]\n")?;
    assert!(restored.load_network_cache(&temp).is_err());
    assert_eq!(restored.network_cache, db.network_cache);
    restored.network_cache.clear();
    restored.save_network_cache(&temp)?;
    db.load_network_cache(&temp)?;
    assert!(db.network_cache.is_empty());
    std::fs::remove_file(&temp)?;
    assert!(!db.load_network_cache(&temp)?);
    // A malformed cache country must not become an out-of-range totals index.
    db.network_cache.insert(
        "1.2.3.4".parse()?,
        GeoIpInfo {
            country: 255,
            ..Default::default()
        },
    );
    assert!(db.save_network_cache(&temp).is_err());
    assert!(!temp.exists());
    Ok(())
}
