//! `StartTor` / `StopTor` / `RestartTor` process side and `TReadPipeThread` (Main.pas 5935,
//! 6150, 6224, 1872–2046): spawn tor, read stdout+stderr, classify lines, report lifecycle
//! events, stop gracefully or by force.
//!
//! Delivery rules (the runtime never blocks on the GUI):
//!
//! * log lines go to a bounded in-memory queue that drops the **oldest** line when full;
//!   a single coalesced [`ProcessEvent::LogsAvailable`] announces new lines;
//! * lifecycle events use `try_send` on a bounded channel; on overflow
//!   [`TorHandle::take_overflow`] turns true and [`TorHandle::exit_info`] holds the final state;
//! * the waker is called right after each enqueue.
//!
//! One monitor task owns the `Child`. Stop requests reach it through a command channel, so a
//! kill can only ever target the still-owned (unreaped) child, never a stale pid.

use std::collections::VecDeque;
use std::future::Future;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Child;
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;

use crate::Waker;

use super::platform::{CommandSpec, Confinement, spawn_confined};
use super::types::{
    ExitInfo, ExitReason, LogBatch, LogLine, LogSeverity, LogStream, ProcessError, ProcessEvent,
    TorLaunch,
};

/// Longest accepted output line; longer ones are split.
const MAX_LINE: usize = 16 * 1024;
/// Time the monitor waits for the pipe readers after the process exited (a leftover helper
/// may keep a pipe open).
const READER_DRAIN: Duration = Duration::from_secs(1);
/// Time to wait for the exit to be observed after a forced kill.
const KILL_WAIT: Duration = Duration::from_secs(5);
/// Text of tor's startup configuration failure (`UpdateLog`).
pub(super) const CONFIG_ERROR_MARK: &str = "Reading config failed";

#[derive(Debug, Clone, Copy)]
enum Cmd {
    Terminate,
    Kill,
}

struct LogQueue {
    lines: Mutex<VecDeque<LogLine>>,
    capacity: usize,
    dropped: AtomicU64,
    /// A `LogsAvailable` event is outstanding.
    pending: AtomicBool,
}

struct Shared {
    pid: AtomicU32,
    logs: LogQueue,
    connected: AtomicBool,
    stop_requested: AtomicBool,
    kill_requested: AtomicBool,
    config_error: AtomicBool,
    overflow: AtomicBool,
    started_at: SystemTime,
    exit: watch::Sender<Option<ExitInfo>>,
    events: mpsc::Sender<ProcessEvent>,
    waker: Waker,
}

impl Shared {
    fn emit(&self, ev: ProcessEvent) {
        if self.events.try_send(ev).is_err() {
            self.overflow.store(true, Ordering::Release);
        }
        (self.waker)();
    }

    fn push_log(&self, line: LogLine) {
        {
            let mut q = self
                .logs
                .lines
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if q.len() >= self.logs.capacity {
                q.pop_front();
                self.logs.dropped.fetch_add(1, Ordering::Relaxed);
            }
            q.push_back(line);
        }
        if !self.logs.pending.swap(true, Ordering::AcqRel) {
            self.emit(ProcessEvent::LogsAvailable);
        } else {
            (self.waker)();
        }
    }
}

/// Capacity of the stop-command queue (requests are rare; `try_send`, never awaited).
const CMD_QUEUE: usize = 8;

impl Inner {
    /// Kill always wins: the flag is checked by the monitor even if the queue is full.
    fn send_kill(&self) {
        self.shared.kill_requested.store(true, Ordering::Release);
        let _ = self.cmds.try_send(Cmd::Kill);
    }
}

struct Inner {
    shared: Arc<Shared>,
    cmds: mpsc::Sender<Cmd>,
    stop_grace: Duration,
    // Dropping the last handle drops `cmds`; the monitor then kills the tree.
}

/// Cloneable handle of a running tor. Dropping every clone kills the process tree.
#[derive(Clone)]
pub struct TorHandle {
    inner: Arc<Inner>,
}

/// Namespace for [`TorProcess::start`].
pub struct TorProcess;

