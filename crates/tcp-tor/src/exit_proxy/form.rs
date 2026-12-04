//! Non-UI logic of `ExitProxyForm.pas` (the proxy list dialog): list loading/saving format,
//! form-field parsing and validation (`AddClick`, `SplitAddressField`), list editing
//! (`DeleteClick`, `ListItemChecked`), status/info text formatting (`GetCheckResultText`,
//! `GetReplyCodeText`, `UpdateInfo`, `UpdateExitProxyButton`) and the check orchestration
//! (`CheckProxies`).
//!
//! All text comes from the caller through a `tr(id) -> String` closure (string IDs identical to
//! the Delphi ones: 715-734, 247, ...), so this module has no dependency on the i18n tables.
//! Persisting is left to the settings module: [`exit_proxies_to_strings`] gives the values of
//! the `[ExitProxies]` section (keys `0..n`), [`load_exit_proxies`] reads them back.

use tcp_core::model::Ping;

use super::{
    EXIT_PROXY_DEFAULT_PORT, EXIT_PROXY_MAX_FIELD_SIZE, ExitProxyCheckResult, ExitProxyCheckState,
    ExitProxyFailure, ExitProxyHandle, ExitProxyInfo, exit_proxy_key, exit_proxy_to_str, is_ip6,
    parse_exit_proxy, str_to_exit_proxy,
};

/// `EXIT_PROXIES_SECTION`: settings section that stores the list.
pub const EXIT_PROXIES_SECTION: &str = "ExitProxies";
/// `CHECK_TEST_PORT`: port of the check host the proxy is asked to connect to.
pub const CHECK_TEST_PORT: u16 = 443;

/// `FormatHost`: IPv6 literals get square brackets.
pub fn format_host(host: &str) -> String {
    if host.is_empty() {
        String::new()
    } else if is_ip6(host) {
        format!("[{host}]")
    } else {
        host.to_string()
    }
}

/// `GetHost`: a wildcard listen address becomes the loopback address to connect to.
pub fn get_host(host: &str) -> &str {
    match host {
        "0.0.0.0" => "127.0.0.1",
        "::" => "::1",
        other => other,
    }
}

/// `GetExitChainAddress`: `host:port` of the local chain port.
pub fn exit_chain_address(host: &str, port: u16) -> String {
    format!("{}:{}", format_host(get_host(host)), port)
}

/// `GetProxyAddress`.
pub fn proxy_address(info: &ExitProxyInfo) -> String {
    format!("{}:{}", format_host(&info.host), info.port)
}

/// Delphi `Format` for `%s` / `%d` placeholders, filled in order (`%%` is a percent sign).
pub fn format_placeholders(fmt: &str, args: &[&str]) -> String {
    let mut out = String::with_capacity(fmt.len());
    let mut args = args.iter();
    let mut chars = fmt.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '%' {
            out.push(c);
            continue;
        }
        match chars.peek() {
            Some('s' | 'd') => {
                chars.next();
                out.push_str(args.next().copied().unwrap_or(""));
            }
            Some('%') => {
                chars.next();
                out.push('%');
            }
            _ => out.push('%'),
        }
    }
    out
}

/// `GetReplyCodeText`: name of a SOCKS5 reply code from the comma separated string `728`.
pub fn reply_code_text(code: u8, tr: &dyn Fn(&str) -> String) -> String {
    let names = tr("728");
    let code_index = usize::from(code);
    if code_index >= 1
        && let Some(name) = names.split(',').nth(code_index - 1)
    {
        return name.trim_matches(|c: char| c <= ' ').to_string();
    }
    format!("SOCKS {code}")
}

