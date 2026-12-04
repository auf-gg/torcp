//! Pure scan scheduling: `TTcp.ScanNetwork` (Main.pas 13402), the "next stage / finish" half
//! of `TTcp.tmScannerTimer` (13510) and `GetScanTypeStr` (13354).
//!
//! The GUI owns one [`ScanSchedule`]. It calls [`ScanSchedule::begin`], starts the scan the
//! returned plan describes, and when the scan's `Finished` event arrives (the Delphi timer's
//! "`Scanner = nil` and `ScanThreads = 0`" condition) calls [`ScanSchedule::on_pass_finished`]
//! which says whether to launch the second stage or what follow-up actions to run. All
//! VCL side effects of the timer (memo cleanup, `ApplyOptions`, `SaveNetworkCache`...)
//! become the flags of [`ScanFinish`] for the caller to execute.

use tcp_core::model::{ScanPurpose, ScanType};

/// `AUTOSCAN_*`: which partial scan the automatic scan performs (`cbxAutoScanType`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AutoScanType {
    #[default]
    Auto,
    NewAndFailed,
    NewAndAlive,
    NewAndBridges,
    New,
}

/// `AUTOSEL_SCAN_*`: when to auto-select routers after an automatic scan.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AutoSelectScan {
    #[default]
    Disabled,
    Any,
    Full,
    Partial,
    New,
}

/// Option values read by the schedule (checkboxes / spin edits of the Delphi form).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScanScheduleSettings {
    /// `cbEnablePingMeasure`.
    pub ping_enabled: bool,
    /// `cbEnableDetectAliveNodes`.
    pub alive_enabled: bool,
    /// `udFullScanInterval` (hours).
    pub full_scan_interval_hours: u32,
    /// `udPartialScanInterval` (hours).
    pub partial_scan_interval_hours: u32,
    /// `udPartialScansCounts`.
    pub partial_scans_count: u32,
    /// `cbxAutoScanType`.
    pub auto_scan_type: AutoScanType,
    /// `cbxAutoSelRoutersAfterScanType`.
    pub auto_select: AutoSelectScan,
}

/// Persisted scan bookkeeping (`LastFullScanDate`, `LastPartialScanDate`,
/// `LastPartialScansCounts`); dates are Unix seconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ScanDates {
    pub last_full: i64,
    pub last_partial: i64,
    pub partial_scans_left: u32,
}

/// `ResetScanData` / partial bookkeeping after an automatic scan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScanDataUpdate {
    /// Both dates = now, partial counter refilled (`ResetScanData`).
    Full,
    /// `LastPartialScanDate := now; Dec(LastPartialScansCounts)`.
    Partial,
}

impl ScanDates {
    /// Applies `update` and returns the new value (the caller then runs `SaveScanData`).
    pub fn apply(self, update: ScanDataUpdate, now: i64, partial_scans_count: u32) -> Self {
        match update {
            ScanDataUpdate::Full => Self {
                last_full: now,
                last_partial: now,
                partial_scans_left: partial_scans_count,
            },
            ScanDataUpdate::Partial => Self {
                last_partial: now,
                partial_scans_left: self.partial_scans_left.saturating_sub(1),
                ..self
            },
        }
    }
}

/// Purpose chosen for an automatic scan (`CurrentAutoScanPurpose` in `ScanNetwork`).
pub fn auto_scan_purpose(now: i64, dates: ScanDates, s: &ScanScheduleSettings) -> ScanPurpose {
    if now
        >= dates
            .last_full
            .saturating_add(i64::from(s.full_scan_interval_hours) * 3600)
    {
        return ScanPurpose::All;
    }
    let mut purpose = ScanPurpose::New;
    if s.auto_scan_type != AutoScanType::New
        && dates.partial_scans_left > 0
        && now
            >= dates
                .last_partial
                .saturating_add(i64::from(s.partial_scan_interval_hours) * 3600)
    {
        purpose = match s.auto_scan_type {
            AutoScanType::Auto => {
                if dates.partial_scans_left.is_multiple_of(3) {
                    ScanPurpose::NewAndFailed
                } else {
                    ScanPurpose::NewAndAlive
                }
            }
            AutoScanType::NewAndFailed => ScanPurpose::NewAndFailed,
            AutoScanType::NewAndAlive => ScanPurpose::NewAndAlive,
            AutoScanType::NewAndBridges => ScanPurpose::NewAndBridges,
            AutoScanType::New => ScanPurpose::New,
        };
    }
    purpose
}

