//! Exit proxy chain: a local SOCKS5 port whose connections are sent through Tor to an
//! external SOCKS5 proxy, so the traffic leaves the Tor network from that proxy instead of the
//! Tor exit node:
//!
//! ```text
//! application -> local port -> Tor SOCKS port -> exit SOCKS5 proxy -> target
//! ```
//!
//! Proxies are only ever reached through Tor; there is no direct connection and no fallback.
//!
//! Ports `ExitProxy.pas` (everything) and the non-UI parts of `ExitProxyForm.pas`:
//!
//! | Delphi | Rust |
//! |---|---|
//! | `TExitProxyInfo`, `TExitProxyCheckResult`, `EP_ERR_*` | [`ExitProxyInfo`], [`ExitProxyCheckResult`], [`ExitProxyFailure`] |
//! | `ExitProxyKey`, `ExitProxyToStr`, `StrToExitProxy`, `ParseExitProxy`, `ValidExitProxyHost` | [`exit_proxy_key`], [`exit_proxy_to_str`], [`str_to_exit_proxy`], [`parse_exit_proxy`], [`valid_exit_proxy_host`] |
//! | `ExitProxySetList/GetList/SetTorSocks/StartServer/StopServer/ServerActive/Connections/Check/GetCheckResult/Shutdown` | methods of [`ExitProxyHandle`] |
//! | `TExitProxyServer/Connection/Checker`, `OpenTunnel`, `Socks5Negotiate/Connect`, `AcceptClient`, `Relay` | private tokio tasks in `runtime`, `tunnel`, `socks5` |
//! | `ExitProxyForm.pas` non-UI logic (`LoadExitProxies`, `GetCheckResultText`, `AddClick`, ...) | [`form`] |
//!
//! Delphi threads became tokio tasks; the socket registry used to interrupt blocked threads
//! on shutdown is replaced by dropping the task futures (which closes their sockets).
//! The GUI gets [`ExitProxyEvent`]s over an `mpsc` channel followed by a waker call.

mod exit_ip;
mod form;
mod relay;
mod runtime;
mod socks5;
mod tunnel;

#[cfg(test)]
mod tests;

use tcp_core::model::Ping;
use thiserror::Error;

pub use form::*;
pub use runtime::{ExitProxyEvent, ExitProxyHandle};

/// `EXIT_PROXY_DEFAULT_PORT`.
pub const EXIT_PROXY_DEFAULT_PORT: u16 = 1080;
/// `EXIT_PROXY_MAX_FIELD_SIZE`: max length in bytes of a user / password / host name field.
pub const EXIT_PROXY_MAX_FIELD_SIZE: usize = 255;

pub const EP_ERR_NONE: u8 = 0;
pub const EP_ERR_TOR_UNAVAILABLE: u8 = 1;
pub const EP_ERR_TOR_HANDSHAKE: u8 = 2;
pub const EP_ERR_TOR_CONNECT: u8 = 3;
pub const EP_ERR_TIMEOUT: u8 = 4;
pub const EP_ERR_BAD_REPLY: u8 = 5;
pub const EP_ERR_AUTH_REQUIRED: u8 = 6;
pub const EP_ERR_AUTH_FAILED: u8 = 7;
pub const EP_ERR_PROXY_CONNECT: u8 = 8;

/// Errors of the server / lifecycle API (the per-check failure reasons are
/// [`ExitProxyFailure`]).
#[derive(Debug, Error)]
pub enum ExitProxyError {
    /// The exit proxy was shut down ([`ExitProxyHandle::shutdown`]); it cannot be reused.
    #[error("exit proxy is shutting down")]
    Stopping,
    #[error("cannot listen on {addr}: {source}")]
    Bind {
        addr: String,
        #[source]
        source: std::io::Error,
    },
}

/// `TExitProxyInfo`. `Debug` redacts the user name and the password.
#[derive(Clone, PartialEq, Eq, Default)]
pub struct ExitProxyInfo {
    /// Host name or IP literal without square brackets.
    pub host: String,
    pub port: u16,
    pub user: String,
    pub password: String,
    pub active: bool,
}

impl std::fmt::Debug for ExitProxyInfo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ExitProxyInfo")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("user", &"<redacted>")
            .field("password", &"<redacted>")
            .field("active", &self.active)
            .finish()
    }
}

impl ExitProxyInfo {
    /// An empty record with the default port, as `ParseExitProxy` initialises its `out` param.
    pub fn blank() -> Self {
        Self {
            port: EXIT_PROXY_DEFAULT_PORT,
            ..Self::default()
        }
    }
}

