//! `ShellOpen`: open a file, folder or URL with the desktop's default handler.

use std::path::Path;
use std::process::{Command, Stdio};

/// Starts the default handler and returns without waiting for it.
pub fn open(target: impl AsRef<std::ffi::OsStr>) -> std::io::Result<()> {
    let target = target.as_ref();
    let mut command = if cfg!(windows) {
        let mut c = Command::new("explorer");
        c.arg(target);
        c
    } else if cfg!(target_os = "macos") {
        let mut c = Command::new("open");
        c.arg(target);
        c
    } else {
        let mut c = Command::new("xdg-open");
        c.arg(target);
        c
    };
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(drop)
}

/// Opens `path` if it exists, otherwise its closest existing parent folder.
pub fn open_path(path: &Path) -> std::io::Result<()> {
    let target = path.ancestors().find(|p| p.exists()).unwrap_or(path);
    open(target)
}
