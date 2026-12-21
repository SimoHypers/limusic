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
    ("Google Sans Variable", "Google Sans"),
];

/// The bundled faces by name, in the web's font list order (`FONTS` in theme.svelte.ts).
pub fn bundled_faces() -> impl Iterator<Item = &'static str> {
    FACES.iter().map(|(_, ours)| *ours)
}

// Starts at the default (0.45rem) so a configured zero stays zero.
static RADIUS: AtomicU32 = AtomicU32::new(7.2f32.to_bits());
static HEADING: RwLock<Option<SharedString>> = RwLock::new(None);

/// `--radius` and the steps the web UI derives from it (`@theme inline` in layout.css).
fn radius() -> f32 {
    f32::from_bits(RADIUS.load(Ordering::Relaxed)).max(0.)
}
pub fn radius_sm() -> Pixels {
    px(radius() * 0.6)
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
/// `rounded-4xl`: the web's dialogs.
pub fn radius_4xl() -> Pixels {
    px(radius() * 2.6)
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

/// Tailwind's `color/60`: scales the color's own alpha, so dark `--border` (white at 10%) at
/// `/60` stays a faint 6% rule instead of a bright 60% one.
fn alpha(c: Hsla, a: f32) -> Hsla {
    Hsla { a: c.a * a, ..c }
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

/// `oklch(L C H)` or `oklch(L C H / A%)`, with `var(--hue)` as `hue` and `var(--art-h)` as `art_h`.
fn color(value: &str, hue: f32, art_h: f32) -> Option<Hsla> {
    let inner = value.strip_prefix("oklch(")?.strip_suffix(')')?;
    let (lch, a) = match inner.split_once('/') {
        Some((lch, a)) => (lch, a.trim()),
        None => (inner, "100%"),
    };
    let num = |s: &str| match s {
        "var(--hue)" => Some(hue),
        "var(--art-h)" => Some(art_h),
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
pub(crate) fn face(value: &str) -> Option<&'static str> {
    let first = value.split(',').next()?.trim().trim_matches('\'');
    FACES.iter().find(|(css, _)| *css == first).map(|(_, ours)| *ours)
}

macro_rules! fonts {
    ($($file:literal),* $(,)?) => {
        [$(Cow::Borrowed(include_bytes!(concat!("../assets/fonts/", $file)).as_slice())),*]
    };
}

/// Each bundled family's bold face, which the lyrics also read glyph outlines from (their glow).
const BOLD: [(&str, &[u8]); 6] = [
    ("Oxanium", include_bytes!("../assets/fonts/Oxanium-700.ttf")),
    ("IBM Plex Sans", include_bytes!("../assets/fonts/IBMPlexSans-700.ttf")),
    ("Montserrat", include_bytes!("../assets/fonts/Montserrat-700.ttf")),
    ("Outfit", include_bytes!("../assets/fonts/Outfit-700.ttf")),
    ("DM Sans", include_bytes!("../assets/fonts/DMSans-700.ttf")),
    ("Google Sans", include_bytes!("../assets/fonts/GoogleSans-700.ttf")),
];

/// Each bundled family's semibold face: the background vocals' and readings' outlines.
const SEMIBOLD: [(&str, &[u8]); 6] = [
    ("Oxanium", include_bytes!("../assets/fonts/Oxanium-600.ttf")),
    ("IBM Plex Sans", include_bytes!("../assets/fonts/IBMPlexSans-600.ttf")),
    ("Montserrat", include_bytes!("../assets/fonts/Montserrat-600.ttf")),
    ("Outfit", include_bytes!("../assets/fonts/Outfit-600.ttf")),
    ("DM Sans", include_bytes!("../assets/fonts/DMSans-600.ttf")),
    ("Google Sans", include_bytes!("../assets/fonts/GoogleSans-600.ttf")),
];

/// The bundled faces of a weight, in the order a script the first one lacks falls back through.
fn outline_faces(weight: gpui::FontWeight) -> &'static [(&'static str, &'static [u8])] {
    if weight.0 >= 700. {
        &BOLD
    } else {
        &SEMIBOLD
    }
}

/// Whether `face` draws `letter` at all.
fn draws(face: &[u8], letter: char) -> bool {
    ttf_parser::Face::parse(face, 0).ok().and_then(|f| f.glyph_index(letter)).is_some()
}

/// The face a crest or a halo cuts `letter` from: `family`'s own when it draws that character, else
/// the bundled face that does (the first, IBM Plex Sans, draws every script the others lack).
/// Oxanium, Outfit, DM Sans and Google Sans carry no Cyrillic, so a heading set to one of them gave
/// no outline for a Cyrillic held note: the sweep left the letter clear and painted nothing over it.
pub fn outline_face(family: &str, weight: gpui::FontWeight, letter: char) -> &'static [u8] {
    let all = outline_faces(weight);
    let own = all.iter().find(|(f, _)| *f == family).unwrap_or(&all[1]).1;
    if draws(own, letter) {
        return own;
    }
    all.iter().map(|(_, face)| *face).find(|face| draws(face, letter)).unwrap_or(own)
}

/// Load the bundled faces. Once, at startup.
pub fn load_fonts(cx: &mut App) {
    let fonts = fonts!(
        "Oxanium-400.ttf",
        "Oxanium-500.ttf",
        "IBMPlexSans-400.ttf",
        "IBMPlexSans-500.ttf",
        "Montserrat-400.ttf",
        "Montserrat-500.ttf",
        "Outfit-400.ttf",
        "Outfit-500.ttf",
        "DMSans-400.ttf",
        "DMSans-500.ttf",
        "GoogleSans-400.ttf",
        "GoogleSans-500.ttf",
    );
    let bold = BOLD.iter().chain(&SEMIBOLD).map(|(_, b)| Cow::Borrowed(*b));
    if let Err(e) = cx.text_system().add_fonts(fonts.into_iter().chain(bold).collect()) {
        tracing::warn!("bundled fonts not loaded, using the system's: {e}");
    }
}

/// Font files the user loaded (Settings ▸ Appearance), copied into the data dir: the original can
/// be moved or deleted and the face stays. The folder is the list; nothing else records it.
pub(crate) fn fonts_dir() -> std::path::PathBuf {
    crate::data_dir().join("fonts")
}

/// The loaded files and the family each one adds, by family. Read by the font lists.
static USER_FONTS: RwLock<Vec<(String, std::path::PathBuf)>> = RwLock::new(Vec::new());

/// The family a font file adds, as the text system names it: the typographic family (16) when the
/// file has one, so "Inter Thin" files under "Inter", else the plain family (1). English first.
fn file_family(bytes: &[u8]) -> Option<String> {
    let face = ttf_parser::Face::parse(bytes, 0).ok()?;
    let id = |id: u16| {
        let names = || face.names().into_iter().filter(move |n| n.name_id == id);
        names()
            .find(|n| n.language() == ttf_parser::Language::English_UnitedStates)
            .and_then(|n| n.to_string())
            .or_else(|| names().find_map(|n| n.to_string()))
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
    };
    id(ttf_parser::name_id::TYPOGRAPHIC_FAMILY).or_else(|| id(ttf_parser::name_id::FAMILY))
}

/// The families the user loaded, each once, sorted.
pub fn user_families() -> Vec<String> {
    let mut out: Vec<String> = USER_FONTS.read().unwrap().iter().map(|(f, _)| f.clone()).collect();
    out.sort_by_key(|f| f.to_lowercase());
    out.dedup();
    out
}

/// The loaded files, with their families, sorted by family.
pub fn user_font_files() -> Vec<(String, std::path::PathBuf)> {
    let mut out = USER_FONTS.read().unwrap().clone();
    out.sort_by_key(|(f, p)| (f.to_lowercase(), p.clone()));
    out
}

/// Load the files in the fonts folder. Once, at startup, after the bundled faces.
pub fn load_user_fonts(cx: &mut App) {
    let Ok(dir) = std::fs::read_dir(fonts_dir()) else { return };
    let mut bytes = Vec::new();
    let mut list = USER_FONTS.write().unwrap();
    for path in dir.flatten().map(|e| e.path()) {
        let Ok(b) = std::fs::read(&path) else { continue };
        match file_family(&b) {
            Some(family) => {
                list.push((family, path));
                bytes.push(Cow::Owned(b));
            }
            None => tracing::warn!("{}: not a font, skipped", path.display()),
        }
    }
    if let Err(e) = cx.text_system().add_fonts(bytes) {
        tracing::warn!("loaded font files not loaded: {e}");
    }
}

/// Copy the font file at `path` into `dir` (the fonts folder), before the app starts: the family
/// it adds, or why it was refused. A file of that name already there is kept, and read.
pub(crate) fn adopt_font_file(
    path: &std::path::Path,
    dir: &std::path::Path,
) -> Result<String, String> {
    let name = path.file_name().ok_or_else(|| path.display().to_string())?;
    let copy = dir.join(name);
    let from = if copy.exists() { &copy } else { path };
    let bytes = std::fs::read(from).map_err(|e| format!("{}: {e}", path.display()))?;
    let family = file_family(&bytes).ok_or_else(|| format!("{}: not a font", path.display()))?;
    if !copy.exists() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        std::fs::write(&copy, &bytes).map_err(|e| e.to_string())?;
    }
    Ok(family)
}

/// Load the font file at `path`: copied into the fonts folder, then into the text system. The
/// family it adds, or why it was refused.
pub fn add_font_file(path: &std::path::Path, cx: &mut App) -> Result<String, String> {
    let name = path.file_name().ok_or_else(|| path.display().to_string())?;
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    // shortcut: no WOFF or WOFF2 (the web loads both); the text system reads TrueType and OpenType
    // only. Decode them here if anyone asks.
    let family = file_family(&bytes).ok_or_else(|| {
        crate::i18n::tf("toasts.font_not_a_font", &[("name", &name.to_string_lossy())])
    })?;
    let dir = fonts_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let copy = dir.join(name);
    if copy != path {
        std::fs::write(&copy, &bytes).map_err(|e| e.to_string())?;
    }
    cx.text_system().add_fonts(vec![Cow::Owned(bytes)]).map_err(|e| e.to_string())?;
    let mut list = USER_FONTS.write().unwrap();
    // The same file name again replaces the old copy.
    list.retain(|(_, p)| *p != copy);
    list.push((family.clone(), copy));
    Ok(family)
}

/// Forget a loaded file and delete its copy. The face stays drawable until the next launch: the
/// text system cannot drop a font. Its family, when no other file still adds it.
pub fn remove_font_file(path: &std::path::Path) -> Option<String> {
    if let Err(e) = std::fs::remove_file(path) {
        tracing::warn!("{}: not removed: {e}", path.display());
    }
    let mut list = USER_FONTS.write().unwrap();
    let i = list.iter().position(|(_, p)| p == path)?;
    let (family, _) = list.remove(i);
    (!list.iter().any(|(f, _)| *f == family)).then_some(family)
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

/// The user's own layer over a preset (`Custom` in theme.svelte.ts): `None` leaves the preset's.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Custom {
    /// `#rrggbb`: the primary and the hover wash.
    pub accent: Option<String>,
    /// 0..360: tints the default palette's neutrals (`--hue`).
    pub hue: Option<f32>,
    /// rem, as `--radius`.
    pub radius: Option<f32>,
    /// Family names; "System" or none is the preset's.
    pub sans: Option<String>,
    pub heading: Option<String>,
}

/// Where the custom layer is kept. Native keys: the web keeps its own in the webview's storage.
pub const ACCENT_KEY: &str = "native_accent";
pub const HUE_KEY: &str = "native_hue";
pub const RADIUS_KEY: &str = "native_radius";
pub const SANS_KEY: &str = "native_font_sans";
pub const HEADING_KEY: &str = "native_font_heading";
/// "Adapt colors to artwork" (`appearance.artworkAccent`), "1" or "0"; off unless set.
pub const ARTWORK_KEY: &str = "native_artwork_accent";

impl Custom {
    pub fn load(db: &limusic_core::db::Db) -> Self {
        let num = |k: &str| {
            db.get_setting(k).and_then(|v| v.parse::<f32>().ok()).filter(|v| v.is_finite())
        };
        let text = |k: &str| db.get_setting(k).filter(|v| !v.trim().is_empty());
        Custom {
            accent: text(ACCENT_KEY).filter(|h| parse_hex(h).is_some()),
            hue: num(HUE_KEY).map(|h| h.clamp(0., 360.)),
            radius: num(RADIUS_KEY).map(|r| r.clamp(0., 1.5)),
            sans: text(SANS_KEY),
            heading: text(HEADING_KEY),
        }
    }
}

/// `#rrggbb` as a colour.
pub fn parse_hex(hex: &str) -> Option<Hsla> {
    let h = hex.strip_prefix('#')?;
    if h.len() != 6 {
        return None;
    }
    let v = u32::from_str_radix(h, 16).ok()?;
    Some(gpui::rgb(v).into())
}

/// Perceived brightness of red, green and blue 0..1 (`brightness` in color.ts).
fn brightness([r, g, b]: [f32; 3]) -> f32 {
    (0.299 * r * r + 0.587 * g * g + 0.114 * b * b).sqrt()
}

/// Text on an accent fill: the web's `onAccent`, dark on a light colour.
pub fn on_accent(c: Hsla) -> Hsla {
    let rgb = gpui::Rgba::from(c);
    if brightness([rgb.r, rgb.g, rgb.b]) > 0.6 {
        oklch(0.205, 0., 0.)
    } else {
        oklch(0.985, 0., 0.)
    }
}

/// The colours, corner and faces a preview needs, for a preset in light or dark with a custom
/// layer on top: what [`apply`] would draw the app in.
pub struct Palette {
    pub background: Hsla,
    pub foreground: Hsla,
    pub card: Hsla,
    pub muted: Hsla,
    pub muted_foreground: Hsla,
    pub primary: Hsla,
    pub primary_foreground: Hsla,
    pub border: Hsla,
    pub sidebar: Hsla,
    pub sidebar_accent: Hsla,
    pub sidebar_border: Hsla,
    /// `--radius` in pixels.
    pub radius: f32,
    /// `--hue`: what tints the default palette's neutrals.
    pub hue: f32,
    pub sans: SharedString,
    pub heading: SharedString,
}

pub fn palette(preset: &str, dark: bool, custom: &Custom) -> Palette {
    let all = tokens(preset, dark);
    let get = |name: &str| all.iter().rev().find(|(n, _)| *n == name).map(|(_, v)| *v);
    let hue = custom.hue.or_else(|| get("hue").and_then(|h| h.parse().ok())).unwrap_or(326.);
    let c = |name: &str| get(name).and_then(|v| color(v, hue, hue)).unwrap_or_default();
    let accent = custom.accent.as_deref().and_then(parse_hex);
    let (sans, heading) = faces(&get, custom);
    Palette {
        background: c("background"),
        foreground: c("foreground"),
        card: c("card"),
        muted: c("muted"),
        muted_foreground: c("muted-foreground"),
        primary: accent.unwrap_or_else(|| c("primary")),
        primary_foreground: accent.map_or_else(|| c("primary-foreground"), on_accent),
        border: c("border"),
        sidebar: c("sidebar"),
        sidebar_accent: c("sidebar-accent"),
        sidebar_border: c("sidebar-border"),
        radius: rem(&get, custom) * 16.,
        hue,
        sans: sans.unwrap_or_else(|| SYSTEM_FACE.into()),
        heading,
    }
}

/// GPUI's name for the system's interface face.
const SYSTEM_FACE: &str = ".SystemUIFont";

/// `--radius` in rem: the custom one, else the preset's.
fn rem<'a>(get: &impl Fn(&str) -> Option<&'a str>, custom: &Custom) -> f32 {
    custom
        .radius
        .or_else(|| get("radius").and_then(|r| r.strip_suffix("rem")?.parse::<f32>().ok()))
        .unwrap_or(0.45)
}

