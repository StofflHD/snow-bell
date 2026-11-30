//! Tray icon: a bell with a red dot when something is unread.
//! Linux: StatusNotifierItem (ksni). Windows: notification area icon (tray-icon).
//! macOS: menu bar icon (tray-icon), which must live on the main thread.

#[cfg(target_os = "linux")]
#[path = "tray/linux.rs"]
mod imp;
#[cfg(windows)]
#[path = "tray/windows.rs"]
mod imp;
#[cfg(target_os = "macos")]
#[path = "tray/macos.rs"]
mod imp;

use std::sync::mpsc::Sender;

pub use imp::Handle;

/// Shows the tray icon and runs `body` with it (None: no tray available).
#[cfg(not(target_os = "macos"))]
pub fn with_tray(tx: Sender<Cmd>, body: impl FnOnce(Option<Handle>) -> Result<(), String> + Send + 'static) -> Result<(), String> {
    let tray = match imp::show(tx) {
        Ok(h) => Some(h),
        Err(e) => {
            eprintln!("No tray icon ({e}); running with notifications only");
            None
        }
    };
    body(tray)
}

/// macOS: runs the menu bar icon on the main thread and `body` in a second thread; the process
/// exits when `body` returns.
#[cfg(target_os = "macos")]
pub fn with_tray(tx: Sender<Cmd>, body: impl FnOnce(Option<Handle>) -> Result<(), String> + Send + 'static) -> Result<(), String> {
    imp::run_main(tx, body)
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Cmd {
    Open,
    CheckNow,
    MarkSeen,
    Settings,
    /// Internal: the settings window was closed.
    Reload,
    Relogin,
    Update,
    Quit,
}

/// Menu entries, shared by both implementations (None = separator).
const MENU: [Option<(&str, Cmd)>; 8] = [
    Some(("Open ServiceNow", Cmd::Open)),
    Some(("Check now", Cmd::CheckNow)),
    Some(("Mark all as seen", Cmd::MarkSeen)),
    None,
    Some(("Settings...", Cmd::Settings)),
    Some(("Sign in again", Cmd::Relogin)),
    Some(("Check for updates", Cmd::Update)),
    Some(("Quit", Cmd::Quit)),
];

#[derive(Clone, Default)]
pub struct State {
    pub unread: usize,
    pub sidebar: usize,
    pub status: String,
}

impl State {
    fn title(&self) -> String {
        match self.unread {
            0 => "ServiceNow: no unread notifications".to_string(),
            1 => "ServiceNow: 1 unread notification".to_string(),
            n => format!("ServiceNow: {n} unread notifications"),
        }
    }

    fn description(&self) -> String {
        match self.sidebar {
            0 => self.status.clone(),
            n => format!("Sidebar: {n} unread discussion(s)\n{}", self.status),
        }
    }

    fn badge(&self) -> bool {
        self.unread + self.sidebar > 0
    }
}
