//! `OpenTunnel` of `ExitProxy.pas`: builds the chain Tor SOCKS port -> exit proxy -> target on
//! one TCP connection to Tor.
//!
//! Fail-closed by construction: the only socket this module opens is the one to the Tor SOCKS
//! port, and that address must be an IP literal (or `localhost`) so that no local DNS lookup can
//! ever happen. Exit proxy and target host names are always sent as SOCKS5 domain names
//! (ATYP 3) and are resolved by Tor / the exit proxy, never locally. Every failure is reported;
//! there is no direct connection and no fallback.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::Duration;

use tcp_core::model::Ping;
use tokio::net::TcpStream;

use super::socks5::{
    self, SOCKS_REP_GENERAL_FAILURE, SOCKS_REP_HOST_UNREACHABLE, SOCKS_REP_NOT_ALLOWED,
    SOCKS_REP_SUCCESS, SOCKS_REP_TTL_EXPIRED,
};
use super::{ExitProxyFailure, ExitProxyInfo, exit_proxy_key, remove_square_brackets};

/// `LOCAL_CONNECT_TIMEOUT`.
pub(super) const LOCAL_CONNECT_TIMEOUT: Duration = Duration::from_millis(5_000);
/// `TOR_CONNECT_TIMEOUT` (client connections).
pub(super) const TOR_CONNECT_TIMEOUT: Duration = Duration::from_millis(120_000);
/// `CHECK_TOR_CONNECT_TIMEOUT` (proxy checks).
pub(super) const CHECK_TOR_CONNECT_TIMEOUT: Duration = Duration::from_millis(60_000);
/// `PROXY_CONNECT_TIMEOUT`.
pub(super) const PROXY_CONNECT_TIMEOUT: Duration = Duration::from_millis(60_000);
/// `TOR_ISOLATION_USER`: Tor `IsolateSOCKSAuth` stream isolation user name.
pub(super) const TOR_ISOLATION_USER: &str = "TorControlPanel-ExitProxy";

/// `TTunnelResult`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct TunnelResult {
    pub error: ExitProxyFailure,
    /// SOCKS reply code attached to the failure (`Code`).
    pub code: u8,
    /// SOCKS reply to give the local client (`Reply`).
    pub reply: u8,
    pub ping: Ping,
}

impl TunnelResult {
    /// The initial state of `OpenTunnel`.
    pub(super) fn unavailable() -> Self {
        Self {
            error: ExitProxyFailure::TorUnavailable,
            code: 0,
            reply: SOCKS_REP_GENERAL_FAILURE,
            ping: Ping::None,
        }
    }
}

/// Resolves the Tor SOCKS / listen host without DNS: IP literals (brackets allowed) and
/// `localhost` only.
pub(super) fn literal_addr(host: &str, port: u16) -> Option<SocketAddr> {
    let host = remove_square_brackets(host.trim());
    if host.eq_ignore_ascii_case("localhost") {
        return Some(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port));
    }
    host.parse::<IpAddr>()
        .ok()
        .map(|ip| SocketAddr::new(ip, port))
}

/// `OpenTunnel`. On success the stream is connected to `target` through the exit proxy; on
/// failure the [`TunnelResult`] says why and which reply the local client should get.
pub(super) async fn open_tunnel(
    tor_host: &str,
    tor_port: u16,
    proxy: &ExitProxyInfo,
    target: &[u8],
    tor_timeout: Duration,
) -> Result<(TcpStream, TunnelResult), TunnelResult> {
    let mut res = TunnelResult::unavailable();

    let Some(addr) = literal_addr(tor_host, tor_port) else {
        return Err(res);
    };
    let mut stream =
        match tokio::time::timeout(LOCAL_CONNECT_TIMEOUT, TcpStream::connect(addr)).await {
            Ok(Ok(s)) => s,
            _ => return Err(res),
        };
    // Small control messages; do not let Nagle delay the handshake.
    let _ = stream.set_nodelay(true);

    // 1. Tor handshake with a per-proxy isolation password.
    res.error = ExitProxyFailure::TorHandshake;
    let key = exit_proxy_key(proxy);
    if socks5::negotiate(&mut stream, TOR_ISOLATION_USER, &key)
        .await
        .error
        != ExitProxyFailure::None
    {
        return Err(res);
    }

    // 2. Tor connects to the exit proxy (host name always as domain, never resolved here).
    let proxy_target = socks5::encode_address(&proxy.host, proxy.port, true);
    let conn = socks5::connect(&mut stream, &proxy_target, tor_timeout).await;
    if conn.error != ExitProxyFailure::None {
        if conn.error == ExitProxyFailure::Timeout {
            res.error = ExitProxyFailure::TorConnect;
            res.code = SOCKS_REP_TTL_EXPIRED;
            res.reply = SOCKS_REP_TTL_EXPIRED;
        }
        return Err(res);
    }
    if conn.reply != SOCKS_REP_SUCCESS {
        res.error = ExitProxyFailure::TorConnect;
        res.code = conn.reply;
        res.reply = SOCKS_REP_HOST_UNREACHABLE;
        return Err(res);
    }

    // 3. SOCKS5 handshake with the exit proxy (through the Tor stream).
    let neg = socks5::negotiate(&mut stream, &proxy.user, &proxy.password).await;
    if neg.error != ExitProxyFailure::None {
        res.error = neg.error;
        res.ping = neg.ping;
        if matches!(
            neg.error,
            ExitProxyFailure::AuthRequired | ExitProxyFailure::AuthFailed
        ) {
            res.reply = SOCKS_REP_NOT_ALLOWED;
        }
        return Err(res);
    }
    res.ping = neg.ping;

    // 4. The exit proxy connects to the real target.
    let conn = socks5::connect(&mut stream, target, PROXY_CONNECT_TIMEOUT).await;
    if conn.error != ExitProxyFailure::None {
        res.error = conn.error;
        res.reply = conn.reply;
        return Err(res);
    }
    if conn.reply != SOCKS_REP_SUCCESS {
        res.error = ExitProxyFailure::ProxyConnect;
        res.code = conn.reply;
        res.reply = conn.reply;
        return Err(res);
    }

    res.error = ExitProxyFailure::None;
    res.reply = SOCKS_REP_SUCCESS;
    Ok((stream, res))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn literal_addr_never_resolves_names() {
        assert_eq!(
            literal_addr("127.0.0.1", 9050),
            Some("127.0.0.1:9050".parse().unwrap())
        );
        assert_eq!(
            literal_addr("[::1]", 9050),
            Some("[::1]:9050".parse().unwrap())
        );
        assert_eq!(literal_addr("::1", 1), Some("[::1]:1".parse().unwrap()));
        assert_eq!(
            literal_addr("LocalHost", 5),
            Some("127.0.0.1:5".parse().unwrap())
        );
        assert_eq!(literal_addr("tor.example.com", 9050), None);
        assert_eq!(literal_addr("", 9050), None);
    }
}
