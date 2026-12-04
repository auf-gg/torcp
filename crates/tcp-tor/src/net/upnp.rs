//! Port of `AddUPnPEntry`, `RemoveUPnPEntry` (Functions.pas) and `TTcp.InitPortForwarding`
//! (Main.pas) on top of `igd-next` (Delphi used the Windows `HNetCfg.NATUPnP` COM object).
//!
//! For every private LAN address a TCP mapping `port -> lan_ip:port` (lease 0 = permanent,
//! description `ORPort` / `PTPort`) is requested from the gateway reachable from that
//! interface (SSDP is bound to the LAN address). With `test` set (the "Check UPnP" button),
//! a per-interface report line is produced and the mapping is removed again when Tor is not
//! running (`ConnectState = 0`), exactly like Delphi. Errors never propagate otherwise: a
//! failed mapping is silent unless testing.
//!
//! Every network step is bounded by the supplied timeout.

use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

use igd_next::aio::tokio::search_gateway;
use igd_next::{PortMappingProtocol, SearchOptions};
use tokio::time::timeout;

use super::interfaces::is_private;

/// UPnP step failure.
#[derive(Debug, thiserror::Error)]
pub enum UpnpError {
    #[error("gateway discovery failed: {0}")]
    Search(String),
    #[error("port mapping request failed: {0}")]
    Mapping(String),
    #[error("UPnP operation timed out")]
    Timeout,
}

/// Outcome for one `(lan address, port)` pair, used to build `UPnPMsg`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpnpReport {
    pub lan_ip: IpAddr,
    pub port: u16,
    pub ok: bool,
}

impl UpnpReport {
    /// `FormatMsg`: `LanIp : Port - <text>` + CRLF. `text` is the translated string `245`
    /// (success) or `247` (failure); see [`Self::ok`].
    pub fn format_line(&self, text: &str) -> String {
        format!("{} : {} - {}\r\n", self.lan_ip, self.port, text)
    }
}

/// Parameters of `InitPortForwarding`.
#[derive(Debug, Clone)]
pub struct PortForwardingRequest {
    /// Local interface addresses (`GetLocalInterfaces(ls, False, ...)`).
    pub interfaces: Vec<String>,
    pub or_port: u16,
    /// Transport (`PTPort`) port, only for a bridge with a pluggable transport.
    pub transport_port: Option<u16>,
    /// Test mode (button): collect reports and undo the mapping when `tor_stopped`.
    pub test: bool,
    /// `ConnectState = 0`.
    pub tor_stopped: bool,
    pub timeout: Duration,
}

fn search_options(bind: Option<IpAddr>, limit: Duration) -> SearchOptions {
    let mut o = SearchOptions::default();
    if let Some(ip) = bind {
        o.bind_addr = SocketAddr::new(ip, 0);
    }
    o.timeout = Some(limit);
    o.single_search_timeout = Some(limit.min(Duration::from_secs(5)));
    o
}

async fn gateway(
    bind: Option<IpAddr>,
    limit: Duration,
) -> Result<igd_next::aio::Gateway<igd_next::aio::tokio::Tokio>, UpnpError> {
    match timeout(limit, search_gateway(search_options(bind, limit))).await {
        Ok(Ok(g)) => Ok(g),
        Ok(Err(e)) => Err(UpnpError::Search(e.to_string())),
        Err(_) => Err(UpnpError::Timeout),
    }
}

/// `AddUPnPEntry`: maps `port` (TCP) to `lan_ip:port`. When `test` and `remove_after_test`
/// (Tor stopped) the mapping is deleted again.
pub async fn add_upnp_entry(
    port: u16,
    desc: &str,
    lan_ip: IpAddr,
    test: bool,
    remove_after_test: bool,
    limit: Duration,
) -> Result<(), UpnpError> {
    let gw = gateway(Some(lan_ip), limit).await?;
    let local = SocketAddr::new(lan_ip, port);
    match timeout(
        limit,
        gw.add_port(PortMappingProtocol::TCP, port, local, 0, desc),
    )
    .await
    {
        Ok(Ok(())) => {}
        Ok(Err(e)) => return Err(UpnpError::Mapping(e.to_string())),
        Err(_) => return Err(UpnpError::Timeout),
    }
    if test && remove_after_test {
        // Delphi ignores a failing removal here (the exception handler just exits).
        let _ = timeout(limit, gw.remove_port(PortMappingProtocol::TCP, port)).await;
    }
    Ok(())
}

/// `RemoveUPnPEntry`: removes the TCP mappings of the non-zero ports. All zero → no-op.
pub async fn remove_upnp_entries(ports: &[u16], limit: Duration) {
    if ports.iter().all(|&p| p == 0) {
        return;
    }
    let Ok(gw) = gateway(None, limit).await else {
        return;
    };
    for &p in ports.iter().filter(|&&p| p != 0) {
        let _ = timeout(limit, gw.remove_port(PortMappingProtocol::TCP, p)).await;
    }
}

/// `InitPortForwarding`: tries each private interface address. Returns the per-address
/// reports when `test` is set (empty otherwise, as Delphi only builds `UPnPMsg` when testing).
pub async fn init_port_forwarding(req: &PortForwardingRequest) -> Vec<UpnpReport> {
    let mut reports = Vec::new();
    for iface in &req.interfaces {
        let Ok(ip) = iface.trim().parse::<IpAddr>() else {
            continue;
        };
        if !is_private(ip) {
            continue;
        }
        let mut jobs: Vec<(u16, &str)> = vec![(req.or_port, "ORPort")];
        if let Some(p) = req.transport_port {
            jobs.push((p, "PTPort"));
        }
        for (port, desc) in jobs {
            let ok = add_upnp_entry(port, desc, ip, req.test, req.tor_stopped, req.timeout)
                .await
                .is_ok();
            if req.test {
                reports.push(UpnpReport {
                    lan_ip: ip,
                    port,
                    ok,
                });
            }
        }
    }
    reports
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn report_line_format() {
        let r = UpnpReport {
            lan_ip: "192.168.1.2".parse().unwrap(),
            port: 9001,
            ok: true,
        };
        assert_eq!(r.format_line("OK"), "192.168.1.2 : 9001 - OK\r\n");
    }

    #[tokio::test]
    async fn remove_with_zero_ports_is_noop() {
        remove_upnp_entries(&[0, 0], Duration::from_millis(10)).await;
        remove_upnp_entries(&[], Duration::from_millis(10)).await;
    }

    #[tokio::test]
    async fn skips_non_private_and_garbage_interfaces() {
        let req = PortForwardingRequest {
            interfaces: vec![
                "127.0.0.1".into(),
                "0.0.0.0".into(),
                "8.8.8.8".into(),
                "junk".into(),
            ],
            or_port: 9001,
            transport_port: Some(9002),
            test: true,
            tor_stopped: true,
            timeout: Duration::from_millis(50),
        };
        assert!(init_port_forwarding(&req).await.is_empty());
    }

    #[tokio::test]
    async fn unreachable_gateway_reports_failure_when_testing() {
        let req = PortForwardingRequest {
            interfaces: vec!["10.254.254.254".into()],
            or_port: 9001,
            transport_port: None,
            test: true,
            tor_stopped: true,
            timeout: Duration::from_millis(200),
        };
        let r = init_port_forwarding(&req).await;
        assert_eq!(r.len(), 1);
        assert!(!r[0].ok);
        let silent = PortForwardingRequest { test: false, ..req };
        assert!(init_port_forwarding(&silent).await.is_empty());
    }
}
