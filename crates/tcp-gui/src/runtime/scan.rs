//! Scanner orchestration: `ScanStart`/`ScanNetwork`, `tmScannerTimer` (automatic scans),
//! `TScanThread` result handling (`SetPingValue`/`SetPortsValue`), `SaveScanData` and
//! `RoutersAutoSelect` after a scan (`AutoSelRoutersAfterScanType`).

use std::collections::HashSet;
use std::net::IpAddr;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tokio::sync::mpsc;

use tcp_core::model::{NodeTypes, Ping, ScanPurpose, ScanType};
use tcp_core::routers::{AutoSelectOptions, SelectionPriority, UniqueBy};
use tcp_core::settings::{
    AutoScanType as SAutoScanType, AutoSelPriority, AutoSelRoutersAfterScanType, AutoSelUniqueType, Settings,
};
use tcp_tor::scanner::{
    AutoScanType, AutoSelectScan, PassContext, ScanConfig, ScanDataUpdate, ScanDates, ScanEvent,
    ScanFinish, ScanResult, ScanScheduleSettings, ScanStartPlan, ScanStep, ScanTargetList,
    auto_scan_purpose, start_scan,
};

use super::Controller;
use crate::i18n_shim::tr;
use crate::view_model::AppEvent;

/// How often `tmScannerTimer` re-evaluates the automatic scan schedule.
pub(super) const AUTO_SCAN_CHECK: Duration = Duration::from_secs(60);

pub(super) fn now_unix() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

pub(super) fn schedule_settings(s: &Settings) -> ScanScheduleSettings {
    let sc = &s.scanner;
    ScanScheduleSettings {
        ping_enabled: sc.enable_ping_measure,
        alive_enabled: sc.enable_detect_alive_nodes,
        full_scan_interval_hours: sc.full_scan_interval.clamp(0, u32::MAX as i64) as u32,
        partial_scan_interval_hours: sc.partial_scan_interval.clamp(0, u32::MAX as i64) as u32,
        partial_scans_count: sc.partial_scans_counts.clamp(0, u32::MAX as i64) as u32,
        auto_scan_type: match sc.auto_scan_type {
            SAutoScanType::Auto => AutoScanType::Auto,
            SAutoScanType::NewAndFailed => AutoScanType::NewAndFailed,
            SAutoScanType::NewAndAlive => AutoScanType::NewAndAlive,
            SAutoScanType::NewAndBridges => AutoScanType::NewAndBridges,
            SAutoScanType::New => AutoScanType::New,
        },
        auto_select: match sc.auto_sel_routers_after_scan_type {
            AutoSelRoutersAfterScanType::Disabled => AutoSelectScan::Disabled,
            AutoSelRoutersAfterScanType::Any => AutoSelectScan::Any,
            AutoSelRoutersAfterScanType::Full => AutoSelectScan::Full,
            AutoSelRoutersAfterScanType::Partial => AutoSelectScan::Partial,
            AutoSelRoutersAfterScanType::New => AutoSelectScan::New,
        },
    }
}

fn scan_dates(s: &Settings) -> ScanDates {
    ScanDates {
        last_full: s.scanner.last_full_scan_date,
        last_partial: s.scanner.last_partial_scan_date,
        partial_scans_left: s.scanner.last_partial_scans_counts.clamp(0, u32::MAX as i64) as u32,
    }
}

fn scan_config(s: &Settings, plan: ScanStartPlan) -> ScanConfig {
    let sc = &s.scanner;
    let ms = |v: i64| Duration::from_millis(v.clamp(1, 600_000) as u64);
    ScanConfig {
        scan_type: plan.scan_type,
        purpose: plan.purpose,
        max_concurrency: sc.scan_max_thread.clamp(1, 4096) as usize,
        portion_size: sc.scan_portion_size.clamp(1, 65_535) as usize,
        portion_timeout: ms(sc.scan_portion_timeout),
        max_port_attempts: sc.scan_port_attempts.clamp(1, 255) as u8,
        max_ping_attempts: sc.scan_ping_attempts.clamp(1, 255) as u8,
        attempts_delay: ms(sc.delay_between_attempts),
        ping_timeout: ms(sc.scan_ping_timeout),
        port_timeout: ms(sc.scan_port_timeout),
        ..ScanConfig::default()
    }
}

