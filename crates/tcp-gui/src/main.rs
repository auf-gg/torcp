//! TorControlPanel.dpr entry point: profile resolution (`--profile=`), single instance per
//! profile, settings/language loading, then the egui shell. `--demo` never starts Tor.

use tcp_core::paths::Paths;
use tcp_core::settings::Settings;

fn language_code(locale: i64) -> &'static str {
    match locale {
        1033 | 2057 => "en",
        1031 => "de",
        1034 | 3082 => "es",
        2052 | 1028 | 3076 => "zh",
        _ => "ru",
    }
}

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
        let (settings, warnings) = Settings::load(&paths.settings_file).unwrap_or_else(|e| {
            eprintln!("settings.toml: {e}; using defaults");
            (Settings::default(), Vec::new())
        });
        for w in warnings {
            tracing::warn!("settings: {}: {}", w.path, w.message);
        }
        if let Ok(lang) = tcp_core::i18n::Lang::select(language_code(settings.main.language), None) {
            tcp_core::i18n::set_language(lang);
        }
        profile = Some((paths, settings, lock));
    }

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_app_id("tor-control-panel")
            .with_inner_size([950.0, 680.0])
            .with_min_inner_size([760.0, 560.0])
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
