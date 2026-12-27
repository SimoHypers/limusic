//! The mini player (`MiniPlayer.svelte`, and `mini.rs` in the Tauri app): a small window of its own
//! that stands in for the main one. Full, 560x180: the cover under what is playing, volume, the
//! rating and the seek bar, with the next songs or the lyrics beside the transport. Compact,
//! 320x88 (#301): the cover, the title and the transport. Which of the two is the window's width,
//! as in the Tauri app, so the mode has one copy: [`set_compact`] only resizes the window.
//!
//! Opening it closes the main window, as the Tauri app hides it: GPUI cannot hide a window, and
//! Hyprland and sway ignore a minimize. Its restore button, closing it from the desktop, or anything
//! that raises the app opens the main window again where it was, on the same page, and closes the
//! widget. Per platform:
//! - Windows and macOS: a `PopUp` window, which GPUI keeps above every other window and out of the
//!   taskbar (a tool window) and the Dock (a non-activating panel).
//! - Wayland: a plain window of a fixed size, which Hyprland, sway and niri float above the tiled
//!   windows and drag as their own (D92). The compositor places it; none keeps it on top of
//!   other floating windows unless a rule for its title says so.
//! - X11: a plain window, draggable, not on top: X11's `PopUp` is override-redirect, which no
//!   window manager will move. Its title is the Tauri app's, so a rule written for one matches
//!   both (#362).
//! - WebKit's 200px floor does not exist here: compact is 88px tall on Linux too.
//!
//! No kit `Root` in this window: on Linux it frames a client-decorated window with a shadow and
//! resize edges (`window_border`), which would eat the card. So no toasts or dialogs here either,
//! which is the Tauri widget's rule too.
//!
//! Memory: one more small window surface and the covers it draws (one at 480px, four at 64px), all
//! released when it closes.

use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    div, linear_color_stop, linear_gradient, point, prelude::*, px, relative, size, svg,
    AnyElement, AnyWindowHandle, App, Bounds, Context, DisplayId, ElementId, Entity, FontWeight,
    Global, Hsla, MouseButton, Pixels, Point, ScrollEvent, ScrollHandle, ScrollSource, Size,
    Subscription, TitlebarOptions, Transformation, Window, WindowBackgroundAppearance,
    WindowBounds, WindowDecorations, WindowHandle, WindowKind, WindowOptions,
};
use gpui_base::Easing;
use gpui_component::slider::{SliderEvent, SliderState};
use gpui_component::ActiveTheme as _;
use innertube::{Rating, SongItem};
use limusic_core::lyrics::LyricLine;
use limusic_core::state::AppState;

use super::widgets::{cover, cover_src, icon, placeholder, range_in};
use super::{bar, engine, motion, nav, rating, toast, BoxFuture, Models};
use crate::i18n::t;
use crate::model::Playback;
use crate::theme;

/// Logical sizes, full and compact, the Tauri app's. Not resizable by hand: the widget's own shrink
/// and expand buttons are the only way between the two.
const FULL: (f32, f32) = (560., 180.);
const COMPACT: (f32, f32) = (320., 88.);
/// Narrower than this, the layout is compact (`width < 440`).
const COMPACT_BELOW: f32 = 440.;
/// `"true"` while it is compact: the Tauri app's key, so it opens at the size left in either app.
const COMPACT_KEY: &str = "mini_compact";
/// Where it was last left, as logical `"x,y"` (the Tauri app's `mini_position` is physical).
const POS_KEY: &str = "native_mini_position";
/// Inset from the screen's corner the first time it opens.
const MARGIN: f32 = 24.;
/// The Tauri app's title, untranslated on purpose: a compositor rule matches it (#362).
const TITLE: &str = "Limusic Mini Player";
/// How long the lyrics take to glide to the next line.
const LYRIC_GLIDE: Duration = Duration::from_millis(500);

#[derive(Default)]
struct Mini(Option<Open>);

impl Global for Mini {}

struct Open {
    window: WindowHandle<MiniPlayer>,
    /// What the main window is built again from, and where it was.
    models: Models,
    main: WindowBounds,
    /// Saves where it sits when the app quits with it up.
    _quit: Subscription,
}

fn open_one(cx: &App) -> Option<&Open> {
    cx.try_global::<Mini>().and_then(|m| m.0.as_ref())
}

/// Open the widget (or bring it forward), then minimize `main` behind it (`openMiniPlayer`).
pub fn open(models: Models, main: &mut Window, cx: &mut App) {
    if let Some(w) = open_one(cx).map(|o| o.window) {
        let _ = w.update(cx, |_, window, _| window.activate_window());
        return;
    }
    let keep = models.clone();
    let st = nav::state(cx);
    // The card's size on screen grows with the zoom the main window is drawn at.
    let z = super::zoom::drawn(main, cx);
    let sz = card_size(cx).map(|d| d * z);
    // The last spot while it is still on a display (one can be unplugged between sessions),
    // otherwise the bottom-right corner of the main window's display, inside its work area.
    let corner = main.display(cx).map(|d| {
        let area = d.visible_bounds();
        area.bottom_right() - point(sz.width + px(MARGIN), sz.height + px(MARGIN))
    });
    let origin = st
        .db
        .get_setting(POS_KEY)
        .and_then(|v| parse_pos(&v))
        .filter(|p| on_a_display(*p, sz, cx))
        .or(corner)
        .unwrap_or_default();
    let display_id =
        cx.displays().into_iter().find(|d| d.bounds().contains(&origin)).map(|d| d.id());
    let bounds = Bounds { origin, size: sz };
    let kind = if cfg!(target_os = "linux") { WindowKind::Normal } else { WindowKind::PopUp };
    // On Wayland not resizable means a fixed size (the vendored backend, D92), which is what makes
    // a tiling compositor float it, as it floats the Tauri widget; it would tile it otherwise.
    let opened = cx.open_window(options(kind, bounds, display_id), build(models, z));
    match opened {
        // The main window stays up: a failed widget must not leave the app with no window.
        Err(e) => toast::error(cx, e.to_string()),
        Ok(window) => {
            let quit = cx.on_app_quit(|cx| {
                save_position(cx);
                async {}
            });
            // A fullscreen window comes back as a window: theater mode, its reason, is gone.
            let at = match main.window_bounds() {
                WindowBounds::Fullscreen(b) => WindowBounds::Windowed(b),
                b => b,
            };
            cx.set_global(Mini(Some(Open { window, models: keep, main: at, _quit: quit })));
            // Not a quit: the app goes on in the widget.
            cx.global_mut::<super::Main>().window = None;
            main.remove_window();
        }
    }
}

