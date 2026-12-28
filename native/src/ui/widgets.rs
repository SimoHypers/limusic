//! Small pieces every view draws with: icons, covers, the icon button, the range slider, times.

use std::cell::{Cell, RefCell};
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::motion;
use crate::theme;
use gpui::{
    canvas, div, img, prelude::*, px, relative, svg, AnyElement, App, Asset, Bounds, ClickEvent,
    Corners, Div, Entity, Font, FontFeatures, FontStyle, FontWeight, Hsla, ImageCacheError,
    ImageSource, MouseButton, ObjectFit, Pixels, RenderImage, SharedString, TextRun, Window,
};
use gpui_base::{SelectableText, Slider, SliderIndicator, SliderThumb, SliderTrack, TextSelection};
use gpui_component::button::{Button, ButtonCustomVariant, ButtonVariants as _};
use gpui_component::menu::{ContextMenu, ContextMenuExt as _};
use gpui_component::slider::SliderState;
use gpui_component::tab::Tab;
use gpui_component::{ActiveTheme as _, Icon, Sizable as _};
use innertube::SongItem;

use super::tracks::Hi;
use crate::i18n::t;

pub(super) fn icon(name: &str) -> gpui::Svg {
    svg().path(SharedString::from(format!("icons/{name}.svg"))).flex_none()
}

/// YouTube's explicit mark (`ExplicitIcon.svelte`): "E" in a rounded square, in the muted colour
/// the web gives it. The web draws it itself because the HugeIcons free set has none, so the asset
/// is that drawing.
pub(super) fn explicit_mark(size: f32, colour: Hsla) -> gpui::Svg {
    icon("ExplicitIcon").size(px(size)).text_color(colour)
}

/// Google's art at `px`, as the web UI's `thumb()` asks for it: `=w<n>-h<n>` or `=s<n>`.
pub(super) fn thumb(url: &str, px: u32) -> String {
    let digits = |s: &str| s.bytes().take_while(u8::is_ascii_digit).count();
    if let Some(at) = url.find("=w") {
        let rest = &url[at + 2..];
        let w = digits(rest);
        if w > 0 && rest[w..].starts_with("-h") {
            let h = digits(&rest[w + 2..]);
            if h > 0 {
                return format!("{}=w{px}-h{px}{}", &url[..at], &rest[w + 2 + h..]);
            }
        }
    }
    if let Some(at) = url.find("=s") {
        let rest = &url[at + 2..];
        let n = digits(rest);
        if n > 0 {
            return format!("{}=s{px}{}", &url[..at], &rest[n..]);
        }
    }
    url.to_owned()
}