/// Settings → `RoutersAutoSelect` options.
pub(super) fn auto_select_options(s: &Settings) -> AutoSelectOptions {
    let a = &s.auto_sel_nodes;
    let mut enabled = NodeTypes::empty();
    let mask = a.auto_sel_nodes_type.0;
    for (bit, kind) in [
        (1, NodeTypes::ENTRY),
        (2, NodeTypes::MIDDLE),
        (4, NodeTypes::EXIT),
        (8, NodeTypes::FALLBACK_DIR),
    ] {
        if mask & bit != 0 {
            enabled |= kind;
        }
    }
    let reachable: HashSet<u16> = if s.network.use_reachable_addresses {
        tcp_core::apply::parse_ports_list(&s.network.reachable_addresses)
            .iter()
            .flat_map(|t| match t.split_once('-') {
                Some((a, b)) => {
                    let (a, b) = (a.parse().unwrap_or(1), b.parse().unwrap_or(1));
                    (a..=b).collect::<Vec<u16>>()
                }
                None => t.parse().map(|p| vec![p]).unwrap_or_default(),
            })
            .collect()
    } else {
        HashSet::new()
    };
    AutoSelectOptions {
        enabled,
        entry_count: a.auto_sel_entry_count.max(0) as usize,
        middle_count: a.auto_sel_middle_count.max(0) as usize,
        exit_count: a.auto_sel_exit_count.max(0) as usize,
        fallback_dir_count: a.auto_sel_fallback_dir_count.max(0) as usize,
        priority: match a.auto_sel_priority {
            AutoSelPriority::Balanced => SelectionPriority::Balanced,
            AutoSelPriority::Weight => SelectionPriority::Weight,
            AutoSelPriority::Ping => SelectionPriority::Ping,
            AutoSelPriority::Random => SelectionPriority::Random,
        },
        unique: match a.auto_sel_unique_type {
            AutoSelUniqueType::None => UniqueBy::None,
            AutoSelUniqueType::Hash => UniqueBy::Hash,
            AutoSelUniqueType::Ip => UniqueBy::Ipv4,
            AutoSelUniqueType::Cidr24 => UniqueBy::Cidr24,
            AutoSelUniqueType::Cidr16 => UniqueBy::Cidr16,
            AutoSelUniqueType::Cidr8 => UniqueBy::Cidr8,
            AutoSelUniqueType::Country => UniqueBy::Country,
        },
        unique_by_node_type: a.auto_sel_unique_by_node_type,
        min_bandwidth: (a.auto_sel_min_weight.max(0) as u32).saturating_mul(1024),
        max_ping: a.auto_sel_max_ping.clamp(0, u16::MAX as i64) as u16,
        ping_only: a.auto_sel_nodes_with_ping_only,
        stable_only: a.auto_sel_stable_only,
        filter_countries_only: a.auto_sel_filter_countries_only,
        middle_without_directory: a.auto_sel_middle_nodes_without_dir,
        conflux_enabled: s.main.use_conflux != tcp_core::settings::UseConflux::Disabled,
        conflux_only: a.auto_sel_conflux_only,
        fallback_no_limits: a.auto_sel_fallback_dir_no_limit,
        reachable_ports: reachable,
    }
}

impl Controller {
    /// Manual scan from the Relays menu (`StartScannerManual`). `selected` limits
    /// `ScanPurpose::Selected` to those fingerprints.
    pub(super) fn request_scan(&mut self, scan_type: ScanType, purpose: ScanPurpose, selected: Vec<String>) {
        let settings = schedule_settings(&self.settings);
        let dates = scan_dates(&self.settings);
        match self.schedule.begin(scan_type, purpose, &settings, dates, now_unix()) {
            Some(plan) => {
                self.scan_selection = selected.into_iter().collect();
                self.start_pass(plan);
            }
            None => self.notice(tr("gui.scan.busy", "A scan is already running or scanning is disabled")),
        }
    }

    /// `tmScannerTimer`: automatic scans of new/failed/alive relays when tor runs.
    pub(super) fn auto_scan_tick(&mut self) {
        if self.control.is_none()
            || !self.settings.scanner.auto_scan_new_nodes
            || self.schedule.is_active()
            || self.db.routers.is_empty()
        {
            return;
        }
        let settings = schedule_settings(&self.settings);
        let purpose = auto_scan_purpose(now_unix(), scan_dates(&self.settings), &settings);
        if purpose == ScanPurpose::None {
            return;
        }
        if let Some(plan) = self.schedule.begin(ScanType::Both, purpose, &settings, scan_dates(&self.settings), now_unix()) {
            self.start_pass(plan);
        }
    }

    pub(super) fn stop_scan(&mut self) {
        self.schedule.request_stop();
        if let Some(scanner) = &self.scanner {
            scanner.cancel();
        }
    }

    fn start_pass(&mut self, plan: ScanStartPlan) {
        let mut targets = ScanTargetList::new(plan.scan_type);
        for (id, router) in &self.db.routers {
            if plan.purpose == ScanPurpose::Selected && !self.scan_selection.contains(id) {
                continue;
            }
            let Some(ip) = router.ipv4 else { continue };
            let ip = IpAddr::V4(ip);
            let cached = self.db.network_cache.get(&ip);
            let purpose = if plan.purpose == ScanPurpose::Selected { ScanPurpose::All } else { plan.purpose };
            targets.add_router(ip, router.ipv4_port, router.flags, cached, purpose);
        }
        let total = targets.len();
        if total == 0 {
            self.finish_pass(0);
            return;
        }
        let (tx, rx) = mpsc::channel(4096);
        match start_scan(scan_config(&self.settings, plan), targets.into_vec(), tx, self.waker.clone()) {
            Ok(handle) => {
                self.scan_progress = Some(handle.progress());
                self.scanner = Some(handle);
                self.scan_rx = Some(rx);
                self.scan_total = total;
                self.publish_scan_status(Some(0));
            }
            Err(e) => {
                self.notice(format!("{}: {e}", tr("gui.scan.error", "Scanner")));
                self.schedule.request_stop();
            }
        }
    }

