//! Grid row builders: `ShowRouters` (relays + countries), `ShowCircuits`,
//! `ShowCircuitInfo`, `ShowStreams`, `ShowStreamsInfo` presentation.

use std::collections::{BTreeMap, HashMap};
use std::net::IpAddr;

use tcp_core::geoip::GeoIpDb;
use tcp_core::model::{
    CircuitFlags, CircuitInfo, ClientProtocol, Ping, RouterFlags, RouterInfo, StreamInfo,
    StreamPurpose, country_code,
};
use tcp_core::routers::RouterDb;
use tcp_tor::control::CircuitState;

use crate::i18n_shim::tr;
use crate::ui::CircuitDetail;
use crate::widgets::grid::{CellIcon, GridCell, GridRow};
use crate::widgets::traffic::bytes;

fn text(s: impl Into<String>) -> GridCell {
    GridCell { text: s.into(), ..GridCell::default() }
}

fn country_cell(code: &str) -> GridCell {
    GridCell {
        text: tr(code, code),
        icon: Some(CellIcon::Country(code.to_owned())),
        ..GridCell::default()
    }
}

fn size_cell(n: u64) -> GridCell {
    GridCell::number(bytes(n), n)
}

pub fn ping_cell(ping: Ping) -> GridCell {
    match ping {
        Ping::None => GridCell::number("-".into(), i128::MAX - 1),
        Ping::Dead => GridCell::number(tcp_core::consts::INFINITY_CHAR.into(), i128::MAX),
        Ping::Ms(ms) => GridCell::number(format!("{ms} {}", tr("gui.ms", "ms")), ms),
    }
}

fn router_country(db: &RouterDb, geoip: &GeoIpDb, router: &RouterInfo) -> String {
    let ip: Option<IpAddr> = router.ipv4.map(IpAddr::V4).or(router.ipv6.map(IpAddr::V6));
    let id = ip
        .map(|ip| db.network_cache.get(&ip).map(|i| i.country).unwrap_or_else(|| geoip.lookup(ip)))
        .unwrap_or(tcp_core::model::DEFAULT_COUNTRY_ID);
    country_code(id).to_owned()
}

fn router_ping(db: &RouterDb, router: &RouterInfo) -> Ping {
    router
        .ipv4
        .map(IpAddr::V4)
        .and_then(|ip| db.network_cache.get(&ip))
        .map(|i| i.ping)
        .unwrap_or_default()
}

/// `ROUTER_PORT`: the IPv4 port, then the IPv6 one when it differs (`ShowRoutersPortsHint`).
fn port_cell(r: &RouterInfo) -> GridCell {
    let text = if r.ipv6.is_some() && r.ipv6_port != 0 && r.ipv6_port != r.ipv4_port {
        format!("{},{}", r.ipv4_port, r.ipv6_port)
    } else {
        r.ipv4_port.to_string()
    };
    GridCell::number(text, r.ipv4_port)
}