/// The interface face (None: the system's) and the heading face, the custom ones over the
/// preset's. A heading the preset leaves out is the interface face.
fn faces<'a>(
    get: &impl Fn(&str) -> Option<&'a str>,
    custom: &Custom,
) -> (Option<SharedString>, SharedString) {
    let pick = |mine: &Option<String>, token: &str| {
        mine.as_deref().map_or_else(|| get(token).and_then(face).map(SharedString::from), family)
    };
    let sans = pick(&custom.sans, "font-sans");
    let heading = pick(&custom.heading, "font-heading")
        .or_else(|| sans.clone())
        .unwrap_or_else(|| SYSTEM_FACE.into());
    (sans, heading)
}

/// The bundled faces a preset names for its interface and headings, None for the system's: what
/// a font picker shows while no face of the user's own is set.
pub fn preset_faces(preset: &str) -> (Option<&'static str>, Option<&'static str>) {
    let all = tokens(preset, false);
    let get = |name: &str| all.iter().rev().find(|(n, _)| *n == name).map(|(_, v)| *v);
    (get("font-sans").and_then(face), get("font-heading").and_then(face))
}

/// A preset's own background and accent, for its chip.
pub fn swatch(preset: &str, dark: bool) -> (Hsla, Hsla) {
    let p = palette(preset, dark, &Custom::default());
    (p.background, p.primary)
}