/// `TExitProxyCheckState`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ExitProxyCheckState {
    #[default]
    None,
    Checking,
    Ok,
    Fail,
}

/// The `EP_ERR_*` failure reason (`TExitProxyCheckResult.Error`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[repr(u8)]
pub enum ExitProxyFailure {
    #[default]
    None = EP_ERR_NONE,
    TorUnavailable = EP_ERR_TOR_UNAVAILABLE,
    TorHandshake = EP_ERR_TOR_HANDSHAKE,
    TorConnect = EP_ERR_TOR_CONNECT,
    Timeout = EP_ERR_TIMEOUT,
    BadReply = EP_ERR_BAD_REPLY,
    AuthRequired = EP_ERR_AUTH_REQUIRED,
    AuthFailed = EP_ERR_AUTH_FAILED,
    ProxyConnect = EP_ERR_PROXY_CONNECT,
}

impl ExitProxyFailure {
    /// The numeric `EP_ERR_*` code.
    pub fn code(self) -> u8 {
        self as u8
    }

    pub fn from_code(code: u8) -> Option<Self> {
        Some(match code {
            EP_ERR_NONE => Self::None,
            EP_ERR_TOR_UNAVAILABLE => Self::TorUnavailable,
            EP_ERR_TOR_HANDSHAKE => Self::TorHandshake,
            EP_ERR_TOR_CONNECT => Self::TorConnect,
            EP_ERR_TIMEOUT => Self::Timeout,
            EP_ERR_BAD_REPLY => Self::BadReply,
            EP_ERR_AUTH_REQUIRED => Self::AuthRequired,
            EP_ERR_AUTH_FAILED => Self::AuthFailed,
            EP_ERR_PROXY_CONNECT => Self::ProxyConnect,
            _ => return None,
        })
    }
}

/// `TExitProxyCheckResult`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ExitProxyCheckResult {
    pub state: ExitProxyCheckState,
    /// Round trip of the SOCKS5 greeting with the exit proxy (through Tor); `Ping::None` = -1.
    pub ping: Ping,
    pub error: ExitProxyFailure,
    /// SOCKS5 reply code that accompanied the failure (0 = none).
    pub code: u8,
    /// Address the check host saw; not in Delphi. `None` when it did not answer.
    pub ip: Option<std::net::IpAddr>,
}

// ---------------------------------------------------------------------------------------
// Parsing / formatting
// ---------------------------------------------------------------------------------------

/// Delphi `Trim`: strips every char `<= ' '`.
fn delphi_trim(s: &str) -> &str {
    s.trim_matches(|c: char| c <= ' ')
}

/// `RemoveSquareBrackets`.
pub(crate) fn remove_square_brackets(host: &str) -> &str {
    if host.len() > 1 && host.starts_with('[') && host.ends_with(']') {
        &host[1..host.len() - 1]
    } else {
        host
    }
}

/// `TryParseIPv4` (bytes only): four decimal parts of 1..3 digits, each `<= 255`.
pub(crate) fn try_parse_ipv4(s: &str) -> Option<[u8; 4]> {
    let mut out = [0u8; 4];
    let mut parts = s.split('.');
    for slot in &mut out {
        let part = parts.next()?;
        if part.is_empty() || part.len() > 3 || !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        *slot = u8::try_from(part.parse::<u16>().ok()?).ok()?;
    }
    if parts.next().is_some() {
        return None;
    }
    Some(out)
}

/// `IsIP6` of Synapse.
pub(crate) fn is_ip6(s: &str) -> bool {
    s.parse::<std::net::Ipv6Addr>().is_ok()
}

/// `HexEncode`: UTF-8 bytes as upper-case hex.
fn hex_encode(s: &str) -> String {
    s.bytes().map(|b| format!("{b:02X}")).collect()
}

/// `HexDecode`: empty string on any error (odd length, bad digit, invalid UTF-8).
fn hex_decode(s: &str) -> String {
    if s.is_empty() || !s.len().is_multiple_of(2) || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return String::new();
    }
    let bytes: Option<Vec<u8>> = (0..s.len() / 2)
        .map(|i| u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).ok())
        .collect();
    bytes
        .and_then(|b| String::from_utf8(b).ok())
        .unwrap_or_default()
}

/// `ExitProxyKey`: `host:port:user` with the host lower-cased and without brackets. It is the
/// key of check results, of the isolation password sent to Tor and of list de-duplication.
pub fn exit_proxy_key(info: &ExitProxyInfo) -> String {
    format!(
        "{}:{}:{}",
        remove_square_brackets(&info.host).to_lowercase(),
        info.port,
        info.user
    )
}

