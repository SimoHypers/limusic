//! Theater mode (`TheaterMode.svelte`, `TheaterClock.svelte`): the window goes fullscreen and the
//! app gives way to a stage. The stage holds the picture (the cover, or the music video) and what
//! is playing, with the lyrics, the queue or both beside it; every control lives in the dock along
//! the bottom, and the dock and the top strip fade out after a few still seconds while the music
//! plays (calm). Cinema is the video filling the screen with the strip and the dock over it: the
//! player view's fullscreen video opens theater straight into it, as the web's does.
//!
//! Three views the shell draws over a room of its own (room.rs): [`Stage`] (cached; redraws for a
//! new song, a column switch, the room's glow), [`Chrome`] (the strip, the clock, the dock, Up
//! next and the calm progress line; redraws with every position tick, as the player bar does), and
//! [`Calm`], the idle state both read, which notifies only when calm comes or goes and takes the
//! pointer with it (`crate::pointer`).
// shortcut: no fade in or out of the whole view, the window's switch to fullscreen is the transition.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    canvas, div, linear_color_stop, linear_gradient, prelude::*, px, relative, size, Anchor,
    AnyView, AnyWindowHandle, App, Bounds, Context, DispatchPhase, Div, Entity, FontWeight,
    MouseDownEvent, MouseMoveEvent, Pixels, Point, ScrollEvent, ScrollSource, SharedString,
    Stateful, StyleRefinement, Task, Transformation, Window,
};
use gpui_base::Easing;
use gpui_component::button::ButtonVariants as _;
use gpui_component::menu::{ContextMenuExt as _, DropdownMenu as _};
use gpui_component::slider::SliderState;
use gpui_component::{ActiveTheme as _, Icon, Sizable as _, WindowExt as _};
use innertube::{Rating, SongItem};
use limusic_core::state::AppState;

use super::nav::Ui;
use super::now::Flash;
use super::tracks::{self, Hi};
use super::widgets::*;
use super::{bar, engine, motion, room, video, LyricsView, Panels, QueueList};
use crate::i18n::t;
use crate::model::{NowLyrics, Playback, Queue};
use crate::pointer::Pointer;
use crate::theme;

/// The two columns, sticky (`appearance.theaterLyrics` on by default, `theaterQueue` off).
pub(super) const LYRICS_KEY: &str = "native_theater_lyrics";
pub(super) const QUEUE_KEY: &str = "native_theater_queue";
/// The clock (`theaterClock`, `theaterClockSide`, `theaterClockFormat`).
pub(super) const CLOCK_KEY: &str = "native_theater_clock";
pub(super) const CLOCK_SIDE_KEY: &str = "native_theater_clock_side";
pub(super) const CLOCK_FORMAT_KEY: &str = "native_theater_clock_format";

/// Still this long while playing, and calm comes.
const IDLE: Duration = Duration::from_millis(3500);
/// The strip and the dock fade over this long (`duration-500`).
const FADE: Duration = Duration::from_millis(500);
/// The stage's widest (`max-w-[110rem]`).
const MAX_W: f32 = 1760.;

type At = Rc<Cell<Option<Bounds<Pixels>>>>;

/// Theater on or off. Fullscreen goes with it, and back only if opening it made it so. Cinema is
/// per opening: it ends with the view.
pub fn set_open(open: bool, window: &mut Window, cx: &mut App) {
    let panels = cx.global::<Ui>().panels.clone();
    let p = panels.read(cx);
    if p.theater == open {
        return;
    }
    let (went, was) = (p.theater_fs, window.is_fullscreen());
    if (open && !was) || (!open && went && was) {
        window.toggle_fullscreen();
    }
    panels.update(cx, |p, cx| {
        p.theater = open;
        // Read before the toggle: the platform answers it later.
        p.theater_fs = open && !was;
        cx.notify();
    });
    if !open {
        video::videos(cx).update(cx, |v, cx| {
            v.cinema = false;
            cx.notify();
        });
    }
}

/// The window's measures, as the web's breakpoints take them.
struct Geo {
    w: f32,
    h: f32,
    /// `px-8 xl:px-14`.
    pad: f32,
    /// The top strip (`5rem`, `4rem` on a short screen, #469).
    header: f32,
    /// The dock as laid out: its padding, the seek row, the gap and the transport.
    dock: f32,
    xl: bool,
    short: bool,
    /// `lg`: room for a column beside the picture.
    wide: bool,
    /// `90rem`: room for both.
    roomy: bool,
}

fn geo(window: &Window) -> Geo {
    let vp = super::page_size(window);
    let (w, h) = (f32::from(vp.width), f32::from(vp.height));
    let (xl, short) = (w >= 1280., h <= 800.);
    Geo {
        w,
        h,
        pad: if xl { 56. } else { 32. },
        header: if short { 64. } else { 80. },
        dock: if short { 8. + 16. + 6. + 48. + 16. } else { 12. + 16. + 12. + 64. + 28. },
        xl,
        short,
        wide: w >= 1024.,
        roomy: w >= 1440.,
    }
}

/// What the stage shows beside the picture. Below `lg` neither; below 90rem one, the queue when
/// both are on (the one that had to be asked for). `missing`: the song has nothing to read, so the
/// picture takes the room instead of a column with one line at its top.
#[derive(Clone, Copy)]
struct Sides {
    queue: bool,
    lyrics: bool,
    lyrics_col: bool,
}

fn sides(p: &Panels, g: &Geo, missing: bool) -> Sides {
    let queue = g.wide && p.theater_queue;
    let lyrics = g.wide && p.theater_lyrics && (!queue || g.roomy);
    Sides { queue, lyrics, lyrics_col: lyrics && !missing }
}

/// The two column settings after the lyrics (`lyrics`) or the queue switch is pressed. The lyrics
/// switch reads what is on screen: a pair saved on a wide screen shows only the queue here.
fn switched(lyrics: bool, roomy: bool, l: bool, q: bool) -> (bool, bool) {
    if lyrics {
        let on = !(l && (!q || roomy));
        (on, q && (roomy || !on))
    } else {
        let on = !q;
        (l && (roomy || !on), on)
    }
}

/// The lyrics or the queue switch in the dock: turning one on below 90rem turns the other off.
fn toggle_side(lyrics: bool, roomy: bool, cx: &mut App) {
    let ui = cx.global::<Ui>();
    let (panels, st) = (ui.panels.clone(), ui.state.clone());
    let (l, q) = {
        let p = panels.read(cx);
        (p.theater_lyrics, p.theater_queue)
    };
    let (l, q) = switched(lyrics, roomy, l, q);
    st.db.set_setting(LYRICS_KEY, if l { "1" } else { "0" });
    st.db.set_setting(QUEUE_KEY, if q { "1" } else { "0" });
    panels.update(cx, |p, cx| {
        p.theater_lyrics = l;
        p.theater_queue = q;
        cx.notify();
    });
}

