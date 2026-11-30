//! Updater: checks the GitHub releases of the project, downloads the package for this system,
//! verifies its SHA-256 checksum (`<asset>.sha256` next to it in the release) and replaces the
//! installed copy:
//!
//! - Linux: the AppImage file ($APPIMAGE)
//! - Windows: the exe (the running exe is renamed to `.old` first and deleted on the next start)
//! - macOS: the "ServiceNow Bell.app" bundle (from the zip)
//!
//! Afterwards the new version is started; it waits until this process has released the
//! single-instance lock (see main.rs).

use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;
use sha2::{Digest, Sha256};

/// Set for the process started after an update.
pub const AFTER_UPDATE_ENV: &str = "SNOW_BELL_AFTER_UPDATE";

/// `owner/repo` on GitHub (from `repository` in Cargo.toml).
pub fn repo() -> &'static str {
    env!("CARGO_PKG_REPOSITORY").trim_start_matches("https://github.com/").trim_end_matches('/')
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Release {
    pub version: String,
    pub page: String,
    /// Package for this system: (name, download URL)
    pub asset: Option<(String, String)>,
    pub checksum_url: Option<String>,
}

#[derive(Deserialize)]
struct GhAsset {
    name: String,
    browser_download_url: String,
}

#[derive(Deserialize)]
struct GhRelease {
    tag_name: String,
    html_url: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<GhAsset>,
}

/// Parses "v1.2.3" / "1.2" into comparable numbers (pre-release suffixes are ignored).
pub fn parse_version(v: &str) -> Vec<u64> {
    v.trim().trim_start_matches(['v', 'V']).split(['-', '+']).next().unwrap_or("").split('.').map(|p| p.parse().unwrap_or(0)).collect()
}

pub fn is_newer(candidate: &str, current: &str) -> bool {
    let (mut a, mut b) = (parse_version(candidate), parse_version(current));
    let n = a.len().max(b.len());
    a.resize(n, 0);
    b.resize(n, 0);
    a > b
}

/// Suffix of the release asset for this system.
fn asset_suffix() -> &'static str {
    if cfg!(windows) {
        "-x86_64.exe"
    } else if cfg!(target_os = "macos") {
        if cfg!(target_arch = "aarch64") {
            "-macos-arm64.zip"
        } else {
            "-macos-x64.zip"
        }
    } else {
        "-x86_64.AppImage"
    }
}

/// Picks the newest release (no drafts; pre-releases only below 1.0) from `/releases`.
pub fn newest(json: &str) -> Result<Option<Release>, String> {
    let list: Vec<GhRelease> = serde_json::from_str(json).map_err(|e| format!("GitHub: {e}"))?;
    let best = list
        .into_iter()
        .filter(|r| !r.draft && (!r.prerelease || parse_version(&r.tag_name).first() == Some(&0)))
        .max_by(|a, b| parse_version(&a.tag_name).cmp(&parse_version(&b.tag_name)));
    Ok(best.map(|r| {
        let asset = r.assets.iter().find(|a| a.name.ends_with(asset_suffix()));
        let checksum_url = asset.and_then(|ai| r.assets.iter().find(|a| a.name == format!("{}.sha256", ai.name))).map(|a| a.browser_download_url.clone());
        Release {
            version: r.tag_name.trim_start_matches(['v', 'V']).to_string(),
            page: r.html_url,
            asset: asset.map(|a| (a.name.clone(), a.browser_download_url.clone())),
            checksum_url,
        }
    }))
}

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new().timeout_connect(Duration::from_secs(15)).timeout(Duration::from_secs(600)).try_proxy_from_env(true).build()
}

fn get(url: &str, limit: u64) -> Result<Vec<u8>, String> {
    let resp = agent()
        .get(url)
        .set("User-Agent", &format!("snow-bell/{}", env!("CARGO_PKG_VERSION")))
        .set("Accept", "application/vnd.github+json")
        .call()
        .map_err(|e| format!("{url}: {e}"))?;
    let mut data = Vec::new();
    resp.into_reader().take(limit).read_to_end(&mut data).map_err(|e| e.to_string())?;
    Ok(data)
}

