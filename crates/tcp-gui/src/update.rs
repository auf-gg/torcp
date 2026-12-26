//! Updates of the Windows build from the GitHub releases; Linux packages update with the
//! system.
//!
//! A release has one installer per architecture. It also updates a portable copy, in its
//! folder. A downloaded installer waits in `<profile>/updates` and runs at the next start, or
//! as soon as the program has stopped tor and exits when the user asked for it.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use sha2::{Digest, Sha256};
use tcp_core::paths::Paths;

pub const SUPPORTED: bool = cfg!(windows);
pub const RELEASES: &str = "https://github.com/auf-gg/torcp/releases";
/// `TORCP_RELEASES` at build time: a local server for tests of the whole update.
const SOURCE: &str = match option_env!("TORCP_RELEASES") {
    Some(url) => url,
    None => RELEASES,
};
const CURRENT: &str = env!("CARGO_PKG_VERSION");

/// The user asked to install the update now: the program exits and comes back.
pub static NOW: AtomicBool = AtomicBool::new(false);

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

fn parse(version: &str) -> Option<[u32; 3]> {
    let mut parts = version.split('.').map(|part| part.parse().ok());
    let version = [parts.next()??, parts.next()??, parts.next()??];
    parts.next().is_none().then_some(version)
}

fn newer(version: &str, current: &str) -> bool {
    matches!((parse(version), parse(current)), (Some(v), Some(c)) if v > c)
}

fn installer(version: &str) -> String {
    format!("torcp-{version}-{}-setup.exe", std::env::consts::ARCH)
}

pub fn folder(paths: &Paths) -> PathBuf {
    paths.user_dir.join("updates")
}

// `ring`: see `tcp_tor`'s exit address check.
#[allow(deprecated)]
fn tls() -> ureq::tls::TlsConfig {
    let provider = tokio_rustls::rustls::crypto::ring::default_provider();
    ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::Rustls)
        .root_certs(ureq::tls::RootCerts::WebPki)
        .unversioned_rustls_crypto_provider(std::sync::Arc::new(provider))
        .build()
}

/// `proxy`: `socks5h://…` or `http://…` of tor, or a direct connection.
fn agent(source: &str, proxy: Option<&str>, redirects: u32) -> Result<ureq::Agent> {
    let mut config = ureq::Agent::config_builder()
        .user_agent("torcp")
        .tls_config(tls())
        .https_only(source.starts_with("https:"))
        .max_redirects(redirects)
        .max_redirects_will_error(false)
        .timeout_connect(Some(Duration::from_secs(60)))
        .timeout_recv_response(Some(Duration::from_secs(60)))
        .timeout_global(Some(Duration::from_secs(3600)));
    if let Some(proxy) = proxy {
        config = config.proxy(Some(ureq::Proxy::new(proxy)?));
    }
    Ok(config.build().into())
}

/// The version of the latest release if it is newer than this program.
pub fn check(proxy: Option<&str>) -> Result<Option<String>> {
    latest(SOURCE, proxy, CURRENT)
}

/// The page of the latest release redirects to its tag. Unlike the API it does not limit the
/// requests of one address, which many users of a tor exit share.
fn latest(source: &str, proxy: Option<&str>, current: &str) -> Result<Option<String>> {
    let answer = agent(source, proxy, 0)?.get(format!("{source}/latest")).call()?;
    let page = answer.headers().get("location").and_then(|page| page.to_str().ok());
    let version = page.and_then(|page| page.rsplit_once("/tag/v")).map(|(_, version)| version);
    let version = version.filter(|version| parse(version).is_some()).ok_or("no release found")?;
    Ok(newer(version, current).then(|| version.to_owned()))
}

pub fn downloaded(folder: &Path, version: &str) -> bool {
    folder.join(installer(version)).is_file()
}

/// Puts the installer of `version` into `folder` once its checksum is right.
pub fn download(proxy: Option<&str>, version: &str, folder: &Path, progress: impl FnMut(u8)) -> Result<()> {
    fetch(SOURCE, proxy, version, folder, progress)
}