fn options(
    kind: WindowKind,
    bounds: Bounds<Pixels>,
    display_id: Option<DisplayId>,
) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions {
            title: Some(TITLE.into()),
            appears_transparent: true,
            // macOS gives every GPUI window its window buttons: these go out of the frame.
            traffic_light_position: Some(point(px(-100.), px(0.))),
        }),
        kind,
        is_resizable: false,
        is_minimizable: false,
        // The whole card moves the window (`start_move`), as the Tauri widget's drag region.
        app_owns_titlebar_drag: true,
        display_id,
        // The card rounds its own corners.
        window_background: WindowBackgroundAppearance::Transparent,
        window_decorations: Some(WindowDecorations::Client),
        app_id: Some(crate::APP_ID.into()),
        // The widget is almost never the focused window: no 30 fps cap (D101).
        inactive_frame_interval: None,
        ..Default::default()
    }
}

/// Moves the widget with the pointer, from a press on the card.
#[cfg(not(windows))]
fn start_move(window: &Window) {
    window.start_window_move();
}

/// GPUI's Windows backend leaves `start_window_move` empty: it only moves a window from a
/// `WindowControlArea::Drag`, and one over the whole card would take every control's press too.
/// So the card asks Windows for the move a press on a title bar starts.
#[cfg(windows)]
fn start_move(window: &Window) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::Foundation::POINT;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetCursorPos, PostMessageW, HTCAPTION, SC_MOVE, WM_SYSCOMMAND,
    };

    // The trait's, not `Window::window_handle`, which is GPUI's own handle and shadows it.
    let Ok(handle) = HasWindowHandle::window_handle(window) else { return };
    let RawWindowHandle::Win32(h) = handle.as_raw() else { return };
    let mut p = POINT { x: 0, y: 0 };
    // SAFETY: plain Win32 calls on this thread's own window handle.
    unsafe {
        GetCursorPos(&mut p);
        // GPUI captured the mouse for this press; the move loop has to have it.
        ReleaseCapture();
        // Posted, not sent: the move loop is modal, and run from inside GPUI's input handler it
        // would re-enter the app while the handler still holds it.
        let at = (p.x as u16 as u32 | (p.y as u16 as u32) << 16) as i32 as isize;
        PostMessageW(h.hwnd.get() as _, WM_SYSCOMMAND, (SC_MOVE | HTCAPTION) as usize, at);
    }
}

fn build(models: Models, zoom: f32) -> impl FnOnce(&mut Window, &mut App) -> Entity<MiniPlayer> {
    move |window, cx| {
        window.set_zoom(zoom, cx);
        // Closed from the desktop (a WM shortcut): back to the app, never an app with no window.
        window.on_window_should_close(cx, |_, cx| {
            cx.defer(back);
            false
        });
        #[cfg(windows)]
        no_border(window);
        crate::appicon::dress(window);
        cx.new(|cx| MiniPlayer::new(models, window, cx))
    }
}

/// Windows 11 outlines every top-level window in a one-pixel border, which here framed the
/// transparent corners around the card. The Tauri widget turns it off too (`shadow(false)`).
#[cfg(windows)]
fn no_border(window: &Window) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::Graphics::Dwm::{
        DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE,
    };

    // The trait's, not `Window::window_handle`, which is GPUI's own handle and shadows it.
    let Ok(handle) = HasWindowHandle::window_handle(window) else { return };
    let RawWindowHandle::Win32(h) = handle.as_raw() else { return };
    let none = DWMWA_COLOR_NONE;
    // SAFETY: a DWM attribute set on this thread's own window, from a u32 that outlives the call.
    // Windows 10 has no such attribute (and draws no border): the call fails there, harmlessly.
    unsafe {
        DwmSetWindowAttribute(
            h.hwnd.get() as _,
            DWMWA_BORDER_COLOR as u32,
            (&none as *const u32).cast(),
            size_of::<u32>() as u32,
        );
    }
}

/// Take the widget down, remembering where it sat. Nothing when it is not up.
fn close(cx: &mut App) {
    save_position(cx);
    let Some(open) = cx.default_global::<Mini>().0.take() else { return };
    let _ = open.window.update(cx, |_, window, _| window.remove_window());
}

/// `window` is the widget's.
pub fn is(window: &Window, cx: &App) -> bool {
    open_one(cx).is_some_and(|o| AnyWindowHandle::from(o.window) == window.window_handle())
}

/// Back to the app: the main window open again and focused, the widget gone (`tray::show_main`).
/// Deferred from the widget's own handlers: a window cannot be closed from inside its own update.
pub fn back(cx: &mut App) {
    let Some((models, at)) = open_one(cx).map(|o| (o.models.clone(), o.main)) else { return };
    match super::main_window(models, at, |_, _| {}, cx) {
        Ok(main) => {
            let _ = main.update(cx, |_, window, _| window.activate_window());
            cx.activate(true);
            close(cx);
        }
        // The widget stays: closing it would leave the app with no window.
        Err(e) => tracing::error!("mini player: the main window would not open again: {e:#}"),
    }
}

/// Switch between full and compact, and remember it. GPUI 0.3.12 cannot move a window, so the
/// top-left corner stays put (the bottom-left on macOS), where the Tauri app holds it against the
/// nearest screen edges.
fn set_compact(compact: bool, window: &mut Window, cx: &mut App) {
    nav::state(cx).db.set_setting(COMPACT_KEY, if compact { "true" } else { "false" });
    window.resize(card_size(cx));
}

/// The card's size, full or compact, in its own pixels (`resize` grows it by the zoom).
pub(super) fn card_size(cx: &App) -> Size<Pixels> {
    let compact = nav::state(cx).db.get_setting(COMPACT_KEY).as_deref() == Some("true");
    let (w, h) = if compact { COMPACT } else { FULL };
    size(px(w), px(h))
}

/// Remember where the widget sits. Wayland tells no client where its window is, so not there.
fn save_position(cx: &mut App) {
    if cx.compositor_name() == "Wayland" {
        return;
    }
    let Some(win) = open_one(cx).map(|o| o.window) else { return };
    if let Ok(p) = win.update(cx, |_, window, _| window.bounds().origin) {
        let at = format!("{},{}", f32::from(p.x).round(), f32::from(p.y).round());
        nav::state(cx).db.set_setting(POS_KEY, &at);
    }
}

