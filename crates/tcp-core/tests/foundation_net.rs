use tcp_core::model::NodeTypes as N;
use tcp_core::net::*;

#[test]
fn radix_tables_exact_best_all_removal_and_family() -> Result<(), Box<dyn std::error::Error>> {
    let mut tree = RadixTree::<u32>::new();
    for (cidr, value) in [
        ("0.0.0.0/0", 0),
        ("10.1.2.3/8", 8),
        ("10.1.0.0/16", 16),
        ("10.1.2.3/32", 32),
        ("::/0", 100),
        ("2001:db8::1234/32", 132),
        ("2001:db8::1/128", 228),
    ] {
        tree.add_or_set_cidr(cidr, value)?;
    }
    assert_eq!(tree.len(), 7);
    for (ip, expected) in [
        ("8.8.8.8", 0),
        ("10.2.3.4", 8),
        ("10.1.3.4", 16),
        ("10.1.2.3", 32),
        ("::1", 100),
        ("2001:db8::2", 132),
        ("2001:db8::1", 228),
    ] {
        assert_eq!(
            tree.find_best_match_ip(ip.parse()?),
            Some(&expected),
            "{ip}"
        );
    }
    assert_eq!(tree.find_exact_cidr("10.255.2.9/8"), Some(&8));
    assert_eq!(tree.find_exact_cidr("10.0.0.0/16"), None);
    let all = tree.find_all_matches_ip("10.1.2.3".parse()?);
    assert_eq!(
        all.iter().map(|p| p.value).collect::<Vec<_>>(),
        [0, 8, 16, 32]
    );
    assert_eq!(all[0].cidr.to_string(), "0.0.0.0/0");
    let all = tree.enumerate_all_nodes();
    assert_eq!(
        all.iter().map(|p| p.value).collect::<Vec<_>>(),
        [0, 8, 16, 32, 100, 132, 228]
    );
    tree.add_or_set_cidr("10.0.0.0/8", 9)?;
    assert_eq!(tree.len(), 7);
    assert!(tree.remove_cidr("10.1.2.3/32"));
    assert!(!tree.remove_cidr("10.1.2.3/32"));
    assert!(!tree.remove_cidr("invalid"));
    assert_eq!(tree.find_best_match_ip("10.1.2.3".parse()?), Some(&16));
    let mut v4 = Ipv4RadixTree::<u32>::new();
    let mut v6 = Ipv6RadixTree::<u32>::new();
    assert!(v4.add_or_set_cidr("::/0", 1).is_err());
    assert!(v6.add_or_set_cidr("0.0.0.0/0", 1).is_err());
    v4.add_or_set_cidr("0.0.0.0/0", 1)?;
    assert!(v4.find_best_match_ip("::1".parse()?).is_none());
    v6.add_or_set_cidr("::/0", 2)?;
    v6.add_or_set_cidr("ffff:ffff:ffff:ffff:ffff:ffff:ffff:ffff/128", 3)?;
    assert_eq!(v6.enumerate_all_nodes().len(), 2);
    tree.clear();
    assert!(tree.is_empty());
    assert!(tree.find_best_match_ip("1.2.3.4".parse()?).is_none());
    Ok(())
}

