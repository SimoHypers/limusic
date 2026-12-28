//! The themes (`theme.css`), as the gpui-component theme every view reads its colors from. The
//! presets are read out of that file in cascade order, so a color changed there changes here on the
//! next build. Never a color literal in a view.

use std::borrow::Cow;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{LazyLock, RwLock};

use gpui::{px, App, Global, Hsla, Pixels, SharedString};
use gpui_component::{oklch, Theme, ThemeConfig, ThemeMode};

const CSS: &str = include_str!("theme.css");

/// The presets the native app draws, in the web UI's picker order (`THEMES` in theme.svelte.ts).
/// The labels are names, the same in every language there too.
pub const PRESETS: &[(&str, &str)] = &[
    ("default", "Default"),
    ("catppuccin", "Catppuccin"),
    ("tokyonight", "Tokyo Night"),
    ("caffeine", "Caffeine"),
    ("neon", "Neon"),
    ("breeze", "Breeze"),
    ("amoled", "AMOLED"),
    ("material", "Material You"),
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
    /// Material You is on: the shell draws its frame and pill shapes (`.theme-material` rules).
    pub material: bool,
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

/// The hover wash of rows, cards and menu items: a tenth of the accent over `bg`. The neutral presets
/// (AMOLED, Caffeine, Breeze) have one so near their background that a tenth of it cannot be seen;
/// the text's colour washes there.
fn hover_wash(accent: Hsla, bg: Hsla, fg: Hsla) -> Hsla {
    let (a, b) = (accent.to_rgb(), bg.to_rgb());
    let apart = (a.r - b.r).abs().max((a.g - b.g).abs()).max((a.b - b.b).abs());
    alpha(if apart < 0.2 { fg } else { accent }, 0.1)
}

/// A `--name: value` pair of theme.css.
type Token = (&'static str, &'static str);

/// The `--name: value` lines of every rule in theme.css, in order, by its exact selector. A rule
/// can be split across two blocks with the same selector (`.dark` is): both count. Read once: the
/// file is part of the build, and the Appearance page asks for every preset each time it draws.
static RULES: LazyLock<HashMap<&'static str, Vec<Token>>> = LazyLock::new(|| {
    let mut rules: HashMap<_, Vec<Token>> = HashMap::new();
    let mut lines = CSS.lines();
    while let Some(line) = lines.next() {
        let Some(selector) = line.trim_end().strip_suffix(" {") else { continue };
        // A copy of the iterator, so a rule nested in this one is read too.
        let block = lines.clone().map(str::trim).take_while(|line| !line.starts_with('}'));
        rules.entry(selector).or_default().extend(block.filter_map(|line| {
            let (name, value) = line.strip_prefix("--")?.trim_end_matches(';').split_once(':')?;
            Some((name.trim(), value.trim()))
        }));
    }
    rules
});

/// The tokens of the rule whose selector is exactly `selector`.
fn rule(selector: &str) -> &'static [Token] {
    RULES.get(selector).map_or(&[], Vec::as_slice)
}

/// Every token of `preset` in `dark` or light, in the order the CSS cascade applies them (a later
/// one wins): the default palette, `.dark`, the preset, the preset's dark block.
fn tokens(preset: &str, dark: bool) -> Vec<Token> {
    let mut out = rule(".theme-default").to_vec();
    if dark {
        out.extend(rule(".dark"));
    }
    if preset != "default" {
        out.extend(rule(&format!(".theme-{preset}")));
        if dark {
            out.extend(rule(&format!(".dark.theme-{preset}")));
        }
    }
    out
}

/// What a preset's values read: its tokens, and the numbers the app sets over them, as
/// theme.svelte.ts sets inline vars (the hue, the artwork's hue, Material You's seed).
struct Vars<'a> {
    tokens: &'a [(&'a str, &'a str)],
    set: &'a [(&'static str, f32)],
}

impl Vars<'_> {
    /// The last value of `name` in cascade order.
    fn token(&self, name: &str) -> Option<&str> {
        self.tokens.iter().rev().find(|(n, _)| *n == name).map(|(_, v)| *v)
    }

    /// A number: a literal, `var(--x)` or `var(--x, fallback)`, or `calc(a op b)`.
    fn num(&self, s: &str) -> Option<f32> {
        let s = s.trim();
        if let Some(e) = s.strip_prefix("calc(").and_then(|e| e.strip_suffix(')')) {
            let [a, op, b] = words(e)[..] else { return None };
            let (a, b) = (self.num(a)?, self.num(b)?);
            return match op {
                "*" => Some(a * b),
                "+" => Some(a + b),
                "-" => Some(a - b),
                _ => None,
            };
        }
        if let Some(v) = s.strip_prefix("var(--").and_then(|v| v.strip_suffix(')')) {
            let (name, fallback) = v.split_once(',').map_or((v, None), |(n, f)| (n, Some(f)));
            let name = name.trim();
            return self
                .set
                .iter()
                .find(|(n, _)| *n == name)
                .map(|(_, v)| *v)
                .or_else(|| self.num(self.token(name)?))
                .or_else(|| self.num(fallback?));
        }
        s.parse().ok()
    }

    /// The colour token `name`.
    fn color(&self, name: &str) -> Option<Hsla> {
        let v = self.token(name)?;
        match v.strip_prefix("var(--").and_then(|v| v.strip_suffix(')')) {
            Some(other) => self.color(other),
            None => color(v, self),
        }
    }
}

