//! The macOS menu bar item. It outlives the window, so the server can be
//! watched, started and stopped with the studio closed. Only native plumbing
//! lives here; see `menubar.rs` for what it says and does.

use std::time::Duration;

use gpui::{App, AppContext};
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};

use crate::ui::Env;
use crate::ui::menubar::{self, Action, Monitor};
use crate::ui::popover;

const ICON: u32 = 36;

fn bolt(running: bool) -> Option<Icon> {
    Icon::from_rgba(menubar::icon(ICON, running), ICON, ICON).ok()
}

/// Put the item in the menu bar. Without a state directory there is no server
/// to speak of, and a refusal from the system only costs the item.
pub fn install(env: Env, cx: &mut App) {
    let Ok(cmds) = env.server_cmds() else { return };
    let monitor = cx.new(|_| Monitor::new(cmds));
    let menu = Menu::new();
    // Health is in the panel; a right click keeps a plain menu.
    let [status, ..] = monitor.read(cx).lines();
    // Enabled, so it reads in full colour; choosing it opens the studio.
    let status = MenuItem::with_id(Action::Open.id(), status, true, None);
    let [toggle, restart, open, quit, shutdown] = [
        (Action::Toggle, "Start Server"),
        (Action::Restart, "Restart Server"),
        (Action::Open, "Open LMKit Studio"),
        (Action::Quit, "Quit (server keeps running)"),
        (Action::Shutdown, "Quit and Stop Server"),
    ]
    .map(|(action, label)| MenuItem::with_id(action.id(), label, true, None));
    let built = menu
        .append(&status)
        .and_then(|()| menu.append(&PredefinedMenuItem::separator()))
        .and_then(|()| menu.append_items(&[&toggle, &restart]))
        .and_then(|()| menu.append(&PredefinedMenuItem::separator()))
        .and_then(|()| menu.append_items(&[&open, &quit, &shutdown]));
    let mut tray = TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(false)
        .with_tooltip("LMKit server");
    if let Some(icon) = bolt(false) {
        tray = tray.with_icon_templated(icon);
    }
    let tray = match built
        .map_err(|e| e.to_string())
        .and_then(|()| tray.build().map_err(|e| e.to_string()))
    {
        Ok(tray) => tray,
        Err(e) => {
            eprintln!("lmkit-studio: no menu bar item: {e}");
            return;
        }
    };
    monitor.update(cx, |m, cx| m.watch(cx));
    cx.spawn(async move |cx| {
        let mut was_running = false;
        loop {
            while let Ok(event) = MenuEvent::receiver().try_recv() {
                if let Some(action) = Action::from_id(&event.id.0) {
                    cx.update(|cx| menubar::perform(action, &monitor, &env, cx));
                }
            }
            while let Ok(event) = TrayIconEvent::receiver().try_recv() {
                if let TrayIconEvent::Click {
                    rect,
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                } = event
                {
                    cx.update(|cx| {
                        let screen = cx
                            .primary_display()
                            .map_or(1440., |d| f32::from(d.bounds().size.width));
                        let at = popover::anchor(
                            rect.position.x,
                            rect.position.y,
                            f64::from(rect.size.width),
                            f64::from(rect.size.height),
                            screen,
                        );
                        popover::toggle(&monitor, &env, at, cx);
                    });
                }
            }
            let running = cx.update(|cx| {
                let monitor = monitor.read(cx);
                let [line, ..] = monitor.lines();
                if status.text() != line {
                    status.set_text(line);
                }
                toggle.set_text(monitor.toggle_label());
                let (can_toggle, can_restart) = monitor.can();
                toggle.set_enabled(can_toggle);
                restart.set_enabled(can_restart);
                monitor.health.running
            });
            if running != was_running {
                was_running = running;
                let _ = tray.set_icon_templated(bolt(running));
            }
            cx.background_executor()
                .timer(Duration::from_millis(300))
                .await;
        }
    })
    .detach();
}
