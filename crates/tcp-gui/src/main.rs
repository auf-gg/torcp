// Release builds are GUI applications on Windows: no console window next to the panel.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! TorControlPanel.dpr entry point: profile resolution (`--profile=`), single instance per
//! profile, settings/language loading, then the egui shell. `--demo` never starts Tor.

use tcp_core::paths::Paths;
use tcp_core::settings::Settings;

fn main() -> eframe::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();
    let demo = std::env::args().any(|arg| arg == "--demo");

    // Profile + lock (TorControlPanel.dpr: Data\<profile>\ or the per-user dir, lock.tcp).
    let mut profile = None;
    if !demo {
        let paths = match Paths::resolve() {
            Ok(p) => p,
            Err(e) => {
                eprintln!("torcp: {e}");
                std::process::exit(1);
            }
        };
        let lock = match paths.lock_profile() {
            Ok(lock) => lock,
            Err(e) => {
                eprintln!("torcp: profile \"{}\" is already in use ({e})", paths.profile);
                std::process::exit(1);
            }
        };
        if tcp_gui::update::install(&paths) {
            return Ok(());
        }
        let first_run = !paths.settings_file.exists();
        let (mut settings, warnings) = Settings::load(&paths.settings_file).unwrap_or_else(|e| {
            eprintln!("settings.toml: {e}; using defaults");
            (Settings::default(), Vec::new())
        });
        for w in warnings {
            tracing::warn!("settings: {}: {}", w.path, w.message);
        }
        if first_run {
            // Persist the defaults at once, as Delphi creates Settings.ini on first start.
            settings.main.language = tcp_gui::i18n_shim::system_language_locale();
            if let Err(e) = settings.save(&paths.settings_file) {
                eprintln!("settings.toml: {e}");
            }
        }
        tcp_gui::i18n_shim::apply_language(settings.main.language);
        profile = Some((paths, settings, lock));
    }

    let options = || eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_app_id("torcp")
            .with_inner_size(tcp_gui::app::FULL_SIZE)
            // Main.dfm: bsSingle without biMaximize. Tiling compositors float a window only
            // when its least and greatest sizes are equal.
            .with_min_inner_size(tcp_gui::app::FULL_SIZE)
            .with_max_inner_size(tcp_gui::app::FULL_SIZE)
            .with_resizable(false)
            .with_maximize_button(false)
            // Empty: no egui icon. `App` sets the shield of the current state.
            .with_icon(egui::IconData::default()),
        ..Default::default()
    };
    let paths = profile.as_ref().map(|(paths, ..)| paths.clone());
    let result = tcp_gui::app::run(options, move |cc| {
        let mut app = tcp_gui::App::new(cc, demo);
        if let Some((paths, settings, lock)) = profile {
            app.set_profile(&paths, &settings);
            if let Some(handle) = app.runtime_handle() {
                let runtime = tcp_gui::runtime::start(&handle, app.event_sink(), paths, settings);
                app.attach_runtime(Box::new(runtime));
            }
            // The profile lock lives as long as the application.
            std::mem::forget(lock);
        }
        app
    });
    if let Some(paths) = paths {
        tcp_gui::update::install_now(&paths);
    }
    result
}
