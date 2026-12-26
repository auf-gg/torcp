//! Main.dfm shell, Decrease/Increase/UpdateFormSize, MINIMIZE_ON_* and event dispatch.

use std::{
    cell::RefCell,
    collections::VecDeque,
    rc::Rc,
    sync::{Arc, Mutex, PoisonError, mpsc},
    time::{Duration, Instant},
};

use egui::{Context, ViewportCommand, WindowLevel, vec2};
use serde::{Deserialize, Serialize};
use tcp_core::model::SpeedSample;

use crate::{
    demo::DemoSource,
    i18n_shim::tr,
    theme::Theme,
    tray::Tray,
    ui::{
        Panel, ViewState,
        options::{page::Page, spec_types::Bounds},
        panels,
    },
    view_model::{
        AppCommand, AppEvent, ClientStatus, CommandSink, ConnectionState, EventSink, GridKind,
        Update, event_channel,
    },
    widgets::helpers::{ellipsis_label, toggle},
};

/// Width of the menu arrow of a split button (a 16 px `lsMain` arrow).
const ARROW_WIDTH: i16 = 16;

/// `UpdateFormSize`: client size of the full and the compact form.
pub const FULL_SIZE: egui::Vec2 = vec2(800.0, 604.0);
pub const COMPACT_SIZE: egui::Vec2 = vec2(335.0, 91.0);

/// Wayland cannot hide a window: there the window is closed and opened again, while the
/// program goes on in [`App::run_hidden`]. The Linux tray does not need the window thread.
const REOPEN: bool = cfg!(target_os = "linux");

/// Runs the program until it exits, with or without a window.
pub fn run(
    options: impl Fn() -> eframe::NativeOptions,
    create: impl FnOnce(&eframe::CreationContext<'_>) -> App,
) -> eframe::Result<()> {
    /// The window of an [`App`] that outlives it.
    struct Window(Rc<RefCell<Option<App>>>);

    impl eframe::App for Window {
        fn logic(&mut self, ctx: &Context, frame: &mut eframe::Frame) {
            if let Some(app) = self.0.borrow_mut().as_mut() {
                app.logic(ctx, frame);
            }
        }
        fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
            if let Some(app) = self.0.borrow_mut().as_mut() {
                app.ui(ui, frame);
            }
        }
        fn save(&mut self, storage: &mut dyn eframe::Storage) {
            if let Some(app) = self.0.borrow_mut().as_mut() {
                app.save(storage);
            }
        }
    }

    let slot = Rc::new(RefCell::new(None::<App>));
    let mut create = Some(create);
    loop {
        let result = eframe::run_native(
            &tr("105", "Tor Control Panel"),
            options(),
            Box::new(|cc| {
                let mut slot_app = slot.borrow_mut();
                if let Some(app) = slot_app.as_mut() {
                    app.reopen(&cc.egui_ctx);
                } else if let Some(create) = create.take() {
                    let app = slot_app.insert(create(cc));
                    // The tray may be ready already, and the settings are known now.
                    app.drain_events(&cc.egui_ctx);
                    if app.hiding {
                        // The only way not to show the window at all.
                        return Err("the program starts in the tray".into());
                    }
                }
                Ok(Box::new(Window(slot.clone())))
            }),
        );
        let mut app = slot.borrow_mut();
        let Some(app) = app.as_mut() else { return result };
        if app.exiting || !app.hiding {
            app.shutdown();
            return result;
        }
        if !app.run_hidden() {
            app.shutdown();
            return Ok(());
        }
    }
}

/// The free edge of `paLog`, `paCircuits` and `paRouters`.
fn framed(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new().inner_margin(egui::Margin::symmetric(6, 4)).show(ui, add);
}

/// The menu half of a split button, over the whole place.
fn arrow_button(ui: &mut egui::Ui) -> egui::containers::menu::MenuButton<'static> {
    ui.spacing_mut().button_padding.x = 0.0;
    let image = crate::icons::main(ui, crate::icons::main::SORT_DESC);
    let face = egui::Button::image(image).min_size(ui.max_rect().size());
    egui::containers::menu::MenuButton::from_button(face)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[repr(u8)]
pub enum MinimizeOn {
    None = 0,
    All = 1,
    #[default]
    Close = 2,
    Startup = 3,
}

