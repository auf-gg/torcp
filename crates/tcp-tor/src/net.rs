//! Network helpers of the runtime: external-address checks, UPnP and local interfaces.
//!
//! Ports `TSendHttpThread` / `TTcp.SendDataThroughProxy`, `TDNSSendThread` /
//! `TTcp.GetDNSExternalAddress` / `TTcp.GetServerInfo` (Main.pas), `AddUPnPEntry`,
//! `RemoveUPnPEntry`, `TTcp.InitPortForwarding` and `GetLocalInterfaces` (Functions.pas).
//! Submodules hold the protocol code; [`NetHandle`] runs it as tokio tasks and reports to the
//! GUI through a bounded channel of [`NetEvent`]s followed by the waker.
//!
//! Event delivery: every event is a discrete, low-rate result. They are queued with
//! `try_send` on a bounded channel; when the GUI falls behind, the event is dropped and an
//! overflow flag is raised ([`NetHandle::take_overflow`]) so the GUI can simply re-request
//! the state. The waker is called right after each enqueue attempt.

pub mod dns;
pub mod http;
pub mod interfaces;
pub mod socks;
pub mod upnp;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use tokio::sync::mpsc;

use crate::Waker;
pub use http::{CheckOutcome, CheckProxy};
pub use upnp::{PortForwardingRequest, UpnpReport};

/// Default bound for every network step started through [`NetHandle`].
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(15);
const EVENT_QUEUE: usize = 32;

/// `GetHost`: maps wildcard listen addresses to loopback for outgoing connections.
pub fn get_host(host: &str) -> &str {
    match host {
        "0.0.0.0" => "127.0.0.1",
        "::" => "::1",
        other => other,
    }
}

/// Result reported to the GUI.
#[derive(Debug, Clone, PartialEq)]
pub enum NetEvent {
    /// `TSendHttpThread` finished (errors are rendered to text; Delphi ignored them).
    CheckFinished(Result<CheckOutcome, String>),
    /// `TDNSSendThread` finished: the new `ServerIPv4` text (`Trim(ls.Text)`), or an error.
    /// On success feed it through [`dns_completion`].
    DnsExternalAddress(Result<String, String>),
    /// `InitPortForwarding` finished; reports are empty unless it was a test.
    PortForwarding(Vec<UpnpReport>),
    /// `RemoveUPnPEntry` finished.
    UpnpRemoved,
}

/// Cloneable entry point; tasks are spawned on the ambient tokio runtime.
#[derive(Clone)]
pub struct NetHandle {
    tx: mpsc::Sender<NetEvent>,
    waker: Waker,
    overflow: Arc<AtomicBool>,
    timeout: Duration,
}

impl NetHandle {
    /// Creates a handle and the receiving end the GUI drains each frame.
    pub fn new(waker: Waker) -> (Self, mpsc::Receiver<NetEvent>) {
        let (tx, rx) = mpsc::channel(EVENT_QUEUE);
        (
            Self {
                tx,
                waker,
                overflow: Arc::new(AtomicBool::new(false)),
                timeout: DEFAULT_TIMEOUT,
            },
            rx,
        )
    }

    /// Overrides the per-step network timeout.
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// True (once) if events were dropped because the queue was full.
    pub fn take_overflow(&self) -> bool {
        self.overflow.swap(false, Ordering::AcqRel)
    }

    fn emit(&self, ev: NetEvent) {
        if self.tx.try_send(ev).is_err() {
            self.overflow.store(true, Ordering::Release);
        }
        (self.waker)();
    }

    /// `SendDataThroughProxy`: the caller applies the `(UsedProxyType <> ptNone) and
    /// (ConnectState = 2)` precondition and picks the proxy with [`http::use_socks`].
    pub fn send_data_through_proxy(&self, proxy: CheckProxy, check_url: String) {
        let me = self.clone();
        tokio::spawn(async move {
            let r = http::send_check(proxy, &check_url, me.timeout)
                .await
                .map_err(|e| e.to_string());
            me.emit(NetEvent::CheckFinished(r));
        });
    }

    /// `TDNSSendThread` (network part of `GetDNSExternalAddress`).
    pub fn query_dns_external_address(&self) {
        let me = self.clone();
        tokio::spawn(async move {
            let r = dns::get_external_address(me.timeout)
                .await
                .map_err(|e| e.to_string());
            me.emit(NetEvent::DnsExternalAddress(r));
        });
    }

    /// `InitPortForwarding` (the caller checks server mode and "use UPnP").
    pub fn init_port_forwarding(&self, mut req: PortForwardingRequest) {
        let me = self.clone();
        req.timeout = req.timeout.min(self.timeout).max(Duration::from_millis(1));
        tokio::spawn(async move {
            let reports = upnp::init_port_forwarding(&req).await;
            me.emit(NetEvent::PortForwarding(reports));
        });
    }

    /// `RemoveUPnPEntry`.
    pub fn remove_upnp_entries(&self, ports: Vec<u16>) {
        let me = self.clone();
        tokio::spawn(async move {
            upnp::remove_upnp_entries(&ports, me.timeout).await;
            me.emit(NetEvent::UpnpRemoved);
        });
    }
}

/// Inputs of `GetServerInfo` / `GetDNSExternalAddress`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ServerInfoInput {
    /// `cbxServerMode.ItemIndex > SERVER_MODE_NONE`.
    pub server_mode_enabled: bool,
    /// `cbUseOpenDNS.Checked`.
    pub use_open_dns: bool,
    /// `cbUseOpenDNSOnlyWhenUnknown.Checked`.
    pub only_when_unknown: bool,
    /// `ConnectState = 2`.
    pub connected: bool,
    /// `UpdateExternalIp` argument.
    pub update_external_ip: bool,
    /// `ValidAddress(ServerIPv4) = atIPv4`.
    pub known_ipv4: bool,
}

