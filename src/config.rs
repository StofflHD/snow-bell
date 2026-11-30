//! Configuration (~/.config/snow-bell/config.toml) and the on-disk state files.

use std::fs;
use std::io::Write;
#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

pub const DEFAULT_QUERY: &str =
    "recipient=javascript:gs.getUserID()^status=new^ORDERBYDESCsys_created_on";

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default)]
pub struct Config {
    pub instance: String,
    pub interval_secs: u64,
    pub table: String,
    pub query: String,
    pub limit: u32,
    pub firefox: String,
    /// Login method: "auto" (webview, Firefox if WebKitGTK is missing), "webview" or "firefox".
    pub login: String,
    /// Also notify about unread Sidebar discussions.
    pub sidebar: bool,
    /// Install new releases from GitHub automatically (checked once a day).
    pub auto_update: bool,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            instance: String::new(),
            interval_secs: 60,
            table: "ui_notification_inbox".into(),
            query: DEFAULT_QUERY.into(),
            limit: 30,
            firefox: "firefox".into(),
            login: "auto".into(),
            sidebar: true,
            auto_update: true,
        }
    }
}

impl Config {
    pub fn path() -> PathBuf {
        config_dir().join("config.toml")
    }

    /// The configuration file as it is (defaults when it does not exist), not validated.
    pub fn load_raw() -> Result<Config, String> {
        let path = Self::path();
        match fs::read_to_string(&path) {
            Ok(text) => toml::from_str(&text).map_err(|e| format!("{}: {e}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }

    /// Loads and validates the configuration.
    pub fn load() -> Result<Config, String> {
        if !Self::path().exists() {
            return Err("Not configured yet - open the settings (snow-bell settings).".into());
        }
        Self::load_raw()?.validated()
    }

    /// Normalises the values; fails when the instance URL is missing.
    pub fn validated(mut self) -> Result<Config, String> {
        self.instance = self.instance.trim().trim_end_matches('/').to_string();
        if self.instance.is_empty() || self.instance.contains("YOURCOMPANY") {
            return Err("Set the URL of your ServiceNow instance.".into());
        }
        if !self.instance.starts_with("https://") {
            self.instance = format!("https://{}", self.instance.trim_start_matches("http://"));
        }
        if self.host().is_empty() || self.host().contains(' ') {
            return Err(format!("Invalid instance URL: {}", self.instance));
        }
        self.interval_secs = self.interval_secs.max(15);
        self.limit = self.limit.clamp(1, 200);
        self.login = self.login.trim().to_ascii_lowercase();
        if !matches!(self.login.as_str(), "auto" | "webview" | "firefox") {
            return Err(format!("Unknown login method '{}' (auto, webview or firefox).", self.login));
        }
        for (name, v) in [("table", &mut self.table), ("query", &mut self.query), ("firefox", &mut self.firefox)] {
            *v = v.trim().to_string();
            if v.is_empty() && name != "query" {
                return Err(format!("The {name} setting must not be empty."));
            }
        }
        Ok(self)
    }

    /// Writes the configuration as commented TOML.
    pub fn save(&self) -> Result<(), String> {
        fs::create_dir_all(config_dir()).map_err(|e| e.to_string())?;
        self.save_to(&Self::path())
    }

    fn save_to(&self, path: &std::path::Path) -> Result<(), String> {
        let q = |s: &str| toml::Value::String(s.to_string()).to_string();
        let text = format!(
            "# snow-bell configuration (also editable with `snow-bell settings`)\n\n\
             # Base URL of your ServiceNow instance.\ninstance = {}\n\n\
             # Poll interval in seconds (minimum 15).\ninterval_secs = {}\n\n\
             # Table behind the notification bell and the encoded query used to read it.\n\
             # The default is the filter the bell itself subscribes to: your unread entries of the\n\
             # Next Experience routes. `snow-bell raw` shows what the query returns.\n\
             table = {}\nquery = {}\nlimit = {}\n\n\
             # Office 365 / SSO login: \"auto\" (built-in webview, Firefox if WebKitGTK is missing),\n\
             # \"webview\" or \"firefox\".\nlogin = {}\n\n\
             # Firefox executable (used when login = \"firefox\" or as fallback).\nfirefox = {}\n\n\
             # Also notify about unread Sidebar discussions.\nsidebar = {}\n\n\
             # Install new releases automatically (checked once a day; otherwise only notify).\n\
             auto_update = {}\n",
            q(&self.instance),
            self.interval_secs,
            q(&self.table),
            q(&self.query),
            self.limit,
            q(&self.login),
            q(&self.firefox),
            self.sidebar,
            self.auto_update
        );
        fs::write(path, text).map_err(|e| format!("{}: {e}", path.display()))
    }

    pub fn host(&self) -> &str {
        self.instance.split("://").last().unwrap_or("").split('/').next().unwrap_or("")
    }
}

pub fn config_dir() -> PathBuf {
    dirs::config_dir().unwrap_or_else(|| PathBuf::from(".")).join("snow-bell")
}

pub fn state_dir() -> PathBuf {
    dirs::state_dir().or_else(dirs::data_local_dir).unwrap_or_else(|| PathBuf::from(".")).join("snow-bell")
}

/// ServiceNow web session taken over from the browser login.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Session {
    pub cookies: Vec<(String, String)>,
    /// CSRF token (g_ck), sent as X-UserToken.
    pub token: String,
}

impl Session {
    fn path() -> PathBuf {
        state_dir().join("session.json")
    }

    pub fn load() -> Option<Session> {
        serde_json::from_str(&fs::read_to_string(Self::path()).ok()?).ok()
    }

    /// Writes the session with mode 0600 (it is as good as a password while valid).
    pub fn save(&self) -> Result<(), String> {
        write_private(&Self::path(), &serde_json::to_vec(self).map_err(|e| e.to_string())?)
    }

    pub fn delete() {
        let _ = fs::remove_file(Self::path());
    }

    pub fn cookie_header(&self) -> String {
        self.cookies.iter().map(|(n, v)| format!("{n}={v}")).collect::<Vec<_>>().join("; ")
    }

    /// Applies a Set-Cookie header from a response.
    pub fn apply_set_cookie(&mut self, header: &str) -> bool {
        let Some((name, rest)) = header.split_once('=') else { return false };
        let name = name.trim();
        let value = rest.split(';').next().unwrap_or("").trim();
        let expired = header.to_ascii_lowercase().contains("max-age=0");
        let pos = self.cookies.iter().position(|(n, _)| n == name);
        match (pos, expired) {
            (Some(i), true) => {
                self.cookies.remove(i);
            }
            (Some(i), false) if self.cookies[i].1 != value => self.cookies[i].1 = value.to_string(),
            (None, false) => self.cookies.push((name.to_string(), value.to_string())),
            _ => return false,
        }
        true
    }
}

/// IDs of notifications that were already reported (newest last).
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Seen {
    pub ids: Vec<String>,
}

impl Seen {
    fn path() -> PathBuf {
        state_dir().join("seen.json")
    }

    pub fn load() -> Option<Seen> {
        serde_json::from_str(&fs::read_to_string(Self::path()).ok()?).ok()
    }

    pub fn contains(&self, id: &str) -> bool {
        self.ids.iter().any(|i| i == id)
    }

    pub fn add(&mut self, id: &str) {
        if !self.contains(id) {
            self.ids.push(id.to_string());
        }
        let excess = self.ids.len().saturating_sub(2000);
        self.ids.drain(..excess);
    }

    pub fn save(&self) {
        let _ = write_private(&Self::path(), &serde_json::to_vec(self).unwrap_or_default());
    }
}

pub fn write_private(path: &PathBuf, data: &[u8]) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let tmp = path.with_extension("tmp");
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    // Windows: files below %LOCALAPPDATA% are only accessible to the user anyway.
    #[cfg(unix)]
    opts.mode(0o600);
    let mut f = opts.open(&tmp).map_err(|e| e.to_string())?;
    f.write_all(data).map_err(|e| e.to_string())?;
    fs::rename(&tmp, path).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_cookie_updates_jar() {
        let mut s = Session { cookies: vec![("JSESSIONID".into(), "a".into())], token: String::new() };
        assert!(s.apply_set_cookie("JSESSIONID=b; Path=/; HttpOnly"));
        assert!(s.apply_set_cookie("glide_user_route=x; Path=/"));
        assert!(!s.apply_set_cookie("glide_user_route=x; Path=/"));
        assert_eq!(s.cookie_header(), "JSESSIONID=b; glide_user_route=x");
        assert!(s.apply_set_cookie("JSESSIONID=; Max-Age=0"));
        assert_eq!(s.cookie_header(), "glide_user_route=x");
    }

    #[test]
    fn validation() {
        let c = Config { instance: " acme.service-now.com/ ".into(), interval_secs: 3, ..Default::default() }.validated().unwrap();
        assert_eq!(c.instance, "https://acme.service-now.com");
        assert_eq!(c.interval_secs, 15);
        assert!(Config::default().validated().is_err());
        assert!(Config { instance: "x".into(), table: " ".into(), ..Default::default() }.validated().is_err());
    }

    #[test]
    fn saved_toml_round_trips() {
        let c = Config { instance: "https://a.service-now.com".into(), query: "a=\"b\"^c\\d".into(), interval_secs: 90, ..Default::default() };
        let path = std::env::temp_dir().join(format!("snow-bell-test-{}.toml", std::process::id()));
        c.save_to(&path).unwrap();
        let back: Config = toml::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(back, c);
    }
}
