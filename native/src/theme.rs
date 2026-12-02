//! The web UI's themes (`ui/src/routes/layout.css`), as the gpui-component theme every view reads
//! its colors from. The presets are read out of layout.css itself, in its cascade order, so a
//! color changed there changes here on the next build. Never a color literal in a view.

use std::borrow::Cow;
use std::rc::Rc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::RwLock;

use gpui::{px, App, Global, Hsla, Pixels, SharedString};
use gpui_component::{oklch, Theme, ThemeConfig, ThemeMode};

const CSS: &str = include_str!("../../ui/src/routes/layout.css");

/// The presets the native app draws, in the web UI's picker order (`THEMES` in theme.svelte.ts).
/// The labels are names, the same in every language there too.
// shortcut: Material You is left out; its palette comes from the wallpaper (matugen), which needs
// the watcher the Tauri app runs.
pub const PRESETS: &[(&str, &str)] = &[
    ("default", "Default"),
    ("catppuccin", "Catppuccin"),
    ("tokyonight", "Tokyo Night"),
    ("caffeine", "Caffeine"),
    ("neon", "Neon"),
    ("breeze", "Breeze"),
    ("amoled", "AMOLED"),
];

/// The settings this app keeps its look under. The web UI keeps its own in the webview's storage,
/// where this app cannot read it, so the two pick their themes separately.
pub const THEME_KEY: &str = "native_theme";
pub const MODE_KEY: &str = "native_mode";

/// The faces the presets name, bundled by `native/fonts.py`.
const FACES: &[(&str, &str)] = &[
    ("Oxanium Variable", "Oxanium"),
    ("IBM Plex Sans Variable", "IBM Plex Sans"),
    ("Montserrat Variable", "Montserrat"),
    ("Outfit Variable", "Outfit"),
    ("DM Sans Variable", "DM Sans"),
];

static RADIUS: AtomicU32 = AtomicU32::new(0);
static HEADING: RwLock<Option<SharedString>> = RwLock::new(None);

/// `--radius` and the steps the web UI derives from it (`@theme inline` in layout.css).
fn radius() -> f32 {
    match f32::from_bits(RADIUS.load(Ordering::Relaxed)) {
        r if r > 0. => r,
        _ => 7.2,
    }
}
pub fn radius_md() -> Pixels {
    px(radius() * 0.8)
}
pub fn radius_lg() -> Pixels {
    px(radius())
}
pub fn radius_xl() -> Pixels {
    px(radius() * 1.4)
}
pub fn radius_2xl() -> Pixels {
    px(radius() * 1.8)
}

/// `--font-heading`: titles, lyrics, panel headers.
pub fn heading() -> SharedString {
    HEADING.read().unwrap().clone().unwrap_or_else(|| "IBM Plex Sans".into())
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

/// The `--name: value` lines of the rule whose selector is exactly `selector`, in order. A rule
/// can be split across two blocks with the same selector (`.dark` is): both count.
fn rule<'a>(selector: &str, out: &mut Vec<(&'a str, &'a str)>, css: &'a str) {
    let mut lines = css.lines();
    while let Some(line) = lines.next() {
        // `:root,` opens the default block on the line above `.theme-default {`.
        if line.trim_end() != format!("{selector} {{") {
            continue;
        }
        for line in lines.by_ref() {
            let line = line.trim();
            if line.starts_with('}') {
                break;
            }
            if let Some((name, value)) =
                line.strip_prefix("--").and_then(|l| l.trim_end_matches(';').split_once(':'))
            {
                out.push((name.trim(), value.trim()));
            }
        }
    }
}

/// Every token of `preset` in `dark` or light, in the order the CSS cascade applies them (a later
/// one wins): the default palette, `.dark`, the preset, the preset's dark block.
fn tokens(preset: &str, dark: bool) -> Vec<(&'static str, &'static str)> {
    let mut out = Vec::new();
    rule(".theme-default", &mut out, CSS);
    if dark {
        rule(".dark", &mut out, CSS);
    }
    if preset != "default" {
        rule(&format!(".theme-{preset}"), &mut out, CSS);
        if dark {
            rule(&format!(".dark.theme-{preset}"), &mut out, CSS);
        }
    }
    out
}

/// `oklch(L C H)` or `oklch(L C H / A%)`, with `var(--hue)` as `hue`.
fn color(value: &str, hue: f32) -> Option<Hsla> {
    let inner = value.strip_prefix("oklch(")?.strip_suffix(')')?;
    let (lch, a) = match inner.split_once('/') {
        Some((lch, a)) => (lch, a.trim()),
        None => (inner, "100%"),
    };
    let num = |s: &str| match s {
        "var(--hue)" => Some(hue),
        _ => s.parse::<f32>().ok(),
    };
    let mut parts = lch.split_whitespace();
    let (l, c, h) = (num(parts.next()?)?, num(parts.next()?)?, num(parts.next()?)?);
    let a = match a.strip_suffix('%') {
        Some(p) => p.parse::<f32>().ok()? / 100.,
        None => a.parse().ok()?,
    };
    Some(alpha(oklch(l, c, h), a))
}