/// Play or pause from the picture, flashing which over it. Read before the toggle: its event is a
/// round trip away.
fn toggle(st: &Arc<AppState>, flash: &Entity<Flash>, pb: &Entity<Playback>, cx: &mut App) {
    let play = !pb.read(cx).playing;
    flash.update(cx, |f, cx| {
        f.start(play);
        cx.notify();
    });
    engine(st, |st| Box::pin(async move { st.resume_or_toggle().await }))
}

/// Calm: after a few still seconds while the music plays, the strip and the dock fade out, the
/// pointer goes with them and the stage is all that is left. Not while paused (a paused screen with
/// no controls reads as frozen), not while the pointer rests on the dock, not while a dialog is
/// open, and not while the window is in the background. Any wake brings it all back, the pointer
/// first.
pub struct Calm {
    still: Still,
    window: AnyWindowHandle,
    last: Instant,
    pointer: Option<Point<Pixels>>,
    timer: Option<Task<()>>,
    pub on: bool,
    /// Calm, and the dock's fade is over: the columns grow down into its room (#468), and give it
    /// back the moment it returns.
    pub free: bool,
    free_timer: Option<Task<()>>,
}

/// The rule behind calm, apart from the timers and the window: the chrome is hidden only while the
/// music plays, the pointer is off the dock and the window has the user's attention. The pointer
/// follows the same answer, so there is one state to ask "is the interface hidden".
struct Still {
    theater: bool,
    playing: bool,
    over_dock: bool,
    idle: bool,
    active: bool,
    pointer: Pointer,
}

impl Still {
    fn new(theater: bool, playing: bool, active: bool) -> Self {
        Still {
            theater,
            playing,
            over_dock: false,
            idle: false,
            active,
            pointer: Pointer::default(),
        }
    }

    /// The interface is hidden: the strip, the dock, the clock and the pointer. Only in theater:
    /// the idle timer outlives the view, and must hide nothing in the rest of the app.
    fn hidden(&self) -> bool {
        self.theater && self.idle && self.playing && !self.over_dock && self.active
    }

    /// Runs the rule and says what the system has not been told yet, `None` when nothing moved.
    fn settle(&mut self) -> Option<bool> {
        self.pointer.follow(self.hidden())
    }

    /// The system took the call, which is when it is remembered.
    fn told(&mut self, hidden: bool) {
        self.pointer.told(hidden);
    }

    /// The still seconds ran out.
    fn ticked(&mut self) {
        self.idle = true;
    }

    /// A pointer that moved, a key, a click, the window waking: the interface comes back.
    fn wake(&mut self) {
        self.idle = false;
    }

    fn theater(&mut self, theater: bool) {
        self.theater = theater;
    }

    fn plays(&mut self, playing: bool) {
        self.playing = playing;
    }

    fn over(&mut self, over: bool) {
        self.over_dock = over;
    }

    fn active(&mut self, active: bool) {
        self.active = active;
    }
}

impl Calm {
    pub(super) fn new(
        playback: &Entity<Playback>,
        panels: &Entity<Panels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        // The still seconds start counting when theater opens, and theater closing takes the
        // pointer back with the view.
        let mut open = panels.read(cx).theater;
        cx.observe(panels, move |this, p, cx| {
            let now = p.read(cx).theater;
            if now != open {
                this.still.theater(now);
                this.wake(cx);
            }
            open = now;
        })
        .detach();
        cx.observe(playback, |this, pb, cx| {
            let playing = pb.read(cx).playing;
            if playing != this.still.playing {
                this.still.plays(playing);
                this.settle(cx);
            }
        })
        .detach();
        // Away from the app, the interface comes back: the Windows cursor count is the whole
        // process's, so a hide that outlived the window would take the pointer from other apps.
        cx.observe_window_activation(window, |this, window, cx| {
            this.still.active(window.is_window_active());
            this.wake(cx);
        })
        .detach();
        let mut calm = Calm {
            still: Still::new(open, playback.read(cx).playing, window.is_window_active()),
            window: window.window_handle(),
            last: Instant::now(),
            pointer: None,
            timer: None,
            on: false,
            free: false,
            free_timer: None,
        };
        // A rebuild of the views (an account switch) keeps theater open: count from here.
        if open {
            calm.wake(cx);
        }
        calm
    }

    pub fn wake(&mut self, cx: &mut Context<Self>) {
        self.last = Instant::now();
        self.still.wake();
        self.settle(cx);
        if self.timer.is_none() {
            let window = self.window;
            self.timer = Some(cx.spawn(async move |this, cx| loop {
                let Ok(mut wait) = this.read_with(cx, |c, _| IDLE.saturating_sub(c.last.elapsed()))
                else {
                    return;
                };
                // Somebody reading a dialog holds still longer than this: look again later (#1102).
                if wait.is_zero()
                    && window.update(cx, |_, w, cx| w.has_active_dialog(cx)).unwrap_or(false)
                {
                    wait = IDLE;
                }
                if wait.is_zero() {
                    let _ = this.update(cx, |c, cx| {
                        c.timer = None;
                        c.still.ticked();
                        c.settle(cx);
                    });
                    return;
                }
                cx.background_executor().timer(wait).await;
            }));
        }
    }

    /// Only a pointer that went somewhere wakes it: content scrolling under a still pointer
    /// (a lyric line) must not (#573).
    pub fn moved(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        if self.pointer != Some(at) {
            self.pointer = Some(at);
            self.wake(cx);
        }
    }

    fn over(&mut self, on: bool, cx: &mut Context<Self>) {
        if on != self.still.over_dock {
            self.still.over(on);
            self.settle(cx);
        }
    }

    fn settle(&mut self, cx: &mut Context<Self>) {
        let on = self.still.hidden();
        if let Some(hidden) = self.still.settle() {
            if crate::pointer::set_hidden(hidden) {
                self.still.told(hidden);
            }
        }
        if on == self.on {
            return;
        }
        self.on = on;
        self.free = false;
        self.free_timer = on.then(|| {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(FADE).await;
                let _ = this.update(cx, |c, cx| {
                    c.free = c.on;
                    cx.notify();
                });
            })
        });
        cx.notify();
    }
}

/// Wakes calm on a pointer that moves or presses anywhere in the window. Not a listener on the view's
/// root: an open dialog, menu or popover covers that, and the pointer stayed hidden over it (#1102).
pub(super) fn watch(calm: &Entity<Calm>) -> impl IntoElement {
    let calm = calm.clone();
    canvas(
        |_, _, _| {},
        move |_, _, window, _| {
            let pressed = calm.clone();
            window.on_mouse_event(move |ev: &MouseMoveEvent, phase, _, cx| {
                if phase == DispatchPhase::Capture {
                    calm.update(cx, |c, cx| c.moved(ev.position, cx));
                }
            });
            window.on_mouse_event(move |_: &MouseDownEvent, phase, _, cx| {
                if phase == DispatchPhase::Capture {
                    pressed.update(cx, |c, cx| c.wake(cx));
                }
            });
        },
    )
    .absolute()
    .size_0()
}

