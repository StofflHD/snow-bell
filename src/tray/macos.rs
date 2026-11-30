use std::sync::mpsc::Sender;

use tao::event::{Event, StartCause};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy};
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

use super::{Cmd, State, MENU};

enum Ev {
    State(State),
    Menu(MenuEvent),
    Tray(TrayIconEvent),
    /// The polling loop ended (exit code).
    Done(i32),
}

pub struct Handle(EventLoopProxy<Ev>);

impl Handle {
    pub fn set(&self, state: State) {
        let _ = self.0.send_event(Ev::State(state));
    }

    pub fn close(self) {}
}

fn icon(badge: bool) -> Option<tray_icon::Icon> {
    let i = crate::icon::bell_icon(44, badge);
    tray_icon::Icon::from_rgba(i.rgba(), i.width as u32, i.height as u32).ok()
}

pub fn run_main(cmd_tx: Sender<Cmd>, body: impl FnOnce(Option<Handle>) -> Result<(), String> + Send + 'static) -> ! {
    let mut builder = EventLoopBuilder::<Ev>::with_user_event();
    let mut event_loop = builder.build();
    {
        // Menu bar app: no Dock icon.
        use tao::platform::macos::{ActivationPolicy, EventLoopExtMacOS};
        event_loop.set_activation_policy(ActivationPolicy::Accessory);
    }
    let proxy = event_loop.create_proxy();
    let p = proxy.clone();
    MenuEvent::set_event_handler(Some(move |e| {
        let _ = p.send_event(Ev::Menu(e));
    }));
    let p = proxy.clone();
    TrayIconEvent::set_event_handler(Some(move |e| {
        let _ = p.send_event(Ev::Tray(e));
    }));

    let mut body = Some(body);
    let mut tray: Option<TrayIcon> = None;
    let mut ids = Vec::new();
    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        match event {
            // The status item can only be created once the application runs.
            Event::NewEvents(StartCause::Init) => {
                let menu = Menu::new();
                for entry in MENU {
                    match entry {
                        None => {
                            let _ = menu.append(&PredefinedMenuItem::separator());
                        }
                        Some((label, cmd)) => {
                            let item = MenuItem::new(label, true, None);
                            ids.push((item.id().clone(), cmd));
                            let _ = menu.append(&item);
                        }
                    }
                }
                let mut b = TrayIconBuilder::new().with_menu(Box::new(menu)).with_tooltip("ServiceNow Bell");
                if let Some(i) = icon(false) {
                    b = b.with_icon(i);
                }
                tray = match b.build() {
                    Ok(t) => Some(t),
                    Err(e) => {
                        eprintln!("No menu bar icon ({e}); running with notifications only");
                        None
                    }
                };
                let handle = tray.as_ref().map(|_| Handle(proxy.clone()));
                let (body, done) = (body.take().unwrap(), proxy.clone());
                std::thread::spawn(move || {
                    let code = match body(handle) {
                        Ok(()) => 0,
                        Err(e) => {
                            eprintln!("Error: {e}");
                            1
                        }
                    };
                    let _ = done.send_event(Ev::Done(code));
                });
            }
            Event::UserEvent(Ev::State(s)) => {
                if let Some(t) = &tray {
                    let _ = t.set_icon(icon(s.badge()));
                    let _ = t.set_tooltip(Some(format!("{}\n{}", s.title(), s.description())));
                }
            }
            Event::UserEvent(Ev::Menu(e)) => {
                if let Some((_, cmd)) = ids.iter().find(|(id, _)| *id == e.id) {
                    let _ = cmd_tx.send(*cmd);
                }
            }
            Event::UserEvent(Ev::Tray(TrayIconEvent::DoubleClick { button: MouseButton::Left, .. })) => {
                let _ = cmd_tx.send(Cmd::Open);
            }
            Event::UserEvent(Ev::Tray(TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. })) => {}
            Event::UserEvent(Ev::Done(code)) => std::process::exit(code),
            _ => {}
        }
    })
}