impl MinimizeOn {
    pub fn on_close(self) -> bool {
        matches!(self, Self::All | Self::Close)
    }
    pub fn on_startup(self) -> bool {
        matches!(self, Self::All | Self::Startup)
    }
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowState {
    pub compact: bool,
    pub stay_on_top: bool,
    pub minimize_on: MinimizeOn,
    pub minimize_to_tray: bool,
    /// Persistence hook; compact and expanded modes keep independent desktop positions.
    pub positions: [Option<[f32; 2]>; 2],
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Persisted {
    window: WindowState,
    theme: Theme,
    views: ViewState,
}

/// `miTrafficPeriod` items, in `PLOT_INTERVALS` order.
const TRAFFIC_PERIODS: [tcp_core::settings::CurrentTrafficPeriod; 9] = {
    use tcp_core::settings::CurrentTrafficPeriod as P;
    [
        P::Minute,
        P::FiveMinutes,
        P::FifteenMinutes,
        P::ThirtyMinutes,
        P::Hour,
        P::ThreeHours,
        P::SixHours,
        P::TwelveHours,
        P::Day,
    ]
};

pub struct App {
    pub views: ViewState,
    pub window: WindowState,
    pub status: ClientStatus,
    pub theme: Theme,
    pub samples: VecDeque<SpeedSample>,
    pub notice: Option<String>,
    events: mpsc::Receiver<AppEvent>,
    sink: EventSink,
    commands: Vec<AppCommand>,
    command_sink: Option<Box<dyn CommandSink>>,
    demo: Option<DemoSource>,
    tray: Option<Tray>,
    tray_ready: bool,
    /// Profile paths (logs folder, caches), for menus that open or check files.
    paths: Option<tcp_core::paths::Paths>,
    update: Update,
    /// `miAboutClick` dialog is open.
    about: bool,
    /// The icon that the window shows now.
    shield: Option<crate::icons::Shield>,
    /// `CheckOperationConfirmation` / `ShowMsg(mtQuestion)`: message, the command for
    /// "Yes" and the optional command for "No".
    confirm: Option<(String, AppCommand, Option<AppCommand>)>,
    visible: bool,
    /// [`REOPEN`]: the window is closed, or about to close, because the program hides.
    hiding: bool,
    exiting: bool,
    /// Start of the program, until the tray is ready.
    startup: Option<Instant>,
    /// The open window, for the waker of `sink`; `None` in [`App::run_hidden`].
    shown: Arc<Mutex<Option<Context>>>,
    /// Own the runtime here when adapters start tasks; no GUI work belongs on it.
    _runtime: Option<tokio::runtime::Runtime>,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, demo: bool) -> Self {
        let saved = cc
            .storage
            .and_then(|storage| eframe::get_value::<Persisted>(storage, "tcp-gui"))
            .unwrap_or_default();
        let mut app = Self::with_context(&cc.egui_ctx, demo);
        app.views = saved.views;
        app.window = saved.window;
        app.theme = saved.theme;
        app.theme.apply(&cc.egui_ctx);
        // TCP_NO_TRAY=1 disables the tray (tests, CI, headless compositors).
        if std::env::var_os("TCP_NO_TRAY").is_some() {
            let _ = app.sink.send(AppEvent::TrayReady(false));
        } else {
            app.tray = Some(Tray::new(app.sink.clone()));
        }
        app.resize(&cc.egui_ctx);
        app.apply_stay_on_top(&cc.egui_ctx);
        app
    }

    /// The window was closed by [`App::set_visible`] and opens again.
    fn reopen(&mut self, ctx: &Context) {
        *self.shown.lock().unwrap_or_else(PoisonError::into_inner) = Some(ctx.clone());
        self.hiding = false;
        self.shield = None;
        crate::theme::install_style(ctx);
        self.theme.apply(ctx);
        self.resize(ctx);
        self.apply_stay_on_top(ctx);
    }

    /// Works without a window until it has to open (`true`) or the program exits.
    fn run_hidden(&mut self) -> bool {
        *self.shown.lock().unwrap_or_else(PoisonError::into_inner) = None;
        let ctx = Context::default();
        loop {
            if let Some(demo) = &mut self.demo {
                demo.tick();
            }
            let more = self.drain_events(&ctx);
            self.dispatch(&ctx);
            if self.visible || self.exiting {
                return !self.exiting;
            }
            if self.demo.is_some() {
                std::thread::park_timeout(Duration::from_millis(100));
            } else if !more {
                std::thread::park();
            }
        }
    }

    /// Also usable by offscreen egui harnesses. Does not create windows or GTK objects.
    pub fn with_context(ctx: &Context, demo: bool) -> Self {
        crate::theme::install_style(ctx);
        let shown = Arc::new(Mutex::new(Some(ctx.clone())));
        let (window, thread) = (shown.clone(), std::thread::current());
        let (sink, events) = event_channel(Arc::new(move || {
            // The lock ends here: a repaint request takes the lock of the context.
            let ctx = window.lock().unwrap_or_else(PoisonError::into_inner).clone();
            match ctx {
                Some(ctx) => ctx.request_repaint(),
                None => thread.unpark(),
            }
        }));
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build();
        let (runtime, notice) = match runtime {
            Ok(runtime) => (Some(runtime), None),
            Err(error) => (
                None,
                Some(format!("{}: {error}", tr("247", "Runtime error"))),
            ),
        };
        Self {
            views: ViewState::default(),
            window: WindowState::default(),
            status: ClientStatus::default(),
            theme: Theme::default(),
            samples: VecDeque::new(),
            notice,
            events,
            sink: sink.clone(),
            commands: Vec::new(),
            command_sink: None,
            demo: demo.then(|| DemoSource::new(sink)),
            tray: None,
            tray_ready: false,
            paths: None,
            confirm: None,
            update: Update::Unknown,
            about: false,
            shield: None,
            visible: true,
            hiding: false,
            exiting: false,
            startup: Some(Instant::now()),
            shown,
            _runtime: runtime,
        }
    }

    /// Data lanes supply one asynchronous command adapter and clone the event sink.
    pub fn attach_runtime(&mut self, commands: Box<dyn CommandSink>) -> EventSink {
        self.command_sink = Some(commands);
        self.sink.clone()
    }

    /// Window behaviour comes from the program settings (`MinimizeOnEvent`,
    /// `MinimizeToTray`, `StayOnTop`).
    fn sync_window_from_settings(&mut self, ctx: Option<&Context>) {
        use tcp_core::settings::MinimizeOnEvent;
        let m = &self.views.options.applied.main;
        self.window.minimize_on = match m.minimize_on_event {
            MinimizeOnEvent::Disabled => MinimizeOn::None,
            MinimizeOnEvent::All => MinimizeOn::All,
            MinimizeOnEvent::Close => MinimizeOn::Close,
            MinimizeOnEvent::Startup => MinimizeOn::Startup,
        };
        self.window.minimize_to_tray = m.minimize_to_tray;
        let log = &self.views.options.applied.log;
        self.views.log.limit = if log.use_lines_limit { log.lines_limit.max(1) as usize } else { usize::MAX };
        self.views.log.autoscroll = log.auto_scroll;
        let period = self.views.options.applied.status.current_traffic_period;
        if let Some(index) = TRAFFIC_PERIODS.iter().position(|p| *p == period) {
            self.views.status.graph.period = index;
        }
        self.views.log.word_wrap = log.word_wrap;
        if self.window.stay_on_top != m.stay_on_top {
            self.window.stay_on_top = m.stay_on_top;
            if let Some(ctx) = ctx {
                ctx.send_viewport_cmd(ViewportCommand::WindowLevel(if m.stay_on_top {
                    WindowLevel::AlwaysOnTop
                } else {
                    WindowLevel::Normal
                }));
            }
        }
    }

    /// Header menu changes → settings (saved by the runtime without touching torrc).
    fn store_window_settings(&mut self) {
        use tcp_core::settings::MinimizeOnEvent;
        let event = match self.window.minimize_on {
            MinimizeOn::None => MinimizeOnEvent::Disabled,
            MinimizeOn::All => MinimizeOnEvent::All,
            MinimizeOn::Close => MinimizeOnEvent::Close,
            MinimizeOn::Startup => MinimizeOnEvent::Startup,
        };
        for main in [&mut self.views.options.applied.main, &mut self.views.options.draft.main] {
            main.minimize_on_event = event;
            main.minimize_to_tray = self.window.minimize_to_tray;
            main.stay_on_top = self.window.stay_on_top;
        }
        self.commands.push(AppCommand::SaveUiSettings(Box::new(self.views.options.applied.clone())));
    }

    /// Profile name and settings-driven options panel draft.
    pub fn set_profile(&mut self, paths: &tcp_core::paths::Paths, settings: &tcp_core::settings::Settings) {
        self.status.profile = paths.profile.clone();
        self.paths = Some(paths.clone());
        let _ = crate::ui::options::special::PATHS.set(paths.clone());
        self.views.options.load(settings);
        self.sync_window_from_settings(None);
        self.views.relays.filter = tcp_core::routers::RoutersFilterState::parse(&settings.routers.current_filter);
        self.commands.push(AppCommand::RelaysFilter(self.views.relays.filter.clone()));
    }

    /// Stops tor gracefully and persists settings before the runtime is dropped.
    fn shutdown(&mut self) {
        if let Some(sink) = &self.command_sink {
            sink.shutdown(Duration::from_secs(8));
        }
        if let Some(runtime) = self._runtime.take() {
            runtime.shutdown_timeout(Duration::from_secs(2));
        }
    }

    pub fn event_sink(&self) -> EventSink {
        self.sink.clone()
    }

    /// Handle of the runtime owned by the app (absent only if tokio failed to start).
    pub fn runtime_handle(&self) -> Option<tokio::runtime::Handle> {
        self._runtime.as_ref().map(|r| r.handle().clone())
    }

    /// Returns `true` when events may be left.
    pub fn drain_events(&mut self, ctx: &Context) -> bool {
        // Bound work per frame so a busy runtime cannot starve input and painting.
        let mut drained = 0;
        for _ in 0..8192 {
            let Ok(event) = self.events.try_recv() else {
                break;
            };
            drained += 1;
            match event {
                AppEvent::Status(status) => {
                    if let Some(tray) = &self.tray {
                        tray.update(&status);
                    }
                    self.status = *status;
                }
                AppEvent::Rows {
                    kind,
                    revision,
                    rows,
                } => {
                    let view = match kind {
                        GridKind::Relays => &mut self.views.relays.relays,
                        GridKind::Countries => &mut self.views.relays.countries,
                        GridKind::Circuits => &mut self.views.circuits.circuits,
                        GridKind::CircuitInfo => &mut self.views.circuits.path,
                        GridKind::Streams => &mut self.views.circuits.streams,
                        GridKind::StreamInfo => &mut self.views.circuits.details,
                    };
                    view.replace(rows, revision);
                }
                AppEvent::CircuitDetails(details, totals) => {
                    self.views.circuits.by_circuit = details;
                    self.views.circuits.totals = totals;
                    self.views.circuits.shown = None;
                }
                AppEvent::Traffic(sample) => {
                    self.samples.push_back(sample);
                    while self.samples.len() > 86_400 {
                        self.samples.pop_front();
                    }
                }
                AppEvent::Log(line) => self.views.log.append(line),
                AppEvent::TrayReady(ready) => {
                    self.tray_ready = ready;
                    if ready {
                        if let Some(tray) = &self.tray {
                            tray.update(&self.status);
                        }
                        // The tray host may start after the program when the user logs in.
                        let starting = self.startup.take().is_some_and(|start| start.elapsed().as_secs() < 30);
                        if starting && self.window.minimize_on.on_startup() {
                            self.set_visible(ctx, false);
                        }
                    }
                }
                AppEvent::Command(command) => self.commands.push(command),
                AppEvent::Scan(text) => self.views.relays.scan = text,
                AppEvent::ClearLog => self.views.log.lines.clear(),
                AppEvent::SelectCircuit(id) => {
                    let state = &mut self.views.circuits.circuits.state;
                    state.selected.clear();
                    state.selected.insert(id.clone());
                    state.focus = Some(id);
                }
                AppEvent::NodeMenu(menu) => ctx.data_mut(|d| {
                    d.insert_temp(crate::ui::relays::NODE_MENU.0, *menu);
                }),
                AppEvent::Clipboard { text, note } => {
                    ctx.copy_text(text);
                    self.notice = Some(note);
                }
                AppEvent::GeoIp(geoip) => self.views.proxies.geoip = geoip,
                AppEvent::ExitProxyCheck { key, check } => {
                    self.views.proxies.checks.insert(key, check);
                }
                AppEvent::SettingsChanged(settings) => {
                    let had_changes = self.views.options.changed();
                    self.views.options.applied = (*settings).clone();
                    if !had_changes {
                        self.views.options.draft = *settings;
                    }
                    self.sync_window_from_settings(Some(ctx));
                }
                AppEvent::Update(update) => {
                    if let Update::Available(version) = &update
                        && self.update == Update::Unknown
                    {
                        let text = tr("gui.update.available", "Version %s is available. To install it, open the menu of the gear button.");
                        self.notice = Some(tcp_core::i18n::format_placeholders(&text, &[version]));
                    }
                    self.update = update;
                }
                AppEvent::Error(error) => self.notice = Some(error),
            }
        }
        let more = drained == 8192;
        if more {
            ctx.request_repaint();
        }
        more
    }

    fn dispatch(&mut self, ctx: &Context) {
        for command in std::mem::take(&mut self.commands) {
            match command {
                AppCommand::ToggleVisible => {
                    let minimized = ctx.input(|i| i.viewport().minimized.unwrap_or(false));
                    self.set_visible(ctx, !self.visible || minimized);
                }
                AppCommand::ShowPanel(panel) => {
                    self.views.panel = panel;
                    if self.window.compact {
                        self.window.compact = false;
                        self.resize(ctx);
                    }
                    self.set_visible(ctx, true);
                }
                AppCommand::ApplySettings(settings) => {
                    self.sync_window_from_settings(Some(ctx));
                    crate::i18n_shim::apply_language(settings.main.language);
                    if let Some(sink) = &self.command_sink {
                        sink.send(AppCommand::ApplySettings(settings));
                    }
                }
                AppCommand::Exit => {
                    self.exiting = true;
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                }
                command => {
                    if let Some(demo) = &mut self.demo {
                        demo.command(command);
                    } else if let Some(sink) = &self.command_sink {
                        sink.send(command);
                    } else {
                        self.notice = Some(tr(
                            "gui.runtime.stub",
                            "Runtime not connected yet. Use --demo to preview the interface.",
                        ));
                    }
                }
            }
        }
    }

    fn set_visible(&mut self, ctx: &Context, visible: bool) {
        // Never hide an application the user cannot restore.
        if !visible && !self.tray_ready {
            return;
        }
        self.visible = visible;
        if !REOPEN {
            ctx.send_viewport_cmd(ViewportCommand::Visible(visible));
        } else if !visible {
            self.hiding = true;
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
        if visible {
            ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(ViewportCommand::Focus);
        }
    }

    fn resize(&self, ctx: &Context) {
        let size = if self.window.compact { COMPACT_SIZE } else { FULL_SIZE };
        let (min, max) = (ViewportCommand::MinInnerSize(size), ViewportCommand::MaxInnerSize(size));
        // The least size must never exceed the greatest one, not even between the two.
        let limits = if self.window.compact { [min, max] } else { [max, min] };
        for command in limits {
            ctx.send_viewport_cmd(command);
        }
        ctx.send_viewport_cmd(ViewportCommand::InnerSize(size));
        if let Some([x, y]) = self.window.positions[usize::from(!self.window.compact)] {
            ctx.send_viewport_cmd(ViewportCommand::OuterPosition(egui::pos2(x, y)));
        }
    }

    pub fn show(&mut self, ui: &mut egui::Ui) {
        egui::Frame::central_panel(ui.style()).inner_margin(0).show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            self.header(ui);
            if (self.window.compact || self.views.panel != Panel::Proxies)
                && let Some(list) = self.views.proxies.draft.take()
            {
                // The panel was left while a field was being edited.
                self.store_ui(|s| s.exit_proxies = list.clone(), false);
            }
            if !self.window.compact {
                match self.views.panel {
                    Panel::Proxies => framed(ui, |ui| self.proxies_panel(ui)),
                    Panel::Options => {
                        let views = &mut self.views;
                        if views.options.show(ui, &mut self.theme, &views.relays.countries.rows) {
                            self.commands.push(AppCommand::ApplySettings(Box::new(views.options.applied.clone())));
                        }
                    }
                    Panel::Log => {
                        framed(ui, |ui| self.log_panel(ui));
                    }
                    Panel::Status => {
                        let period = self.views.status.graph.period;
                        panels::status(ui, &mut self.views.status.graph, self.samples.make_contiguous(), &self.status, &self.views.options.applied);
                        if self.views.status.graph.period != period {
                            self.store_traffic_period();
                        }
                    }
                    Panel::Circuits => {
                        let options = &self.views.options.applied.circuits;
                        framed(ui, |ui| panels::circuits(ui, &mut self.views.circuits, options, &mut self.commands));
                    }
                    Panel::Relays => {
                        let before = self.views.options.applied.clone();
                        let mut settings = before.clone();
                        let mut ask = None;
                        framed(ui, |ui| {
                            crate::ui::relays::relays(ui, &mut self.views.relays, &mut settings, &mut ask, &mut self.commands);
                        });
                        if settings != before {
                            self.store_ui(|s| *s = settings.clone(), false);
                        }
                        if let Some((caption, command)) = ask {
                            self.ask_soft(&caption, command);
                        }
                    }
                }
            }
        });
        self.confirm_dialog(ui.ctx());
        self.notice_popup(ui.ctx());
        self.about_dialog(ui.ctx());
        self.dispatch(ui.ctx());
    }

