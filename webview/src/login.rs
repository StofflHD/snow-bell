//! Office 365 / SSO login in a webview window (WebKitGTK on Linux, WebView2 on Windows).
//! © StofflHD and Claude
//!
//! A separate program, so that snow-bell does not depend on WebKitGTK (Linux) or on
//! WebView2Loader.dll (Windows; there snow-bell.exe carries it and extracts it, see src/webview.rs).
//!
//! Arguments: <instance-url> <data-dir> [--hidden] [--timeout <secs>]
//!
//! Loads the instance, lets the user sign in and, as soon as the ServiceNow UI exposes its CSRF
//! token (g_ck), prints `{"token": "...", "cookies": [["name", "value"], ...]}` on stdout.
//! In hidden mode the token may be empty (see below); the caller then reads it over HTTP.
//! The data directory keeps the Microsoft cookies, so later logins usually need no interaction.
//!
//! Exit codes: 0 success, 1 error/timeout, 3 window closed by the user, 4 no webview available.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use tao::dpi::LogicalSize;
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tao::window::WindowBuilder;
use wry::{WebContext, WebViewBuilder};

enum UserEvent {
    /// Wake-up from the ticker thread (tao's WaitUntil does not fire while the window is hidden).
    Tick,
    Probe(String),
    /// A page load started (false) or finished (true), with its URL.
    Load(bool, String),
}

fn debug(start: Instant, msg: std::fmt::Arguments) {
    if std::env::var_os("SNOW_BELL_DEBUG").is_some() {
        eprintln!("[{:.1}s] {msg}", start.elapsed().as_secs_f32());
    }
}

fn url_host(url: &str) -> &str {
    url.split("://").nth(1).unwrap_or("").split(['/', '?', '#']).next().unwrap_or("")
}

/// Pages of the login flow on the instance itself (before the session exists).
fn is_login_page(url: &str) -> bool {
    let u = url.to_ascii_lowercase();
    ["login", "logout", "auth_redirect", "saml", "sso", "multisso", "consumer"].iter().any(|k| u.contains(k))
}

/// Prints the session for snow-bell and exits.
fn emit(webview: &wry::WebView, instance: &str, token: &str) -> ! {
    let cookies = webview.cookies_for_url(&format!("{instance}/")).unwrap_or_default();
    let list: Vec<(String, String)> = cookies.iter().map(|c| (c.name().to_string(), c.value().to_string())).collect();
    if list.is_empty() {
        fail(1, "Logged in, but no session cookies found");
    }
    println!("{}", serde_json::json!({ "token": token, "cookies": list }));
    std::process::exit(0);
}

/// Current URL and the CSRF token, if the ServiceNow UI exposes one. Note: the login pages of
/// the instance (auth_redirect.do, login.do) carry a token of the guest session, so the URL
/// must be checked as well.
const PROBE: &str = r#"(() => {
  let t = '';
  try { t = window.g_ck || (window.NOW && (window.NOW.g_ck || (NOW.user && NOW.user.csrfToken))) || ''; } catch (e) {}
  return location.href + '\n' + (t || '');
})()"#;

/// macOS: no Dock icon in hidden mode, and an Edit menu, without which the webview does not
/// react to Cmd+C / Cmd+V (pasting the password).
#[cfg(target_os = "macos")]
fn macos_setup(event_loop: &mut tao::event_loop::EventLoop<UserEvent>, hidden: bool) -> muda::Menu {
    use muda::{Menu, PredefinedMenuItem, Submenu};
    use tao::platform::macos::{ActivationPolicy, EventLoopExtMacOS};
    event_loop.set_activation_policy(if hidden { ActivationPolicy::Prohibited } else { ActivationPolicy::Regular });
    let menu = Menu::new();
    let app = Submenu::with_items("ServiceNow Bell", true, &[&PredefinedMenuItem::quit(None)]);
    let edit = Submenu::with_items(
        "Edit",
        true,
        &[
            &PredefinedMenuItem::undo(None),
            &PredefinedMenuItem::redo(None),
            &PredefinedMenuItem::separator(),
            &PredefinedMenuItem::cut(None),
            &PredefinedMenuItem::copy(None),
            &PredefinedMenuItem::paste(None),
            &PredefinedMenuItem::select_all(None),
        ],
    );
    if let (Ok(app), Ok(edit)) = (app, edit) {
        let _ = menu.append_items(&[&app, &edit]);
    }
    menu.init_for_nsapp();
    menu
}

fn fail(code: i32, msg: &str) -> ! {
    eprintln!("{msg}");
    std::process::exit(code);
}

