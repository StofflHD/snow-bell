//! Office 365 / SSO login through a dedicated Firefox profile, remote-controlled via WebDriver BiDi.
//!
//! Firefox opens the instance, the user signs in (Microsoft login, MFA, ...), and as soon as the
//! ServiceNow UI has loaded we read the session cookies and the CSRF token (g_ck) and close Firefox.
//! The profile is kept, so the Microsoft "stay signed in" cookies make later logins silent
//! (they then run headless).

use std::io::{BufRead, BufReader};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tungstenite::{Message, WebSocket};

use crate::config::{Config, Session};

pub struct LoginOptions {
    pub headless: bool,
    pub timeout: Duration,
}

/// Firefox profile directory. A snap-packaged Firefox can only reach its own snap directory.
fn profile_dir(firefox: &str) -> PathBuf {
    let resolved = which(firefox).and_then(|p| std::fs::canonicalize(p).ok());
    let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));
    if resolved.as_deref().is_some_and(|p| p.starts_with("/snap")) || firefox.starts_with("/snap") {
        return home.join("snap/firefox/common/snow-bell-profile");
    }
    crate::config::state_dir().join("firefox-profile")
}

fn which(cmd: &str) -> Option<PathBuf> {
    if cmd.contains('/') || cmd.contains('\\') {
        return Some(PathBuf::from(cmd));
    }
    let names = if cfg!(windows) { vec![format!("{cmd}.exe"), cmd.to_string()] } else { vec![cmd.to_string()] };
    std::env::split_paths(&std::env::var_os("PATH")?).flat_map(|d| names.iter().map(move |n| d.join(n))).find(|p| p.is_file())
}

/// The Firefox executable. On Windows and macOS "firefox" is usually not in PATH: look in the
/// default installation directories.
fn firefox_exe(firefox: &str) -> PathBuf {
    if cfg!(windows) && firefox == "firefox" && which(firefox).is_none() {
        for var in ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"] {
            if let Some(dir) = std::env::var_os(var) {
                let p = Path::new(&dir).join("Mozilla Firefox").join("firefox.exe");
                if p.is_file() {
                    return p;
                }
            }
        }
    }
    if cfg!(target_os = "macos") && firefox == "firefox" && which(firefox).is_none() {
        let p = Path::new("/Applications/Firefox.app/Contents/MacOS/firefox");
        if p.is_file() {
            return p.to_path_buf();
        }
    }
    PathBuf::from(firefox)
}

const USER_JS: &str = r#"user_pref("browser.shell.checkDefaultBrowser", false);
user_pref("browser.aboutwelcome.enabled", false);
user_pref("browser.startup.homepage_override.mstone", "ignore");
user_pref("startup.homepage_welcome_url", "");
user_pref("datareporting.policy.dataSubmissionEnabled", false);
user_pref("toolkit.telemetry.reportingpolicy.firstRun", false);
user_pref("browser.sessionstore.resume_from_crash", false);
user_pref("browser.tabs.warnOnClose", false);
user_pref("signon.rememberSignons", true);
"#;

fn free_port() -> Result<u16, String> {
    let l = TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
    Ok(l.local_addr().map_err(|e| e.to_string())?.port())
}

struct Firefox {
    child: Child,
}