    /// `paButtons`: the controls stand at their Main.dfm places. The compact form cuts the
    /// panel after the icon-only panel buttons.
    fn header(&mut self, ui: &mut egui::Ui) {
        use crate::icons::{self, button};
        let running = self.status.state == ConnectionState::Running;
        let compact = self.window.compact;
        let mut page = Page::new(ui, if compact { COMPACT_SIZE } else { vec2(FULL_SIZE.x, 90.0) });

        // btnChangeCircuit: a split button (bsSplitButton) with the mnChangeCircuit menu.
        let caption = tr("103", "Change circuit").replace(['\r', '\n'], " ");
        let clicked = page.at(Bounds::new(3, 3, 119 - ARROW_WIDTH, 48), running, |ui| {
            let size = ui.max_rect().size();
            let image = icons::button(ui, button::CHANGE_CIRCUIT);
            ui.add_sized(size, egui::Button::image_and_text(image, caption).wrap()).clicked()
        });
        if clicked {
            self.commands.push(AppCommand::ChangeCircuit);
        }
        page.at(Bounds::new(122 - ARROW_WIDTH, 3, ARROW_WIDTH, 48), true, |ui| {
            arrow_button(ui).ui(ui, |ui| self.circuit_menu(ui));
        });

        // btnSwitchTor: the image follows the state (ICON_BUTTONS 0/1/2).
        let (caption, image) = match self.status.state {
            ConnectionState::Stopped => (tr("100", "Start"), button::START),
            ConnectionState::Connecting(percent) => (format!("{} {percent}%", tr("101", "Starting…")), button::CONNECTING),
            ConnectionState::Running => (tr("102", "Stop"), button::STOP),
        };
        let clicked = page.at(Bounds::new(3, 53, 119, 35), true, |ui| {
            let size = ui.max_rect().size();
            let face = egui::Button::image_and_text(icons::button(ui, image), caption).truncate();
            ui.add_sized(size, face).clicked()
        });
        if clicked {
            let stopped = self.status.state == ConnectionState::Stopped;
            self.commands.push(if stopped { AppCommand::Start } else { AppCommand::Stop });
        }

        // lbExitIp, lbExitCountry and imExitFlag.
        let ip = if running { self.status.exit_ip.clone() } else { tr("109", "Not received") };
        let country = if running { self.status.country.clone() } else { tr("110", "Not defined") };
        let width = if compact { 205 } else { 355 };
        page.at(Bounds::new(130, 9, width, 18), true, |ui| {
            ellipsis_label(ui, format!("{}: {ip}", tr("113", "IP address")));
        });
        page.at(Bounds::new(130, 28, width, 18), true, |ui| {
            ui.label(format!("{}:", tr("114", "Country")));
            if running && let Some(flag) = icons::flag(ui.ctx(), &self.status.country_code) {
                ui.add(flag);
            }
            ellipsis_label(ui, country);
        });

        for (i, panel) in Panel::ALL.into_iter().enumerate() {
            let i = i as i16;
            if compact {
                let clicked = page.at(Bounds::new(124 + i * 35, 53, 34, 35), true, |ui| {
                    let size = ui.max_rect().size();
                    let response = ui
                        .add_sized(size, egui::Button::image(icons::button(ui, panel.icon())))
                        .on_hover_text(panel.label());
                    response.context_menu(|ui| self.panel_menu(ui, panel));
                    response.clicked()
                });
                if clicked {
                    self.commands.push(AppCommand::ShowPanel(panel));
                }
                continue;
            }
            // A panel button and its menu arrow take the place of one TSpeedButton. The row
            // is as wide as in Main.dfm with sbStayOnTop and sbDecreaseForm, which stand
            // above it, and has the Proxy button at its end.
            let left = 124 + i * 116;
            let arrow = if panel == Panel::Proxies { 0 } else { ARROW_WIDTH };
            let width = if panel == Panel::Proxies { 797 - left } else { 114 };
            let clicked = page.at(Bounds::new(left, 53, width - arrow, 35), true, |ui| {
                let size = ui.max_rect().size();
                let face = egui::Button::image_and_text(icons::button(ui, panel.icon()), panel.label())
                    .truncate()
                    .selected(self.views.panel == panel);
                let response = ui.add_sized(size, face);
                response.context_menu(|ui| self.panel_menu(ui, panel));
                response.clicked()
            });
            if clicked {
                self.commands.push(AppCommand::ShowPanel(panel));
            }
            if arrow > 0 {
                page.at(Bounds::new(left + width - arrow, 53, arrow, 35), true, |ui| {
                    arrow_button(ui).ui(ui, |ui| self.panel_menu(ui, panel));
                });
            }
        }
        if compact {
            // The compact form has neither sbStayOnTop nor sbDecreaseForm: a panel button
            // enlarges it.
            return;
        }

        // lbScanType and pbScanProgress; the demo banner takes their place.
        let info = if self.demo.is_some() {
            Some(tr("gui.demo.banner", "DEMO · Synthetic data only. No Tor process or network connection is active."))
        } else {
            self.views.relays.scan.clone()
        };
        if let Some(info) = info {
            page.at(Bounds::new(490, 9, 198, 18), true, |ui| {
                ellipsis_label(ui, info);
            });
        }
        page.at(Bounds::new(764, 3, 33, 24), true, |ui| {
            let face = egui::Button::image(icons::menu(ui, icons::menu::SETTINGS)).min_size(ui.max_rect().size());
            egui::containers::menu::MenuButton::from_button(face).ui(ui, |ui| self.settings_menu(ui));
        });
        let on_top = page.at(Bounds::new(694, 3, 33, 24), true, |ui| {
            let size = ui.max_rect().size();
            let face = egui::Button::image(icons::button(ui, button::STAY_ON_TOP)).selected(self.window.stay_on_top);
            ui.add_sized(size, face).on_hover_text(tr("145", "Stay on top")).clicked()
        });
        let decrease = page.at(Bounds::new(729, 3, 33, 24), true, |ui| {
            let size = ui.max_rect().size();
            let face = egui::Button::image(icons::button(ui, button::DECREASE_FORM));
            ui.add_sized(size, face).on_hover_text(tr("328", "Compact mode")).clicked()
        });
        if on_top {
            self.window.stay_on_top = !self.window.stay_on_top;
            self.apply_stay_on_top(ui.ctx());
            self.store_window_settings();
        }
        if decrease {
            self.window.compact = true;
            self.resize(ui.ctx());
        }
    }