/// `ROUTER_FLAGS`: the `RouterInfo.Params` images of sgRoutersDrawCell, in its order, with
/// the `ShowRoutersParamsHint` texts; `NONE_CHAR` without any.
fn params_cell(r: &RouterInfo, show_hint: bool) -> GridCell {
    use tcp_core::model::RouterParams as P;
    let bridge = if r.flags.contains(RouterFlags::RELAY) {
        (62, "645", "Bridge (consensus node)")
    } else if r.flags.contains(RouterFlags::NO_BRIDGE_RELAY) {
        (63, "655", "Bridge (inactive consensus node)")
    } else {
        (28, "384", "Bridge (node outside the consensus)")
    };
    let mut images = Vec::new();
    let mut hints = Vec::new();
    for (param, (image, id, text)) in [
        (P::BRIDGE, bridge),
        (P::AUTHORITY, (54, "385", "Directory authority")),
        (P::ALIVE, (56, "386", "Alive (accepts connections)")),
        (P::REACHABLE_IPV6, (34, "387", "Accepts IPv6 connections")),
        (P::HS_DIR, (53, "388", "Hidden service directory")),
        (P::UNSTABLE, (78, "695", "Unstable")),
        (P::NOT_RECOMMENDED, (44, "390", "Not recommended version")),
        (P::BAD_EXIT, (43, "391", "Bad exit")),
        (P::MIDDLE_ONLY, (61, "640", "Middle only")),
        (P::SUPPORT_CONFLUX, (74, "684", "Supports Conflux")),
    ] {
        if r.params.contains(param) {
            images.push(image);
            hints.push(tr(id, text));
        }
    }
    if images.is_empty() {
        return GridCell::number(tcp_core::consts::NONE_CHAR.to_string(), 0);
    }
    GridCell {
        number: Some(r.params.bits().into()),
        icon: Some(CellIcon::Menus(images)),
        hint: if show_hint { hints.join("\n") } else { String::new() },
        ..GridCell::default()
    }
}

/// `ROUTER_ENTRY_NODES`…`ROUTER_EXCLUDE_NODES`: the node lists a router is in, as their
/// lsMain images; sorted by the list mask.
fn lists_cell(db: &RouterDb, id: &str, r: &RouterInfo) -> GridCell {
    use crate::icons::main;
    use tcp_core::model::NodeType;
    let mut images = Vec::new();
    let mut mask = 0u8;
    for (bit, (kind, image)) in [
        (NodeType::Entry, main::ENTRY),
        (NodeType::Middle, main::MIDDLE),
        (NodeType::Exit, main::EXIT),
        (NodeType::Exclude, main::EXCLUDE),
    ]
    .into_iter()
    .enumerate()
    {
        if db.router_in_nodes_list(id, r, kind, false) {
            images.push(image);
            mask |= 1 << bit;
        }
    }
    GridCell { number: Some(mask.into()), icon: (!images.is_empty()).then_some(CellIcon::Mains(images)), ..GridCell::default() }
}


/// Relays grid: nickname, IPv4, country, weight, port, version, ping, flags, lists.
/// `miRoutersShowFlagsHint`: the flag names of a relay.
pub fn flags_hint(flags: RouterFlags) -> String {
    let mut out = Vec::new();
    for (flag, id, text) in [
        (RouterFlags::AUTHORITY, "553", "Authority"),
        (RouterFlags::BAD_EXIT, "", "BadExit"),
        (RouterFlags::EXIT, "550", "Exit"),
        (RouterFlags::FAST, "555", "Fast"),
        (RouterFlags::GUARD, "551", "Guard"),
        (RouterFlags::HSDIR, "558", "Hidden service directory"),
        (RouterFlags::STABLE, "556", "Stable"),
        (RouterFlags::V2DIR, "557", "2nd Directory version"),
        (RouterFlags::BRIDGE, "554", "Cached bridge"),
        (RouterFlags::MIDDLE_ONLY, "", "MiddleOnly"),
    ] {
        if flags.contains(flag) {
            out.push(if id.is_empty() { text.to_owned() } else { tr(id, text) });
        }
    }
    out.join("\n")
}

pub fn relay_rows(
    db: &RouterDb,
    geoip: &GeoIpDb,
    filter: &tcp_core::routers::RelayFilter,
    show_flags_hint: bool,
) -> Vec<GridRow> {
    db.filtered(filter)
        .into_iter()
        .map(|(id, r)| {
            let country = router_country(db, geoip, r);
            let weight = u64::from(r.bandwidth) * 1024;
            GridRow {
                id: id.clone(),
                cells: vec![
                    GridCell { hint: id.clone(), ..text(r.name.clone()) },
                    text(r.ipv4.map(|ip| ip.to_string()).unwrap_or_default()),
                    country_cell(&country),
                    GridCell::number(crate::widgets::traffic::speed(weight), weight),
                    port_cell(r),
                    text(if r.version.is_empty() { tcp_core::consts::NONE_CHAR.to_string() } else { r.version.clone() }),
                    ping_cell(router_ping(db, r)),
                    params_cell(r, show_flags_hint),
                    lists_cell(db, id, r),
                ],
            }
        })
        .collect()
}

