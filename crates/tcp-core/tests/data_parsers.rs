use std::{collections::HashSet, error::Error, io::Cursor, net::IpAddr};

use tcp_core::{
    consensus::{load_tor_cache, parse_consensus, parse_descriptors},
    geoip::{FileId, GeoIpDb},
    model::{
        BridgeKind, DEFAULT_COUNTRY_ID, PortState, RouterFlags as F, RouterParams as P, country_id,
    },
    routers::{BridgeOverride, RouterDb},
};

type Result<T = ()> = std::result::Result<T, Box<dyn Error>>;
const CONSENSUS: &str = include_str!("fixtures/data_consensus");
const DESCRIPTORS: &str = include_str!("fixtures/data_descriptors");

#[test]
fn geoip_inclusive_boundaries_and_unknowns() -> Result {
    let mut db = GeoIpDb::default();
    assert_eq!(
        db.load_ipv4(Cursor::new(include_str!("fixtures/data_geoip")))?,
        3
    );
    assert_eq!(
        db.load_ipv6(Cursor::new(include_str!("fixtures/data_geoip6")))?,
        3
    );
    for (address, code) in [
        ("10.0.0.0", "de"),
        ("10.0.0.255", "de"),
        ("10.0.1.0", "us"),
        ("10.0.1.255", "us"),
        ("10.0.2.0", "??"),
        ("9.255.255.255", "??"),
        ("2001:db8::", "de"),
        ("2001:db8::ffff", "de"),
        ("2001:db8::1:0", "??"),
        ("2001:db8:1::ffff", "us"),
        ("::", "??"),
        ("invalid", "??"),
        ("255.255.255.255", "??"),
        ("ffff:ffff:ffff:ffff:ffff:ffff:ffff:ffff", "??"),
    ] {
        assert_eq!(Some(db.lookup_str(address)), country_id(code), "{address}");
    }
    assert_eq!(db.lookup_str(""), DEFAULT_COUNTRY_ID);
    Ok(())
}

#[test]
fn geoip_errors_leave_previous_index_intact() -> Result {
    let mut db = GeoIpDb::default();
    db.load_ipv4(Cursor::new("1,2,DE"))?;
    for bad in [
        "1,2",
        "-1,2,DE",
        "2,1,DE",
        "1,4294967296,DE",
        "1,2,DE,US",
        "1,2,DE\n2,3,US",
    ] {
        assert!(db.load_ipv4(Cursor::new(bad)).is_err(), "{bad}");
        assert_eq!(Some(db.lookup_str("0.0.0.1")), country_id("de"));
    }
    assert!(db.load_ipv6(Cursor::new("invalid,::1,DE")).is_err());
    Ok(())
}

#[test]
fn geoip_two_hundred_thousand_ranges() -> Result {
    use std::fmt::Write;
    let mut input = String::new();
    for i in (0..200_000u32).rev() {
        writeln!(input, "{},{},DE", i * 3, i * 3 + 1)?;
    }
    let mut db = GeoIpDb::default();
    assert_eq!(db.load_ipv4(Cursor::new(input))?, 200_000);
    for i in (0..200_000u32).step_by(4093) {
        assert_eq!(
            Some(db.lookup(std::net::Ipv4Addr::from(i * 3 + 1).into())),
            country_id("de")
        );
        assert_eq!(
            db.lookup(std::net::Ipv4Addr::from(i * 3 + 2).into()),
            DEFAULT_COUNTRY_ID
        );
    }
    Ok(())
}

#[test]
fn consensus_real_format_and_params() -> Result {
    let data = parse_consensus(Cursor::new(CONSENSUS))?;
    assert_eq!(data.routers.len(), 3);
    assert_eq!(data.skipped_records, 1);
    assert_eq!(data.versions.len(), 3);
    let alpha = &data.routers[&"00".repeat(20)];
    assert_eq!(
        alpha.ipv6.map(|ip| ip.to_string()).as_deref(),
        Some("2001:db8::1")
    );
    assert_eq!(alpha.ipv6_port, 9002);
    assert_eq!(alpha.bandwidth, 20480);
    assert!(
        alpha
            .flags
            .contains(F::GUARD | F::EXIT | F::HSDIR | F::RELAY)
    );
    assert!(
        alpha
            .params
            .contains(P::REACHABLE_IPV6 | P::SUPPORT_CONFLUX | P::HS_DIR)
    );
    assert!(!alpha.params.intersects(P::NOT_RECOMMENDED | P::UNSTABLE));
    let beta = &data.routers[&"11".repeat(20)];
    assert!(
        beta.params
            .contains(P::BAD_EXIT | P::MIDDLE_ONLY | P::NOT_RECOMMENDED | P::UNSTABLE)
    );
    Ok(())
}