    fn apply_stay_on_top(&self, ctx: &Context) {
        let level = if self.window.stay_on_top { WindowLevel::AlwaysOnTop } else { WindowLevel::Normal };
        ctx.send_viewport_cmd(ViewportCommand::WindowLevel(level));
    }

    /// Program settings that are not in the Options panel, and the items of the tray menu.
    fn settings_menu(&mut self, ui: &mut egui::Ui) {
        self.theme.menu(ui);
        ui.separator();
        let before = (self.window.stay_on_top, self.window.minimize_to_tray, self.window.minimize_on);
        if ui.checkbox(&mut self.window.stay_on_top, tr("145", "Stay on top")).changed() {
            self.apply_stay_on_top(ui.ctx());
        }
        ui.add_enabled_ui(self.tray_ready, |ui| {
            ui.checkbox(&mut self.window.minimize_to_tray, tr("610", "Minimize to tray"));
            egui::ComboBox::from_id_salt("minimize-on").selected_text(tr("141", "Minimize on event")).show_ui(ui, |ui| {
                for (mode, text) in [(MinimizeOn::None, "Disabled"), (MinimizeOn::All, "All events"), (MinimizeOn::Close, "Close window"), (MinimizeOn::Startup, "Startup")] {
                    ui.selectable_value(&mut self.window.minimize_on, mode, tr("142", text));
                }
            });
            if ui.button(tr("gui.hide", "Hide to tray")).clicked() {
                self.commands.push(AppCommand::ToggleVisible);
                ui.close();
            }
        });
        if !self.tray_ready {
            ui.small(tr("gui.tray.unavailable", "Tray unavailable — minimizing and closing keep normal desktop behavior."));
        }
        if before != (self.window.stay_on_top, self.window.minimize_to_tray, self.window.minimize_on) {
            self.store_window_settings();
        }
        ui.separator();
        if crate::update::SUPPORTED {
            self.update_item(ui);
        }
        if ui.button(tr("355", "About..")).clicked() {
            self.about = true;
            ui.close();
        }
        if ui.button(tr("319", "Exit")).clicked() {
            self.commands.push(AppCommand::Exit);
        }
    }