/// `"x,y"` as [`save_position`] wrote it.
fn parse_pos(s: &str) -> Option<Point<Pixels>> {
    let (x, y) = s.split_once(',')?;
    Some(point(px(x.trim().parse().ok()?), px(y.trim().parse().ok()?)))
}

/// Is a window at `p` this size on a display that is connected now? Its middle has to be: a corner
/// can sit on one with nothing of it visible (#459).
fn on_a_display(p: Point<Pixels>, sz: Size<Pixels>, cx: &App) -> bool {
    let mid = point(p.x + sz.width / 2., p.y + sz.height / 2.);
    cx.displays().iter().any(|d| d.bounds().contains(&mid))
}

/// The last line whose cue has passed by `ms`, or -1 (`line_at` in lyrics.rs).
fn line_at(lines: &[LyricLine], ms: f64) -> isize {
    let mut at = -1;
    for (i, l) in lines.iter().enumerate() {
        let Some(t) = l.time_ms else { continue };
        if t as f64 > ms {
            break;
        }
        at = i as isize;
    }
    at
}

fn fraction(p: &Playback) -> f32 {
    if p.duration > 0. {
        (p.position / p.duration).clamp(0., 1.) as f32
    } else {
        0.
    }
}

/// Dislike the song or take the dislike back. A dislike also skips it if it is playing and drops
/// its upcoming copies from the queue (`dropDisliked`): no need to open the app for that. Played
/// rows stay: the history is what happened.
fn toggle_dislike(song: &SongItem, cx: &mut App) {
    let next = if rating::rating_of(song, cx) == Rating::Dislike {
        Rating::Indifferent
    } else {
        Rating::Dislike
    };
    let id = song.video_id.clone();
    let done = move |cx: &mut App| {
        if next != Rating::Dislike {
            return;
        }
        let st = nav::state(cx);
        // The engine's queue once YouTube took it, not the one at the click: a Next or an edit
        // meanwhile would otherwise skip or remove another song.
        limusic_core::rt::spawn(async move {
            let (doomed, playing) = disliked(&st.queue_snapshot().await, &id);
            for i in doomed {
                st.remove_from_queue(i).await;
            }
            if playing {
                st.next_in_queue().await;
            }
        });
    };
    rating::rate(song, next, done, cx);
}

/// In a queue snapshot, the upcoming rows of `id` back to front (only above the playing row, so no
/// removal renumbers the next one), and whether it is the playing one.
fn disliked(q: &serde_json::Value, id: &str) -> (Vec<usize>, bool) {
    let is = |i: usize| q["items"][i]["video_id"].as_str() == Some(id);
    let len = q["items"].as_array().map_or(0, Vec::len);
    let current = q["currentIndex"].as_u64().unwrap_or(0) as usize;
    ((current + 1..len).rev().filter(|&i| is(i)).collect(), is(current))
}

/// What a square button is drawn in: the icon at rest and under the pointer, and the wash behind it.
#[derive(Clone, Copy)]
struct Tint {
    rest: Hsla,
    lit: Hsla,
    wash: Hsla,
}

impl Tint {
    /// Over the cover (`artBtn`): white at 70%, white on a 15% white wash under the pointer.
    fn art() -> Self {
        Tint {
            rest: gpui::white().opacity(0.7),
            lit: gpui::white(),
            wash: gpui::white().opacity(0.15),
        }
    }
    /// On the card (`panelBtn`): `color` on a `muted` wash.
    fn card(color: Hsla, cx: &App) -> Self {
        Tint { rest: color, lit: color, wash: cx.theme().muted }
    }
}

/// One of the widget's square icon buttons (`artBtn`, `panelBtn`): `glyph` in the tint, lit over a
/// wash that fades in with the pointer (`transition`). Its press is its own, not a window drag.
fn square(
    id: impl Into<ElementId>,
    glyph: gpui::Svg,
    side: f32,
    tint: Tint,
    label: Option<String>,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let id = id.into();
    motion::hovered(id.clone(), move |h, _, _| {
        let el = div()
            .id(id)
            .size(px(side))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(theme::radius_md())
            .cursor_pointer()
            .bg(tint.wash.opacity(h.t))
            .when_some(label, |d, label| {
                d.tooltip(move |window, cx| {
                    gpui_component::tooltip::Tooltip::new(label.clone()).build(window, cx)
                })
            })
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(move |_, window, cx| {
                cx.stop_propagation();
                on_click(window, cx)
            })
            .child(glyph.text_color(motion::mix(tint.rest, tint.lit, h.t)));
        h.track(el).into_any_element()
    })
}

/// The round play button (`bg-primary`, `/80` under the pointer).
fn play_button(id: &'static str, side: f32, playing: bool, st: Arc<AppState>) -> impl IntoElement {
    motion::hovered(id, move |h, _, cx| {
        let theme = cx.theme();
        let el = div()
            .id(id)
            .size(px(side))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(theme::radius_4xl())
            .cursor_pointer()
            .bg(motion::mix(theme.primary, theme.primary.opacity(0.8), h.t))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                engine(&st, |st| Box::pin(async move { st.resume_or_toggle().await }))
            })
            .child(
                icon(if playing { "PauseIcon" } else { "PlayIcon" })
                    .size(px(16.))
                    .text_color(theme.primary_foreground),
            );
        h.track(el).into_any_element()
    })
}

/// An engine call for a button.
fn call(st: &Arc<AppState>, f: fn(Arc<AppState>) -> BoxFuture) -> impl Fn(&mut Window, &mut App) {
    let st = st.clone();
    move |_, _| engine(&st, f)
}

/// Seek `by` seconds from where the song is, the slider moving at once (`skipBy`).
/// The broadcast badge where the seek bar would be (`LiveBadge onArt`).
fn live_badge(cx: &App) -> impl IntoElement {
    div().flex_1().min_w_0().h_4().flex().items_center().justify_center().child(
        div()
            .h_4()
            .flex()
            .items_center()
            .gap(px(6.))
            .px_2()
            .rounded(theme::radius_4xl())
            .bg(gpui::black().opacity(0.35))
            .text_color(gpui::white())
            .text_size(px(11.))
            .font_weight(FontWeight::SEMIBOLD)
            .line_height(relative(1.))
            .child(div().size(px(6.)).rounded_full().bg(cx.theme().danger))
            .child(t("player.live").to_uppercase()),
    )
}

