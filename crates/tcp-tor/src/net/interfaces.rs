//! Port of `GetLocalInterfaces` (Functions.pas) plus the range checks it and
//! `TTcp.InitPortForwarding` use (`IpInReservedRanges` with `rtLinkLocal` / `rtPrivate`).
//!
//! Delphi resolved the local host name with Synapse; here the real interface addresses come
//! from the `if-addrs` crate. Resulting list order is the Delphi one: `127.0.0.1`, `::1`
//! (when IPv6 is shown), `0.0.0.0`, `::` (global interface requested), then the remaining
//! local addresses in discovery order. Loopback addresses reported by the OS are dropped
//! because the canonical ones are always inserted.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

/// `rtLinkLocal` of `ReservedRanges`: `169.254.0.0/16`, `fe80::/10`.
pub fn is_link_local(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(a) => a.octets()[..2] == [169, 254],
        IpAddr::V6(a) => a.segments()[0] & 0xFFC0 == 0xFE80,
    }
}

/// `rtPrivate` of `ReservedRanges`: `10/8`, `100.64/10`, `172.16/12`, `192.168/16`,
/// `fc00::/7`, `fec0::/10`.
pub fn is_private(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(a) => {
            let o = a.octets();
            o[0] == 10
                || (o[0] == 100 && o[1] & 0xC0 == 64)
                || (o[0] == 172 && o[1] & 0xF0 == 16)
                || (o[0] == 192 && o[1] == 168)
        }
        IpAddr::V6(a) => {
            let s = a.segments()[0];
            s & 0xFE00 == 0xFC00 || s & 0xFFC0 == 0xFEC0
        }
    }
}

/// Pure list construction of `GetLocalInterfaces`; `addrs` are the host's local addresses.
pub fn build_interface_list(
    addrs: &[IpAddr],
    use_global_interface: bool,
    hide_ipv6: bool,
) -> Vec<String> {
    let mut find_ipv6 = false;
    let mut rest: Vec<IpAddr> = Vec::new();
    for &ip in addrs {
        if ip.is_ipv6() {
            find_ipv6 = true;
        }
        if is_link_local(ip)
            || (ip.is_ipv6() && hide_ipv6)
            || ip.is_loopback()
            || ip.is_unspecified()
        {
            continue;
        }
        if !rest.contains(&ip) {
            rest.push(ip);
        }
    }
    let show_ipv6 = find_ipv6 && !hide_ipv6;
    let mut out = vec![Ipv4Addr::LOCALHOST.to_string()];
    if show_ipv6 {
        out.push(Ipv6Addr::LOCALHOST.to_string());
    }
    if use_global_interface {
        out.push(Ipv4Addr::UNSPECIFIED.to_string());
        if show_ipv6 {
            out.push(Ipv6Addr::UNSPECIFIED.to_string());
        }
    }
    out.extend(rest.into_iter().map(|ip| ip.to_string()));
    out
}

/// `GetLocalInterfaces`. A failure to enumerate interfaces yields only the fixed entries.
pub fn get_local_interfaces(use_global_interface: bool, hide_ipv6: bool) -> Vec<String> {
    let addrs: Vec<IpAddr> = if_addrs::get_if_addrs()
        .map(|v| v.into_iter().map(|i| i.ip()).collect())
        .unwrap_or_default();
    build_interface_list(&addrs, use_global_interface, hide_ipv6)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    #[test]
    fn classifies_ranges() {
        for s in [
            "10.1.1.1",
            "100.64.0.1",
            "100.127.255.255",
            "172.16.0.1",
            "172.31.9.9",
            "192.168.1.1",
            "fd00::1",
            "fec0::1",
        ] {
            assert!(is_private(ip(s)), "{s}");
        }
        for s in [
            "100.128.0.1",
            "172.32.0.1",
            "8.8.8.8",
            "2001:db8::1",
            "fe80::1",
            "169.254.1.1",
        ] {
            assert!(!is_private(ip(s)), "{s}");
        }
        assert!(
            is_link_local(ip("169.254.0.1"))
                && is_link_local(ip("fe80::1"))
                && is_link_local(ip("febf::1"))
        );
        assert!(!is_link_local(ip("fec0::1")) && !is_link_local(ip("169.255.0.1")));
    }

    #[test]
    fn list_order_and_filters() {
        let addrs = [
            ip("127.0.0.1"),
            ip("192.168.1.5"),
            ip("fe80::1"),
            ip("2001:db8::5"),
            ip("169.254.3.3"),
            ip("192.168.1.5"),
        ];
        assert_eq!(
            build_interface_list(&addrs, true, false),
            [
                "127.0.0.1",
                "::1",
                "0.0.0.0",
                "::",
                "192.168.1.5",
                "2001:db8::5"
            ]
        );
        assert_eq!(
            build_interface_list(&addrs, false, true),
            ["127.0.0.1", "192.168.1.5"]
        );
        assert_eq!(
            build_interface_list(&[], true, false),
            ["127.0.0.1", "0.0.0.0"]
        );
    }

    #[test]
    fn link_local_ipv6_alone_still_shows_ipv6_entries() {
        // Delphi sets FindIPv6 before deleting link-local addresses.
        assert_eq!(
            build_interface_list(&[ip("fe80::2")], false, false),
            ["127.0.0.1", "::1"]
        );
    }
}