/// Countries grid (`CountryTotals` of `ShowFilter`), one row per country with relays, the id
/// being its code: country, relays, guards, exits, bridges, alive, average ping. A zero
/// reads `NONE_CHAR` and sorts first, as in sgFilter.
pub fn country_rows(totals: &BTreeMap<tcp_core::model::CountryId, tcp_core::routers::CountryTotals>) -> Vec<GridRow> {
    let none = || GridCell::number(tcp_core::consts::NONE_CHAR.to_string(), 0);
    let count = |n: u32| if n == 0 { none() } else { GridCell::number(n.to_string(), n) };
    totals
        .iter()
        .map(|(id, t)| {
            let code = country_code(*id);
            let ping = t
                .average_ping()
                .map_or_else(none, |ms| GridCell::number(format!("{ms} {}", tr("379", "ms")), ms));
            GridRow {
                id: code.to_owned(),
                cells: vec![
                    country_cell(code),
                    count(t.relays),
                    count(t.guards),
                    count(t.exits),
                    count(t.bridges),
                    count(t.alive),
                    ping,
                ],
            }
        })
        .collect()
}

/// `miCircuitFilter` items: (mask bit, purpose string id) — Delphi `ShowCircuits`.
pub const CIRCUIT_CATEGORIES: [(u32, &str); 18] = [
    (1, "331"),
    (2, "332"),
    (4, "333"),
    (65536, "172"),
    (131072, "184"),
    (8, "334"),
    (16, "335"),
    (32, "336"),
    (64, "337"),
    (128, "338"),
    (256, "339"),
    (512, "340"),
    (1024, "341"),
    (2048, "342"),
    (4096, "343"),
    (8192, "344"),
    (32768, "661"),
    (16384, "345"),
];

/// Category bit and purpose label of a circuit.
fn circuit_category(c: &CircuitInfo) -> (u32, &'static str) {
    use tcp_core::model::{BuildFlags, CircuitPurpose as P};
    if c.build_flags.contains(BuildFlags::ONE_HOP) {
        return (1, "331");
    }
    match c.purpose {
        P::General if c.build_flags.contains(BuildFlags::INTERNAL) => (2, "332"),
        P::General => (4, "333"),
        P::HsClientHsDir => (8, "334"),
        P::HsClientIntro => (16, "335"),
        P::HsClientRend => (32, "336"),
        P::HsServiceHsDir => (64, "337"),
        P::HsServiceIntro => (128, "338"),
        P::HsServiceRend => (256, "339"),
        P::HsVanguards => (512, "340"),
        P::PathBiasTesting => (1024, "341"),
        P::Testing => (2048, "342"),
        P::CircuitPadding => (4096, "343"),
        P::MeasureTimeout => (8192, "344"),
        P::Controller => (32768, "661"),
        P::ConfluxLinked => (65536, "172"),
        P::ConfluxUnlinked => (131072, "184"),
        P::Unknown => (16384, "345"),
    }
}

/// `GetCircuitsParamsCount`/flags column text.
fn circuit_flags_text(flags: CircuitFlags) -> String {
    let mut out = Vec::new();
    for (flag, name) in [
        (CircuitFlags::EXIT, "Exit"),
        (CircuitFlags::INTERNAL, "Internal"),
        (CircuitFlags::HIDDEN_SERVICE, "HS"),
        (CircuitFlags::CONFLUX_LINKED, "Conflux"),
        (CircuitFlags::DIR_REQUEST, "Dir"),
        (CircuitFlags::VANGUARDS, "VG"),
        (CircuitFlags::MEASURE_TIMEOUT, "Timeout"),
        (CircuitFlags::CIRCUIT_PADDING, "Padding"),
        (CircuitFlags::TESTING, "Test"),
        (CircuitFlags::CONTROLLER, "Ctrl"),
    ] {
        if flags.contains(flag) {
            out.push(name);
        }
    }
    out.join(", ")
}