impl TorProcess {
    /// `StartTor` (process part): spawns tor with piped stdout/stderr, confined so it cannot
    /// outlive the panel (see `platform`), and starts the reader/monitor tasks.
    ///
    /// Await it on the tokio runtime (not from `spawn_blocking`): on Linux the child's
    /// parent-death signal is tied to the thread that forks it.
    pub async fn start(
        launch: TorLaunch,
        events: mpsc::Sender<ProcessEvent>,
        waker: Waker,
    ) -> Result<TorHandle, ProcessError> {
        let mut args: Vec<std::ffi::OsString> =
            vec!["-f".into(), launch.config_file.clone().into_os_string()];
        args.push("--__OwningControllerProcess".into());
        args.push(std::process::id().to_string().into());
        args.extend(launch.extra_args.iter().cloned());

        let started_at = SystemTime::now();
        let (mut child, guard) = spawn_confined(&CommandSpec {
            exe: &launch.exe,
            args: &args,
            working_dir: launch.working_dir.as_deref(),
        })?;
        let pid = child.id().unwrap_or(0);
        let (exit_tx, _) = watch::channel(None);
        let shared = Arc::new(Shared {
            pid: AtomicU32::new(pid),
            logs: LogQueue {
                lines: Mutex::new(VecDeque::new()),
                capacity: launch.log_capacity.max(1),
                dropped: AtomicU64::new(0),
                pending: AtomicBool::new(false),
            },
            connected: AtomicBool::new(false),
            stop_requested: AtomicBool::new(false),
            kill_requested: AtomicBool::new(false),
            config_error: AtomicBool::new(false),
            overflow: AtomicBool::new(false),
            started_at,
            exit: exit_tx,
            events,
            waker,
        });
        let mut readers = Vec::with_capacity(2);
        if let Some(out) = child.stdout.take() {
            readers.push(tokio::spawn(read_lines(
                out,
                LogStream::Stdout,
                shared.clone(),
            )));
        }
        if let Some(err) = child.stderr.take() {
            readers.push(tokio::spawn(read_lines(
                err,
                LogStream::Stderr,
                shared.clone(),
            )));
        }
        let (cmd_tx, cmd_rx) = mpsc::channel(CMD_QUEUE);
        tokio::spawn(monitor(child, guard, shared.clone(), cmd_rx, readers));
        shared.emit(ProcessEvent::Started { pid });
        Ok(TorHandle {
            inner: Arc::new(Inner {
                shared,
                cmds: cmd_tx,
                stop_grace: launch.stop_grace,
            }),
        })
    }
}

impl TorHandle {
    /// Process id (informational; never use it to signal — use the stop methods).
    pub fn pid(&self) -> u32 {
        self.inner.shared.pid.load(Ordering::Relaxed)
    }

    /// Time just before the spawn; compare with files tor rewrites on start (e.g. the
    /// control cookie, see [`super::CookieBoundary`]).
    pub fn started_at(&self) -> SystemTime {
        self.inner.shared.started_at
    }

    pub fn is_running(&self) -> bool {
        self.inner.shared.exit.borrow().is_none()
    }

    /// Final state once the process has ended.
    pub fn exit_info(&self) -> Option<ExitInfo> {
        *self.inner.shared.exit.borrow()
    }

    /// Tells the monitor whether the control connection is up (`Connected`): decides between
    /// [`ExitReason::Halt`] (died during startup) and [`ExitReason::Unexpected`].
    pub fn set_connected(&self, connected: bool) {
        self.inner
            .shared
            .connected
            .store(connected, Ordering::Release);
    }

    /// Takes the queued log lines (oldest first) and re-arms the `LogsAvailable` event.
    pub fn drain_logs(&self) -> LogBatch {
        let q = &self.inner.shared.logs;
        let lines: Vec<LogLine> = q
            .lines
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .drain(..)
            .collect();
        q.pending.store(false, Ordering::Release);
        LogBatch {
            lines,
            dropped: q.dropped.swap(0, Ordering::AcqRel),
        }
    }

    /// Returns and clears the "lifecycle event queue overflowed" flag.
    pub fn take_overflow(&self) -> bool {
        self.inner.shared.overflow.swap(false, Ordering::AcqRel)
    }

    /// Waits for the process to end; `None` on timeout.
    pub async fn wait_exit(&self, timeout: Duration) -> Option<ExitInfo> {
        let mut rx = self.inner.shared.exit.subscribe();
        let wait = async {
            loop {
                if let Some(info) = *rx.borrow() {
                    return Some(info);
                }
                if rx.changed().await.is_err() {
                    return *rx.borrow();
                }
            }
        };
        tokio::time::timeout(timeout, wait).await.ok().flatten()
    }