/// The picture, what is playing, and the columns beside it; in cinema, the black the video fills.
pub struct Stage {
    state: Arc<AppState>,
    playback: Entity<Playback>,
    queue: Entity<Queue>,
    lyrics: Entity<NowLyrics>,
    panels: Entity<Panels>,
    calm: Entity<Calm>,
    videos: Entity<video::Videos>,
    flash: Entity<Flash>,
    flash_at: At,
    stage_at: At,
    full_at: At,
    glow: room::Glow,
    lyrics_view: Entity<LyricsView>,
    queue_list: Entity<QueueList>,
    /// The song drawn, so a position tick does not re-render this.
    showing: Option<(String, Option<String>)>,
    /// The artists and the album under the picture: a long one scrolls under the pointer.
    names: [Scroll; 2],
    wheel: Pixels,
}

impl Stage {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn new(
        state: Arc<AppState>,
        models: &super::Models,
        panels: Entity<Panels>,
        calm: Entity<Calm>,
        flash: Entity<Flash>,
        glow: room::Glow,
        lyrics_view: Entity<LyricsView>,
        queue_list: Entity<QueueList>,
        cx: &mut Context<Self>,
    ) -> Self {
        let vh = cx.global::<video::Handle>();
        let (videos, pic) = (vh.videos.clone(), vh.picture.read(cx));
        let (stage_at, full_at) = (pic.stage_at.clone(), pic.full_at.clone());
        let flash_at = flash.read(cx).at.clone();
        cx.observe(&models.playback, |this, pb, cx| {
            let now = pb.read(cx).now.as_ref().map(|s| (s.video_id.clone(), s.thumbnail.clone()));
            if now != this.showing {
                this.showing = now;
                cx.notify();
            }
        })
        .detach();
        cx.observe(&models.queue, |_, _, cx| cx.notify()).detach();
        cx.observe(&models.lyrics, |_, _, cx| cx.notify()).detach();
        cx.observe(&panels, |_, _, cx| cx.notify()).detach();
        cx.observe(&videos, |_, _, cx| cx.notify()).detach();
        cx.observe(&calm, |_, _, cx| cx.notify()).detach();
        Stage {
            state,
            playback: models.playback.clone(),
            queue: models.queue.clone(),
            lyrics: models.lyrics.clone(),
            panels,
            calm,
            videos,
            flash,
            flash_at,
            stage_at,
            full_at,
            glow,
            lyrics_view,
            queue_list,
            showing: None,
            names: Default::default(),
            wheel: px(0.),
        }
    }

    /// Scrolling the picture is the volume, as in the player view; the dock comes back to show it.
    fn on_wheel(&mut self, ev: &ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
        // A pen or finger pan scrolls, as the web's touch never sends a wheel; only the wheel is
        // the volume.
        if ev.source == ScrollSource::Touch {
            return;
        }
        cx.stop_propagation();
        bar::wheel_volume(&mut self.wheel, ev, &self.state, window);
        self.calm.update(cx, |c, cx| c.wake(cx));
    }

    fn cinema(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let (full, at) = (self.full_at.clone(), self.flash_at.clone());
        let (st, flash, pb) = (self.state.clone(), self.flash.clone(), self.playback.clone());
        div()
            .id("theater-cinema")
            .size_full()
            .bg(gpui::black())
            .cursor_pointer()
            .on_click(move |_, _, cx| toggle(&st, &flash, &pb, cx))
            .on_scroll(cx.listener(Self::on_wheel))
            .child(
                canvas(
                    move |b, _, _| {
                        full.set(Some(b));
                        at.set(Some(b));
                    },
                    |_, _, _, _| {},
                )
                .size_full(),
            )
    }
}