/// `GetCheckResultText`: text for the status column. `fmt_ms` formats a ping in milliseconds
/// (`TranslateTime(Ping, MillisecondTime, True, True)`).
pub fn check_result_text(
    result: &ExitProxyCheckResult,
    tr: &dyn Fn(&str) -> String,
    fmt_ms: &dyn Fn(u32) -> String,
) -> String {
    match result.state {
        ExitProxyCheckState::Checking => tr("718"),
        ExitProxyCheckState::Ok => match result.ping {
            Ping::Ms(ms) => fmt_ms(u32::from(ms)),
            _ => "OK".to_string(),
        },
        ExitProxyCheckState::Fail => {
            let id = match result.error {
                ExitProxyFailure::TorUnavailable => "720",
                ExitProxyFailure::TorHandshake => "721",
                ExitProxyFailure::TorConnect => "722",
                ExitProxyFailure::Timeout => "723",
                ExitProxyFailure::BadReply => "724",
                ExitProxyFailure::AuthRequired => "725",
                ExitProxyFailure::AuthFailed => "726",
                ExitProxyFailure::ProxyConnect => "727",
                ExitProxyFailure::None => "247",
            };
            let mut text = tr(id);
            if result.code > 0 {
                text.push_str(" (");
                text.push_str(&reply_code_text(result.code, tr));
                text.push(')');
            }
            text
        }
        ExitProxyCheckState::None => String::new(),
    }
}

/// Status column text of `info` (`GetStatusText`), empty when it was never checked.
pub fn status_text(
    handle: &ExitProxyHandle,
    info: &ExitProxyInfo,
    tr: &dyn Fn(&str) -> String,
    fmt_ms: &dyn Fn(u32) -> String,
) -> String {
    handle
        .check_result(&exit_proxy_key(info))
        .map(|r| check_result_text(&r, tr, fmt_ms))
        .unwrap_or_default()
}

/// `LoadExitProxies` (parsing part): lines in the `ExitProxyToStr` format, malformed lines are
/// skipped and only the first active proxy stays active.
pub fn load_exit_proxies<'a>(values: impl IntoIterator<Item = &'a str>) -> Vec<ExitProxyInfo> {
    let mut active_found = false;
    let mut list = Vec::new();
    for value in values {
        if let Some(mut info) = str_to_exit_proxy(value) {
            if info.active {
                if active_found {
                    info.active = false;
                } else {
                    active_found = true;
                }
            }
            list.push(info);
        }
    }
    list
}

/// `SaveExitProxies` (formatting part): the values to store under keys `0..n` of
/// [`EXIT_PROXIES_SECTION`].
pub fn exit_proxies_to_strings(list: &[ExitProxyInfo]) -> Vec<String> {
    list.iter().map(exit_proxy_to_str).collect()
}

/// `HasActiveProxy`.
pub fn has_active_proxy(list: &[ExitProxyInfo]) -> bool {
    list.iter().any(|p| p.active)
}

/// `FindProxy`: index of the proxy with this [`exit_proxy_key`].
pub fn find_proxy(list: &[ExitProxyInfo], key: &str) -> Option<usize> {
    list.iter().position(|p| exit_proxy_key(p) == key)
}

/// `UpdateInfo`: the two-line description at the top of the dialog.
pub fn info_text(
    tr: &dyn Fn(&str) -> String,
    use_exit_chain: bool,
    chain_address: &str,
    connections: usize,
    list: &[ExitProxyInfo],
) -> String {
    let mut text = if use_exit_chain {
        format_placeholders(&tr("715"), &[chain_address, &connections.to_string()])
    } else {
        tr("716")
    };
    text.push('\n');
    text.push_str(&if !list.is_empty() && !has_active_proxy(list) {
        tr("717")
    } else {
        tr("734")
    });
    text
}

/// `UpdateExitProxyButton`: tooltip of the main-window button.
pub fn exit_proxy_button_hint(
    tr: &dyn Fn(&str) -> String,
    use_exit_chain: bool,
    chain_address: &str,
    list: &[ExitProxyInfo],
) -> String {
    let chain = if use_exit_chain {
        chain_address.to_string()
    } else {
        tr("226")
    };
    let proxy = list
        .iter()
        .find(|p| p.active)
        .map_or_else(|| tr("732"), proxy_address);
    format!("{}: {}\n{}: {}", tr("731"), chain, tr("730"), proxy)
}