    /// `StopTor` as Delphi does it: terminate the process tree immediately.
    pub async fn kill(&self) -> Result<ExitInfo, ProcessError> {
        self.inner
            .shared
            .stop_requested
            .store(true, Ordering::Release);
        self.inner.send_kill();
        self.wait_exit(KILL_WAIT)
            .await
            .ok_or(ProcessError::StopTimeout(KILL_WAIT))
    }

    /// Graceful stop: `halt()` should send `SIGNAL HALT` over the control connection and
    /// return `true` if tor accepted it; then SIGTERM (Unix); finally a forced kill of the
    /// tree. Each phase waits [`TorLaunch::stop_grace`].
    pub async fn stop_graceful<F, Fut>(&self, halt: F) -> Result<ExitInfo, ProcessError>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = bool>,
    {
        let grace = self.inner.stop_grace;
        self.inner
            .shared
            .stop_requested
            .store(true, Ordering::Release);
        if !self.is_running() {
            return self
                .wait_exit(grace)
                .await
                .ok_or(ProcessError::StopTimeout(grace));
        }
        let accepted = tokio::time::timeout(grace, halt()).await.unwrap_or(false);
        if accepted && let Some(info) = self.wait_exit(grace).await {
            return Ok(info);
        }
        let _ = self.inner.cmds.try_send(Cmd::Terminate);
        if let Some(info) = self.wait_exit(grace).await {
            return Ok(info);
        }
        self.kill().await
    }
}

async fn monitor(
    mut child: Child,
    guard: Confinement,
    shared: Arc<Shared>,
    mut cmds: mpsc::Receiver<Cmd>,
    readers: Vec<JoinHandle<()>>,
) {
    let mut cmds_open = true;
    let status = loop {
        tokio::select! {
            status = child.wait() => break status,
            cmd = cmds.recv(), if cmds_open => match cmd {
                Some(_) if shared.kill_requested.load(Ordering::Acquire) => guard.kill_tree(&mut child),
                Some(Cmd::Terminate) => guard.terminate(&child),
                Some(Cmd::Kill) => guard.kill_tree(&mut child),
                None => {
                    // Every handle is gone: nobody can stop it any more → kill-on-drop.
                    cmds_open = false;
                    shared.stop_requested.store(true, Ordering::Release);
                    guard.kill_tree(&mut child);
                }
            },
        }
    };
    for r in readers {
        let abort = r.abort_handle();
        if tokio::time::timeout(READER_DRAIN, r).await.is_err() {
            abort.abort();
        }
    }
    let code = status.ok().and_then(|s| s.code());
    let reason = if shared.stop_requested.load(Ordering::Acquire) {
        ExitReason::Requested
    } else if shared.config_error.load(Ordering::Acquire) {
        ExitReason::ConfigError
    } else if !shared.connected.load(Ordering::Acquire) {
        ExitReason::Halt
    } else {
        ExitReason::Unexpected
    };
    let info = ExitInfo { code, reason };
    // Publish the sticky state first, then the (droppable) event.
    shared.exit.send_replace(Some(info));
    shared.emit(ProcessEvent::Exited(info));
    // `guard` drops here; on Windows closing the job also reaps stray helpers.
}