/// A broadcast's LIVE pill (`LiveBadge.svelte`), where the seek row would be: a stream has no
/// length and the app does not seek in one. 16 px tall, the seek row's height, so nothing around
/// it moves when a broadcast starts or ends. `on_art`: drawn over a video, where the theme's red
/// on a tint of itself loses to the picture, so it goes white on a dark veil.
pub(super) fn live_badge(cx: &App, on_art: bool) -> Div {
    let danger = cx.theme().danger;
    let (bg, ink) = if on_art {
        (gpui::black().opacity(0.35), gpui::white())
    } else {
        (danger.opacity(0.15), danger)
    };
    div()
        .flex_none()
        .h(px(16.))
        .flex()
        .items_center()
        .gap_1p5()
        .rounded(theme::radius_4xl())
        .px_2()
        .text_size(px(11.))
        .line_height(px(16.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(ink)
        .bg(bg)
        .child(div().flex_none().size(px(6.)).rounded_full().bg(danger))
        .child(t("player.live").to_uppercase())
}

/// m:ss, or h:mm:ss from an hour; 0:00 for nothing yet.
pub(super) fn clock(secs: f64) -> String {
    let s = if secs.is_finite() { secs.max(0.) as u64 } else { 0 };
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

/// Text the listener can mark and copy (D154), in the style around it: a drag, a double click, then
/// Ctrl+C or the right-click's Copy, which takes all of it when nothing is marked. In a link, put
/// `.cursor_pointer()` on it and leave the click alone when it was a [`dragged`].
pub(super) fn selectable(
    id: impl Into<gpui::ElementId>,
    text: impl Into<SharedString>,
) -> ContextMenu<gpui::Stateful<Div>> {
    let text = text.into();
    copyable(id, text.clone(), SelectableText::new("text", text))
}

/// `inner`, a [`SelectableText`] over `text`, under the I-beam and its right-click's Copy.
pub(super) fn copyable(
    id: impl Into<gpui::ElementId>,
    text: SharedString,
    inner: SelectableText,
) -> ContextMenu<gpui::Stateful<Div>> {
    div().id(id).min_w_0().cursor_text().child(inner).context_menu(move |menu, window, cx| {
        // Read now: the click on the entry lets go of the selection.
        let marked = TextSelection::selected_text(window, cx).trim().to_owned();
        let copy = if marked.is_empty() { text.to_string() } else { marked };
        menu.item(super::share::copy_text_item(t("settings.about.copy"), copy))
    })
}

/// Whether a click was a drag over a link's words, to mark them, and must not follow it.
pub(super) fn dragged(ev: &ClickEvent) -> bool {
    matches!(ev, ClickEvent::Mouse(m) if (m.up.position - m.down.position).magnitude() > 3.)
}

/// The artist line (`ArtistLine.svelte`): each artist with a channel links to its page (lit and
/// underlined under the pointer), the rest is plain text; with no linked runs, `song.artists`. A
/// line too long for its box is cut at the end. `fade`: the line's colour, from which a link
/// fades to the foreground under the pointer, not underlined (the player bar, D72). Without one
/// the names can be marked and copied; the bar's cannot, its line scrolls and its menu copies.
pub(super) fn artist_line(id: &'static str, song: &SongItem, fade: Option<Hsla>, cx: &App) -> Div {
    div()
        .min_w_0()
        .flex()
        .overflow_hidden()
        .whitespace_nowrap()
        .child(artist_copy(id, song, true, fade, cx))
}

/// One copy of the artist line. `live` false is the inert copy the scroll carries behind the
/// first (`Marquee.svelte`'s trailing span): its links stay out of the tab order, as there.
pub(super) fn artist_copy(
    id: &'static str,
    song: &SongItem,
    live: bool,
    fade: Option<Hsla>,
    cx: &App,
) -> Div {
    let line = div().min_w_0().flex().whitespace_nowrap();
    let runs = &song.artist_runs;
    if !live {
        return line.child(song.artists.clone());
    }
    let words = |i: usize, link: bool, text: String| match fade {
        Some(_) => text.into_any_element(),
        None => selectable((id, i), text).when(link, |d| d.cursor_pointer()).into_any_element(),
    };
    if !runs.iter().any(|r| r.id.is_some()) {
        return line.child(div().min_w_0().truncate().child(words(0, false, song.artists.clone())));
    }
    let fg = cx.theme().foreground;
    line.children(runs.iter().enumerate().map(|(i, r)| {
        let link = r.id.is_some();
        let d = div().id((id, i)).child(words(i, link, r.text.clone()));
        let d = if i + 1 == runs.len() { d.min_w_0().truncate() } else { d.flex_none() };
        let Some(artist) = r.id.clone() else { return d.into_any_element() };
        let d = d
            .cursor_pointer()
            .when(fade.is_some(), |d| {
                d.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            })
            .on_click(move |ev, _, cx| {
                cx.stop_propagation();
                if dragged(ev) {
                    return;
                }
                super::nav::go(super::nav::Page::Artist(artist.clone()), cx)
            });
        match fade {
            Some(rest) => super::motion::hovered((id, i), move |h, _, _| {
                h.track(d).text_color(super::motion::mix(rest, fg, h.t)).into_any_element()
            })
            .into_any_element(),
            None => d.hover(move |s| s.text_color(fg).underline()).into_any_element(),
        }
    }))
}

/// The artist line as it is drawn: the runs' own text, or `song.artists` when nothing links. The
/// scroll measures this, so the copy it carries behind lines up with the first.
pub(super) fn artist_text(song: &SongItem) -> String {
    let runs = &song.artist_runs;
    if runs.iter().any(|r| r.id.is_some()) {
        runs.iter().map(|r| r.text.as_str()).collect()
    } else {
        song.artists.clone()
    }
}

/// Blank space between a scrolling line and the copy chasing it, in px (`Marquee.svelte`'s GAP).
const MARQUEE_GAP: f32 = 40.;
/// The scroll's speed, px a second; the web sets each pass's duration from it.
const MARQUEE_SPEED: f32 = 30.;
/// Passes before it rests. The web runs three: an endless animation leaves every other repaint
/// running at the refresh rate (layout.css).
const MARQUEE_PASSES: f32 = 3.;
/// The longest gap between two of a scroll's frames that counts toward its passes: a window that
/// was hidden, or a frame that came late, picks up where it was instead of leaping.
const MARQUEE_MAX_GAP: Duration = Duration::from_millis(250);

/// A line that scrolls itself while it is wider than its box (`Marquee.svelte`): one way, its
/// trailing copy landing exactly where the first started, three passes and then rest. A line that
/// fits draws plain and asks for no frame; under reduced motion nothing moves either.
#[derive(Default)]
pub(super) struct Scroll {
    /// The width its box was drawn at, from the last frame: 0 before the first one.
    box_w: Rc<Cell<f32>>,
    /// The line's own width, shaped once per text and size.
    shaped: RefCell<(u64, f32)>,
    /// The track the line was last drawn for, and the line in motion with the seconds it has
    /// moved and when it was last drawn. A new track clears the run: its title scrolls from the
    /// start even when it reads exactly as the last one did.
    token: Cell<Option<u64>>,
    run: RefCell<Option<(u64, f32, Instant)>>,
    /// The next step's frame is already asked for.
    queued: Rc<Cell<bool>>,
    /// Held at its start, cut short like any line: one that scrolls only under the pointer.
    parked: Cell<bool>,
    /// Set in the heading font, which is measured with it.
    heading: bool,
}

impl Scroll {
    /// A line its caller draws in `theme::heading()`.
    pub(super) fn heading() -> Self {
        Scroll { heading: true, ..Default::default() }
    }

    /// The artists under a big cover (the player view, theater), at `size` px. Cut short at rest;
    /// under the pointer a line too long for its box scrolls, so it can be read (#957).
    pub(super) fn artists(
        &self,
        id: &'static str,
        song: &SongItem,
        size: f32,
        window: &mut Window,
        cx: &mut App,
    ) -> gpui::Stateful<Div> {
        let hover = super::motion::Hover::new(&gpui::ElementId::from(id), window, cx);
        let cx: &App = cx;
        self.parked.set(!hover.on);
        let text = artist_text(song);
        let box_w = self.box_w.get();
        // Too long, it is one text at rest: cut run by run, a run with no room left goes without its
        // "…" and leaves a hole (#980). Under the pointer the names are links again.
        let cut = !super::motion::still(cx)
            && box_w > 0.
            && self.width(&text, size, FontWeight::NORMAL, window, cx) > box_w + 1.;
        let line = self.line(
            &text,
            0,
            size,
            FontWeight::NORMAL,
            window,
            cx,
            || match cut {
                true => div().min_w_0().truncate().child(text.clone()).into_any_element(),
                false => artist_line(id, song, None, cx).into_any_element(),
            },
            |live| artist_copy(id, song, live, None, cx).into_any_element(),
        );
        hover.track(line.id(id))
    }

    /// The album beside them, scrolling the same way; a link where it has a page. The link is the
    /// whole strip: mid-pass the copy under the pointer can be the trailing one.
    pub(super) fn album(
        &self,
        id: &'static str,
        album: &str,
        album_id: Option<String>,
        size: f32,
        window: &mut Window,
        cx: &mut App,
    ) -> gpui::Stateful<Div> {
        let hover = super::motion::Hover::new(&gpui::ElementId::from(id), window, cx);
        let cx: &App = cx;
        self.parked.set(!hover.on);
        let fg = cx.theme().foreground;
        let link = album_id.is_some();
        let words = || selectable("words", album.to_owned()).when(link, |d| d.cursor_pointer());
        let line = self.line(
            album,
            0,
            size,
            FontWeight::NORMAL,
            window,
            cx,
            || div().min_w_0().truncate().child(words()).into_any_element(),
            |live| match live {
                true => words().into_any_element(),
                false => album.to_owned().into_any_element(),
            },
        );
        hover.track(line.id(id)).when_some(album_id, |d, id| {
            d.cursor_pointer().hover(move |s| s.text_color(fg).underline()).on_click(
                move |ev, _, cx| {
                    if !dragged(ev) {
                        super::nav::go(super::nav::Page::Album(id.clone()), cx)
                    }
                },
            )
        })
    }

    /// The line `text`: `fit` draws it when it fits its box, `copy` draws the two copies when it
    /// scrolls (both inert: the caller makes the strip they sit in the click target). `token` says
    /// what the line is about (the track): a new one starts the pass over, so a line that reads the
    /// same on a later visit scrolls again (`Marquee.svelte` remounts on the text).
    pub(super) fn line(
        &self,
        text: &str,
        token: u64,
        size: f32,
        weight: FontWeight,
        window: &mut Window,
        cx: &App,
        fit: impl FnOnce() -> AnyElement,
        copy: impl Fn(bool) -> AnyElement,
    ) -> Div {
        // Before anything else, so a track whose title happens to fit still resets the pass the
        // next track starts.
        let parked = self.parked.get();
        if self.token.replace(Some(token)) != Some(token) || parked {
            self.run.take();
        }
        let text_w = self.width(text, size, weight, window, cx);
        let box_w = self.box_w.get();
        let moving = !parked && !super::motion::still(cx) && box_w > 0. && text_w > box_w + 1.;
        let dx =
            if moving { self.advance(super::motion::hash(text), text_w, window, cx) } else { 0. };
        let measured = self.box_w.clone();
        let clip = div().relative().min_w_0().overflow_hidden().child(
            canvas(
                move |b, window, _| {
                    let w = f32::from(b.size.width);
                    // The line was drawn for last frame's width: judge the overflow again.
                    if measured.replace(w) != w {
                        window.refresh();
                    }
                },
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0(),
        );
        if !moving {
            return clip.child(fit());
        }
        let tail_w = px(text_w + 2.);
        clip.child(
            div()
                .relative()
                .left(px(-dx))
                .w(px(text_w))
                .flex()
                .flex_none()
                .whitespace_nowrap()
                .child(div().flex_none().w(tail_w).whitespace_nowrap().child(copy(true)))
                .child(
                    div()
                        .absolute()
                        .left_full()
                        .ml(px(MARQUEE_GAP))
                        .w(tail_w)
                        .whitespace_nowrap()
                        .child(copy(false)),
                ),
        )
    }

    /// How far along its pass the line is, in px. The pass is its own width plus the gap, so the
    /// copy behind it arrives where it started and the wrap is invisible. Its clock runs only
    /// while the window draws it and picks up where it was when the window shows again: a long
    /// title scrolls its passes once a track, not each time the window comes back. Every frame
    /// repaints the whole window on the GPU (a tester's integrated graphics sat at 70% while a
    /// title scrolled at the refresh rate), so the line lands on whole screen pixels and asks for
    /// its next frame when it has moved one of the layout's: at 2x a screen pixel is half of that,
    /// and asked for twice the frames, each four times the size (D199).
    fn advance(&self, key: u64, text_w: f32, window: &mut Window, cx: &App) -> f32 {
        let pass = (text_w + MARQUEE_GAP) / MARQUEE_SPEED;
        let now = Instant::now();
        let played = {
            let mut run = self.run.borrow_mut();
            let played = match *run {
                Some((k, played, at)) if k == key => {
                    played + now.duration_since(at).min(MARQUEE_MAX_GAP).as_secs_f32()
                }
                _ => 0.,
            };
            *run = Some((key, played, now));
            played
        };
        if played >= pass * MARQUEE_PASSES {
            return 0.;
        }
        let scale = window.scale_factor();
        if window.is_visible() && !self.queued.replace(true) {
            let (view, queued) = (window.current_view(), self.queued.clone());
            let step = Duration::from_secs_f32(1. / MARQUEE_SPEED);
            window
                .spawn(cx, async move |cx| {
                    cx.background_executor().timer(step).await;
                    queued.set(false);
                    let _ = cx.update(|_, cx| cx.notify(view));
                })
                .detach();
        }
        ((played % pass) * MARQUEE_SPEED * scale).round() / scale
    }

    /// The line's width in px, shaped once for each text and size: the drawn text never wraps.
    fn width(
        &self,
        text: &str,
        size: f32,
        weight: FontWeight,
        window: &mut Window,
        cx: &App,
    ) -> f32 {
        let family = match self.heading {
            true => theme::heading(),
            false => cx.theme().font_family.clone(),
        };
        let key = super::motion::hash((text, size.to_bits(), weight.0.to_bits(), family.as_str()));
        let cached = *self.shaped.borrow();
        if cached.0 == key && cached.1 > 0. {
            return cached.1;
        }
        let width = width_in(family, text, size, weight, window);
        *self.shaped.borrow_mut() = (key, width);
        width
    }
}

/// How wide `text` is on one line, in px, in the app's font.
pub(super) fn text_width(
    text: &str,
    size: f32,
    weight: FontWeight,
    window: &Window,
    cx: &App,
) -> f32 {
    width_in(cx.theme().font_family.clone(), text, size, weight, window)
}

fn width_in(
    family: SharedString,
    text: &str,
    size: f32,
    weight: FontWeight,
    window: &Window,
) -> f32 {
    let line = text.replace('\n', " ");
    let run = TextRun {
        len: line.len(),
        font: Font {
            family,
            weight,
            style: FontStyle::Normal,
            features: FontFeatures::default(),
            fallbacks: None,
        },
        ..Default::default()
    };
    f32::from(window.text_system().shape_line(line.into(), px(size), &[run], None).width())
}

/// The app's logo on a muted square, where a song has no art (`LogoMark` in the web UI).
pub(super) fn placeholder(side: Pixels, radius: Pixels, cx: &App) -> Div {
    let theme = cx.theme();
    logo_square(side, radius, theme.muted, theme.muted_foreground)
}

fn logo_square(side: Pixels, radius: Pixels, bg: Hsla, fg: Hsla) -> Div {
    div()
        .size(side)
        .flex_none()
        .rounded(radius)
        .bg(bg)
        .flex()
        .items_center()
        .justify_center()
        .child(icon("LogoMark").size(side * 0.75).text_color(fg.opacity(0.2)))
}

/// Where a song's cover comes from, asked for at `want` px: Google's CDN, or for a local file, a path
/// on this disk.
pub(super) fn cover_src(song: &SongItem, want: u32) -> Option<ImageSource> {
    match song.thumbnail.as_deref() {
        Some(url) if url.starts_with("http") => Some(super::covers::net(thumb(url, want))),
        Some(path) if Path::new(path).is_absolute() => {
            Some(super::covers::src(super::covers::Key::Disk(Arc::from(Path::new(path)), want)))
        }
        _ => None,
    }
}

/// The same, decoded no bigger than a box `w` by `h` needs (`covers::net_at`).
pub(super) fn cover_for(song: &SongItem, want: u32, w: f32, h: f32) -> Option<ImageSource> {
    match song.thumbnail.as_deref() {
        Some(url) if url.starts_with("http") => Some(super::covers::net_at(thumb(url, want), w, h)),
        Some(path) if Path::new(path).is_absolute() => {
            Some(super::covers::disk_at(Arc::from(Path::new(path)), w.max(h), want))
        }
        _ => None,
    }
}

/// The cover of a song at `side`, asked for at `want` px, or the placeholder.
pub(super) fn cover(song: &SongItem, side: f32, radius: Pixels, want: u32, cx: &App) -> AnyElement {
    let (bg, fg) = (cx.theme().muted, cx.theme().muted_foreground);
    let Some(src) = cover_for(song, want, side, side) else {
        return placeholder(px(side), radius, cx).into_any_element();
    };
    // A download that fails (Google's CDN resets the odd one) shows the placeholder, not a hole.
    img(src)
        .size(px(side))
        .flex_none()
        .rounded(radius)
        .object_fit(gpui::ObjectFit::Cover)
        .with_fallback(move || logo_square(px(side), radius, bg, fg).into_any_element())
        .into_any_element()
}

/// A decoded cover zoomed `zoom` times about its centre inside its own frame, which stays put (the
/// web's `group-hover:scale-105` under `overflow-hidden`). GPUI snaps every element to whole pixels,
/// so a cover grown as an element steps a pixel at a time (the 4% lean it had was three visible
/// jumps out and three back); zoomed inside its picture it moves a texel of the decoded image at a
/// time, about a third of a pixel at 400 px drawn at 144, and reads as smooth.
pub(super) fn zoomed_cover(
    art: Arc<RenderImage>,
    side: f32,
    radius: Pixels,
    zoom: f32,
) -> AnyElement {
    canvas(
        |_, _, _| {},
        move |frame, _, window, _| {
            let grown = zoomed(frame, art.size(0), zoom);
            let _ = window.paint_image(frame, grown, Corners::all(radius), art.clone(), 0, false);
        },
    )
    .size(px(side))
    .flex_none()
    .into_any_element()
}

/// Where a picture of `art`'s size goes to cover `frame` (`object-fit: cover`), `zoom` times larger about
/// its middle, with the same whole number of texels cut off both sides. `paint_image` rounds where
/// the visible part starts and how wide it is apart from each other, so any other bounds sway by
/// half a texel as they grow.
pub(super) fn zoomed(
    frame: Bounds<Pixels>,
    art: gpui::Size<gpui::DevicePixels>,
    zoom: f32,
) -> Bounds<Pixels> {
    let fit = ObjectFit::Cover.get_bounds(frame, art);
    // A side's place and length: `n` texels, of which the frame shows all but `cut` at each end.
    let side = |at: Pixels, shown: Pixels, whole: Pixels, n: i32| {
        let n = n as f32;
        let cut = (n * (1. - shown / (whole * zoom)) / 2.).round().max(0.);
        let texel = shown / (n - 2. * cut).max(1.);
        (at - texel * cut, texel * n)
    };
    let (x, w) = side(frame.origin.x, frame.size.width, fit.size.width, art.width.0);
    let (y, h) = side(frame.origin.y, frame.size.height, fit.size.height, art.height.0);
    Bounds::new(gpui::point(x, y), gpui::size(w, h))
}

/// A cover file decoded at the size it is asked for: the scan keeps a local file's art as the
/// full-size picture, megabytes once decoded. Loaded through `covers` (D18, D51).
pub(super) enum DiskCover {}

impl Asset for DiskCover {
    type Source = (Arc<Path>, u32);
    type Output = Result<Arc<RenderImage>, ImageCacheError>;

    fn load(
        (path, px): Self::Source,
        _cx: &mut App,
    ) -> impl std::future::Future<Output = Self::Output> + Send + 'static {
        async move { Ok(Arc::new(RenderImage::new(vec![image::Frame::new(shrink(&path, px)?)]))) }
    }
}

/// The picture at `path`, cropped to a `px` square when it is bigger, in the BGRA GPUI draws (its
/// own decoder swaps the same way).
fn shrink(path: &Path, px: u32) -> Result<image::RgbaImage, ImageCacheError> {
    let decoded = image::ImageReader::open(path)?
        .with_guessed_format()?
        .decode()
        .map_err(anyhow::Error::from)?;
    let shrunk = if decoded.width() <= px && decoded.height() <= px {
        decoded
    } else {
        decoded.resize_to_fill(px, px, image::imageops::FilterType::Triangle)
    };
    let mut bgra = shrunk.into_rgba8();
    for pixel in bgra.chunks_exact_mut(4) {
        pixel.swap(0, 2);
    }
    Ok(bgra)
}

/// `ErrorState.svelte`: what went wrong in plain words, and a Try again that calls `retry`.
// shortcut: no retry by itself when the connection comes back (`whenBackOnline`), only the button.
pub(super) fn error_state(
    id: impl Into<gpui::ElementId>,
    msg: &str,
    cx: &App,
    retry: impl Fn(&mut Window, &mut App) + 'static,
) -> Div {
    let theme = cx.theme();
    let id = id.into();
    let offline = super::toast::is_unreachable(msg);
    let (title, body) = if offline {
        (t("errors.offline_title"), t("errors.offline_body"))
    } else {
        (t("errors.generic_title"), super::toast::words(msg))
    };
    div()
        .py_6()
        .flex()
        .items_start()
        .gap_3()
        .child(
            div().mt_0p5().flex_none().rounded_full().bg(theme.muted).p_2().child(
                icon(if offline { "NoInternetIcon" } else { "Alert02Icon" })
                    .size_5()
                    .text_color(theme.muted_foreground),
            ),
        )
        .child(
            div()
                .min_w_0()
                .flex()
                .flex_col()
                .items_start()
                .gap_1()
                .child(div().text_sm().font_weight(FontWeight::MEDIUM).child(title))
                // What went wrong can be copied into a report.
                .child(
                    div()
                        .max_w(px(448.))
                        .text_sm()
                        .text_color(theme.muted_foreground)
                        .child(selectable((id.clone(), "text"), body)),
                )
                .child(
                    button(id)
                        .outline()
                        .small()
                        .mt_3()
                        .icon(Icon::new(Hi("Refresh01Icon")))
                        .label(t("common.try_again"))
                        .on_click(move |_, window, cx| retry(window, cx)),
                ),
        )
}

/// A kit tab with its icon before the label, `gap` apart, as the web's tab triggers draw them (its
/// own `gap-1.5`, the player's `gap-2` or `gap-2.5`). The kit's `.icon()` makes an icon-only tab
/// and drops the label.
pub(super) fn icon_tab(icon_name: &'static str, label: String, gap: f32) -> Tab {
    Tab::new().cursor_pointer().aria_label(label.clone()).child(
        div()
            .flex()
            .items_center()
            .gap(px(gap))
            .child(Icon::new(Hi(icon_name)).size_4())
            .child(label),
    )
}

/// Every dialog's presentation: centred, as the web's flex wrapper puts it, fading in as it
/// settles a few pixels (the kit's default slides down from the window's top edge), on the web's
/// `bg-popover` with its faint `ring-foreground/5` edge.
pub(super) fn dialog(
    d: gpui_component::dialog::Dialog,
    _: &mut gpui::Window,
    cx: &App,
) -> gpui_component::dialog::Dialog {
    use gpui_component::dialog::DialogEntrance;
    let theme = cx.theme();
    d.centered()
        .entrance(DialogEntrance::FadeSlide)
        .bg(theme.popover)
        .border_color(theme.foreground.opacity(0.05))
}

/// A dialog's Cancel and its own action (`Dialog.Footer`, shadcn's default size), drawn as the
/// last child of the dialog's view: a kit `Dialog` renders no buttons of its own.
pub(super) fn dialog_footer(
    ok: String,
    off: bool,
    on_ok: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut App) + 'static,
) -> Div {
    dialog_footer_icon(ok, None, off, on_ok)
}

/// `dialog_footer` with an icon on the confirm button.
pub(super) fn dialog_footer_icon(
    ok: String,
    ok_icon: Option<&'static str>,
    off: bool,
    on_ok: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut App) + 'static,
) -> Div {
    use gpui_component::{Disableable as _, WindowExt as _};
    div()
        .flex()
        .justify_end()
        .gap_2()
        .child(
            button("dialog-cancel")
                .outline()
                .label(t("common.cancel"))
                .h(px(36.))
                .px_3()
                .on_click(|_, window, cx| window.close_dialog(cx)),
        )
        .child(
            button("dialog-ok")
                .primary()
                .when_some(ok_icon, |b, name| b.icon(Icon::new(Hi(name))))
                .label(ok)
                .h(px(36.))
                .px_3()
                .disabled(off)
                .when(off, |b| b.cursor_default())
                .on_click(on_ok),
        )
}

/// A kit button with the pointer over it: the kit keeps the arrow for every button but links, and
/// the web gives every enabled button the pointer in one base rule (#257). A disabled one sets the
/// arrow back with `.when(off, |b| b.cursor_default())`. Its corners are the web button's
/// `rounded-4xl`: a pill at the default roundness, following the setting; a caller can override.
pub(super) fn button(id: impl Into<gpui::ElementId>) -> Button {
    // Material You's `[data-slot='button']`: 20px corners that squeeze to 10 while pressed (D130).
    Button::new(id).cursor_pointer().rounded(theme::radius_4xl()).squeeze(Some((px(20.), px(8.))))
}

/// A filter chip (`chipClass` on Home and Search): tinted at rest, the primary when on.
pub(super) fn chip(id: impl Into<gpui::ElementId>, label: String, on: bool, cx: &App) -> Button {
    let fg = cx.theme().foreground;
    // The kit draws a custom colour at a fifth of itself: the resting fill is set on the button.
    let tint = ButtonCustomVariant::new(cx)
        .color(cx.theme().transparent)
        .foreground(fg.opacity(0.75))
        .hover(fg.opacity(0.1))
        .active(fg.opacity(0.1));
    button(id)
        .map(|b| if on { b.primary() } else { b.custom(tint).bg(fg.opacity(0.05)) })
        .label(label)
        .h_8()
        .px(px(14.))
        .flex_none()
        .font_weight(gpui::FontWeight::MEDIUM)
}

/// shadcn's ghost button in `color`: no fill, `muted` on hover (half of it in dark). Every ghost
/// button takes it: the kit's own ghost hovers with `accent`, which here is the rows' tinted wash.
pub(super) fn ghost(color: Hsla, cx: &App) -> ButtonCustomVariant {
    let theme = cx.theme();
    let hover = if theme.is_dark() { theme.muted.opacity(0.5) } else { theme.muted };
    ButtonCustomVariant::new(cx)
        .color(theme.transparent)
        .foreground(color)
        .hover(hover)
        .active(theme.muted)
}

/// A labelled button that deletes, removes or clears what the listener made or kept (D125): its
/// text and icon in `danger`, no fill, a faint red wash under the pointer. The step that commits
/// it (a dialog's OK, an armed second click) is the kit's filled `.danger()`.
pub(super) fn danger(cx: &App) -> ButtonCustomVariant {
    let theme = cx.theme();
    ButtonCustomVariant::new(cx)
        .color(theme.transparent)
        .foreground(theme.danger)
        .hover(theme.danger.opacity(0.1))
        .active(theme.danger.opacity(0.16))
}

/// The same for an icon alone, such as the bin on every row of a list (D125): `color` at rest, so
/// a column of them is not a column of red, and `danger` with its wash under the pointer.
pub(super) fn danger_icon(color: Hsla, cx: &App) -> ButtonCustomVariant {
    danger(cx).foreground(color).hover_foreground(cx.theme().danger)
}

/// The web UI's ghost icon button (`size="icon-sm"`), from the kit: a 32px box, the icon at
/// `icon_px` in `color`, a tooltip saying what it does. It keeps its click (and the press before
/// it) to itself, so the bar or card under it does not also take it. A caller can still turn it
/// into another variant (`.primary()`, `.secondary()`) or size.
pub(super) fn icon_button(
    id: impl Into<gpui::ElementId>,
    name: &'static str,
    icon_px: f32,
    label: String,
    color: Hsla,
    cx: &App,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Button {
    button(id)
        .custom(ghost(color, cx))
        .icon(Icon::new(Hi(name)))
        // The kit draws a button's icon at 3/4 of the button's size: ask for that, then set the
        // box back to 32px.
        .with_size(px(icon_px / 0.75))
        .size(px(32.))
        .tooltip(label)
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |ev, window, cx| {
            cx.stop_propagation();
            on_click(ev, window, cx)
        })
}

/// The app's range input (`input.range` in layout.css): a 4px track filled with the primary color
/// up to the value, a 12px thumb that shows on hover and while `held`. Holds its presses, like a
/// button. Material You (D130): split track with a gap around a vertical pill handle and a
/// trailing stop dot.
pub(super) fn range(
    id: &'static str,
    state: &Entity<SliderState>,
    disabled: bool,
    held: bool,
    cx: &App,
) -> AnyElement {
    range_in(id, state, disabled, held, true, None, cx)
}

/// [`range`] over a picture with `art` (`.range.on-art`), the colour it fills with there: the rest of
/// the track is white at 35%.
/// Without `thumb` there is none to place, so a value that moves on its own (the seek on its clock)
/// changes no layout, only the fill's paint.
pub(super) fn range_in(
    id: &'static str,
    state: &Entity<SliderState>,
    disabled: bool,
    held: bool,
    thumb: bool,
    art: Option<Hsla>,
    cx: &App,
) -> AnyElement {
    range_cut(id, state, disabled, held, thumb, art, &[], cx)
}

/// [`range_in`] with its track in pieces, a gap at each of `cuts` (shares of its length, going up):
/// a seek bar's chapters.
#[allow(clippy::too_many_arguments)]
pub(super) fn range_cut(
    id: &'static str,
    state: &Entity<SliderState>,
    disabled: bool,
    held: bool,
    thumb: bool,
    art: Option<Hsla>,
    cuts: &[f32],
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let material = theme::extra(cx).material;
    let fill = art.unwrap_or(theme.primary);
    let rest = if art.is_some() {
        gpui::white().opacity(0.35)
    } else if material {
        theme.secondary
    } else {
        theme.muted
    };
    let pct = state.read(cx).percentage().end;
    if !material {
        let knob = (!disabled && thumb).then(|| {
            SliderThumb::new(state)
                .absolute()
                .top(px(-4.))
                .left(relative(pct))
                .ml(px(-6.))
                .size(px(12.))
                .rounded_full()
                .bg(fill)
                // Opacity, not `invisible()`: GPUI drops group hover while a drag is on, and a
                // hidden element registers no listeners, so the thumb lost its own drag.
                .opacity(if held { 1. } else { 0. })
                .group_hover(id, |s| s.opacity(1.))
        });
        return body(id, state, disabled, 4., fill, rest, pct, cuts, knob).into_any_element();
    }
    let track = if art.is_some() { 4. } else { 6. };
    let gap = if art.is_some() { 4.5 } else { 5. };
    let state = state.clone();
    motion::hovered(id, move |hover, window, cx| {
        let held_state = gpui_component::material::Press::new(motion::key(id, "held"), window, cx);
        let press = gpui_component::material::spring_fast(
            motion::key(id, "press"),
            !disabled && held_state.on,
            window,
            cx,
        );
        let grow = gpui_component::material::spring_fast(
            motion::key(id, "grow"),
            !disabled && hover.on,
            window,
            cx,
        );
        let spec = MaterialSlider {
            track,
            gap,
            handle_w: (4. * (1. - 0.5 * press)).max(2.),
            handle_h: (18. * (1. + 0.12 * grow.max(press) + 0.06 * press)).max(12.),
            thumb: !disabled && thumb,
            fill,
            rest,
            pct,
        };
        let el = material_body(id, &state, disabled, 22., spec).id(id);
        hover.track(held_state.track(el)).into_any_element()
    })
    .into_any_element()
}

/// [`range`] standing up, as tall as its box: the volume where the bar has no room for a flat one.
/// Its thumb always shows, for it only comes up to be used.
pub(super) fn range_tall(state: &Entity<SliderState>, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let material = theme::extra(cx).material;
    let (fill, card) = (theme.primary, Hsla { a: 1., ..theme::extra(cx).card });
    let (track, rest) = if material { (6., theme.secondary) } else { (4., theme.muted) };
    let (w, h) = if material { (22., 8.) } else { (12., 12.) };
    let pct = state.read(cx).percentage().end;
    let tall = gpui::Axis::Vertical;
    let thumb = SliderThumb::new(state)
        .axis(tall)
        .absolute()
        .left(px((track - w) / 2.))
        .bottom(relative(pct))
        .mb(px(-h / 2.))
        .w(px(w))
        .h(px(h))
        .rounded_full()
        .when(material, |d| d.border_2().border_color(card))
        .bg(fill);
    div()
        .h_full()
        .w(px(24.))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            Slider::new(state).axis(tall).size_full().cursor_pointer().child(
                SliderTrack::new(state).axis(tall).size_full().flex().justify_center().child(
                    SliderIndicator::new(state)
                        .relative()
                        .h_full()
                        .w(px(track))
                        .rounded_full()
                        .bg(rest)
                        .child(
                            div()
                                .absolute()
                                .bottom_0()
                                .left_0()
                                .w_full()
                                .h(relative(pct))
                                .rounded_full()
                                .bg(fill),
                        )
                        .child(thumb),
                ),
            ),
        )
        .into_any_element()
}