/// A dot split corner to corner, `bg` above and `primary` below (the web's preset chips).
pub fn split_dot(bg: Hsla, primary: Hsla, side: Pixels, ring: Hsla) -> gpui::Div {
    use gpui::{linear_color_stop, linear_gradient, Styled as _};
    gpui::div()
        .size(side)
        .flex_none()
        .rounded_full()
        .border_1()
        .border_color(ring)
        .bg(linear_gradient(135., linear_color_stop(bg, 0.5), linear_color_stop(primary, 0.5)))
}

/// The storage bar's five kinds (`--storage-N`): fixed hues in every theme, a step apart in dark.
pub fn storage(dark: bool) -> Vec<Hsla> {
    let mut out = Vec::new();
    rule(":root", &mut out, CSS);
    if dark {
        rule(".dark", &mut out, CSS);
    }
    (1..=5)
        .filter_map(|i| {
            let name = format!("storage-{i}");
            out.iter().rev().find(|(n, _)| *n == name).and_then(|(_, v)| parse_hex(v))
        })
        .collect()
}

/// The saved preset, mode and custom layer, applied.
pub fn apply_saved(db: &limusic_core::db::Db, cx: &mut App) {
    let preset = db.get_setting(THEME_KEY).unwrap_or_else(|| "default".into());
    let dark = is_dark(db.get_setting(MODE_KEY).as_deref(), cx);
    *CUSTOM.write().unwrap() = Some(Custom::load(db));
    apply(&preset, dark, cx);
}

