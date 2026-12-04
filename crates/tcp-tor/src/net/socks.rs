//! Minimal SOCKS5 client (RFC 1928 / RFC 1929 plus Tor's `RESOLVE` extension).
//!
//! Replaces the Synapse `TTCPBlockSocket` SOCKS5 support used by `TSendHttpThread.Execute`
//! (Main.pas) and the SOCKS5 chaining done in `ExitProxy.pas`. The exit-proxy module
//! negotiates the *same* stream twice: first with Tor, then (through Tor) with the external
//! proxy, so [`negotiate`] and [`connect_target`] work on an already connected stream.
//!
//! Every read and write is bounded by a timeout and every frame by its protocol maximum.
//! Credentials are never written to logs: [`SocksAuth`] has a redacting `Debug`.

use std::fmt;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::timeout;

const VER: u8 = 5;
const METHOD_NONE: u8 = 0x00;
const METHOD_USERPASS: u8 = 0x02;
const METHOD_REJECTED: u8 = 0xFF;
const CMD_CONNECT: u8 = 0x01;
/// Tor extension: resolve a host name through the exit relay.
const CMD_RESOLVE: u8 = 0xF0;
const ATYP_V4: u8 = 1;
const ATYP_DOMAIN: u8 = 3;
const ATYP_V6: u8 = 4;

/// Username/password sub-negotiation credentials (RFC 1929).
#[derive(Clone, PartialEq, Eq)]
pub struct SocksAuth {
    pub username: String,
    pub password: String,
}

impl fmt::Debug for SocksAuth {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SocksAuth")
            .field("username", &"<redacted>")
            .field("password", &"<redacted>")
            .finish()
    }
}

/// Destination of a SOCKS `CONNECT` or `RESOLVE`: a host name or IP literal and a port.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SocksTarget {
    pub host: String,
    pub port: u16,
}