/// What to start for one stage of a scan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScanStartPlan {
    /// `Ping` or `Alive`: the single-pass type for `ScannerConfig::scan_type`.
    pub scan_type: ScanType,
    /// Purpose to build targets with: the concrete automatic purpose for `spAuto`
    /// (`CurrentAutoScanPurpose` overrides `sScanPurpose`), else the requested one.
    pub purpose: ScanPurpose,
    /// User bridge / fallback lists: disable the options UI while scanning
    /// (`SetOptionsEnable(False)`).
    pub lock_options: bool,
}

/// Follow-up actions once the last pass is over (the body of `tmScannerTimer`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ScanFinish {
    /// After an Alive pass over a user list: delete entries whose port is dead from that list
    /// (`DeleteListData`), drop useless cache entries and save the list.
    pub clean_user_list: Option<ScanPurpose>,
    /// After an Alive pass over routers: `CheckBridgesUpdateState` + `CheckFallbackDirsUpdateState`.
    pub check_list_updates: bool,
    /// `SetOptionsEnable(True)` for user-list scans.
    pub unlock_options: bool,
    /// Persist scan dates (`ResetScanData` / partial bookkeeping).
    pub data_update: Option<ScanDataUpdate>,
    /// `NeedUpdate`: something was scanned → reload the consensus.
    pub reload_consensus: bool,
    /// `spNewBridges`: re-enable options if tor is stopped, lock, `ApplyOptions(True)`.
    pub apply_new_bridges: bool,
    /// Automatic scan with auto-select configured: run `RoutersAutoSelect(False)` (+ apply).
    pub auto_select: bool,
    /// `SaveNetworkCache` (only when tor is stopped, as in Delphi).
    pub save_network_cache: bool,
    /// New value of `AutoScanStage` (only meaningful when `Some`).
    pub auto_scan_stage: Option<u8>,
}

/// Decision of [`ScanSchedule::on_pass_finished`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScanStep {
    /// `ScanStage = 2`: start the second (Alive) pass, then call `on_pass_finished` again.
    StartNext(ScanStartPlan),
    /// Everything done; the schedule has been reset (`tmScanner.Enabled := False`).
    Done(ScanFinish),
}

/// Context the GUI supplies when a pass ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PassContext {
    /// Probes of the pass that just ended (`TotalScans`).
    pub total_scans: usize,
    /// `ConnectState <> 0`.
    pub tor_running: bool,
    /// `NewBridgesStage = 0`.
    pub new_bridges_stage_idle: bool,
    pub settings: ScanScheduleSettings,
}

/// State of `ScanStage`, `CurrentScanPurpose`, `CurrentAutoScanPurpose`, `CurrentScanType`,
/// `InitScanType`, `AutoScanStage` and `StopScan`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ScanSchedule {
    stage: u8,
    purpose: ScanPurpose,
    auto_purpose: Option<ScanPurpose>,
    current_type: ScanType,
    init_type: ScanType,
    stop: bool,
    /// `AutoScanStage`: 0 idle, 1 requested by the control thread, 2 scan running,
    /// 3 scan done (waiting for the consensus update). Shared with the control logic.
    pub auto_scan_stage: u8,
}

impl ScanSchedule {
    pub fn new() -> Self {
        Self::default()
    }

    /// `tmScanner.Enabled`: a scan is in progress.
    pub fn is_active(&self) -> bool {
        self.stage > 0
    }

    pub fn current_purpose(&self) -> ScanPurpose {
        self.purpose
    }

    pub fn current_scan_type(&self) -> ScanType {
        self.current_type
    }

    pub fn stopped(&self) -> bool {
        self.stop
    }

    /// `StopScan := True` (the caller also cancels the running [`super::ScannerHandle`]).
    pub fn request_stop(&mut self) {
        self.stop = true;
    }