/// Looks for a newer release. `Ok(None)` = up to date.
pub fn check() -> Result<Option<Release>, String> {
    // SNOW_BELL_RELEASES_URL: a different release list (testing the updater against a local server).
    let url = std::env::var("SNOW_BELL_RELEASES_URL").unwrap_or_else(|_| format!("https://api.github.com/repos/{}/releases?per_page=20", repo()));
    let json = get(&url, 4 << 20)?;
    let rel = newest(&String::from_utf8_lossy(&json))?;
    Ok(rel.filter(|r| is_newer(&r.version, env!("CARGO_PKG_VERSION"))))
}

/// What an update replaces: the AppImage, the exe or the app bundle. None when this copy was not
/// installed from a release package (e.g. started from a cargo build).
pub fn installed_target() -> Option<PathBuf> {
    if cfg!(target_os = "linux") {
        return std::env::var_os("APPIMAGE").map(PathBuf::from).filter(|p| p.is_file());
    }
    let exe = std::env::current_exe().ok()?;
    if cfg!(target_os = "macos") {
        // .../ServiceNow Bell.app/Contents/MacOS/snow-bell
        let app = exe.parent()?.parent()?.parent()?;
        return (app.extension().is_some_and(|e| e == "app")).then(|| app.to_path_buf());
    }
    Some(exe)
}

/// Where the new version goes: when the current name contains the running version
/// (`SnowBell-0.2.0-x86_64.AppImage`), the new one gets the new version in its name.
pub fn new_target(target: &Path, current: &str, new: &str) -> PathBuf {
    let name = target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    if !current.is_empty() && name.contains(current) {
        target.with_file_name(name.replacen(current, new, 1))
    } else {
        target.to_path_buf()
    }
}

/// Downloads and verifies the package of `rel`.
fn download(rel: &Release) -> Result<Vec<u8>, String> {
    let (_, url) = rel.asset.as_ref().ok_or("The release has no package for this system.")?;
    let checksum_url = rel.checksum_url.as_ref().ok_or("The release has no checksum file; the update was not installed.")?;
    let data = get(url, 1 << 30)?;
    let sum = String::from_utf8_lossy(&get(checksum_url, 4096)?).split_whitespace().next().unwrap_or("").to_lowercase();
    let actual = format!("{:x}", Sha256::digest(&data));
    if sum != actual {
        return Err(format!("Checksum mismatch (expected {sum}, got {actual})."));
    }
    Ok(data)
}

/// Installs `rel` in place of `target` and returns the program to start afterwards.
pub fn install(rel: &Release, target: &Path) -> Result<PathBuf, String> {
    let data = download(rel)?;
    let dest = new_target(target, env!("CARGO_PKG_VERSION"), &rel.version);
    let exe = replace(&data, target, &dest)?;
    // Autostart points at the AppImage / exe; keep it pointing at the renamed new one.
    if dest != target && crate::platform::autostart_enabled() {
        let _ = crate::platform::set_autostart_exe(&dest.display().to_string());
    }
    Ok(exe)
}

/// Linux: the new AppImage replaces the old file (rename is atomic; the running process keeps
/// its mounted image).
#[cfg(target_os = "linux")]
fn replace(data: &[u8], target: &Path, dest: &Path) -> Result<PathBuf, String> {
    use std::os::unix::fs::PermissionsExt;
    if data.len() < 1 << 20 || &data[1..4] != b"ELF" {
        return Err("The downloaded file is not an AppImage.".into());
    }
    let tmp = staging(dest);
    let r = (|| {
        std::fs::write(&tmp, data).map_err(|e| format!("{}: {e}", tmp.display()))?;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755)).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, dest).map_err(|e| format!("{}: {e}", dest.display()))
    })();
    if r.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    r?;
    if dest != target {
        let _ = std::fs::remove_file(target);
    }
    Ok(dest.to_path_buf())
}