static CUSTOM: RwLock<Option<Custom>> = RwLock::new(None);

/// The playing cover's colour (red, green and blue 0..1) while "Adapt colors to artwork" is on and
/// the cover has one: `art` in theme.svelte.ts. Never saved; the next song replaces it.
static ART: RwLock<Option<[f32; 3]>> = RwLock::new(None);

/// Follow a cover's colour, or the theme's own with None. True when it changed: the caller applies
/// the theme again.
pub fn set_art(rgb: Option<[f32; 3]>) -> bool {
    let mut art = ART.write().unwrap();
    let changed = *art != rgb;
    *art = rgb;
    changed
}

/// The cover's colour pulled to the brightness the mode needs (`toAccent` in artcolor.ts): one that
/// reads on a light page is mud on a dark one (#137). Value gets there for most hues; one too dark
/// even at full value (a deep blue) gives up as little saturation as it must.
pub fn to_accent(rgb: [f32; 3], dark: bool) -> [f32; 3] {
    let (h, s, _) = rgb_hsv(rgb);
    let target = if dark { 0.65 } else { 0.39 };
    let at = |s: f32, v: f32| brightness(hsv_rgb(h, s, v));
    let mut s = s.clamp(0.45, 0.85);
    if at(s, 1.) < target {
        // s = 0 is white, always bright enough: bisect for the most colour that still reaches it.
        let (mut lo, mut hi) = (0., s);
        for _ in 0..12 {
            let mid = (lo + hi) / 2.;
            if at(mid, 1.) < target {
                hi = mid;
            } else {
                lo = mid;
            }
        }
        s = lo;
    }
    // Brightness is linear in value at a fixed hue and saturation.
    let full = at(s, 1.);
    hsv_rgb(h, s, if full > 0. { (target / full).min(1.) } else { 1. })
}

