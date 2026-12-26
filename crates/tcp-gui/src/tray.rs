//! Main.mnTray/miSwitchTor/miChangeCircuit and the left click on the icon, which hides or shows
//! the window. Linux speaks StatusNotifierItem itself: libappindicator opens the menu on a left
//! click and cannot report it.

use crate::{
    icons::Shield,
    view_model::{ClientStatus, ConnectionState, EventSink},
};
#[cfg(feature = "tray")]
use crate::{
    i18n_shim::tr,
    ui::Panel,
    view_model::{AppCommand, AppEvent},
};
#[cfg(feature = "tray")]
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

/// What the tray shows. The progress of the connection does not matter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(not(feature = "tray"), allow(dead_code))]
struct TrayState {
    icon: Shield,
    stopped: bool,
    running: bool,
}

#[cfg_attr(not(feature = "tray"), allow(dead_code))]
impl TrayState {
    fn of(status: &ClientStatus) -> Self {
        Self {
            icon: Shield::of(status),
            stopped: status.state == ConnectionState::Stopped,
            running: status.state == ConnectionState::Running,
        }
    }
}

#[cfg(not(feature = "tray"))]
pub struct Tray;

#[cfg(not(feature = "tray"))]
impl Tray {
    pub fn new(sink: EventSink) -> Self {
        let _ = sink.send(crate::view_model::AppEvent::TrayReady(false));
        Self
    }
    pub fn update(&self, _status: &ClientStatus) {}
}

/// A second click this soon belongs to a double click and does not toggle the window again.
#[cfg(feature = "tray")]
#[derive(Default)]
struct Clicks(Option<std::time::Instant>);

#[cfg(feature = "tray")]
impl Clicks {
    fn click(&mut self, sink: &EventSink) {
        if self.0.is_none_or(|last| last.elapsed().as_millis() > 400) {
            self.0 = Some(std::time::Instant::now());
            let _ = sink.send(AppEvent::Command(AppCommand::ToggleVisible));
        }
    }
}

#[cfg(all(feature = "tray", target_os = "linux"))]
mod enabled {
    use super::*;
    use ksni::{
        MenuItem,
        blocking::{Handle, TrayMethods},
        menu::StandardItem,
    };

    struct Item {
        sink: EventSink,
        state: TrayState,
        clicks: Clicks,
        /// A tray host shows the icon.
        online: Arc<AtomicBool>,
    }

    fn entry(label: String, enabled: bool, command: impl Fn() -> AppCommand + Send + 'static) -> MenuItem<Item> {
        let activate = Box::new(move |item: &mut Item| {
            let _ = item.sink.send(AppEvent::Command(command()));
        });
        // An underscore marks the access key.
        StandardItem { label: label.replace("\r\n", " ").replace('_', "__"), enabled, activate, ..Default::default() }.into()
    }

    impl ksni::Tray for Item {
        fn id(&self) -> String {
            "tor-control-panel".into()
        }

        fn title(&self) -> String {
            tr("105", "Tor Control Panel")
        }

        fn icon_pixmap(&self) -> Vec<ksni::Icon> {
            let mut data = self.state.icon.image(32).into_raw();
            for pixel in data.as_chunks_mut::<4>().0 {
                // RGBA to ARGB.
                pixel.rotate_right(1);
            }
            vec![ksni::Icon { width: 32, height: 32, data }]
        }

        fn tool_tip(&self) -> ksni::ToolTip {
            ksni::ToolTip { title: self.title(), ..Default::default() }
        }

        fn activate(&mut self, _x: i32, _y: i32) {
            self.clicks.click(&self.sink);
        }

        fn menu(&self) -> Vec<MenuItem<Self>> {
            let TrayState { stopped, running, .. } = self.state;
            let switch = if stopped { tr("100", "Start") } else { tr("102", "Stop") };
            let mut menu = vec![
                entry(tr("gui.show.hide", "Show / hide"), true, || AppCommand::ToggleVisible),
                entry(switch, true, move || if stopped { AppCommand::Start } else { AppCommand::Stop }),
                entry(tr("103", "Change circuit"), running, || AppCommand::ChangeCircuit),
                MenuItem::Separator,
            ];
            menu.extend(Panel::ALL.map(|panel| entry(panel.label(), true, move || AppCommand::ShowPanel(panel))));
            menu.extend([MenuItem::Separator, entry(tr("319", "Exit"), true, || AppCommand::Exit)]);
            menu
        }

        fn watcher_online(&self) {
            self.online.store(true, Ordering::Relaxed);
            let _ = self.sink.send(AppEvent::TrayReady(true));
        }

        fn watcher_offline(&self, _reason: ksni::OfflineReason) -> bool {
            self.online.store(false, Ordering::Relaxed);
            let _ = self.sink.send(AppEvent::TrayReady(false));
            // The host may start later than the program, or restart.
            true
        }
    }

    pub struct Tray(Option<Handle<Item>>);