/// The bundled face a `--font-*` value names first, or None for the system's.
fn face(value: &str) -> Option<&'static str> {
    let first = value.split(',').next()?.trim().trim_matches('\'');
    FACES.iter().find(|(css, _)| *css == first).map(|(_, ours)| *ours)
}

macro_rules! fonts {
    ($($file:literal),* $(,)?) => {
        [$(Cow::Borrowed(include_bytes!(concat!("../assets/fonts/", $file)).as_slice())),*]
    };
}

/// Load the bundled faces. Once, at startup.
pub fn load_fonts(cx: &mut App) {
    let fonts = fonts!(
        "Oxanium-400.ttf",
        "Oxanium-500.ttf",
        "Oxanium-600.ttf",
        "Oxanium-700.ttf",
        "IBMPlexSans-600.ttf",
        "IBMPlexSans-700.ttf",
        "Montserrat-400.ttf",
        "Montserrat-500.ttf",
        "Montserrat-600.ttf",
        "Montserrat-700.ttf",
        "Outfit-400.ttf",
        "Outfit-500.ttf",
        "Outfit-600.ttf",
        "Outfit-700.ttf",
        "DMSans-400.ttf",
        "DMSans-500.ttf",
        "DMSans-600.ttf",
        "DMSans-700.ttf",
    );
    if let Err(e) = cx.text_system().add_fonts(fonts.into()) {
        tracing::warn!("bundled fonts not loaded, using the system's: {e}");
    }
}

/// Whether `mode` (the `native_mode` setting) means dark. Dark unless set to light, as the web UI
/// starts: "system" asks the window's appearance.
pub fn is_dark(mode: Option<&str>, cx: &App) -> bool {
    match mode {
        Some("light") => false,
        Some("system") => !matches!(
            cx.window_appearance(),
            gpui::WindowAppearance::Light | gpui::WindowAppearance::VibrantLight
        ),
        _ => true,
    }
}

/// Draw everything in `preset`, light or dark. An unknown preset is the default one.
pub fn apply(preset: &str, dark: bool, cx: &mut App) {
    let preset = PRESETS.iter().find(|(id, _)| *id == preset).map_or("default", |(id, _)| id);
    let all = tokens(preset, dark);
    let get = |name: &str| all.iter().rev().find(|(n, _)| *n == name).map(|(_, v)| *v);
    let hue = get("hue").and_then(|h| h.parse().ok()).unwrap_or(326.);
    let c = |name: &str| get(name).and_then(|v| color(v, hue)).unwrap_or_default();

    let rem = get("radius").and_then(|r| r.strip_suffix("rem")?.parse::<f32>().ok());
    RADIUS.store((rem.unwrap_or(0.45) * 16.).to_bits(), Ordering::Relaxed);
    let sans = get("font-sans").and_then(face);
    let heading = get("font-heading").and_then(face);
    *HEADING.write().unwrap() = Some(heading.or(sans).unwrap_or(".SystemUIFont").into());

    cx.set_global(Extra { card: c("card") });

    // Through the kit's own theme file, so every color its controls derive (button hovers, tab
    // bars, switches, the dialog overlay) follows ours. Setting `theme.colors` alone leaves those
    // at the kit's defaults.
    let (bg, fg, primary, secondary, muted, input) =
        (c("background"), c("foreground"), c("primary"), c("secondary"), c("muted"), c("input"));
    let wash = alpha(c("accent"), 0.1);
    let mut cfg = ThemeConfig::default();
    cfg.name = preset.into();
    cfg.mode = if dark { ThemeMode::Dark } else { ThemeMode::Light };
    cfg.font_family = Some(sans.unwrap_or(".SystemUIFont").into());
    let k = &mut cfg.colors;
    for (field, value) in [
        (&mut k.background, bg),
        (&mut k.foreground, fg),
        (&mut k.border, c("border")),
        (&mut k.input, input),
        (&mut k.ring, c("ring")),
        (&mut k.caret, fg),
        (&mut k.selection, alpha(primary, 0.35)),
        (&mut k.primary, primary),
        (&mut k.primary_foreground, c("primary-foreground")),
        // shadcn's `hover:bg-primary/80` and `hover:bg-secondary/80`.
        (&mut k.primary_hover, bg.blend(alpha(primary, 0.8))),
        (&mut k.secondary, secondary),
        (&mut k.secondary_foreground, c("secondary-foreground")),
        (&mut k.secondary_hover, bg.blend(alpha(secondary, 0.8))),
        (&mut k.muted, muted),
        (&mut k.muted_foreground, c("muted-foreground")),
        // `accent` is the web UI's hover wash, `bg-accent/10` with the text left as it is: rows,
        // cards and the kit's menu items all hover with it.
        (&mut k.accent, wash),
        (&mut k.accent_foreground, fg),
        (&mut k.list_hover, wash),
        (&mut k.list_active, wash),
        (&mut k.danger, c("destructive")),
        // The web UI's toast icons: success in primary, a notice in muted text.
        (&mut k.success, primary),
        (&mut k.info, c("muted-foreground")),
        (&mut k.popover, c("popover")),
        (&mut k.popover_foreground, c("popover-foreground")),
        // shadcn's Tabs: a muted track, the open tab on the background, the others dimmed.
        (&mut k.tab_bar_segmented, muted),
        // `text-foreground/60`, in dark `text-muted-foreground`.
        (&mut k.tab_foreground, if dark { c("muted-foreground") } else { alpha(fg, 0.6) }),
        (&mut k.tab_active_foreground, fg),
        // shadcn's Switch is `bg-input` until it is on; its Dialog overlay is `bg-black/80`.
        (&mut k.switch, input),
        (&mut k.overlay, Hsla { h: 0., s: 0., l: 0., a: 0.8 }),
        (&mut k.sidebar, c("sidebar")),
        (&mut k.sidebar_foreground, c("sidebar-foreground")),
        (&mut k.sidebar_primary, c("sidebar-primary")),
        (&mut k.sidebar_primary_foreground, c("sidebar-primary-foreground")),
        (&mut k.sidebar_accent, c("sidebar-accent")),
        (&mut k.sidebar_accent_foreground, c("sidebar-accent-foreground")),
        (&mut k.sidebar_border, c("sidebar-border")),
        // `Titlebar.svelte`: the page's background over a faint rule.
        (&mut k.title_bar, bg),
        (&mut k.title_bar_border, alpha(c("border"), 0.6)),
    ] {
        *field = Some(hex(value));
    }
    Theme::update(cx, |theme| {
        theme.apply_config(&Rc::new(cfg));
        // The config takes whole pixels; the web UI's steps are fractional.
        theme.radius = radius_md();
        theme.radius_lg = radius_lg();
        // The web UI's toast: centred, `bottom-40` above the player bar.
        theme.notification.placement = gpui::Anchor::BottomCenter;
        theme.notification.margins.bottom = gpui::px(160.);
        motion(&mut theme.motion);
    });
}

