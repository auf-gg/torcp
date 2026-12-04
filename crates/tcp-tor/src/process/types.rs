//! Public data types of the process module: launch parameters, events, log lines, errors.

use std::ffi::OsString;
use std::path::PathBuf;
use std::time::{Duration, SystemTime};

/// Errors of the process module.
#[derive(Debug, thiserror::Error)]
pub enum ProcessError {
    /// The binary cannot be started (`CreateProcess` failure in `ExecuteProcess`).
    #[error("cannot start {path}: {source}")]
    Spawn {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    /// The child could not be confined (Windows job assignment failed). It was killed before
    /// it executed any code, so nothing is left running.
    #[error("cannot confine the child process: {0}")]
    Confine(String),
    /// The child did not stop even after a forced kill within the timeout.
    #[error("process did not stop within {0:?}")]
    StopTimeout(Duration),
    /// `tor --version` produced no recognisable version within the timeout.
    #[error("tor --version failed: {0}")]
    Version(String),
    #[error("i/o error: {0}")]
    Io(#[from] std::io::Error),
}

/// Parameters of a tor start (`StartTor` → `ExecuteProcess(TorExeFile + ' -f "' + TorConfigFile + '"')`).
///
/// `--__OwningControllerProcess <our pid>` is always appended so tor exits when the panel dies.
#[derive(Debug, Clone)]
pub struct TorLaunch {
    /// Full path of the tor binary (`TorExeFile`).
    pub exe: PathBuf,
    /// Full path of the torrc passed with `-f` (`TorConfigFile`).
    pub config_file: PathBuf,
    /// Working directory (default: inherited).
    pub working_dir: Option<PathBuf>,
    /// Additional command-line arguments appended after `-f <torrc>`.
    pub extra_args: Vec<OsString>,
    /// Capacity of the in-memory log queue (oldest lines are dropped first).
    pub log_capacity: usize,
    /// Per-phase timeout of a graceful stop (`HALT` → SIGTERM → kill).
    pub stop_grace: Duration,
}

impl TorLaunch {
    pub fn new(exe: impl Into<PathBuf>, config_file: impl Into<PathBuf>) -> Self {
        Self {
            exe: exe.into(),
            config_file: config_file.into(),
            working_dir: None,
            extra_args: Vec::new(),
            log_capacity: 4096,
            stop_grace: Duration::from_secs(5),
        }
    }
}

/// Severity of a tor log line (`[notice]` ... in `Mon DD HH:MM:SS.mmm [level] message`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub enum LogSeverity {
    Debug,
    Info,
    Notice,
    Warn,
    Err,
    /// No recognisable level (continuation lines, stderr noise, panic messages).
    #[default]
    Unknown,
}

impl LogSeverity {
    /// Extracts the severity of a tor log line; only the first `[...]` group counts.
    pub fn parse_line(line: &str) -> Self {
        let Some(open) = line.find('[') else {
            return Self::Unknown;
        };
        // Tor puts the level right after the timestamp, never deep inside the message.
        if open > 40 {
            return Self::Unknown;
        }
        let rest = &line[open + 1..];
        let Some(close) = rest.find(']') else {
            return Self::Unknown;
        };
        match rest[..close].to_ascii_lowercase().as_str() {
            "debug" => Self::Debug,
            "info" => Self::Info,
            "notice" => Self::Notice,
            "warn" | "warning" => Self::Warn,
            "err" | "error" => Self::Err,
            _ => Self::Unknown,
        }
    }
}

/// Which pipe a line came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LogStream {
    Stdout,
    Stderr,
}

/// One line of tor output (`TReadPipeThread.UpdateLog` data, split per line).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogLine {
    /// Trimmed text without line terminator.
    pub text: String,
    pub severity: LogSeverity,
    pub stream: LogStream,
    /// When the panel received the line.
    pub received: SystemTime,
}

/// Lines taken from the queue by `drain_logs`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LogBatch {
    pub lines: Vec<LogLine>,
    /// Oldest lines discarded since the previous drain because the queue was full.
    pub dropped: u64,
}

/// Why the process ended (`StopCode` of Delphi: `STOP_*`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ExitReason {
    /// The panel asked it to stop (`StopTor`).
    Requested,
    /// `Reading config failed` was seen in the output (`STOP_CONFIG_ERROR`).
    ConfigError,
    /// Exited on its own before the control connection was established (`STOP_HALT`,
    /// `HandleHalt` on `ERROR_BROKEN_PIPE`).
    Halt,
    /// Exited on its own after the control connection was up (Delphi: control thread
    /// terminates with `STOP_NORMAL` → `RestartTor`).
    Unexpected,
}

/// Final state of the process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExitInfo {
    /// Exit code; `None` when killed by a signal / unavailable.
    pub code: Option<i32>,
    pub reason: ExitReason,
}

/// Discrete lifecycle events. Delivered with `try_send` on a bounded channel: never awaited,
/// and on overflow [`crate::process::TorHandle::take_overflow`] turns `true` while
/// [`crate::process::TorHandle::exit_info`] keeps the final state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProcessEvent {
    Started {
        pid: u32,
    },
    /// New log lines are queued; call `drain_logs`. Coalesced: at most one event is
    /// outstanding until the queue is drained.
    LogsAvailable,
    /// `Reading config failed` seen (precedes `Exited` with [`ExitReason::ConfigError`]).
    ConfigError,
    Exited(ExitInfo),
}