fn fetch(source: &str, proxy: Option<&str>, version: &str, folder: &Path, mut progress: impl FnMut(u8)) -> Result<()> {
    let agent = agent(source, proxy, 5)?;
    let name = installer(version);
    let sums = agent.get(format!("{source}/download/v{version}/SHA256SUMS")).call()?.body_mut().read_to_string()?;
    let sum = sums.lines().find_map(|line| line.split_once("  ").filter(|(_, file)| *file == name));
    let (sum, _) = sum.ok_or("the release has no installer for this computer")?;

    let mut answer = agent.get(format!("{source}/download/v{version}/{name}")).call()?;
    let size = answer.body().content_length().unwrap_or(0).max(1);
    let mut body = answer.body_mut().as_reader();
    std::fs::create_dir_all(folder)?;
    let part = folder.join("download.part");
    let mut file = std::fs::File::create(&part)?;
    let (mut hash, mut done, mut buffer) = (Sha256::new(), 0u64, vec![0; 64 * 1024]);
    loop {
        let len = body.read(&mut buffer)?;
        if len == 0 {
            break;
        }
        file.write_all(&buffer[..len])?;
        hash.update(&buffer[..len]);
        done += len as u64;
        progress((done * 100 / size).min(100) as u8);
    }
    file.sync_all()?;
    drop(file);
    if hex::encode(hash.finalize()) != sum {
        let _ = std::fs::remove_file(&part);
        return Err("wrong checksum of the installer".into());
    }
    Ok(std::fs::rename(&part, folder.join(name))?)
}

/// Starts the installer that waits in the profile. `true`: this program must exit now, the
/// installer replaces it and starts it again.
pub fn install(paths: &Paths) -> bool {
    if !SUPPORTED {
        return false;
    }
    let folder = folder(paths);
    let Some(setup) = waiting(&folder, CURRENT) else {
        // What the last update left.
        let _ = std::fs::remove_dir_all(&folder);
        return false;
    };
    // One attempt only: a failing installer must not keep the program from starting.
    let once = folder.join("setup.exe");
    let started = std::fs::rename(&setup, &once).and_then(|()| start(&once, paths));
    if let Err(e) = &started {
        tracing::warn!("{}: {e}", once.display());
    }
    started.is_ok()
}

fn waiting(folder: &Path, current: &str) -> Option<PathBuf> {
    let (before, after) = installer("|").split_once('|').map(|(a, b)| (a.to_owned(), b.to_owned()))?;
    let files = std::fs::read_dir(folder).ok()?.flatten().map(|entry| entry.path());
    files
        .filter_map(|path| {
            let version = path.file_name()?.to_str()?.strip_prefix(&before)?.strip_suffix(&after)?.to_owned();
            newer(&version, current).then(|| (parse(&version), path))
        })
        .max()
        .map(|(_, path)| path)
}

/// Neither a profile name nor a path can hold a quote. NSIS takes `/D=` last and unquoted.
#[cfg(windows)]
fn start(setup: &Path, paths: &Paths) -> std::io::Result<()> {
    use std::os::windows::process::CommandExt;
    let arguments = format!("/S /UPDATE /PROFILE=\"{}\" /D={}", paths.profile, paths.program_dir.display());
    std::process::Command::new(setup).raw_arg(arguments).spawn().map(drop)
}

#[cfg(not(windows))]
fn start(_setup: &Path, _paths: &Paths) -> std::io::Result<()> {
    Err(std::io::ErrorKind::Unsupported.into())
}