/// The widget's one view.
pub struct MiniPlayer {
    state: Arc<AppState>,
    models: Models,
    seek: Entity<SliderState>,
    volume: Entity<SliderState>,
    /// Material You's seek line (D130), over the cover.
    wave: Entity<super::wave::Wave>,
    /// A thumb is held: position ticks leave it alone until it is let go.
    seeking: bool,
    volume_held: bool,
    /// The pointer is over the volume control, so its slider is out.
    volume_hover: bool,
    /// Wheel travel over the volume not yet turned into a step.
    wheel: Pixels,
    /// The right column shows the lyrics, not the queue. Not saved, as in the web widget: the queue
    /// is the cheaper view, and lyrics are only fetched for this.
    lyrics: bool,
    scroll: ScrollHandle,
    /// The song the lyrics were laid out for, and the line the column last moved to.
    laid_out: Option<String>,
    scrolled: Option<isize>,
    /// From, to, since: the column gliding to a line.
    glide: Option<(f32, f32, Instant)>,
    glide_ease: Easing,
    /// The user scrolled the lyrics: they stay where they were put until then.
    hands_off_until: Instant,
}

impl MiniPlayer {
    fn new(models: Models, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let pb = models.playback.read(cx);
        let (frac, vol) = (fraction(pb), pb.volume as f32);
        let seek = cx.new(|_| SliderState::new().min(0.).max(1.).step(0.001).default_value(frac));
        let volume = cx.new(|_| SliderState::new().min(0.).max(100.).step(1.).default_value(vol));
        // The seek has no clock of its own here: it follows each change and each position tick.
        let follow = |this: &mut Self,
                      pb: &Entity<Playback>,
                      window: &mut Window,
                      cx: &mut Context<Self>| {
            let p = pb.read(cx);
            let (frac, vol, song) = (fraction(p), p.volume as f32, p.now.clone());
            if !this.seeking {
                this.seek.update(cx, |s, cx| s.set_value(frac, window, cx));
            }
            if !this.volume_held {
                this.volume.update(cx, |s, cx| {
                    if s.value().start() != vol {
                        s.set_value(vol, window, cx)
                    }
                });
            }
            this.want_lyrics(song.as_ref(), cx);
            cx.notify();
        };
        cx.observe_in(&models.playback, window, move |this, pb, window, cx| {
            follow(this, &pb, window, cx)
        })
        .detach();
        cx.subscribe_in(
            &models.playback,
            window,
            move |this, pb, _: &crate::model::Tick, window, cx| follow(this, pb, window, cx),
        )
        .detach();
        cx.observe(&models.queue, |_, _, cx| cx.notify()).detach();
        cx.observe(&models.lyrics, |this, _, cx| {
            if this.lyrics {
                cx.notify()
            }
        })
        .detach();
        // As the player bar's: heard while dragged, sent on release.
        cx.subscribe(&seek, |this, _, ev: &SliderEvent, cx| match ev {
            SliderEvent::Change(_) => this.seeking = true,
            SliderEvent::Release(v) => {
                this.seeking = false;
                let to = v.start() as f64 * this.models.playback.read(cx).duration;
                this.models.playback.update(cx, |p, _| {
                    p.position = to;
                    p.position_at = Instant::now();
                });
                engine(&this.state, move |st| {
                    Box::pin(async move {
                        let _ = st.user_seek(to).await;
                    })
                });
            }
        })
        .detach();
        cx.subscribe(&volume, |this, _, ev: &SliderEvent, cx| match ev {
            SliderEvent::Change(v) => {
                this.volume_held = true;
                let _ = this.state.player.set_volume(v.start() as i64);
                cx.notify();
            }
            SliderEvent::Release(v) => {
                this.volume_held = false;
                let v = v.start() as i64;
                this.models.playback.update(cx, |p, _| p.volume = v);
                let st = this.state.clone();
                limusic_core::rt::spawn_blocking(move || st.change_volume(|_| v));
                cx.notify();
            }
        })
        .detach();
        let wave = cx.new(|cx| {
            super::wave::Wave::new(
                models.playback.clone(),
                seek.clone(),
                super::wave::BAR,
                true,
                cx,
            )
        });
        MiniPlayer {
            state: nav::state(cx),
            models,
            seek,
            volume,
            wave,
            seeking: false,
            volume_held: false,
            volume_hover: false,
            wheel: px(0.),
            lyrics: false,
            scroll: ScrollHandle::new(),
            laid_out: None,
            scrolled: None,
            glide: None,
            // `SCROLL_EASE`, the lyrics view's.
            glide_ease: Easing::cubic_bezier(0.86, 0., 0.2, 1.).expect("a valid curve"),
            hands_off_until: Instant::now(),
        }
    }

    /// The playing song's lyrics, while the column shows them.
    fn want_lyrics(&self, song: Option<&SongItem>, cx: &mut Context<Self>) {
        if let (true, Some(song)) = (self.lyrics, song) {
            let st = self.state.clone();
            self.models.lyrics.update(cx, |l, cx| l.want(&st, song, cx));
        }
    }

    fn toggle_lyrics(&mut self, cx: &mut Context<Self>) {
        self.lyrics = !self.lyrics;
        (self.laid_out, self.scrolled, self.glide) = (None, None, None);
        let song = self.models.playback.read(cx).now.clone();
        self.want_lyrics(song.as_ref(), cx);
        cx.notify();
    }