    pub(super) fn scan_event(&mut self, event: ScanEvent) {
        match event {
            ScanEvent::Result(result) => self.apply_scan_result(result),
            ScanEvent::Finished(summary) => {
                if let Some(scanner) = self.scanner.take() {
                    // Results dropped by a full channel are replayed from the snapshot.
                    if scanner.take_overflow() {
                        for r in scanner.results_snapshot() {
                            self.apply_scan_result(r);
                        }
                    }
                }
                self.scan_rx = None;
                self.scan_progress = None;
                self.finish_pass(summary.completed);
            }
            ScanEvent::Started { .. } => {}
        }
    }

    fn apply_scan_result(&mut self, result: ScanResult) {
        match result {
            ScanResult::Ping { ip, result } => {
                // TCP-connect RTT is only stored when it is what the user opted into; a
                // missing ICMP permission leaves the ping unmeasured.
                if result.method.is_some() || result.ping == Ping::Dead {
                    let info = self.db.network_cache.entry(ip).or_insert_with(|| {
                        tcp_core::model::GeoIpInfo { country: self.geoip.lookup(ip), ..Default::default() }
                    });
                    info.ping = result.ping;
                }
            }
            ScanResult::Port { ip, port, state } => self.db.set_port_state(ip, port, state),
        }
        self.relays_dirty = true;
    }

    fn finish_pass(&mut self, completed: usize) {
        let ctx = PassContext {
            total_scans: completed,
            tor_running: self.control.is_some(),
            new_bridges_stage_idle: true,
            settings: schedule_settings(&self.settings),
        };
        match self.schedule.on_pass_finished(ctx) {
            ScanStep::StartNext(plan) => self.start_pass(plan),
            ScanStep::Done(finish) => self.scan_done(finish),
        }
    }

    fn scan_done(&mut self, finish: ScanFinish) {
        self.publish_scan_status(None);
        self.scan_selection.clear();
        let _ = self.db.country_totals(false);
        if let Some(update) = finish.data_update {
            let dates = scan_dates(&self.settings).apply(update, now_unix(), schedule_settings(&self.settings).partial_scans_count);
            let sc = &mut self.settings.scanner;
            sc.last_full_scan_date = dates.last_full;
            sc.last_partial_scan_date = dates.last_partial;
            sc.last_partial_scans_counts = i64::from(dates.partial_scans_left);
            if matches!(update, ScanDataUpdate::Full | ScanDataUpdate::Partial) {
                self.save_settings();
            }
        }
        if finish.save_network_cache || self.settings.main.use_network_cache {
            let _ = self.db.save_network_cache(&self.paths.network_cache_file);
        }
        if finish.auto_select {
            self.auto_select_pending = true;
        }
        self.publish_relays();
    }

    /// `RoutersAutoSelect`: refill favourite entry/middle/exit lists from scan data.
    pub(super) async fn auto_select(&mut self) {
        if self.db.routers.is_empty() {
            self.notice(tr("gui.autosel.no_relays", "The relay list is empty"));
            return;
        }
        let options = auto_select_options(&self.settings);
        let selection = self.db.auto_select(&options);
        self.store_node_lists();
        let l = &mut self.settings.lists;
        if options.enabled.contains(NodeTypes::ENTRY) && !selection.entry.is_empty() {
            l.use_favorites_entry = 1;
        }
        if options.enabled.contains(NodeTypes::MIDDLE) && !selection.middle.is_empty() {
            l.use_favorites_middle = 1;
        }
        if options.enabled.contains(NodeTypes::EXIT) && !selection.exit.is_empty() {
            l.use_favorites_exit = 1;
        }
        self.notice(format!(
            "{}: {} / {} / {}",
            tr("gui.autosel.done", "Auto-selected entry / middle / exit nodes"),
            selection.entry.len(),
            selection.middle.len(),
            selection.exit.len()
        ));
        let settings = self.settings.clone();
        self.apply_new_settings(settings).await;
        self.emit(AppEvent::SettingsChanged(Box::new(self.settings.clone())));
    }

    pub(super) fn publish_scan_status(&self, percent: Option<u8>) {
        let text = percent.map(|p| {
            let kind = match self.schedule.current_scan_type() {
                ScanType::Ping => tr("gui.scan.ping", "Measuring ping"),
                _ => tr("gui.scan.alive", "Checking availability"),
            };
            format!("{kind}: {p}% ({})", self.scan_total)
        });
        self.emit(AppEvent::Scan(text));
    }

    pub(super) fn scan_progress_tick(&mut self) {
        let percent = self.scan_progress.as_ref().map(|p| p.borrow().percent());
        if percent.is_some() {
            self.publish_scan_status(percent);
        }
    }
}