/// `TReadPipeThread.Execute`: read a pipe, split into trimmed non-empty lines, classify.
async fn read_lines<R: AsyncRead + Unpin>(mut reader: R, stream: LogStream, shared: Arc<Shared>) {
    let mut buf = [0u8; 8192];
    let mut pending: Vec<u8> = Vec::with_capacity(512);
    loop {
        let n = match reader.read(&mut buf).await {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        for &b in &buf[..n] {
            if b == b'\n' {
                flush_line(&mut pending, stream, &shared);
            } else {
                pending.push(b);
                if pending.len() >= MAX_LINE {
                    flush_line(&mut pending, stream, &shared);
                }
            }
        }
    }
    flush_line(&mut pending, stream, &shared);
}

fn flush_line(pending: &mut Vec<u8>, stream: LogStream, shared: &Shared) {
    let text = String::from_utf8_lossy(pending).trim().to_string();
    pending.clear();
    if text.is_empty() {
        return;
    }
    if text.contains(CONFIG_ERROR_MARK) && !shared.config_error.swap(true, Ordering::AcqRel) {
        shared.emit(ProcessEvent::ConfigError);
    }
    shared.push_log(LogLine {
        severity: LogSeverity::parse_line(&text),
        text,
        stream,
        received: SystemTime::now(),
    });
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::ffi::OsString;
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;

    fn waker() -> Waker {
        Arc::new(|| {})
    }

    /// Writes an executable shell script acting as a fake tor; returns its path.
    fn fake_tor(dir: &std::path::Path, body: &str) -> PathBuf {
        let p = dir.join("fake-tor.sh");
        std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p
    }

    fn tmpdir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("tcp-tor-test-{tag}-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    async fn next_exit(rx: &mut mpsc::Receiver<ProcessEvent>) -> ExitInfo {
        loop {
            let ev = tokio::time::timeout(Duration::from_secs(10), rx.recv())
                .await
                .unwrap()
                .unwrap();
            if let ProcessEvent::Exited(i) = ev {
                return i;
            }
        }
    }

    #[tokio::test]
    async fn logs_severity_and_halt_before_connect() {
        let d = tmpdir("logs");
        let exe = fake_tor(
            &d,
            "echo 'Dec 04 12:00:00.000 [notice] Bootstrapped 5%'\n\
             echo 'Dec 04 12:00:00.001 [warn] oops' >&2\nexit 3",
        );
        let (tx, mut rx) = mpsc::channel(16);
        let l = TorLaunch::new(exe, d.join("torrc"));
        let h = TorProcess::start(l, tx, waker()).await.unwrap();
        let info = next_exit(&mut rx).await;
        assert_eq!(
            info,
            ExitInfo {
                code: Some(3),
                reason: ExitReason::Halt
            }
        );
        assert_eq!(h.exit_info(), Some(info));
        let b = h.drain_logs();
        assert_eq!(b.dropped, 0);
        let sev: Vec<_> = b.lines.iter().map(|l| (l.severity, l.stream)).collect();
        assert!(sev.contains(&(LogSeverity::Notice, LogStream::Stdout)));
        assert!(sev.contains(&(LogSeverity::Warn, LogStream::Stderr)));
    }

    #[tokio::test]
    async fn config_error_detected() {
        let d = tmpdir("cfg");
        let exe = fake_tor(
            &d,
            "echo '[err] Reading config failed--see warnings above.'\nexit 1",
        );
        let (tx, mut rx) = mpsc::channel(16);
        let l = TorLaunch::new(exe, d.join("torrc"));
        let _h = TorProcess::start(l, tx, waker()).await.unwrap();
        let mut saw_cfg = false;
        let info = loop {
            match tokio::time::timeout(Duration::from_secs(10), rx.recv())
                .await
                .unwrap()
                .unwrap()
            {
                ProcessEvent::ConfigError => saw_cfg = true,
                ProcessEvent::Exited(i) => break i,
                _ => {}
            }
        };
        assert!(saw_cfg);
        assert_eq!(info.reason, ExitReason::ConfigError);
    }

    #[tokio::test]
    async fn unexpected_exit_after_connect() {
        let d = tmpdir("unexp");
        let exe = fake_tor(&d, "sleep 0.3");
        let (tx, mut rx) = mpsc::channel(16);
        let l = TorLaunch::new(exe, d.join("torrc"));
        let h = TorProcess::start(l, tx, waker()).await.unwrap();
        h.set_connected(true);
        assert_eq!(next_exit(&mut rx).await.reason, ExitReason::Unexpected);
    }

    #[tokio::test]
    async fn arguments_include_owning_controller() {
        let d = tmpdir("args");
        let out = d.join("args.txt");
        let exe = fake_tor(&d, &format!("echo \"$@\" > {}", out.display()));
        let (tx, mut rx) = mpsc::channel(16);
        let mut l = TorLaunch::new(exe, d.join("torrc"));
        l.extra_args = vec![OsString::from("--Quiet")];
        let _h = TorProcess::start(l, tx, waker()).await.unwrap();
        next_exit(&mut rx).await;
        let got = std::fs::read_to_string(out).unwrap();
        assert!(got.contains("-f "), "{got}");
        assert!(
            got.contains(&format!(
                "--__OwningControllerProcess {}",
                std::process::id()
            )),
            "{got}"
        );
        assert!(got.trim_end().ends_with("--Quiet"), "{got}");
    }

    #[tokio::test]
    async fn graceful_stop_uses_halt_first() {
        let d = tmpdir("halt");
        let exe = fake_tor(&d, "sleep 30");
        let (tx, _rx) = mpsc::channel(16);
        let h = TorProcess::start(TorLaunch::new(exe, d.join("torrc")), tx, waker())
            .await
            .unwrap();
        let h2 = h.clone();
        // "halt" succeeds and the process then terminates via the kill we trigger from it,
        // standing in for tor exiting after SIGNAL HALT.
        let info = h
            .stop_graceful(|| async move {
                h2.inner.send_kill();
                true
            })
            .await
            .unwrap();
        assert_eq!(info.reason, ExitReason::Requested);
    }

    #[tokio::test]
    async fn graceful_stop_falls_back_to_sigterm() {
        let d = tmpdir("term");
        let exe = fake_tor(&d, "sleep 30");
        let (tx, _rx) = mpsc::channel(16);
        let mut l = TorLaunch::new(exe, d.join("torrc"));
        l.stop_grace = Duration::from_millis(300);
        let h = TorProcess::start(l, tx, waker()).await.unwrap();
        let info = h.stop_graceful(|| async { false }).await.unwrap();
        assert_eq!(info.reason, ExitReason::Requested);
        assert!(!h.is_running());
    }

    #[tokio::test]
    async fn sigterm_ignored_escalates_to_kill() {
        let d = tmpdir("kill");
        let exe = fake_tor(&d, "trap '' TERM\nwhile true; do sleep 1; done");
        let (tx, _rx) = mpsc::channel(16);
        let mut l = TorLaunch::new(exe, d.join("torrc"));
        l.stop_grace = Duration::from_millis(300);
        let h = TorProcess::start(l, tx, waker()).await.unwrap();
        tokio::time::sleep(Duration::from_millis(150)).await;
        let info = h.stop_graceful(|| async { false }).await.unwrap();
        assert_eq!(info.reason, ExitReason::Requested);
    }

    #[tokio::test]
    async fn dropping_all_handles_kills_process() {
        let d = tmpdir("drop");
        let pidfile = d.join("pid");
        let exe = fake_tor(&d, &format!("echo $$ > {}\nsleep 60", pidfile.display()));
        let (tx, _rx) = mpsc::channel(16);
        let h = TorProcess::start(TorLaunch::new(exe, d.join("torrc")), tx, waker())
            .await
            .unwrap();
        let pid = h.pid();
        tokio::time::sleep(Duration::from_millis(200)).await;
        drop(h);
        let mut gone = false;
        for _ in 0..60 {
            // SAFETY: signal 0 probe of the pid we spawned; a zombie is reaped by the monitor.
            if unsafe { libc::kill(pid as libc::pid_t, 0) } == -1 {
                gone = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(gone, "child survived the last handle");
    }

    #[tokio::test]
    async fn log_queue_drops_oldest_and_coalesces_events() {
        let d = tmpdir("flood");
        let exe = fake_tor(
            &d,
            "i=0\nwhile [ $i -lt 50 ]; do echo \"line $i\"; i=$((i+1)); done",
        );
        let (tx, mut rx) = mpsc::channel(64);
        let mut l = TorLaunch::new(exe, d.join("torrc"));
        l.log_capacity = 10;
        let h = TorProcess::start(l, tx, waker()).await.unwrap();
        let mut available = 0;
        loop {
            match tokio::time::timeout(Duration::from_secs(10), rx.recv())
                .await
                .unwrap()
                .unwrap()
            {
                ProcessEvent::LogsAvailable => available += 1,
                ProcessEvent::Exited(_) => break,
                _ => {}
            }
        }
        assert_eq!(available, 1, "coalesced until drained");
        let b = h.drain_logs();
        assert_eq!(b.lines.len(), 10);
        assert_eq!(b.dropped, 40);
        assert_eq!(b.lines.last().unwrap().text, "line 49");
    }

    #[tokio::test]
    async fn long_lines_are_split_not_unbounded() {
        let d = tmpdir("long");
        let exe = fake_tor(&d, "head -c 100000 /dev/zero | tr '\\0' 'a'; echo");
        let (tx, mut rx) = mpsc::channel(64);
        let l = TorLaunch::new(exe, d.join("torrc"));
        let h = TorProcess::start(l, tx, waker()).await.unwrap();
        next_exit(&mut rx).await;
        let b = h.drain_logs();
        assert!(b.lines.iter().all(|l| l.text.len() <= MAX_LINE));
        assert_eq!(b.lines.iter().map(|l| l.text.len()).sum::<usize>(), 100_000);
    }
}