/// Settings and sound-effects slider: [`range`], with a 12px split track and 22px handle under
/// Material You (D130).
pub(super) fn slider(
    id: &'static str,
    state: &Entity<SliderState>,
    disabled: bool,
    held: bool,
    cx: &App,
) -> AnyElement {
    if !theme::extra(cx).material {
        return range(id, state, disabled, held, cx);
    }
    let theme = cx.theme();
    let pct = state.read(cx).percentage().end;
    let primary = theme.primary;
    let secondary = theme.secondary;
    let state = state.clone();
    motion::hovered(id, move |hover, window, cx| {
        let held_state = gpui_component::material::Press::new(motion::key(id, "held"), window, cx);
        let press = gpui_component::material::spring_fast(
            motion::key(id, "press"),
            !disabled && held_state.on,
            window,
            cx,
        );
        let grow = gpui_component::material::spring_fast(
            motion::key(id, "grow"),
            !disabled && hover.on,
            window,
            cx,
        );
        let spec = MaterialSlider {
            track: 12.,
            gap: 6.,
            handle_w: (4. * (1. - 0.5 * press)).max(2.),
            handle_h: (22. * (1. + 0.1 * grow.max(press))).max(16.),
            thumb: !disabled,
            fill: primary,
            rest: secondary,
            pct,
        };
        let el = material_body(id, &state, disabled, 26., spec).id(id);
        hover.track(held_state.track(el)).into_any_element()
    })
    .into_any_element()
}

