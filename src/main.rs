//! snow-bell: desktop notifications for the ServiceNow notification bell.
//! © StofflHD and Claude

// Windows: a GUI program without console window (see platform::attach_console).
#![cfg_attr(windows, windows_subsystem = "windows")]

mod browser;
mod config;
mod icon;
mod platform;
mod settings;
mod snow;
mod tray;
mod update;
mod webview;

use std::collections::HashMap;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::Duration;

use config::{Config, Seen, Session};
use platform::{desktop_notice, now_hm, open_url};
use snow::{ApiError, Client, Notice};
use tray::Cmd;

const USAGE: &str = "snow-bell - desktop notifications for the ServiceNow notification bell

Usage:
  snow-bell              run in the background (tray icon + desktop notifications)
  snow-bell settings     open the settings window
  snow-bell login        sign in (opens the Office 365 / SSO login window)
  snow-bell check        fetch once and list the notifications
  snow-bell raw          print the raw records (to adapt table/query in the config)
  snow-bell discover     record the API calls of the ServiceNow page while you click the bell
                         (writes snow-bell-discover.json in the current directory)
  snow-bell logout       delete the stored session
  snow-bell update       install the newest release from GitHub
  snow-bell autostart on|off
                         start automatically after login to the desktop

Config: ~/.config/snow-bell/config.toml, on Windows %APPDATA%\\snow-bell\\config.toml\n(edit it with `snow-bell settings`)";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cmd = args.first().map(String::as_str).unwrap_or("run");
    #[cfg(windows)]
    platform::attach_console();
    if matches!(cmd, "-h" | "--help" | "help") {
        println!("{USAGE}");
        return;
    }
    if cmd == "--version" {
        println!("snow-bell {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    if cmd == "logout" {
        Session::delete();
        println!("Session deleted.");
        return;
    }
    if cmd == "update" {
        return exit_on_err(update_cli());
    }
    if cmd == "autostart" {
        return exit_on_err(autostart(args.get(1).map(String::as_str) == Some("on")));
    }
    if cmd == "settings" {
        return exit_on_err(settings::show());
    }
    if cmd == "run" {
        return exit_on_err(start());
    }
    let cfg = match Config::load() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("{e}");
            desktop_notice("snow-bell", &e, None);
            std::process::exit(2);
        }
    };
    let result = match cmd {
        "login" => interactive_login(&cfg).map(|_| println!("Signed in.")),
        "check" => check(&cfg, false),
        "raw" => check(&cfg, true),
        "discover" => discover(&cfg),
        _ => Err(format!("Unknown command '{cmd}'.\n\n{USAGE}")),
    };
    exit_on_err(result);
}

fn exit_on_err(r: Result<(), String>) {
    if let Err(e) = r {
        eprintln!("Error: {e}");
        std::process::exit(1);
    }
}

fn interactive_login(cfg: &Config) -> Result<Session, String> {
    let s = webview::login(cfg, &browser::LoginOptions { headless: false, timeout: Duration::from_secs(300) })?;
    s.save()?;
    Ok(s)
}

/// Silent login with the stored Microsoft cookies first, interactive login if that fails.
fn login(cfg: &Config, allow_silent: bool) -> Result<Session, String> {
    if allow_silent {
        match webview::login(cfg, &browser::LoginOptions { headless: true, timeout: Duration::from_secs(45) }) {
            Ok(s) => {
                s.save()?;
                return Ok(s);
            }
            Err(e) => eprintln!("Silent login failed ({e}), opening the login window"),
        }
    }
    desktop_notice("ServiceNow Bell", "Please sign in to ServiceNow in the login window.", None);
    interactive_login(cfg)
}

fn session_or_login(cfg: &Config) -> Result<Session, String> {
    match Session::load() {
        Some(s) => Ok(s),
        None => login(cfg, false),
    }
}

/// Fetches once, logging in again if the session expired.
fn fetch(cfg: &Config, client: &mut Client) -> Result<Vec<serde_json::Value>, ApiError> {
    let (records, changed) = match client.fetch(cfg) {
        Err(ApiError::Unauthorized) => {
            eprintln!("Session expired, signing in again");
            client.session = login(cfg, true).map_err(ApiError::Other)?;
            client.fetch(cfg)?
        }
        other => other?,
    };
    if changed {
        let _ = client.session.save();
    }
    Ok(records)
}

