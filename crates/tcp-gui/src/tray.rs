//! Main.mnTray/miSwitchTor/miChangeCircuit: GTK stays exclusively on its own Linux thread.

use crate::{
    icons::Shield,
    view_model::{ClientStatus, ConnectionState, EventSink},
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

#[cfg(feature = "tray")]
mod enabled {
    use super::*;
    use crate::{
        i18n_shim::tr,
        ui::Panel,
        view_model::{AppCommand, AppEvent},
    };
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    use tray_icon::{
        Icon, TrayIcon, TrayIconBuilder,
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
            let change = MenuItem::new(tr("103", "Change circuit"), false, None);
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

    /// `org.kde.StatusNotifierWatcher` has an owner on the session bus (a tray host runs).
    #[cfg(target_os = "linux")]
    fn status_notifier_available() -> bool {
        use gtk::gio;
        use gtk::glib::{self, variant::ToVariant};
        let Ok(bus) = gio::bus_get_sync(gio::BusType::Session, None::<&gio::Cancellable>) else {
            return false;
        };
        bus.call_sync(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
            "NameHasOwner",
            Some(&("org.kde.StatusNotifierWatcher",).to_variant()),
            Some(glib::VariantTy::new("(b)").expect("valid type string")),
            gio::DBusCallFlags::NONE,
            1000,
            None::<&gio::Cancellable>,
        )
        .ok()
        .and_then(|reply| reply.get::<(bool,)>())
        .is_some_and(|(owned,)| owned)
    }

    #[cfg(target_os = "linux")]
    pub struct Tray {
        sender: std::sync::mpsc::Sender<TrayState>,
    }

    #[cfg(target_os = "linux")]
    impl Tray {
        pub fn new(sink: EventSink) -> Self {
            let (sender, receiver) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                if let Err(error) = gtk::init() {
                    let _ = sink.send(AppEvent::Error(format!("Tray unavailable: {error}")));
                    let _ = sink.send(AppEvent::TrayReady(false));
                    return;
                }
                // Without a StatusNotifier host the icon is invisible: never hide the
                // window into a tray the user cannot see.
                if !status_notifier_available() {
                    let _ = sink.send(AppEvent::TrayReady(false));
                    return;
                }
                let mut tray = match NativeTray::new(sink.clone()) {
                    Ok(tray) => tray,
                    Err(error) => {
                        let _ = sink.send(AppEvent::Error(format!("Tray unavailable: {error}")));
                        let _ = sink.send(AppEvent::TrayReady(false));
                        return;
                    }
                };
                let _ = sink.send(AppEvent::TrayReady(true));
                gtk::glib::timeout_add_local(std::time::Duration::from_millis(50), move || {
                    loop {
                        match receiver.try_recv() {
                            Ok(state) => tray.update(state),
                            Err(std::sync::mpsc::TryRecvError::Empty) => break,
                            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                                gtk::main_quit();
                                return gtk::glib::ControlFlow::Break;
                            }
                        }
                    }
                    gtk::glib::ControlFlow::Continue
                });
                gtk::main();
            });
            Self { sender }
        }
        pub fn update(&self, status: &ClientStatus) {
            let _ = self.sender.send(TrayState::of(status));
        }
    }

    #[cfg(not(target_os = "linux"))]
    pub struct Tray {
        native: std::cell::RefCell<Option<NativeTray>>,
    }

    #[cfg(not(target_os = "linux"))]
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