/// Which input field of the dialog is wrong (`ShowError(TransStr('719'), <control>)`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExitProxyField {
    Host,
    Port,
    User,
}

/// The four edit boxes of the dialog as plain text. `Debug` redacts everything: the host box
/// may hold pasted credentials (`user:pass@host`).
#[derive(Clone, Default, PartialEq, Eq)]
pub struct ExitProxyFields {
    pub host: String,
    pub port: String,
    pub user: String,
    pub password: String,
}

fn trim(s: &str) -> &str {
    s.trim_matches(|c: char| c <= ' ')
}

impl std::fmt::Debug for ExitProxyFields {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ExitProxyFields")
            .field("host", &"<redacted>")
            .field("port", &self.port)
            .field("user", &"<redacted>")
            .field("password", &"<redacted>")
            .finish()
    }
}

impl ExitProxyFields {
    /// Fills the fields from a list entry (`ListSelectItem`).
    pub fn from_info(info: &ExitProxyInfo) -> Self {
        Self {
            host: info.host.clone(),
            port: info.port.to_string(),
            user: info.user.clone(),
            password: info.password.clone(),
        }
    }

    /// `SplitAddressField` (also run when the host box loses focus): when the host box holds
    /// `host:port`, `user:pass@host` and the like, spreads it over the boxes.
    pub fn split_address_field(&mut self) {
        let Some(parsed) = parse_exit_proxy(trim(&self.host)) else {
            return;
        };
        if !(parsed.has_port || !parsed.info.user.is_empty()) {
            return;
        }
        self.host = parsed.info.host;
        if parsed.has_port {
            self.port = parsed.info.port.to_string();
        }
        if !parsed.info.user.is_empty() {
            self.user = parsed.info.user;
            self.password = parsed.info.password;
        }
    }

    /// `AddClick` (validation part): builds the record to add or update, or says which field
    /// is invalid. The `active` flag is left unset; use [`upsert_proxy`].
    pub fn build(&mut self) -> Result<ExitProxyInfo, ExitProxyField> {
        self.split_address_field();
        let mut info = parse_exit_proxy(trim(&self.host))
            .ok_or(ExitProxyField::Host)?
            .info;
        let port = trim(&self.port);
        if port.is_empty() {
            info.port = EXIT_PROXY_DEFAULT_PORT;
        } else {
            let value: i32 = port.parse().map_err(|_| ExitProxyField::Port)?;
            info.port = u16::try_from(value)
                .ok()
                .filter(|p| *p >= 1)
                .ok_or(ExitProxyField::Port)?;
        }
        info.user = trim(&self.user).to_string();
        info.password = self.password.clone();
        if info.user.is_empty() && !info.password.is_empty() {
            return Err(ExitProxyField::User);
        }
        if info.user.len() > EXIT_PROXY_MAX_FIELD_SIZE
            || info.password.len() > EXIT_PROXY_MAX_FIELD_SIZE
        {
            return Err(ExitProxyField::User);
        }
        Ok(info)
    }
}

/// `AddClick` (list update part): replaces the entry with the same key keeping its active
/// flag, otherwise appends it (active when no other proxy is). Returns the entry index.
pub fn upsert_proxy(list: &mut Vec<ExitProxyInfo>, mut info: ExitProxyInfo) -> usize {
    match find_proxy(list, &exit_proxy_key(&info)) {
        Some(index) => {
            info.active = list[index].active;
            list[index] = info;
            index
        }
        None => {
            info.active = !has_active_proxy(list);
            list.push(info);
            list.len() - 1
        }
    }
}