fn check(cfg: &Config, raw: bool) -> Result<(), String> {
    let mut client = Client::new(session_or_login(cfg)?);
    let records = fetch(cfg, &mut client).map_err(|e| e.to_string())?;
    if raw {
        println!("{}", serde_json::to_string_pretty(&records).unwrap_or_default());
        return Ok(());
    }
    println!("{} record(s) in {}:", records.len(), cfg.table);
    for r in &records {
        let n = snow::interpret(r, &cfg.instance);
        let mark = match n.unread {
            Some(true) => "*",
            Some(false) => " ",
            None => "?",
        };
        println!("{mark} {}{}\n    {}", n.title, if n.body.is_empty() { String::new() } else { format!(" - {}", n.body) }, n.url);
    }
    if cfg.sidebar {
        match client.sidebar_unread(cfg) {
            Ok(n) => println!("\nSidebar: {n} unread discussion(s)"),
            Err(e) => println!("\nSidebar: {e}"),
        }
        if let Ok(chats) = client.recent_chats(cfg) {
            println!("Recently active discussions (not necessarily yours):");
            for c in chats.iter().take(5) {
                println!("  {} [{}] {}: {}", c.title, c.document, c.author, c.message);
            }
        }
    }
    Ok(())
}

fn discover(cfg: &Config) -> Result<(), String> {
    let entries = browser::discover(cfg, false, || {
        println!("Firefox opens ServiceNow. Sign in if asked, wait until the page has loaded,");
        println!("then click the notification bell (and open one notification if you like).");
        println!("Press Enter here when done.");
        let mut line = String::new();
        let _ = std::io::stdin().read_line(&mut line);
    })?;
    let path = std::path::Path::new("snow-bell-discover.json");
    std::fs::write(path, serde_json::to_string_pretty(&entries).unwrap_or_default()).map_err(|e| e.to_string())?;
    let is_notif = |e: &serde_json::Value| e.to_string().to_ascii_lowercase().contains("notif");
    println!("\n{} request(s) recorded, saved to {}", entries.len(), path.display());
    println!("Requests mentioning notifications:");
    for e in entries.iter().filter(|e| is_notif(e)) {
        let url = e["url"].as_str().unwrap_or("");
        println!("  {} {} {} -> {}", e["kind"].as_str().unwrap_or(""), e["method"].as_str().unwrap_or(""), url.split('?').next().unwrap_or(url), e["status"]);
    }
    Ok(())
}