/// `ValidExitProxyHost`: IPv4/IPv6 literal or a plain host name (`a-z A-Z 0-9 . - _`, no
/// leading/trailing `.`/`-`, no `..`), at most 255 bytes.
pub fn valid_exit_proxy_host(host: &str) -> bool {
    if host.is_empty() || host.len() > EXIT_PROXY_MAX_FIELD_SIZE {
        return false;
    }
    if try_parse_ipv4(host).is_some() || is_ip6(host) {
        return true;
    }
    let first = host.as_bytes()[0];
    let last = host.as_bytes()[host.len() - 1];
    if matches!(first, b'.' | b'-') || matches!(last, b'.' | b'-') {
        return false;
    }
    if !host
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
    {
        return false;
    }
    !host.contains("..")
}

/// `ExitProxyToStr`: the persisted `host|port|hex(user)|hex(password)|active` line.
pub fn exit_proxy_to_str(info: &ExitProxyInfo) -> String {
    format!(
        "{}|{}|{}|{}|{}",
        info.host,
        info.port,
        hex_encode(&info.user),
        hex_encode(&info.password),
        u8::from(info.active)
    )
}

/// `StrToExitProxy`: inverse of [`exit_proxy_to_str`]; `None` for malformed lines.
pub fn str_to_exit_proxy(s: &str) -> Option<ExitProxyInfo> {
    let parts: Vec<&str> = s.split('|').collect();
    if parts.len() < 5 {
        return None;
    }
    let host = delphi_trim(parts[0]);
    let host = remove_square_brackets(host);
    if !valid_exit_proxy_host(host) {
        return None;
    }
    let port: i32 = parts[1].parse().ok()?;
    let port = u16::try_from(port).ok().filter(|p| *p >= 1)?;
    Some(ExitProxyInfo {
        host: host.to_string(),
        port,
        user: hex_decode(parts[2]),
        password: hex_decode(parts[3]),
        active: parts[4] == "1",
    })
}

/// Result of [`parse_exit_proxy`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedExitProxy {
    pub info: ExitProxyInfo,
    /// The text contained an explicit port.
    pub has_port: bool,
}

/// `ParseExitProxy`: free-form `[scheme://][user[:password]@]host[:port[:user[:password]]]`
/// (IPv6 hosts in brackets). Credentials in both places are rejected. Returns `None` when the
/// text is not a valid proxy address.
pub fn parse_exit_proxy(s: &str) -> Option<ParsedExitProxy> {
    let mut info = ExitProxyInfo::blank();
    let mut has_port = false;

    let mut data = delphi_trim(s);
    if let Some(pos) = data.find("://") {
        data = &data[pos + 3..];
    }
    data = data.trim_end_matches('/');

    let mut credentials = "";
    if let Some(pos) = data.rfind('@') {
        credentials = &data[..pos];
        data = &data[pos + 1..];
    }

    let parts: Vec<&str>;
    if data.starts_with('[') {
        let close = data.find(']')?;
        info.host = data[1..close].to_string();
        let rest = &data[close + 1..];
        if let Some(rest) = rest.strip_prefix(':') {
            parts = rest.split(':').collect();
        } else if rest.is_empty() {
            parts = Vec::new();
        } else {
            return None;
        }
    } else if is_ip6(data) {
        info.host = data.to_string();
        parts = Vec::new();
    } else {
        let mut all = data.split(':');
        info.host = all.next().unwrap_or_default().to_string();
        parts = all.collect();
    }

    if let Some(first) = parts.first() {
        let port: i32 = delphi_trim(first).parse().ok()?;
        info.port = u16::try_from(port).ok().filter(|p| *p >= 1)?;
        has_port = true;
    }
    if parts.len() > 1 {
        if !credentials.is_empty() {
            return None;
        }
        info.user = parts[1].to_string();
        info.password = parts[2..].join(":");
    }
    if !credentials.is_empty() {
        match credentials.split_once(':') {
            Some((user, password)) => {
                info.user = user.to_string();
                info.password = password.to_string();
            }
            None => info.user = credentials.to_string(),
        }
    }

    info.host = delphi_trim(&info.host).to_string();
    let valid = valid_exit_proxy_host(&info.host)
        && info.user.len() <= EXIT_PROXY_MAX_FIELD_SIZE
        && info.password.len() <= EXIT_PROXY_MAX_FIELD_SIZE;
    valid.then_some(ParsedExitProxy { info, has_port })
}

#[cfg(test)]
mod parse_tests {
    use super::*;