impl Drop for Firefox {
    fn drop(&mut self) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if let Ok(Some(_)) = self.child.try_wait() {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

struct Bidi {
    ws: WebSocket<TcpStream>,
    next_id: u64,
}

impl Bidi {
    fn connect(port: u16, deadline: Instant) -> Result<Bidi, String> {
        loop {
            if let Ok(stream) = TcpStream::connect(("127.0.0.1", port)) {
                stream.set_read_timeout(Some(Duration::from_secs(30))).ok();
                let url = format!("ws://127.0.0.1:{port}/session");
                match tungstenite::client(url.as_str(), stream) {
                    Ok((ws, _)) => return Ok(Bidi { ws, next_id: 0 }),
                    Err(e) if Instant::now() > deadline => return Err(format!("WebDriver BiDi handshake failed: {e}")),
                    Err(_) => {}
                }
            }
            if Instant::now() > deadline {
                return Err("Firefox did not open its WebDriver BiDi port".into());
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }

    fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        self.next_id += 1;
        let id = self.next_id;
        let msg = json!({ "id": id, "method": method, "params": params });
        self.ws.send(Message::text(msg.to_string())).map_err(|e| format!("{method}: {e}"))?;
        loop {
            let reply = match self.ws.read().map_err(|e| format!("{method}: {e}"))? {
                Message::Text(t) => t,
                Message::Close(_) => return Err(format!("{method}: Firefox closed the connection")),
                _ => continue,
            };
            let v: Value = serde_json::from_str(reply.as_str()).map_err(|e| e.to_string())?;
            if v["id"].as_u64() != Some(id) {
                continue; // events and stale replies
            }
            if v["type"] == "success" {
                return Ok(v["result"].clone());
            }
            return Err(format!("{method}: {} {}", v["error"].as_str().unwrap_or("error"), v["message"].as_str().unwrap_or("")));
        }
    }

    fn eval_string(&mut self, context: &str, expr: &str) -> Option<String> {
        let r = self
            .call(
                "script.evaluate",
                json!({ "expression": expr, "target": { "context": context }, "awaitPromise": false, "resultOwnership": "none" }),
            )
            .ok()?;
        (r["type"] == "success").then(|| r["result"]["value"].as_str().map(str::to_string)).flatten()
    }
}

/// Page probe: current host and the CSRF token, if the ServiceNow UI exposes one.
const PROBE: &str = r#"(() => {
  let t = '';
  try { t = window.g_ck || (window.NOW && (window.NOW.g_ck || (NOW.user && NOW.user.csrfToken))) || ''; } catch (e) {}
  return location.href + '\n' + (t || '');
})()"#;

fn host_matches(cookie_domain: &str, host: &str) -> bool {
    let d = cookie_domain.trim_start_matches('.');
    let host = host.split(':').next().unwrap_or(host);
    host == d || host.ends_with(&format!(".{d}"))
}

/// Running Firefox with an open BiDi session. Fields drop in order: connection first, then Firefox.
struct Browser {
    b: Bidi,
    context: String,
    _ff: Firefox,
}

fn start(cfg: &Config, headless: bool) -> Result<Browser, String> {
    let profile = profile_dir(&cfg.firefox);
    std::fs::create_dir_all(&profile).map_err(|e| format!("{}: {e}", profile.display()))?;
    let _ = std::fs::write(profile.join("user.js"), USER_JS);
    let port = free_port()?;

    let mut cmd = Command::new(firefox_exe(&cfg.firefox));
    cmd.arg("--new-instance").arg("--profile").arg(&profile).arg(format!("--remote-debugging-port={port}"));
    if headless {
        cmd.arg("--headless");
    }
    cmd.arg("about:blank").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped());
    // Libraries of an AppImage must not leak into Firefox.
    for var in ["LD_LIBRARY_PATH", "LD_PRELOAD", "GTK_PATH", "GIO_MODULE_DIR"] {
        cmd.env_remove(var);
    }
    let mut child = cmd.spawn().map_err(|e| format!("Cannot start Firefox ({}): {e}", cfg.firefox))?;
    // Drain stderr so Firefox never blocks on a full pipe.
    if let Some(err) = child.stderr.take() {
        std::thread::spawn(move || {
            for line in BufReader::new(err).lines().map_while(Result::ok) {
                if std::env::var_os("SNOW_BELL_DEBUG").is_some() {
                    eprintln!("firefox: {line}");
                }
            }
        });
    }
    let ff = Firefox { child };

    let mut b = Bidi::connect(port, Instant::now() + Duration::from_secs(30))?;
    b.call("session.new", json!({ "capabilities": {} }))?;
    let tree = b.call("browsingContext.getTree", json!({}))?;
    let context = tree["contexts"][0]["context"].as_str().ok_or("Firefox has no open tab")?.to_string();
    Ok(Browser { b, context, _ff: ff })
}

