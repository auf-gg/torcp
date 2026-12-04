//! Scan execution: `TScanThread.Execute` launcher loop and `TScanItemThread.Execute`
//! per-target task (Main.pas 2111 / 2171), with non-blocking, coalesced delivery to the GUI.
//!
//! Delivery contract (the runtime never blocks on the GUI):
//!
//! * high-rate progress → `watch` channel, latest value wins ([`ScannerHandle::progress`]);
//! * discrete events → bounded `mpsc`, `try_send`; when the queue is full the event is
//!   dropped, [`ScannerHandle::take_overflow`] turns `true` and the GUI re-synchronises from
//!   [`ScannerHandle::results_snapshot`] / [`ScannerHandle::is_finished`] (results are
//!   idempotent "set value" operations);
//! * the waker is called right after every enqueue / progress update.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use tcp_core::model::{PortState, ScanPurpose, ScanType};
use tokio::sync::{Semaphore, mpsc, watch};
use tokio::task::JoinSet;

use crate::Waker;

use super::probe::{PingFallback, PingResult, port_tcp_is_open_addr, send_ping};
use super::targets::ScanTarget;

/// Errors starting a scan.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ScanError {
    /// Only `Ping` and `Alive` run as one pass; `Both` is two staged passes
    /// (see [`super::ScanSchedule`]).
    #[error("scan type {0:?} cannot run as a single pass (use Ping or Alive)")]
    InvalidScanType(ScanType),
}

/// Scanner parameters (`sMaxThreads`, `sScanPortionSize`, ... of `TScanThread`).
#[derive(Debug, Clone)]
pub struct ScanConfig {
    /// `sScanType`: `Ping` or `Alive`.
    pub scan_type: ScanType,
    /// `sScanPurpose`; informational for the caller (targets are prepared beforehand).
    pub purpose: ScanPurpose,
    /// `sMaxThreads`: concurrent probes (min 1).
    pub max_concurrency: usize,
    /// `sScanPortionSize`: targets launched per portion (min 1).
    pub portion_size: usize,
    /// `sScanPortionTimeout`: pause between portions.
    pub portion_timeout: Duration,
    /// `sMaxPortAttempts`.
    pub max_port_attempts: u8,
    /// `sMaxPingAttempts`.
    pub max_ping_attempts: u8,
    /// `sAttemptsDelay`: pause between attempts of one target.
    pub attempts_delay: Duration,
    /// `sPingTimeout`.
    pub ping_timeout: Duration,
    /// `sPortTimeout`.
    pub port_timeout: Duration,
    /// What to do when ICMP is unavailable (default: do not measure).
    pub ping_fallback: PingFallback,
}

impl Default for ScanConfig {
    fn default() -> Self {
        Self {
            scan_type: ScanType::Alive,
            purpose: ScanPurpose::None,
            max_concurrency: 100,
            portion_size: 500,
            portion_timeout: Duration::from_millis(1000),
            max_port_attempts: 2,
            max_ping_attempts: 2,
            attempts_delay: Duration::from_millis(500),
            ping_timeout: Duration::from_millis(2000),
            port_timeout: Duration::from_millis(3000),
            ping_fallback: PingFallback::Disabled,
        }
    }
}

/// One finished probe (`SetPingValue` / `SetPortsValue` arguments).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScanResult {
    /// Ping value for `ip` (`ping == None` with `method == None`: not measurable here).
    Ping {
        ip: std::net::IpAddr,
        result: PingResult,
    },
    /// Port state for `ip:port` (`Alive` / `Dead`, or `None` when 0 attempts are configured).
    Port {
        ip: std::net::IpAddr,
        port: u16,
        state: PortState,
    },
}

/// Summary delivered with [`ScanEvent::Finished`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScanSummary {
    pub scan_type: ScanType,
    pub total: usize,
    /// Probes that ran to completion and produced a result.
    pub completed: usize,
    /// The scan was cancelled (or its last handle dropped).
    pub cancelled: bool,
}

/// Discrete scanner events.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScanEvent {
    Started {
        total: usize,
    },
    Result(ScanResult),
    /// Last event: every probe task has ended (`Scanner = nil` and `ScanThreads = 0`).
    Finished(ScanSummary),
}

