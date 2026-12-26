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
                eprintln!("tor-control-panel: {e}");
                std::process::exit(1);
            }
        };
        let lock = match paths.lock_profile() {
            Ok(lock) => lock,
            Err(e) => {
                eprintln!("tor-control-panel: profile \"{}\" is already in use ({e})", paths.profile);
                std::process::exit(1);
            }
        };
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

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_app_id("tor-control-panel")
            .with_inner_size(tcp_gui::app::FULL_SIZE)
            .with_min_inner_size(tcp_gui::app::FULL_SIZE)
            .with_icon(egui::IconData {
                rgba: tcp_gui::tray::icon_rgba(tcp_gui::view_model::ConnectionState::Stopped),
                width: 32,
                height: 32,
            }),
        ..Default::default()
    };
    eframe::run_native(
        &tcp_gui::i18n_shim::tr("105", "Tor Control Panel"),
        options,
        Box::new(move |cc| {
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
            Ok(Box::new(app))
        }),
    )
}
