use std::sync::mpsc::{self, Sender, TryRecvError};
use std::thread::JoinHandle;

use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use windows_sys::Win32::UI::WindowsAndMessaging::{DispatchMessageW, MsgWaitForMultipleObjects, PeekMessageW, TranslateMessage, MSG, PM_REMOVE, QS_ALLINPUT};

use super::{Cmd, State, MENU};

fn icon(badge: bool) -> Option<tray_icon::Icon> {
    let i = crate::icon::bell_icon(32, badge);
    tray_icon::Icon::from_rgba(i.rgba(), i.width as u32, i.height as u32).ok()
}

/// The notification area tooltip holds at most 127 characters.
fn tooltip(s: &State) -> String {
    let t = format!("{}\n{}", s.title(), s.description());
    t.chars().take(127).collect()
}

enum Update {
    State(State),
    Quit,
}

pub struct Handle {
    tx: Sender<Update>,
    thread: JoinHandle<()>,
}

impl Handle {
    pub fn set(&self, state: State) {
        let _ = self.tx.send(Update::State(state));
    }

    pub fn close(self) {
        let _ = self.tx.send(Update::Quit);
        let _ = self.thread.join();
    }
}

/// Shows the tray icon. It lives in its own thread, which runs the Win32 message loop it needs.
pub fn show(cmd_tx: Sender<Cmd>) -> Result<Handle, String> {
    let (tx, rx) = mpsc::channel::<Update>();
    let (ready_tx, ready_rx) = mpsc::channel::<Result<(), String>>();
    let thread = std::thread::spawn(move || {
        let menu = Menu::new();
        let mut ids = Vec::new();
        for entry in MENU {
            let r = match entry {
                None => menu.append(&PredefinedMenuItem::separator()),
                Some((label, cmd)) => {
                    let item = MenuItem::new(label, true, None);
                    ids.push((item.id().clone(), cmd));
                    menu.append(&item)
                }
            };
            if let Err(e) = r {
                let _ = ready_tx.send(Err(e.to_string()));
                return;
            }
        }
        let state = State { status: "Starting...".into(), ..Default::default() };
        let mut builder = TrayIconBuilder::new().with_menu(Box::new(menu)).with_menu_on_left_click(false).with_tooltip(tooltip(&state));
        if let Some(i) = icon(false) {
            builder = builder.with_icon(i);
        }
        let tray = match builder.build() {
            Ok(t) => t,
            Err(e) => {
                let _ = ready_tx.send(Err(e.to_string()));
                return;
            }
        };
        let _ = ready_tx.send(Ok(()));
        loop {
            // Process window messages; wake up at least every 200 ms for updates.
            unsafe {
                MsgWaitForMultipleObjects(0, std::ptr::null(), 0, 200, QS_ALLINPUT);
                let mut msg: MSG = std::mem::zeroed();
                while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
            while let Ok(ev) = MenuEvent::receiver().try_recv() {
                if let Some((_, cmd)) = ids.iter().find(|(id, _)| *id == ev.id) {
                    let _ = cmd_tx.send(*cmd);
                }
            }
            while let Ok(ev) = TrayIconEvent::receiver().try_recv() {
                if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = ev {
                    let _ = cmd_tx.send(Cmd::Open);
                }
            }
            loop {
                match rx.try_recv() {
                    Ok(Update::State(s)) => {
                        let _ = tray.set_icon(icon(s.badge()));
                        let _ = tray.set_tooltip(Some(tooltip(&s)));
                    }
                    Err(TryRecvError::Empty) => break,
                    Ok(Update::Quit) | Err(TryRecvError::Disconnected) => return,
                }
            }
        }
    });
    ready_rx.recv().map_err(|_| "tray thread ended".to_string())??;
    Ok(Handle { tx, thread })
}