fn sort_id(id: &str) -> i128 {
    id.parse().unwrap_or(0)
}

/// Circuits grid plus per-circuit detail rows (path, streams, stream info).
/// `ShowCircuits` display options.
#[derive(Clone, Copy, Debug)]
pub struct CircuitView {
    pub purpose_filter: u32,
    pub hide_without_streams: bool,
    pub always_show_exit: bool,
    /// `miShowPortAlongWithIp`.
    pub port_with_ip: bool,
    /// `miCircuitsShowFlagsHint`: flag names under the fingerprint hint.
    pub flags_hint: bool,
}

pub fn circuit_rows(
    state: &CircuitState,
    db: &RouterDb,
    geoip: &GeoIpDb,
    view: CircuitView,
) -> (Vec<GridRow>, HashMap<String, CircuitDetail>) {
    let mut by_circuit: HashMap<&str, Vec<(&String, &StreamInfo)>> = HashMap::new();
    for (sid, s) in &state.streams {
        by_circuit.entry(s.circuit_id.as_str()).or_default().push((sid, s));
    }
    let mut rows = Vec::new();
    let mut details = HashMap::new();
    for (id, c) in &state.circuits {
        let streams = by_circuit.remove(id.as_str()).unwrap_or_default();
        let is_exit = state.exit_circuit.as_ref() == Some(id);
        if view.hide_without_streams && streams.is_empty() && !(is_exit && view.always_show_exit) {
            continue;
        }
        let (bit, label) = circuit_category(c);
        if view.purpose_filter & bit == 0 && !(is_exit && view.always_show_exit && bit == 4) {
            continue;
        }
        rows.push(circuit_row(id, c, streams.len(), label));
        let mut detail = circuit_detail(c, &streams, db, geoip, view);
        detail.purpose = tr(label, c.purpose.as_str());
        detail.created = c
            .created
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .and_then(|d| i64::try_from(d.as_secs()).ok());
        details.insert(id.clone(), detail);
    }
    (rows, details)
}

fn circuit_row(id: &str, c: &CircuitInfo, streams: usize, label: &str) -> GridRow {
    GridRow {
        id: id.to_owned(),
        cells: vec![
            GridCell::number(id.to_owned(), sort_id(id)),
            GridCell { hint: circuit_flags_text(c.flags), ..text(tr(label, c.purpose.as_str())) },
            size_cell(c.bytes_read),
            size_cell(c.bytes_written),
            GridCell::number(streams.to_string(), streams as i128),
        ],
    }
}

fn protocol_text(p: ClientProtocol) -> &'static str {
    match p {
        ClientProtocol::Socks4 => "SOCKS4",
        ClientProtocol::Socks5 => "SOCKS5",
        ClientProtocol::Trans => "TRANS",
        ClientProtocol::Natd => "NATD",
        ClientProtocol::Dns => "DNS",
        ClientProtocol::HttpConnect => "HTTP",
        ClientProtocol::Metrics => "METRICS",
        ClientProtocol::Unknown => "-",
    }
}

fn purpose_text(p: StreamPurpose) -> &'static str {
    match p {
        StreamPurpose::DirFetch => "DIR_FETCH",
        StreamPurpose::DirUpload => "DIR_UPLOAD",
        StreamPurpose::DirPortTest => "DIRPORT_TEST",
        StreamPurpose::DnsRequest => "DNS_REQUEST",
        StreamPurpose::User => "USER",
    }
}

