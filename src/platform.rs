//! Platform specific bits: opening URLs, desktop notifications, autostart, local time.

use std::process::{Command, Stdio};

pub fn set_autostart(on: bool) -> Result<(), String> {
    autostart_impl(on, None)
}

/// Points the (enabled) autostart at `exe`, after an update gave the program a new name.
pub fn set_autostart_exe(exe: &str) -> Result<(), String> {
    autostart_impl(true, Some(exe.to_string()))
}

/// Path of the program to start: the AppImage itself when running inside one.
pub fn self_exe() -> Option<String> {
    std::env::var("APPIMAGE").ok().or_else(|| std::env::current_exe().ok().map(|p| p.display().to_string()))
}

/// Opens `url` in the default browser.
pub fn open_url(url: &str) {
    #[cfg(windows)]
    let mut cmd = {
        let mut c = Command::new("rundll32");
        c.arg("url.dll,FileProtocolHandler");
        c
    };
    #[cfg(target_os = "macos")]
    let mut cmd = Command::new("open");
    #[cfg(all(unix, not(target_os = "macos")))]
    let mut cmd = Command::new("xdg-open");
    cmd.arg(url).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    for var in ["LD_LIBRARY_PATH", "LD_PRELOAD"] {
        cmd.env_remove(var);
    }
    let _ = cmd.spawn();
}

/// Local time as HH:MM.
#[cfg(not(windows))]
pub fn now_hm() -> String {
    Command::new("date").arg("+%H:%M").output().ok().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default()
}

#[cfg(windows)]
pub fn now_hm() -> String {
    let mut t: windows_sys::Win32::Foundation::SYSTEMTIME = unsafe { std::mem::zeroed() };
    unsafe { windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut t) };
    format!("{:02}:{:02}", t.wHour, t.wMinute)
}

/// Desktop notification; clicking it opens `url` in the default browser.
#[cfg(all(unix, not(target_os = "macos")))]
pub fn desktop_notice(title: &str, body: &str, url: Option<String>) {
    let mut n = notify_rust::Notification::new();
    n.appname("ServiceNow Bell").summary(title).body(body).icon("preferences-system-notifications");
    if url.is_some() {
        n.action("default", "Open").action("open", "Open");
    }
    match n.show() {
        Ok(handle) => {
            if let Some(url) = url {
                std::thread::spawn(move || {
                    handle.wait_for_action(|a| {
                        if a == "default" || a == "open" {
                            open_url(&url);
                        }
                    })
                });
            }
        }
        Err(e) => eprintln!("Notification failed: {e}"),
    }
}

/// macOS: Notification Center. The notification is shown on behalf of the app's bundle id.
#[cfg(target_os = "macos")]
pub fn desktop_notice(title: &str, body: &str, url: Option<String>) {
    use std::sync::Once;
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let _ = mac_notification_sys::set_application(BUNDLE_ID);
    });
    let (title, body) = (title.to_string(), body.to_string());
    // Waiting for the click blocks, so every notification gets its own thread.
    std::thread::spawn(move || {
        let mut n = mac_notification_sys::Notification::new();
        n.title(&title).message(&body).wait_for_click(url.is_some());
        match n.send() {
            Ok(mac_notification_sys::NotificationResponse::Click) => {
                if let Some(url) = url {
                    open_url(&url);
                }
            }
            Ok(_) => {}
            Err(e) => eprintln!("Notification failed: {e}"),
        }
    });
}

#[cfg(target_os = "macos")]
const BUNDLE_ID: &str = "io.github.stofflhd.snowbell";

#[cfg(windows)]
const APP_ID: &str = "StofflHD.SnowBell";

/// Registers the app id, so that toasts show "ServiceNow Bell" and the bell icon.
#[cfg(windows)]
fn register_app_id() {
    use std::sync::Once;
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let icon = crate::config::state_dir().join("snow-bell.ico");
        let _ = std::fs::create_dir_all(crate::config::state_dir());
        let _ = std::fs::write(&icon, include_bytes!(concat!(env!("OUT_DIR"), "/snow-bell.ico")));
        let hkcu = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER);
        if let Ok((key, _)) = hkcu.create_subkey(format!(r"Software\Classes\AppUserModelId\{APP_ID}")) {
            let _ = key.set_value("DisplayName", &"ServiceNow Bell");
            let _ = key.set_value("IconUri", &icon.display().to_string());
        }
    });
}

