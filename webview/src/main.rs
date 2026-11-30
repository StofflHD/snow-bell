//! snow-bell-webview: Office 365 / SSO login in a webview window (see login.rs).
//! © StofflHD and Claude

// Windows: no console window; stdout still reaches snow-bell through the pipe.
#![cfg_attr(windows, windows_subsystem = "windows")]

mod login;

fn main() {
    login::run(std::env::args().skip(1).collect());
}