/// `s` split on whitespace outside parentheses: `0.4955 calc(0.135 * var(--m3-c)) 294` is three.
fn words(s: &str) -> Vec<&str> {
    let (mut out, mut depth, mut start) = (Vec::new(), 0, None);
    for (i, ch) in s.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => depth -= 1,
            _ => {}
        }
        match (ch.is_whitespace() && depth == 0, start) {
            (true, Some(st)) => {
                out.push(&s[st..i]);
                start = None;
            }
            (false, None) => start = Some(i),
            _ => {}
        }
    }
    out.extend(start.map(|st| &s[st..]));
    out
}

/// `oklch(L C H)` or `oklch(L C H / A%)`, each part a number `vars` reads.
fn color(value: &str, vars: &Vars) -> Option<Hsla> {
    let inner = value.strip_prefix("oklch(")?.strip_suffix(')')?;
    let parts = words(inner);
    let (lch, a) = match parts.iter().position(|p| *p == "/") {
        Some(i) => (&parts[..i], parts.get(i + 1)?.trim()),
        None => (&parts[..], "100%"),
    };
    let [l, c, h] = lch else { return None };
    let (l, c, h) = (vars.num(l)?, vars.num(c)?, vars.num(h)?);
    let a = match a.strip_suffix('%') {
        Some(p) => p.parse::<f32>().ok()? / 100.,
        None => a.parse().ok()?,
    };
    Some(alpha(oklch(l, c, h), a))
}

/// A colour (red, green and blue 0..1) in OKLab: lightness, and its two axes of hue.
fn oklab([r, g, b]: [f32; 3]) -> [f32; 3] {
    let lin = |v: f32| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
    let (r, g, b) = (lin(r), lin(g), lin(b));
    let l = (0.412_221_47 * r + 0.536_332_55 * g + 0.051_445_99 * b).cbrt();
    let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
    let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();
    [
        0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
        1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
        0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
    ]
}

/// A wallpaper palette's colours by token name (`background`, `primary`), for one mode.
type Paper = HashMap<String, Hsla>;

/// The palette Matugen, wallust or pywal made from the wallpaper, light then dark, while the
/// switch is on and its file has one (`ui::wallpaper`). It wins over the preset, the accent and the
/// artwork.
static PAPER: RwLock<Option<[Paper; 2]>> = RwLock::new(None);

/// Draw the app in the palette `css` holds, or in the theme's own colours with None. False when
/// there is no colour in it. The caller applies the theme again.
pub fn set_paper(css: Option<&str>) -> bool {
    let paper = css.map(read_paper).filter(|p| p.iter().any(|mode| !mode.is_empty()));
    let any = paper.is_some();
    *PAPER.write().unwrap() = paper;
    any
}

/// Whether a wallpaper palette colours the app now.
pub fn has_paper() -> bool {
    PAPER.read().unwrap().is_some()
}

/// The palette's colours in `css`: the custom properties of its `html.matugen-theme` rules, for
/// both modes, and of its `.dark` ones, for dark. Any tool or hand can write the file, so whatever
/// does not read as a colour is left out and the preset's own shows there.
fn read_paper(css: &str) -> [Paper; 2] {
    let mut css = css.to_owned();
    while let Some(from) = css.find("/*") {
        let to = css[from..].find("*/").map_or(css.len(), |n| from + n + 2);
        css.replace_range(from..to, " ");
    }
    let (mut light, mut dark, mut dark_only) = (Vec::new(), Vec::new(), Vec::new());
    for rule in css.split('}') {
        let Some((head, body)) = rule.rsplit_once('{') else { continue };
        let tokens = || {
            body.split(';').filter_map(|line| {
                let (name, value) = line.trim().strip_prefix("--")?.split_once(':')?;
                Some((name.trim(), value.trim()))
            })
        };
        for selector in head.rsplit('{').next().unwrap_or(head).split(',') {
            if !selector.contains(".matugen-theme") {
                continue;
            }
            if selector.contains(":not(.dark)") {
                light.extend(tokens());
            } else if selector.contains(".dark") {
                dark_only.extend(tokens());
            } else {
                light.extend(tokens());
                dark.extend(tokens());
            }
        }
    }
    dark.extend(dark_only);
    [light, dark].map(|tokens| {
        let read = |(name, value): &(&str, &str)| {
            Some(((*name).to_owned(), css_color(value, &tokens, 0)?))
        };
        tokens.iter().filter_map(read).collect()
    })
}

