use std::sync::mpsc::Sender;

use ksni::blocking::TrayMethods;

use super::{Cmd, State, MENU};

struct Tray {
    tx: Sender<Cmd>,
    state: State,
}

impl ksni::Tray for Tray {
    fn id(&self) -> String {
        "snow-bell".into()
    }

    fn title(&self) -> String {
        "ServiceNow Bell".into()
    }

    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        [22, 32, 48, 64]
            .iter()
            .map(|&s| {
                let i = crate::icon::bell_icon(s, self.state.badge());
                ksni::Icon { width: i.width, height: i.height, data: i.data }
            })
            .collect()
    }

    fn tool_tip(&self) -> ksni::ToolTip {
        ksni::ToolTip { title: self.state.title(), description: self.state.description(), ..Default::default() }
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        let _ = self.tx.send(Cmd::Open);
    }

    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        use ksni::menu::StandardItem;
        let icon = |cmd: Cmd| match cmd {
            Cmd::Open => "web-browser",
            Cmd::CheckNow => "view-refresh",
            Cmd::MarkSeen => "mail-mark-read",
            Cmd::Settings => "preferences-system",
            Cmd::Relogin => "system-log-out",
            Cmd::Update => "system-software-update",
            _ => "application-exit",
        };
        MENU.iter()
            .map(|e| match *e {
                None => ksni::MenuItem::Separator,
                Some((label, cmd)) => StandardItem {
                    label: label.into(),
                    icon_name: icon(cmd).into(),
                    activate: Box::new(move |t: &mut Self| {
                        let _ = t.tx.send(cmd);
                    }),
                    ..Default::default()
                }
                .into(),
            })
            .collect()
    }
}

pub struct Handle(ksni::blocking::Handle<Tray>);

impl Handle {
    pub fn set(&self, state: State) {
        self.0.update(|t| t.state = state);
    }

    pub fn close(self) {
        self.0.shutdown().wait();
    }
}

/// Shows the tray icon. Fails when no StatusNotifier host is running (then we run without it).
pub fn show(tx: Sender<Cmd>) -> Result<Handle, String> {
    let state = State { status: "Starting...".into(), ..Default::default() };
    Tray { tx, state }.spawn().map(Handle).map_err(|e| e.to_string())
}
