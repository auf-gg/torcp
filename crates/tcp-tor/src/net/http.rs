//! Port of `TSendHttpThread.Execute` and `TTcp.SendDataThroughProxy` (Main.pas).
//!
//! After Tor connects, the panel sends a `HEAD` request to the check URL (`CheckUrl`,
//! default `https://check.torproject.org`) through Tor's SOCKS5 or HTTP-tunnel port. The
//! request only exists to make Tor open a stream towards the check host, so the control
//! connection can learn the exit address from that stream; the response is not used.
//!
//! Proxy choice is the exact Delphi rule ([`use_socks`]); `0.0.0.0` / `::` listen hosts are
//! mapped to loopback like `GetHost` ([`super::get_host`]).
//!
//! Deviation: Synapse could run a TLS handshake when an SSL plug-in was present. Here an
//! `https` URL stops after the tunnel (SOCKS5 `CONNECT` or HTTP `CONNECT`) is established,
//! which is what makes Tor create the stream; no TLS handshake or HEAD is sent.

use std::net::SocketAddr;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::timeout;

use super::socks::{self, SocksError, SocksTarget};

/// Maximum number of response header bytes accepted (terminator included).
const MAX_HEADER: usize = 16 * 1024;
/// Maximum accepted URL length in bytes.
pub const MAX_URL_LEN: usize = 2048;

/// Check URL failure.
#[derive(Debug, thiserror::Error)]
pub enum HttpError {
    #[error("invalid check URL: {0}")]
    InvalidUrl(String),
    #[error("proxy error: {0}")]
    Socks(#[from] SocksError),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("operation timed out")]
    Timeout,
    #[error("HTTP proxy refused the tunnel: {0}")]
    TunnelRefused(String),
    #[error("malformed HTTP response")]
    BadResponse,
    #[error("HTTP response header too large")]
    TooLarge,
}

/// Which Tor port carries the check request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckProxy {
    /// Tor SOCKS5 port.
    Socks(SocketAddr),
    /// Tor HTTPTunnelPort.
    HttpTunnel(SocketAddr),
}

/// Result of the check request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CheckOutcome {
    /// HTTP status of the `HEAD` response (plain `http` URLs only).
    pub status: Option<u16>,
    /// True when the tunnel to the check host was established (Tor created the stream).
    pub tunnel_established: bool,
}

/// Parsed check URL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckUrl {
    pub https: bool,
    pub host: String,
    pub port: u16,
    pub path: String,
}

/// Inputs of the proxy choice made at the start of `TSendHttpThread.Execute`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProxyChoice {
    /// `UsedProxyType in [ptSocks, ptBoth]`.
    pub socks_enabled: bool,
    /// `miCheckIpProxyAuto.Checked`.
    pub auto: bool,
    /// `Circuit = ''` (no circuit has been recorded yet).
    pub circuit_empty: bool,
    /// `LastUserStreamProtocol in [SOCKS4, SOCKS5]`.
    pub last_user_stream_is_socks: bool,
    /// `miCheckIpProxySocks.Checked` (explicit "through SOCKS" choice when not auto).
    pub menu_socks: bool,
}

/// Exact Delphi rule: auto mode follows SOCKS availability while there is no circuit and the
/// protocol of the last user stream afterwards; otherwise SOCKS only when enabled and chosen.
pub fn use_socks(c: ProxyChoice) -> bool {
    if c.auto {
        if c.circuit_empty {
            c.socks_enabled
        } else {
            c.last_user_stream_is_socks
        }
    } else {
        c.socks_enabled && c.menu_socks
    }
}