/// Windows: a running exe cannot be overwritten, but renamed. It goes to `<name>.old`, which the
/// next start deletes (see cleanup).
#[cfg(windows)]
fn replace(data: &[u8], target: &Path, dest: &Path) -> Result<PathBuf, String> {
    if data.len() < 1 << 20 || &data[..2] != b"MZ" {
        return Err("The downloaded file is not a Windows program.".into());
    }
    let tmp = staging(dest);
    std::fs::write(&tmp, data).map_err(|e| format!("{}: {e}", tmp.display()))?;
    let old = old_path(target);
    let _ = std::fs::remove_file(&old);
    if let Err(e) = std::fs::rename(target, &old) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("{}: {e}", target.display()));
    }
    if let Err(e) = std::fs::rename(&tmp, dest) {
        let _ = std::fs::rename(&old, target);
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("{}: {e}", dest.display()));
    }
    Ok(dest.to_path_buf())
}

/// macOS: unpacks the zip next to the app and swaps the bundles. The app keeps its name.
#[cfg(target_os = "macos")]
fn replace(data: &[u8], target: &Path, _dest: &Path) -> Result<PathBuf, String> {
    let dir = target.parent().ok_or("no parent directory")?;
    let work = dir.join(format!(".snow-bell-update-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir_all(&work).map_err(|e| format!("{}: {e}", work.display()))?;
    let r = (|| {
        let zip = work.join("update.zip");
        std::fs::write(&zip, data).map_err(|e| e.to_string())?;
        let ok = std::process::Command::new("/usr/bin/ditto").arg("-x").arg("-k").arg(&zip).arg(&work).status().map_err(|e| e.to_string())?.success();
        if !ok {
            return Err("Cannot unpack the update.".to_string());
        }
        let app = std::fs::read_dir(&work)
            .map_err(|e| e.to_string())?
            .flatten()
            .map(|e| e.path())
            .find(|p| p.extension().is_some_and(|e| e == "app") && p.join("Contents/MacOS/snow-bell").is_file())
            .ok_or("The update contains no app.")?;
        let old = work.join("old.app");
        std::fs::rename(target, &old).map_err(|e| format!("{}: {e}", target.display()))?;
        if let Err(e) = std::fs::rename(&app, target) {
            let _ = std::fs::rename(&old, target);
            return Err(format!("{}: {e}", target.display()));
        }
        Ok(target.join("Contents/MacOS/snow-bell"))
    })();
    let _ = std::fs::remove_dir_all(&work);
    r
}

#[cfg(not(target_os = "macos"))]
fn staging(dest: &Path) -> PathBuf {
    let name = dest.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    dest.with_file_name(format!(".{name}.download"))
}

#[cfg(windows)]
fn old_path(exe: &Path) -> PathBuf {
    let name = exe.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    exe.with_file_name(format!("{name}.old"))
}

/// Removes leftovers of earlier versions: the renamed exe (Windows) and extracted login windows.
pub fn cleanup() {
    #[cfg(windows)]
    if let Ok(exe) = std::env::current_exe() {
        if let Ok(dir) = std::fs::read_dir(exe.parent().unwrap_or(Path::new("."))) {
            for e in dir.flatten() {
                if e.file_name().to_string_lossy().ends_with(".exe.old") {
                    let _ = std::fs::remove_file(e.path());
                }
            }
        }
    }
    let current = concat!("webview-", env!("CARGO_PKG_VERSION"));
    if let Ok(dir) = std::fs::read_dir(crate::config::state_dir()) {
        for e in dir.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with("webview-") && name != current {
                let _ = std::fs::remove_dir_all(e.path());
            }
        }
    }
}

/// Starts `exe` (the new version). It waits for this process to release the lock.
pub fn restart(exe: &Path) -> Result<(), String> {
    let mut cmd = std::process::Command::new(exe);
    cmd.env(AFTER_UPDATE_ENV, "1").stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    for var in ["APPIMAGE", "APPDIR", "ARGV0", "OWD", "LD_LIBRARY_PATH"] {
        cmd.env_remove(var);
    }
    #[cfg(target_os = "linux")]
    without_inherited_fds(&mut cmd);
    cmd.spawn().map(|_| ()).map_err(|e| format!("{}: {e}", exe.display()))
}

/// Makes `cmd` start without the open descriptors of this process (except stdin/out/err). The
/// AppImage runtime of the running version keeps its mount until every process holding one of
/// its descriptors has exited; handed down, they would keep the old version mounted.
#[cfg(target_os = "linux")]
fn without_inherited_fds(cmd: &mut std::process::Command) {
    use std::os::unix::process::CommandExt;
    // SAFETY: only async-signal-safe calls (close_range, close) run between fork and exec.
    unsafe {
        cmd.pre_exec(|| {
            if libc::syscall(libc::SYS_close_range, 3u32, u32::MAX, 0u32) == 0 {
                return Ok(());
            }
            for fd in 3..1024 {
                libc::close(fd);
            }
            Ok(())
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert!(is_newer("v0.3.0", "0.2.0"));
        assert!(is_newer("0.2.1", "0.2"));
        assert!(is_newer("1.0", "0.9.9"));
        assert!(!is_newer("v0.2.0", "0.2.0"));
        assert!(!is_newer("0.2.0-beta", "0.2.0"));
        assert_eq!(repo(), "StofflHD/snow-bell");
    }

    #[test]
    fn picks_newest_release_with_assets() {
        let s = asset_suffix();
        let json = format!(
            r#"[
          {{"tag_name":"v0.3.0","html_url":"https://x/0.3","draft":false,"prerelease":false,
           "assets":[{{"name":"SnowBell-0.3.0{s}","browser_download_url":"https://x/a"}},
                     {{"name":"SnowBell-0.3.0{s}.sha256","browser_download_url":"https://x/s"}},
                     {{"name":"SnowBell-0.3.0-other.bin","browser_download_url":"https://x/o"}}]}},
          {{"tag_name":"v0.4.0","html_url":"https://x/0.4","draft":true,"assets":[]}},
          {{"tag_name":"v0.2.0","html_url":"https://x/0.2","assets":[]}}
        ]"#
        );
        let r = newest(&json).unwrap().unwrap();
        assert_eq!(r.version, "0.3.0", "drafts are skipped");
        assert_eq!(r.asset.as_ref().unwrap().1, "https://x/a");
        assert_eq!(r.checksum_url.as_deref(), Some("https://x/s"));
        let json = r#"[{"tag_name":"v1.1.0-rc1","html_url":"u","prerelease":true},{"tag_name":"v1.0.0","html_url":"u"}]"#;
        assert_eq!(newest(json).unwrap().unwrap().version, "1.0.0", "no pre-releases from 1.0 on");
    }

    #[test]
    fn versioned_file_names() {
        let p = Path::new("/apps/SnowBell-0.2.0-x86_64.AppImage");
        assert_eq!(new_target(p, "0.2.0", "0.3.0"), Path::new("/apps/SnowBell-0.3.0-x86_64.AppImage"));
        assert_eq!(new_target(Path::new("/apps/snow-bell.AppImage"), "0.2.0", "0.3.0"), Path::new("/apps/snow-bell.AppImage"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn replaces_appimage() {
        let dir = std::env::temp_dir().join(format!("snow-bell-upd-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let old = dir.join("SnowBell-0.2.0-x86_64.AppImage");
        std::fs::write(&old, b"old").unwrap();
        assert!(replace(b"not an appimage", &old, &old).is_err());
        let mut data = b"\x7fELF".to_vec();
        data.resize(2 << 20, 7);
        let dest = new_target(&old, "0.2.0", "0.3.0");
        assert_eq!(replace(&data, &old, &dest).unwrap(), dest);
        assert_eq!(std::fs::read(&dest).unwrap(), data);
        assert!(!old.exists(), "the old version is removed");
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&dest).unwrap().permissions().mode() & 0o111, 0o111);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