/// `DeleteClick`: removes the entries at `indices`; returns whether anything was removed.
pub fn delete_proxies(list: &mut Vec<ExitProxyInfo>, indices: &[usize]) -> bool {
    let mut sorted: Vec<usize> = indices
        .iter()
        .copied()
        .filter(|i| *i < list.len())
        .collect();
    sorted.sort_unstable();
    sorted.dedup();
    for i in sorted.iter().rev() {
        list.remove(*i);
    }
    !sorted.is_empty()
}

/// `ListItemChecked`: checking an entry unchecks all others (a single active proxy).
pub fn set_proxy_checked(list: &mut [ExitProxyInfo], index: usize, checked: bool) {
    if index >= list.len() {
        return;
    }
    for (i, item) in list.iter_mut().enumerate() {
        item.active = checked && i == index;
    }
}

/// `CheckProxies`: points the checker at the Tor SOCKS port and starts a check through Tor for
/// the entries at `indices` (all when `None`). `test_host` is the host of the configured check
/// URL (`ExtractDomain(CheckUrl)`); the test connection goes to port [`CHECK_TEST_PORT`].
pub fn check_proxies(
    handle: &ExitProxyHandle,
    list: &[ExitProxyInfo],
    indices: Option<&[usize]>,
    tor_socks_host: &str,
    tor_socks_port: u16,
    test_host: &str,
) {
    handle.set_tor_socks(get_host(tor_socks_host), tor_socks_port);
    for (i, info) in list.iter().enumerate() {
        if indices.is_some_and(|sel| !sel.contains(&i)) {
            continue;
        }
        handle.check(info, test_host, CHECK_TEST_PORT);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tr(id: &str) -> String {
        match id {
            "718" => "checking".into(),
            "720" => "tor down".into(),
            "727" => "proxy cannot connect".into(),
            "728" => "general, denied , net unreachable,host unreachable,refused,ttl".into(),
            "247" => "error".into(),
            "715" => "port %s conns %d".into(),
            "716" => "chain off".into(),
            "717" => "tick one".into(),
            "734" => "tor only".into(),
            "731" => "Chain".into(),
            "730" => "Proxy".into(),
            "732" => "none".into(),
            "226" => "off".into(),
            other => format!("<{other}>"),
        }
    }

    fn info(host: &str, port: u16, active: bool) -> ExitProxyInfo {
        ExitProxyInfo {
            host: host.into(),
            port,
            user: String::new(),
            password: String::new(),
            active,
        }
    }

    #[test]
    fn reply_and_result_texts() {
        assert_eq!(reply_code_text(2, &tr), "denied");
        assert_eq!(reply_code_text(9, &tr), "SOCKS 9");
        assert_eq!(reply_code_text(0, &tr), "SOCKS 0");
        let ms = |v: u32| format!("{v} ms");
        let mut r = ExitProxyCheckResult {
            state: ExitProxyCheckState::Checking,
            ..Default::default()
        };
        assert_eq!(check_result_text(&r, &tr, &ms), "checking");
        r.state = ExitProxyCheckState::Ok;
        assert_eq!(check_result_text(&r, &tr, &ms), "OK");
        r.ping = Ping::Ms(42);
        assert_eq!(check_result_text(&r, &tr, &ms), "42 ms");
        r.state = ExitProxyCheckState::Fail;
        r.error = ExitProxyFailure::ProxyConnect;
        r.code = 5;
        assert_eq!(
            check_result_text(&r, &tr, &ms),
            "proxy cannot connect (refused)"
        );
        r.error = ExitProxyFailure::None;
        r.code = 0;
        assert_eq!(check_result_text(&r, &tr, &ms), "error");
        assert_eq!(
            check_result_text(&ExitProxyCheckResult::default(), &tr, &ms),
            ""
        );
    }

    #[test]
    fn info_and_hint() {
        let none: Vec<ExitProxyInfo> = vec![];
        let unticked = vec![info("a.com", 1, false)];
        let ticked = vec![info("::1", 2, true)];
        assert_eq!(
            info_text(&tr, true, "x:1", 3, &unticked),
            "port x:1 conns 3\ntick one"
        );
        assert_eq!(
            info_text(&tr, false, "x:1", 3, &none),
            "chain off\ntor only"
        );
        assert_eq!(
            info_text(&tr, true, "x:1", 0, &ticked),
            "port x:1 conns 0\ntor only"
        );
        assert_eq!(
            exit_proxy_button_hint(&tr, false, "x:1", &none),
            "Chain: off\nProxy: none"
        );
        assert_eq!(
            exit_proxy_button_hint(&tr, true, "x:1", &ticked),
            "Chain: x:1\nProxy: [::1]:2"
        );
        assert_eq!(exit_chain_address("0.0.0.0", 1081), "127.0.0.1:1081");
        assert_eq!(exit_chain_address("::", 1081), "[::1]:1081");
    }

    #[test]
    fn load_keeps_single_active_and_skips_bad() {
        let a = exit_proxy_to_str(&info("a.com", 1, true));
        let b = exit_proxy_to_str(&info("b.com", 2, true));
        let list = load_exit_proxies([a.as_str(), "garbage", b.as_str()]);
        assert_eq!(list.len(), 2);
        assert!(list[0].active && !list[1].active);
        assert_eq!(exit_proxies_to_strings(&list).len(), 2);
    }

    #[test]
    fn fields_split_and_build() {
        let mut f = ExitProxyFields {
            host: " u:p@h.com:3128 ".into(),
            ..Default::default()
        };
        let i = f.build().unwrap();
        assert_eq!(
            (
                i.host.as_str(),
                i.port,
                i.user.as_str(),
                i.password.as_str()
            ),
            ("h.com", 3128, "u", "p")
        );
        assert_eq!(f.host, "h.com");
        assert_eq!(f.port, "3128");

        let mut f = ExitProxyFields {
            host: "h.com".into(),
            ..Default::default()
        };
        assert_eq!(f.build().unwrap().port, 1080);
        f.port = "70000".into();
        assert_eq!(f.build(), Err(ExitProxyField::Port));
        f.port = "x".into();
        assert_eq!(f.build(), Err(ExitProxyField::Port));
        f.port = "".into();
        f.password = "pw".into();
        assert_eq!(f.build(), Err(ExitProxyField::User));
        f.password = "".into();
        f.user = "u".repeat(256);
        assert_eq!(f.build(), Err(ExitProxyField::User));
        let mut f = ExitProxyFields {
            host: "bad host".into(),
            ..Default::default()
        };
        assert_eq!(f.build(), Err(ExitProxyField::Host));
    }

    #[test]
    fn fields_debug_hides_credentials() {
        let f = ExitProxyFields {
            host: "bob:hunter2@h.com".into(),
            port: "1".into(),
            user: "bob".into(),
            password: "hunter2".into(),
        };
        let d = format!("{f:?}");
        assert!(!d.contains("bob") && !d.contains("hunter2"), "{d}");
    }

    #[test]
    fn list_editing() {
        let mut list = Vec::new();
        assert_eq!(upsert_proxy(&mut list, info("a.com", 1, false)), 0);
        assert!(list[0].active, "first proxy becomes active");
        assert_eq!(upsert_proxy(&mut list, info("b.com", 2, false)), 1);
        assert!(!list[1].active);
        // same key keeps the active flag
        let mut edited = info("A.com", 1, false);
        edited.password = "x".into();
        assert_eq!(upsert_proxy(&mut list, edited), 0);
        assert!(list[0].active);
        assert_eq!(list[0].password, "x");

        set_proxy_checked(&mut list, 1, true);
        assert!(!list[0].active && list[1].active);
        set_proxy_checked(&mut list, 1, false);
        assert!(!has_active_proxy(&list));

        assert!(!delete_proxies(&mut list, &[7]));
        assert!(delete_proxies(&mut list, &[1, 0, 1]));
        assert!(list.is_empty());
    }
}