/// What the caller must do after `GetServerInfo`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerInfoAction {
    /// Server mode off or nothing to do.
    Nothing,
    /// Start the OpenDNS query ([`NetHandle::query_dns_external_address`]).
    QueryDns,
    /// `GetIpStage := 0; UpdateServerInfo` with the already known address.
    UseKnownAddress,
    /// `SendCommand('GETINFO address')`.
    GetInfoAddress,
    /// `UpdateServerInfo` right away (Tor not connected).
    UpdateNow,
}

/// `GetServerInfo` decision. `set_stage_one` is `GetIpStage := 1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ServerInfoPlan {
    pub set_stage_one: bool,
    pub action: ServerInfoAction,
}

/// Pure port of `GetServerInfo` (which calls `GetDNSExternalAddress`).
pub fn plan_server_info(i: ServerInfoInput) -> ServerInfoPlan {
    if !i.server_mode_enabled {
        return ServerInfoPlan {
            set_stage_one: false,
            action: ServerInfoAction::Nothing,
        };
    }
    let action = if i.use_open_dns && !i.only_when_unknown {
        if !i.update_external_ip && i.known_ipv4 {
            ServerInfoAction::UseKnownAddress
        } else {
            ServerInfoAction::QueryDns
        }
    } else if i.connected {
        if i.update_external_ip {
            ServerInfoAction::GetInfoAddress
        } else {
            ServerInfoAction::Nothing
        }
    } else {
        ServerInfoAction::UpdateNow
    };
    ServerInfoPlan {
        set_stage_one: true,
        action,
    }
}

/// What `TDNSSendThread.UpdateIpStage` does with a finished DNS answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DnsCompletion {
    /// `GetIpStage := 2` (Tor connected: continue with Tor's own address report).
    Stage2,
    /// `GetIpStage := 0; UpdateServerInfo`.
    UpdateNow,
}

/// `ServerIPv4 := Data` is the caller's; this returns the follow-up step.
pub fn dns_completion(connected: bool) -> DnsCompletion {
    if connected {
        DnsCompletion::Stage2
    } else {
        DnsCompletion::UpdateNow
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    fn input() -> ServerInfoInput {
        ServerInfoInput {
            server_mode_enabled: true,
            use_open_dns: false,
            only_when_unknown: false,
            connected: false,
            update_external_ip: true,
            known_ipv4: false,
        }
    }

    #[test]
    fn get_host_maps_wildcards() {
        assert_eq!(get_host("0.0.0.0"), "127.0.0.1");
        assert_eq!(get_host("::"), "::1");
        assert_eq!(get_host("10.0.0.1"), "10.0.0.1");
    }

    #[test]
    fn server_info_plan_matches_delphi() {
        use ServerInfoAction::*;
        let p = |f: fn(&mut ServerInfoInput)| {
            let mut i = input();
            f(&mut i);
            plan_server_info(i)
        };
        assert_eq!(
            p(|i| i.server_mode_enabled = false),
            ServerInfoPlan {
                set_stage_one: false,
                action: Nothing
            }
        );
        assert_eq!(p(|_| {}).action, UpdateNow);
        assert_eq!(p(|i| i.connected = true).action, GetInfoAddress);
        assert_eq!(
            p(|i| {
                i.connected = true;
                i.update_external_ip = false
            })
            .action,
            Nothing
        );
        assert_eq!(p(|i| i.use_open_dns = true).action, QueryDns);
        assert_eq!(
            p(|i| {
                i.use_open_dns = true;
                i.update_external_ip = false
            })
            .action,
            QueryDns
        );
        assert_eq!(
            p(|i| {
                i.use_open_dns = true;
                i.update_external_ip = false;
                i.known_ipv4 = true
            })
            .action,
            UseKnownAddress
        );
        // "only when unknown" disables the DNS path in GetServerInfo
        assert_eq!(
            p(|i| {
                i.use_open_dns = true;
                i.only_when_unknown = true
            })
            .action,
            UpdateNow
        );
        assert!(p(|i| i.use_open_dns = true).set_stage_one);
    }

    #[test]
    fn dns_completion_stage() {
        assert_eq!(dns_completion(true), DnsCompletion::Stage2);
        assert_eq!(dns_completion(false), DnsCompletion::UpdateNow);
    }

    #[tokio::test]
    async fn events_then_waker_and_overflow() {
        let wakes = Arc::new(AtomicUsize::new(0));
        let w = wakes.clone();
        let waker: Waker = Arc::new(move || {
            w.fetch_add(1, Ordering::SeqCst);
        });
        let (h, mut rx) = NetHandle::new(waker);
        h.emit(NetEvent::UpnpRemoved);
        assert_eq!(wakes.load(Ordering::SeqCst), 1);
        assert_eq!(rx.try_recv().ok(), Some(NetEvent::UpnpRemoved));
        for _ in 0..EVENT_QUEUE + 3 {
            h.emit(NetEvent::UpnpRemoved);
        }
        assert!(h.take_overflow());
        assert!(!h.take_overflow());
    }

    #[tokio::test]
    async fn check_task_reports_failure_event() {
        let waker: Waker = Arc::new(|| {});
        let (h, mut rx) = NetHandle::new(waker);
        let h = h.with_timeout(Duration::from_millis(300));
        h.send_data_through_proxy(
            CheckProxy::Socks("127.0.0.1:1".parse().unwrap()),
            "http://x.invalid".into(),
        );
        let ev = tokio::time::timeout(Duration::from_secs(5), rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(ev, NetEvent::CheckFinished(Err(_))));
    }
}