/// A colour as the palette tools write one: `#rgb` to `#rrggbbaa`, `rgb()`, `oklch()`, a
/// `color-mix()` of two (mixed in OKLab, whichever space it names) or another token.
fn css_color(value: &str, tokens: &[(&str, &str)], depth: u8) -> Option<Hsla> {
    let value = value.trim();
    // Tokens that name each other in a ring end here.
    if depth > 8 {
        return None;
    }
    let args = |name: &str| value.strip_prefix(name)?.strip_suffix(')');
    if let Some(name) = args("var(--") {
        let (_, value) = tokens.iter().rev().find(|(n, _)| *n == name.trim())?;
        return css_color(value, tokens, depth + 1);
    }
    if let Some(mix) = args("color-mix(") {
        let [_, a, b] = commas(mix)[..] else { return None };
        // `<colour> 30%`, `30% <colour>` or the colour alone.
        let part = |s: &str| {
            let percent = |w: &&str| w.strip_suffix('%').and_then(|p| p.parse::<f32>().ok());
            let parts = words(s);
            let share = parts.iter().find_map(percent);
            let colour = parts.iter().find(|w| percent(w).is_none())?;
            Some((css_color(colour, tokens, depth + 1)?, share.map(|p| p / 100.)))
        };
        let ((a, x), (b, y)) = (part(a)?, part(b)?);
        let (x, y) = match (x, y) {
            (Some(x), Some(y)) if x + y <= 0. => return None,
            (Some(x), Some(y)) => (x, y),
            (Some(x), None) => (x, 1. - x),
            (None, Some(y)) => (1. - y, y),
            (None, None) => (0.5, 0.5),
        };
        let t = (y / (x + y)).clamp(0., 1.);
        // Shares short of 100% leave the rest see-through.
        let whole = (x + y).min(1.);
        let lab = |c: Hsla| {
            let c = gpui::Rgba::from(c);
            oklab([c.r, c.g, c.b])
        };
        let (p, q) = (lab(a), lab(b));
        // Each weighs as much as it shows, so a clear black doesn't grey the other.
        let (pa, qa) = (a.a * (1. - t), b.a * t);
        let all = (pa + qa).max(f32::EPSILON);
        let [l, u, v] = [0, 1, 2].map(|i| (p[i] * pa + q[i] * qa) / all);
        let hue = v.atan2(u).to_degrees().rem_euclid(360.);
        return Some(alpha(oklch(l, u.hypot(v), hue), (pa + qa) * whole));
    }
    if let Some(parts) = args("rgb(").or_else(|| args("rgba(")) {
        let n: Vec<f32> = parts
            .split(|c: char| c == ',' || c == '/' || c.is_whitespace())
            .filter(|p| !p.is_empty())
            .enumerate()
            .map(|(i, p)| match p.strip_suffix('%') {
                Some(p) => p.parse::<f32>().ok().map(|p| p / 100.),
                None => p.parse::<f32>().ok().map(|p| if i < 3 { p / 255. } else { p }),
            })
            .collect::<Option<_>>()?;
        let (rgb, a) = match n[..] {
            [r, g, b] => ([r, g, b], 1.),
            [r, g, b, a] => ([r, g, b], a),
            _ => return None,
        };
        let [r, g, b] = rgb.map(|v| v.clamp(0., 1.));
        return Some(gpui::Rgba { r, g, b, a: a.clamp(0., 1.) }.into());
    }
    if value.starts_with('#') {
        return gpui::Rgba::try_from(value).ok().map(Hsla::from);
    }
    color(value, &Vars { tokens: &[], set: &[] })
}

