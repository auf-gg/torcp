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

/// `btnCreateProfileClick`: a desktop shortcut that starts the program with `profile`.
pub fn create_profile_shortcut(profile: &str) -> std::io::Result<()> {
    use std::io::{Error, ErrorKind};
    let program = std::env::current_exe()?;
    let desktop = directories::UserDirs::new()
        .and_then(|dirs| dirs.desktop_dir().map(Path::to_path_buf))
        .ok_or_else(|| Error::new(ErrorKind::NotFound, "no desktop folder"))?;
    let name = format!("TCP ({profile})");
    if cfg!(windows) {
        windows_shortcut(&program, profile, &desktop.join(format!("{name}.lnk")))
    } else if cfg!(target_os = "macos") {
        Err(ErrorKind::Unsupported.into())
    } else {
        let file = desktop.join(format!("{name}.desktop"));
        std::fs::write(&file, desktop_entry(&program.to_string_lossy(), profile, &name))?;
        #[cfg(unix)]
        std::fs::set_permissions(&file, std::os::unix::fs::PermissionsExt::from_mode(0o755))?;
        Ok(())
    }
}

/// `CreateShortcut` through the same shell object, without a COM dependency. The values go
/// through the environment, so none of them is parsed as a script.
fn windows_shortcut(program: &Path, profile: &str, file: &Path) -> std::io::Result<()> {
    const SCRIPT: &str = "$ErrorActionPreference = 'Stop'; \
        $s = (New-Object -ComObject WScript.Shell).CreateShortcut($env:TCP_LINK); \
        $s.TargetPath = $env:TCP_PROGRAM; $s.Arguments = $env:TCP_ARGUMENTS; \
        $s.WorkingDirectory = $env:TCP_FOLDER; $s.Save()";
    let mut command = Command::new("powershell");
    command
        .args(["-NoProfile", "-NonInteractive", "-Command", SCRIPT])
        .env("TCP_LINK", file)
        .env("TCP_PROGRAM", program)
        .env("TCP_ARGUMENTS", format!("\"--profile={profile}\""))
        .env("TCP_FOLDER", program.parent().unwrap_or(program))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        std::os::windows::process::CommandExt::creation_flags(&mut command, CREATE_NO_WINDOW);
    }
    let status = command.status()?;
    if status.success() { Ok(()) } else { Err(std::io::Error::other(format!("powershell: {status}"))) }
}

fn desktop_entry(program: &str, profile: &str, name: &str) -> String {
    // An argument in quotes escapes " ` $ and \ and doubles %; the value itself then doubles
    // every backslash once more (Desktop Entry Specification).
    let quote = |text: &str| {
        let mut out = String::from("\"");
        for c in text.chars() {
            match c {
                '"' | '`' | '$' | '\\' => out.extend(['\\', c]),
                '%' => out.push_str("%%"),
                c => out.push(c),
            }
        }
        out.push('"');
        out.replace('\\', "\\\\")
    };
    format!(
        "[Desktop Entry]\nType=Application\nName={name}\nExec={} {}\nIcon=tor-control-panel\nTerminal=false\n",
        quote(program),
        quote(&format!("--profile={profile}")),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_entry_quotes_the_command() {
        let entry = desktop_entry("/opt/my apps/tcp", "a$b 50%", "TCP");
        assert!(entry.contains("Exec=\"/opt/my apps/tcp\" \"--profile=a\\\\$b 50%%\"\n"), "{entry}");
    }
}
