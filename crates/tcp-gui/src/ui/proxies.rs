//! The Proxy panel (ExitProxyForm): the exit proxies of the chain application → Tor → proxy →
//! Internet. Any number may be listed, at most one is active.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::Arc;

use egui::{Align, Layout, Ui, vec2};
use egui_extras::{Column, TableBuilder};
use tcp_core::geoip::GeoIpDb;
use tcp_core::model::{DEFAULT_COUNTRY_ID, country_code};
use tcp_core::settings::{ExitProxySettings, Settings};
use tcp_tor::exit_proxy::{ExitProxyInfo, exit_proxy_key, parse_exit_proxy};

use crate::{
    i18n_shim::tr,
    icons,
    view_model::ProxyCheck,
    widgets::helpers::ellipsis_label,
};

const ROW: f32 = 24.0;

#[derive(Default)]
pub struct ProxiesView {
    /// The input line: one or more proxies separated by spaces.
    input: String,
    /// `input` holds what [`add`] did not understand.
    invalid: bool,
    /// The list while one of its fields is being edited.
    pub draft: Option<Vec<ExitProxySettings>>,
    /// Results by [`exit_proxy_key`].
    pub checks: HashMap<String, ProxyCheck>,
    pub geoip: Arc<GeoIpDb>,
}

/// What the user asked for.
#[derive(Default)]
pub struct Outcome {
    pub list: Option<Vec<ExitProxySettings>>,
    /// Turn the local chain port on or off.
    pub chain: Option<bool>,
    /// Check the proxy with this key, or all of them.
    pub check: Option<Option<String>>,
}

pub fn proxy_info(p: &ExitProxySettings) -> ExitProxyInfo {
    ExitProxyInfo {
        host: p.host.trim().trim_start_matches('[').trim_end_matches(']').to_owned(),
        port: p.port.clamp(1, 65535) as u16,
        user: p.user.clone(),
        password: p.password.clone(),
        active: p.active,
    }
}

/// `AddClick` for every proxy in `text`; returns the ones that are not valid. A known proxy
/// only gets the new password. The first proxy of a list becomes the active one.
fn add(list: &mut Vec<ExitProxySettings>, text: &str) -> String {
    let mut invalid = Vec::new();
    for item in text.split_whitespace() {
        let Some(parsed) = parse_exit_proxy(item) else {
            invalid.push(item);
            continue;
        };
        let info = parsed.info;
        let key = exit_proxy_key(&info);
        if let Some(known) = list.iter_mut().find(|p| exit_proxy_key(&proxy_info(p)) == key) {
            known.password = info.password;
            continue;
        }
        let active = !list.iter().any(|p| p.active);
        let (port, user, password) = (info.port.into(), info.user, info.password);
        list.push(ExitProxySettings { host: info.host, port, user, password, active });
    }
    invalid.join(" ")
}

/// Makes `index` the only active proxy, or turns it off when it was active.
fn toggle_active(list: &mut [ExitProxySettings], index: usize) {
    for (i, p) in list.iter_mut().enumerate() {
        p.active = i == index && !p.active;
    }
}

/// The flag of `ip` when its country is known, and the country name.
fn country(ui: &mut Ui, geoip: &GeoIpDb, ip: IpAddr) -> Option<String> {
    let id = geoip.lookup(ip);
    if id == DEFAULT_COUNTRY_ID {
        return None;
    }
    let code = country_code(id);
    let name = tr(code, code);
    if let Some(flag) = icons::flag(ui.ctx(), code) {
        ui.add(flag).on_hover_text(&name);
    }
    Some(name)
}