/// `s` split on the commas outside its parentheses.
fn commas(s: &str) -> Vec<&str> {
    let (mut out, mut depth, mut start) = (Vec::new(), 0, 0);
    for (i, ch) in s.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => depth -= 1,
            ',' if depth == 0 => {
                out.push(&s[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(&s[start..]);
    out
}

/// Material You's seed from a colour (red, green and blue 0..1): its OKLCH hue, and the chroma its
/// primary is drawn at against the preset's own (`m3Seed`, `hexToOklch`). A grey keeps the violet.
pub fn m3_seed([r, g, b]: [f32; 3]) -> (f32, f32) {
    let [_, ok_a, ok_b] = oklab([r, g, b]);
    let c = ok_a.hypot(ok_b);
    let h = if c < 0.004 { 294. } else { ok_b.atan2(ok_a).to_degrees().rem_euclid(360.) };
    (h, (c / 0.1305).clamp(0.15, 1.35))
}

/// The numbers theme.svelte.ts sets inline over `preset` (`apply`): the hue, the artwork's hue,
/// and in Material You the seed, from the artwork's colour while it is on, else the custom accent.
/// The artwork's seed also takes the hue; the accent's only while no hue of the user's is set.
fn inline(
    preset: &str,
    token_hue: Option<f32>,
    custom: &Custom,
    art: Option<[f32; 3]>,
) -> Vec<(&'static str, f32)> {
    let rgb = |c: Hsla| {
        let c = gpui::Rgba::from(c);
        [c.r, c.g, c.b]
    };
    let seed = (preset == "material")
        .then(|| art.or_else(|| custom.accent.as_deref().and_then(parse_hex).map(rgb)))
        .flatten()
        .map(m3_seed);
    let hue = match seed {
        Some((h, _)) if art.is_some() || custom.hue.is_none() => h,
        _ => custom.hue.or(token_hue).unwrap_or(326.),
    };
    let mut set = vec![("hue", hue), ("art-h", art.map_or(0., |a| rgb_hsv(a).0))];
    if let Some((h, c)) = seed {
        set.extend([("m3-seed-h", h), ("m3-c", c)]);
    }
    set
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

/// The face a crest cuts `letter` from: `family`'s own when it draws that character, else
/// the bundled face that does (the first, IBM Plex Sans, draws every script the others lack).
/// Oxanium, Outfit, DM Sans and Google Sans carry no Cyrillic, so a heading set to one of them gave
/// no outline for a Cyrillic held note: the sweep left the letter clear and painted nothing over it.
/// None for a font of the listener's own or the system's: cut from a bundled one, a held note
/// changed font while it was sung.
pub fn outline_face(family: &str, weight: gpui::FontWeight, letter: char) -> Option<&'static [u8]> {
    let all = outline_faces(weight);
    let own = all.iter().find(|(f, _)| *f == family)?.1;
    if draws(own, letter) {
        return Some(own);
    }
    Some(all.iter().map(|(_, face)| *face).find(|face| draws(face, letter)).unwrap_or(own))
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
    /// Material 3 scheme variant (`tonal_spot` when unset).
    pub material_scheme: Option<crate::m3::Variant>,
}

/// Where the custom layer is kept. Native keys: the web keeps its own in the webview's storage.
pub const ACCENT_KEY: &str = "native_accent";
pub const HUE_KEY: &str = "native_hue";
pub const RADIUS_KEY: &str = "native_radius";
pub const SANS_KEY: &str = "native_font_sans";
pub const HEADING_KEY: &str = "native_font_heading";
pub const MATERIAL_SCHEME_KEY: &str = "native_material_scheme";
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
            material_scheme: text(MATERIAL_SCHEME_KEY).and_then(|s| crate::m3::Variant::parse(&s)),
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

impl Palette {
    /// These colours under the wallpaper's, while it has the app (`set_paper`).
    pub fn over_paper(mut self, dark: bool) -> Self {
        let paper = PAPER.read().unwrap();
        let Some(paper) = paper.as_ref().map(|p| &p[usize::from(dark)]) else { return self };
        for (field, name) in [
            (&mut self.background, "background"),
            (&mut self.foreground, "foreground"),
            (&mut self.card, "card"),
            (&mut self.muted, "muted"),
            (&mut self.muted_foreground, "muted-foreground"),
            (&mut self.primary, "primary"),
            (&mut self.primary_foreground, "primary-foreground"),
            (&mut self.border, "border"),
            (&mut self.sidebar, "sidebar"),
            (&mut self.sidebar_accent, "sidebar-accent"),
            (&mut self.sidebar_border, "sidebar-border"),
        ] {
            if let Some(c) = paper.get(name) {
                *field = *c;
            }
        }
        self
    }
}

fn m3_scheme(custom: &Custom, art: Option<[f32; 3]>, dark: bool) -> crate::m3::Scheme {
    let rgb = |c: Hsla| {
        let c = gpui::Rgba::from(c);
        [c.r, c.g, c.b]
    };
    let seed = if let Some(a) = art {
        crate::m3::Seed::from_rgb(a)
    } else if let Some(h) = custom.hue {
        crate::m3::Seed::from_hue(h as f64)
    } else if let Some(c) = custom.accent.as_deref().and_then(parse_hex) {
        crate::m3::Seed::from_rgb(rgb(c))
    } else {
        crate::m3::Seed::default()
    };
    crate::m3::scheme(seed, custom.material_scheme.unwrap_or_default(), dark)
}

pub fn palette(preset: &str, dark: bool, custom: &Custom) -> Palette {
    let all = tokens(preset, dark);
    let get = |name: &str| all.iter().rev().find(|(n, _)| *n == name).map(|(_, v)| *v);
    let (sans, heading) = faces(&get, custom);
    if preset == "material" {
        let s = m3_scheme(custom, None, dark);
        return Palette {
            background: s.surface,
            foreground: s.on_surface,
            card: s.surface_container,
            muted: s.surface_container_highest,
            muted_foreground: s.on_surface_variant,
            primary: s.primary,
            primary_foreground: s.on_primary,
            border: s.outline_variant,
            sidebar: s.surface_container_low,
            sidebar_accent: s.surface_container_high,
            sidebar_border: s.outline_variant,
            radius: rem(&get, custom) * 16.,
            hue: s.hue,
            sans: sans.unwrap_or_else(|| SYSTEM_FACE.into()),
            heading,
        };
    }
    let set = inline(preset, get("hue").and_then(|h| h.parse().ok()), custom, None);
    let vars = Vars { tokens: &all, set: &set };
    let c = |name: &str| vars.color(name).unwrap_or_default();
    let accent = custom.accent.as_deref().and_then(parse_hex);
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
        hue: vars.num("var(--hue)").unwrap_or(326.),
        sans: sans.unwrap_or_else(|| SYSTEM_FACE.into()),
        heading,
    }
}

/// The system's face in the font lists, kept under this name ([`family`] reads it).
pub const SYSTEM: &str = "System";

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

/// A Material 3 variant's background and accent for the current seed, for its chip.
pub fn m3_swatch(variant: crate::m3::Variant, custom: &Custom, dark: bool) -> (Hsla, Hsla) {
    let s = m3_scheme(&Custom { material_scheme: Some(variant), ..custom.clone() }, None, dark);
    (s.surface, s.primary)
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
    let mut out = rule(":root").to_vec();
    if dark {
        out.extend(rule(".dark"));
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

/// Light to dark and back, kept.
pub fn flip(db: &limusic_core::db::Db, cx: &mut App) {
    db.set_setting(MODE_KEY, if Theme::global(cx).is_dark() { "light" } else { "dark" });
    apply_saved(db, cx);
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
    (!name.is_empty() && name != SYSTEM).then(|| SharedString::from(name.to_owned()))
}

/// Draw everything in `preset`, light or dark. An unknown preset is the default one.
pub fn apply(preset: &str, dark: bool, cx: &mut App) {
    let preset = PRESETS.iter().find(|(id, _)| *id == preset).map_or("default", |(id, _)| id);
    let mut custom = custom();
    let mut art = *ART.read().unwrap();
    let paper = PAPER.read().unwrap();
    let paper = paper.as_ref().map(|p| &p[usize::from(dark)]);
    let mut dark = dark;
    if let Some(paper) = paper {
        // The wallpaper's palette brings its own accent.
        (art, custom.accent) = (None, None);
        // wallust and pywal make one palette for both modes: what is drawn from the mode (inputs,
        // button hovers) goes by how dark it is, whichever mode the app is set to.
        if let Some(bg) = paper.get("background") {
            let bg = gpui::Rgba::from(*bg);
            dark = brightness([bg.r, bg.g, bg.b]) < 0.5;
        }
    }
    // AMOLED stays black in light mode, so the artwork's fills and accent stay in the dark band.
    let art_dark = dark || preset == "amoled";
    // Material You takes the artwork as its seed instead (`setArtVars`): no fills, no accent.
    let material = preset == "material";
    let mut all = tokens(preset, dark);
    if art.is_some() && !material {
        // The artwork's fills over whichever preset (`.art-tint` in layout.css).
        let light = "html.art-tint:not(.dark):not(.theme-amoled)";
        all.extend(rule(if art_dark { "html.art-tint.theme-amoled" } else { light }));
    }
    let get = |name: &str| all.iter().rev().find(|(n, _)| *n == name).map(|(_, v)| *v);
    let set = inline(preset, get("hue").and_then(|h| h.parse().ok()), &custom, art);
    let vars = Vars { tokens: &all, set: &set };
    let c = |name: &str| {
        let own = paper.and_then(|p| p.get(name)).copied();
        own.or_else(|| vars.color(name)).unwrap_or_default()
    };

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
        .or_else(|| custom.accent.as_deref().and_then(parse_hex))
        .filter(|_| !material);

    let m3 = material.then(|| m3_scheme(&custom, art, dark));
    let card = m3.map_or_else(|| c("card"), |s| s.surface_container);
    cx.set_global(Extra { card, material });

    // Through the kit's own theme file, so every color its controls derive (button hovers, tab
    // bars, switches, the dialog overlay) follows ours. Setting `theme.colors` alone leaves those
    // at the kit's defaults.
    let (bg, fg, secondary, secondary_fg, muted, muted_fg, input, border, popover, popover_fg) =
        if let Some(s) = m3 {
            (
                s.surface,
                s.on_surface,
                s.secondary_container,
                s.on_secondary_container,
                s.surface_container_highest,
                s.on_surface_variant,
                s.outline_variant,
                s.outline_variant,
                s.surface_container_high,
                s.on_surface,
            )
        } else {
            (
                c("background"),
                c("foreground"),
                c("secondary"),
                c("secondary-foreground"),
                c("muted"),
                c("muted-foreground"),
                c("input"),
                c("border"),
                c("popover"),
                c("popover-foreground"),
            )
        };
    let primary = m3.map(|s| s.primary).or(accent).unwrap_or_else(|| c("primary"));
    let primary_fg = m3
        .map(|s| s.on_primary)
        .unwrap_or_else(|| accent.map_or_else(|| c("primary-foreground"), on_accent));
    let (primary_hover, secondary_hover, wash) = if let Some(s) = m3 {
        (
            crate::m3::state_layer(s.primary, s.on_primary, crate::m3::STATE_HOVER),
            crate::m3::state_layer(
                s.secondary_container,
                s.on_secondary_container,
                crate::m3::STATE_HOVER,
            ),
            alpha(s.on_surface, crate::m3::STATE_HOVER),
        )
    } else {
        (
            bg.blend(alpha(primary, 0.8)),
            bg.blend(alpha(secondary, 0.8)),
            hover_wash(accent.unwrap_or_else(|| c("accent")), bg, fg),
        )
    };
    let (danger, ring, sidebar, sidebar_fg, sidebar_accent, sidebar_accent_fg, sidebar_border) =
        if let Some(s) = m3 {
            (
                s.error,
                s.primary,
                s.surface_container_low,
                s.on_surface,
                s.surface_container_high,
                s.on_surface,
                s.outline_variant,
            )
        } else {
            (
                c("destructive"),
                c("ring"),
                c("sidebar"),
                c("sidebar-foreground"),
                c("sidebar-accent"),
                c("sidebar-accent-foreground"),
                c("sidebar-border"),
            )
        };
    let mut cfg = ThemeConfig::default();
    cfg.name = preset.into();
    cfg.mode = if dark { ThemeMode::Dark } else { ThemeMode::Light };
    cfg.font_family = Some(sans.unwrap_or_else(|| SYSTEM_FACE.into()));
    let k = &mut cfg.colors;
    for (field, value) in [
        (&mut k.background, bg),
        (&mut k.foreground, fg),
        (&mut k.border, border),
        (&mut k.input, input),
        (&mut k.ring, ring),
        (&mut k.caret, fg),
        (&mut k.selection, alpha(primary, 0.35)),
        (&mut k.primary, primary),
        (&mut k.primary_foreground, primary_fg),
        (&mut k.primary_hover, primary_hover),
        (&mut k.secondary, secondary),
        (&mut k.secondary_foreground, secondary_fg),
        (&mut k.secondary_hover, secondary_hover),
        (&mut k.muted, muted),
        (&mut k.muted_foreground, muted_fg),
        // `accent` is the web UI's hover wash, `bg-accent/10` with the text left as it is: rows,
        // cards and the kit's menu items all hover with it.
        (&mut k.accent, wash),
        (&mut k.accent_foreground, fg),
        (&mut k.list_hover, wash),
        (&mut k.list_active, wash),
        (&mut k.danger, danger),
        // The web UI's toast icons: success in primary, a notice in muted text.
        (&mut k.success, primary),
        (&mut k.info, muted_fg),
        (&mut k.popover, popover),
        (&mut k.popover_foreground, popover_fg),
        // shadcn's Tabs: a muted track, the open tab on the background, the others dimmed.
        (&mut k.tab_bar_segmented, muted),
        // `text-foreground/60`, in dark `text-muted-foreground`.
        (&mut k.tab_foreground, if dark { muted_fg } else { alpha(fg, 0.6) }),
        (&mut k.tab_active_foreground, fg),
        // shadcn's Switch is `bg-input` until it is on; its Dialog overlay is `bg-black/80`.
        (&mut k.switch, input),
        (&mut k.overlay, Hsla { h: 0., s: 0., l: 0., a: 0.8 }),
        // The web's `::-webkit-scrollbar`: the kit's own thumb is the hover wash, unseen on the page.
        (&mut k.scrollbar, gpui::transparent_black()),
        (&mut k.scrollbar_thumb, alpha(c("muted-foreground"), 0.35)),
        (&mut k.scrollbar_thumb_hover, alpha(c("muted-foreground"), 0.55)),
        (&mut k.sidebar, sidebar),
        (&mut k.sidebar_foreground, sidebar_fg),
        (&mut k.sidebar_primary, primary),
        (&mut k.sidebar_primary_foreground, primary_fg),
        (&mut k.sidebar_accent, sidebar_accent),
        (&mut k.sidebar_accent_foreground, sidebar_accent_fg),
        (&mut k.sidebar_border, sidebar_border),
        // `Titlebar.svelte`: the page's background over a faint rule; Material You's frame, none.
        (&mut k.title_bar, if material { sidebar } else { bg }),
        (&mut k.title_bar_border, alpha(border, if material { 0. } else { 0.6 })),
    ] {
        *field = Some(hex(value));
    }
    if material {
        // Transparent overlay track prevents a dark background strip on lighter dialogs/cards.
        k.scrollbar = Some(hex(gpui::transparent_black()));
        k.scrollbar_thumb = Some(hex(alpha(fg, 0.25)));
        k.scrollbar_thumb_hover = Some(hex(alpha(fg, 0.42)));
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
        theme.material = m3.map(|s| s.outline);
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

    /// The three templates in docs/, filled in as their tools would: every token they write is read,
    /// and the app has a colour for each.
    #[test]
    fn the_palette_templates_read_back() {
        let fill = |css: &str, open: &str, close: &str| {
            let (mut out, mut rest) = (String::new(), css);
            while let Some((before, after)) = rest.split_once(open) {
                let (name, after) = after.split_once(close).unwrap();
                let dark = !name.contains("light");
                let (page, ink) =
                    if dark { ("#101418", "#e0e2e8") } else { ("#f8f9ff", "#181c20") };
                let ground = name.contains("background") && !name.contains("on_");
                out += before;
                out += if ground { page } else { ink };
                rest = after;
            }
            out + rest
        };
        let matugen = fill(include_str!("../../docs/matugen-template.css"), "{{", "}}");
        let wallust = fill(include_str!("../../docs/wallust-template.css"), "{{", "}}");
        let pywal = include_str!("../../docs/pywal-template.css");
        let pywal = pywal.replace("{{", "\u{1}").replace("}}", "\u{2}");
        let pywal = fill(&pywal, "{", "}").replace('\u{1}', "{").replace('\u{2}', "}");
        for (css, modes) in [(matugen, 2), (wallust, 1), (pywal, 1)] {
            let written = css.lines().filter(|l| l.trim().starts_with("--")).count() / modes;
            let [light, dark] = read_paper(&css);
            assert_eq!((light.len(), dark.len()), (written, written));
            let page = |p: &Paper| p["background"].l;
            assert!(page(&dark) < 0.2);
            assert_eq!(page(&light) > 0.8, modes == 2);
            assert!(dark["muted-foreground"].l > 0.5);
        }
    }

    #[test]
    fn a_palette_file_keeps_only_the_colours_it_can_read() {
        let css = "html.matugen-theme { /* --a: #fff; */ --primary: rgb(255 0 0 / 50%); --ring: \
                   var(--primary); --card: oklch(1 0 0); --muted: hotpink; --a: var(--b); --b: \
                   var(--a) } body { --border: #000 } html.matugen-theme.dark{--ring:#0f0}";
        let [light, dark] = read_paper(css);
        let mut names: Vec<&str> = light.keys().map(String::as_str).collect();
        names.sort_unstable();
        assert_eq!(names, ["card", "primary", "ring"]);
        assert_eq!(light["ring"], light["primary"]);
        assert!((light["primary"].a - 0.5).abs() < 0.01);
        assert!((dark["ring"].h - 1. / 3.).abs() < 0.01, "{:?}", dark["ring"]);
        // A mix lands between the two, nearer the bigger share.
        let mix = css_color("color-mix(in oklab, #fff 25%, #000)", &[], 0).unwrap();
        assert!(mix.s < 0.02 && (0.1..0.3).contains(&mix.l), "{mix:?}");
        let read = |css| css_color(css, &[], 0).unwrap();
        let clear = read("color-mix(in oklab, rgb(100% 100% 100%), rgba(0, 0, 0, 0))");
        assert!(clear.l > 0.98 && (clear.a - 0.5).abs() < 0.01, "{clear:?}");
        assert!((read("color-mix(in oklab, #fff 10%, #000 10%)").a - 0.2).abs() < 0.01);
        assert!(!["", "nonsense", "{", "--x: 1"]
            .iter()
            .any(|css| { read_paper(css).iter().any(|mode| !mode.is_empty()) }));
    }

    #[test]
    fn a_font_file_is_named_by_its_family() {
        // The bundled faces are renamed to these by fonts.py, as a loaded file would be named.
        for ((_, ours), face) in FACES.iter().zip(&SEMIBOLD) {
            assert_eq!(file_family(face.1).as_deref(), Some(*ours));
        }
        assert_eq!(file_family(b"not a font"), None);
    }

    /// The subsets `fonts.py` merges repeat a few letters, and the merge used to swap each for its
    /// unhinted copy: A, B and C a pixel short beside the other capitals.
    #[test]
    fn no_bundled_face_swaps_a_plain_letter() {
        use ttf_parser::gsub::SubstitutionSubtable as Sub;
        for (family, face) in SEMIBOLD.iter().chain(&BOLD) {
            let face = ttf_parser::Face::parse(face, 0).unwrap();
            let Some(gsub) = face.tables().gsub else { continue };
            let latin = gsub.scripts.find(ttf_parser::Tag::from_bytes(b"latn"));
            let Some(lang) = latin.and_then(|s| s.default_language) else { continue };
            for feature in lang.feature_indices.into_iter().filter_map(|i| gsub.features.get(i)) {
                if feature.tag != ttf_parser::Tag::from_bytes(b"locl") {
                    continue;
                }
                let lookups = feature.lookup_indices.into_iter();
                for lookup in lookups.filter_map(|i| gsub.lookups.get(i)) {
                    for sub in lookup.subtables.into_iter::<Sub>() {
                        for c in ('A'..='Z').chain('a'..='z') {
                            let glyph = face.glyph_index(c).unwrap();
                            assert!(sub.coverage().get(glyph).is_none(), "{family}: {c}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn alpha_scales_a_translucent_color() {
        let border = Hsla { h: 0., s: 0., l: 1., a: 0.1 };
        assert!((alpha(border, 0.6).a - 0.06).abs() < 1e-6);
    }

    /// Over every preset's page, the hover moves some channel by at least 5 steps of 255: AMOLED's
    /// moved 3 (#1027).
    #[test]
    fn a_hovered_row_can_be_seen_in_every_preset() {
        for (id, _) in PRESETS {
            for dark in [false, true] {
                let all = tokens(id, dark);
                let vars = Vars { tokens: &all, set: &[] };
                let c = |name: &str| vars.color(name).unwrap();
                let bg = c("background");
                let lit = bg.blend(hover_wash(c("accent"), bg, c("foreground"))).to_rgb();
                let bg = bg.to_rgb();
                let moved = [(lit.r, bg.r), (lit.g, bg.g), (lit.b, bg.b)]
                    .iter()
                    .fold(0f32, |m, (a, b)| m.max((a - b).abs()));
                assert!(moved * 255. >= 5., "{id} dark={dark}: {}", moved * 255.);
            }
        }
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
        let set = [("hue", 326.), ("art-h", 0.)];
        for (id, _) in PRESETS {
            for dark in [false, true] {
                let all = tokens(id, dark);
                let vars = Vars { tokens: &all, set: &set };
                for name in ["background", "foreground", "card", "primary", "muted", "border"] {
                    let v = get(id, dark, name).unwrap_or_else(|| panic!("{id} {name}"));
                    assert!(vars.color(name).is_some(), "{id} {name}: {v}");
                }
            }
        }
        assert_eq!(face("'Montserrat Variable', sans-serif"), Some("Montserrat"));
        assert_eq!(face("ui-sans-serif, system-ui"), None);
        let half = color("oklch(1 0 0 / 15%)", &Vars { tokens: &[], set: &[] }).unwrap();
        assert!((half.a - 0.15).abs() < 1e-6);
        // What `apply` hands the kit, the kit reads back.
        let back = gpui_component::try_parse_color(&hex(half)).unwrap();
        assert!((back.a - 0.15).abs() < 0.01 && back.l > 0.99);
    }

    #[test]
    fn artwork_fills_read_out_of_layout_css() {
        for sel in ["html.art-tint.theme-amoled", "html.art-tint:not(.dark):not(.theme-amoled)"] {
            let out = rule(sel);
            let get = |name: &str| out.iter().find(|(n, _)| *n == name).map(|(_, v)| *v);
            for name in ["background", "card", "popover", "muted", "sidebar"] {
                let v = get(name).unwrap_or_else(|| panic!("{sel} {name}"));
                let vars = Vars { tokens: &[], set: &[("hue", 0.), ("art-h", 200.)] };
                assert!(v.contains("var(--art-h)") && color(v, &vars).is_some(), "{v}");
            }
        }
    }

    #[test]
    fn material_you_reads_its_seed() {
        let p = palette("material", false, &Custom::default());
        let want =
            crate::m3::scheme(crate::m3::Seed::default(), crate::m3::Variant::TonalSpot, false);
        assert_eq!(p.primary, want.primary);
        assert_ne!(p.card, p.background, "card is the surface container, not the page");
        let green = Custom { accent: Some("#2e9e44".into()), ..Default::default() };
        let g = palette("material", true, &green);
        let seed = crate::m3::Seed::from_rgb([46. / 255., 158. / 255., 68. / 255.]);
        let h = seed.hue;
        assert!((g.hue as f64 - h).abs() < 1e-3 && (130. ..160.).contains(&h), "{h}");
        assert_eq!(g.primary, crate::m3::scheme(seed, crate::m3::Variant::TonalSpot, true).primary);
        assert_eq!(crate::m3::Seed::from_rgb([0.5, 0.5, 0.5]).hue, crate::m3::DEFAULT_HUE);
        let both = Custom { hue: Some(20.), ..green };
        assert_eq!(palette("material", true, &both).hue, 20.);
        let expr =
            Custom { material_scheme: Some(crate::m3::Variant::Expressive), ..Default::default() };
        assert_ne!(
            palette("material", true, &expr).primary,
            palette("material", true, &Custom::default()).primary
        );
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
}