#[derive(Clone, Copy)]
struct MaterialSlider {
    track: f32,
    gap: f32,
    handle_w: f32,
    handle_h: f32,
    thumb: bool,
    fill: Hsla,
    rest: Hsla,
    pct: f32,
}

fn material_body(
    id: &'static str,
    state: &Entity<SliderState>,
    disabled: bool,
    box_h: f32,
    spec: MaterialSlider,
) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .h(px(box_h))
        .group(id)
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            Slider::new(state)
                .disabled(disabled)
                .size_full()
                .flex()
                .items_center()
                .when(!disabled, |s| s.cursor_pointer())
                .child(
                    SliderTrack::new(state).disabled(disabled).size_full().child(
                        SliderIndicator::new(state).relative().size_full().child(
                            canvas(
                                |_, _, _| {},
                                move |b, _, window, _| paint_material_slider(b, spec, window),
                            )
                            .absolute()
                            .top_0()
                            .left_0()
                            .size_full(),
                        ),
                    ),
                ),
        )
}

fn paint_material_slider(b: Bounds<Pixels>, spec: MaterialSlider, window: &mut Window) {
    let left = f32::from(b.left());
    let right = f32::from(b.right());
    let w = (right - left).max(0.);
    if w <= 0.5 {
        return;
    }
    let cy = f32::from(b.center().y);
    let ty = cy - spec.track / 2.;
    let outer_r = spec.track / 2.;
    let inner_r = 2.0_f32.min(outer_r);
    let pct = spec.pct.clamp(0., 1.);

    // Keep the resting 4px handle flush with the track ends at 0% and 100%.
    let pad = if spec.thumb { 2.0_f32.min(w / 2.) } else { 0. };
    let hx = left + pad + (w - pad * 2.).max(0.) * pct;

    if !spec.thumb {
        let full = Corners::all(px(outer_r));
        window.paint_quad(
            gpui::fill(
                Bounds::new(gpui::point(px(left), px(ty)), gpui::size(px(w), px(spec.track))),
                spec.rest,
            )
            .corner_radii(full),
        );
        let active_w = (hx - left).max(0.);
        if active_w > 0.5 {
            window.paint_quad(
                gpui::fill(
                    Bounds::new(
                        gpui::point(px(left), px(ty)),
                        gpui::size(px(active_w), px(spec.track)),
                    ),
                    spec.fill,
                )
                .corner_radii(full),
            );
        }
        return;
    }

    let active_end = (hx - spec.gap).clamp(left, right);
    let active_w = active_end - left;
    if active_w > 0.5 {
        window.paint_quad(
            gpui::fill(
                Bounds::new(
                    gpui::point(px(left), px(ty)),
                    gpui::size(px(active_w), px(spec.track)),
                ),
                spec.fill,
            )
            .corner_radii(Corners {
                top_left: px(outer_r),
                top_right: px(inner_r),
                bottom_right: px(inner_r),
                bottom_left: px(outer_r),
            }),
        );
    }

    let inactive_start = (hx + spec.gap).clamp(left, right);
    let inactive_w = right - inactive_start;
    if inactive_w > 0.5 {
        window.paint_quad(
            gpui::fill(
                Bounds::new(
                    gpui::point(px(inactive_start), px(ty)),
                    gpui::size(px(inactive_w), px(spec.track)),
                ),
                spec.rest,
            )
            .corner_radii(Corners {
                top_left: px(inner_r),
                top_right: px(outer_r),
                bottom_right: px(outer_r),
                bottom_left: px(inner_r),
            }),
        );

        let stop_d = (spec.track * 0.35).clamp(2.5, 4.0);
        let stop_x = right - outer_r - stop_d / 2.;
        if stop_x > inactive_start + stop_d {
            window.paint_quad(
                gpui::fill(
                    Bounds::new(
                        gpui::point(px(stop_x), px(cy - stop_d / 2.)),
                        gpui::size(px(stop_d), px(stop_d)),
                    ),
                    spec.fill,
                )
                .corner_radii(Corners::all(px(stop_d / 2.))),
            );
        }
    }

    window.paint_quad(
        gpui::fill(
            Bounds::new(
                gpui::point(px(hx - spec.handle_w / 2.), px(cy - spec.handle_h / 2.)),
                gpui::size(px(spec.handle_w), px(spec.handle_h)),
            ),
            spec.fill,
        )
        .corner_radii(Corners::all(px(spec.handle_w / 2.))),
    );
}