#[test]
fn cidr_validation_and_overlap_rules() -> Result<(), Box<dyn std::error::Error>> {
    for text in [
        "",
        "1.2.3.4",
        "1.2.3.4/33",
        "2001:db8::/129",
        "invalid/16",
        "1.2.3.4/-1",
        "1.2.3.4/1/2",
    ] {
        assert!(parse_cidr(text).is_err(), "{text}");
    }
    assert_eq!(parse_cidr("1.2.3.4/0")?.to_string(), "0.0.0.0/0");
    assert_eq!(
        parse_cidr("2001:db8:ffff::1/32")?.to_string(),
        "2001:db8::/32"
    );
    assert!(ip_in_cidr(
        "10.255.255.255".parse()?,
        parse_cidr("10.0.0.0/8")?
    ));
    assert!(!ip_in_cidr("11.0.0.0".parse()?, parse_cidr("10.0.0.0/8")?));
    let mut tree = Ipv4RadixTree::new();
    for (cidr, value) in [
        ("10.0.0.0/8", N::ENTRY),
        ("10.1.0.0/16", N::ENTRY),
        ("11.0.0.0/8", N::ENTRY),
        ("11.1.0.0/16", N::EXCLUDE | N::EXIT),
        ("12.0.0.0/8", N::EXCLUDE),
        ("12.1.0.0/16", N::EXIT),
        ("13.0.0.0/8", N::ENTRY),
        ("13.1.0.0/16", N::MIDDLE),
    ] {
        tree.add_or_set_cidr(cidr, value)?;
    }
    tree.remove_incorrect_cidrs();
    assert!(tree.find_exact_cidr("10.1.0.0/16").is_none());
    assert!(tree.find_exact_cidr("11.0.0.0/8").is_none());
    assert_eq!(tree.find_exact_cidr("11.1.0.0/16"), Some(&N::EXCLUDE));
    assert!(tree.find_exact_cidr("12.1.0.0/16").is_none());
    assert_eq!(tree.find_exact_cidr("13.1.0.0/16"), Some(&N::MIDDLE));
    let mut root = Ipv4RadixTree::new();
    root.add_or_set_cidr("0.0.0.0/0", N::ENTRY)?;
    root.add_or_set_cidr("0.0.0.0/8", N::ENTRY)?;
    root.remove_incorrect_cidrs();
    assert_eq!(root.len(), 1);
    Ok(())
}

#[test]
fn reserved_ranges_are_exactly_the_delphi_table() -> Result<(), Box<dyn std::error::Error>> {
    for (cidr, group) in tcp_core::consts::RESERVED_RANGES {
        let network = parse_cidr(cidr)?.network();
        assert!(ip_in_reserved_ranges(network, group), "{cidr}");
        assert!(ip_in_reserved_ranges(network, IpRangeType::None));
    }
    for (address, group, expected) in [
        ("192.0.2.1", IpRangeType::Doc, true),
        ("192.0.2.1", IpRangeType::Private, false),
        ("8.8.8.8", IpRangeType::None, false),
        ("224.0.0.1", IpRangeType::None, false),
        ("::1", IpRangeType::Loopback, true),
        ("3fff:fff::", IpRangeType::Doc, true),
        ("3fff:1000::", IpRangeType::Doc, false),
    ] {
        assert_eq!(
            ip_in_reserved_ranges(address.parse()?, group),
            expected,
            "{address}"
        );
    }
    Ok(())
}

#[test]
fn address_text_helpers() -> Result<(), Box<dyn std::error::Error>> {
    assert_eq!(
        ip_to_mask("192.168.123.45".parse()?, 16)?.to_string(),
        "192.168.0.0/16"
    );
    assert_eq!(
        ip_to_mask("255.255.255.255".parse()?, 0)?.to_string(),
        "0.0.0.0/0"
    );
    assert!(ip_to_mask("1.2.3.4".parse()?, 33).is_err());
    assert_eq!(format_host("::1", true), "[::1]");
    assert_eq!(format_host("[::1]", true), "[::1]");
    assert_eq!(format_host("anything", false), "[anything]");
    assert_eq!(format_host("", false), "");
    assert_eq!(get_host("::"), "::1");
    assert_eq!(get_host("0.0.0.0"), "127.0.0.1");
    assert_eq!(get_address_from_socket("[::1]:80", false), "::1");
    assert_eq!(get_address_from_socket("[::1]:80", true), "[::1]");
    assert_eq!(get_address_from_socket("plain", false), "plain");
    assert_eq!(get_port_from_socket("bad"), 0);
    assert_eq!(get_port_from_socket("[::1]:80"), 80);
    for (url, has_port, expected) in [
        ("HTTPS://Example.COM:443/path", false, "example.com"),
        ("http://user:pass@EXAMPLE.com:80/path", false, "example.com"),
        ("https://[2001:db8::1]:443/path", false, "2001:db8::1"),
        ("2001:db8::1", false, "2001:db8::1"),
        ("2001:db8::1:443", true, "2001:db8::1"),
        ("example.com.$HASH.exit", false, "example.com"),
    ] {
        assert_eq!(extract_domain(url, has_port), expected, "{url}");
    }
    assert!(has_brackets("{}", BracketsType::Curly));
    assert!(!has_brackets("{", BracketsType::Curly));
    assert_eq!(remove_brackets("[[x]]", BracketsType::Square, true), "x");
    assert_eq!(remove_brackets("a(b)c", BracketsType::Round, false), "abc");
    Ok(())
}