/// Parses `[scheme://][user@]host[:port][/path]` (IPv6 hosts in brackets).
///
/// Hardened against request injection: the whole URL must be at most [`MAX_URL_LEN`] bytes
/// of printable ASCII without backslashes (any control character, whitespace or non-ASCII byte is rejected, so
/// CR/LF can never reach the request line or `Host` header) and the port must be 1..=65535.
pub fn parse_url(url: &str) -> Result<CheckUrl, HttpError> {
    let bad = || {
        HttpError::InvalidUrl(
            url.chars()
                .take(64)
                .collect::<String>()
                .escape_debug()
                .to_string(),
        )
    };
    if url.is_empty()
        || url.len() > MAX_URL_LEN
        || !url.bytes().all(|b| b.is_ascii_graphic() && b != b'\\')
    {
        return Err(bad());
    }
    let (https, rest) = match url.split_once("://") {
        Some((s, r)) if s.eq_ignore_ascii_case("https") => (true, r),
        Some((s, r)) if s.eq_ignore_ascii_case("http") => (false, r),
        Some(_) => return Err(bad()),
        None => (false, url),
    };
    let (authority, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    let authority = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    let (host, port) = if let Some(r) = authority.strip_prefix('[') {
        let (h, tail) = r.split_once(']').ok_or_else(bad)?;
        match tail.strip_prefix(':') {
            Some(p) => (h, Some(p)),
            None if tail.is_empty() => (h, None),
            None => return Err(bad()),
        }
    } else {
        match authority.rsplit_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (authority, None),
        }
    };
    if host.is_empty() || host.contains(['?', '#']) {
        return Err(bad());
    }
    let port = match port {
        Some(p) => p.parse::<u16>().ok().filter(|&p| p != 0).ok_or_else(bad)?,
        None if https => 443,
        None => 80,
    };
    Ok(CheckUrl {
        https,
        host: host.to_owned(),
        port,
        path: path.to_owned(),
    })
}

async fn with_timeout<T>(
    limit: Duration,
    fut: impl std::future::Future<Output = std::io::Result<T>>,
) -> Result<T, HttpError> {
    match timeout(limit, fut).await {
        Ok(r) => Ok(r?),
        Err(_) => Err(HttpError::Timeout),
    }
}

fn host_header(u: &CheckUrl) -> String {
    let host = if u.host.contains(':') {
        format!("[{}]", u.host)
    } else {
        u.host.clone()
    };
    let default = if u.https { 443 } else { 80 };
    if u.port == default {
        host
    } else {
        format!("{host}:{}", u.port)
    }
}

/// Reads the response header block under ONE deadline (`limit` for the whole header, so a
/// trickling server cannot extend it read by read). The full `CRLF CRLF` terminator must
/// arrive within [`MAX_HEADER`] bytes: otherwise [`HttpError::TooLarge`]; EOF before the
/// terminator is [`HttpError::BadResponse`]. Returns the bytes up to the terminator.
async fn read_head<R: AsyncReadExt + Unpin>(
    s: &mut R,
    limit: Duration,
) -> Result<Vec<u8>, HttpError> {
    let work = async {
        let mut buf: Vec<u8> = Vec::with_capacity(512);
        let mut chunk = [0u8; 1024];
        loop {
            let n = s.read(&mut chunk).await?;
            if n == 0 {
                return Err(HttpError::BadResponse);
            }
            // Re-scan only the region that can contain a terminator spanning the old end.
            let from = buf.len().saturating_sub(3);
            buf.extend_from_slice(&chunk[..n]);
            if let Some(i) = buf[from..].windows(4).position(|w| w == b"\r\n\r\n") {
                let end = from + i + 4;
                if end > MAX_HEADER {
                    return Err(HttpError::TooLarge);
                }
                buf.truncate(end);
                return Ok(buf);
            }
            if buf.len() >= MAX_HEADER {
                return Err(HttpError::TooLarge);
            }
        }
    };
    match timeout(limit, work).await {
        Ok(r) => r,
        Err(_) => Err(HttpError::Timeout),
    }
}

/// Status code from `HTTP/1.x NNN ...`.
pub fn parse_status(head: &[u8]) -> Option<u16> {
    let line_end = head
        .iter()
        .position(|&b| b == b'\r' || b == b'\n')
        .unwrap_or(head.len());
    let line = std::str::from_utf8(&head[..line_end]).ok()?;
    let mut it = line.split_ascii_whitespace();
    if !it.next()?.starts_with("HTTP/") {
        return None;
    }
    let code: u16 = it.next()?.parse().ok()?;
    (100..=599).contains(&code).then_some(code)
}