/// `snow-bell` without command. Closing the settings window never ends the program: it keeps
/// running in the tray. Started while another instance runs, it opens the settings window for it
/// (that instance notices the changed config file).
fn start() -> Result<(), String> {
    std::fs::create_dir_all(config::state_dir()).map_err(|e| e.to_string())?;
    let lock = std::fs::File::create(config::state_dir().join("lock")).map_err(|e| e.to_string())?;
    // Started by the updater: the old version releases the lock in a moment.
    let after_update = std::env::var_os(update::AFTER_UPDATE_ENV).is_some();
    std::env::remove_var(update::AFTER_UPDATE_ENV);
    let deadline = std::time::Instant::now() + Duration::from_secs(if after_update { 30 } else { 0 });
    while lock.try_lock().is_err() {
        if std::time::Instant::now() >= deadline {
            return if after_update { Err("the previous version is still running".into()) } else { settings::show() };
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    update::cleanup();
    // First start: open the settings first. macOS: in a child process, because a process can
    // run only one GUI event loop there (the tray needs its own afterwards).
    if Config::load().is_err() {
        #[cfg(target_os = "macos")]
        let r = match std::env::current_exe() {
            Ok(exe) => Command::new(exe).arg("settings").status().map(|_| ()).map_err(|e| e.to_string()),
            Err(e) => Err(e.to_string()),
        };
        #[cfg(not(target_os = "macos"))]
        let r = settings::show();
        if let Err(e) = r {
            eprintln!("Cannot open the settings window: {e}");
        }
    }
    let r = run(Config::load().ok());
    drop(lock);
    r
}

fn config_mtime() -> Option<std::time::SystemTime> {
    std::fs::metadata(Config::path()).and_then(|m| m.modified()).ok()
}

/// Waits up to `timeout` for a tray command. A change of the config file (saved by a settings
/// window of another process) counts as Reload. None: timeout.
fn wait_cmd(rx: &mpsc::Receiver<Cmd>, timeout: Duration, mtime: &mut Option<std::time::SystemTime>) -> Option<Cmd> {
    let deadline = std::time::Instant::now() + timeout;
    loop {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        if left.is_zero() {
            return None;
        }
        match rx.recv_timeout(left.min(Duration::from_secs(2))) {
            Ok(c) => {
                if c == Cmd::Reload {
                    *mtime = config_mtime();
                }
                return Some(c);
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => return Some(Cmd::Quit),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                let now = config_mtime();
                if now != *mtime {
                    *mtime = now;
                    return Some(Cmd::Reload);
                }
            }
        }
    }
}

fn run(cfg: Option<Config>) -> Result<(), String> {
    let (tx, rx) = mpsc::channel();
    // macOS: the tray needs the main thread, the polling loop then runs in a second thread.
    tray::with_tray(tx.clone(), move |tray| run_loop(cfg, tray, tx, rx))
}

fn run_loop(cfg: Option<Config>, tray: Option<tray::Handle>, tx: mpsc::Sender<Cmd>, rx: mpsc::Receiver<Cmd>) -> Result<(), String> {
    let set_tray = |unread: usize, sidebar: usize, status: String| {
        if let Some(t) = &tray {
            t.set(tray::State { unread, sidebar, status });
        }
    };

    let settings_open = Arc::new(AtomicBool::new(false));
    let mut mtime = config_mtime();

    // Not configured (settings window closed without saving): wait in the tray.
    let mut cfg = cfg;
    let mut cfg = loop {
        if let Some(c) = cfg.take() {
            break c;
        }
        if tray.is_none() {
            let msg = "Not configured - run `snow-bell settings`.";
            desktop_notice("ServiceNow Bell", msg, None);
            return Err(msg.into());
        }
        set_tray(0, 0, "Not configured - open Settings...".into());
        match wait_cmd(&rx, Duration::from_secs(3600), &mut mtime) {
            Some(Cmd::Settings | Cmd::Open | Cmd::Relogin) => open_settings(&settings_open, &tx),
            Some(Cmd::Update) => {
                if let Some(exe) = manual_update() {
                    restart_into(&exe);
                    if let Some(t) = tray {
                        t.close();
                    }
                    return Ok(());
                }
            }
            Some(Cmd::Reload) => cfg = Config::load().ok(),
            Some(Cmd::Quit) => {
                if let Some(t) = tray {
                    t.close();
                }
                return Ok(());
            }
            _ => {}
        }
    };

    let mut client = Client::new(session_or_login(&cfg)?);
    let mut first_run = Seen::load().is_none();
    let mut seen = Seen::load().unwrap_or_default();
    // Notices reported in this run that the user has not acknowledged (used without a read flag).
    let mut pending: Vec<String> = Vec::new();
    let mut last_error = String::new();
    let mut sidebar = SidebarState::default();
    // First update check a minute after the start, then once a day.
    let mut next_update_check = std::time::Instant::now() + Duration::from_secs(60);
    let mut announced = String::new();

    loop {
        if std::time::Instant::now() >= next_update_check {
            next_update_check = std::time::Instant::now() + Duration::from_secs(24 * 3600);
            if let Some(exe) = auto_update(&cfg, &mut announced) {
                restart_into(&exe);
                break;
            }
        }
        match fetch(&cfg, &mut client) {
            Ok(records) => {
                last_error.clear();
                let notices: Vec<Notice> = records.iter().map(|r| snow::interpret(r, &cfg.instance)).filter(|n| !n.id.is_empty()).collect();
                let fresh: Vec<&Notice> = notices.iter().filter(|n| !seen.contains(&n.id) && n.unread != Some(false)).collect();
                if first_run {
                    let unread = notices.iter().filter(|n| n.unread == Some(true)).count();
                    if unread > 0 {
                        desktop_notice("ServiceNow", &format!("{unread} unread notification(s)"), Some(format!("{}/now/nav/ui/home", cfg.instance)));
                    }
                } else if fresh.len() > 5 {
                    desktop_notice("ServiceNow", &format!("{} new notifications", fresh.len()), Some(format!("{}/now/nav/ui/home", cfg.instance)));
                } else {
                    for n in &fresh {
                        desktop_notice(&n.title, &n.body, Some(n.url.clone()));
                    }
                }
                for n in &fresh {
                    if !first_run {
                        pending.push(n.id.clone());
                    }
                }
                for n in &notices {
                    seen.add(&n.id);
                }
                seen.save();
                first_run = false;

                let has_flag = notices.iter().any(|n| n.unread.is_some());
                let unread = if has_flag { notices.iter().filter(|n| n.unread == Some(true)).count() } else { pending.len() };
                let sidebar_unread = if cfg.sidebar { check_sidebar(&cfg, &mut client, &mut sidebar) } else { 0 };
                set_tray(unread, sidebar_unread as usize, format!("Last check: {}", now_hm()));
            }
            Err(e) => {
                let msg = e.to_string();
                eprintln!("{msg}");
                if msg != last_error {
                    if let ApiError::Forbidden(_) = e {
                        desktop_notice("ServiceNow Bell", &format!("Cannot read table {}: {msg}. Adjust table/query in the config.", cfg.table), None);
                    }
                    last_error = msg.clone();
                }
                set_tray(0, 0, format!("Error: {msg}"));
            }
        }

        // Wait for the next poll or a tray command.
        match wait_cmd(&rx, Duration::from_secs(cfg.interval_secs), &mut mtime) {
            Some(Cmd::Open) => {
                open_url(&format!("{}/now/nav/ui/home", cfg.instance));
                pending.clear();
            }
            Some(Cmd::MarkSeen) => pending.clear(),
            Some(Cmd::CheckNow) | None => {}
            Some(Cmd::Relogin) => match login(&cfg, false) {
                Ok(s) => client.session = s,
                Err(e) => eprintln!("Login failed: {e}"),
            },
            Some(Cmd::Settings) => open_settings(&settings_open, &tx),
            Some(Cmd::Update) => {
                if let Some(exe) = manual_update() {
                    restart_into(&exe);
                    break;
                }
            }
            Some(Cmd::Reload) => match Config::load() {
                Ok(new) => {
                    eprintln!("Config reloaded");
                    let host_changed = new.host() != cfg.host();
                    cfg = new;
                    if host_changed {
                        seen = Seen::default();
                        sidebar = SidebarState::default();
                        first_run = true;
                        match login(&cfg, false) {
                            Ok(s) => client.session = s,
                            Err(e) => eprintln!("Login failed: {e}"),
                        }
                    } else if let Some(s) = Session::load() {
                        // The settings window may have signed in again.
                        client.session = s;
                    }
                }
                Err(e) => eprintln!("Config not reloaded: {e}"),
            },
            Some(Cmd::Quit) => break,
        }
    }
    if let Some(t) = tray {
        t.close();
    }
    Ok(())
}

#[derive(Default)]
struct SidebarState {
    /// Unread count of the previous check (None before the first one).
    prev: Option<u32>,
    /// sys_id -> "updated" marker of recently active discussions.
    snapshot: HashMap<String, String>,
    last_error: String,
}

/// Checks the Sidebar badge; notifies when it grows. Returns the unread count.
fn check_sidebar(cfg: &Config, client: &mut Client, st: &mut SidebarState) -> u32 {
    let count = match client.sidebar_unread(cfg) {
        Ok(n) => n,
        Err(e) => {
            let msg = e.to_string();
            if msg != st.last_error {
                eprintln!("Sidebar: {msg}");
                st.last_error = msg;
            }
            return st.prev.unwrap_or(0);
        }
    };
    st.last_error.clear();
    let chats = client.recent_chats(cfg).map_err(|e| eprintln!("Sidebar discussions: {e}")).ok();
    if client.take_dirty() {
        let _ = client.session.save();
    }
    let home = format!("{}/now/nav/ui/home", cfg.instance);
    match st.prev {
        None if count > 0 => desktop_notice("ServiceNow Sidebar", &format!("{count} unread discussion(s)"), Some(home)),
        Some(prev) if count > prev => {
            // Discussions that got a message from someone else since the last check. Membership
            // is not readable, so this is only used when it matches the increase of the badge.
            let changed: Vec<&snow::Chat> = chats
                .iter()
                .flatten()
                .filter(|c| !st.snapshot.is_empty() && st.snapshot.get(&c.id) != Some(&c.updated))
                .collect();
            let added = (count - prev) as usize;
            if !changed.is_empty() && changed.len() <= added {
                for c in changed {
                    let title = match (c.title.is_empty(), c.document.is_empty()) {
                        (false, false) => format!("Sidebar: {} ({})", c.title, c.document),
                        (false, true) => format!("Sidebar: {}", c.title),
                        _ => format!("Sidebar: {}", c.document),
                    };
                    let body = if c.author.is_empty() { c.message.clone() } else { format!("{}: {}", c.author, c.message) };
                    desktop_notice(&title, &body, Some(c.url.clone()));
                }
            } else {
                desktop_notice("ServiceNow Sidebar", &format!("{count} unread discussion(s)"), Some(home));
            }
        }
        _ => {}
    }
    st.prev = Some(count);
    if let Some(chats) = chats {
        st.snapshot = chats.into_iter().map(|c| (c.id, c.updated)).collect();
    }
    count
}

/// Starts the settings window as a separate process; reloads the config when it closes.
fn open_settings(open: &Arc<AtomicBool>, tx: &mpsc::Sender<Cmd>) {
    if open.swap(true, Ordering::SeqCst) {
        return;
    }
    let Some(exe) = platform::self_exe() else { return open.store(false, Ordering::SeqCst) };
    match Command::new(exe).arg("settings").stdin(Stdio::null()).spawn() {
        Ok(mut child) => {
            let (open, tx) = (open.clone(), tx.clone());
            std::thread::spawn(move || {
                let _ = child.wait();
                open.store(false, Ordering::SeqCst);
                let _ = tx.send(Cmd::Reload);
            });
        }
        Err(e) => {
            open.store(false, Ordering::SeqCst);
            eprintln!("Cannot open the settings: {e}");
        }
    }
}

/// Daily check. Installs the new version when allowed (returns the program to start), otherwise
/// announces it once.
fn auto_update(cfg: &Config, announced: &mut String) -> Option<std::path::PathBuf> {
    let rel = match update::check() {
        Ok(Some(r)) => r,
        Ok(None) => return None,
        Err(e) => {
            eprintln!("Update check failed: {e}");
            return None;
        }
    };
    if cfg.auto_update {
        if let Some(target) = update::installed_target() {
            match update::install(&rel, &target) {
                Ok(exe) => {
                    desktop_notice("ServiceNow Bell", &format!("Updated to version {}.", rel.version), Some(rel.page.clone()));
                    return Some(exe);
                }
                Err(e) => eprintln!("Update to {} failed: {e}", rel.version),
            }
        }
    }
    if *announced != rel.version {
        *announced = rel.version.clone();
        desktop_notice("ServiceNow Bell", &format!("Version {} is available. Use \"Check for updates\" in the menu.", rel.version), Some(rel.page.clone()));
    }
    None
}

/// "Check for updates" in the tray menu: installs a newer version right away.
fn manual_update() -> Option<std::path::PathBuf> {
    let notice = |m: &str, url: Option<String>| desktop_notice("ServiceNow Bell", m, url);
    let rel = match update::check() {
        Ok(Some(r)) => r,
        Ok(None) => {
            notice(&format!("Version {} is up to date.", env!("CARGO_PKG_VERSION")), None);
            return None;
        }
        Err(e) => {
            notice(&format!("Update check failed: {e}"), None);
            return None;
        }
    };
    let Some(target) = update::installed_target() else {
        notice(&format!("Version {} is available, but this copy was not installed from a release package.", rel.version), Some(rel.page));
        return None;
    };
    match update::install(&rel, &target) {
        Ok(exe) => {
            notice(&format!("Updated to version {}.", rel.version), Some(rel.page));
            Some(exe)
        }
        Err(e) => {
            notice(&format!("Update to {} failed: {e}", rel.version), Some(rel.page));
            None
        }
    }
}

fn restart_into(exe: &std::path::Path) {
    if let Err(e) = update::restart(exe) {
        eprintln!("Cannot start the new version: {e}");
    }
}

fn update_cli() -> Result<(), String> {
    let Some(rel) = update::check()? else {
        println!("Version {} is up to date.", env!("CARGO_PKG_VERSION"));
        return Ok(());
    };
    let target = update::installed_target().ok_or_else(|| format!("Version {} is available ({}), but this copy was not installed from a release package.", rel.version, rel.page))?;
    println!("Installing version {} ...", rel.version);
    let exe = update::install(&rel, &target)?;
    println!("Updated to version {}: {}\nRestart SnowBell if it is running.", rel.version, exe.display());
    Ok(())
}

fn autostart(on: bool) -> Result<(), String> {
    platform::set_autostart(on)?;
    println!("Autostart {}.", if on { "enabled" } else { "disabled" });
    Ok(())
}