pub fn login(cfg: &Config, opts: &LoginOptions) -> Result<Session, String> {
    let Browser { mut b, context, _ff } = start(cfg, opts.headless)?;
    let host = cfg.host().to_string();
    b.call("browsingContext.navigate", json!({ "context": context, "url": format!("{}/", cfg.instance), "wait": "none" }))?;

    let start = Instant::now();
    let mut on_instance_since: Option<Instant> = None;
    let mut fallback_done = false;
    let result = loop {
        if start.elapsed() > opts.timeout {
            break Err("Login timed out".to_string());
        }
        std::thread::sleep(Duration::from_millis(1000));
        let Some(probe) = b.eval_string(&context, PROBE) else { continue };
        let (href, token) = probe.split_once('\n').unwrap_or((&probe, ""));
        let page_host = href.split("://").nth(1).unwrap_or("").split(['/', '?', '#']).next().unwrap_or("");
        // Login pages of the instance carry a token of the guest session.
        let login_page = ["login", "logout", "auth_redirect", "saml", "sso", "consumer"].iter().any(|k| href.to_ascii_lowercase().contains(k));
        if page_host != host || login_page {
            on_instance_since = None;
            continue;
        }
        if !token.is_empty() {
            let cookies = b.call("storage.getCookies", json!({ "partition": { "type": "context", "context": context } }))?;
            let cookies: Vec<(String, String)> = cookies["cookies"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|c| host_matches(c["domain"].as_str().unwrap_or(""), &host))
                .filter_map(|c| Some((c["name"].as_str()?.to_string(), c["value"]["value"].as_str()?.to_string())))
                .collect();
            if cookies.is_empty() {
                break Err("Logged in, but no session cookies found".into());
            }
            break Ok(Session { cookies, token: token.to_string() });
        }
        // Signed in, but the landing page exposes no token: open a classic UI page that does.
        let since = *on_instance_since.get_or_insert_with(Instant::now);
        if !fallback_done && since.elapsed() > Duration::from_secs(12) {
            fallback_done = true;
            let url = format!("{}/sys_user_list.do?sysparm_query=sys_id%3D0", cfg.instance);
            let _ = b.call("browsingContext.navigate", json!({ "context": context, "url": url, "wait": "none" }));
        }
    };
    let _ = b.call("browser.close", json!({}));
    result
}

/// Hooks fetch, XMLHttpRequest and WebSocket in every document and records API traffic
/// in sessionStorage (survives in-tab navigation). Only URLs and bodies, no headers.
const RECORDER: &str = r#"() => {
  if (window.__sbHooked) return; window.__sbHooked = true;
  const KEY = '__snowbell_log';
  const keep = (u) => /\/api\/|graphql|notif|\.do\b|\/amb/i.test(u);
  const cut = (x) => (typeof x === 'string' ? x : (x == null ? '' : String(x))).slice(0, 8000);
  const push = (e) => { try {
    e.t = Date.now();
    const a = JSON.parse(sessionStorage.getItem(KEY) || '[]'); a.push(e);
    while (a.length > 300 || JSON.stringify(a).length > 3000000) a.shift();
    sessionStorage.setItem(KEY, JSON.stringify(a));
  } catch (_) {} };
  const of = window.fetch;
  if (of) window.fetch = function (input, init) {
    const url = typeof input === 'string' ? input : (input && input.url) || String(input);
    const method = (init && init.method) || (input && input.method) || 'GET';
    const body = init && typeof init.body === 'string' ? init.body : '';
    const p = of.apply(this, arguments);
    if (keep(url)) p.then(r => r.clone().text().then(t => push({ kind: 'fetch', method, url, body: cut(body), status: r.status, response: cut(t) }))).catch(() => {});
    return p;
  };
  const X = XMLHttpRequest.prototype, oo = X.open, os = X.send;
  X.open = function (m, u) { this.__sb = [m, String(u)]; return oo.apply(this, arguments); };
  X.send = function (b) {
    const x = this, i = x.__sb;
    if (i && keep(i[1])) x.addEventListener('loadend', () => {
      let t = ''; try { t = (x.responseType === '' || x.responseType === 'text') ? x.responseText : '[' + x.responseType + ']'; } catch (_) {}
      push({ kind: 'xhr', method: i[0], url: i[1], body: cut(typeof b === 'string' ? b : ''), status: x.status, response: cut(t) });
    });
    return os.apply(this, arguments);
  };
  const OW = window.WebSocket;
  if (OW) {
    const W = function (...a) {
      const ws = new OW(...a), url = String(a[0]);
      ws.addEventListener('message', ev => { if (typeof ev.data === 'string' && /notif/i.test(ev.data)) push({ kind: 'ws-recv', url, response: cut(ev.data) }); });
      const s = ws.send;
      ws.send = function (d) { if (typeof d === 'string' && /notif/i.test(d)) push({ kind: 'ws-send', url, body: cut(d) }); return s.apply(this, arguments); };
      return ws;
    };
    W.prototype = OW.prototype;
    for (const k of ['CONNECTING', 'OPEN', 'CLOSING', 'CLOSED']) W[k] = OW[k];
    window.WebSocket = W;
  }
}"#;

