//! Platform layer of `ExecuteProcess` (Functions.pas 1755) / `CreateJob` (Functions.pas 81) /
//! `ProcessExists(..., AutoTerminate)` (Functions.pas 1703): spawn a child that can never
//! outlive the panel, and terminate its whole tree.
//!
//! * **Windows**: the child is created `CREATE_SUSPENDED | CREATE_NO_WINDOW`, assigned to a
//!   private job object with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` *before* its first
//!   instruction runs, and only then resumed (Delphi does the same with its application-wide
//!   job: `CREATE_SUSPENDED` → `AssignProcessToJobObject` → `ResumeThread`). If the
//!   assignment fails the child is killed and an error is returned. Dropping the guard (or
//!   the panel dying) closes the job and kills every process in it, PT helpers included.
//! * **Linux**: the child gets `prctl(PR_SET_PDEATHSIG, SIGTERM)` in `pre_exec`, followed by
//!   a `getppid() == expected parent` check that closes the race where the parent died
//!   between `fork` and `prctl`. It also becomes a process-group leader so the whole tree can
//!   be signalled. Note: the kernel delivers `PDEATHSIG` when the *thread* that forked the
//!   child exits, so spawn from a long-lived runtime worker (the async `start` APIs do).
//!
//! Signals are only ever sent through the owned [`Child`] (its pid cannot be recycled while
//! the child is unreaped) — never to a bare stored pid.

use std::process::Stdio;

use tokio::process::{Child, Command};

use super::types::ProcessError;

/// Command to run confined.
pub(super) struct CommandSpec<'a> {
    pub exe: &'a std::path::Path,
    pub args: &'a [std::ffi::OsString],
    pub working_dir: Option<&'a std::path::Path>,
}

/// Platform kill-on-parent-death guard. Dropping it is the last line of defence
/// (Windows: closes the job → kills the tree).
pub(super) struct Confinement {
    #[cfg(windows)]
    job: windows_impl::Job,
}

/// Tor Expert Bundle for Linux ships `libevent`/`libssl` next to `tor` and expects them on
/// `LD_LIBRARY_PATH`; a packaged system tor does not (and must not get one).
#[cfg(unix)]
pub(crate) fn bundled_library_dir(exe: &std::path::Path) -> Option<std::path::PathBuf> {
    let dir = exe.parent()?;
    let bundled = std::fs::read_dir(dir).ok()?.flatten().any(|e| {
        e.file_name().to_str().is_some_and(|n| n.starts_with("libevent") && n.contains(".so"))
    });
    bundled.then(|| dir.to_path_buf())
}

