//! Login dispatch: the built-in webview helper (snow-bell-webview, WebKitGTK) or Firefox.
//!
//! The helper is a separate program so that snow-bell itself does not depend on WebKitGTK.
//! The AppImage bundles WebKitGTK with its libraries (usr/lib/x86_64-linux-gnu). They need a
//! glibc at least as new as the build host's; if they cannot load, the helper is retried with
//! the system's WebKitGTK, and with "auto" as a last resort Firefox is used.

use std::path::PathBuf;
use std::process::{Command, Stdio};

use serde::Deserialize;

use crate::browser::LoginOptions;
use crate::config::{state_dir, Config, Session};

enum Failure {
    /// The helper is missing or cannot start (e.g. no WebKitGTK on this system).
    Unavailable(String),
    /// The user closed the login window.
    Cancelled,
    Other(String),
}

#[cfg(not(windows))]
fn helper_path() -> Option<PathBuf> {
    let p = std::env::current_exe().ok()?.parent()?.join("snow-bell-webview");
    p.is_file().then_some(p)
}

/// Windows: snow-bell-webview.exe needs WebView2Loader.dll at load time. Both are embedded in
/// snow-bell.exe (see build.rs) and extracted to %LOCALAPPDATA%\snow-bell\webview-<version>.
/// The WebView2 runtime itself comes with Windows 10/11.
#[cfg(windows)]
fn helper_path() -> Option<PathBuf> {
    const EXE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/snow-bell-webview.exe"));
    const DLL: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/WebView2Loader.dll"));
    if EXE.is_empty() || DLL.is_empty() {
        return None;
    }
    let dir = state_dir().join(concat!("webview-", env!("CARGO_PKG_VERSION")));
    let exe = dir.join("snow-bell-webview.exe");
    for (name, data) in [("snow-bell-webview.exe", EXE), ("WebView2Loader.dll", DLL)] {
        let path = dir.join(name);
        if std::fs::metadata(&path).map(|m| m.len()).ok() != Some(data.len() as u64) {
            std::fs::create_dir_all(&dir).ok()?;
            let tmp = path.with_extension("tmp");
            std::fs::write(&tmp, data).ok()?;
            std::fs::rename(&tmp, &path).ok()?;
        }
    }
    Some(exe)
}

pub fn webview_available() -> bool {
    #[cfg(windows)]
    return !include_bytes!(concat!(env!("OUT_DIR"), "/snow-bell-webview.exe")).is_empty();
    #[cfg(not(windows))]
    helper_path().is_some()
}

/// The `usr` directory of the AppImage if it carries its own WebKitGTK.
fn bundle_dir(helper: &std::path::Path) -> Option<PathBuf> {
    if cfg!(windows) {
        return None;
    }
    let usr = helper.parent()?.parent()?;
    usr.join("lib/x86_64-linux-gnu/libwebkit2gtk-4.1.so.0").is_file().then(|| usr.to_path_buf())
}

/// Points the helper (and the WebKit processes it starts) at the bundled libraries. Only the
/// helper gets this environment; snow-bell itself and programs it opens use the system's.
fn use_bundle(cmd: &mut Command, usr: &std::path::Path) {
    let lib = usr.join("lib/x86_64-linux-gnu");
    let mut path = lib.clone().into_os_string();
    if let Some(old) = std::env::var_os("LD_LIBRARY_PATH").filter(|v| !v.is_empty()) {
        path.push(":");
        path.push(old);
    }
    cmd.env("LD_LIBRARY_PATH", path)
        .env("GIO_MODULE_DIR", lib.join("gio/modules"))
        .env("GDK_PIXBUF_MODULE_FILE", lib.join("gdk-pixbuf-2.0/2.10.0/loaders.cache"))
        .env("GSETTINGS_SCHEMA_DIR", usr.join("share/glib-2.0/schemas"))
        // The bubblewrap sandbox would need bwrap on the host and cannot see the AppImage mount.
        // The window only shows the instance and its sign-in pages.
        .env("WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS", "1")
        // libwebkit2gtk is patched to start its processes from ./lib/x86_64-linux-gnu/webkit2gtk-4.1.
        .current_dir(usr);
}

#[derive(Deserialize)]
struct HelperOutput {
    token: String,
    cookies: Vec<(String, String)>,
}

fn webview_login(cfg: &Config, opts: &LoginOptions) -> Result<Session, Failure> {
    let helper = helper_path().ok_or_else(|| Failure::Unavailable("snow-bell-webview not found".into()))?;
    if let Some(usr) = bundle_dir(&helper) {
        match run_helper(&helper, Some(&usr), cfg, opts) {
            Err(Failure::Unavailable(e)) => eprintln!("Bundled WebKitGTK not usable ({e}); trying the system's"),
            r => return r,
        }
    }
    run_helper(&helper, None, cfg, opts)
}

fn run_helper(helper: &std::path::Path, bundle: Option<&std::path::Path>, cfg: &Config, opts: &LoginOptions) -> Result<Session, Failure> {
    let mut cmd = Command::new(helper);
    if let Some(usr) = bundle {
        use_bundle(&mut cmd, usr);
    }
    cmd.arg(&cfg.instance).arg(state_dir().join("webview")).arg("--timeout").arg(opts.timeout.as_secs().to_string());
    if opts.headless {
        cmd.arg("--hidden");
    }
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let out = cmd.output().map_err(|e| Failure::Unavailable(e.to_string()))?;
    let stderr = String::from_utf8_lossy(&out.stderr);
    match out.status.code() {
        Some(0) => {
            let o: HelperOutput = serde_json::from_slice(&out.stdout).map_err(|e| Failure::Other(format!("webview: {e}")))?;
            Ok(Session { cookies: o.cookies, token: o.token })
        }
        Some(3) => Err(Failure::Cancelled),
        // No webview (Windows: WebView2 runtime missing).
        Some(4) => Err(Failure::Unavailable(stderr.trim().to_string())),
        // 127: the dynamic loader could not find libwebkit2gtk & co.
        Some(127) | None => Err(Failure::Unavailable(stderr.trim().to_string())),
        _ if stderr.contains("error while loading shared libraries") || stderr.contains("version `GLIBC") || stderr.contains("Cannot open window") => {
            Err(Failure::Unavailable(stderr.trim().to_string()))
        }
        _ => Err(Failure::Other(stderr.lines().filter(|l| !l.starts_with("Gtk-")).last().unwrap_or("webview login failed").to_string())),
    }
}

/// Signs in with the configured method. The session is only returned after the instance has
/// confirmed it: the start page must load without redirect to the login and carry a token.
pub fn login(cfg: &Config, opts: &LoginOptions) -> Result<Session, String> {
    let mut session = login_unverified(cfg, opts)?;
    session.token = crate::snow::fetch_token(cfg, &session).ok_or("Login not completed: ServiceNow did not accept the session")?;
    Ok(session)
}

fn login_unverified(cfg: &Config, opts: &LoginOptions) -> Result<Session, String> {
    if cfg.login == "firefox" {
        return crate::browser::login(cfg, opts);
    }
    match webview_login(cfg, opts) {
        Ok(s) => Ok(s),
        Err(Failure::Cancelled) => Err("Login window closed".into()),
        Err(Failure::Other(e)) => Err(e),
        Err(Failure::Unavailable(e)) if cfg.login == "auto" => {
            eprintln!("Webview not available ({e}); using Firefox");
            crate::browser::login(cfg, opts)
        }
        Err(Failure::Unavailable(e)) => Err(format!("Webview not available: {e}")),
    }
}