    /// Bring line `to` to 37% of the column, as the lyrics view does: at once on new lyrics, a glide
    /// after that. Waits for a layout of these lyrics first: until then a line's bounds are the
    /// last song's.
    fn follow(&mut self, key: &str, to: isize, window: &mut Window, cx: &App) {
        if self.laid_out.as_deref() != Some(key) {
            self.laid_out = Some(key.to_owned());
            self.scroll.set_offset(point(px(0.), px(0.)));
            (self.scrolled, self.glide) = (None, None);
            window.request_animation_frame();
            return;
        }
        if let Some((from, target, at)) = self.glide {
            let p = at.elapsed().as_secs_f32() / LYRIC_GLIDE.as_secs_f32();
            let y =
                if p >= 1. { target } else { from + (target - from) * self.glide_ease.sample(p) };
            self.scroll.set_offset(point(px(0.), px(y)));
            if p >= 1. {
                self.glide = None;
            } else {
                window.request_animation_frame();
            }
        }
        if to < 0 || self.scrolled == Some(to) || Instant::now() < self.hands_off_until {
            return;
        }
        let view = self.scroll.bounds();
        let Some(line) = self.scroll.bounds_for_item(to as usize) else { return };
        if view.size.height <= px(0.) {
            window.request_animation_frame();
            return;
        }
        // Bounds of a scroller's child leave its offset out: this is where the line rests at 0.
        let top = f32::from(line.top() - view.top());
        let max = f32::from(self.scroll.max_offset().y);
        let target = (0.37 * f32::from(view.size.height) - f32::from(line.size.height) / 2. - top)
            .clamp(-max, 0.);
        let first = self.scrolled.is_none();
        self.scrolled = Some(to);
        if first || motion::still(cx) {
            self.scroll.set_offset(point(px(0.), px(target)));
        } else {
            self.glide = Some((f32::from(self.scroll.offset().y), target, Instant::now()));
            window.request_animation_frame();
        }
    }

    /// The lyrics column (`<LyricsView compact />`): the line being sung lit and kept a bit above
    /// the middle, faded top and bottom. shortcut: no word sweep, romanization, translation or text
    /// size here; this becomes the lyrics view's own compact mode once that view's rework is in.
    fn lyrics_column(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (fg, muted, skeleton, dark) =
            (theme.foreground, theme.muted_foreground, theme.muted, theme.is_dark());
        let card = theme::extra(cx).card;
        let pb = self.models.playback.read(cx);
        let (ms_now, now_id) =
            (pb.song_secs() * 1000., pb.now.as_ref().map(|n| n.video_id.clone()));
        let l = self.models.lyrics.read(cx);
        let loading = l.loading;
        let lyrics = l.lyrics.clone().filter(|_| now_id.as_deref() == Some(l.id.as_str()));
        let note = |text: String| {
            div().py_8().text_center().text_sm().text_color(muted).child(text).into_any_element()
        };
        let scroller = div()
            .id("mini-lyrics")
            .size_full()
            .px_2()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .on_scroll(cx.listener(|this, _: &ScrollEvent, _, _| {
                this.hands_off_until = Instant::now() + Duration::from_secs(3);
                this.glide = None;
            }));
        let body = match lyrics {
            _ if loading => scroller
                .flex()
                .flex_col()
                .gap_3()
                .children((0..8).map(|i| {
                    div()
                        .flex_none()
                        .h_5()
                        .w(relative((55 + (i * 17) % 40) as f32 / 100.))
                        .rounded(theme::radius_md())
                        .bg(skeleton)
                }))
                .into_any_element(),
            None => scroller.child(note(t("lyrics.none_found"))).into_any_element(),
            Some(ly) if ly.instrumental => {
                scroller.child(note(format!("{} ♪", t("lyrics.instrumental")))).into_any_element()
            }
            Some(ly) if ly.synced => {
                let ms = ms_now - ly.offset_ms as f64;
                let active = line_at(&ly.lines, ms);
                self.follow(&l_id(&now_id), line_at(&ly.lines, ms + 500.), window, cx);
                // Dark themes dim further: 70% on white is too faint to read.
                let (past, next) = if dark { (0.4, 0.7) } else { (0.55, 0.9) };
                let mut lines = Vec::with_capacity(ly.lines.len() + 1);
                for (ix, line) in ly.lines.iter().enumerate() {
                    let i = ix as isize;
                    let on = motion::follow(
                        ("mini-line", ix),
                        i == active,
                        motion::LINE_HOVER,
                        motion::line_curve(),
                        false,
                        window,
                        cx,
                    );
                    let rest = if i < active { past } else { next };
                    let (time, offset) = (line.time_ms, ly.offset_ms);
                    let st = self.state.clone();
                    lines.push(
                        div()
                            .id(("mini-line-row", ix))
                            .flex_none()
                            .w_full()
                            .py_1()
                            .font_family(theme::heading())
                            .font_weight(FontWeight::BOLD)
                            .text_size(px(14.))
                            .line_height(relative(1.375))
                            .text_color(super::lyrics::line_ink(muted, on, &self.state.db, cx))
                            .opacity(motion::lerp(rest, 1., on))
                            .cursor_pointer()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(move |_, _, _| {
                                let Some(t) = time else { return };
                                let secs = ((t as i64 + offset) as f64 / 1000.).max(0.);
                                engine(&st, move |st| {
                                    Box::pin(async move {
                                        let _ = st.user_seek(secs).await;
                                    })
                                });
                            })
                            .child(line.text.trim().to_owned())
                            .into_any_element(),
                    );
                }
                // Room under the last line (`pb-[55vh]`), so it too comes up to where the eye is.
                lines.push(
                    div().flex_none().h(window.viewport_size().height * 0.55).into_any_element(),
                );
                scroller.flex().flex_col().children(lines).into_any_element()
            }
            Some(ly) => scroller
                .flex()
                .flex_col()
                .gap_2()
                .text_xs()
                .line_height(relative(1.625))
                .text_color(fg.opacity(0.9))
                .children(ly.lines.iter().map(|line| match line.text.trim() {
                    "" => div().flex_none().h_4(),
                    text => div().flex_none().child(text.to_owned()),
                }))
                .into_any_element(),
        };
        // Faded at both ends: the line being sung is in the middle, so both edges dissolve.
        let fade = |top: bool| {
            let (a, b) = if top { (card, card.opacity(0.)) } else { (card.opacity(0.), card) };
            div()
                .absolute()
                .left_0()
                .right_0()
                .h(relative(0.2))
                .when(top, |d| d.top_0())
                .when(!top, |d| d.bottom_0())
                .bg(linear_gradient(180., linear_color_stop(a, 0.), linear_color_stop(b, 1.)))
        };
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .pl_2()
            .child(body)
            .child(fade(true))
            .child(fade(false))
            .into_any_element()
    }

