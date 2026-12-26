//! Deterministic demo-only data replacing Main.pas network-backed panel populators.

use std::time::Instant;

use tcp_core::model::SpeedSample;

use crate::{
    i18n_shim::tr,
    view_model::{AppCommand, AppEvent, ClientStatus, ConnectionState, EventSink, GridKind},
    widgets::{
        grid::{CellIcon, GridCell, GridRow},
        log_view::{LogLevel, LogLine},
    },
};

pub struct DemoSource {
    sink: EventSink,
    pub status: ClientStatus,
    started: Option<Instant>,
    last_sample: Instant,
    sample_index: u32,
}

impl DemoSource {
    pub fn new(sink: EventSink) -> Self {
        let status = ClientStatus {
            state: ConnectionState::Running,
            failed: false,
            version: "0.4.8.18".into(),
            exit_ip: "192.0.2.42".into(),
            country: "Germany".into(),
            country_code: "de".into(),
            profile: "User · DEMO".into(),
            received: 214_000_000,
            sent: 128_000_000,
            socks: "127.0.0.1:9050".into(),
            http: String::new(),
            exit_chain: String::new(),
            totals: None,
            server: None,
        };
        let source = Self {
            sink,
            status,
            started: None,
            last_sample: Instant::now(),
            sample_index: 0,
        };
        let _ = source.sink.send(AppEvent::Status(Box::new(source.status.clone())));
        for kind in [
            GridKind::Relays,
            GridKind::Countries,
            GridKind::Circuits,
            GridKind::CircuitInfo,
            GridKind::Streams,
            GridKind::StreamInfo,
        ] {
            let _ = source.sink.send(AppEvent::Rows {
                kind,
                revision: 1,
                rows: demo_rows(kind),
            });
        }
        for i in 0..3600 {
            let _ = source.sink.send(AppEvent::Traffic(sample(i)));
        }
        // Documentation ranges: 192.0.2.0/24, 198.51.100.0/24 and 203.0.113.0/24.
        let ranges = "3221225984,3221226239,de\n3325256704,3325256959,nl\n3405803776,3405804031,fr\n";
        let mut geoip = tcp_core::geoip::GeoIpDb::default();
        if geoip.load_ipv4(ranges.as_bytes()).is_ok() {
            let _ = source.sink.send(AppEvent::GeoIp(std::sync::Arc::new(geoip)));
        }
        for i in 0..200 {
            let level = if i % 37 == 0 {
                LogLevel::Warn
            } else if i % 3 == 0 {
                LogLevel::Info
            } else {
                LogLevel::Notice
            };
            let text = match i % 5 {
                0 => "Bootstrapped 100% (done): Done",
                1 => "Opened Socks listener connection (ready) on 127.0.0.1:9050",
                2 => "New consensus loaded: 10000 relays available",
                3 => "Circuit built: Guard → Middle → Exit",
                _ => "Demo only — no Tor process or network connection is active",
            };
            let _ = source.sink.send(AppEvent::Log(LogLine {
                time: format!("12:{:02}:{:02}", i / 60, i % 60),
                level,
                text: text.to_owned(),
            }));
        }
        source
    }

    pub fn command(&mut self, command: AppCommand) {
        match command {
            AppCommand::Start => {
                self.started = Some(Instant::now());
                self.status.state = ConnectionState::Connecting(0);
            }
            AppCommand::Stop => {
                self.started = None;
                self.status.state = ConnectionState::Stopped;
            }
            AppCommand::ChangeCircuit => {
                self.status.exit_ip = if self.status.exit_ip == "192.0.2.42" {
                    "198.51.100.19"
                } else {
                    "192.0.2.42"
                }
                .into();
            }
            _ => {}
        }
        let _ = self.sink.send(AppEvent::Status(Box::new(self.status.clone())));
    }

    pub fn tick(&mut self) {
        if let Some(start) = self.started {
            let progress = (start.elapsed().as_millis() / 40).min(100) as u8;
            self.status.state = if progress == 100 {
                ConnectionState::Running
            } else {
                ConnectionState::Connecting(progress)
            };
            if progress == 100 {
                self.started = None;
            }
            let _ = self.sink.send(AppEvent::Status(Box::new(self.status.clone())));
        }
        if self.last_sample.elapsed().as_secs() >= 1 {
            let value = if self.status.state == ConnectionState::Running {
                sample(self.sample_index)
            } else {
                SpeedSample::default()
            };
            self.sample_index += 1;
            self.last_sample = Instant::now();
            self.status.received += u64::from(value.down);
            self.status.sent += u64::from(value.up);
            let _ = self.sink.send(AppEvent::Traffic(value));
            let _ = self.sink.send(AppEvent::Status(Box::new(self.status.clone())));
        }
    }
}

