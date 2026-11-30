//! Settings window (egui): edits config.toml, autostart, sign-in and a connection test.

use std::sync::{Arc, Mutex};

use eframe::egui;

use crate::config::{Config, Session, DEFAULT_QUERY};

use crate::platform::{autostart_enabled, set_autostart};

#[derive(Clone)]
enum Status {
    None,
    Busy(String),
    Ok(String),
    Err(String),
}

struct App {
    cfg: Config,
    /// Values as last saved, to detect unsaved changes and instance switches.
    saved: Config,
    autostart: bool,
    /// The webview login helper is installed next to this program.
    webview: bool,
    status: Arc<Mutex<Status>>,
}

impl App {
    fn new(cfg: Config) -> App {
        App { saved: cfg.clone(), cfg, autostart: autostart_enabled(), webview: crate::webview::webview_available(), status: Arc::new(Mutex::new(Status::None)) }
    }

    fn set_status(&self, s: Status) {
        *self.status.lock().unwrap() = s;
    }

    fn busy(&self) -> bool {
        matches!(*self.status.lock().unwrap(), Status::Busy(_))
    }

    fn save(&mut self) -> bool {
        let cfg = match self.cfg.clone().validated() {
            Ok(c) => c,
            Err(e) => {
                self.set_status(Status::Err(e));
                return false;
            }
        };
        if let Err(e) = cfg.save() {
            self.set_status(Status::Err(e));
            return false;
        }
        // A session belongs to one instance.
        if !self.saved.instance.is_empty() && cfg.host() != self.saved.host() {
            Session::delete();
        }
        if self.autostart != autostart_enabled() {
            if let Err(e) = set_autostart(self.autostart) {
                self.set_status(Status::Err(format!("Autostart: {e}")));
                return false;
            }
        }
        self.cfg = cfg.clone();
        self.saved = cfg;
        self.set_status(Status::Ok("Saved.".into()));
        true
    }

    /// Runs `job` in a background thread with the validated form values.
    fn spawn(&self, ctx: &egui::Context, busy: &str, job: impl FnOnce(Config) -> Result<String, String> + Send + 'static) {
        let cfg = match self.cfg.clone().validated() {
            Ok(c) => c,
            Err(e) => return self.set_status(Status::Err(e)),
        };
        self.set_status(Status::Busy(busy.into()));
        let status = self.status.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let s = match job(cfg) {
                Ok(m) => Status::Ok(m),
                Err(e) => Status::Err(e),
            };
            *status.lock().unwrap() = s;
            ctx.request_repaint();
        });
    }
}

fn test_connection(cfg: Config) -> Result<String, String> {
    let session = Session::load().ok_or("Not signed in yet - click \"Sign in\" first.")?;
    let mut client = crate::snow::Client::new(session);
    match client.fetch(&cfg) {
        Ok((records, changed)) => {
            if changed {
                let _ = client.session.save();
            }
            let unread = records.iter().map(|r| crate::snow::interpret(r, &cfg.instance)).filter(|n| n.unread != Some(false)).count();
            Ok(format!("Connection OK - {} record(s), {unread} unread.", records.len()))
        }
        Err(crate::snow::ApiError::Unauthorized) => Err("Session expired - click \"Sign in\".".into()),
        Err(e) => Err(e.to_string()),
    }
}