    /// The next four songs; the fourth runs past the bottom and dissolves into it, so the queue
    /// reads as going on.
    fn upcoming(&self, cx: &App) -> AnyElement {
        let card = theme::extra(cx).card;
        let muted = cx.theme().muted_foreground;
        let q = self.models.queue.read(cx);
        let rows: Vec<(usize, SongItem)> = q
            .items
            .iter()
            .enumerate()
            .skip(q.current + 1)
            .take(4)
            .map(|(i, s)| (i, s.clone()))
            .collect();
        let empty = rows.is_empty();
        let rows = rows.into_iter().map(|(i, song)| {
            let st = self.state.clone();
            motion::hovered(("mini-up", i), move |h, _, cx| {
                let title = song.title.clone();
                let el = div()
                    .id(("mini-up", i))
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px(px(6.))
                    .py(px(2.))
                    .rounded(theme::radius_md())
                    .cursor_pointer()
                    .bg(cx.theme().muted.opacity(h.t))
                    .tooltip(move |window, cx| {
                        gpui_component::tooltip::Tooltip::new(title.clone()).build(window, cx)
                    })
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(move |_, _, _| {
                        engine(&st, move |st| Box::pin(async move { st.play_index(i).await }))
                    })
                    .child(cover(&song, 24., px(4.), 64, cx))
                    .child(div().min_w_0().truncate().text_xs().child(song.title.clone()));
                h.track(el).into_any_element()
            })
        });
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap(px(2.))
            .overflow_hidden()
            .children(rows)
            .when(empty, |d| {
                d.child(
                    div()
                        .px(px(6.))
                        .py(px(2.))
                        .text_xs()
                        .text_color(muted)
                        .child(t("player.empty_queue")),
                )
            })
            .child(div().absolute().left_0().right_0().bottom_0().h(relative(0.22)).bg(
                linear_gradient(
                    180.,
                    linear_color_stop(card.opacity(0.), 0.),
                    linear_color_stop(card, 1.),
                ),
            ))
            .into_any_element()
    }
}

/// The lyrics' song, for [`MiniPlayer::follow`].
fn l_id(id: &Option<String>) -> String {
    id.clone().unwrap_or_default()
}