/// `h` in degrees, `s` and `v` 0..1, to red, green and blue 0..1.
pub fn hsv_rgb(h: f32, s: f32, v: f32) -> [f32; 3] {
    let f = |n: f32| {
        let k = (n + h / 60.).rem_euclid(6.);
        v - v * s * k.min(4. - k).clamp(0., 1.)
    };
    [f(5.), f(3.), f(1.)]
}

pub fn rgb_hsv([r, g, b]: [f32; 3]) -> (f32, f32, f32) {
    let max = r.max(g).max(b);
    let d = max - r.min(g).min(b);
    let h = if d == 0. {
        0.
    } else if max == r {
        60. * ((g - b) / d).rem_euclid(6.)
    } else if max == g {
        60. * ((b - r) / d + 2.)
    } else {
        60. * ((r - g) / d + 4.)
    };
    (h, if max == 0. { 0. } else { d / max }, max)
}

/// The custom layer applied now.
pub fn custom() -> Custom {
    CUSTOM.read().unwrap().clone().unwrap_or_default()
}

/// A family the user named: a bundled face by its name, else the system's by that name.
fn family(name: &str) -> Option<SharedString> {
    let name = name.trim().trim_matches('\'');
    (!name.is_empty() && name != "System").then(|| SharedString::from(name.to_owned()))
}