fn sign_in(cfg: Config) -> Result<String, String> {
    let s = crate::webview::login(&cfg, &crate::browser::LoginOptions { headless: false, timeout: std::time::Duration::from_secs(300) })?;
    s.save()?;
    Ok("Signed in.".into())
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let busy = self.busy();
        let dirty = self.cfg != self.saved || self.autostart != autostart_enabled();

        egui::TopBottomPanel::bottom("buttons").show(ctx, |ui| {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if ui.add_enabled(!busy, egui::Button::new("Sign in")).on_hover_text("Open the Office 365 login").clicked() {
                    self.spawn(ctx, "Waiting for the login...", sign_in);
                }
                if ui.add_enabled(!busy, egui::Button::new("Test connection")).clicked() {
                    self.spawn(ctx, "Testing...", test_connection);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("Close").clicked() {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                    if ui.add_enabled(dirty && !busy, egui::Button::new("Save")).clicked() {
                        self.save();
                    }
                });
            });
            ui.add_space(4.0);
            let status = self.status.lock().unwrap().clone();
            ui.horizontal(|ui| match status {
                Status::None if dirty => {
                    ui.label(egui::RichText::new("Unsaved changes").weak());
                }
                Status::None => {
                    ui.label(egui::RichText::new(format!("{}", Config::path().display())).weak().small());
                }
                Status::Busy(m) => {
                    ui.spinner();
                    ui.label(m);
                }
                Status::Ok(m) => {
                    ui.colored_label(egui::Color32::from_rgb(0x3b, 0xa5, 0x5c), m);
                }
                Status::Err(m) => {
                    ui.colored_label(ui.visuals().error_fg_color, m);
                }
            });
            ui.add_space(6.0);
        });

        egui::CentralPanel::default().show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.heading("ServiceNow Bell");
                ui.label(egui::RichText::new(format!("Version {}", env!("CARGO_PKG_VERSION"))).weak());
            });
            ui.add_space(8.0);
            egui::Grid::new("main").num_columns(2).spacing([12.0, 10.0]).show(ui, |ui| {
                ui.label("Instance URL");
                ui.add(egui::TextEdit::singleline(&mut self.cfg.instance).hint_text("https://yourcompany.service-now.com").desired_width(f32::INFINITY));
                ui.end_row();

                ui.label("Check every");
                ui.horizontal(|ui| {
                    ui.add(egui::DragValue::new(&mut self.cfg.interval_secs).range(15..=3600).speed(1.0));
                    ui.label("seconds");
                });
                ui.end_row();

                ui.label("Sign in with");
                ui.horizontal(|ui| {
                    let label = |m: &str| match m {
                        "webview" => "Built-in window",
                        "firefox" => "Firefox",
                        _ => "Automatic",
                    };
                    egui::ComboBox::from_id_salt("login").selected_text(label(&self.cfg.login)).show_ui(ui, |ui| {
                        for m in ["auto", "webview", "firefox"] {
                            ui.selectable_value(&mut self.cfg.login, m.to_string(), label(m));
                        }
                    });
                    if !self.webview && self.cfg.login != "firefox" {
                        ui.label(egui::RichText::new("built-in window not available, Firefox is used").weak().small());
                    }
                })
                .response
                .on_hover_text("Automatic: built-in window (WebKitGTK / WebView2), Firefox if it is not available");
                ui.end_row();

                if self.cfg.login == "firefox" || !self.webview {
                    ui.label("Firefox");
                    ui.add(egui::TextEdit::singleline(&mut self.cfg.firefox).hint_text("firefox").desired_width(f32::INFINITY))
                        .on_hover_text("Executable used for the Office 365 / SSO login");
                    ui.end_row();
                }

                ui.label("Sidebar");
                ui.checkbox(&mut self.cfg.sidebar, "Notify about unread Sidebar discussions");
                ui.end_row();

                ui.label("Updates");
                ui.checkbox(&mut self.cfg.auto_update, "Install new versions automatically")
                    .on_hover_text("Checked once a day on GitHub. Otherwise SnowBell only reports new versions.");
                ui.end_row();

                ui.label("Autostart");
                ui.checkbox(&mut self.autostart, "Start after signing in to the computer");
                ui.end_row();
            });

            ui.add_space(10.0);
            egui::CollapsingHeader::new("Advanced").show(ui, |ui| {
                egui::Grid::new("adv").num_columns(2).spacing([12.0, 10.0]).show(ui, |ui| {
                    ui.label("Table");
                    ui.add(egui::TextEdit::singleline(&mut self.cfg.table).desired_width(f32::INFINITY));
                    ui.end_row();

                    ui.label("Query");
                    ui.add(egui::TextEdit::multiline(&mut self.cfg.query).font(egui::TextStyle::Monospace).desired_rows(3).desired_width(f32::INFINITY))
                        .on_hover_text("Encoded query (sysparm_query)");
                    ui.end_row();

                    ui.label("");
                    if ui.add_enabled(self.cfg.query != DEFAULT_QUERY, egui::Button::new("Reset query to default")).clicked() {
                        self.cfg.query = DEFAULT_QUERY.into();
                    }
                    ui.end_row();

                    ui.label("Max. records");
                    ui.add(egui::DragValue::new(&mut self.cfg.limit).range(1..=200));
                    ui.end_row();
                });
            });
        });
    }
}

/// ARGB (network order) tray pixels -> RGBA window icon.
fn window_icon() -> egui::IconData {
    let i = crate::icon::bell_icon(64, false);
    egui::IconData { rgba: i.rgba(), width: i.width as u32, height: i.height as u32 }
}

/// Opens the settings window and blocks until it is closed.
pub fn show() -> Result<(), String> {
    let cfg = Config::load_raw().unwrap_or_default();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("ServiceNow Bell - Settings")
            .with_app_id("snow-bell")
            .with_inner_size([600.0, 500.0])
            .with_min_inner_size([420.0, 320.0])
            .with_icon(window_icon()),
        ..Default::default()
    };
    eframe::run_native("ServiceNow Bell - Settings", options, Box::new(|_cc| Ok(Box::new(App::new(cfg))))).map_err(|e| e.to_string())
}
