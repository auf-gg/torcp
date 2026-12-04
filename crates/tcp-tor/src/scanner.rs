//! Network scanner: ping measurement and "alive" (TCP port) detection of relays, bridges
//! and fallback directories.
//!
//! Ports from `source/Main.pas` / `source/Functions.pas`:
//!
//! * `TScanThread.Execute` (Main.pas 2171) → [`start_scan`] (launcher loop: concurrency limit,
//!   portion size + pause between portions, cancellation) and the target-list construction
//!   (`AddDataInternal` / `AddToScanList`) → [`ScanTargetList`] and [`needs_scan`].
//! * `TScanItemThread.Execute` (Main.pas 2111) → per-target task (attempts, delay between
//!   attempts, `PING_DEAD`/`PORT_DEAD` results, results dropped on cancellation).
//! * `TPing` / `SendPing` (Main.pas 1853) → [`send_ping`] (Windows `IcmpSendEcho2`, Linux
//!   unprivileged ICMP datagram socket, TCP-connect RTT fallback).
//! * `PortTCPIsOpen` (Functions.pas 3113) → [`port_tcp_is_open`].
//! * `TTcp.ScanNetwork` (13402), `TTcp.ScanStart` (13322) and the scheduling half of
//!   `TTcp.tmScannerTimer` (13510) → the pure [`ScanSchedule`] state machine.
//!
//! The scanner never touches shared state: it reports results as [`ScanEvent`]s (the owner
//! applies `SetPingValue` / `SetPortsValue` to its GeoIP cache) and then calls the waker.

mod icmp;
mod probe;
mod runner;
mod schedule;
mod targets;

pub use probe::{
    PingFallback, PingMethod, PingResult, port_tcp_is_open, port_tcp_is_open_addr, send_ping,
};
pub use runner::{
    ScanConfig, ScanError, ScanEvent, ScanProgress, ScanResult, ScanSummary, ScannerHandle,
    start_scan,
};
pub use schedule::{
    AutoScanType, AutoSelectScan, PassContext, ScanDataUpdate, ScanDates, ScanFinish, ScanSchedule,
    ScanScheduleSettings, ScanStartPlan, ScanStep, auto_scan_purpose, scan_label_id,
};
pub use targets::{ScanTarget, ScanTargetList, needs_scan, needs_scan_new_bridge};