/// Latest progress (`TotalScans`, `CurrentScans`, `ScanThreads`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ScanProgress {
    pub total: usize,
    /// Probes launched so far (`CurrentScans`).
    pub launched: usize,
    /// Probes still running (`ScanThreads`).
    pub active: usize,
    pub finished: bool,
}

impl ScanProgress {
    /// Finished probes, `CurrentScans - ScanThreads`: the value of the progress bar.
    pub fn done(&self) -> usize {
        self.launched.saturating_sub(self.active)
    }

    /// Whole percent for the `"N %"` label.
    pub fn percent(&self) -> u8 {
        (self.done() * 100 + self.total / 2)
            .checked_div(self.total)
            .map_or(0, |v| v.min(100) as u8)
    }
}

struct Shared {
    progress: watch::Receiver<ScanProgress>,
    results: Mutex<Vec<ScanResult>>,
    overflow: AtomicBool,
    finished: AtomicBool,
}

/// Cloneable control handle of a running scan. Dropping every clone cancels the scan.
#[derive(Clone)]
pub struct ScannerHandle {
    shared: Arc<Shared>,
    /// Held only by handles (not by the scan tasks): when the last handle is dropped the
    /// sender closes and the scan observes it as a cancel.
    cancel: Arc<watch::Sender<bool>>,
}

impl ScannerHandle {
    /// `StopScan := True`: stop launching and abort in-flight probes; aborted probes record
    /// nothing, as in Delphi. A [`ScanEvent::Finished`] with `cancelled` follows.
    pub fn cancel(&self) {
        self.cancel.send_replace(true);
    }

    pub fn is_cancelled(&self) -> bool {
        *self.cancel.borrow()
    }

    /// `true` once the final [`ScanEvent::Finished`] condition holds (reliable even when the
    /// event itself was dropped on overflow).
    pub fn is_finished(&self) -> bool {
        self.shared.finished.load(Ordering::Acquire)
    }

    /// Receiver for the latest progress (cheap to clone; `borrow()` for polling).
    pub fn progress(&self) -> watch::Receiver<ScanProgress> {
        self.shared.progress.clone()
    }

    /// Returns and clears the "event queue overflowed" flag.
    pub fn take_overflow(&self) -> bool {
        self.shared.overflow.swap(false, Ordering::AcqRel)
    }