impl Render for Stage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let now = self.playback.read(cx).now.clone();
        let video = self.videos.read(cx).on_stage(now.as_ref());
        if self.videos.read(cx).cinema && video {
            return self.cinema(cx).into_any_element();
        }
        let g = geo(window);
        let theme = cx.theme();
        let (bg, fg, muted, dark) =
            (theme.background, theme.foreground, theme.muted_foreground, theme.is_dark());
        let still = motion::still(cx);
        let enter = motion::enter(cx);
        let l = self.lyrics.read(cx);
        // A song with nothing to read keeps a half-screen column holding one note: no lyrics
        // found, or an instrumental (`LyricsView.svelte`: `missing = !l || l.instrumental`).
        let missing = now.as_ref().is_some_and(|n| {
            l.id == n.video_id && !l.loading && l.lyrics.as_ref().is_none_or(|ly| ly.instrumental)
        });
        let s = sides(self.panels.read(cx), &g, missing);
        let col_pb = if self.calm.read(cx).free { g.header } else { g.dock };
        let both = s.lyrics_col && s.queue;
        let columns = s.lyrics_col || s.queue;
        let gap = if !g.xl {
            40.
        } else if both {
            48.
        } else {
            80.
        };
        let queue_w = if both {
            352.
        } else if g.xl {
            544.
        } else {
            448.
        };
        let row_w = g.w.min(MAX_W) - 2. * g.pad;
        let rest =
            row_w - if s.queue { queue_w + gap } else { 0. } - if s.lyrics_col { gap } else { 0. };
        // `flex-1` beside the lyrics' `flex-[1.2]`.
        let col_w = if s.lyrics_col { rest / 2.2 } else { rest };
        let col_h = g.h - g.header - g.dock;

        // The queue's row for what is playing carries the album link and its year.
        let q = self.queue.read(cx);
        let song = now.as_ref().map(|s| {
            q.items
                .get(q.current)
                .filter(|r| r.video_id == s.video_id)
                .cloned()
                .unwrap_or_else(|| s.clone())
        });
        if let Some(next) = q.items.get(q.current + 1) {
            motion::prefetch(&cover_src(next, 720), window, cx);
        }
        let title = now.as_ref().map_or_else(|| t("player.not_playing"), |n| n.title.clone());

        // The picture's side: whichever is smaller of its column's width and the height the title
        // block leaves; a video spends that height at 16:9. The spotlight (no column) is bigger
        // and its title larger.
        let (ratio, cap, room1) = if columns { (0.065, 36., 104.) } else { (0.07, 48., 128.) };
        let side_for = |room: f32| {
            let s = if video {
                let s = col_w.min((col_h - room) * 16. / 9.);
                if columns {
                    s
                } else {
                    s.min(1536.)
                }
            } else {
                col_w.min(col_h - room).min(if columns { 544. } else { 704. })
            };
            s.max(120.)
        };
        let font = |side: f32| (side * ratio).clamp(24., cap);
        let mut side = side_for(room1);
        // shortcut: a title is taken to need a second line from its length (about half an em a
        // character), where the web measures it; measure if titles are seen running into the dock.
        if title.chars().count() as f32 * font(side) * 0.55 > side {
            side = side_for(room1 + if columns { 42. } else { 56. });
        }
        let (w, h) = if video { (side, side * 9. / 16.) } else { (side, side) };
        let radius = theme::radius_2xl();

        // A new song's cover fades in over the last once loaded, settling from 104% inside its
        // frame (the web's `in:scale` from 94%, turned inside out: D25).
        let art = match &now {
            Some(n) => motion::crossfade(
                "theater-cover",
                &n.video_id,
                &[cover_src(n, 720), cover_src(n, 120)],
                motion::SETTLE,
                &enter,
                window,
                cx,
                move |art, arrived, cx| match art {
                    Some(a) => {
                        let zoom = if still { 1. } else { 1. + 0.04 * (1. - arrived) };
                        zoomed_cover(a, h, radius, zoom)
                    }
                    None => placeholder(px(h), radius, cx).into_any_element(),
                },
            )
            .size_full()
            .into_any_element(),
            None => placeholder(px(h), radius, cx).size_full().into_any_element(),
        };
        let glow = if video { None } else { self.glow.borrow().clone() };
        let (at, vat) = (self.flash_at.clone(), self.stage_at.clone());
        let (st, flash, pb) = (self.state.clone(), self.flash.clone(), self.playback.clone());
        let picture = div()
            .id("theater-art")
            .relative()
            .flex_none()
            .w(px(w))
            .h(px(h))
            .cursor_pointer()
            .on_click(move |_, _, cx| toggle(&st, &flash, &pb, cx))
            .on_scroll(cx.listener(Self::on_wheel))
            .children(glow.map(|g| room::glow(h, g, dark)))
            .child(
                canvas(
                    move |b, _, _| {
                        at.set(Some(b));
                        if video {
                            vat.set(Some(b));
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .child(div().size_full().flex().justify_center().child(div().size(px(h)).child(art)))
            // A hairline round the edge, so a cover the colour of the room keeps its shape.
            .when(!video, |d| {
                d.child(
                    div()
                        .absolute()
                        .inset_0()
                        .rounded(radius)
                        .border_1()
                        .border_color(fg.opacity(0.1)),
                )
            });

        // What is playing, rising in with each new track (`in:fly y: 10`).
        let id = now.as_ref().map(|n| n.video_id.clone());
        let a =
            motion::arrive("theater-title", &id, Duration::from_millis(420), &enter, window, cx);
        let dot = || div().flex_none().text_color(muted.opacity(0.6)).child("•");
        let local = now.as_ref().is_some_and(|n| limusic_core::local::is_local_song(&n.video_id));
        let meta = song.as_ref().map(|s| {
            let album = now
                .as_ref()
                .and_then(|n| n.album.clone())
                .or_else(|| s.album.clone())
                .filter(|a| !a.is_empty());
            let album_id = s.album_id.clone().filter(|_| !local);
            let year = s.year.clone();
            let [artists, albums] = &self.names;
            let size_px = f32::from(window.rem_size()) * if columns { 1. } else { 1.125 };
            let artists = artists.artists("theater-artist", s, size_px, window, cx);
            let album =
                album.map(|a| albums.album("theater-album", &a, album_id, size_px, window, cx));
            div()
                .mt_2()
                .min_w_0()
                .flex()
                .items_baseline()
                .gap_2()
                .text_color(muted)
                .when(columns, |d| d.text_base())
                .when(!columns, |d| d.justify_center().text_lg())
                .when(super::ai::song_is(s, cx), |d| d.child(super::ai::badge(cx)))
                .child(artists.text_color(fg.opacity(0.75)))
                .when_some(album, |d, album| {
                    d.child(dot()).child(album).when_some(year, |d, y| {
                        d.child(dot()).child(selectable("theater-year", y).flex_none())
                    })
                })
        });
        let info = div()
            .relative()
            .top(px(if still { 0. } else { 10. * (1. - a) }))
            .opacity(a)
            .mt(px(if columns { 24. } else { 32. }))
            .child(
                div()
                    .font_family(theme::heading())
                    .font_weight(FontWeight::BOLD)
                    .text_size(px(font(side)))
                    .line_height(relative(1.15))
                    .line_clamp(2)
                    .text_ellipsis()
                    .when(!columns, |d| d.text_center())
                    .child(selectable("theater-title", title)),
            )
            .children(meta);

        let pic_col = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .items_center()
            .justify_center()
            .pb(px(g.dock))
            .child(div().w(px(w)).flex().flex_col().child(picture).child(info));

        // The columns rise in when they appear (`in:fly y: 24`), and the lyrics again when a song
        // with words follows one without. An entrance only: leaving, the picture takes the room at
        // once.
        let fill = || StyleRefinement::default().flex_1().min_h_0().flex().flex_col();
        let rise = |id: &'static str, on: bool, window: &mut Window, cx: &mut App| {
            let a = motion::arrive(id, on, Duration::from_millis(400), &enter, window, cx);
            (if still { 0. } else { 24. * (1. - a) }, a)
        };
        let (ly, la) = rise("theater-lyrics-in", s.lyrics_col, window, cx);
        let lyrics = s.lyrics_col.then(|| {
            let mut d = div()
                .relative()
                .top(px(ly))
                .opacity(la)
                .h_full()
                .min_w_0()
                .flex()
                .flex_col()
                .overflow_hidden()
                .pb(px(col_pb))
                // Uncached, so its sung line redraws alone (see the player view's column).
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .flex_col()
                        .child(AnyView::from(self.lyrics_view.clone())),
                );
            d.style().flex_grow = Some(1.2);
            d.style().flex_shrink = Some(1.);
            d.style().flex_basis = Some(px(0.).into());
            d
        });
        let (qy, qa) = rise("theater-queue-in", s.queue, window, cx);
        let queue = s.queue.then(|| {
            div()
                .relative()
                .top(px(qy))
                .opacity(qa)
                .h_full()
                .w(px(queue_w))
                .flex_none()
                .flex()
                .flex_col()
                .overflow_hidden()
                .pb(px(col_pb))
                .child(AnyView::from(self.queue_list.clone()).cached(fill()))
        });

        div()
            .size_full()
            .relative()
            .flex()
            .flex_col()
            // The floor under the dock, so the controls read over whatever the room is.
            .child(div().absolute().left_0().right_0().bottom_0().h(px(192.)).bg(linear_gradient(
                0.,
                linear_color_stop(bg, 0.),
                linear_color_stop(bg.opacity(0.), 1.),
            )))
            .child(div().h(px(g.header)).flex_none())
            .child(
                div().flex_1().min_h_0().flex().justify_center().child(
                    div()
                        .w_full()
                        .max_w(px(MAX_W))
                        .h_full()
                        .flex()
                        .gap(px(gap))
                        .px(px(g.pad))
                        .child(pic_col)
                        .children(lyrics)
                        .children(queue),
                ),
            )
            .into_any_element()
    }
}