/// Sends the `HEAD` check request (see module docs). One `limit` applies to every step.
pub async fn send_check(
    proxy: CheckProxy,
    url: &str,
    limit: Duration,
) -> Result<CheckOutcome, HttpError> {
    let u = parse_url(url)?;
    let head_request = |target: &str| {
        format!(
            "HEAD {target} HTTP/1.1\r\nHost: {}\r\nUser-Agent: Mozilla/4.0 (compatible; Synapse)\r\nConnection: close\r\n\r\n",
            host_header(&u)
        )
    };
    match proxy {
        CheckProxy::Socks(addr) => {
            let target = SocksTarget {
                host: u.host.clone(),
                port: u.port,
            };
            let mut s = socks::connect(addr, &target, None, limit).await?;
            if u.https {
                return Ok(CheckOutcome {
                    status: None,
                    tunnel_established: true,
                });
            }
            with_timeout(limit, s.write_all(head_request(&u.path).as_bytes())).await?;
            let head = read_head(&mut s, limit).await?;
            Ok(CheckOutcome {
                status: Some(parse_status(&head).ok_or(HttpError::BadResponse)?),
                tunnel_established: true,
            })
        }
        CheckProxy::HttpTunnel(addr) => {
            let mut s = with_timeout(limit, TcpStream::connect(addr)).await?;
            if u.https {
                let hp = if u.host.contains(':') {
                    format!("[{}]:{}", u.host, u.port)
                } else {
                    format!("{}:{}", u.host, u.port)
                };
                let req = format!(
                    "CONNECT {hp} HTTP/1.1\r\nHost: {hp}\r\nUser-Agent: Mozilla/4.0 (compatible; Synapse)\r\nProxy-Connection: keep-alive\r\n\r\n"
                );
                with_timeout(limit, s.write_all(req.as_bytes())).await?;
                let head = read_head(&mut s, limit).await?;
                return match parse_status(&head) {
                    Some(c) if (200..300).contains(&c) => Ok(CheckOutcome {
                        status: None,
                        tunnel_established: true,
                    }),
                    Some(c) => Err(HttpError::TunnelRefused(c.to_string())),
                    None => Err(HttpError::BadResponse),
                };
            }
            let absolute = format!("http://{}{}", host_header(&u), u.path);
            with_timeout(limit, s.write_all(head_request(&absolute).as_bytes())).await?;
            let head = read_head(&mut s, limit).await?;
            Ok(CheckOutcome {
                status: Some(parse_status(&head).ok_or(HttpError::BadResponse)?),
                tunnel_established: true,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    const T: Duration = Duration::from_secs(5);

    #[test]
    fn parses_urls() {
        let u = parse_url("https://check.torproject.org").unwrap();
        assert_eq!(
            (u.https, u.host.as_str(), u.port, u.path.as_str()),
            (true, "check.torproject.org", 443, "/")
        );
        let u = parse_url("http://user@h.example:8080/a?b").unwrap();
        assert_eq!(
            (u.https, u.host.as_str(), u.port, u.path.as_str()),
            (false, "h.example", 8080, "/a?b")
        );
        let u = parse_url("http://[::1]:81/x").unwrap();
        assert_eq!((u.host.as_str(), u.port), ("::1", 81));
        assert_eq!(parse_url("example.org").unwrap().port, 80);
        assert!(parse_url("ftp://x").is_err());
        assert!(parse_url("http://").is_err());
        assert!(parse_url("http://h:99999").is_err());
        assert!(parse_url("http://h:0").is_err());
    }

    #[test]
    fn rejects_injection_and_oversize() {
        for u in [
            "http://h/a\r\nX-Evil: 1",
            "http://h/a\nb",
            "http://h/a b",
            "http://h\r\n/",
            " http://h/",
            "http://h/\t",
            "http://h/\u{0}",
            "http://h/é",
            "http://h\\@evil/",
            "",
        ] {
            assert!(parse_url(u).is_err(), "{u:?}");
        }
        let long = format!("http://h/{}", "a".repeat(MAX_URL_LEN));
        assert!(parse_url(&long).is_err());
        let ok = format!("http://h/{}", "a".repeat(MAX_URL_LEN - 10));
        assert!(parse_url(&ok).is_ok());
    }

    #[tokio::test]
    async fn header_limits() {
        // oversized without terminator
        let big = vec![b'a'; MAX_HEADER + 10];
        let mut r = &big[..];
        assert!(matches!(
            read_head(&mut r, T).await,
            Err(HttpError::TooLarge)
        ));
        // terminator only past the limit
        let mut late = vec![b'a'; MAX_HEADER];
        late.extend_from_slice(b"\r\n\r\n");
        let mut r = &late[..];
        assert!(matches!(
            read_head(&mut r, T).await,
            Err(HttpError::TooLarge)
        ));
        // EOF before terminator
        let mut r = &b"HTTP/1.1 200 OK\r\n"[..];
        assert!(matches!(
            read_head(&mut r, T).await,
            Err(HttpError::BadResponse)
        ));
        // terminator split across reads
        let (mut a, mut b) = tokio::io::duplex(64);
        tokio::spawn(async move {
            b.write_all(b"HTTP/1.1 204 No\r\n\r").await.unwrap();
            tokio::task::yield_now().await;
            b.write_all(b"\n").await.unwrap();
        });
        let h = read_head(&mut a, T).await.unwrap();
        assert_eq!(parse_status(&h), Some(204));
    }

    #[tokio::test]
    async fn slowloris_hits_single_deadline() {
        let (mut a, mut b) = tokio::io::duplex(64);
        tokio::spawn(async move {
            // a byte every 40 ms keeps each read alive but never finishes the header
            for _ in 0..100 {
                if b.write_all(b"x").await.is_err() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(40)).await;
            }
        });
        let t = std::time::Instant::now();
        let e = read_head(&mut a, Duration::from_millis(200))
            .await
            .unwrap_err();
        assert!(matches!(e, HttpError::Timeout));
        assert!(t.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn proxy_choice_matches_delphi() {
        let base = ProxyChoice {
            socks_enabled: true,
            auto: true,
            circuit_empty: true,
            last_user_stream_is_socks: false,
            menu_socks: false,
        };
        assert!(use_socks(base));
        assert!(!use_socks(ProxyChoice {
            circuit_empty: false,
            ..base
        }));
        assert!(use_socks(ProxyChoice {
            circuit_empty: false,
            last_user_stream_is_socks: true,
            ..base
        }));
        let manual = ProxyChoice {
            auto: false,
            ..base
        };
        assert!(!use_socks(manual));
        assert!(use_socks(ProxyChoice {
            menu_socks: true,
            ..manual
        }));
        assert!(!use_socks(ProxyChoice {
            menu_socks: true,
            socks_enabled: false,
            ..manual
        }));
    }

    #[test]
    fn status_parsing() {
        assert_eq!(parse_status(b"HTTP/1.1 200 OK\r\n\r\n"), Some(200));
        assert_eq!(parse_status(b"garbage"), None);
        assert_eq!(parse_status(b"HTTP/1.1 99 x"), None);
    }

    #[tokio::test]
    async fn head_through_fake_socks() {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut s, _) = l.accept().await.unwrap();
            let mut b = [0u8; 3];
            s.read_exact(&mut b).await.unwrap();
            s.write_all(&[5, 0]).await.unwrap();
            let mut r = [0u8; 4 + 1 + 1 + 2];
            s.read_exact(&mut r).await.unwrap();
            s.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).await.unwrap();
            let mut buf = [0u8; 512];
            let n = s.read(&mut buf).await.unwrap();
            assert!(buf[..n].starts_with(b"HEAD / HTTP/1.1\r\nHost: h:8080"));
            s.write_all(b"HTTP/1.1 200 OK\r\n\r\n").await.unwrap();
        });
        let out = send_check(CheckProxy::Socks(addr), "http://h:8080", T)
            .await
            .unwrap();
        assert_eq!(
            out,
            CheckOutcome {
                status: Some(200),
                tunnel_established: true
            }
        );
    }

    #[tokio::test]
    async fn https_through_http_tunnel() {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut s, _) = l.accept().await.unwrap();
            let mut buf = [0u8; 512];
            let n = s.read(&mut buf).await.unwrap();
            assert!(buf[..n].starts_with(b"CONNECT check.example:443 HTTP/1.1"));
            s.write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")
                .await
                .unwrap();
        });
        let out = send_check(CheckProxy::HttpTunnel(addr), "https://check.example", T)
            .await
            .unwrap();
        assert!(out.tunnel_established && out.status.is_none());
    }

    #[tokio::test]
    async fn http_tunnel_refusal() {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut s, _) = l.accept().await.unwrap();
            let mut buf = [0u8; 512];
            let _ = s.read(&mut buf).await;
            s.write_all(b"HTTP/1.1 502 Bad Gateway\r\n\r\n")
                .await
                .unwrap();
        });
        let e = send_check(CheckProxy::HttpTunnel(addr), "https://x.example", T)
            .await
            .unwrap_err();
        assert!(matches!(e, HttpError::TunnelRefused(_)));
    }
}
