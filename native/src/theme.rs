//! The web UI's default dark palette (`ui/src/routes/layout.css`, `.dark` over `:root`), as the
//! gpui-component theme every view reads its colors from. Never a color literal in a view.

use std::borrow::Cow;

use gpui::{px, App, Global, Hsla, Pixels, SharedString};
use gpui_component::{oklch, Theme, ThemeMode};

/// `--hue`: the tint of the default palette's neutrals.
const HUE: f32 = 326.;

/// `--font-sans` and `--font-heading`, the default theme's faces (`native/fonts.py`).
pub const SANS: &str = "Oxanium";
pub const HEADING: &str = "IBM Plex Sans";

/// `--radius` (0.45rem) and the steps Tailwind derives from it (`@theme inline` in layout.css).
// shortcut: the default theme's radius; presets with their own (Catppuccin 0.35rem) come with Settings (M3).
const RADIUS: f32 = 7.2;
pub fn radius_md() -> Pixels {
    px(RADIUS * 0.8)
}
pub fn radius_lg() -> Pixels {
    px(RADIUS)
}
pub fn radius_2xl() -> Pixels {
    px(RADIUS * 1.8)
}

/// Tokens the web UI has and gpui-component's palette does not.
pub struct Extra {
    /// `--card`: the player bar and the side panels.
    pub card: Hsla,
}

impl Global for Extra {}

pub fn extra(cx: &App) -> &Extra {
    cx.global::<Extra>()
}

fn alpha(c: Hsla, a: f32) -> Hsla {
    Hsla { a, ..c }
}

macro_rules! fonts {
    ($($file:literal),* $(,)?) => {
        [$(Cow::Borrowed(include_bytes!(concat!("../assets/fonts/", $file)).as_slice())),*]
    };
}

// shortcut: the default dark palette only; the presets, light mode and the hue slider come with
// Settings (M3).
pub fn apply(cx: &mut App) {
    let fonts = fonts!(
        "Oxanium-400.ttf",
        "Oxanium-500.ttf",
        "Oxanium-600.ttf",
        "Oxanium-700.ttf",
        "IBMPlexSans-600.ttf",
        "IBMPlexSans-700.ttf",
    );
    if let Err(e) = cx.text_system().add_fonts(fonts.into()) {
        tracing::warn!("bundled fonts not loaded, using the system's: {e}");
    }
    cx.set_global(Extra { card: oklch(0.212, 0.019, HUE) });
    Theme::change(ThemeMode::Dark, None, cx);
    Theme::update(cx, |theme| {
        theme.font_family = SharedString::from(SANS);
        let c = &mut theme.colors;
        c.background = oklch(0.145, 0.008, HUE);
        c.foreground = oklch(0.985, 0., 0.);
        c.popover = oklch(0.212, 0.019, HUE);
        c.popover_foreground = oklch(0.985, 0., 0.);
        c.primary = oklch(0.455, 0.188, 13.697);
        c.primary_foreground = oklch(0.969, 0.015, 12.422);
        c.secondary = oklch(0.274, 0.006, HUE);
        c.secondary_foreground = oklch(0.985, 0., 0.);
        c.muted = oklch(0.263, 0.024, HUE);
        c.muted_foreground = oklch(0.711, 0.019, HUE);
        c.accent = oklch(0.455, 0.188, 13.697);
        c.accent_foreground = oklch(0.969, 0.015, 12.422);
        c.danger = oklch(0.704, 0.191, 22.216);
        c.border = alpha(oklch(1., 0., 0.), 0.10);
        c.input = alpha(oklch(1., 0., 0.), 0.15);
        c.ring = oklch(0.542, 0.034, HUE);
        c.sidebar = oklch(0.21, 0.006, HUE);
        c.sidebar_foreground = oklch(0.985, 0., 0.);
        c.sidebar_primary = oklch(0.645, 0.246, 16.439);
        c.sidebar_primary_foreground = oklch(0.969, 0.015, 12.422);
        c.sidebar_accent = oklch(0.263, 0.024, HUE);
        c.sidebar_accent_foreground = oklch(0.985, 0., 0.);
        c.sidebar_border = alpha(oklch(1., 0., 0.), 0.10);
        c.caret = c.foreground;
        c.selection = alpha(c.primary, 0.35);
        c.list_hover = c.muted;
        c.list_active = c.muted;
    });
}