/// The top strip, the clock, the dock, Up next and calm's progress line, over the stage.
pub struct Chrome {
    state: Arc<AppState>,
    playback: Entity<Playback>,
    queue: Entity<Queue>,
    panels: Entity<Panels>,
    calm: Entity<Calm>,
    videos: Entity<video::Videos>,
    seek: Entity<SliderState>,
    volume: Entity<SliderState>,
    bar: Entity<bar::PlayerBar>,
    /// The strip's left text, measured, so a clock on the left sits after it.
    text_w: Rc<Cell<f32>>,
    /// The last Up next, kept through its exit.
    up_next: Option<SongItem>,
    wheel: Pixels,
    /// Karaoke's dot, as last drawn.
    karaoke_dot: super::karaoke::Dot,
    _minute: Task<()>,
    /// Material You's seek line (D130), white at the rest over a video.
    wave: Entity<super::wave::Wave>,
}

impl Chrome {
    pub(super) fn new(
        state: Arc<AppState>,
        models: &super::Models,
        panels: Entity<Panels>,
        calm: Entity<Calm>,
        bar: Entity<bar::PlayerBar>,
        cx: &mut Context<Self>,
    ) -> Self {
        let videos = video::videos(cx);
        let (seek, volume) = {
            let b = bar.read(cx);
            (b.seek.clone(), b.volume.clone())
        };
        cx.observe(&models.playback, |this, _, cx| {
            this.art_wave(cx);
            cx.notify()
        })
        .detach();
        crate::model::on_tick(&models.playback, cx, |_, cx| cx.notify()).detach();
        cx.observe(&models.queue, |_, _, cx| cx.notify()).detach();
        cx.observe(&panels, |_, _, cx| cx.notify()).detach();
        cx.observe(&calm, |_, _, cx| cx.notify()).detach();
        cx.observe(&videos, |this, _, cx| {
            this.art_wave(cx);
            cx.notify()
        })
        .detach();
        cx.observe(&seek, |_, _, cx| cx.notify()).detach();
        cx.observe(&volume, |_, _, cx| cx.notify()).detach();
        // Karaoke's dot on the lyrics button: redrawn only when it changes, not on each progress.
        cx.observe(&super::sleep::model(cx), |_, _, cx| cx.notify()).detach();
        cx.observe(&super::karaoke::model(cx), |this, _, cx| {
            let now = this.playback.read(cx).now.as_ref().map(|s| s.video_id.clone());
            let dot = super::karaoke::dot(now.as_deref(), cx);
            if dot != this.karaoke_dot {
                this.karaoke_dot = dot;
                cx.notify();
            }
        })
        .detach();
        // The clock turns on the minute, paused or not.
        let minute = cx.spawn(async move |this, cx| loop {
            let s = chrono::Timelike::second(&chrono::Local::now()) as u64;
            cx.background_executor().timer(Duration::from_secs(60 - s.min(59))).await;
            let Ok(()) = this.update(cx, |this, cx| {
                if this.panels.read(cx).theater {
                    cx.notify();
                }
            }) else {
                return;
            };
        });
        let me = cx.weak_entity();
        cx.defer(move |cx| {
            me.update(cx, |this, cx| this.art_wave(cx)).ok();
        });
        let wave = cx.new(|cx| {
            super::wave::Wave::new(
                models.playback.clone(),
                seek.clone(),
                super::wave::THEATER,
                false,
                cx,
            )
        });
        Chrome {
            state,
            playback: models.playback.clone(),
            queue: models.queue.clone(),
            panels,
            calm,
            videos,
            seek,
            volume,
            bar,
            text_w: Rc::default(),
            up_next: None,
            wheel: px(0.),
            karaoke_dot: super::karaoke::Dot::Off,
            _minute: minute,
            wave,
        }
    }

    /// The wave's rest of the line turns white over a video, as the rest of the dock's ink does.
    fn art_wave(&self, cx: &mut Context<Self>) {
        let v = self.videos.read(cx);
        let cinema = v.cinema && v.on_stage(self.playback.read(cx).now.as_ref());
        self.wave.update(cx, |w, cx| {
            if w.art != cinema {
                w.art = cinema;
                cx.notify();
            }
        });
    }

    fn on_wheel(&mut self, ev: &ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
        // A pen or finger pan scrolls, as the web's touch never sends a wheel; only the wheel is
        // the volume.
        if ev.source == ScrollSource::Touch {
            return;
        }
        cx.stop_propagation();
        bar::wheel_volume(&mut self.wheel, ev, &self.state, window);
    }

    /// The time in the UI's language's way (`toLocaleTimeString`, hour and minute).
    fn clock_text(&self) -> String {
        time_of_day(&self.state, chrono::Local::now())
    }
}

/// `at` as the clock shows it, hour and minute: the queue's end time reads the same way.
// shortcut: Automatic is 12-hour for English and 24-hour for the rest; upgrade when a locale
// time formatter lands in i18n.rs.
pub(super) fn time_of_day(state: &AppState, at: chrono::DateTime<chrono::Local>) -> String {
    let db = &state.db;
    let h12 = match db.get_setting(CLOCK_FORMAT_KEY).as_deref() {
        Some("12") => true,
        Some("24") => false,
        _ => crate::i18n::current(db.get_setting("locale").as_deref()) == "en",
    };
    at.format(if h12 { "%-I:%M %p" } else { "%H:%M" }).to_string()
}