    fn update_item(&mut self, ui: &mut egui::Ui) {
        let version = |text: String, version: &String| tcp_core::i18n::format_placeholders(&text, &[version]);
        let (text, command) = match &self.update {
            Update::Unknown => (tr("gui.update.check", "Check for updates"), Some(AppCommand::CheckUpdate)),
            Update::Available(new) => (
                version(tr("gui.update.install", "Install version %s and restart"), new),
                Some(AppCommand::InstallUpdate(new.clone())),
            ),
            Update::Downloading(new, percent) => {
                (format!("{} – {percent}%", version(tr("gui.update.loading", "Downloading version %s"), new)), None)
            }
        };
        if ui.add_enabled(command.is_some(), egui::Button::new(text)).clicked() {
            self.commands.extend(command);
            ui.close();
        }
    }

    fn proxies_panel(&mut self, ui: &mut egui::Ui) {
        let outcome = crate::ui::proxies::show(ui, &mut self.views.proxies, &self.views.options.applied);
        if let Some(list) = outcome.list {
            self.store_ui(|s| s.exit_proxies = list.clone(), false);
        }
        if let Some(on) = outcome.chain {
            self.store_ui(|s| s.network.use_exit_chain = on, true);
        }
        // The check runs on the saved list.
        if let Some(which) = outcome.check {
            self.commands.push(AppCommand::CheckExitProxies(which));
        }
    }

