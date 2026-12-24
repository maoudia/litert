//! Colour tokens for the GPUI views: light and dark palettes, following the
//! system unless the user picked one.

use std::path::Path;
use std::sync::atomic::{AtomicU8, Ordering};

use gpui::{App, Hsla, WindowAppearance, rgb, rgba};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    System,
    Light,
    Dark,
}

static MODE: AtomicU8 = AtomicU8::new(0);
/// Tests that change the process-wide mode take turns.
#[cfg(test)]
pub(crate) fn mode_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}
const MODE_FILE: &str = "theme";

pub fn mode() -> Mode {
    match MODE.load(Ordering::Relaxed) {
        1 => Mode::Light,
        2 => Mode::Dark,
        _ => Mode::System,
    }
}

fn store(mode: Mode) {
    MODE.store(mode as u8, Ordering::Relaxed);
}

/// Read the saved choice; a missing or unknown value means "follow system".
pub fn load_mode(state_dir: &Path) {
    store(match std::fs::read_to_string(state_dir.join(MODE_FILE)) {
        Ok(s) if s.trim() == "light" => Mode::Light,
        Ok(s) if s.trim() == "dark" => Mode::Dark,
        _ => Mode::System,
    });
}

pub fn set_mode(mode: Mode, state_dir: Option<&Path>, cx: &mut App) {
    store(mode);
    if let Some(dir) = state_dir {
        let name = match mode {
            Mode::System => "system",
            Mode::Light => "light",
            Mode::Dark => "dark",
        };
        let _ = std::fs::write(dir.join(MODE_FILE), name);
    }
    cx.refresh_windows();
}

fn dark(app: &App) -> bool {
    match mode() {
        Mode::Light => false,
        Mode::Dark => true,
        Mode::System => matches!(
            app.window_appearance(),
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        ),
    }
}

/// Pre-resolved palette for one frame.
#[derive(Clone, Copy)]
pub struct Theme {
    pub bg: Hsla,
    pub sidebar: Hsla,
    pub fg: Hsla,
    pub muted: Hsla,
    pub accent: Hsla,
    pub on_accent: Hsla,
    pub accent_soft: Hsla,
    pub card: Hsla,
    pub hover: Hsla,
    pub border: Hsla,
    pub danger: Hsla,
    pub danger_bg: Hsla,
    pub ok: Hsla,
    pub ok_bg: Hsla,
    pub warn: Hsla,
    pub warn_bg: Hsla,
    pub field: Hsla,
    pub field_border: Hsla,
    pub user_bubble: Hsla,
    /// The groove of a segmented control, and its raised cell.
    pub track: Hsla,
    pub selected: Hsla,
}

impl Theme {
    pub fn new(app: &App) -> Self {
        Self::palette(dark(app))
    }

    fn palette(dark: bool) -> Self {
        let c = |light: u32, night: u32| -> Hsla { rgb(if dark { night } else { light }).into() };
        let a = |light: u32, night: u32| -> Hsla { rgba(if dark { night } else { light }).into() };
        // Apple's system colours (Human Interface Guidelines).
        Self {
            bg: c(0xf5f5f7, 0x1e1e1e),
            sidebar: c(0xebebed, 0x28282a),
            fg: c(0x1d1d1f, 0xf5f5f7),
            muted: c(0x6e6e73, 0x98989d),
            accent: c(0x007aff, 0x0a84ff),
            on_accent: c(0xffffff, 0xffffff),
            accent_soft: a(0x007aff1a, 0x0a84ff33),
            card: c(0xffffff, 0x2a2a2c),
            hover: a(0x0000000a, 0xffffff12),
            border: a(0x00000014, 0xffffff1a),
            danger: c(0xd70015, 0xff453a),
            danger_bg: a(0xff3b3018, 0xff453a2e),
            ok: c(0x248a3d, 0x30d158),
            ok_bg: a(0x34c75922, 0x30d1582e),
            warn: c(0xb25000, 0xff9f0a),
            warn_bg: a(0xff950022, 0xff9f0a2e),
            field: c(0xffffff, 0x161618),
            field_border: a(0x00000024, 0xffffff29),
            user_bubble: c(0x007aff, 0x0a84ff),
            track: a(0x0000000f, 0xffffff14),
            selected: c(0xffffff, 0x636366),
        }
    }
}

pub fn fg(app: &App) -> Hsla {
    Theme::new(app).fg
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn light_and_dark_differ_and_text_contrasts() {
        let (light, dark) = (Theme::palette(false), Theme::palette(true));
        assert_ne!(light.bg, dark.bg);
        assert!(light.bg.l > light.fg.l);
        assert!(dark.bg.l < dark.fg.l);
    }

    #[test]
    fn unknown_saved_mode_follows_system() {
        let _guard = mode_lock();
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(MODE_FILE), "purple").unwrap();
        load_mode(dir.path());
        assert_eq!(mode(), Mode::System);
    }

    #[gpui::test]
    fn each_mode_is_applied_saved_and_read_back(cx: &mut gpui::TestAppContext) {
        let _guard = mode_lock();
        let dir = tempfile::tempdir().unwrap();
        for (mode_set, saved, is_dark) in [
            (Mode::Light, "light", false),
            (Mode::Dark, "dark", true),
            // The test window reports a light appearance.
            (Mode::System, "system", false),
        ] {
            cx.update(|cx| {
                set_mode(mode_set, Some(dir.path()), cx);
                assert_eq!(dark(cx), is_dark);
                assert_eq!(fg(cx), Theme::palette(is_dark).fg);
            });
            assert_eq!(
                std::fs::read_to_string(dir.path().join(MODE_FILE)).unwrap(),
                saved
            );
            store(Mode::System);
            load_mode(dir.path());
            assert_eq!(mode(), mode_set);
        }
        cx.update(|cx| set_mode(Mode::Light, None, cx));
        assert_eq!(mode(), Mode::Light);
        store(Mode::System);
    }
}
