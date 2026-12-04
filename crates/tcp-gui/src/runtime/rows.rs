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
        Ping::Dead => GridCell::number("✖".into(), i128::MAX),
        Ping::Ms(ms) => GridCell::number(format!("{ms} {}", tr("gui.ms", "ms")), ms),
    }
}

/// `GetRouterStrFlags`: short flag letters in a fixed order.
pub fn flags_text(flags: RouterFlags) -> String {
    let mut out = Vec::new();
    for (flag, letter) in [
        (RouterFlags::AUTHORITY, "A"),
        (RouterFlags::BAD_EXIT, "B"),
        (RouterFlags::EXIT, "E"),
        (RouterFlags::FAST, "F"),
        (RouterFlags::GUARD, "G"),
        (RouterFlags::HSDIR, "H"),
        (RouterFlags::STABLE, "S"),
        (RouterFlags::V2DIR, "V"),
        (RouterFlags::BRIDGE, "Br"),
        (RouterFlags::MIDDLE_ONLY, "M"),
    ] {
        if flags.contains(flag) {
            out.push(letter);
        }
    }
    out.join(" ")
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

/// Port column with the availability probe result (`ShowRoutersPortsHint` colours).
fn port_cell(db: &RouterDb, r: &RouterInfo) -> GridCell {
    use tcp_core::model::PortState;
    let state = r.ipv4.map(|ip| db.port_state(IpAddr::V4(ip), r.ipv4_port)).unwrap_or_default();
    let mark = match state {
        PortState::Alive => " ✔",
        PortState::Dead => " ✖",
        _ => "",
    };
    GridCell::number(format!("{}{mark}", r.ipv4_port), r.ipv4_port)
}

/// `ROUTER_ENTRY_NODES`…`ROUTER_EXCLUDE_NODES` markers.
fn lists_text(db: &RouterDb, id: &str, r: &RouterInfo) -> String {
    let mut out = String::new();
    for (kind, mark) in [
        (tcp_core::model::NodeType::Entry, "E"),
        (tcp_core::model::NodeType::Middle, "M"),
        (tcp_core::model::NodeType::Exit, "X"),
        (tcp_core::model::NodeType::Exclude, "✖"),
    ] {
        if db.router_in_nodes_list(id, r, kind, false) {
            if !out.is_empty() {
                out.push(' ');
            }
            out.push_str(mark);
        }
    }
    out
}

/// Relays grid: nickname, IPv4, country, weight, port, version, ping, flags, lists.
pub fn relay_rows(db: &RouterDb, geoip: &GeoIpDb, filter: &tcp_core::routers::RelayFilter) -> Vec<GridRow> {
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
                    size_cell(weight),
                    port_cell(db, r),
                    text(r.version.clone()),
                    ping_cell(router_ping(db, r)),
                    GridCell::number(flags_text(r.flags), r.flags.bits()),
                    text(lists_text(db, id, r)),
                ],
            }
        })
        .collect()
}

/// Countries grid: country, relays, guards, exits.
pub fn country_rows(db: &RouterDb, geoip: &GeoIpDb) -> Vec<GridRow> {
    let mut totals: BTreeMap<String, (u32, u32, u32)> = BTreeMap::new();
    for r in db.routers.values() {
        let entry = totals.entry(router_country(db, geoip, r)).or_default();
        entry.0 += 1;
        if r.flags.contains(RouterFlags::GUARD) {
            entry.1 += 1;
        }
        if r.flags.contains(RouterFlags::EXIT) && !r.flags.contains(RouterFlags::BAD_EXIT) {
            entry.2 += 1;
        }
    }
    totals
        .into_iter()
        .map(|(code, (all, guards, exits))| GridRow {
            id: code.clone(),
            cells: vec![
                country_cell(&code),
                GridCell::number(all.to_string(), all),
                GridCell::number(guards.to_string(), guards),
                GridCell::number(exits.to_string(), exits),
            ],
        })
        .collect()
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
pub fn circuit_rows(
    state: &CircuitState,
    db: &RouterDb,
    geoip: &GeoIpDb,
    hide_without_streams: bool,
) -> (Vec<GridRow>, HashMap<String, CircuitDetail>) {
    let mut by_circuit: HashMap<&str, Vec<(&String, &StreamInfo)>> = HashMap::new();
    for (sid, s) in &state.streams {
        by_circuit.entry(s.circuit_id.as_str()).or_default().push((sid, s));
    }
    let mut rows = Vec::new();
    let mut details = HashMap::new();
    for (id, c) in &state.circuits {
        let streams = by_circuit.remove(id.as_str()).unwrap_or_default();
        if hide_without_streams && streams.is_empty() && state.exit_circuit.as_ref() != Some(id) {
            continue;
        }
        rows.push(circuit_row(id, c, streams.len()));
        details.insert(id.clone(), circuit_detail(c, &streams, db, geoip));
    }
    (rows, details)
}

fn circuit_row(id: &str, c: &CircuitInfo, streams: usize) -> GridRow {
    GridRow {
        id: id.to_owned(),
        cells: vec![
            GridCell::number(id.to_owned(), sort_id(id)),
            GridCell {
                hint: c.purpose.as_str().to_owned(),
                ..GridCell::number(circuit_flags_text(c.flags), c.flags.bits())
            },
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
) -> CircuitDetail {
    let path = c
        .nodes
        .iter()
        .map(|fp| match db.routers.get(fp) {
            Some(r) => GridRow {
                id: fp.clone(),
                cells: vec![
                    GridCell { hint: fp.clone(), ..text(r.name.clone()) },
                    text(r.ipv4.map(|ip| ip.to_string()).unwrap_or_default()),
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
    CircuitDetail { path, streams: stream_rows, info: info_rows }
}
