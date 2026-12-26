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

/// Shows `shield` in the title bar and the task bar.
#[cfg(not(windows))]
pub fn set_window_icon(ctx: &egui::Context, _frame: &eframe::Frame, shield: crate::icons::Shield) {
    let image = shield.image(64);
    let (width, height) = image.dimensions();
    let icon = egui::IconData { rgba: image.into_raw(), width, height };
    ctx.send_viewport_cmd(egui::ViewportCommand::Icon(Some(std::sync::Arc::new(icon))));
}

/// Shows `shield` in the title bar and the task bar. `ViewportCommand::Icon` would only
/// change the small icon, not the one of the task bar.
#[cfg(windows)]
pub fn set_window_icon(_ctx: &egui::Context, frame: &eframe::Frame, shield: crate::icons::Shield) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateIconFromResourceEx, GetSystemMetrics, ICON_BIG, ICON_SMALL, LR_DEFAULTCOLOR, SM_CXICON, SM_CXSMICON,
        SendMessageW, WM_SETICON,
    };
    /// Icon handles by state and size, kept for the life of the process.
    static ICONS: std::sync::Mutex<[[isize; 2]; 4]> = std::sync::Mutex::new([[0; 2]; 4]);

    let Ok(handle) = frame.window_handle() else { return };
    let RawWindowHandle::Win32(window) = handle.as_raw() else { return };
    let mut icons = ICONS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    for (slot, (kind, metric)) in [(ICON_BIG, SM_CXICON), (ICON_SMALL, SM_CXSMICON)].into_iter().enumerate() {
        let icon = &mut icons[shield as usize][slot];
        if *icon == 0 {
            // SAFETY: no preconditions.
            let size = unsafe { GetSystemMetrics(metric) }.max(16);
            let mut png = std::io::Cursor::new(Vec::new());
            if shield.image(size as u32).write_to(&mut png, image::ImageFormat::Png).is_err() {
                return;
            }
            let png = png.into_inner();
            // SAFETY: `png` is a valid icon image of the given length; the call copies it.
            *icon = unsafe {
                CreateIconFromResourceEx(png.as_ptr(), png.len() as u32, 1, 0x0003_0000, size, size, LR_DEFAULTCOLOR)
            } as isize;
        }
        if *icon != 0 {
            // SAFETY: the window belongs to this thread and the icon is never destroyed.
            unsafe { SendMessageW(window.hwnd.get() as _, WM_SETICON, kind as usize, *icon) };
        }
    }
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

/// Whether this program starts with `profile` when the user logs in.
#[cfg(not(windows))]
pub fn autostart(profile: &str) -> bool {
    let text = autostart_file(profile).and_then(std::fs::read_to_string).unwrap_or_default();
    let Ok(expected) = autostart_entry(profile) else { return false };
    // Desktop environments add lines, and some switch an entry off with `Hidden`.
    let command = expected.lines().find(|line| line.starts_with("Exec="));
    command.is_some_and(|command| text.lines().any(|line| line == command)) && !text.lines().any(|line| line == "Hidden=true")
}

/// Starts this program with `profile` when the user logs in, or no longer does.
#[cfg(not(windows))]
pub fn set_autostart(profile: &str, on: bool) -> std::io::Result<()> {
    let file = autostart_file(profile)?;
    if on {
        std::fs::create_dir_all(file.parent().unwrap_or(&file))?;
        return std::fs::write(&file, autostart_entry(profile)?);
    }
    match std::fs::remove_file(&file) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// XDG Autostart.
#[cfg(not(windows))]
fn autostart_file(profile: &str) -> std::io::Result<std::path::PathBuf> {
    let dirs = directories::BaseDirs::new().filter(|_| !cfg!(target_os = "macos"));
    let dirs = dirs.ok_or(std::io::ErrorKind::Unsupported)?;
    Ok(dirs.config_dir().join("autostart").join(format!("tor-control-panel-{profile}.desktop")))
}

#[cfg(not(windows))]
fn autostart_entry(profile: &str) -> std::io::Result<String> {
    Ok(desktop_entry(&std::env::current_exe()?.to_string_lossy(), profile, "Tor Control Panel"))
}

#[cfg(windows)]
pub use registry::{autostart, set_autostart};

/// The `Run` key of the current user.
#[cfg(windows)]
mod registry {
    use std::ptr::null_mut;
    use windows_sys::Win32::{
        Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS},
        System::Registry::{
            HKEY_CURRENT_USER, REG_SZ, RRF_RT_ANY, RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW,
        },
    };

    const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    /// Task Manager keeps here what the user switched off: the first byte is odd then.
    const APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain([0]).collect()
    }

    fn name(profile: &str) -> Vec<u16> {
        wide(&format!("Tor Control Panel ({profile})"))
    }

    /// Neither a path nor a profile name can hold a quote.
    fn command(profile: &str) -> std::io::Result<Vec<u8>> {
        let command = format!("\"{}\" \"--profile={profile}\"", std::env::current_exe()?.display());
        Ok(wide(&command).into_iter().flat_map(u16::to_le_bytes).collect())
    }

    fn check(status: u32) -> std::io::Result<()> {
        if status == ERROR_SUCCESS { Ok(()) } else { Err(std::io::Error::from_raw_os_error(status as i32)) }
    }

    fn read(key: &str, name: &[u16]) -> Option<Vec<u8>> {
        let mut data = vec![0u8; 4096];
        let mut len = data.len() as u32;
        // SAFETY: both strings end with zero and `len` is the size of `data`.
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER, wide(key).as_ptr(), name.as_ptr(), RRF_RT_ANY,
                null_mut(), data.as_mut_ptr().cast(), &mut len,
            )
        };
        data.truncate(len as usize);
        (status == ERROR_SUCCESS).then_some(data)
    }

    fn delete(key: &str, name: &[u16]) -> std::io::Result<()> {
        // SAFETY: both strings end with zero.
        match unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, wide(key).as_ptr(), name.as_ptr()) } {
            ERROR_FILE_NOT_FOUND => Ok(()),
            status => check(status),
        }
    }

    pub fn autostart(profile: &str) -> bool {
        let name = name(profile);
        let switched_off = read(APPROVED, &name).is_some_and(|data| data.first().is_some_and(|flag| flag & 1 == 1));
        !switched_off && read(RUN, &name).is_some_and(|data| command(profile).is_ok_and(|command| command == data))
    }

    pub fn set_autostart(profile: &str, on: bool) -> std::io::Result<()> {
        let name = name(profile);
        delete(APPROVED, &name)?;
        if !on {
            return delete(RUN, &name);
        }
        let data = command(profile)?;
        // SAFETY: the strings end with zero and the length is that of `data`.
        check(unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER, wide(RUN).as_ptr(), name.as_ptr(), REG_SZ,
                data.as_ptr().cast(), data.len() as u32,
            )
        })
    }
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
