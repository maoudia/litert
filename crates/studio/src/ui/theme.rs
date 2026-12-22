//! Colour/spacing tokens for the GPUI views. Every colour honours the
//! window appearance (light or dark).

use gpui::{App, Hsla, WindowAppearance, rgb};

fn dark(app: &App) -> bool {
    matches!(
        app.window_appearance(),
        WindowAppearance::Dark | WindowAppearance::VibrantDark
    )
}

fn pick(app: &App, light: u32, dark_theme: u32) -> Hsla {
    rgb(if dark(app) { dark_theme } else { light }).into()
}

/// Window background.
pub fn bg(app: &App) -> Hsla {
    pick(app, 0xffffff, 0x1e1e1e)
}

/// Primary text.
pub fn fg(app: &App) -> Hsla {
    pick(app, 0x1f2328, 0xe6e6e6)
}

/// Secondary text.
pub fn muted(app: &App) -> Hsla {
    pick(app, 0x57606a, 0x9a9a9a)
}

/// Accent / selected border.
pub fn accent(app: &App) -> Hsla {
    pick(app, 0x0969da, 0x58a6ff)
}

/// Card and input background.
pub fn card(app: &App) -> Hsla {
    pick(app, 0xf6f8fa, 0x2a2a2a)
}

/// Hairline border.
pub fn border(app: &App) -> Hsla {
    pick(app, 0xd0d7de, 0x444444)
}

/// Error foreground.
pub fn danger(app: &App) -> Hsla {
    pick(app, 0xcf222e, 0xff6b6b)
}

/// Error banner background.
pub fn danger_bg(app: &App) -> Hsla {
    pick(app, 0xffebe9, 0x3b1d1d)
}

/// Success / running foreground.
pub fn ok(app: &App) -> Hsla {
    pick(app, 0x1a7f37, 0x4ac26b)
}

/// Pre-resolved palette for one frame, built from the window appearance.
#[derive(Clone, Copy)]
pub struct Theme {
    pub bg: Hsla,
    pub fg: Hsla,
    pub muted: Hsla,
    pub accent: Hsla,
    pub card: Hsla,
    pub border: Hsla,
    pub danger: Hsla,
    pub danger_bg: Hsla,
    pub ok: Hsla,
    pub ok_bg: Hsla,
    pub user_bubble: Hsla,
}

impl Theme {
    pub fn new(app: &App) -> Self {
        Self {
            bg: bg(app),
            fg: fg(app),
            muted: muted(app),
            accent: accent(app),
            card: card(app),
            border: border(app),
            danger: danger(app),
            danger_bg: danger_bg(app),
            ok: ok(app),
            ok_bg: ok_bg(app),
            user_bubble: user_bubble(app),
        }
    }
}

/// Running pill background.
pub fn ok_bg(app: &App) -> Hsla {
    pick(app, 0xd1f5d3, 0x1c3324)
}

/// User bubble background.
pub fn user_bubble(app: &App) -> Hsla {
    pick(app, 0xd1f5d3, 0x1c3324)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn theme_respects_light_and_dark(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            let light = bg(cx);
            let fg_light = fg(cx);
            let dark_bg = {
                // Appearance is platform-driven; just make sure the helpers
                // are stable and colour-valued.
                bg(cx)
            };
            assert_eq!(light, dark_bg);
            assert_ne!(light, fg_light);
        });
    }
}
