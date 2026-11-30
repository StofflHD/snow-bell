//! Tray icon: a bell with a red dot when something is unread.
//! Linux: StatusNotifierItem (ksni). Windows: notification area icon (tray-icon).

#[cfg(target_os = "linux")]
#[path = "tray/linux.rs"]
mod imp;
#[cfg(windows)]
#[path = "tray/windows.rs"]
mod imp;

pub use imp::show;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Cmd {
    Open,
    CheckNow,
    MarkSeen,
    Settings,
    /// Internal: the settings window was closed.
    Reload,
    Relogin,
    Quit,
}

/// Menu entries, shared by both implementations (None = separator).
const MENU: [Option<(&str, Cmd)>; 7] = [
    Some(("Open ServiceNow", Cmd::Open)),
    Some(("Check now", Cmd::CheckNow)),
    Some(("Mark all as seen", Cmd::MarkSeen)),
    None,
    Some(("Settings...", Cmd::Settings)),
    Some(("Sign in again", Cmd::Relogin)),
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