/// Spawns `spec` with piped stdout/stderr and no stdin, confined as described in the module
/// docs.
pub(super) fn spawn_confined(spec: &CommandSpec<'_>) -> Result<(Child, Confinement), ProcessError> {
    let mut cmd = Command::new(spec.exe);
    cmd.args(spec.args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if let Some(dir) = spec.working_dir {
        cmd.current_dir(dir);
    }
    #[cfg(unix)]
    {
        if let Some(dir) = bundled_library_dir(spec.exe) {
            cmd.env("LD_LIBRARY_PATH", dir);
        }
        unix_impl::prepare(&mut cmd);
    }
    #[cfg(windows)]
    {
        windows_impl::prepare(&mut cmd);
    }
    let spawn_err = |source| ProcessError::Spawn {
        path: spec.exe.to_path_buf(),
        source,
    };
    #[cfg(unix)]
    {
        let child = cmd.spawn().map_err(spawn_err)?;
        Ok((child, Confinement {}))
    }
    #[cfg(windows)]
    {
        let mut child = cmd.spawn().map_err(spawn_err)?;
        match windows_impl::confine_and_resume(&child) {
            Ok(job) => Ok((child, Confinement { job })),
            Err(msg) => {
                let _ = child.start_kill();
                Err(ProcessError::Confine(msg))
            }
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let child = cmd.spawn().map_err(spawn_err)?;
        Ok((child, Confinement {}))
    }
}

impl Confinement {
    /// Polite stop request (SIGTERM on Unix; no equivalent on Windows → no-op).
    pub(super) fn terminate(&self, child: &Child) {
        #[cfg(unix)]
        {
            if let Some(pid) = child.id() {
                // SAFETY: `child` is unreaped (id() is Some), so `pid` is still our child.
                unsafe { libc::kill(pid as libc::pid_t, libc::SIGTERM) };
            }
        }
        #[cfg(not(unix))]
        {
            let _ = child;
        }
    }

    /// Immediate termination of the whole tree (`ProcessExists(AutoTerminate)` kills the
    /// process and its children).
    pub(super) fn kill_tree(&self, child: &mut Child) {
        #[cfg(unix)]
        {
            if let Some(pid) = child.id() {
                // SAFETY: the child is a process-group leader (`process_group(0)`) and is
                // still unreaped, so the group id equals its live pid and cannot be recycled.
                unsafe { libc::killpg(pid as libc::pid_t, libc::SIGKILL) };
            }
        }
        #[cfg(windows)]
        {
            self.job.terminate();
        }
        let _ = child.start_kill();
    }
}

#[cfg(unix)]
mod unix_impl {
    use tokio::process::Command;

    pub(super) fn prepare(cmd: &mut Command) {
        let parent = std::process::id() as libc::pid_t;
        cmd.process_group(0);
        // SAFETY: the closure only calls async-signal-safe functions (prctl, getppid) and
        // builds an io::Error from errno; it allocates nothing.
        unsafe {
            cmd.pre_exec(move || {
                if libc::prctl(
                    libc::PR_SET_PDEATHSIG,
                    libc::SIGTERM as libc::c_ulong,
                    0,
                    0,
                    0,
                ) == -1
                {
                    return Err(std::io::Error::last_os_error());
                }
                // The parent may already be gone: PDEATHSIG only fires for deaths *after* the
                // prctl call. A reparented child has a different ppid.
                if libc::getppid() != parent {
                    return Err(std::io::Error::from_raw_os_error(libc::ESRCH));
                }
                Ok(())
            });
        }
    }
}

#[cfg(windows)]
mod windows_impl {
    use tokio::process::{Child, Command};
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
    };
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        SetInformationJobObject, TerminateJobObject,
    };
    use windows_sys::Win32::System::Threading::{
        CREATE_NO_WINDOW, CREATE_SUSPENDED, OpenThread, ResumeThread, THREAD_SUSPEND_RESUME,
    };

    /// Owned job handle (closing it kills every process in the job).
    pub(super) struct Job(HANDLE);

    // SAFETY: a job handle is a process-wide kernel handle usable from any thread.
    unsafe impl Send for Job {}
    unsafe impl Sync for Job {}

    impl Drop for Job {
        fn drop(&mut self) {
            // SAFETY: the handle is owned and closed exactly once.
            unsafe { CloseHandle(self.0) };
        }
    }

    impl Job {
        pub(super) fn terminate(&self) {
            // SAFETY: valid job handle; exit code 1.
            unsafe { TerminateJobObject(self.0, 1) };
        }
    }

    pub(super) fn prepare(cmd: &mut Command) {
        cmd.creation_flags(CREATE_NO_WINDOW | CREATE_SUSPENDED);
    }

    /// Creates the job, assigns the (still suspended) child to it, then resumes it.
    pub(super) fn confine_and_resume(child: &Child) -> Result<Job, String> {
        let pid = child
            .id()
            .ok_or_else(|| "child already exited".to_string())?;
        let process = child
            .raw_handle()
            .ok_or_else(|| "no process handle".to_string())?;
        // SAFETY: null attributes/name create an anonymous job; result checked below.
        let handle = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        if handle.is_null() || handle == INVALID_HANDLE_VALUE {
            return Err(format!(
                "CreateJobObject failed: {}",
                std::io::Error::last_os_error()
            ));
        }
        let job = Job(handle);
        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        // SAFETY: `info` is a valid, fully initialised structure of the declared size.
        let ok = unsafe {
            SetInformationJobObject(
                job.0,
                JobObjectExtendedLimitInformation,
                (&raw const info).cast(),
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        };
        if ok == 0 {
            return Err(format!(
                "SetInformationJobObject failed: {}",
                std::io::Error::last_os_error()
            ));
        }
        // SAFETY: both handles are valid; the child is suspended so it has not run yet.
        if unsafe { AssignProcessToJobObject(job.0, process as HANDLE) } == 0 {
            return Err(format!(
                "AssignProcessToJobObject failed: {}",
                std::io::Error::last_os_error()
            ));
        }
        if resume_threads(pid) == 0 {
            return Err("could not resume the suspended child".to_string());
        }
        Ok(job)
    }

    /// Resumes every thread of `pid` (a freshly created suspended process has exactly one).
    /// Returns the number of threads resumed.
    fn resume_threads(pid: u32) -> u32 {
        let mut resumed = 0;
        // SAFETY: Toolhelp snapshot API used per its documentation; every handle is closed.
        unsafe {
            let snap = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0);
            if snap == INVALID_HANDLE_VALUE {
                return 0;
            }
            let mut entry: THREADENTRY32 = std::mem::zeroed();
            entry.dwSize = std::mem::size_of::<THREADENTRY32>() as u32;
            let mut more = Thread32First(snap, &mut entry) != 0;
            while more {
                if entry.th32OwnerProcessID == pid {
                    let thread = OpenThread(THREAD_SUSPEND_RESUME, 0, entry.th32ThreadID);
                    if !thread.is_null() {
                        if ResumeThread(thread) != u32::MAX {
                            resumed += 1;
                        }
                        CloseHandle(thread);
                    }
                }
                more = Thread32Next(snap, &mut entry) != 0;
            }
            CloseHandle(snap);
        }
        resumed
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::ffi::OsString;
    use std::time::Duration;

    #[tokio::test]
    async fn spawn_and_kill_tree() {
        let sh = std::path::Path::new("/bin/sh");
        if !sh.exists() {
            return;
        }
        let args: Vec<OsString> = vec!["-c".into(), "sleep 30 & wait".into()];
        let (mut child, guard) = spawn_confined(&CommandSpec {
            exe: sh,
            args: &args,
            working_dir: None,
        })
        .unwrap();
        let pid = child.id().unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        guard.kill_tree(&mut child);
        let status = tokio::time::timeout(Duration::from_secs(5), child.wait())
            .await
            .unwrap()
            .unwrap();
        assert!(!status.success());
        // The whole group is gone: signal 0 to the group must fail with ESRCH.
        // SAFETY: probing a group id that we created; no signal is delivered.
        let mut gone = false;
        for _ in 0..40 {
            if unsafe { libc::killpg(pid as libc::pid_t, 0) } == -1 {
                gone = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(gone, "process group still alive");
    }

    #[tokio::test]
    async fn missing_binary_is_spawn_error() {
        let err = spawn_confined(&CommandSpec {
            exe: std::path::Path::new("/nonexistent/tor"),
            args: &[],
            working_dir: None,
        });
        assert!(matches!(err, Err(ProcessError::Spawn { .. })));
    }
}