/// The web UI's timings for the kit's controls and the app's transitions (`ui::motion`): Svelte's
/// `fade` 150 / `fly` 220 / the player's 320 ms, its `cubicOut` both ways (Svelte runs an outro as
/// `1 - cubicOut(t)`, so leaving decelerates too), layout.css's `cubic-bezier(0.2, 0, 0, 1)` for
/// moves. The kit's springs (tab indicator, switch) stay its own.
fn motion(m: &mut gpui_component::theme::MotionTokens) {
    use std::time::Duration;
    let curve = |a, b, c, d| gpui_base::Easing::cubic_bezier(a, b, c, d).expect("a valid curve");
    m.duration_fast = Duration::from_millis(150);
    m.duration_normal = Duration::from_millis(220);
    m.duration_slow = Duration::from_millis(320);
    m.easing_enter = curve(0.33, 1., 0.68, 1.);
    m.easing_exit = curve(0.33, 1., 0.68, 1.);
    m.easing_move = curve(0.2, 0., 0., 1.);
}

/// `#rrggbbaa`, the form the kit's theme file reads.
fn hex(c: Hsla) -> SharedString {
    let c = gpui::Rgba::from(c);
    let b = |v: f32| (v.clamp(0., 1.) * 255.).round() as u8;
    format!("#{:02x}{:02x}{:02x}{:02x}", b(c.r), b(c.g), b(c.b), b(c.a)).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_read_out_of_layout_css() {
        let get = |preset: &str, dark: bool, name: &str| {
            tokens(preset, dark).iter().rev().find(|(n, _)| *n == name).map(|(_, v)| *v)
        };
        assert_eq!(get("default", true, "background"), Some("oklch(0.145 0.008 var(--hue))"));
        assert_eq!(get("default", false, "background"), Some("oklch(1 0 0)"));
        assert_eq!(get("default", true, "border"), Some("oklch(1 0 0 / 10%)"));
        assert_eq!(get("catppuccin", true, "radius"), Some("0.35rem"));
        // A preset's light block overrides `.dark` where its dark block says nothing (the cascade).
        assert_ne!(get("catppuccin", true, "background"), get("default", true, "background"));
        for (id, _) in PRESETS {
            for dark in [false, true] {
                for name in ["background", "foreground", "card", "primary", "muted", "border"] {
                    let v = get(id, dark, name).unwrap_or_else(|| panic!("{id} {name}"));
                    assert!(color(v, 326.).is_some(), "{id} {name}: {v}");
                }
            }
        }
        assert_eq!(face("'Montserrat Variable', sans-serif"), Some("Montserrat"));
        assert_eq!(face("ui-sans-serif, system-ui"), None);
        let half = color("oklch(1 0 0 / 15%)", 0.).unwrap();
        assert!((half.a - 0.15).abs() < 1e-6);
        // What `apply` hands the kit, the kit reads back.
        let back = gpui_component::try_parse_color(&hex(half)).unwrap();
        assert!((back.a - 0.15).abs() < 0.01 && back.l > 0.99);
    }
}