    fn info(host: &str, port: u16, user: &str, password: &str) -> ExitProxyInfo {
        ExitProxyInfo {
            host: host.into(),
            port,
            user: user.into(),
            password: password.into(),
            active: false,
        }
    }

    #[test]
    fn debug_hides_credentials() {
        let i = info("h.com", 1, "alice", "s3cret");
        let d = format!(
            "{i:?} {:?}",
            parse_exit_proxy("alice:s3cret@h.com").unwrap()
        );
        assert!(!d.contains("alice") && !d.contains("s3cret"), "{d}");
        assert!(d.contains("h.com"));
    }

    #[test]
    fn key_lowercases_and_strips_brackets() {
        let i = info("[::1]", 1080, "Bob", "x");
        assert_eq!(exit_proxy_key(&i), "::1:1080:Bob");
        assert_eq!(
            exit_proxy_key(&info("Example.COM", 9, "", "")),
            "example.com:9:"
        );
    }

    #[test]
    fn host_validation() {
        assert!(valid_exit_proxy_host("1.2.3.4"));
        assert!(valid_exit_proxy_host("::1"));
        assert!(valid_exit_proxy_host("my_host-1.example.com"));
        assert!(!valid_exit_proxy_host(""));
        assert!(!valid_exit_proxy_host(".a.com"));
        assert!(!valid_exit_proxy_host("a-"));
        assert!(!valid_exit_proxy_host("a..b"));
        assert!(!valid_exit_proxy_host("a b"));
    }

    #[test]
    fn host_validation_numeric_name_follows_delphi() {
        // TryParseIPv4 fails, but all chars are legal host-name chars => valid in Delphi.
        assert!(valid_exit_proxy_host("1.2.3.999"));
    }

    #[test]
    fn to_str_round_trip() {
        let mut i = info("proxy.example", 3128, "юзер", "p|w:d");
        i.active = true;
        let s = exit_proxy_to_str(&i);
        assert!(s.ends_with("|1"));
        assert_eq!(str_to_exit_proxy(&s), Some(i));
    }

    #[test]
    fn str_to_proxy_rejects_garbage() {
        assert_eq!(str_to_exit_proxy("a|1080|00"), None);
        assert_eq!(str_to_exit_proxy("bad host|1080|||0"), None);
        assert_eq!(str_to_exit_proxy("a.com|0|||0"), None);
        assert_eq!(str_to_exit_proxy("a.com|70000|||0"), None);
        assert_eq!(str_to_exit_proxy("a.com|x|||0"), None);
        // odd hex / bad hex decode to empty strings, not failures
        let p = str_to_exit_proxy("[::1]|1080|ZZ|abc|0").unwrap();
        assert_eq!(p.host, "::1");
        assert_eq!(p.user, "");
        assert_eq!(p.password, "");
    }

    #[test]
    fn parse_variants() {
        let p = parse_exit_proxy("  socks5://user:pa:ss@host.com:1081/ ").unwrap();
        assert_eq!(p.info, info("host.com", 1081, "user", "pa:ss"));
        assert!(p.has_port);

        let p = parse_exit_proxy("host.com").unwrap();
        assert_eq!(p.info, info("host.com", 1080, "", ""));
        assert!(!p.has_port);

        let p = parse_exit_proxy("host.com:1081:u:p:q").unwrap();
        assert_eq!(p.info, info("host.com", 1081, "u", "p:q"));

        let p = parse_exit_proxy("[2001:db8::1]:9050").unwrap();
        assert_eq!(p.info, info("2001:db8::1", 9050, "", ""));

        let p = parse_exit_proxy("2001:db8::1").unwrap();
        assert_eq!(p.info.host, "2001:db8::1");
        assert!(!p.has_port);

        let p = parse_exit_proxy("u@h.com").unwrap();
        assert_eq!(p.info, info("h.com", 1080, "u", ""));
    }

    #[test]
    fn parse_rejects() {
        assert!(parse_exit_proxy("").is_none());
        assert!(parse_exit_proxy("[::1").is_none());
        assert!(parse_exit_proxy("[::1]x").is_none());
        assert!(parse_exit_proxy("h.com:0").is_none());
        assert!(parse_exit_proxy("h.com:65536").is_none());
        assert!(parse_exit_proxy("h.com:abc").is_none());
        // credentials in both places
        assert!(parse_exit_proxy("u:p@h.com:1080:u2:p2").is_none());
        assert!(parse_exit_proxy("bad host").is_none());
        let long = "a".repeat(256);
        assert!(parse_exit_proxy(&format!("h.com:1:{long}")).is_none());
    }
}