    /// Every result produced so far (bounded by the number of targets). Applying them again
    /// is idempotent, so the GUI can use this after [`Self::take_overflow`].
    pub fn results_snapshot(&self) -> Vec<ScanResult> {
        self.shared
            .results
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

struct Notifier {
    shared: Arc<Shared>,
    events: mpsc::Sender<ScanEvent>,
    waker: Waker,
}

impl Notifier {
    fn emit(&self, ev: ScanEvent) {
        if self.events.try_send(ev).is_err() {
            self.shared.overflow.store(true, Ordering::Release);
        }
        (self.waker)();
    }
}

/// Starts a scan over prepared `targets` on the current tokio runtime
/// (`TTcp.ScanStart`).
///
/// `events` should be a bounded channel (a few thousand slots); it is never awaited.
pub fn start_scan(
    cfg: ScanConfig,
    targets: Vec<ScanTarget>,
    events: mpsc::Sender<ScanEvent>,
    waker: Waker,
) -> Result<ScannerHandle, ScanError> {
    if !matches!(cfg.scan_type, ScanType::Ping | ScanType::Alive) {
        return Err(ScanError::InvalidScanType(cfg.scan_type));
    }
    let (cancel_tx, _) = watch::channel(false);
    let (progress_tx, progress_rx) = watch::channel(ScanProgress {
        total: targets.len(),
        ..ScanProgress::default()
    });
    let shared = Arc::new(Shared {
        progress: progress_rx,
        results: Mutex::new(Vec::new()),
        overflow: AtomicBool::new(false),
        finished: AtomicBool::new(false),
    });
    let cancel_rx = cancel_tx.subscribe();
    let notifier = Arc::new(Notifier {
        shared: shared.clone(),
        events,
        waker,
    });
    tokio::spawn(run(cfg, targets, notifier, progress_tx, cancel_rx));
    Ok(ScannerHandle {
        shared,
        cancel: Arc::new(cancel_tx),
    })
}

async fn cancelled(rx: &mut watch::Receiver<bool>) {
    loop {
        if *rx.borrow() {
            return;
        }
        if rx.changed().await.is_err() {
            return; // every handle dropped: treat as cancel
        }
    }
}

async fn run(
    cfg: ScanConfig,
    targets: Vec<ScanTarget>,
    notifier: Arc<Notifier>,
    progress: watch::Sender<ScanProgress>,
    mut cancel: watch::Receiver<bool>,
) {
    let total = targets.len();
    let cfg = Arc::new(cfg);
    let sem = Arc::new(Semaphore::new(cfg.max_concurrency.max(1)));
    let portion = cfg.portion_size.max(1);
    let counters = Arc::new(Mutex::new((0usize, 0usize, 0usize))); // launched, active, completed
    let publish = {
        let notifier = notifier.clone();
        let counters = counters.clone();
        let progress = progress.clone();
        move |finished: bool| {
            let (launched, active, _) = *counters.lock().unwrap_or_else(PoisonError::into_inner);
            progress.send_replace(ScanProgress {
                total,
                launched,
                active,
                finished,
            });
            (notifier.waker)();
        }
    };

    notifier.emit(ScanEvent::Started { total });
    let mut set: JoinSet<()> = JoinSet::new();
    for (i, target) in targets.into_iter().enumerate() {
        let permit = tokio::select! {
            p = sem.clone().acquire_owned() => match p { Ok(p) => p, Err(_) => break },
            _ = cancelled(&mut cancel) => break,
        };
        if *cancel.borrow() {
            break;
        }
        {
            let mut c = counters.lock().unwrap_or_else(PoisonError::into_inner);
            c.0 += 1;
            c.1 += 1;
        }
        publish(false);
        let item_cfg = cfg.clone();
        let notifier = notifier.clone();
        let counters = counters.clone();
        let publish_item = publish.clone();
        let mut item_cancel = cancel.clone();
        set.spawn(async move {
            let res = run_item(&item_cfg, target, &mut item_cancel).await;
            if let Some(res) = res {
                notifier
                    .shared
                    .results
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push(res);
                notifier.emit(ScanEvent::Result(res));
            }
            {
                let mut c = counters.lock().unwrap_or_else(PoisonError::into_inner);
                c.1 = c.1.saturating_sub(1);
                if res.is_some() {
                    c.2 += 1;
                }
            }
            drop(permit); // free the slot before publishing so progress matches `ScanThreads`
            publish_item(false);
        });
        if (i + 1) % portion == 0 && i + 1 < total {
            tokio::select! {
                _ = tokio::time::sleep(cfg.portion_timeout) => {}
                _ = cancelled(&mut cancel) => break,
            }
        }
    }
    while set.join_next().await.is_some() {}

    let (launched, _, completed) = *counters.lock().unwrap_or_else(PoisonError::into_inner);
    let _ = launched;
    let was_cancelled = *cancel.borrow() || cancel.has_changed().is_err();
    notifier.shared.finished.store(true, Ordering::Release);
    publish(true);
    notifier.emit(ScanEvent::Finished(ScanSummary {
        scan_type: cfg.scan_type,
        total,
        completed,
        cancelled: was_cancelled,
    }));
}

/// `TScanItemThread.Execute`: attempts loop of one target. `None` when cancelled.
async fn run_item(
    cfg: &ScanConfig,
    t: ScanTarget,
    cancel: &mut watch::Receiver<bool>,
) -> Option<ScanResult> {
    match cfg.scan_type {
        ScanType::Ping => {
            let mut value = PingResult {
                ping: tcp_core::model::Ping::None,
                method: None,
            };
            for i in 1..=cfg.max_ping_attempts {
                if *cancel.borrow() {
                    return None;
                }
                let fallback = match cfg.ping_fallback {
                    PingFallback::TcpConnect { port_hint: None } if t.port != 0 => {
                        PingFallback::TcpConnect {
                            port_hint: Some(t.port),
                        }
                    }
                    other => other,
                };
                value = tokio::select! {
                    r = send_ping(t.ip, cfg.ping_timeout, fallback) => r,
                    _ = cancelled(cancel) => return None,
                };
                // Dead → retry; a measured or "not measurable" value ends the loop.
                if value.ping != tcp_core::model::Ping::Dead {
                    break;
                }
                if i != cfg.max_ping_attempts && !sleep_or_cancel(cfg.attempts_delay, cancel).await
                {
                    return None;
                }
            }
            Some(ScanResult::Ping {
                ip: t.ip,
                result: value,
            })
        }
        ScanType::Alive => {
            let mut state = PortState::None;
            for i in 1..=cfg.max_port_attempts {
                if *cancel.borrow() {
                    return None;
                }
                let open = tokio::select! {
                    o = port_tcp_is_open_addr(t.ip, t.port, cfg.port_timeout) => o,
                    _ = cancelled(cancel) => return None,
                };
                if open {
                    state = PortState::Alive;
                    break;
                }
                state = PortState::Dead;
                if i != cfg.max_port_attempts && !sleep_or_cancel(cfg.attempts_delay, cancel).await
                {
                    return None;
                }
            }
            Some(ScanResult::Port {
                ip: t.ip,
                port: t.port,
                state,
            })
        }
        _ => None,
    }
}

/// `false` when cancelled during the sleep.
async fn sleep_or_cancel(d: Duration, cancel: &mut watch::Receiver<bool>) -> bool {
    tokio::select! {
        _ = tokio::time::sleep(d) => true,
        _ = cancelled(cancel) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tcp_core::model::Ping;
    use tokio::net::TcpListener;

    fn waker() -> (Waker, Arc<std::sync::atomic::AtomicUsize>) {
        let n = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let n2 = n.clone();
        (
            Arc::new(move || {
                n2.fetch_add(1, Ordering::SeqCst);
            }),
            n,
        )
    }

    async fn collect(mut rx: mpsc::Receiver<ScanEvent>) -> Vec<ScanEvent> {
        let mut v = Vec::new();
        while let Some(e) = rx.recv().await {
            let fin = matches!(e, ScanEvent::Finished(_));
            v.push(e);
            if fin {
                break;
            }
        }
        v
    }

    fn fast_cfg(t: ScanType) -> ScanConfig {
        ScanConfig {
            scan_type: t,
            max_concurrency: 4,
            portion_size: 2,
            portion_timeout: Duration::from_millis(5),
            attempts_delay: Duration::from_millis(5),
            port_timeout: Duration::from_millis(500),
            ping_timeout: Duration::from_millis(500),
            ..ScanConfig::default()
        }
    }

    #[tokio::test]
    async fn alive_scan_local_listener() {
        let open = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let open_port = open.local_addr().unwrap().port();
        let closed = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let closed_port = closed.local_addr().unwrap().port();
        drop(closed);
        let ip = "127.0.0.1".parse().unwrap();
        let (tx, rx) = mpsc::channel(64);
        let (w, wakes) = waker();
        let h = start_scan(
            fast_cfg(ScanType::Alive),
            vec![
                ScanTarget {
                    ip,
                    port: open_port,
                },
                ScanTarget {
                    ip,
                    port: closed_port,
                },
            ],
            tx,
            w,
        )
        .unwrap();
        let evs = collect(rx).await;
        assert!(matches!(evs[0], ScanEvent::Started { total: 2 }));
        let mut states: Vec<_> = evs
            .iter()
            .filter_map(|e| match e {
                ScanEvent::Result(ScanResult::Port { port, state, .. }) => Some((*port, *state)),
                _ => None,
            })
            .collect();
        states.sort_by_key(|s| s.0);
        let mut want = vec![
            (open_port, PortState::Alive),
            (closed_port, PortState::Dead),
        ];
        want.sort_by_key(|s| s.0);
        assert_eq!(states, want);
        match evs.last() {
            Some(ScanEvent::Finished(s)) => {
                assert_eq!((s.total, s.completed, s.cancelled), (2, 2, false));
            }
            other => panic!("{other:?}"),
        }
        assert!(h.is_finished());
        assert_eq!(h.results_snapshot().len(), 2);
        let p = *h.progress().borrow();
        assert_eq!(
            (p.total, p.done(), p.percent(), p.finished),
            (2, 2, 100, true)
        );
        assert!(
            wakes.load(Ordering::SeqCst) >= 4,
            "waker follows every event"
        );
        drop(open);
    }

    #[tokio::test]
    async fn rejects_both() {
        let (tx, _rx) = mpsc::channel(1);
        let (w, _) = waker();
        let r = start_scan(fast_cfg(ScanType::Both), vec![], tx, w);
        assert!(matches!(r, Err(ScanError::InvalidScanType(ScanType::Both))));
    }

    #[tokio::test]
    async fn empty_scan_finishes() {
        let (tx, rx) = mpsc::channel(4);
        let (w, _) = waker();
        let _h = start_scan(fast_cfg(ScanType::Ping), vec![], tx, w).unwrap();
        let evs = collect(rx).await;
        assert!(matches!(evs.last(), Some(ScanEvent::Finished(s)) if s.total == 0 && !s.cancelled));
    }

    #[tokio::test]
    async fn overflow_is_flagged_not_blocking() {
        let open = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = open.local_addr().unwrap().port();
        let ip = "127.0.0.1".parse().unwrap();
        let (tx, mut rx) = mpsc::channel(1); // never drained while running
        let (w, _) = waker();
        let targets = (0..6).map(|_| ScanTarget { ip, port }).collect();
        let mut cfg = fast_cfg(ScanType::Alive);
        cfg.portion_size = 100;
        let h = start_scan(cfg, targets, tx, w).unwrap();
        let mut p = h.progress();
        while !p.borrow().finished {
            p.changed().await.unwrap();
        }
        assert!(h.take_overflow());
        assert!(!h.take_overflow());
        assert_eq!(
            h.results_snapshot().len(),
            6,
            "snapshot resyncs after overflow"
        );
        assert!(rx.try_recv().is_ok());
    }

    #[tokio::test]
    async fn cancel_stops_and_records_nothing_for_aborted() {
        // Unroutable address: probes hang until the timeout, so cancel must abort them.
        let ip = "10.255.255.1".parse().unwrap();
        let mut cfg = fast_cfg(ScanType::Alive);
        cfg.port_timeout = Duration::from_secs(30);
        cfg.max_concurrency = 2;
        let (tx, rx) = mpsc::channel(16);
        let (w, _) = waker();
        let targets = (1..=10).map(|p| ScanTarget { ip, port: p }).collect();
        let h = start_scan(cfg, targets, tx, w).unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;
        h.cancel();
        let evs = tokio::time::timeout(Duration::from_secs(5), collect(rx))
            .await
            .unwrap();
        match evs.last() {
            Some(ScanEvent::Finished(s)) => assert!(s.cancelled && s.completed < 10),
            other => panic!("{other:?}"),
        }
    }

    #[tokio::test]
    async fn dropping_last_handle_cancels() {
        let ip = "10.255.255.1".parse().unwrap();
        let mut cfg = fast_cfg(ScanType::Alive);
        cfg.port_timeout = Duration::from_secs(30);
        let (tx, rx) = mpsc::channel(16);
        let (w, _) = waker();
        let h = start_scan(cfg, vec![ScanTarget { ip, port: 1 }], tx, w).unwrap();
        tokio::time::sleep(Duration::from_millis(30)).await;
        drop(h);
        let evs = tokio::time::timeout(Duration::from_secs(5), collect(rx))
            .await
            .unwrap();
        assert!(matches!(evs.last(), Some(ScanEvent::Finished(s)) if s.cancelled));
    }

    #[tokio::test]
    async fn ping_scan_never_mixes_tcp_unless_opted_in() {
        let ip = "127.0.0.1".parse().unwrap();
        let (tx, rx) = mpsc::channel(8);
        let (w, _) = waker();
        let _h = start_scan(
            fast_cfg(ScanType::Ping),
            vec![ScanTarget { ip, port: 0 }],
            tx,
            w,
        )
        .unwrap();
        let evs = collect(rx).await;
        let r = evs.iter().find_map(|e| match e {
            ScanEvent::Result(ScanResult::Ping { result, .. }) => Some(*result),
            _ => None,
        });
        let r = r.expect("ping result");
        assert!(r.method != Some(super::super::probe::PingMethod::TcpConnect));
        assert!(matches!(r.ping, Ping::Ms(_) | Ping::None));
    }
}