/// Opens the instance in Firefox with the recorder active; `wait` returns when the user is done.
/// Returns the recorded entries.
pub fn discover(cfg: &Config, headless: bool, wait: impl FnOnce()) -> Result<Vec<Value>, String> {
    let Browser { mut b, context, _ff } = start(cfg, headless)?;
    b.call("script.addPreloadScript", json!({ "functionDeclaration": RECORDER, "contexts": [context] }))?;
    b.call("browsingContext.navigate", json!({ "context": context, "url": format!("{}/now/nav/ui/home", cfg.instance), "wait": "none" }))?;
    wait();
    let log = b.eval_string(&context, "sessionStorage.getItem('__snowbell_log') || '[]'").ok_or("Could not read the recording (page not on the instance?)")?;
    let _ = b.call("browser.close", json!({}));
    serde_json::from_str(&log).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    /// Recorder captures fetch/XHR calls including the response.
    #[test]
    #[ignore]
    fn firefox_discover() {
        use std::io::{Read, Write};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for s in l.incoming() {
                let mut s = s.unwrap();
                let mut buf = [0u8; 4096];
                let n = s.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let (ct, body) = if req.starts_with("POST /api/now/graphql") {
                    ("application/json", r#"{"data":{"notifications":[{"title":"INC1 assigned"}]}}"#.to_string())
                } else {
                    ("text/html", "<html><script>fetch('/api/now/graphql',{method:'POST',body:'{\"q\":\"notifications\"}'});var x=new XMLHttpRequest();x.open('GET','/api/now/ui/x');x.send();</script></html>".to_string())
                };
                let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Type: {ct}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            }
        });
        let cfg = crate::config::Config { instance: format!("http://127.0.0.1:{port}"), ..Default::default() };
        let log = super::discover(&cfg, true, || std::thread::sleep(std::time::Duration::from_secs(4))).unwrap();
        let text = serde_json::to_string(&log).unwrap();
        assert!(text.contains("INC1 assigned"), "{text}");
        assert!(text.contains("/api/now/ui/x"), "{text}");
    }

    /// Real Firefox against a local page that mimics a logged-in instance.
    /// Run with: cargo test -- --ignored firefox_login
    #[test]
    #[ignore]
    fn firefox_login() {
        use std::io::{Read, Write};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for s in l.incoming() {
                let mut s = s.unwrap();
                let mut buf = [0u8; 4096];
                let _ = s.read(&mut buf);
                let body = "<html><script>window.g_ck='tok123'</script>ok</html>";
                let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nSet-Cookie: JSESSIONID=abc; Path=/; HttpOnly\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            }
        });
        let cfg = crate::config::Config { instance: format!("http://127.0.0.1:{port}"), ..Default::default() };
        let s = super::login(&cfg, &super::LoginOptions { headless: true, timeout: std::time::Duration::from_secs(60) }).unwrap();
        assert_eq!(s.token, "tok123");
        assert!(s.cookies.contains(&("JSESSIONID".into(), "abc".into())), "{:?}", s.cookies);
    }

    #[test]
    fn cookie_domains() {
        assert!(super::host_matches("acme.service-now.com", "acme.service-now.com"));
        assert!(super::host_matches(".service-now.com", "acme.service-now.com"));
        assert!(!super::host_matches("login.microsoftonline.com", "acme.service-now.com"));
        assert!(!super::host_matches("me.service-now.com", "acme.service-now.com"));
    }
}