/// A round ghost button in the dock, at `box_px` with its icon at `icon_px`.
#[allow(clippy::too_many_arguments)]
fn round(
    id: &'static str,
    name: &'static str,
    icon_px: f32,
    box_px: f32,
    label: String,
    color: gpui::Hsla,
    cx: &App,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> gpui_component::button::Button {
    icon_button(id, name, icon_px, label, color, cx, on_click).size(px(box_px))
}

impl Render for Chrome {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let g = geo(window);
        let enter = motion::enter(cx);
        let calm = self.calm.read(cx).on;
        // 1 with the chrome on screen, 0 in calm.
        let shown = motion::follow("theater-calm", !calm, FADE, Easing::Linear, false, window, cx);
        let theme = cx.theme();
        let (primary, bg, tfg, tmuted) =
            (theme.primary, theme.background, theme.foreground, theme.muted_foreground);
        let pb = self.playback.read(cx);
        let q = self.queue.read(cx);
        let now = pb.now.clone();
        let v = self.videos.read(cx);
        let video = v.on_stage(now.as_ref());
        let cinema = v.cinema && video;
        let switch = video::can_switch(now.as_ref(), q, v);
        // Over a video the ink is light whatever the theme: the scrims under the strip and the
        // dock are black.
        let (fg, muted) =
            if cinema { (gpui::white(), gpui::white().opacity(0.8)) } else { (tfg, tmuted) };
        let p = self.panels.read(cx);
        let mut s = sides(p, &g, false);
        // Cinema draws no column, so the strip and Up next speak for the queue.
        s.queue &= !cinema;
        let speed = pb.speed.max(0.01);
        let (position, duration) = (pb.position / speed, pb.duration / speed);
        let pct = if duration > 0. { (position / duration).clamp(0., 1.) as f32 } else { 0. };
        let (playing, volume, live) = (pb.playing, pb.volume, pb.live);
        let episode = super::episode::playing(pb);
        let speed_chip = super::episode::speed_here(pb, cx);
        let can_seek = pb.duration > 0. && !live;
        let song = now.as_ref().map(|s| {
            q.items
                .get(q.current)
                .filter(|r| r.video_id == s.video_id)
                .cloned()
                .unwrap_or_else(|| s.clone())
        });
        let (shuffle, repeat) = (q.shuffle, q.repeat.clone());
        let dynamic = shuffle && q.dynamic;
        let source = q.source_label();

        // The last seconds of a track say what comes after it, so a screen nobody is touching
        // still answers "what's next". Not with the queue on screen, nor on repeat-one.
        let next = match repeat.as_str() {
            "one" => None,
            "all" => q.items.get(q.current + 1).or_else(|| q.items.first()),
            _ => q.items.get(q.current + 1),
        };
        let up = (!s.queue && pb.duration > 30. && pb.duration - pb.position <= 15.)
            .then(|| next.cloned())
            .flatten();
        if up.is_some() {
            self.up_next = up.clone();
        }
        let up_t = motion::follow(
            "theater-up-next",
            up.is_some(),
            Duration::from_millis(350),
            enter.clone(),
            true,
            window,
            cx,
        );
        if up_t == 0. {
            self.up_next = None;
        }

        // The top strip: where the queue came from (the queue column says it itself), the way out.
        let text_w = self.text_w.clone();
        let clock_on = self.state.db.get_setting(CLOCK_KEY).as_deref() == Some("1");
        let left_text = (!s.queue).then(|| {
            div()
                .min_w_0()
                .when(clock_on, |d| d.max_w(px(g.w * 0.3)))
                .child(
                    div()
                        .text_size(px(10.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(muted)
                        .child(
                            t(if source.is_some() {
                                "player.playing_from"
                            } else {
                                "player.now_playing"
                            })
                            .to_uppercase(),
                        ),
                )
                .when_some(source, |d, s| {
                    d.child(
                        div().mt_1().truncate().text_sm().font_weight(FontWeight::MEDIUM).child(s),
                    )
                })
                .child(
                    canvas(
                        move |b, window, _| {
                            let w = f32::from(b.size.width);
                            // The clock after it was placed with last frame's width.
                            if text_w.replace(w) != w {
                                window.refresh();
                            }
                        },
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .inset_0(),
                )
                .relative()
        });
        if s.queue {
            self.text_w.set(0.);
        }
        let header = div()
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .h(px(g.header))
            .px(px(g.pad))
            .flex()
            .items_center()
            .justify_between()
            .gap_6()
            .opacity(shown)
            .text_color(fg)
            .when(cinema, |d| {
                d.bg(linear_gradient(
                    180.,
                    linear_color_stop(gpui::black().opacity(0.75), 0.),
                    linear_color_stop(gpui::black().opacity(0.), 1.),
                ))
            })
            .child(div().min_w_0().children(left_text))
            .child(round(
                "theater-close",
                "Cancel01Icon",
                20.,
                40.,
                format!("{} (Esc)", t("player.exit_theater")),
                muted,
                cx,
                |_, window, cx| set_open(false, window, cx),
            ));

        // The clock: beside the way out, sliding to the corner in calm; or after the strip's text.
        let clock_el = clock_on.then(|| {
            let left = self.state.db.get_setting(CLOCK_SIDE_KEY).as_deref() == Some("left");
            let d = div()
                .absolute()
                .top_0()
                .h(px(g.header))
                .flex()
                .items_center()
                .text_2xl()
                .font_weight(FontWeight::MEDIUM)
                .text_color(fg.opacity(0.6))
                .child(self.clock_text());
            if left {
                let after = self.text_w.get();
                d.left(px(g.pad + if after > 0. { (after + 24.) * shown } else { 0. }))
            } else {
                d.right(px(g.pad + 64. * shown))
            }
        });

        // The dock.
        // A broadcast has no length and no seek: the row is the LIVE pill, in the seek row's 16 px
        // so the dock keeps its size (`TheaterMode.svelte`).
        let seek_row = if live {
            div().h(px(16.)).flex().items_center().justify_center().child(live_badge(cx, cinema))
        } else {
            let held = self.bar.read(cx).seek_row.read(cx).seeking;
            div()
                .flex()
                .items_center()
                .gap_4()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(muted)
                // Fixed slots for the times, or the row twitches as they tick (#463).
                .child(div().w(px(44.)).flex_none().text_right().child(clock(position)))
                .child(if crate::theme::extra(cx).material {
                    let wave = AnyView::from(self.wave.clone())
                        .cached(gpui::StyleRefinement::default().flex_1().min_w_0().h(px(16.)));
                    super::chapters::titled(wave.into_any_element(), cx)
                } else {
                    super::chapters::seek(
                        "theater-seek",
                        &self.seek,
                        !can_seek,
                        held,
                        true,
                        None,
                        cx,
                    )
                })
                .child(div().w(px(44.)).flex_none().child(clock(duration)))
        };

        let st = self.state.clone();
        let call = move |f: fn(Arc<AppState>) -> super::BoxFuture| {
            let st = st.clone();
            move |_: &gpui::ClickEvent, _: &mut Window, _: &mut App| engine(&st, f)
        };
        let local = now.as_ref().is_some_and(|n| limusic_core::local::is_local_song(&n.video_id));
        let pops = cx.global::<super::rating::Ratings>().pops;
        let pa =
            motion::arrive("theater-heart-pop", pops, motion::POP, &Easing::Linear, window, cx);
        let pop = if motion::still(cx) { 1. } else { motion::pop(pa) };
        let left = div().flex_1().min_w_0().flex().items_center().gap_1().when_some(
            song.clone(),
            |d, song| {
                let liked = super::rating::rating_of(&song, cx) == Rating::Like;
                let heart = if liked { "FavouriteIconFill" } else { "FavouriteIcon" };
                let (like, menu) = (song.clone(), song);
                let more = button("theater-more")
                    .custom(ghost(muted, cx))
                    .icon(Icon::new(Hi("MoreVerticalIcon")))
                    .with_size(px(20. / 0.75))
                    .size(px(40.))
                    .tooltip(t("a11y.track_options"))
                    .dropdown_menu_with_anchor(Anchor::BottomLeft, move |m, window, cx| {
                        tracks::track_menu(m, &menu, tracks::From::Bar, window, cx)
                    });
                d.when(!local, |d| {
                    d.child(
                        round(
                            "theater-like",
                            heart,
                            20.,
                            40.,
                            t("common.like"),
                            if liked { primary } else { muted },
                            cx,
                            move |_, _, cx| super::rating::toggle_like(&like, cx),
                        )
                        .icon(if pop == 1. {
                            Icon::new(Hi(heart))
                        } else {
                            Icon::default()
                                .path(format!("soft/icons/{heart}.svg"))
                                .transform(Transformation::scale(size(pop, pop)))
                        }),
                    )
                })
                .child(more)
                .when(switch, |d| {
                    d.child(div().ml_2().child(video::switch(&self.videos, &self.queue, cx)))
                })
            },
        );

        let (repeat_icon, repeat_label) = bar::repeat_face(&repeat);
        let (step, step_icon) = if g.short { (40., 20.) } else { (48., 24.) };
        let st = self.state.clone();
        // A podcast episode: its speed in shuffle's place, the skips round play (#500).
        let first = if speed_chip {
            super::episode::speed_chip("theater-speed", 40., 14., muted, window, cx)
        } else {
            round(
                "theater-shuffle",
                if dynamic { "DynamicShuffleIcon" } else { "ShuffleIcon" },
                18.,
                40.,
                t(if dynamic { "player.dynamic_shuffle" } else { "player.shuffle" }),
                if shuffle { primary } else { muted },
                cx,
                call(|st| Box::pin(async move { st.toggle_shuffle().await })),
            )
            .into_any_element()
        };
        let skip = |back: bool, cx: &App| {
            let (by, name, label) = super::episode::skip_now(back, cx);
            let id = if back { "theater-skip-back" } else { "theater-skip-forward" };
            let pb = self.playback.clone();
            div()
                .id(id)
                .flex_none()
                .child(round(id, name, 20., 40., label, fg.opacity(0.9), cx, move |_, _, cx| {
                    super::episode::skip(&pb, by, cx)
                }))
                .context_menu(move |m, _, cx| super::episode::length_menu(m, back, cx))
        };
        let (back, forward) = (episode.then(|| skip(true, cx)), episode.then(|| skip(false, cx)));
        // Material You's play button squares off while playing (`button[data-theater-play]`).
        let m3_playing = motion::follow(
            "theater-shape",
            playing,
            motion::slow(cx),
            motion::moving(cx),
            false,
            window,
            cx,
        );
        let transport = div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(if g.xl { 12. } else { 8. }))
            .child(first)
            .child(round(
                "theater-prev",
                "PreviousIcon",
                step_icon,
                step,
                t("player.previous"),
                fg.opacity(0.9),
                cx,
                call(|st| Box::pin(async move { st.prev_in_queue().await })),
            ))
            .children(back)
            .child(
                round(
                    "theater-toggle",
                    if playing { "PauseIcon" } else { "PlayIcon" },
                    if g.short { 24. } else { 28. },
                    if g.short { 48. } else { 64. },
                    t(if playing { "player.pause" } else { "player.play" }),
                    fg,
                    cx,
                    call(|st| Box::pin(async move { st.resume_or_toggle().await })),
                )
                .primary()
                .squeeze(Some((px(motion::lerp(32., 18., m3_playing)), px(14.))))
                .mx_1(),
            )
            .children(forward)
            .child(round(
                "theater-next",
                "NextIcon",
                step_icon,
                step,
                t("player.next"),
                fg.opacity(0.9),
                cx,
                call(|st| Box::pin(async move { st.next_in_queue().await })),
            ))
            .child(round(
                "theater-repeat",
                repeat_icon,
                18.,
                40.,
                repeat_label,
                if repeat == "off" || repeat.is_empty() { muted } else { primary },
                cx,
                move |_, _, _| engine(&st, |st| Box::pin(async move { st.cycle_repeat().await })),
            ));

        // What the stage shows (one pill, so it reads as a view switch), the volume, cinema.
        let roomy = g.roomy;
        // Karaoke's switch is in the lyrics footer: with the column closed, the dot says it is on,
        // and where (as on the player bar's lyrics button).
        self.karaoke_dot = super::karaoke::dot(now.as_ref().map(|s| s.video_id.as_str()), cx);
        let dot = if s.lyrics_col { super::karaoke::Dot::Off } else { self.karaoke_dot };
        let lyrics_dot = super::karaoke::dot_el(dot, cx).map(|d| d.into_any_element());
        let lyrics_label =
            if lyrics_dot.is_some() { t("karaoke.lyrics_hint") } else { t("player.lyrics") };
        let side = |id: &'static str,
                    name: &'static str,
                    label: String,
                    on: bool,
                    lyrics: bool,
                    dot: Option<gpui::AnyElement>| {
            div()
                .id(id)
                .relative()
                .size_8()
                .rounded(theme::radius_4xl())
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .when(on, |d| d.bg(fg.opacity(0.1)))
                .hover(move |s| s.bg(fg.opacity(0.1)))
                .tooltip(move |window, cx| {
                    gpui_component::tooltip::Tooltip::new(label.clone()).build(window, cx)
                })
                .on_click(move |_, _, cx| toggle_side(lyrics, roomy, cx))
                .child(icon(name).size_4().text_color(if on { primary } else { muted }))
                .children(dot)
        };
        let pill = (g.wide && !cinema).then(|| {
            div()
                .flex()
                .items_center()
                .gap_0p5()
                .rounded(theme::radius_4xl())
                .bg(fg.opacity(0.06))
                .p_1()
                .child(side(
                    "theater-lyrics",
                    "Mic01Icon",
                    lyrics_label,
                    s.lyrics,
                    true,
                    lyrics_dot,
                ))
                .child(side(
                    "theater-queue",
                    "Queue01Icon",
                    t("player.queue"),
                    s.queue,
                    false,
                    None,
                ))
        });
        let st = self.state.clone();
        let held = self.bar.read(cx).volume_held;
        let volume_group = div()
            .id("theater-volume")
            .flex()
            .items_center()
            .gap_1()
            .on_scroll(cx.listener(Self::on_wheel))
            .child(round(
                "theater-mute",
                if volume == 0 { "VolumeMute02Icon" } else { "VolumeHighIcon" },
                18.,
                36.,
                t(if volume == 0 { "player.unmute" } else { "player.mute" }),
                muted,
                cx,
                move |_, _, _| bar::toggle_mute(&st),
            ))
            .child(div().w(px(if g.xl { 112. } else { 96. })).flex().child(range(
                "theater-volume-range",
                &self.volume,
                false,
                held,
                cx,
            )));
        let videos = self.videos.clone();
        let cinema_button = video.then(|| {
            let label =
                t(if cinema { "player.exit_fullscreen_video" } else { "player.fullscreen_video" });
            round(
                "theater-cinema",
                if cinema { "MinimizeScreenIcon" } else { "FullScreenIcon" },
                20.,
                40.,
                format!("{label} (F)"),
                muted,
                cx,
                move |_, window, cx| video::set_cinema(!cinema, &videos, window, cx),
            )
        });
        let remote = super::devices::model(cx).read(cx).remote();
        let sleep =
            if remote { None } else { super::sleep::pill("theater-sleep", g.wide, fg, window, cx) };
        let right = div()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .justify_end()
            .gap_3()
            .children(sleep)
            .children(pill)
            .child(volume_group)
            .children(cinema_button);

        let calm_e = self.calm.clone();
        let dock = div().absolute().left_0().right_0().bottom_0().flex().justify_center().child(
            div()
                .id("theater-dock")
                .w_full()
                .max_w(px(MAX_W))
                .px(px(g.pad))
                .pt(px(if g.short { 8. } else { 12. }))
                .pb(px(if g.short { 16. } else { 28. }))
                .opacity(shown)
                .text_color(fg)
                .on_hover(move |on, _, cx| calm_e.update(cx, |c, cx| c.over(*on, cx)))
                .child(seek_row)
                .child(
                    div()
                        .mt(px(if g.short { 6. } else { 12. }))
                        .flex()
                        .items_center()
                        .gap_6()
                        .child(left)
                        .child(transport)
                        .child(right),
                ),
        );

        let live_card = up.is_some();
        let up_next = self.up_next.clone().filter(|_| up_t > 0.).map(|n| {
            let title = SharedString::from(n.title.clone());
            div()
                .id("theater-up-next")
                .occlude()
                .absolute()
                .right(px(g.pad - if motion::still(cx) { 0. } else { 24. * (1. - up_t) }))
                .bottom(px(g.dock + 16.))
                .w(px(320.))
                .opacity(up_t)
                .flex()
                .items_center()
                .gap_3()
                .p(px(10.))
                .pr_4()
                .rounded(theme::radius_2xl())
                .border_1()
                .border_color(tfg.opacity(0.1))
                .bg(gpui::Hsla { a: 0.8, ..bg })
                // Leaving, it names a song that may already play: a click then would skip it.
                .when(live_card, |d| {
                    let st = self.state.clone();
                    d.hover(move |s| s.bg(bg)).cursor_pointer().on_click(move |_, _, _| {
                        engine(&st, |st| Box::pin(async move { st.next_in_queue().await }))
                    })
                })
                .child(cover(&n, 48., theme::radius_lg(), 120, cx))
                .child(
                    div()
                        .min_w_0()
                        .child(
                            div()
                                .text_size(px(10.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(primary)
                                .child(t("player.up_next").to_uppercase()),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(tfg)
                                .child(title),
                        )
                        .child(
                            div().truncate().text_xs().text_color(tmuted).child(n.artists.clone()),
                        ),
                )
        });

        // In calm the scrubber comes down to a hairline along the bottom edge.
        let hairline = div()
            .absolute()
            .left_0()
            .right_0()
            .bottom_0()
            .h(px(3.))
            .bg(fg.opacity(0.1))
            .opacity(1. - shown)
            .child(div().h_full().w(relative(pct)).bg(primary));

        div()
            .size_full()
            .relative()
            // The floor under the dock in cinema, strong enough for the controls over a white frame.
            .when(cinema, |d| {
                d.child(
                    div().absolute().left_0().right_0().bottom_0().h(px(224.)).opacity(shown).bg(
                        linear_gradient(
                            0.,
                            linear_color_stop(gpui::black().opacity(0.85), 0.),
                            linear_color_stop(gpui::black().opacity(0.), 1.),
                        ),
                    ),
                )
            })
            .child(header)
            .children(clock_el)
            .child(dock)
            .children(up_next)
            .when(shown < 1., |d| d.child(hairline))
    }
}

#[cfg(test)]
mod tests {
    use super::{switched, Still};

    #[test]
    fn one_column_turns_the_other_off_below_90rem() {
        // Lyrics on (the default), the queue switched on: the lyrics make way.
        assert_eq!(switched(false, false, true, false), (false, true));
        // Wide enough for both: they stay together.
        assert_eq!(switched(false, true, true, false), (true, true));
        // A pair saved on a wide screen shows the queue here; the lyrics switch takes over.
        assert_eq!(switched(true, false, true, true), (true, false));
        // On a wide screen the same press turns the lyrics off.
        assert_eq!(switched(true, true, true, true), (false, true));
        assert_eq!(switched(false, false, false, true), (false, false));
    }

    /// One step of the window: the rule decides, the system takes the call, and it is recorded.
    fn step(still: &mut Still) -> (bool, Option<bool>) {
        let hidden = still.hidden();
        let asked = still.settle();
        if let Some(taken) = asked {
            still.told(taken);
        }
        (hidden, asked)
    }

    #[test]
    fn the_pointer_goes_with_the_chrome_and_any_wake_brings_it_back() {
        let mut still = Still::new(true, true, true);

        // Playing and still long enough: the chrome goes, and one call hides the pointer with it.
        still.ticked();
        assert_eq!(step(&mut still), (true, Some(true)));

        // A pointer that moved, a key, a click, the window waking: both come back, at once.
        still.wake();
        assert_eq!(step(&mut still), (false, Some(false)));
        // Awake and settled again: one show, never one a frame.
        assert_eq!(step(&mut still), (false, None));

        // Paused, the still seconds change nothing: a screen with no controls reads as frozen.
        still.plays(false);
        still.wake();
        still.ticked();
        assert_eq!(step(&mut still), (false, None));

        // A pointer resting on the dock keeps the chrome, and the pointer, on screen.
        still.plays(true);
        still.over(true);
        assert_eq!(step(&mut still), (false, None));

        // Playing again with the dock left: calm comes back and hides both.
        still.over(false);
        assert_eq!(step(&mut still), (true, Some(true)));

        // Out of theater: the timer that outlives the view hides nothing in the rest of the app.
        still.theater(false);
        assert_eq!(step(&mut still), (false, Some(false)));
        still.ticked();
        assert_eq!(step(&mut still), (false, None));

        // A window in the background hides nothing either, and hides again once it has the user.
        still.theater(true);
        still.wake();
        assert_eq!(step(&mut still), (false, None));
        still.ticked();
        still.active(false);
        assert_eq!(step(&mut still), (false, None));
        still.active(true);
        assert_eq!(step(&mut still), (true, Some(true)));
    }
}