    impl Tray {
        pub fn new(sink: EventSink) -> Self {
            let online = Arc::new(AtomicBool::new(true));
            let state = TrayState { icon: Shield::Stopped, stopped: true, running: false };
            let item = Item { sink: sink.clone(), state, clicks: Clicks::default(), online: online.clone() };
            match item.assume_sni_available(true).spawn() {
                Ok(handle) => {
                    if online.load(Ordering::Relaxed) {
                        let _ = sink.send(AppEvent::TrayReady(true));
                    }
                    Self(Some(handle))
                }
                Err(error) => {
                    tracing::warn!("Tray unavailable: {error}");
                    let _ = sink.send(AppEvent::TrayReady(false));
                    Self(None)
                }
            }
        }

        pub fn update(&self, status: &ClientStatus) {
            if let Some(handle) = &self.0 {
                let state = TrayState::of(status);
                handle.update(|item| item.state = state);
            }
        }
    }
}

#[cfg(all(feature = "tray", not(target_os = "linux")))]
mod enabled {
    use super::*;
    use tray_icon::{
        Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
        menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem},
    };

    struct NativeTray {
        icon: TrayIcon,
        toggle: MenuItem,
        change: MenuItem,
        running: Arc<AtomicBool>,
        last: TrayState,
    }

    impl NativeTray {
        fn new(sink: EventSink) -> Result<Self, Box<dyn std::error::Error>> {
            let menu = Menu::new();
            let show = MenuItem::new(tr("gui.show.hide", "Show / hide"), true, None);
            let toggle = MenuItem::new(tr("100", "Start"), true, None);
            let change = MenuItem::new(tr("103", "Change circuit").replace("\r\n", " "), false, None);
            let exit = MenuItem::new(tr("319", "Exit"), true, None);
            menu.append_items(&[&show, &toggle, &change, &PredefinedMenuItem::separator()])?;
            let mut panel_ids = Vec::new();
            for panel in Panel::ALL {
                let item = MenuItem::new(panel.label(), true, None);
                menu.append(&item)?;
                panel_ids.push((item.id().clone(), panel));
            }
            menu.append_items(&[&PredefinedMenuItem::separator(), &exit])?;
            let (show_id, toggle_id, change_id, exit_id) = (
                show.id().clone(),
                toggle.id().clone(),
                change.id().clone(),
                exit.id().clone(),
            );
            let running = Arc::new(AtomicBool::new(false));
            let active = running.clone();
            let clicks = std::sync::Mutex::new(Clicks::default());
            let click_sink = sink.clone();
            TrayIconEvent::set_event_handler(Some(move |event| {
                if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = event {
                    clicks.lock().unwrap_or_else(std::sync::PoisonError::into_inner).click(&click_sink);
                }
            }));
            MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
                let command = if event.id == show_id {
                    Some(AppCommand::ToggleVisible)
                } else if event.id == toggle_id {
                    Some(if active.load(Ordering::Relaxed) {
                        AppCommand::Stop
                    } else {
                        AppCommand::Start
                    })
                } else if event.id == change_id {
                    Some(AppCommand::ChangeCircuit)
                } else if event.id == exit_id {
                    Some(AppCommand::Exit)
                } else {
                    panel_ids
                        .iter()
                        .find(|(id, _)| *id == event.id)
                        .map(|(_, p)| AppCommand::ShowPanel(*p))
                };
                if let Some(command) = command {
                    let _ = sink.send(AppEvent::Command(command));
                }
            })));
            let icon = TrayIconBuilder::new()
                .with_tooltip(tr("105", "Tor Control Panel"))
                .with_icon(Icon::from_rgba(Shield::Stopped.image(32).into_raw(), 32, 32)?)
                .with_menu(Box::new(menu))
                .with_menu_on_left_click(false)
                .build()?;
            Ok(Self {
                icon,
                toggle,
                change,
                running,
                last: TrayState { icon: Shield::Stopped, stopped: true, running: false },
            })
        }

        fn update(&mut self, state: TrayState) {
            if self.last == state {
                return;
            }
            self.last = state;
            self.running
                .store(!state.stopped, Ordering::Relaxed);
            self.toggle.set_text(if state.stopped {
                tr("100", "Start")
            } else {
                tr("102", "Stop")
            });
            self.change.set_enabled(state.running);
            if let Ok(icon) = Icon::from_rgba(state.icon.image(32).into_raw(), 32, 32)
                && let Err(error) = self.icon.set_icon(Some(icon))
            {
                tracing::warn!("Cannot update tray icon: {error}");
            }
        }
    }

    pub struct Tray {
        native: std::cell::RefCell<Option<NativeTray>>,
    }

    impl Tray {
        pub fn new(sink: EventSink) -> Self {
            let native = match NativeTray::new(sink.clone()) {
                Ok(native) => Some(native),
                Err(error) => {
                    let _ = sink.send(AppEvent::Error(format!("Tray unavailable: {error}")));
                    None
                }
            };
            let _ = sink.send(AppEvent::TrayReady(native.is_some()));
            Self {
                native: std::cell::RefCell::new(native),
            }
        }
        pub fn update(&self, status: &ClientStatus) {
            if let Some(native) = self.native.borrow_mut().as_mut() {
                native.update(TrayState::of(status));
            }
        }
    }
}

#[cfg(feature = "tray")]
pub use enabled::Tray;