    /// `TTcp.ScanNetwork`: plan the first stage, or `None` when nothing should start
    /// (no type/purpose, both measurements disabled, or a scan already running).
    pub fn begin(
        &mut self,
        scan_type: ScanType,
        purpose: ScanPurpose,
        s: &ScanScheduleSettings,
        dates: ScanDates,
        now: i64,
    ) -> Option<ScanStartPlan> {
        if scan_type == ScanType::None || purpose == ScanPurpose::None {
            return None;
        }
        if !(s.ping_enabled || s.alive_enabled) || self.is_active() {
            return None;
        }
        let mut scan_type = scan_type;
        self.purpose = purpose;
        self.stage = 1;
        if scan_type == ScanType::Both {
            if s.ping_enabled && s.alive_enabled {
                self.stage = 2;
            } else if s.ping_enabled {
                scan_type = ScanType::Ping;
            } else {
                scan_type = ScanType::Alive;
            }
        }
        if purpose == ScanPurpose::Auto {
            self.auto_purpose = Some(auto_scan_purpose(now, dates, s));
            self.auto_scan_stage = 2;
        } else {
            self.auto_purpose = None;
        }
        self.init_type = scan_type;
        self.stop = false;
        let first = if self.stage == 2 {
            ScanType::Ping
        } else {
            scan_type
        };
        self.current_type = first;
        Some(self.plan(first))
    }

    fn plan(&self, scan_type: ScanType) -> ScanStartPlan {
        ScanStartPlan {
            scan_type,
            purpose: self.auto_purpose.unwrap_or(self.purpose),
            lock_options: matches!(
                self.purpose,
                ScanPurpose::UserBridges | ScanPurpose::UserFallbackDirs
            ),
        }
    }

    /// Called when a pass has completely ended. See [`ScanStep`].
    pub fn on_pass_finished(&mut self, ctx: PassContext) -> ScanStep {
        if self.stage == 2 && !self.stop {
            self.stage = 1;
            self.current_type = ScanType::Alive;
            return ScanStep::StartNext(self.plan(ScanType::Alive));
        }

        let mut f = ScanFinish::default();
        let user_list = matches!(
            self.purpose,
            ScanPurpose::UserBridges | ScanPurpose::UserFallbackDirs
        );
        if self.current_type == ScanType::Alive {
            if user_list {
                f.clean_user_list = Some(self.purpose);
            } else {
                f.check_list_updates = true;
            }
        }
        match self.purpose {
            ScanPurpose::UserBridges | ScanPurpose::UserFallbackDirs => f.unlock_options = true,
            ScanPurpose::All => {
                if self.init_type == ScanType::Both && !self.stop {
                    f.data_update = Some(ScanDataUpdate::Full);
                }
            }
            ScanPurpose::Auto if !self.stop => match self.auto_purpose {
                Some(ScanPurpose::All) => f.data_update = Some(ScanDataUpdate::Full),
                Some(ScanPurpose::New) | None => {}
                Some(_) => f.data_update = Some(ScanDataUpdate::Partial),
            },
            _ => {}
        }

        let need_update = ctx.total_scans > 0 || self.purpose == ScanPurpose::NewBridges;
        if self.auto_scan_stage == 2 {
            f.auto_scan_stage = Some(if ctx.tor_running && need_update { 3 } else { 0 });
        }
        if need_update {
            f.reload_consensus = true;
            match self.purpose {
                ScanPurpose::NewBridges => f.apply_new_bridges = true,
                ScanPurpose::Auto => {
                    f.auto_select = ctx.new_bridges_stage_idle
                        && auto_select_matches(ctx.settings.auto_select, self.auto_purpose)
                }
                _ => {}
            }
            f.save_network_cache = !ctx.tor_running;
        }
        if let Some(stage) = f.auto_scan_stage {
            self.auto_scan_stage = stage;
        }
        self.stage = 0;
        self.purpose = ScanPurpose::None;
        self.auto_purpose = None;
        self.current_type = ScanType::None;
        self.init_type = ScanType::None;
        self.stop = false;
        ScanStep::Done(f)
    }
}

fn auto_select_matches(sel: AutoSelectScan, auto: Option<ScanPurpose>) -> bool {
    let auto = auto.unwrap_or(ScanPurpose::None);
    match sel {
        AutoSelectScan::Disabled => false,
        AutoSelectScan::Any => true,
        AutoSelectScan::Full => auto == ScanPurpose::All,
        AutoSelectScan::Partial => auto != ScanPurpose::New,
        AutoSelectScan::New => auto == ScanPurpose::New,
    }
}