    /// The last message stays above the panel until it is clicked.
    fn notice_popup(&mut self, ctx: &Context) {
        let Some(notice) = &self.notice else { return };
        let area = egui::Area::new(egui::Id::unique("notice"))
            .order(egui::Order::Foreground)
            .anchor(egui::Align2::CENTER_BOTTOM, vec2(0.0, -36.0));
        let clicked = area
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style())
                    .show(ui, |ui| {
                        ui.set_max_width(600.0);
                        let text = egui::RichText::new(notice).color(ui.visuals().warn_fg_color);
                        ui.add(egui::Label::new(text).wrap().selectable(false).sense(egui::Sense::click()))
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .clicked()
                    })
                    .inner
            })
            .inner;
        if clicked {
            self.notice = None;
        }
    }
    /// `mnChangeCircuit`: cache operations, the network scanner, guard reset and the proxy
    /// used to check the exit address.
    fn circuit_menu(&mut self, ui: &mut egui::Ui) {
        use crate::view_model::Maintenance as M;
        use tcp_core::settings::CheckIpProxyType;
        use tcp_tor::control::GuardType;
        let state = self.status.state;
        let running = state == ConnectionState::Running;
        let stopped = state == ConnectionState::Stopped;
        let not_starting = !matches!(state, ConnectionState::Connecting(_));
        let scanning = self.views.relays.scan.is_some();
        let scan_state = not_starting && !scanning;
        let paths = self.paths.clone();
        let exists = |f: &dyn Fn(&tcp_core::paths::Paths) -> bool| paths.as_ref().is_some_and(f);
        let network_cache = exists(&|p| p.network_cache_file.exists());
        let bridges_cache = exists(&|p| p.bridges_cache_file.exists());
        let server_cache = exists(&|p| {
            p.tor_data_dir.join("diff-cache").is_dir()
                || crate::view_model::SERVER_CACHE_FILES.iter().any(|f| p.tor_data_dir.join(f).exists())
        });
        if ui.add_enabled(running, egui::Button::new(tr("103", "Change circuit").replace(['\r', '\n'], " "))).clicked() {
            self.commands.push(AppCommand::ChangeCircuit);
            ui.close();
        }
        ui.separator();
        ui.add_enabled_ui(not_starting, |ui| {
            ui.menu_button(tr("478", "Cache operations"), |ui| {
                let bridges = scan_state && stopped && bridges_cache;
                let items: [(&str, &str, M, bool); 8] = [
                    ("283", "Clear DNS Cache", M::ClearDnsCache, running),
                    ("480", "Clear server cache", M::ClearServerCache, stopped && server_cache),
                    ("481", "Clear unnecessary bridges cache", M::ClearBridgesCache { all: false }, bridges),
                    ("482", "Clear all bridges cache", M::ClearBridgesCache { all: true }, bridges),
                    ("483", "Clear ping requests cache", M::ClearPingCache, scan_state && network_cache),
                    ("484", "Clear node reachability cache", M::ClearAliveCache, scan_state && network_cache),
                    ("485", "Clear unused network cache", M::ClearUnusedNetworkCache, scan_state && network_cache),
                    ("486", "Reset nodes scan schedule", M::ResetScannerSchedule, scan_state),
                ];
                for (i, (id, text, op, enabled)) in items.into_iter().enumerate() {
                    if i == 2 || i == 4 || i == 7 {
                        ui.separator();
                    }
                    let caption = tr(id, text);
                    if ui.add_enabled(enabled, egui::Button::new(caption.clone())).clicked() {
                        self.ask(&caption, AppCommand::Maintenance(op));
                        ui.close();
                    }
                }
            });
            ui.menu_button(tr("488", "Start the network scanner"), |ui| {
                let before = self.views.options.applied.scanner.clone();
                let mut scanner = before.clone();
                crate::ui::relays::scan_menu(ui, &mut scanner, scanning, &[], &mut self.commands);
                if scanner != before {
                    self.store_ui(|s| s.scanner = scanner.clone(), false);
                }
            });
            ui.menu_button(tr("496", "Reset guard nodes"), |ui| {
                for (id, text, kind) in [
                    ("497", "All guard nodes", GuardType::All),
                    ("498", "Bridge nodes", GuardType::Bridges),
                    ("499", "Selected entry nodes", GuardType::Restricted),
                    ("500", "Default entry nodes", GuardType::Default),
                ] {
                    if ui.button(tr(id, text)).clicked() {
                        let restart = if running { format!("{}. ", tr("164", "This operation requires restarting Tor")) } else { String::new() };
                        let text = tcp_core::i18n::format_placeholders(&tr("346", "Frequent change of guard nodes can help attackers to detect you. %sDo you want to continue?"), &[&restart]);
                        self.confirm = Some((text, AppCommand::Maintenance(M::ResetGuards(kind)), None));
                        ui.close();
                    }
                }
            });
            ui.menu_button(tr("597", "Proxy to check IP address"), |ui| {
                let n = &self.views.options.applied.network;
                let socks = n.use_socks || n.use_exit_chain;
                let http = n.use_http_tunnel;
                let mut choice = n.check_ip_proxy_type;
                ui.radio_value(&mut choice, CheckIpProxyType::Auto, tr("598", "Auto"));
                ui.add_enabled_ui(socks, |ui| ui.radio_value(&mut choice, CheckIpProxyType::Socks, tr("225", "SOCKS proxy")));
                ui.add_enabled_ui(http, |ui| ui.radio_value(&mut choice, CheckIpProxyType::Http, tr("593", "HTTP proxy")));
                if choice != n.check_ip_proxy_type {
                    self.store_ui(|s| s.network.check_ip_proxy_type = choice, false);
                }
            });
        });
    }

    /// `SelectTrafficPeriod` → `Status/CurrentTrafficPeriod`.
    fn store_traffic_period(&mut self) {
        let period = TRAFFIC_PERIODS[self.views.status.graph.period.min(TRAFFIC_PERIODS.len() - 1)];
        self.store_ui(|s| s.status.current_traffic_period = period, false);
    }

    /// `miCircuitOptions`: what the Circuits panel shows and how often it refreshes.
    fn circuit_options_menu(&mut self, ui: &mut egui::Ui) {
        let before = self.views.options.applied.circuits.clone();
        let mut c = before.clone();
        ui.menu_button(tr("107", "Settings"), |ui| {
            ui.checkbox(&mut self.views.circuits.circuits.state.scroll_top_on_sort, tr("160", "Scroll to top on sort"));
            ui.checkbox(&mut c.select_exit_circuit_when_it_changes, tr("533", "Select exit circuit when it changes"));
            ui.separator();
            ui.checkbox(&mut c.show_circuits_traffic, tr("534", "Show circuits traffic"));
            ui.checkbox(&mut c.show_streams_traffic, tr("535", "Show connections traffic"));
            ui.checkbox(&mut c.show_streams_info, tr("536", "Show connections details"));
            ui.separator();
            ui.checkbox(&mut c.circuits_show_flags_hint, tr("568", "Show flag hints on mouse hover"));
            ui.checkbox(&mut c.show_port_along_with_ip, tr("611", "Show port along with relay IP address"));
            ui.menu_button(tr("537", "Update rate"), |ui| {
                for (ms, id, text) in [(500, "538", "High"), (1000, "539", "Normal"), (4000, "540", "Low"), (0, "541", "Update manually")] {
                    ui.radio_value(&mut c.update_interval, ms, tr(id, text));
                }
            });
        });
        if c != before {
            self.store_ui(|s| s.circuits = c.clone(), false);
        }
    }

    /// `mnRouters`: reset filters, options and clearing the node lists.
    fn relays_menu(&mut self, ui: &mut egui::Ui) {
        use crate::view_model::ClearLists;
        use tcp_core::model::NodeTypes;
        if ui.button(tr("563", "Reset filters")).clicked() {
            // miRtResetFilter: back to Routers/DefaultFilter.
            self.views.relays.filter =
                tcp_core::routers::RoutersFilterState::parse(&self.views.options.applied.routers.default_filter);
            self.commands.push(AppCommand::RelaysFilter(self.views.relays.filter.clone()));
            ui.close();
        }
        ui.checkbox(&mut self.views.relays.show_countries, tr("526", "Country filter"));
        let before = self.views.options.applied.routers.clone();
        let mut r = before.clone();
        ui.menu_button(tr("107", "Settings"), |ui| {
            ui.checkbox(&mut self.views.relays.relays.state.scroll_top_on_sort, tr("160", "Scroll to top on sort"));
            ui.checkbox(&mut r.routers_show_flags_hint, tr("568", "Show flag hints on mouse hover"));
            ui.checkbox(&mut r.load_cached_routers_on_startup, tr("569", "Load relays from cache on startup"));
            ui.checkbox(&mut r.disable_selection_un_suitable_as_bridge, tr("570", "Prevent selection of unsuitable nodes as a bridge"));
            ui.menu_button(tr("571", "Convert IP, CIDR and country codes to hashes"), |ui| {
                ui.checkbox(&mut r.enable_convert_nodes_on_incorrect_clear, tr("572", "When clearing the incorrect nodes"));
                ui.checkbox(&mut r.enable_convert_nodes_on_add_to_nodes_list, tr("573", "When adding to the node list"));
                ui.checkbox(&mut r.enable_convert_nodes_on_remove_from_nodes_list, tr("574", "When deleting from the node list"));
                ui.separator();
                ui.checkbox(&mut r.convert_ip_nodes, tr("575", "Convert IP addresses"));
                ui.checkbox(&mut r.convert_cidr_nodes, tr("576", "Convert CIDR ranges"));
                ui.checkbox(&mut r.convert_country_nodes, tr("577", "Convert country codes"));
                ui.separator();
                ui.checkbox(&mut r.ignore_convert_exclude_nodes, tr("578", "Ignore the list of excluded nodes"));
                ui.checkbox(&mut r.avoid_adding_incorrect_nodes, tr("579", "Avoid adding incorrect nodes"));
            });
            ui.menu_button(tr("580", "Disable filters on event"), |ui| {
                ui.checkbox(&mut r.disable_filters_on_user_query, tr("581", "Sending a user query"));
                ui.checkbox(&mut r.disable_filters_on_authority_or_bridge, tr("582", "Choosing Bridges or Authority nodes"));
            });
        });
        if ui.button(tr("583", "Save as Default filter")).clicked() {
            r.default_filter = self.views.relays.filter.encode();
            ui.close();
        }
        if r != before {
            self.store_ui(|s| s.routers = r.clone(), false);
        }
        let busy = matches!(self.status.state, ConnectionState::Connecting(_));
        ui.add_enabled_ui(!busy, |ui| {
            ui.menu_button(tr("278", "Clear"), |ui| {
                for (i, (id, text, what)) in [
                    ("288", "Entry", ClearLists::Types(NodeTypes::ENTRY)),
                    ("289", "Middle", ClearLists::Types(NodeTypes::MIDDLE)),
                    ("290", "Exit", ClearLists::Types(NodeTypes::EXIT)),
                    ("287", "Excluded", ClearLists::Types(NodeTypes::EXCLUDE)),
                    ("584", "All favorites", ClearLists::Types(NodeTypes::FAVORITES)),
                    ("585", "Incorrect nodes", ClearLists::Incorrect),
                    ("586", "Missing from the consensus", ClearLists::Absent { preserve_excludes: true }),
                ]
                .into_iter()
                .enumerate()
                {
                    if i == 4 || i == 5 {
                        ui.separator();
                    }
                    if ui.button(tr(id, text)).clicked() {
                        if let ClearLists::Absent { .. } = what {
                            // ShowMsg('358'): Yes keeps the excluded nodes.
                            let text = tr("358", "Nodes missing from the consensus will be removed from user lists. Ignore the list of excluded nodes?");
                            self.confirm = Some((
                                text,
                                AppCommand::ClearLists(ClearLists::Absent { preserve_excludes: true }),
                                Some(AppCommand::ClearLists(ClearLists::Absent { preserve_excludes: false })),
                            ));
                        } else {
                            self.commands.push(AppCommand::ClearLists(what));
                        }
                        ui.close();
                    }
                }
            });
        });
    }

    /// `CheckOperationConfirmation`: "Do you really want to …? It cannot be undone."
    fn ask(&mut self, operation: &str, command: AppCommand) {
        let text = tcp_core::i18n::format_placeholders(
            &tr("405", "Do you really want to: \"%s\"?\n\nThe selected action cannot be undone!"),
            &[&operation],
        );
        self.confirm = Some((text, command, None));
    }

    /// `CheckOperationConfirmation(…, NoCancel = False)`: "Do you really want to …?"
    fn ask_soft(&mut self, operation: &str, command: AppCommand) {
        let text = tcp_core::i18n::format_placeholders(&tr("608", "Do you really want to: \"%s\"?"), &[&operation]);
        self.confirm = Some((text, command, None));
    }

    /// `miAboutClick`: name, version, authors (and translator), license.
    fn about_dialog(&mut self, ctx: &Context) {
        if !self.about {
            return;
        }
        let translator = tr("Translator", "");
        let copyright = if translator.is_empty() {
            "Copyright © 2020-2026, abysshint & contributors".to_owned()
        } else {
            format!("Copyright © 2020-2026, abysshint & contributors\n\n{translator}")
        };
        let version = env!("CARGO_PKG_VERSION");
        let text = tcp_core::i18n::format_placeholders(
            &tr("356", "%s, version: %s\r\n\r\n%s\r\n\r\n\r\n\r\n%s\r\n\r\n"),
            &[&"Tor Control Panel", &version, &copyright, &tr("357", "This program is free software and is distributed under the MIT license.")],
        );
        // Paragraphs: name+version, copyright, "Windows GUI client", license, GitHub question.
        let parts: Vec<&str> = text.split("\r\n\r\n").collect();
        let text = if parts.len() == 5 { [parts[0], parts[1], parts[3]].join("\n\n") } else { text.replace("\r\n", "\n") };
        let modal = egui::Modal::new(egui::Id::unique("about")).show(ctx, |ui| {
            ui.set_max_width(420.0);
            ui.heading(tr("355", "About..").trim_end_matches('.'));
            ui.add_space(6.0);
            ui.label(text);
            ui.add_space(8.0);
            ui.button("OK").clicked()
        });
        if modal.inner || modal.should_close() {
            self.about = false;
        }
    }

    fn confirm_dialog(&mut self, ctx: &Context) {
        let Some((text, _, _)) = &self.confirm else { return };
        let text = text.replace("\r\n", "\n");
        let mut answer = None;
        let modal = egui::Modal::new(egui::Id::unique("confirm")).show(ctx, |ui| {
            ui.set_max_width(420.0);
            ui.label(text);
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.button(tr("gui.yes", "Yes")).clicked() {
                    answer = Some(true);
                }
                if ui.button(tr("gui.no", "No")).clicked() {
                    answer = Some(false);
                }
            });
        });
        if modal.should_close() && answer.is_none() {
            answer = Some(false);
        }
        if let Some(yes) = answer
            && let Some((_, on_yes, on_no)) = self.confirm.take()
        {
            if yes {
                self.commands.push(on_yes);
            } else if let Some(on_no) = on_no {
                self.commands.push(on_no);
            }
        }
    }

    /// `paLog`: the log with its toolbar (autoscroll, word wrap, lines limit, safe
    /// logging, log level).
    fn log_panel(&mut self, ui: &mut egui::Ui) {
        use tcp_core::settings::LogLevel;
        let before = self.views.options.applied.log.clone();
        let mut log = before.clone();
        use crate::icons::main as icon;
        self.views.log.show_with(ui, |ui| {
            // From the right: udLinesLimit, sbUseLinesLimit, sbSafeLogging, cbxLogLevel.
            let limit = egui::DragValue::new(&mut log.lines_limit).range(1024..=65536);
            ui.add_enabled(log.use_lines_limit, limit);
            toggle(ui, icon::LINES_LIMIT, &mut log.use_lines_limit, &tr("304", "Limit the number of lines"));
            toggle(ui, icon::SAFE_LOGGING, &mut log.safe_logging, &tr("301", "Hide network addresses"));
            let names: Vec<String> = tr("303", "Debug,Info,Notice,Warnings,Errors").split(',').map(str::to_owned).collect();
            let levels = [LogLevel::Debug, LogLevel::Info, LogLevel::Notice, LogLevel::Warn, LogLevel::Err];
            let index = levels.iter().position(|l| *l == log.log_level).unwrap_or(2);
            egui::ComboBox::from_id_salt("log-level")
                .width(112.0)
                .selected_text(names.get(index).cloned().unwrap_or_default())
                .show_ui(ui, |ui| {
                    for (level, name) in levels.iter().zip(&names) {
                        ui.selectable_value(&mut log.log_level, *level, name);
                    }
                });
            ui.label(tr("302", "Level"));
        });
        log.auto_scroll = self.views.log.autoscroll;
        log.word_wrap = self.views.log.word_wrap;
        if log != before {
            let torrc = (log.log_level, log.safe_logging) != (before.log_level, before.safe_logging);
            self.store_log_settings(log, torrc);
        }
    }

    /// `mnLog` → `miLogOptions`.
    fn log_menu(&mut self, ui: &mut egui::Ui) {
        use tcp_core::i18n::TimeUnit;
        use tcp_core::settings::{LogAutoDelType as Del, SeparateType};
        let before = self.views.options.applied.log.clone();
        let mut log = before.clone();
        ui.checkbox(&mut log.write_log_file, tr("292", "Write to file"));
        ui.checkbox(&mut log.auto_clear, tr("293", "Clear at every start"));
        ui.menu_button(tr("511", "Splitting the log file"), |ui| {
            for (kind, id, text) in [
                (SeparateType::None, "512", "Do not split"),
                (SeparateType::Month, "513", "By month"),
                (SeparateType::Week, "630", "By week"),
                (SeparateType::Day, "514", "By days"),
            ] {
                ui.radio_value(&mut log.separate_type, kind, tr(id, text));
            }
        });
        ui.menu_button(tr("622", "Automatic deletion of logs"), |ui| {
            ui.radio_value(&mut log.log_auto_del_type, Del::Never, tr("623", "Never"));
            ui.radio_value(&mut log.log_auto_del_type, Del::Startup, tr("624", "At every start"));
            ui.menu_button(tr("625", "Older than..."), |ui| {
                let lang = tcp_core::i18n::current();
                for (kind, n, unit) in [
                    (Del::Day, 1, TimeUnit::Day),
                    (Del::ThreeDays, 3, TimeUnit::Day),
                    (Del::Week, 1, TimeUnit::Week),
                    (Del::TwoWeeks, 2, TimeUnit::Week),
                    (Del::Month, 1, TimeUnit::Month),
                    (Del::ThreeMonths, 3, TimeUnit::Month),
                    (Del::SixMonths, 6, TimeUnit::Month),
                    (Del::Year, 1, TimeUnit::Year),
                ] {
                    ui.radio_value(&mut log.log_auto_del_type, kind, lang.translate_time(n, unit, false));
                }
            });
        });
        ui.separator();
        if let Some(dir) = self.paths.as_ref().map(|p| p.logs_dir.clone()) {
            if ui.button(tr("308", "Open log file")).clicked() {
                let file = tcp_core::format::get_log_file_name(&dir, log.separate_type.delphi_index());
                if let Err(e) = crate::shell::open_path(&file) {
                    self.notice = Some(e.to_string());
                }
                ui.close();
            }
            if ui.button(tr("601", "Go to logs folder")).clicked() {
                let _ = std::fs::create_dir_all(&dir);
                if let Err(e) = crate::shell::open_path(&dir) {
                    self.notice = Some(e.to_string());
                }
                ui.close();
            }
        }
        if log != before {
            self.store_log_settings(log, false);
        }
    }

    /// Log options changed outside the Options panel. Tor options (level, safe logging)
    /// go through a normal apply (torrc + reload, as Delphi's `SETCONF`); the rest is
    /// saved as interface settings.
    fn store_log_settings(&mut self, log: tcp_core::settings::LogSettings, torrc: bool) {
        self.store_ui(|s| s.log = log.clone(), torrc);
    }

    /// Applies `edit` to the applied settings and the Options draft, then saves it as
    /// interface settings or, for tor options, through a normal apply.
    fn store_ui(&mut self, edit: impl Fn(&mut tcp_core::settings::Settings), torrc: bool) {
        edit(&mut self.views.options.applied);
        edit(&mut self.views.options.draft);
        self.sync_window_from_settings(None);
        let settings = Box::new(self.views.options.applied.clone());
        self.commands.push(if torrc {
            AppCommand::ApplySettings(settings)
        } else {
            AppCommand::SaveUiSettings(settings)
        });
    }

    fn panel_menu(&mut self, ui: &mut egui::Ui, panel: Panel) {
        if ui.button(panel.label()).clicked() {
            self.commands.push(AppCommand::ShowPanel(panel));
            ui.close();
        }
        match panel {
            Panel::Relays => self.relays_menu(ui),
            Panel::Proxies => {}
            Panel::Log => self.log_menu(ui),
            Panel::Status => {
                let graph = &mut self.views.status.graph;
                let period = graph.period;
                graph.menu(ui);
                if graph.period != period {
                    self.store_traffic_period();
                }
                let mut enabled = self.views.options.applied.status.enable_totals_counter;
                ui.menu_button(tr("612", "Traffic counter"), |ui| {
                    if ui.checkbox(&mut enabled, tr("613", "Enable counting")).changed() {
                        self.store_ui(|s| s.status.enable_totals_counter = enabled, false);
                    }
                    if ui.button(tr("487", "Reset traffic counter")).clicked() {
                        self.commands.push(AppCommand::ResetTotals);
                        ui.close();
                    }
                });
            }
            Panel::Options => {
                if ui.button(tr("116", "Cancel changes")).clicked() {
                    self.views.options.draft = self.views.options.applied.clone();
                }
            }
            Panel::Circuits => {
                if ui.button(tr("284", "Refresh")).clicked() {
                    self.commands.push(AppCommand::RefreshCircuits);
                    ui.close();
                }
                ui.separator();
                self.circuit_options_menu(ui);
                let c = &mut self.views.options.applied.circuits;
                let mut mask = c.purpose_filter.0;
                let mut hide = c.hide_circuits_without_streams;
                let mut always = c.always_show_exit_circuit;
                let mut changed = ui.checkbox(&mut hide, tr("531", "Hide circuits without connections")).changed();
                changed |= ui.checkbox(&mut always, tr("532", "Always show last exit circuit")).changed();
                ui.menu_button(tr("526", "Filters"), |ui| {
                    for (bit, id) in crate::runtime::CIRCUIT_CATEGORIES {
                        let mut on = mask & bit != 0;
                        if ui.checkbox(&mut on, tr(id, id)).changed() {
                            mask = if on { mask | bit } else { mask & !bit };
                            changed = true;
                        }
                    }
                    ui.separator();
                    for (all, id, text) in [(true, "368", "Select All"), (false, "369", "Unselect All")] {
                        if ui.button(tr(id, text)).clicked() {
                            mask = if all { crate::runtime::CIRCUIT_CATEGORIES.iter().fold(0, |m, (bit, _)| m | bit) } else { 0 };
                            changed = true;
                        }
                    }
                });
                if changed {
                    c.purpose_filter = tcp_core::settings::SettingMask(mask);
                    c.hide_circuits_without_streams = hide;
                    c.always_show_exit_circuit = always;
                    let d = &mut self.views.options.draft.circuits;
                    d.purpose_filter = tcp_core::settings::SettingMask(mask);
                    d.hide_circuits_without_streams = hide;
                    d.always_show_exit_circuit = always;
                    self.commands.push(AppCommand::CircuitsView {
                        purpose_filter: mask,
                        hide_without_streams: hide,
                        always_show_exit: always,
                    });
                }
            }
        }
    }
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        if let Some(demo) = &mut self.demo {
            demo.tick();
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        self.drain_events(ctx);
        self.dispatch(ctx);
        let (close, minimized, outer) = ctx.input(|i| {
            (
                i.viewport().close_requested(),
                i.viewport().minimized.unwrap_or(false),
                i.viewport().outer_rect,
            )
        });
        if let Some(rect) = outer {
            self.window.positions[usize::from(!self.window.compact)] =
                Some([rect.left(), rect.top()]);
        }
        if !self.exiting && !self.hiding && close && self.tray_ready && self.window.minimize_on.on_close() {
            if REOPEN {
                self.hiding = true;
                self.visible = false;
            } else {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                self.set_visible(ctx, false);
            }
        }
        if minimized && self.window.minimize_to_tray && self.tray_ready && self.visible {
            self.set_visible(ctx, false);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let shield = crate::icons::Shield::of(&self.status);
        if self.shield != Some(shield) {
            self.shield = Some(shield);
            crate::shell::set_window_icon(ui.ctx(), frame, shield);
        }
        self.show(ui);
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        let saved = Persisted {
            window: std::mem::take(&mut self.window),
            theme: std::mem::take(&mut self.theme),
            views: std::mem::take(&mut self.views),
        };
        eframe::set_value(storage, "tcp-gui", &saved);
        self.window = saved.window;
        self.theme = saved.theme;
        self.views = saved.views;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn minimize_rules_match_delphi() {
        assert!(!MinimizeOn::None.on_close() && !MinimizeOn::None.on_startup());
        assert!(MinimizeOn::All.on_close() && MinimizeOn::All.on_startup());
        assert!(MinimizeOn::Close.on_close() && !MinimizeOn::Close.on_startup());
        assert!(!MinimizeOn::Startup.on_close() && MinimizeOn::Startup.on_startup());
    }

    #[test]
    fn cannot_hide_without_working_tray() {
        let ctx = Context::default();
        let mut app = App::with_context(&ctx, false);
        app.set_visible(&ctx, false);
        assert!(app.visible);
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn hidden_program_waits_for_the_tray() {
        let ctx = Context::default();
        let mut app = App::with_context(&ctx, false);
        app.sink.send(AppEvent::TrayReady(true));
        app.sink.send(AppEvent::Command(AppCommand::ToggleVisible));
        app.drain_events(&ctx);
        app.dispatch(&ctx);
        assert!(app.hiding && !app.visible);

        let send_later = |sink: EventSink, command| {
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(50));
                sink.send(AppEvent::Command(command))
            });
        };
        send_later(app.sink.clone(), AppCommand::ToggleVisible);
        assert!(app.run_hidden());
        app.reopen(&ctx);
        assert!(app.visible && !app.hiding);

        app.set_visible(&ctx, false);
        send_later(app.sink.clone(), AppCommand::Exit);
        assert!(!app.run_hidden());
    }

    #[test]
    fn draining_a_full_frame_does_not_discard_the_next_event() {
        let ctx = Context::default();
        let mut app = App::with_context(&ctx, false);
        for i in 0..8193 {
            assert!(app.sink.send(AppEvent::Error(i.to_string())));
        }
        app.drain_events(&ctx);
        assert_eq!(app.notice.as_deref(), Some("8191"));
        app.drain_events(&ctx);
        assert_eq!(app.notice.as_deref(), Some("8192"));
    }
}