fn circuit_detail(
    c: &CircuitInfo,
    streams: &[(&String, &StreamInfo)],
    db: &RouterDb,
    geoip: &GeoIpDb,
    view: CircuitView,
) -> CircuitDetail {
    let path = c
        .nodes
        .iter()
        .map(|fp| match db.routers.get(fp) {
            Some(r) => GridRow {
                id: fp.clone(),
                cells: vec![
                    GridCell {
                        hint: if view.flags_hint { format!("{fp}\n\n{}", flags_hint(r.flags)) } else { fp.clone() },
                        ..text(r.name.clone())
                    },
                    text(match r.ipv4 {
                        Some(ip) if view.port_with_ip => format!("{ip}:{}", r.ipv4_port),
                        Some(ip) => ip.to_string(),
                        None => String::new(),
                    }),
                    country_cell(&router_country(db, geoip, r)),
                    size_cell(u64::from(r.bandwidth) * 1024),
                    ping_cell(router_ping(db, r)),
                ],
            },
            None => GridRow {
                id: fp.clone(),
                cells: vec![text(fp.clone()), text(""), country_cell("??"), size_cell(0), ping_cell(Ping::None)],
            },
        })
        .collect();
    let mut stream_rows = Vec::new();
    let mut info_rows = Vec::new();
    for (sid, s) in streams {
        stream_rows.push(GridRow {
            id: (*sid).clone(),
            cells: vec![
                text(s.target.clone()),
                GridCell::number((*sid).clone(), sort_id(sid)),
                size_cell(s.bytes_read),
                size_cell(s.bytes_written),
            ],
        });
        info_rows.push(GridRow {
            id: (*sid).clone(),
            cells: vec![
                text(s.source_addr.clone()),
                text(s.dest_addr.clone()),
                text(format!("{} / {}", protocol_text(s.protocol), purpose_text(s.purpose))),
                size_cell(s.bytes_read),
                size_cell(s.bytes_written),
            ],
        });
    }
    CircuitDetail { path, streams: stream_rows, info: info_rows, ..CircuitDetail::default() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tcp_core::model::{BuildFlags, CircuitPurpose};

    fn circuit(purpose: CircuitPurpose, build_flags: BuildFlags) -> CircuitInfo {
        CircuitInfo {
            build_flags,
            purpose,
            streams: 0,
            nodes: Vec::new(),
            created: None,
            bytes_read: 0,
            bytes_written: 0,
            flags: CircuitFlags::empty(),
        }
    }

    #[test]
    fn purpose_filter_and_exit_circuit_rules() {
        let mut state = CircuitState::new();
        state.circuits.insert("1".into(), circuit(CircuitPurpose::General, BuildFlags::empty()));
        state.circuits.insert("2".into(), circuit(CircuitPurpose::General, BuildFlags::INTERNAL));
        state.circuits.insert("3".into(), circuit(CircuitPurpose::HsVanguards, BuildFlags::empty()));
        state.exit_circuit = Some("1".into());
        let db = RouterDb::default();
        let geoip = GeoIpDb::default();
        let ids = |view| {
            let (rows, _) = circuit_rows(&state, &db, &geoip, view);
            let mut ids: Vec<String> = rows.into_iter().map(|r| r.id).collect();
            ids.sort();
            ids
        };
        let all = CircuitView {
            purpose_filter: 262_143,
            hide_without_streams: false,
            always_show_exit: true,
            port_with_ip: false,
            flags_hint: false,
        };
        assert_eq!(ids(all), ["1", "2", "3"]);
        // Only internal circuits: the exit circuit stays visible when "always show" is on.
        let internal = CircuitView { purpose_filter: 2, ..all };
        assert_eq!(ids(internal), ["1", "2"]);
        assert_eq!(ids(CircuitView { always_show_exit: false, ..internal }), ["2"]);
        // Hide circuits without streams keeps only the exit circuit.
        assert_eq!(ids(CircuitView { hide_without_streams: true, ..all }), ["1"]);
    }
}