/// Installs the downloaded update when the user asked for it.
pub fn install_now(paths: &Paths) {
    if NOW.load(Ordering::Relaxed) {
        install(paths);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    /// Answers `answers.len()` requests by path.
    fn server(answers: Vec<(String, Vec<u8>)>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for _ in 0..answers.len() {
                let (mut stream, _) = listener.accept().unwrap();
                let mut request = Vec::new();
                while !request.ends_with(b"\r\n\r\n") {
                    let mut byte = [0];
                    stream.read_exact(&mut byte).unwrap();
                    request.push(byte[0]);
                }
                let request = String::from_utf8(request).unwrap();
                let path = request.split(' ').nth(1).unwrap();
                let (_, answer) = answers.iter().find(|(known, _)| known == path).unwrap();
                stream.write_all(answer).unwrap();
            }
        });
        address
    }

    fn ok(body: &[u8]) -> Vec<u8> {
        let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
        [head.as_bytes(), body].concat()
    }

    #[test]
    fn compares_versions_as_numbers() {
        assert!(newer("0.10.0", "0.9.9") && newer("1.0.0", "0.99.99"));
        assert!(!newer("0.3.1", "0.3.1") && !newer("0.3.0", "0.3.1"));
        assert!(!newer("0.4", "0.3.1") && !newer("0.4.0.1", "0.3.1") && !newer("../0.4.0", "0.3.1"));
    }

    /// The proxy gets the name of the host and not an address: nothing leaves beside tor.
    #[test]
    fn asks_through_the_socks_port_of_tor() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let proxy = format!("socks5h://torcp-update:0@{}", listener.local_addr().unwrap());
        let tor = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut read = |len: usize, answer: &[u8]| {
                let mut data = vec![0; len];
                stream.read_exact(&mut data).unwrap();
                stream.write_all(answer).unwrap();
                data
            };
            let methods = usize::from(read(2, &[])[1]);
            assert!(read(methods, &[5, 2]).contains(&2));
            assert_eq!(read(2 + 12 + 1 + 1, &[1, 0]), b"\x01\x0ctorcp-update\x010");
            let target = read(5 + 15 + 2, &[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]);
            assert_eq!(target, b"\x05\x01\x00\x03\x0frelease.invalid\x00\x50");
            read(4, b"HTTP/1.1 302 Found\r\nLocation: /tag/v0.2.0\r\nContent-Length: 0\r\n\r\n");
        });
        let found = latest("http://release.invalid", Some(&proxy), "0.1.0").map_err(|e| e.to_string());
        assert_eq!(found, Ok(Some("0.2.0".into())));
        tor.join().unwrap();
    }

    #[test]
    fn the_latest_release_is_where_its_page_redirects() {
        let release = |to: &str| {
            let head = format!("HTTP/1.1 302 Found\r\nLocation: {to}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            let url = server(vec![("/latest".into(), head.into_bytes())]);
            latest(&url, None, "0.1.0").map_err(|e| e.to_string())
        };
        assert_eq!(release("https://example.org/releases/tag/v0.2.0"), Ok(Some("0.2.0".into())));
        assert_eq!(release("https://example.org/releases/tag/v0.1.0"), Ok(None));
        // No release yet.
        assert!(release("https://example.org/releases").is_err());
        assert!(release("https://example.org/releases/tag/v1/../../x").is_err());
    }

    #[test]
    fn keeps_only_an_installer_with_the_right_checksum() {
        let folder = std::env::temp_dir().join(format!("torcp-update-{}", std::process::id()));
        let name = installer("0.2.0");
        let get = |sum: &str| {
            let url = server(vec![
                ("/download/v0.2.0/SHA256SUMS".into(), ok(format!("00  other\n{sum}  {name}\n").as_bytes())),
                (format!("/download/v0.2.0/{name}"), ok(b"installer")),
            ]);
            fetch(&url, None, "0.2.0", &folder, |_| ())
        };
        assert!(get(&"0".repeat(64)).is_err());
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 0);
        get(&hex::encode(Sha256::digest(b"installer"))).unwrap();
        assert!(downloaded(&folder, "0.2.0"));
        assert_eq!(waiting(&folder, "0.1.0"), Some(folder.join(&name)));
        assert_eq!(waiting(&folder, "0.2.0"), None);
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