/// String ids of `GetScanTypeStr` (`TransStr` keys): `"382"` ping, `"396"` bridges,
/// `"658"` fallback dirs, `"383"` alive. The Delphi label appends `".."`. `"404"` is the
/// "stopping" label shown after a stop request and `"693"` the progress hint format.
pub fn scan_label_id(scan_type: ScanType, purpose: ScanPurpose) -> Option<&'static str> {
    match scan_type {
        ScanType::Ping => Some("382"),
        ScanType::Alive => Some(match purpose {
            ScanPurpose::UserBridges | ScanPurpose::NewBridges => "396",
            ScanPurpose::UserFallbackDirs => "658",
            _ => "383",
        }),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const H: i64 = 3600;

    fn settings() -> ScanScheduleSettings {
        ScanScheduleSettings {
            ping_enabled: true,
            alive_enabled: true,
            full_scan_interval_hours: 24,
            partial_scan_interval_hours: 6,
            partial_scans_count: 3,
            auto_scan_type: AutoScanType::Auto,
            auto_select: AutoSelectScan::Any,
        }
    }

    fn ctx(total: usize) -> PassContext {
        PassContext {
            total_scans: total,
            tor_running: false,
            new_bridges_stage_idle: true,
            settings: settings(),
        }
    }

    #[test]
    fn auto_purpose_full_when_due() {
        let d = ScanDates {
            last_full: 0,
            last_partial: 0,
            partial_scans_left: 3,
        };
        assert_eq!(auto_scan_purpose(24 * H, d, &settings()), ScanPurpose::All);
    }

    #[test]
    fn auto_purpose_partial_rotation() {
        let mut d = ScanDates {
            last_full: 100 * H,
            last_partial: 100 * H,
            partial_scans_left: 3,
        };
        let now = 107 * H;
        assert_eq!(
            auto_scan_purpose(now, d, &settings()),
            ScanPurpose::NewAndFailed
        );
        d.partial_scans_left = 2;
        assert_eq!(
            auto_scan_purpose(now, d, &settings()),
            ScanPurpose::NewAndAlive
        );
        // interval not elapsed → New
        assert_eq!(auto_scan_purpose(101 * H, d, &settings()), ScanPurpose::New);
        // counter exhausted → New
        d.partial_scans_left = 0;
        assert_eq!(auto_scan_purpose(now, d, &settings()), ScanPurpose::New);
        // fixed types
        let mut s = settings();
        d.partial_scans_left = 1;
        s.auto_scan_type = AutoScanType::NewAndBridges;
        assert_eq!(auto_scan_purpose(now, d, &s), ScanPurpose::NewAndBridges);
        s.auto_scan_type = AutoScanType::New;
        assert_eq!(auto_scan_purpose(now, d, &s), ScanPurpose::New);
    }

    #[test]
    fn dates_apply() {
        let d = ScanDates {
            last_full: 1,
            last_partial: 2,
            partial_scans_left: 1,
        };
        assert_eq!(
            d.apply(ScanDataUpdate::Full, 50, 4),
            ScanDates {
                last_full: 50,
                last_partial: 50,
                partial_scans_left: 4
            }
        );
        let p = d.apply(ScanDataUpdate::Partial, 60, 4);
        assert_eq!(
            (p.last_full, p.last_partial, p.partial_scans_left),
            (1, 60, 0)
        );
        assert_eq!(
            p.apply(ScanDataUpdate::Partial, 70, 4).partial_scans_left,
            0
        );
    }

    #[test]
    fn begin_rejects_invalid_requests() {
        let mut sch = ScanSchedule::new();
        let d = ScanDates::default();
        assert!(
            sch.begin(ScanType::None, ScanPurpose::All, &settings(), d, 0)
                .is_none()
        );
        assert!(
            sch.begin(ScanType::Ping, ScanPurpose::None, &settings(), d, 0)
                .is_none()
        );
        let mut s = settings();
        s.ping_enabled = false;
        s.alive_enabled = false;
        assert!(
            sch.begin(ScanType::Ping, ScanPurpose::All, &s, d, 0)
                .is_none()
        );
        assert!(!sch.is_active());
        assert!(
            sch.begin(ScanType::Ping, ScanPurpose::All, &settings(), d, 0)
                .is_some()
        );
        assert!(
            sch.begin(ScanType::Ping, ScanPurpose::All, &settings(), d, 0)
                .is_none(),
            "busy"
        );
    }

    #[test]
    fn both_runs_two_stages_and_saves_full_dates() {
        let mut sch = ScanSchedule::new();
        let p = sch
            .begin(
                ScanType::Both,
                ScanPurpose::All,
                &settings(),
                ScanDates::default(),
                0,
            )
            .unwrap();
        assert_eq!((p.scan_type, p.purpose), (ScanType::Ping, ScanPurpose::All));
        match sch.on_pass_finished(ctx(10)) {
            ScanStep::StartNext(n) => assert_eq!(n.scan_type, ScanType::Alive),
            other => panic!("{other:?}"),
        }
        match sch.on_pass_finished(ctx(10)) {
            ScanStep::Done(f) => {
                assert_eq!(f.data_update, Some(ScanDataUpdate::Full));
                assert!(f.check_list_updates && f.reload_consensus && f.save_network_cache);
                assert!(f.clean_user_list.is_none() && !f.auto_select);
            }
            other => panic!("{other:?}"),
        }
        assert!(!sch.is_active());
    }

    #[test]
    fn both_with_one_measurement_collapses() {
        let mut s = settings();
        s.ping_enabled = false;
        let mut sch = ScanSchedule::new();
        let p = sch
            .begin(
                ScanType::Both,
                ScanPurpose::New,
                &s,
                ScanDates::default(),
                0,
            )
            .unwrap();
        assert_eq!(p.scan_type, ScanType::Alive);
        assert!(matches!(sch.on_pass_finished(ctx(1)), ScanStep::Done(_)));
    }

    #[test]
    fn stop_skips_second_stage_and_bookkeeping() {
        let mut sch = ScanSchedule::new();
        sch.begin(
            ScanType::Both,
            ScanPurpose::All,
            &settings(),
            ScanDates::default(),
            0,
        );
        sch.request_stop();
        match sch.on_pass_finished(ctx(5)) {
            ScanStep::Done(f) => assert_eq!(f.data_update, None),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn auto_scan_uses_concrete_purpose_and_stage_flow() {
        let mut sch = ScanSchedule::new();
        let d = ScanDates {
            last_full: 0,
            last_partial: 0,
            partial_scans_left: 3,
        };
        let p = sch
            .begin(ScanType::Both, ScanPurpose::Auto, &settings(), d, 25 * H)
            .unwrap();
        assert_eq!(p.purpose, ScanPurpose::All);
        assert_eq!(sch.auto_scan_stage, 2);
        sch.on_pass_finished(ctx(3));
        let mut c = ctx(3);
        c.tor_running = true;
        match sch.on_pass_finished(c) {
            ScanStep::Done(f) => {
                assert_eq!(f.data_update, Some(ScanDataUpdate::Full));
                assert_eq!(f.auto_scan_stage, Some(3));
                assert!(f.auto_select && !f.save_network_cache);
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(sch.auto_scan_stage, 3);
    }

    #[test]
    fn auto_select_rules() {
        use AutoSelectScan::*;
        let all = Some(ScanPurpose::All);
        let new = Some(ScanPurpose::New);
        let part = Some(ScanPurpose::NewAndFailed);
        assert!(!auto_select_matches(Disabled, all));
        assert!(auto_select_matches(Any, new));
        assert!(auto_select_matches(Full, all) && !auto_select_matches(Full, part));
        assert!(auto_select_matches(Partial, part) && !auto_select_matches(Partial, new));
        assert!(auto_select_matches(New, new) && !auto_select_matches(New, all));
    }

    #[test]
    fn user_bridge_scan_cleans_list_and_unlocks() {
        let mut sch = ScanSchedule::new();
        let p = sch
            .begin(
                ScanType::Alive,
                ScanPurpose::UserBridges,
                &settings(),
                ScanDates::default(),
                0,
            )
            .unwrap();
        assert!(p.lock_options);
        match sch.on_pass_finished(ctx(0)) {
            ScanStep::Done(f) => {
                assert_eq!(f.clean_user_list, Some(ScanPurpose::UserBridges));
                assert!(f.unlock_options && !f.check_list_updates && !f.reload_consensus);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn new_bridges_updates_even_without_targets() {
        let mut sch = ScanSchedule::new();
        sch.begin(
            ScanType::Alive,
            ScanPurpose::NewBridges,
            &settings(),
            ScanDates::default(),
            0,
        );
        match sch.on_pass_finished(ctx(0)) {
            ScanStep::Done(f) => assert!(f.apply_new_bridges && f.reload_consensus),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn labels() {
        assert_eq!(scan_label_id(ScanType::Ping, ScanPurpose::All), Some("382"));
        assert_eq!(
            scan_label_id(ScanType::Alive, ScanPurpose::NewBridges),
            Some("396")
        );
        assert_eq!(
            scan_label_id(ScanType::Alive, ScanPurpose::UserFallbackDirs),
            Some("658")
        );
        assert_eq!(
            scan_label_id(ScanType::Alive, ScanPurpose::New),
            Some("383")
        );
        assert_eq!(scan_label_id(ScanType::None, ScanPurpose::New), None);
    }
}