/// SOCKS client failure.
#[derive(Debug, thiserror::Error)]
pub enum SocksError {
    #[error("I/O error: {0}")]
    Io(#[from] io::Error),
    #[error("SOCKS operation timed out")]
    Timeout,
    #[error("invalid SOCKS reply: {0}")]
    Protocol(&'static str),
    #[error("SOCKS server accepts no offered authentication method")]
    NoAcceptableMethod,
    #[error("SOCKS server requires credentials but none were supplied")]
    AuthRequired,
    #[error("SOCKS authentication rejected")]
    AuthFailed,
    #[error("SOCKS request failed: {}", reply_text(*.0))]
    Reply(u8),
    #[error("invalid target or credentials: {0}")]
    InvalidArgument(&'static str),
}

/// Human readable text of a SOCKS5 reply code (RFC 1928 §6 and Tor's extensions).
pub fn reply_text(code: u8) -> &'static str {
    match code {
        0x00 => "succeeded",
        0x01 => "general SOCKS server failure",
        0x02 => "connection not allowed by ruleset",
        0x03 => "network unreachable",
        0x04 => "host unreachable",
        0x05 => "connection refused",
        0x06 => "TTL expired",
        0x07 => "command not supported",
        0x08 => "address type not supported",
        0xF0 => "onion service descriptor cannot be found",
        0xF1 => "onion service descriptor is invalid",
        0xF2 => "onion service introduction failed",
        0xF3 => "onion service rendezvous failed",
        0xF4 => "onion service missing client authorization",
        0xF5 => "onion service wrong client authorization",
        0xF6 => "onion service invalid address",
        0xF7 => "onion service introduction timed out",
        _ => "unknown error",
    }
}

async fn io_timeout<T>(
    limit: Duration,
    fut: impl std::future::Future<Output = io::Result<T>>,
) -> Result<T, SocksError> {
    match timeout(limit, fut).await {
        Ok(r) => r.map_err(SocksError::Io),
        Err(_) => Err(SocksError::Timeout),
    }
}

/// Connects to `proxy`, negotiates and issues `CONNECT target`. The whole operation
/// (TCP connect included) shares one `timeout` budget per step.
pub async fn connect(
    proxy: SocketAddr,
    target: &SocksTarget,
    auth: Option<&SocksAuth>,
    limit: Duration,
) -> Result<TcpStream, SocksError> {
    let mut stream = io_timeout(limit, TcpStream::connect(proxy)).await?;
    stream.set_nodelay(true).ok();
    negotiate(&mut stream, auth, limit).await?;
    connect_target(&mut stream, target, limit).await?;
    Ok(stream)
}

/// Method selection and (when chosen by the server) username/password authentication.
pub async fn negotiate(
    stream: &mut TcpStream,
    auth: Option<&SocksAuth>,
    limit: Duration,
) -> Result<(), SocksError> {
    let mut hello = vec![VER];
    match auth {
        Some(_) => hello.extend_from_slice(&[2, METHOD_NONE, METHOD_USERPASS]),
        None => hello.extend_from_slice(&[1, METHOD_NONE]),
    }
    io_timeout(limit, stream.write_all(&hello)).await?;
    let mut reply = [0u8; 2];
    io_timeout(limit, stream.read_exact(&mut reply)).await?;
    if reply[0] != VER {
        return Err(SocksError::Protocol("bad version in method reply"));
    }
    match reply[1] {
        METHOD_NONE => Ok(()),
        METHOD_USERPASS => {
            let auth = auth.ok_or(SocksError::AuthRequired)?;
            let frame = build_auth_frame(auth)?;
            io_timeout(limit, stream.write_all(&frame)).await?;
            let mut r = [0u8; 2];
            io_timeout(limit, stream.read_exact(&mut r)).await?;
            if r[0] != 1 {
                return Err(SocksError::Protocol("bad version in auth reply"));
            }
            if r[1] != 0 {
                Err(SocksError::AuthFailed)
            } else {
                Ok(())
            }
        }
        METHOD_REJECTED => Err(SocksError::NoAcceptableMethod),
        _ => Err(SocksError::Protocol("server selected an unoffered method")),
    }
}

fn build_auth_frame(auth: &SocksAuth) -> Result<Vec<u8>, SocksError> {
    let (u, p) = (auth.username.as_bytes(), auth.password.as_bytes());
    if u.len() > 255 || p.len() > 255 {
        return Err(SocksError::InvalidArgument(
            "credentials longer than 255 bytes",
        ));
    }
    let mut f = Vec::with_capacity(3 + u.len() + p.len());
    f.push(1);
    f.push(u.len() as u8);
    f.extend_from_slice(u);
    f.push(p.len() as u8);
    f.extend_from_slice(p);
    Ok(f)
}

/// Encodes ATYP + address + port of a target. Hosts that parse as IP literals (optionally in
/// brackets) use the binary forms, everything else is sent as a domain name.
fn encode_target(target: &SocksTarget) -> Result<Vec<u8>, SocksError> {
    let host = target.host.trim();
    let host = host
        .strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .unwrap_or(host);
    let mut out = Vec::new();
    match host.parse::<IpAddr>() {
        Ok(IpAddr::V4(a)) => {
            out.push(ATYP_V4);
            out.extend_from_slice(&a.octets());
        }
        Ok(IpAddr::V6(a)) => {
            out.push(ATYP_V6);
            out.extend_from_slice(&a.octets());
        }
        Err(_) => {
            let b = host.as_bytes();
            if b.is_empty() || b.len() > 255 {
                return Err(SocksError::InvalidArgument(
                    "host name length must be 1..=255",
                ));
            }
            out.push(ATYP_DOMAIN);
            out.push(b.len() as u8);
            out.extend_from_slice(b);
        }
    }
    out.extend_from_slice(&target.port.to_be_bytes());
    Ok(out)
}

/// Reads a reply frame; returns the bound/resolved address.
async fn read_reply(stream: &mut TcpStream, limit: Duration) -> Result<(u8, Addr), SocksError> {
    let mut head = [0u8; 4];
    io_timeout(limit, stream.read_exact(&mut head)).await?;
    if head[0] != VER {
        return Err(SocksError::Protocol("bad version in reply"));
    }
    if head[2] != 0 {
        return Err(SocksError::Protocol("non-zero reserved byte in reply"));
    }
    let addr = match head[3] {
        ATYP_V4 => {
            let mut b = [0u8; 4];
            io_timeout(limit, stream.read_exact(&mut b)).await?;
            Addr::Ip(IpAddr::V4(Ipv4Addr::from(b)))
        }
        ATYP_V6 => {
            let mut b = [0u8; 16];
            io_timeout(limit, stream.read_exact(&mut b)).await?;
            Addr::Ip(IpAddr::V6(Ipv6Addr::from(b)))
        }
        ATYP_DOMAIN => {
            let mut l = [0u8; 1];
            io_timeout(limit, stream.read_exact(&mut l)).await?;
            if l[0] == 0 {
                return Err(SocksError::Protocol("zero-length domain in reply"));
            }
            let mut b = vec![0u8; l[0] as usize];
            io_timeout(limit, stream.read_exact(&mut b)).await?;
            Addr::Domain
        }
        _ => return Err(SocksError::Protocol("unknown address type in reply")),
    };
    let mut port = [0u8; 2];
    io_timeout(limit, stream.read_exact(&mut port)).await?;
    Ok((head[1], addr))
}

#[derive(Debug)]
enum Addr {
    Ip(IpAddr),
    Domain,
}

/// Sends `CONNECT target` on an already negotiated stream and waits for the reply. On
/// success the stream carries raw application data.
pub async fn connect_target(
    stream: &mut TcpStream,
    target: &SocksTarget,
    limit: Duration,
) -> Result<(), SocksError> {
    if target.port == 0 {
        return Err(SocksError::InvalidArgument("CONNECT port must not be 0"));
    }
    let mut req = vec![VER, CMD_CONNECT, 0];
    req.extend_from_slice(&encode_target(target)?);
    io_timeout(limit, stream.write_all(&req)).await?;
    let (rep, _) = read_reply(stream, limit).await?;
    if rep != 0 {
        Err(SocksError::Reply(rep))
    } else {
        Ok(())
    }
}

/// Resolves `host` through Tor's SOCKS `RESOLVE` extension (the lookup is done by the exit
/// relay, never by the local resolver). Opens its own connection to the proxy.
pub async fn resolve(
    proxy: SocketAddr,
    host: &str,
    auth: Option<&SocksAuth>,
    limit: Duration,
) -> Result<IpAddr, SocksError> {
    let mut stream = io_timeout(limit, TcpStream::connect(proxy)).await?;
    negotiate(&mut stream, auth, limit).await?;
    let target = SocksTarget {
        host: host.to_owned(),
        port: 0,
    };
    let mut req = vec![VER, CMD_RESOLVE, 0];
    req.extend_from_slice(&encode_target(&target)?);
    io_timeout(limit, stream.write_all(&req)).await?;
    let (rep, addr) = read_reply(&mut stream, limit).await?;
    if rep != 0 {
        return Err(SocksError::Reply(rep));
    }
    match addr {
        Addr::Ip(ip) => Ok(ip),
        Addr::Domain => Err(SocksError::Protocol("RESOLVE returned a domain name")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    const T: Duration = Duration::from_secs(5);

    async fn fake(
        script: impl FnOnce(
            TcpStream,
        ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>
        + Send
        + 'static,
    ) -> SocketAddr {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move {
            if let Ok((s, _)) = l.accept().await {
                script(s).await;
            }
        });
        addr
    }

    #[test]
    fn debug_redacts_credentials() {
        let a = SocksAuth {
            username: "bob".into(),
            password: "hunter2".into(),
        };
        let s = format!("{a:?}");
        assert!(!s.contains("bob") && !s.contains("hunter2"));
    }

    #[test]
    fn encodes_targets() {
        let t = |h: &str| SocksTarget {
            host: h.into(),
            port: 80,
        };
        assert_eq!(
            encode_target(&t("1.2.3.4")).unwrap(),
            [1, 1, 2, 3, 4, 0, 80]
        );
        assert_eq!(
            encode_target(&t("a.b")).unwrap(),
            [3, 3, b'a', b'.', b'b', 0, 80]
        );
        assert_eq!(encode_target(&t("[::1]")).unwrap()[0], ATYP_V6);
        assert!(encode_target(&t("")).is_err());
        assert!(encode_target(&t(&"x".repeat(256))).is_err());
    }

    #[tokio::test]
    async fn connect_no_auth() {
        let addr = fake(|mut s| {
            Box::pin(async move {
                let mut b = [0u8; 3];
                s.read_exact(&mut b).await.unwrap();
                assert_eq!(b, [5, 1, 0]);
                s.write_all(&[5, 0]).await.unwrap();
                let mut r = [0u8; 4 + 1 + 3 + 2];
                s.read_exact(&mut r).await.unwrap();
                assert_eq!(&r[..4], &[5, 1, 0, 3]);
                s.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).await.unwrap();
                s.write_all(b"hi").await.unwrap();
            })
        })
        .await;
        let mut st = connect(
            addr,
            &SocksTarget {
                host: "a.b".into(),
                port: 443,
            },
            None,
            T,
        )
        .await
        .unwrap();
        let mut b = [0u8; 2];
        st.read_exact(&mut b).await.unwrap();
        assert_eq!(&b, b"hi");
    }

    #[tokio::test]
    async fn unresolvable_hostname_is_sent_verbatim_as_domain() {
        // The fake server sees the name itself (ATYP 3), proving no local DNS lookup happens.
        const NAME: &str = "no-such-host.unresolvable.invalid";
        let addr = fake(|mut s| {
            Box::pin(async move {
                let mut b = [0u8; 3];
                s.read_exact(&mut b).await.unwrap();
                s.write_all(&[5, 0]).await.unwrap();
                let mut head = [0u8; 5];
                s.read_exact(&mut head).await.unwrap();
                assert_eq!(&head[..4], &[5, 1, 0, ATYP_DOMAIN]);
                let mut name = vec![0u8; head[4] as usize + 2];
                s.read_exact(&mut name).await.unwrap();
                assert_eq!(&name[..name.len() - 2], NAME.as_bytes());
                assert_eq!(&name[name.len() - 2..], &[0x01, 0xBB]);
                s.write_all(&[5, 4, 0, 1, 0, 0, 0, 0, 0, 0]).await.unwrap();
            })
        })
        .await;
        // Server refuses (host unreachable): the error is returned, never a direct fallback.
        let e = connect(
            addr,
            &SocksTarget {
                host: NAME.into(),
                port: 443,
            },
            None,
            T,
        )
        .await
        .unwrap_err();
        assert!(matches!(e, SocksError::Reply(4)), "{e}");
    }

    #[tokio::test]
    async fn userpass_and_failure_reply() {
        let addr = fake(|mut s| {
            Box::pin(async move {
                let mut b = [0u8; 4];
                s.read_exact(&mut b).await.unwrap();
                assert_eq!(b, [5, 2, 0, 2]);
                s.write_all(&[5, 2]).await.unwrap();
                let mut a = [0u8; 1 + 1 + 1 + 1 + 1];
                s.read_exact(&mut a).await.unwrap();
                assert_eq!(a, [1, 1, b'u', 1, b'p']);
                s.write_all(&[1, 0]).await.unwrap();
                let mut r = [0u8; 10];
                s.read_exact(&mut r).await.unwrap();
                s.write_all(&[5, 5, 0, 1, 0, 0, 0, 0, 0, 0]).await.unwrap();
            })
        })
        .await;
        let auth = SocksAuth {
            username: "u".into(),
            password: "p".into(),
        };
        let e = connect(
            addr,
            &SocksTarget {
                host: "1.1.1.1".into(),
                port: 1,
            },
            Some(&auth),
            T,
        )
        .await
        .unwrap_err();
        assert!(matches!(e, SocksError::Reply(5)), "{e}");
    }

    #[tokio::test]
    async fn auth_rejected_and_required() {
        let addr = fake(|mut s| {
            Box::pin(async move {
                let mut b = [0u8; 4];
                s.read_exact(&mut b).await.unwrap();
                s.write_all(&[5, 2]).await.unwrap();
                let mut a = [0u8; 5];
                s.read_exact(&mut a).await.unwrap();
                s.write_all(&[1, 1]).await.unwrap();
            })
        })
        .await;
        let auth = SocksAuth {
            username: "u".into(),
            password: "p".into(),
        };
        let mut st = TcpStream::connect(addr).await.unwrap();
        assert!(matches!(
            negotiate(&mut st, Some(&auth), T).await,
            Err(SocksError::AuthFailed)
        ));

        let addr = fake(|mut s| {
            Box::pin(async move {
                let mut b = [0u8; 3];
                s.read_exact(&mut b).await.unwrap();
                s.write_all(&[5, 2]).await.unwrap();
            })
        })
        .await;
        let mut st = TcpStream::connect(addr).await.unwrap();
        assert!(matches!(
            negotiate(&mut st, None, T).await,
            Err(SocksError::AuthRequired)
        ));
    }

    #[tokio::test]
    async fn double_negotiation_on_one_stream() {
        let addr = fake(|mut s| {
            Box::pin(async move {
                for _ in 0..2 {
                    let mut b = [0u8; 3];
                    s.read_exact(&mut b).await.unwrap();
                    s.write_all(&[5, 0]).await.unwrap();
                    let mut r = [0u8; 10];
                    s.read_exact(&mut r).await.unwrap();
                    s.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).await.unwrap();
                }
            })
        })
        .await;
        let mut st = TcpStream::connect(addr).await.unwrap();
        for _ in 0..2 {
            negotiate(&mut st, None, T).await.unwrap();
            connect_target(
                &mut st,
                &SocksTarget {
                    host: "1.2.3.4".into(),
                    port: 9,
                },
                T,
            )
            .await
            .unwrap();
        }
    }

    #[tokio::test]
    async fn resolve_via_tor_extension() {
        let addr = fake(|mut s| {
            Box::pin(async move {
                let mut b = [0u8; 3];
                s.read_exact(&mut b).await.unwrap();
                s.write_all(&[5, 0]).await.unwrap();
                let mut r = [0u8; 4 + 1 + 3 + 2];
                s.read_exact(&mut r).await.unwrap();
                assert_eq!(&r[..3], &[5, 0xF0, 0]);
                s.write_all(&[5, 0, 0, 1, 9, 8, 7, 6, 0, 0]).await.unwrap();
            })
        })
        .await;
        assert_eq!(
            resolve(addr, "a.b", None, T).await.unwrap(),
            "9.8.7.6".parse::<IpAddr>().unwrap()
        );
    }

    #[tokio::test]
    async fn timeout_on_silent_server() {
        let addr = fake(|s| {
            Box::pin(async move {
                tokio::time::sleep(Duration::from_secs(3)).await;
                drop(s);
            })
        })
        .await;
        let e = connect(
            addr,
            &SocksTarget {
                host: "a.b".into(),
                port: 1,
            },
            None,
            Duration::from_millis(100),
        )
        .await
        .unwrap_err();
        assert!(matches!(e, SocksError::Timeout));
    }

    #[tokio::test]
    async fn malformed_reply_rsv_and_domain_length() {
        for reply in [
            vec![5u8, 0, 1, 1, 0, 0, 0, 0, 0, 0],  // RSV != 0
            vec![5u8, 0, 0, ATYP_DOMAIN, 0, 0, 0], // zero-length domain
        ] {
            let addr = fake(move |mut s| {
                Box::pin(async move {
                    let mut b = [0u8; 3];
                    s.read_exact(&mut b).await.unwrap();
                    s.write_all(&[5, 0]).await.unwrap();
                    let mut r = [0u8; 10];
                    s.read_exact(&mut r).await.unwrap();
                    s.write_all(&reply).await.unwrap();
                })
            })
            .await;
            let e = connect(
                addr,
                &SocksTarget {
                    host: "1.2.3.4".into(),
                    port: 9,
                },
                None,
                T,
            )
            .await
            .unwrap_err();
            assert!(matches!(e, SocksError::Protocol(_)), "{e}");
        }
    }

    #[tokio::test]
    async fn connect_port_zero_rejected() {
        let addr = fake(|mut s| {
            Box::pin(async move {
                let mut b = [0u8; 3];
                s.read_exact(&mut b).await.unwrap();
                s.write_all(&[5, 0]).await.unwrap();
            })
        })
        .await;
        let e = connect(
            addr,
            &SocksTarget {
                host: "a.b".into(),
                port: 0,
            },
            None,
            T,
        )
        .await
        .unwrap_err();
        assert!(matches!(e, SocksError::InvalidArgument(_)), "{e}");
    }

    #[tokio::test]
    async fn bad_version_rejected() {
        let addr = fake(|mut s| {
            Box::pin(async move {
                let mut b = [0u8; 3];
                s.read_exact(&mut b).await.unwrap();
                s.write_all(&[4, 0]).await.unwrap();
            })
        })
        .await;
        let mut st = TcpStream::connect(addr).await.unwrap();
        assert!(matches!(
            negotiate(&mut st, None, T).await,
            Err(SocksError::Protocol(_))
        ));
    }
}
