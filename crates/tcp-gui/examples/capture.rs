//! Capture Main.dfm panel equivalents on a private headless compositor, never the user's display.

use std::{path::PathBuf, sync::mpsc};

use tcp_gui::{App, ui::Panel, view_model::ConnectionState};

struct Capture {
    app: App,
    output: PathBuf,
    step: usize,
    frames: usize,
    waiting: bool,
    completed: mpsc::Receiver<Result<(), String>>,
    sender: mpsc::Sender<Result<(), String>>,
}

const SHOTS: &[(&str, Panel, usize)] = &[
    ("status", Panel::Status, 0),
    ("log", Panel::Log, 0),
    ("circuits", Panel::Circuits, 0),
    ("relays", Panel::Relays, 0),
    ("options-general", Panel::Options, 0),
    ("options-network", Panel::Options, 1),
    ("options-filter", Panel::Options, 2),
    ("options-server", Panel::Options, 3),
    ("options-hidden-services", Panel::Options, 4),
    ("options-lists", Panel::Options, 5),
    ("options-other", Panel::Options, 6),
    ("status-dark", Panel::Status, 0),
    ("connecting", Panel::Status, 0),
    ("compact", Panel::Status, 0),
];

impl eframe::App for Capture {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        if let Ok(result) = self.completed.try_recv() {
            if let Err(error) = result {
                panic!("Screenshot failed: {error}");
            }
            self.step += 1;
            self.frames = 0;
            self.waiting = false;
        }
        if self.step >= SHOTS.len() {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        let (name, panel, tab) = SHOTS[self.step];
        self.app.views.panel = panel;
        self.app.views.options.tab = tab;
        if name == "relays" {
            self.app.views.relays.show_countries = true;
        }
        if name == "options-lists" {
            self.app.views.options.draft.routers.exclude_nodes =
                "{ru},192.0.2.1,198.51.100.0/24".into();
        }
        if name == "status-dark" && !self.app.theme.dark {
            self.app.theme.dark = true;
            self.app.theme.apply(ui.ctx());
        }
        if name == "connecting" {
            self.app.status.state = ConnectionState::Connecting(65);
        }
        if name == "compact" && !self.app.window.compact {
            self.app.window.compact = true;
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::MinInnerSize(egui::vec2(
                    335.0, 100.0,
                )));
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(380.0, 112.0)));
        }
        if name == "compact" {
            ui.allocate_ui(egui::vec2(380.0, 112.0), |ui| self.app.show(ui));
        } else {
            self.app.show(ui);
        }
        self.frames += 1;
        if self.frames > 8 && !self.waiting {
            let path = self.output.join(format!("{name}.png"));
            let sender = self.sender.clone();
            let ctx = ui.ctx().clone();
            self.waiting = true;
            ui.ctx().request_screenshot(move |image| {
                let rgba: Vec<_> = image.pixels().iter().flat_map(|p| p.to_array()).collect();
                let (width, height) = (image.width() as u32, image.height() as u32);
                let (rgba, width, height) = if name == "compact" {
                    let image =
                        image::RgbaImage::from_raw(width, height, rgba).expect("RGBA screenshot");
                    let crop =
                        image::imageops::crop_imm(&image, 0, 0, 380.min(width), 112.min(height))
                            .to_image();
                    let (width, height) = crop.dimensions();
                    (crop.into_raw(), width, height)
                } else {
                    (rgba, width, height)
                };
                let result =
                    image::save_buffer(&path, &rgba, width, height, image::ColorType::Rgba8)
                        .map_err(|e| e.to_string());
                if result.is_ok() {
                    println!("{}", path.display());
                }
                let _ = sender.send(result);
                ctx.request_repaint();
            });
        }
        ui.ctx().request_repaint();
    }
}

fn main() -> eframe::Result<()> {
    assert_eq!(
        std::env::var("TCP_GUI_CAPTURE_HEADLESS").as_deref(),
        Ok("1"),
        "Run this example only inside a private headless compositor."
    );
    let output = std::env::args()
        .nth(1)
        .map_or_else(|| PathBuf::from("docs/screenshots"), PathBuf::from);
    std::fs::create_dir_all(&output).expect("create screenshot directory");
    eframe::run_native(
        "Tor Control Panel — capture",
        eframe::NativeOptions {
            renderer: eframe::Renderer::Glow,
            viewport: egui::ViewportBuilder::default()
                .with_inner_size([950.0, 680.0])
                .with_min_inner_size([335.0, 100.0]),
            persist_window: false,
            ..Default::default()
        },
        Box::new(move |cc| {
            let mut app = App::with_context(&cc.egui_ctx, true);
            app.drain_events(&cc.egui_ctx);
            app.theme.apply(&cc.egui_ctx);
            let (sender, completed) = mpsc::channel();
            Ok(Box::new(Capture {
                app,
                output,
                step: 0,
                frames: 0,
                waiting: false,
                completed,
                sender,
            }))
        }),
    )
}