/// Draw everything in `preset`, light or dark. An unknown preset is the default one.
pub fn apply(preset: &str, dark: bool, cx: &mut App) {
    let preset = PRESETS.iter().find(|(id, _)| *id == preset).map_or("default", |(id, _)| id);
    let custom = custom();
    let art = *ART.read().unwrap();
    // AMOLED stays black in light mode, so the artwork's fills and accent stay in the dark band.
    let art_dark = dark || preset == "amoled";
    let mut all = tokens(preset, dark);
    if art.is_some() {
        // The artwork's fills over whichever preset (`.art-tint` in layout.css).
        let light = "html.art-tint:not(.dark):not(.theme-amoled)";
        rule(if art_dark { "html.art-tint.theme-amoled" } else { light }, &mut all, CSS);
    }
    let art_h = art.map_or(0., |a| rgb_hsv(a).0);
    let get = |name: &str| all.iter().rev().find(|(n, _)| *n == name).map(|(_, v)| *v);
    let hue = custom.hue.or_else(|| get("hue").and_then(|h| h.parse().ok())).unwrap_or(326.);
    let c = |name: &str| get(name).and_then(|v| color(v, hue, art_h)).unwrap_or_default();

    RADIUS.store((rem(&get, &custom) * 16.).to_bits(), Ordering::Relaxed);
    let (sans, heading) = faces(&get, &custom);
    *HEADING.write().unwrap() = Some(heading);
    // The custom accent replaces the primary and its hover wash (`setAccentVars`); the artwork's,
    // while it is on, replaces both.
    let accent = art
        .map(|a| {
            let [r, g, b] = to_accent(a, art_dark);
            gpui::Rgba { r, g, b, a: 1. }.into()
        })
        .or_else(|| custom.accent.as_deref().and_then(parse_hex));

    cx.set_global(Extra { card: c("card") });

    // Through the kit's own theme file, so every color its controls derive (button hovers, tab
    // bars, switches, the dialog overlay) follows ours. Setting `theme.colors` alone leaves those
    // at the kit's defaults.
    let (bg, fg, secondary, muted, input) =
        (c("background"), c("foreground"), c("secondary"), c("muted"), c("input"));
    let primary = accent.unwrap_or_else(|| c("primary"));
    let primary_fg = accent.map_or_else(|| c("primary-foreground"), on_accent);
    let wash = alpha(accent.unwrap_or_else(|| c("accent")), 0.1);
    let mut cfg = ThemeConfig::default();
    cfg.name = preset.into();
    cfg.mode = if dark { ThemeMode::Dark } else { ThemeMode::Light };
    cfg.font_family = Some(sans.unwrap_or_else(|| SYSTEM_FACE.into()));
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
        (&mut k.primary_foreground, primary_fg),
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
        // Centred over the player bar's card; `toast::show` sets the bottom margin from the card.
        theme.notification.placement = gpui::Anchor::BottomCenter;
        theme.notification.width = gpui::px(400.);
        // No 3 px halo round a focused control (maintainer, 2026-12-13): a field's border takes
        // the ring colour instead, and a borderless control shows its line on keyboard focus only.
        theme.focus_ring = false;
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
    // Only the dialogs travel on it: 6px of settle under their fade, the web's zoom-in-95 in a
    // shape GPUI can draw (it scales no element). Shorter steps visibly on whole pixels (D25).
    m.distance_short = gpui::rems(0.375);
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
    fn a_font_file_is_named_by_its_family() {
        // The bundled faces are renamed to these by fonts.py, as a loaded file would be named.
        for ((_, ours), face) in FACES.iter().zip(&SEMIBOLD) {
            assert_eq!(file_family(face.1).as_deref(), Some(*ours));
        }
        assert_eq!(file_family(b"not a font"), None);
    }

    #[test]
    fn alpha_scales_a_translucent_color() {
        let border = Hsla { h: 0., s: 0., l: 1., a: 0.1 };
        assert!((alpha(border, 0.6).a - 0.06).abs() < 1e-6);
    }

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
                    assert!(color(v, 326., 0.).is_some(), "{id} {name}: {v}");
                }
            }
        }
        assert_eq!(face("'Montserrat Variable', sans-serif"), Some("Montserrat"));
        assert_eq!(face("ui-sans-serif, system-ui"), None);
        let half = color("oklch(1 0 0 / 15%)", 0., 0.).unwrap();
        assert!((half.a - 0.15).abs() < 1e-6);
        // What `apply` hands the kit, the kit reads back.
        let back = gpui_component::try_parse_color(&hex(half)).unwrap();
        assert!((back.a - 0.15).abs() < 0.01 && back.l > 0.99);
    }

    #[test]
    fn artwork_fills_read_out_of_layout_css() {
        for sel in ["html.art-tint.theme-amoled", "html.art-tint:not(.dark):not(.theme-amoled)"] {
            let mut out = Vec::new();
            rule(sel, &mut out, CSS);
            let get = |name: &str| out.iter().find(|(n, _)| *n == name).map(|(_, v)| *v);
            for name in ["background", "card", "popover", "muted", "sidebar"] {
                let v = get(name).unwrap_or_else(|| panic!("{sel} {name}"));
                assert!(v.contains("var(--art-h)") && color(v, 0., 200.).is_some(), "{v}");
            }
        }
    }

    #[test]
    fn an_artwork_accent_lands_in_its_band_and_keeps_its_hue() {
        // A deep blue cannot reach the dark band at full value: it gives up saturation instead.
        for rgb in [[0.05, 0.1, 0.6], [0.9, 0.85, 0.1], [0.7, 0.1, 0.2]] {
            for (dark, target) in [(true, 0.65), (false, 0.39)] {
                let out = to_accent(rgb, dark);
                assert!((brightness(out) - target).abs() < 0.01, "{rgb:?} {dark}: {out:?}");
                let (h, s, _) = rgb_hsv(out);
                assert!((h - rgb_hsv(rgb).0).abs() < 1. && s > 0.2, "{rgb:?}: {out:?}");
            }
        }
    }

    /// Arabic reads from the right (#1018: GPUI's Windows layout drew every run left to right,
    /// so Arabic and Hebrew came out backwards). Not on macOS: CoreText lays it out there, was
    /// never affected, and this was not run on it.
    #[cfg(not(target_os = "macos"))]
    #[test]
    fn right_to_left_text_reads_from_the_right() {
        // Fonts that draw Arabic on a stock install and on the CI runners.
        let family = if cfg!(windows) { "Segoe UI" } else { "DejaVu Sans" };
        let text_system = gpui_platform::current_platform(true).text_system();
        let font_id = text_system.font_id(&gpui::font(family)).unwrap();
        let text = "\u{639}\u{631}\u{628}\u{64a} (Remix) 2026";
        let run = gpui::FontRun { len: text.len(), font_id };
        let layout = text_system.layout_line(text, px(16.), &[run]);
        let glyphs: Vec<_> = layout.runs.iter().flat_map(|run| &run.glyphs).collect();
        let x = |index| glyphs.iter().find(|glyph| glyph.index == index).unwrap().position.x;
        let (first, last, latin) = (0, text.find('\u{64a}').unwrap(), text.find('R').unwrap());
        assert!(x(first) > x(last), "{glyphs:?}");
        // Every glyph stays on the line and keeps its own character.
        assert!(glyphs.iter().all(|g| g.position.x >= px(0.) && g.position.x < layout.width));
        let mut indices: Vec<_> = glyphs.iter().map(|glyph| glyph.index).collect();
        indices.sort();
        indices.dedup();
        assert_eq!(indices.len(), text.chars().count(), "{glyphs:?}");
        // Windows keeps the paragraph left to right, as the web does without `dir="auto"`;
        // cosmic-text turns a line that opens in Arabic into a right-to-left one.
        if cfg!(windows) {
            assert!(x(first) < x(latin), "{glyphs:?}");
            assert!(glyphs.is_sorted_by_key(|glyph| glyph.position.x), "{glyphs:?}");
        } else {
            assert!(x(first) > x(latin), "{glyphs:?}");
        }
    }
}
