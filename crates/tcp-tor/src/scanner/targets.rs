//! Prepared scan target lists: `AddDataInternal` / `AddToScanList` of `TScanThread.Execute`
//! (Main.pas 2171) and the user-bridge variant of the same procedure.

use std::collections::HashSet;
use std::net::IpAddr;

use tcp_core::model::{GeoIpInfo, Ping, PortState, RouterFlags, ScanPurpose, ScanType};

/// `TSocketInfo`: address and TCP port to probe (`port` is ignored for ping scans).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ScanTarget {
    pub ip: IpAddr,
    pub port: u16,
}

/// De-duplicated, ordered list of scan targets (`ls` + `Duplicates` in `TScanThread.Execute`).
///
/// For [`ScanType::Ping`] the key is `ip:0`, otherwise `ip:port`, exactly like Delphi, so one
/// host reachable on several ports is pinged once.
#[derive(Debug, Clone)]
pub struct ScanTargetList {
    scan_type: ScanType,
    items: Vec<ScanTarget>,
    seen: HashSet<(IpAddr, u16)>,
}

impl ScanTargetList {
    /// New empty list for one scan stage (`Ping` or `Alive`).
    pub fn new(scan_type: ScanType) -> Self {
        Self {
            scan_type,
            items: Vec::new(),
            seen: HashSet::new(),
        }
    }

    /// `AddDataInternal`: unconditional add; returns `false` for a duplicate.
    pub fn add(&mut self, ip: IpAddr, port: u16) -> bool {
        let key_port = if self.scan_type == ScanType::Ping {
            0
        } else {
            port
        };
        if !self.seen.insert((ip, key_port)) {
            return false;
        }
        self.items.push(ScanTarget { ip, port });
        true
    }

    /// `AddToScanList(IpStr, Port, Flags)` overload: adds the router only when
    /// [`needs_scan`] says the cached state calls for it (`cached` is the GeoIP cache entry
    /// for `ip`, if any).
    pub fn add_router(
        &mut self,
        ip: IpAddr,
        port: u16,
        flags: RouterFlags,
        cached: Option<&GeoIpInfo>,
        purpose: ScanPurpose,
    ) -> bool {
        if needs_scan(purpose, self.scan_type, cached, port, flags) {
            self.add(ip, port)
        } else {
            false
        }
    }