impl Render for MiniPlayer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // What the kit's root does for its windows; this one has none (see the module's doc).
        window.set_rem_size(cx.theme().font_size);
        let vp = window.viewport_size();
        let compact = vp.width < px(COMPACT_BELOW);
        let r = theme::radius_2xl();
        let hover = motion::Hover::new(&ElementId::from("mini"), window, cx);

        let pb = self.models.playback.read(cx);
        let q = self.models.queue.read(cx);
        let now = pb.now.clone();
        // The queue's row when it is the playing one: it says whether this is a podcast episode.
        let row = now
            .as_ref()
            .and_then(|n| q.items.get(q.current).filter(|r| r.video_id == n.video_id).cloned());
        let episode = super::episode::playing(pb) || row.as_ref().is_some_and(|r| r.is_episode);
        let song = row.or_else(|| now.clone());
        // A file on this machine has no YouTube identity to rate.
        let likeable =
            song.as_ref().is_some_and(|s| !limusic_core::local::is_local_song(&s.video_id));
        let rated = song.as_ref().map_or(Rating::Indifferent, |s| rating::rating_of(s, cx));
        let (playing, live, volume) = (pb.playing, pb.live, pb.volume);
        let can_seek = pb.duration > 0. && !live;
        let progress = fraction(pb);
        let (shuffle, repeat) = (q.shuffle, q.repeat.clone());
        let dynamic = shuffle && q.dynamic;
        let title = now.as_ref().map_or_else(|| t("player.not_playing"), |n| n.title.clone());
        let artists = now.as_ref().map(|n| n.artists.clone()).unwrap_or_default();
        // Not on the cover layout's line over the picture: the chip's ink is not made for a photo.
        let ai = now.as_ref().is_some_and(|n| super::ai::song_is(n, cx));

        let theme = cx.theme();
        let (fg, muted, primary, border, wash) =
            (theme.foreground, theme.muted_foreground, theme.primary, theme.border, theme.muted);
        let font = theme.font_family.clone();
        let card = theme::extra(cx).card;
        let st = self.state.clone();

        // A like pops the thumb, as it pops the bar's heart (`animate-heart-pop`).
        let pops = cx.global::<rating::Ratings>().pops;
        let p = motion::arrive("mini-pop", pops, motion::POP, &Easing::Linear, window, cx);
        let pop = if motion::still(cx) { 1. } else { motion::pop(p) };
        let liked = rated == Rating::Like;
        let up = if liked { "ThumbsUpIconFill" } else { "ThumbsUpIcon" };
        let up_glyph = if pop == 1. {
            icon(up)
        } else {
            // Edges soft enough to grow by fractions of a pixel (front.rs `soften`).
            svg()
                .path(format!("soft/icons/{up}.svg"))
                .flex_none()
                .with_transformation(Transformation::scale(size(pop, pop)))
        }
        .size(px(16.));
        let down = if rated == Rating::Dislike { "ThumbsDownIconFill" } else { "ThumbsDownIcon" };
        let (like_song, hate_song) = (song.clone(), song.clone());
        // Called once, by whichever layout is drawn.
        let rate_buttons = move |side: f32, tint: Tint| {
            let like_tint = if liked { Tint { rest: primary, lit: primary, ..tint } } else { tint };
            [
                square("mini-like", up_glyph, side, like_tint, None, move |_, cx| {
                    if let Some(s) = &like_song {
                        rating::toggle_like(s, cx)
                    }
                })
                .into_any_element(),
                square("mini-dislike", icon(down).size(px(16.)), side, tint, None, move |_, cx| {
                    if let Some(s) = &hate_song {
                        toggle_dislike(s, cx)
                    }
                })
                .into_any_element(),
            ]
        };

        // The cover, crossfading on a change (`{#key} in:fade`), dissolving into the card from
        // `from` of its width: a card-coloured fade over it does what the web's mask does.
        let art_w = if compact { 88. } else { f32::from(vp.width) * 0.56 };
        let art_h = f32::from(vp.height);
        let from = if compact { 0.65 } else { 0.7 };
        let art = now.as_ref().map(|s| {
            let easing = motion::hover_curve();
            motion::crossfade(
                "mini-art",
                &s.video_id,
                &[cover_src(s, 480)],
                Duration::from_millis(300),
                &easing,
                window,
                cx,
                move |art, _, cx| match art {
                    // The box's own shape: left unset, GPUI gives the picture its file's (a 4:3
                    // cover), which stretches it past the window's bottom, rounded corners with it.
                    Some(a) => motion::art(a)
                        .w(px(art_w))
                        .h(px(art_h))
                        .aspect_ratio(art_w / art_h)
                        .rounded_tl(r)
                        .rounded_bl(r)
                        .into_any_element(),
                    None if compact => placeholder(px(art_w), px(0.), cx)
                        .rounded_tl(r)
                        .rounded_bl(r)
                        .into_any_element(),
                    None => div().into_any_element(),
                },
            )
        });
        let art = match art {
            Some(a) => a.into_any_element(),
            None if compact => {
                placeholder(px(art_w), px(0.), cx).rounded_tl(r).rounded_bl(r).into_any_element()
            }
            None => div().into_any_element(),
        };
        let mut layers = vec![
            div().absolute().top_0().left_0().child(art).into_any_element(),
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .left(px(art_w * from))
                .w(px(art_w * (1. - from)))
                .bg(linear_gradient(
                    90.,
                    linear_color_stop(card.opacity(0.), 0.),
                    linear_color_stop(card, 1.),
                ))
                .into_any_element(),
        ];

        if compact {
            let expand = div().absolute().top(px(6.)).right(px(6.)).child(square(
                "mini-expand",
                icon("ArrowExpand01Icon").size(px(14.)),
                24.,
                Tint { rest: muted, lit: fg, wash },
                Some(t("player.mini_expand")),
                |window, cx| set_compact(false, window, cx),
            ));
            let card_btn = Tint::card(fg, cx);
            let rate_tint = Tint::card(muted, cx);
            let content = div()
                .relative()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .justify_center()
                .py_2()
                .pl(px(96.))
                .pr(px(10.))
                // A margin keeps the title clear of the expand button.
                .child(
                    div()
                        .mr_6()
                        .truncate()
                        .font_family(theme::heading())
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .line_height(relative(1.25))
                        .child(title),
                )
                .child(
                    div()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap_1()
                        .text_xs()
                        .line_height(relative(1.375))
                        .text_color(muted)
                        .when(ai, |d| d.child(super::ai::badge(cx)))
                        .child(div().min_w_0().truncate().child(artists)),
                )
                .child(
                    div()
                        .mt_1()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(square(
                            "mini-prev",
                            icon("PreviousIcon").size(px(16.)),
                            28.,
                            card_btn,
                            None,
                            call(&st, |st| Box::pin(async move { st.prev_in_queue().await })),
                        ))
                        .child(play_button("mini-play", 32., playing, st.clone()))
                        .child(square(
                            "mini-next",
                            icon("NextIcon").size(px(16.)),
                            28.,
                            card_btn,
                            None,
                            call(&st, |st| Box::pin(async move { st.next_in_queue().await })),
                        ))
                        .when(likeable, |d| {
                            d.child(div().flex_1()).children(rate_buttons(28., rate_tint))
                        }),
                );
            layers.push(expand.into_any_element());
            layers.push(content.into_any_element());
            // Position along the bottom edge: display only, a slider this thin is a target nobody
            // hits. Held in from the ends by where the rounded corners cut its 2px row.
            if !live {
                let rf = f32::from(r);
                let inset = rf - (rf * rf - (rf - 1.) * (rf - 1.)).max(0.).sqrt();
                layers.push(
                    div()
                        .absolute()
                        .bottom_0()
                        .left(px(inset))
                        .right(px(inset))
                        .h(px(2.))
                        .child(div().h_full().w(relative(progress)).bg(primary))
                        .into_any_element(),
                );
            }
        } else {
            let art_tint = Tint::art();
            // Enough shade to keep white text readable over a bright cover, following the fade so
            // it never draws an edge of its own. Two pieces: GPUI's gradients take two stops.
            let (dark, half) = (gpui::black().opacity(0.72), gpui::black().opacity(0.58));
            layers.push(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left_0()
                    .w(px(art_w * from))
                    .rounded_tl(r)
                    .rounded_bl(r)
                    .bg(linear_gradient(
                        90.,
                        linear_color_stop(dark, 0.),
                        linear_color_stop(half, 1.),
                    ))
                    .into_any_element(),
            );
            layers.push(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(px(art_w * from))
                    .w(px(art_w * (1. - from)))
                    .bg(linear_gradient(
                        90.,
                        linear_color_stop(half, 0.),
                        linear_color_stop(gpui::black().opacity(0.), 1.),
                    ))
                    .into_any_element(),
            );

            // The volume's slider grows out of its icon leftwards, into the row's empty space, so
            // nothing right of it moves; it stays out while it is dragged.
            let vol_t = motion::follow(
                "mini-volume-open",
                self.volume_hover || self.volume_held,
                motion::HOVER,
                motion::hover_curve(),
                true,
                window,
                cx,
            );
            let vst = st.clone();
            let volume_group = div()
                .id("mini-volume-group")
                .flex()
                .items_center()
                .on_hover(cx.listener(|this, on: &bool, _, cx| {
                    if this.volume_hover != *on {
                        this.volume_hover = *on;
                        cx.notify();
                    }
                }))
                .on_scroll(cx.listener(|this, ev: &ScrollEvent, window, cx| {
                    // Only the wheel is the volume, as in the player bar.
                    if ev.source == ScrollSource::Touch {
                        return;
                    }
                    cx.stop_propagation();
                    bar::wheel_volume(&mut this.wheel, ev, &this.state, window);
                }))
                .child(
                    div()
                        .w(px(80. * vol_t))
                        .opacity(vol_t)
                        .flex()
                        // Clipped while it slides, so its thumb takes no press while hidden.
                        .when(vol_t < 1., |d| d.overflow_hidden())
                        .child(range_in(
                            "mini-volume",
                            &self.volume,
                            false,
                            self.volume_held,
                            true,
                            Some(cx.theme().primary),
                            cx,
                        )),
                )
                .child(square(
                    "mini-mute",
                    icon(if volume == 0 { "VolumeMute02Icon" } else { "VolumeHighIcon" })
                        .size(px(16.)),
                    24.,
                    art_tint,
                    None,
                    move |_, _| bar::toggle_mute(&vst),
                ));
            let top_row = div()
                .flex()
                .items_center()
                .justify_end()
                .gap(px(2.))
                .child(volume_group)
                // Between the volume and the ratings, never left of the volume: everything right of
                // the sliding volume holds still.
                .child(square(
                    "mini-shrink",
                    icon("MinimizeIcon").size(px(16.)),
                    24.,
                    art_tint,
                    Some(t("player.mini_shrink")),
                    |window, cx| set_compact(true, window, cx),
                ))
                .when(likeable, |d| d.children(rate_buttons(24., art_tint)));
            let title_block = div()
                .min_w_0()
                .flex()
                .flex_col()
                .child(
                    div()
                        .truncate()
                        .font_family(theme::heading())
                        .text_size(px(15.2))
                        .font_weight(FontWeight::SEMIBOLD)
                        .line_height(relative(1.25))
                        .text_color(gpui::white())
                        .child(title),
                )
                .child(
                    div()
                        .truncate()
                        .text_xs()
                        .line_height(relative(1.375))
                        .text_color(gpui::white().opacity(0.75))
                        .child(artists),
                );
            let seek_row = div()
                .flex()
                .items_center()
                .gap_2()
                .child(square(
                    "mini-prev",
                    icon("PreviousIcon").size(px(16.)),
                    24.,
                    art_tint,
                    None,
                    call(&st, |st| Box::pin(async move { st.prev_in_queue().await })),
                ))
                .child(if live {
                    live_badge(cx).into_any_element()
                } else if theme::extra(cx).material {
                    gpui::AnyView::from(self.wave.clone())
                        .cached(gpui::StyleRefinement::default().flex_1().min_w_0().h(px(16.)))
                        .into_any_element()
                } else {
                    range_in(
                        "mini-seek",
                        &self.seek,
                        !can_seek,
                        self.seeking,
                        true,
                        Some(primary),
                        cx,
                    )
                })
                .child(square(
                    "mini-next",
                    icon("NextIcon").size(px(16.)),
                    24.,
                    art_tint,
                    None,
                    call(&st, |st| Box::pin(async move { st.next_in_queue().await })),
                ));
            let left = div()
                .relative()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .justify_between()
                .p(px(14.))
                .pl_4()
                .child(top_row)
                .child(title_block)
                .child(seek_row);

            // A podcast episode: shuffle and repeat become the skips (#500), as far as the bar's
            // go. Set there: a menu would not fit this window, which has no kit root to open one.
            let pb_entity = self.models.playback.clone();
            let skip_square = |back: bool, cx: &App| {
                let (by, name, label) = super::episode::skip_now(back, cx);
                let pb = pb_entity.clone();
                square(
                    if back { "mini-back" } else { "mini-forward" },
                    icon(name).size(px(16.)),
                    28.,
                    Tint::card(fg, cx),
                    Some(label),
                    move |_, cx| super::episode::skip(&pb, by, cx),
                )
                .into_any_element()
            };
            let side_left = if episode {
                skip_square(true, cx)
            } else {
                let label = t(if dynamic { "player.dynamic_shuffle" } else { "player.shuffle" });
                square(
                    "mini-shuffle",
                    icon(if dynamic { "DynamicShuffleIcon" } else { "ShuffleIcon" }).size(px(16.)),
                    28.,
                    Tint::card(if shuffle { primary } else { muted }, cx),
                    Some(label),
                    call(&st, |st| Box::pin(async move { st.toggle_shuffle().await })),
                )
                .into_any_element()
            };
            let side_right = if episode {
                skip_square(false, cx)
            } else {
                let off = repeat == "off" || repeat.is_empty();
                square(
                    "mini-repeat",
                    icon(if repeat == "one" { "RepeatOne01Icon" } else { "RepeatIcon" })
                        .size(px(16.)),
                    28.,
                    Tint::card(if off { muted } else { primary }, cx),
                    None,
                    call(&st, |st| Box::pin(async move { st.cycle_repeat().await })),
                )
                .into_any_element()
            };
            let me = cx.entity().downgrade();
            let lyrics_on = self.lyrics;
            // The lyrics toggle rides the transport row: at 180px a row of its own would cost the
            // queue a song and a half.
            let controls = div()
                .relative()
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .gap(px(10.))
                .child(side_left)
                .child(play_button("mini-play", 36., playing, st.clone()))
                .child(side_right)
                .child(div().absolute().top_0().bottom_0().right_0().flex().items_center().child(
                    square(
                        "mini-lyrics-tab",
                        icon("Mic01Icon").size(px(16.)),
                        28.,
                        Tint::card(if lyrics_on { primary } else { muted }, cx),
                        None,
                        move |_, cx| {
                            let _ = me.update(cx, |this, cx| this.toggle_lyrics(cx));
                        },
                    ),
                ));
            let list = if self.lyrics { self.lyrics_column(window, cx) } else { self.upcoming(cx) };
            let right = div()
                .relative()
                .w(px(256.))
                .flex_none()
                .flex()
                .flex_col()
                .gap_2()
                .py_3()
                .pl_1()
                .pr_3()
                .child(list)
                .child(controls);

            // Back to the app, shown while the pointer is over the widget: it is the way out, not
            // part of the design.
            let restore = div().absolute().top_2().left_2().opacity(hover.t).child(square(
                "mini-restore",
                icon("MaximizeScreenIcon").size(px(14.)),
                24.,
                Tint { rest: gpui::white().opacity(0.6), ..art_tint },
                Some(t("common.back")),
                |_, cx| cx.defer(back),
            ));
            layers.push(left.into_any_element());
            layers.push(right.into_any_element());
            layers.push(restore.into_any_element());
        }

        hover
            .track(
                div()
                    .id("mini")
                    .relative()
                    .size_full()
                    .flex()
                    .overflow_hidden()
                    .rounded(r)
                    .bg(card)
                    .font_family(font)
                    .text_color(fg)
                    // The whole card is a drag handle; every control keeps its own press.
                    .on_mouse_down(MouseButton::Left, |_, window, _| start_move(window)),
            )
            .children(layers)
            // Last: GPUI paints a border under the children, and the cover would hide it.
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .rounded(r)
                    .border_1()
                    .border_color(border.opacity(0.6)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dislike_drops_only_upcoming_copies() {
        let q = serde_json::json!({
            "items": [{"video_id": "a"}, {"video_id": "b"}, {"video_id": "a"}, {"video_id": "c"},
                      {"video_id": "a"}],
            "currentIndex": 2,
        });
        assert_eq!(disliked(&q, "a"), (vec![4], true));
        assert_eq!(disliked(&q, "b"), (vec![], false));
        assert_eq!(disliked(&serde_json::json!({}), "a"), (vec![], false));
    }

    #[test]
    fn a_saved_position_reads_back() {
        assert_eq!(parse_pos("12,-40"), Some(point(px(12.), px(-40.))));
        assert_eq!(parse_pos("12"), None);
        assert_eq!(parse_pos("x,1"), None);
    }
}