/// `cuts` where a line `w` long has room for them. Thirty on a short bar leave a row of dots: it
/// is drawn whole then, and a chapter still tells its name under the pointer.
pub(super) fn roomy(cuts: &[f32], w: f32, least: f32) -> &[f32] {
    if w / (cuts.len() + 1) as f32 >= least {
        cuts
    } else {
        &[]
    }
}

/// The whole pixels each piece of a line `w` long takes between its `cuts`, `half` a gap left out on
/// either side of each. One too short to show is dropped.
fn pieces(cuts: &[f32], w: f32, half: f32) -> Vec<(f32, f32)> {
    let at = |c: f32| (c * w).round();
    let from = std::iter::once(0.).chain(cuts.iter().map(|c| at(*c) + half));
    let to = cuts.iter().map(|c| at(*c) - half).chain([w]);
    from.zip(to).filter(|(a, b)| b - a >= 1.).collect()
}

/// A range's slider: the track at `track` px in pieces between `cuts`, filled to `pct`, and its
/// thumb, if any.
#[allow(clippy::too_many_arguments)]
fn body(
    id: &'static str,
    state: &Entity<SliderState>,
    disabled: bool,
    track: f32,
    fill: Hsla,
    rest: Hsla,
    pct: f32,
    cuts: &[f32],
    knob: Option<SliderThumb>,
) -> Div {
    let cuts = cuts.to_vec();
    div()
        .flex_1()
        .min_w_0()
        .h(px(16.))
        .group(id)
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            Slider::new(state)
                .disabled(disabled)
                .size_full()
                .flex()
                .items_center()
                .when(!disabled, |s| s.cursor_pointer())
                .child(
                    SliderTrack::new(state)
                        .disabled(disabled)
                        .w_full()
                        .h_full()
                        .flex()
                        .items_center()
                        .child(
                            SliderIndicator::new(state)
                                .relative()
                                .w_full()
                                .h(px(track))
                                .rounded_full()
                                .when(cuts.is_empty(), |d| d.bg(rest))
                                .child(
                                    // GPUI snaps a quad to whole pixels, so a fill in whole steps
                                    // hops a pixel at a time. It is painted to the pixel it ends
                                    // in at the share it covers of it, then to the pixel before in
                                    // full over that, and glides (D72).
                                    canvas(
                                        |_, _, _| {},
                                        move |b, _, window, _| {
                                            let sf = window.scale_factor();
                                            let end = f32::from(b.size.width) * pct * sf;
                                            let r = Corners::all(b.size.height / 2.);
                                            let pill = |from: f32, to: f32, c: Hsla| {
                                                let at = gpui::point(px(from / sf), px(0.));
                                                let w = px((to - from) / sf);
                                                let size = gpui::size(w, b.size.height);
                                                gpui::fill(Bounds::new(b.origin + at, size), c)
                                                    .corner_radii(r)
                                            };
                                            let whole = f32::from(b.size.width) * sf;
                                            for (from, to) in pieces(
                                                roomy(&cuts, whole, 12. * sf),
                                                whole,
                                                sf.round(),
                                            ) {
                                                if !cuts.is_empty() {
                                                    window.paint_quad(pill(from, to, rest));
                                                }
                                                let end = end.min(to);
                                                let part = end - end.floor();
                                                if part > 0. && end > from {
                                                    window.paint_quad(pill(
                                                        from,
                                                        end.ceil(),
                                                        fill.opacity(part),
                                                    ));
                                                }
                                                if end - from >= 1. {
                                                    window.paint_quad(pill(
                                                        from,
                                                        end.floor(),
                                                        fill,
                                                    ));
                                                }
                                            }
                                        },
                                    )
                                    .absolute()
                                    .top_0()
                                    .left_0()
                                    .size_full(),
                                )
                                .children(knob),
                        ),
                ),
        )
}