pub fn show(ui: &mut Ui, view: &mut ProxiesView, settings: &Settings) -> Outcome {
    let mut outcome = Outcome::default();
    let mut list = view.draft.take().unwrap_or_else(|| settings.exit_proxies.clone());
    // Buttons save at once; a text field when it is left.
    let mut save = false;

    let n = &settings.network;
    ui.horizontal(|ui| {
        let mut chain = n.use_exit_chain;
        let caption = format!("{}: {}:{}", tr("731", "Chain port"), n.exit_chain_host, n.exit_chain_port);
        let hint = tr("gui.exit_proxy.hint", "Local SOCKS5 port: application → Tor → selected proxy → Internet. The proxies are listed on the Proxy panel.");
        if ui.checkbox(&mut chain, caption).on_hover_text(hint).changed() {
            outcome.chain = Some(chain);
        }
        let off = !n.use_exit_chain && list.iter().any(|p| p.active);
        let (text, color) = if off {
            (tr("gui.exit_proxy.off", "The port is off: the selected proxy is not in use"), ui.visuals().warn_fg_color)
        } else {
            (tr("gui.exit_proxy.route", "application → Tor → selected proxy → Internet"), ui.visuals().weak_text_color())
        };
        ui.colored_label(color, text);
    });
    ui.horizontal(|ui| {
        let (add_text, check_text) = (tr("gui.exit_proxy.add", "Add"), tr("713", "Check all"));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui.add_enabled(!list.is_empty(), egui::Button::new(check_text)).clicked() {
                save = true;
                outcome.check = Some(None);
            }
            let clicked = ui.add_enabled(!view.input.trim().is_empty(), egui::Button::new(add_text)).clicked();
            let edit = egui::TextEdit::singleline(&mut view.input)
                .hint_text(tr("733", "address:port or address:port:login:password"))
                .desired_width(f32::INFINITY);
            let response = ui.add(edit);
            if response.changed() {
                view.invalid = false;
            }
            let entered = response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if (clicked || entered) && !view.input.trim().is_empty() {
                view.input = add(&mut list, &view.input);
                view.invalid = !view.input.is_empty();
                save = true;
                response.request_focus();
            }
        });
    });
    if view.invalid {
        let formats = "Invalid proxy. Allowed formats: address, address:port, address:port:login:password, login:password@address:port";
        ui.colored_label(ui.visuals().error_fg_color, tr("719", formats));
    }

    let visuals = ui.visuals();
    let frame = egui::Frame::new()
        .fill(visuals.extreme_bg_color)
        .stroke(visuals.widgets.noninteractive.bg_stroke)
        .inner_margin(1);
    let (mut select, mut remove) = (None, None);
    frame.show(ui, |ui| {
        // 734 stays visible below the table.
        let height = ui.available_height() - 20.0;
        ui.spacing_mut().item_spacing = vec2(4.0, 0.0);
        let mut table = TableBuilder::new(ui)
            .striped(true)
            .auto_shrink([false, false])
            .cell_layout(Layout::left_to_right(Align::Center))
            .min_scrolled_height(0.0)
            .max_scroll_height(height - 18.0);
        for width in [20.0, 172.0, 52.0, 84.0, 84.0, 186.0] {
            table = table.column(Column::exact(width).clip(true));
        }
        table = table.column(Column::remainder().clip(true)).column(Column::exact(48.0));
        let names = tr("711", "Address,Port,Login,Ping / status");
        let mut names = names.split(',');
        let mut name = || names.next().unwrap_or_default().to_owned();
        let (address, port, login, state) = (name(), name(), name(), name());
        let exit = tr("gui.exit_proxy.exit_ip", "Exit IP and country");
        let titles = [String::new(), address, port, login, tr("130", "Password"), exit, state, String::new()];
        table
            .header(18.0, |mut header| {
                for title in titles {
                    header.col(|ui| {
                        ui.add(egui::Label::new(title).truncate());
                    });
                }
            })
            .body(|body| {
                body.rows(ROW, list.len(), |mut row| {
                    let index = row.index();
                    let p = &mut list[index];
                    row.set_selected(p.active);
                    let key = exit_proxy_key(&proxy_info(p));
                    let check = view.checks.get(&key);
                    row.col(|ui| {
                        let hint = tr("gui.exit_proxy.use", "Exit through this proxy");
                        if ui.radio(p.active, "").on_hover_text(hint).clicked() {
                            select = Some(index);
                        }
                    });
                    row.col(|ui| {
                        if let Ok(ip) = proxy_info(p).host.parse() {
                            country(ui, &view.geoip, ip);
                        }
                        ui.add(egui::TextEdit::singleline(&mut p.host).desired_width(f32::INFINITY));
                    });
                    row.col(|ui| {
                        ui.add(egui::DragValue::new(&mut p.port).range(1..=65535));
                    });
                    row.col(|ui| {
                        ui.add(egui::TextEdit::singleline(&mut p.user).desired_width(f32::INFINITY));
                    });
                    row.col(|ui| {
                        ui.add(egui::TextEdit::singleline(&mut p.password).password(true).desired_width(f32::INFINITY));
                    });
                    row.col(|ui| {
                        if let Some(ip) = check.and_then(|c| c.ip) {
                            let name = country(ui, &view.geoip, ip).unwrap_or_default();
                            ellipsis_label(ui, format!("{ip} {name}"));
                        }
                    });
                    row.col(|ui| {
                        if let Some(check) = check {
                            if check.failed {
                                ui.visuals_mut().override_text_color = Some(ui.visuals().error_fg_color);
                            }
                            ellipsis_label(ui, &check.text);
                        }
                    });
                    row.col(|ui| {
                        ui.spacing_mut().button_padding = vec2(2.0, 2.0);
                        let image = icons::menu(ui, icons::menu::RESET);
                        if ui.add(egui::Button::image(image)).on_hover_text(tr("712", "Check")).clicked() {
                            outcome.check = Some(Some(key));
                            save = true;
                        }
                        let image = icons::menu(ui, icons::menu::DELETE);
                        if ui.add(egui::Button::image(image)).on_hover_text(tr("gui.exit_proxy.delete", "Delete")).clicked() {
                            remove = Some(index);
                        }
                    });
                });
            });
    });
    ui.weak(tr("734", "Proxy ping and checks are performed only through Tor"));

    if let Some(index) = select {
        toggle_active(&mut list, index);
        save = true;
    }
    if let Some(index) = remove {
        list.remove(index);
        save = true;
    }
    if list != settings.exit_proxies {
        let editing = ui.ctx().egui_wants_keyboard_input() || ui.input(|i| i.pointer.any_down());
        if save || !editing {
            outcome.list = Some(list);
        } else {
            view.draft = Some(list);
        }
    }
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn several_proxies_are_added_and_one_is_active() {
        let mut list = Vec::new();
        let rest = add(&mut list, "192.0.2.1:1081 socks5://bob:pw@proxy.example:9000\nbad:port:x:y:z@");
        assert_eq!(rest, "bad:port:x:y:z@");
        let shown: Vec<_> = list.iter().map(|p| (p.host.as_str(), p.port, p.user.as_str(), p.active)).collect();
        assert_eq!(shown, [("192.0.2.1", 1081, "", true), ("proxy.example", 9000, "bob", false)]);
        // The same proxy again: a new password, no second row.
        assert_eq!(add(&mut list, "bob:new@PROXY.example:9000"), "");
        assert_eq!((list.len(), list[1].password.as_str()), (2, "new"));

        toggle_active(&mut list, 1);
        assert_eq!(list.iter().map(|p| p.active).collect::<Vec<_>>(), [false, true]);
        toggle_active(&mut list, 1);
        assert!(!list.iter().any(|p| p.active));
    }
}