#[test]
fn consensus_full_format_malformed_and_truncated_records() -> Result {
    let full = "server-versions 0.4.8.20\nr Full AAAAAAAAAAAAAAAAAAAAAAAAAAA DESC 2026-12-04 00:00:00 1.2.3.4 9001 0\ns Stable\nv Tor 0.4.8.20\nw Bandwidth=5\n";
    assert_eq!(
        parse_consensus(Cursor::new(full))?.routers[&"00".repeat(20)].bandwidth,
        5
    );
    for bad in [
        "r x bad 2026-12-04 00:00:00 1.2.3.4 9001 0\nw Bandwidth=1",
        "r x AAAAAAAAAAAAAAAAAAAAAAAAAAA 2026-12-04 00:00:00 1.2.3.4 65536 0\nw Bandwidth=1",
        "r x AAAAAAAAAAAAAAAAAAAAAAAAAAA 2026-12-04 00:00:00 invalid 9001 0\nw Bandwidth=1",
        "r x AAAAAAAAAAAAAAAAAAAAAAAAAAA 2026-12-04 00:00:00 1.2.3.4 9001 0\nw Bandwidth=-1",
        "r x AAAAAAAAAAAAAAAAAAAAAAAAAAA 2026-12-04 00:00:00 1.2.3.4 9001 0\ns Stable",
        "r\ns Guard\nw Bandwidth=1",
    ] {
        assert!(
            parse_consensus(Cursor::new(bad))?.routers.is_empty(),
            "{bad}"
        );
    }
    let good_then_bad = format!("{full}r bad\nw Bandwidth=999");
    assert_eq!(
        parse_consensus(Cursor::new(good_then_bad))?.routers.len(),
        1
    );
    Ok(())
}

#[test]
fn descriptor_annotations_do_not_leak_after_truncation() -> Result {
    let input = "@purpose bridge\n@source \"192.0.2.1\"\nrouter Truncated 10.0.0.1 9001 0 0\nrouter Ordinary 10.0.0.2 9001 0 0\nfingerprint 1111 1111 1111 1111 1111 1111 1111 1111 1111 1111\nrouter-signature\n";
    let data = parse_descriptors(Cursor::new(input), &Default::default())?;
    assert_eq!(data.descriptors.len(), 1);
    assert!(!data.descriptors[0].bridge);
    assert!(data.descriptors[0].source.is_none());
    assert_eq!(data.skipped_records, 1);
    Ok(())
}

#[test]
fn descriptors_bridge_merging_overrides_and_missing_consensus() -> Result {
    let consensus = parse_consensus(Cursor::new(CONSENSUS))?;
    let descriptors = parse_descriptors(Cursor::new(DESCRIPTORS), &consensus.recommended_versions)?;
    assert_eq!(descriptors.descriptors.len(), 3);
    assert_eq!(descriptors.skipped_records, 1);
    assert_eq!(descriptors.descriptors[0].router.bandwidth, 2); // ties-to-even 1.5
    let mut db = RouterDb::default();
    db.apply_consensus(consensus, &HashSet::new());
    let source: IpAddr = "192.0.2.100".parse()?;
    db.set_port_state(source, 443, PortState::Alive);
    let overrides = [
        BridgeOverride {
            fingerprint: None,
            address: source,
            port: 80,
            transport: "obfs4".into(),
            params: "cert=dead".into(),
        },
        BridgeOverride {
            fingerprint: None,
            address: source,
            port: 443,
            transport: "obfs4".into(),
            params: "cert=live".into(),
        },
    ];
    db.apply_descriptors(descriptors, &overrides);
    assert_eq!(db.routers.len(), 4);
    let native = &db.bridges[&"FF".repeat(20)];
    assert_eq!(native.kind, BridgeKind::Native);
    assert_eq!(native.source, source.to_string());
    assert_eq!(native.router.ipv4_port, 443);
    assert_eq!(native.router.ipv6_port, 443);
    assert_eq!(native.params, "cert=live");
    let alpha = &db.routers[&"00".repeat(20)];
    assert_eq!(alpha.bandwidth, 30720);
    assert!(alpha.flags.contains(F::RELAY | F::BRIDGE));
    assert!(!db.routers.contains_key(&"44".repeat(20)));
    db.apply_consensus(parse_consensus(Cursor::new(""))?, &HashSet::new());
    assert_eq!(db.routers.len(), 2); // Native and cached relay bridge survive.
    assert!(!db.routers[&"00".repeat(20)].flags.contains(F::RELAY));
    assert!(
        db.routers[&"00".repeat(20)]
            .flags
            .contains(F::NO_BRIDGE_RELAY)
    );
    assert_eq!(db.port_state("10.0.1.1".parse()?, 443), PortState::Dead);
    Ok(())
}

#[test]
fn cache_filenames_and_file_id_change_detection() -> Result {
    let temp = TempDir::new()?;
    assert!(load_tor_cache(&temp.0)?.consensus.is_none());
    let path = temp.0.join("cached-consensus");
    std::fs::write(&path, CONSENSUS)?;
    std::fs::write(temp.0.join("cached-descriptors.new"), DESCRIPTORS)?;
    let first = FileId::read(&path)?;
    assert!(!first.changed(&path)?);
    let cache = load_tor_cache(&temp.0)?;
    assert_eq!(cache.consensus_path, Some(path.clone()));
    assert_eq!(cache.descriptors.descriptors.len(), 3);
    std::fs::write(&path, "")?;
    assert!(first.changed(&path)?);
    std::fs::write(temp.0.join("cached-microdesc-consensus"), CONSENSUS)?;
    assert_eq!(
        load_tor_cache(&temp.0)?.consensus.map(|c| c.routers.len()),
        Some(3)
    );
    Ok(())
}

struct TempDir(std::path::PathBuf);
impl TempDir {
    fn new() -> Result<Self> {
        let name = format!(
            "tcp-data-parsers-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_nanos()
        );
        let path = std::env::temp_dir().join(name);
        std::fs::create_dir(&path)?;
        Ok(Self(path))
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