#[cfg(windows)]
pub fn desktop_notice(title: &str, body: &str, url: Option<String>) {
    use tauri_winrt_notification::Toast;
    register_app_id();
    let mut toast = Toast::new(APP_ID).title(title).text1(body);
    if let Some(url) = url {
        toast = toast.on_activated(move |_| {
            open_url(&url);
            Ok(())
        });
    }
    if let Err(e) = toast.show() {
        eprintln!("Notification failed: {e}");
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
const AUTOSTART_FILE: &str = "autostart/snow-bell.desktop";

#[cfg(all(unix, not(target_os = "macos")))]
pub fn autostart_enabled() -> bool {
    dirs::config_dir().is_some_and(|d| d.join(AUTOSTART_FILE).exists())
}

#[cfg(all(unix, not(target_os = "macos")))]
fn autostart_impl(on: bool, exe: Option<String>) -> Result<(), String> {
    let path = dirs::config_dir().ok_or("no config dir")?.join(AUTOSTART_FILE);
    if !on {
        return match std::fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
            _ => Ok(()),
        };
    }
    let exe = exe.or_else(self_exe).ok_or("cannot determine executable")?;
    let entry = format!(
        "[Desktop Entry]\nType=Application\nName=ServiceNow Bell\nComment=Desktop notifications for the ServiceNow notification bell\nExec=\"{exe}\"\nIcon=snow-bell\nTerminal=false\nX-GNOME-Autostart-enabled=true\n"
    );
    std::fs::create_dir_all(path.parent().unwrap()).map_err(|e| e.to_string())?;
    std::fs::write(&path, entry).map_err(|e| e.to_string())
}

/// macOS: a LaunchAgent in ~/Library/LaunchAgents.
#[cfg(target_os = "macos")]
fn launch_agent() -> Option<std::path::PathBuf> {
    dirs::home_dir().map(|h| h.join("Library/LaunchAgents").join(format!("{BUNDLE_ID}.plist")))
}

#[cfg(target_os = "macos")]
pub fn autostart_enabled() -> bool {
    launch_agent().is_some_and(|p| p.exists())
}

#[cfg(target_os = "macos")]
fn autostart_impl(on: bool, exe: Option<String>) -> Result<(), String> {
    let path = launch_agent().ok_or("no home directory")?;
    if !on {
        return match std::fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
            _ => Ok(()),
        };
    }
    let exe = exe.or_else(self_exe).ok_or("cannot determine executable")?;
    let esc = exe.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let plist = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>{BUNDLE_ID}</string>
    <key>ProgramArguments</key>
    <array>
        <string>{esc}</string>
    </array>
    <key>RunAtLoad</key>
    <true/>
    <key>ProcessType</key>
    <string>Interactive</string>
</dict>
</plist>
"#
    );
    std::fs::create_dir_all(path.parent().unwrap()).map_err(|e| e.to_string())?;
    std::fs::write(&path, plist).map_err(|e| e.to_string())
}

#[cfg(windows)]
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

#[cfg(windows)]
pub fn autostart_enabled() -> bool {
    let hkcu = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER);
    hkcu.open_subkey(RUN_KEY).and_then(|k| k.get_value::<String, _>("SnowBell")).is_ok()
}

#[cfg(windows)]
fn autostart_impl(on: bool, exe: Option<String>) -> Result<(), String> {
    let hkcu = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER);
    let (key, _) = hkcu.create_subkey(RUN_KEY).map_err(|e| e.to_string())?;
    if on {
        let exe = exe.or_else(self_exe).ok_or("cannot determine executable")?;
        key.set_value("SnowBell", &format!("\"{exe}\"")).map_err(|e| e.to_string())
    } else {
        match key.delete_value("SnowBell") {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
            _ => Ok(()),
        }
    }
}

/// The exe is a GUI program (no console window). When started from a terminal, write the
/// output of the command line commands there.
#[cfg(windows)]
pub fn attach_console() {
    use windows_sys::Win32::System::Console::{AttachConsole, ATTACH_PARENT_PROCESS};
    unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
}
