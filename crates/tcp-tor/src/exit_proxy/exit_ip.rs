//! The exit address of a checked proxy: `https://<check host>/api/ip` asked over the tunnel
//! that the check opened (Tor → exit proxy → check host). TLS keeps the proxy from answering
//! in the name of the check host.

use std::net::IpAddr;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
use tokio_rustls::rustls::pki_types::ServerName;
use tokio_rustls::rustls::{ClientConfig, RootCertStore, crypto::ring};

/// One limit for the TLS handshake and the request.
const TIMEOUT: Duration = Duration::from_secs(20);
const MAX_RESPONSE: u64 = 16 * 1024;

// `ring` is deprecated for its lack of post-quantum key exchange, which a public address does
// not need; `aws-lc-rs` would add a C build to the Windows cross-compilation.
#[allow(deprecated)]
fn connector() -> Option<TlsConnector> {
    static CONFIG: OnceLock<Option<Arc<ClientConfig>>> = OnceLock::new();
    let config = CONFIG.get_or_init(|| {
        let mut roots = RootCertStore::empty();
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        let builder = ClientConfig::builder_with_provider(Arc::new(ring::default_provider()));
        let builder = builder.with_safe_default_protocol_versions().ok()?;
        Some(Arc::new(builder.with_root_certificates(roots).with_no_client_auth()))
    });
    config.clone().map(TlsConnector::from)
}

/// `None` when the check host did not answer: the proxy itself works all the same.
pub(super) async fn exit_ip(stream: TcpStream, host: &str) -> Option<IpAddr> {
    let name = ServerName::try_from(host.to_owned()).ok()?;
    let work = async {
        let tls = connector()?.connect(name, stream).await;
        let tls = tls.inspect_err(|e| tracing::debug!("exit address: {e}")).ok()?;
        request(tls, host).await
    };
    tokio::time::timeout(TIMEOUT, work).await.ok().flatten()
}

async fn request(mut stream: impl AsyncRead + AsyncWrite + Unpin, host: &str) -> Option<IpAddr> {
    // HTTP/1.0: the answer is not chunked and ends with the connection.
    let request = format!("GET /api/ip HTTP/1.0\r\nHost: {host}\r\nConnection: close\r\n\r\n");
    stream.write_all(request.as_bytes()).await.ok()?;
    stream.flush().await.ok()?;
    let mut answer = Vec::new();
    // Servers may close without close_notify; what has arrived is still usable.
    let _ = stream.take(MAX_RESPONSE).read_to_end(&mut answer).await;
    parse(&String::from_utf8_lossy(&answer))
}

/// `{"IsTor":false,"IP":"203.0.113.7"}` after the headers of a 200 answer.
fn parse(answer: &str) -> Option<IpAddr> {
    let (head, body) = answer.split_once("\r\n\r\n")?;
    if head.split_ascii_whitespace().nth(1) != Some("200") {
        return None;
    }
    let value = body.split_once("\"IP\"")?.1.trim_start().strip_prefix(':')?;
    value.trim_start().strip_prefix('"')?.split_once('"')?.0.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_only_a_successful_answer() {
        let ok = "HTTP/1.1 200 OK\r\nServer: x\r\n\r\n";
        let ip = |body: &str| parse(&format!("{ok}{body}"));
        assert_eq!(ip(r#"{"IsTor":false,"IP":"203.0.113.7"}"#), "203.0.113.7".parse().ok());
        assert_eq!(ip(r#"{"IP" : "2001:db8::1"}"#), "2001:db8::1".parse().ok());
        assert_eq!(ip(r#"{"IP":"<script>"}"#), None);
        assert_eq!(ip("{}"), None);
        assert_eq!(parse("HTTP/1.1 503 Busy\r\n\r\n{\"IP\":\"203.0.113.7\"}"), None);
        assert_eq!(parse(""), None);
    }

    #[tokio::test]
    async fn asks_the_check_host_for_the_address() {
        let (client, mut server) = tokio::io::duplex(1024);
        let serve = async move {
            let mut buf = [0; 512];
            let n = server.read(&mut buf).await.unwrap();
            server.write_all(b"HTTP/1.1 200 OK\r\n\r\n{\"IP\":\"198.51.100.4\"}").await.unwrap();
            String::from_utf8_lossy(&buf[..n]).into_owned()
        };
        let (ip, sent) = tokio::join!(request(client, "check.example"), serve);
        assert_eq!(ip, "198.51.100.4".parse().ok());
        assert!(sent.starts_with("GET /api/ip HTTP/1.0\r\nHost: check.example\r\n"), "{sent}");
    }
}