pub fn run(args: Vec<String>) -> ! {
    let (Some(instance), Some(data_dir)) = (args.first(), args.get(1)) else {
        fail(1, "usage: snow-bell-webview <instance-url> <data-dir> [--hidden] [--timeout <secs>]");
    };
    let instance = instance.trim_end_matches('/').to_string();
    let hidden = args.iter().any(|a| a == "--hidden");
    let timeout = args
        .iter()
        .position(|a| a == "--timeout")
        .and_then(|i| args.get(i + 1))
        .and_then(|s| s.parse().ok())
        .map(Duration::from_secs)
        .unwrap_or(Duration::from_secs(300));
    let host = instance.split("://").last().unwrap_or("").split('/').next().unwrap_or("").to_string();
    let _ = std::fs::create_dir_all(data_dir);
    // DMA-BUF rendering gives blank windows with some GPU drivers.
    #[cfg(target_os = "linux")]
    if std::env::var_os("WEBKIT_DISABLE_DMABUF_RENDERER").is_none() {
        std::env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1");
    }

    #[allow(unused_mut)]
    let mut event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    #[cfg(target_os = "macos")]
    let _menu = macos_setup(&mut event_loop, hidden);
    let proxy = event_loop.create_proxy();
    // Hidden: used for the silent re-login with the stored Microsoft cookies.
    let builder = WindowBuilder::new()
        .with_title("ServiceNow Bell - Sign in")
        .with_inner_size(LogicalSize::new(960.0, 760.0))
        .with_visible(!hidden);
    let window = builder
        .build(&event_loop)
        .unwrap_or_else(|e| fail(1, &format!("Cannot open window: {e}")));
    if !hidden {
        window.set_focus();
    }

    // Leaked on purpose: the web context must outlive the event loop, which never returns.
    let context: &'static mut WebContext = Box::leak(Box::new(WebContext::new(Some(PathBuf::from(data_dir)))));
    let load_proxy = proxy.clone();
    let wv_builder = WebViewBuilder::new_with_web_context(context).with_url(format!("{instance}/")).with_on_page_load_handler(move |ev, url| {
        let _ = load_proxy.send_event(UserEvent::Load(matches!(ev, wry::PageLoadEvent::Finished), url));
    });
    #[cfg(target_os = "linux")]
    let webview = {
        use tao::platform::unix::WindowExtUnix;
        use wry::WebViewBuilderExtUnix;
        let vbox = window.default_vbox().unwrap_or_else(|| fail(1, "no GTK container"));
        wv_builder.build_gtk(vbox)
    };
    #[cfg(not(target_os = "linux"))]
    let webview = wv_builder.build(&window);
    // Windows: fails when the WebView2 runtime is missing; snow-bell then falls back to Firefox.
    let webview = webview.unwrap_or_else(|e| fail(4, &format!("Cannot create webview: {e}")));

    let start = Instant::now();
    let mut on_instance_since: Option<Instant> = None;
    let mut fallback_done = false;
    let mut next_probe = Instant::now() + Duration::from_millis(500);
    // Hidden mode safety net: if no token shows up, hand over the cookies once a non-login page
    // of the instance has finished loading and no other load followed for a moment; snow-bell
    // then reads the token from the page over HTTP and thereby also verifies the session.
    let mut settled_since: Option<Instant> = None;
    let tick_proxy = proxy.clone();
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_millis(250));
        if tick_proxy.send_event(UserEvent::Tick).is_err() {
            break;
        }
    });

    event_loop.run(move |event, _, control_flow| {
        // A fixed deadline: other events must not postpone the probe.
        if Instant::now() >= next_probe {
            next_probe = Instant::now() + Duration::from_millis(500);
            if start.elapsed() > timeout {
                fail(1, "Login timed out");
            }
            if hidden && settled_since.is_some_and(|t| t.elapsed() >= Duration::from_millis(1500)) {
                debug(start, format_args!("settled, handing over cookies"));
                emit(&webview, &instance, "");
            }
            let p = proxy.clone();
            let _ = webview.evaluate_script_with_callback(PROBE, move |r| {
                let _ = p.send_event(UserEvent::Probe(r));
            });
        }
        *control_flow = ControlFlow::Wait;
        match event {
            Event::UserEvent(UserEvent::Load(finished, url)) => {
                debug(start, format_args!("load {} {url}", if finished { "finished" } else { "started" }));
                settled_since = (finished && url_host(&url) == host && !is_login_page(&url)).then(Instant::now);
            }
            Event::UserEvent(UserEvent::Probe(raw)) => {
                // The callback receives the result JSON-encoded.
                let probe: String = serde_json::from_str(&raw).unwrap_or_default();
                debug(start, format_args!("probe {probe:?}"));
                let (href, token) = probe.split_once('\n').unwrap_or((&probe, ""));
                if url_host(href) != host || is_login_page(href) {
                    on_instance_since = None;
                    return;
                }
                if !token.is_empty() {
                    emit(&webview, &instance, token);
                }
                // Signed in, but the landing page exposes no token: open a classic UI page that does.
                let since = *on_instance_since.get_or_insert_with(Instant::now);
                if !fallback_done && since.elapsed() > Duration::from_secs(12) {
                    fallback_done = true;
                    let _ = webview.load_url(&format!("{instance}/sys_user_list.do?sysparm_query=sys_id%3D0"));
                }
            }
            Event::WindowEvent { event: WindowEvent::CloseRequested, .. } => fail(3, "Login window closed"),
            _ => {}
        }
    });
}