    /// `spNewBridges` branch for one user bridge: add only when the bridge port was never
    /// probed ([`needs_scan_new_bridge`]).
    pub fn add_new_bridge(&mut self, ip: IpAddr, port: u16, cached: Option<&GeoIpInfo>) -> bool {
        if needs_scan_new_bridge(cached, port) {
            self.add(ip, port)
        } else {
            false
        }
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn scan_type(&self) -> ScanType {
        self.scan_type
    }

    pub fn as_slice(&self) -> &[ScanTarget] {
        &self.items
    }

    pub fn into_vec(self) -> Vec<ScanTarget> {
        self.items
    }
}

/// `GetPortsValue`: cached state of `port` (default [`PortState::None`]).
fn port_state(cached: &GeoIpInfo, port: u16) -> PortState {
    cached
        .ports
        .iter()
        .find(|p| p.port == port)
        .map(|p| p.state)
        .unwrap_or_default()
}

/// Delphi compares the numeric values `PORT_FAKE(-2) < PORT_DEAD(-1) < PORT_NONE(0) < PORT_ALIVE(1)`.
fn port_rank(s: PortState) -> i8 {
    match s {
        PortState::Fake => -2,
        PortState::Dead => -1,
        PortState::None => 0,
        PortState::Alive => 1,
    }
}

/// `PING_DEAD(-1) < PING_NONE(0) <= measured`.
fn ping_rank(p: Ping) -> i32 {
    match p {
        Ping::Dead => -1,
        Ping::None => 0,
        Ping::Ms(v) => i32::from(v) + 1,
    }
}

/// Whether a router with this cached state must be (re)scanned for `purpose`
/// (`AddToScanList(IpStr, Port, Flags)` in `TScanThread.Execute`).
///
/// No cache entry → always scan. Purposes without a rule (`None`, `Auto`, `Selected`, user
/// lists, `NewBridges`) never match a cached router here, as in Delphi (user lists and
/// `Selected` use the unconditional [`ScanTargetList::add`]).
pub fn needs_scan(
    purpose: ScanPurpose,
    scan_type: ScanType,
    cached: Option<&GeoIpInfo>,
    port: u16,
    flags: RouterFlags,
) -> bool {
    let Some(info) = cached else { return true };
    let ports = if scan_type == ScanType::Alive {
        port_state(info, port)
    } else {
        PortState::None
    };
    let ping = info.ping;
    let is_ping = scan_type == ScanType::Ping;
    let is_alive = scan_type == ScanType::Alive;
    match purpose {
        ScanPurpose::All => true,
        ScanPurpose::New => {
            (is_ping && ping == Ping::None) || (is_alive && ports == PortState::None)
        }
        ScanPurpose::Failed => {
            (is_ping && ping == Ping::Dead) || (is_alive && ports == PortState::Dead)
        }
        ScanPurpose::NewAndFailed => {
            (is_ping && ping_rank(ping) <= 0) || (is_alive && port_rank(ports) < 1)
        }
        ScanPurpose::NewAndAlive => {
            (is_ping && ping == Ping::None) || (is_alive && ports != PortState::Dead)
        }
        ScanPurpose::NewAndBridges => {
            (is_ping && ping == Ping::None)
                || (is_alive && (ports == PortState::None || flags.contains(RouterFlags::BRIDGE)))
        }
        ScanPurpose::Bridges => flags.contains(RouterFlags::BRIDGE),
        ScanPurpose::Guards => flags.contains(RouterFlags::GUARD),
        ScanPurpose::Alive => ports == PortState::Alive,
        _ => false,
    }
}

/// `spNewBridges` rule for a user bridge: scan only when no result is cached for its port.
pub fn needs_scan_new_bridge(cached: Option<&GeoIpInfo>, port: u16) -> bool {
    match cached {
        Some(info) => port_state(info, port) == PortState::None,
        None => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tcp_core::model::PortInfo;

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    fn info(ping: Ping, port: u16, state: PortState) -> GeoIpInfo {
        GeoIpInfo {
            country: 0,
            ping,
            ports: vec![PortInfo { port, state }],
        }
    }

    #[test]
    fn dedup_ping_ignores_port() {
        let mut l = ScanTargetList::new(ScanType::Ping);
        assert!(l.add(ip("1.2.3.4"), 9001));
        assert!(!l.add(ip("1.2.3.4"), 443));
        assert_eq!(l.len(), 1);
    }

    #[test]
    fn dedup_alive_uses_port() {
        let mut l = ScanTargetList::new(ScanType::Alive);
        assert!(l.add(ip("1.2.3.4"), 9001));
        assert!(l.add(ip("1.2.3.4"), 443));
        assert!(!l.add(ip("1.2.3.4"), 443));
        assert_eq!(l.len(), 2);
    }

    #[test]
    fn uncached_always_scanned() {
        for p in [
            ScanPurpose::New,
            ScanPurpose::Failed,
            ScanPurpose::Alive,
            ScanPurpose::Guards,
        ] {
            assert!(needs_scan(
                p,
                ScanType::Alive,
                None,
                1,
                RouterFlags::empty()
            ));
        }
    }

    #[test]
    fn new_and_failed_and_alive_rules() {
        let dead = info(Ping::Dead, 9001, PortState::Dead);
        let alive = info(Ping::Ms(10), 9001, PortState::Alive);
        let none = GeoIpInfo {
            country: 0,
            ping: Ping::None,
            ports: vec![],
        };
        let f = RouterFlags::empty();
        assert!(needs_scan(
            ScanPurpose::NewAndFailed,
            ScanType::Ping,
            Some(&dead),
            9001,
            f
        ));
        assert!(needs_scan(
            ScanPurpose::NewAndFailed,
            ScanType::Ping,
            Some(&none),
            9001,
            f
        ));
        assert!(!needs_scan(
            ScanPurpose::NewAndFailed,
            ScanType::Ping,
            Some(&alive),
            9001,
            f
        ));
        assert!(needs_scan(
            ScanPurpose::NewAndFailed,
            ScanType::Alive,
            Some(&dead),
            9001,
            f
        ));
        assert!(!needs_scan(
            ScanPurpose::NewAndFailed,
            ScanType::Alive,
            Some(&alive),
            9001,
            f
        ));
        assert!(!needs_scan(
            ScanPurpose::NewAndAlive,
            ScanType::Alive,
            Some(&dead),
            9001,
            f
        ));
        assert!(needs_scan(
            ScanPurpose::NewAndAlive,
            ScanType::Alive,
            Some(&alive),
            9001,
            f
        ));
        assert!(needs_scan(
            ScanPurpose::Alive,
            ScanType::Alive,
            Some(&alive),
            9001,
            f
        ));
        assert!(!needs_scan(
            ScanPurpose::Alive,
            ScanType::Alive,
            Some(&dead),
            9001,
            f
        ));
    }

    #[test]
    fn bridges_and_guards_use_flags() {
        let c = info(Ping::Ms(1), 1, PortState::Alive);
        assert!(needs_scan(
            ScanPurpose::Bridges,
            ScanType::Alive,
            Some(&c),
            1,
            RouterFlags::BRIDGE
        ));
        assert!(!needs_scan(
            ScanPurpose::Bridges,
            ScanType::Alive,
            Some(&c),
            1,
            RouterFlags::GUARD
        ));
        assert!(needs_scan(
            ScanPurpose::Guards,
            ScanType::Ping,
            Some(&c),
            1,
            RouterFlags::GUARD
        ));
        assert!(needs_scan(
            ScanPurpose::NewAndBridges,
            ScanType::Alive,
            Some(&c),
            1,
            RouterFlags::BRIDGE
        ));
    }

    #[test]
    fn selected_with_cache_is_not_rule_based() {
        let c = info(Ping::Ms(1), 1, PortState::Alive);
        assert!(!needs_scan(
            ScanPurpose::Selected,
            ScanType::Ping,
            Some(&c),
            1,
            RouterFlags::empty()
        ));
    }

    #[test]
    fn new_bridge_rule() {
        assert!(needs_scan_new_bridge(None, 1));
        assert!(needs_scan_new_bridge(
            Some(&info(Ping::None, 2, PortState::Alive)),
            1
        ));
        assert!(!needs_scan_new_bridge(
            Some(&info(Ping::None, 1, PortState::Dead)),
            1
        ));
    }
}