#[cfg(test)]
mod tests {
    use super::{clock, pieces, roomy, shrink, thumb, zoomed};
    use gpui::{point, px, size, Bounds, DevicePixels};

    #[test]
    fn a_seek_bar_is_whole_without_chapters_and_drops_slivers() {
        assert_eq!(roomy(&[0.25, 0.5], 36., 12.), [0.25, 0.5]);
        assert_eq!(roomy(&[0.25, 0.5], 35., 12.), [0.; 0]);
        assert_eq!(pieces(&[], 100.4, 1.), [(0., 100.4)]);
        assert_eq!(pieces(&[0.25, 0.5], 100., 1.), [(0., 24.), (26., 49.), (51., 100.)]);
        assert_eq!(pieces(&[0.5, 0.52], 100., 1.), [(0., 49.), (53., 100.)]);
    }

    #[test]
    fn a_zoom_cuts_whole_texels_evenly_and_never_steps_back() {
        let frame = Bounds::new(point(px(10.), px(20.)), size(px(316.), px(211.)));
        for (w, h) in [(512, 341), (400, 400), (1280, 720)] {
            let mut last = (0., 0.);
            for i in 0..=100 {
                let art = size(DevicePixels(w), DevicePixels(h));
                let b = zoomed(frame, art, 1. + 0.05 * i as f32 / 100.);
                // The texels cut off before the frame and after it, on one axis.
                let cut = |a0: f32, a: f32, f0: f32, f: f32, n: i32| {
                    let t = a / n as f32;
                    let (before, after) = ((f0 - a0) / t, (a0 + a - f0 - f) / t);
                    assert!((before - after).abs() < 0.05, "{before} {after}");
                    assert!((before - before.round()).abs() < 0.05, "{before}");
                    before.round()
                };
                let x = cut(b.origin.x.into(), b.size.width.into(), 10., 316., w);
                let y = cut(b.origin.y.into(), b.size.height.into(), 20., 211., h);
                assert!(x >= last.0 && y >= last.1, "{x} {y} after {last:?}");
                last = (x, y);
            }
        }
        let none = zoomed(Bounds::default(), size(DevicePixels(400), DevicePixels(400)), 1.05);
        assert_eq!(f32::from(none.size.width), 0.);
    }