fn sample(i: u32) -> SpeedSample {
    SpeedSample {
        down: ((i as f64 * 0.11).sin().abs() * 1_900_000.0) as u32 + 20_000,
        up: ((i as f64 * 0.073).cos().abs().powi(5) * 1_300_000.0) as u32 + 8_000,
    }
}

pub fn demo_rows(kind: GridKind) -> Vec<GridRow> {
    let count = match kind {
        GridKind::Relays => 10_000,
        GridKind::Countries => 4,
        GridKind::Circuits => 18,
        GridKind::CircuitInfo => 3,
        GridKind::Streams => 22,
        GridKind::StreamInfo => 4,
    };
    (0..count)
        .map(|i| {
            let country_index = i % 4;
            let country = ["Germany", "Netherlands", "France", "Russia"][country_index];
            let code = ["de", "nl", "fr", "ru"][country_index];
            let country_cell = GridCell {
                text: country.into(),
                icon: Some(CellIcon::Country(code.into())),
                hint: format!("{country} ({code})"),
                ..Default::default()
            };
            let weight = 15_000_000 + (i * 7919 % 80_000_000) as i64;
            let cells = match kind {
                GridKind::Relays | GridKind::CircuitInfo => {
                    let mut flags = GridCell::number(
                        if i % 2 == 0 {
                            "G F S E".into()
                        } else {
                            "F S HS".into()
                        },
                        (i % 16) as i64,
                    );
                    flags.icon = Some(CellIcon::Glyph("◆".into()));
                    flags.hint = tr(
                        "gui.flags.hint",
                        "Guard · Fast · Stable · Exit / Hidden-service directory",
                    );
                    vec![
                        format!(
                            "{}{}",
                            ["NixOS", "torlex", "GermanCraft", "Dusk"][country_index],
                            i + 1
                        )
                        .into(),
                        format!("192.0.{}.{}", 2 + i / 250 % 3, i % 250 + 1).into(),
                        country_cell,
                        GridCell::number(crate::widgets::traffic::bytes(weight as u64), weight),
                        GridCell::number("443".into(), 443),
                        "0.4.8.18".to_owned().into(),
                        GridCell::number(format!("{} ms", 25 + i % 220), (25 + i % 220) as i64),
                        flags,
                    ]
                }
                GridKind::Countries => vec![
                    country_cell,
                    GridCell::number(format!("{}", 2300 + i * 100), (2300 + i * 100) as i64),
                    GridCell::number(format!("{}", 600 + i * 15), (600 + i * 15) as i64),
                ],
                GridKind::Circuits => vec![
                    GridCell::number((i + 1).to_string(), (i + 1) as i64),
                    GridCell {
                        text: if i % 3 == 0 {
                            "Internal".into()
                        } else {
                            "Exit".into()
                        },
                        number: Some((i % 3) as i128),
                        icon: Some(CellIcon::Glyph("◆".into())),
                        ..Default::default()
                    },
                    GridCell::number("6.9 MiB".into(), 7_235_174),
                    GridCell::number("637 KiB".into(), 652_288),
                    GridCell::number((i % 5).to_string(), (i % 5) as i64),
                ],
                GridKind::Streams => vec![
                    format!(
                        "{}.example.org:443",
                        ["www", "cdn", "metrics", "static"][country_index]
                    )
                    .into(),
                    GridCell::number((i % 18 + 1).to_string(), (i % 18 + 1) as i64),
                    GridCell::number("4.7 MiB".into(), 4_928_307),
                    GridCell::number("18.3 KiB".into(), 18_739),
                ],
                GridKind::StreamInfo => vec![
                    format!("127.0.0.1:{}", 12188 + i).into(),
                    "198.51.100.19:443".to_owned().into(),
                    "SOCKS5".to_owned().into(),
                    GridCell::number("4.2 MiB".into(), 4_404_019),
                    GridCell::number("2.4 KiB".into(), 2457),
                ],
            };
            let cells = if kind == GridKind::CircuitInfo {
                cells
                    .into_iter()
                    .enumerate()
                    .filter_map(|(i, cell)| matches!(i, 0 | 1 | 2 | 3 | 6).then_some(cell))
                    .collect()
            } else {
                cells
            };
            GridRow {
                id: format!("{kind:?}-{i}"),
                cells,
            }
        })
        .collect()
}