    #[test]
    fn a_big_disk_cover_comes_back_as_a_small_bgra_square() {
        let path = std::env::temp_dir().join(format!("limusic-shrink-{}.png", std::process::id()));
        image::RgbaImage::from_pixel(1600, 800, image::Rgba([255, 0, 0, 255])).save(&path).unwrap();
        let big = shrink(&path, 400).unwrap();
        image::RgbaImage::from_pixel(100, 60, image::Rgba([255, 0, 0, 255])).save(&path).unwrap();
        let small = shrink(&path, 400).unwrap();
        std::fs::remove_file(&path).ok();
        assert_eq!((big.dimensions(), small.dimensions()), ((400, 400), (100, 60)));
        assert_eq!(big.get_pixel(200, 200).0, [0, 0, 255, 255]);
    }

    #[test]
    fn thumb_resizes_google_art_only() {
        assert_eq!(
            thumb("https://lh3.x/a=w60-h60-l90-rj", 120),
            "https://lh3.x/a=w120-h120-l90-rj"
        );
        assert_eq!(thumb("https://yt3.x/a=s88-c-k", 120), "https://yt3.x/a=s120-c-k");
        assert_eq!(
            thumb("https://i.ytimg.com/vi/x/hq.jpg", 120),
            "https://i.ytimg.com/vi/x/hq.jpg"
        );
        assert_eq!(clock(125.9), "2:05");
        assert_eq!(clock(3725.), "1:02:05");
        assert_eq!(clock(f64::NAN), "0:00");
    }
}
