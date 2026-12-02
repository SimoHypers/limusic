//! The now-playing view (`NowPlaying.svelte`), new layout, tabbed: the cover and what is playing
//! on the stage, the queue and the lyrics as tabs in a column beside it. It covers the page, not
//! the sidebar or the player bar.
// shortcut: the new tabbed layout only. The classic layout, the untabbed one, theater mode and the
// mini player are not ported; nor is the cover-lit room behind the stage (a blurred wash of the
// cover, its glow), which needs the cover baked into a small blurred bitmap per track.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    canvas, div, prelude::*, px, relative, size, AnyView, Bounds, Context, Entity, FontWeight,
    Pixels, SharedString, StyleRefinement, TransformationMatrix, Window,
};
use gpui_component::tab::TabBar;
use gpui_component::ActiveTheme as _;
use limusic_core::state::AppState;

use super::widgets::*;
use super::{engine, motion, CoverLyric, LyricsView, Models, Panels, QueueList, Tab, BAR_H};
use crate::i18n::t;
use crate::model::{Playback, Queue};
use crate::theme;

/// The sidebar's width, which the view does not cover.
pub(super) const SIDEBAR_W: f32 = 240.;

/// The stage shows from `md` up; narrower, the tabs take the whole view.
fn has_stage(window: &Window) -> bool {
    window.viewport_size().width >= px(768.)
}

/// The tabs column: `md:w-[22rem] xl:w-[26rem]`.
fn column_w(window: &Window) -> f32 {
    if window.viewport_size().width >= px(1280.) {
        416.
    } else {
        352.
    }
}

/// The stage's side padding: `px-6 lg:px-10`.
fn stage_pad(window: &Window) -> f32 {
    if window.viewport_size().width >= px(1024.) {
        40.
    } else {
        24.
    }
}

/// The cover's side: whichever is smaller of the stage's width and the height the title block
/// leaves (11rem under the picture), capped so a 720px cover is not stretched across a 4K window.
pub(super) fn art_side(window: &Window, panels: &Panels) -> f32 {
    let vp = window.viewport_size();
    let column = if panels.big { 0. } else { column_w(window) };
    let width = f32::from(vp.width) - SIDEBAR_W - column - 2. * stage_pad(window);
    // The bar, the stage's `pt-4 pb-6`, and the 40px row with the way out.
    let height = f32::from(vp.height) - BAR_H - 16. - 24. - 40.;
    width.min(height - 176.).min(704.).max(120.)
}

pub struct NowPlaying {
    state: Arc<AppState>,
    playback: Entity<Playback>,
    queue: Entity<Queue>,
    panels: Entity<Panels>,
    queue_list: Entity<QueueList>,
    lyrics_view: Entity<LyricsView>,
    cover_lyric: Entity<CoverLyric>,
    flash: Entity<Flash>,
    /// Where the stage's cover is, for the flash. Held here: reading the flash's entity while
    /// rendering would redraw this view on every frame of it.
    flash_at: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// The song drawn, so a position tick does not re-render the stage.
    showing: Option<(String, Option<String>)>,
}

impl NowPlaying {
    pub(super) fn new(
        state: Arc<AppState>,
        models: &Models,
        panels: Entity<Panels>,
        queue_list: Entity<QueueList>,
        lyrics_view: Entity<LyricsView>,
        cover_lyric: Entity<CoverLyric>,
        flash: Entity<Flash>,
        cx: &mut Context<Self>,
    ) -> Self {
        let flash_at = flash.read(cx).at.clone();
        cx.observe(&models.playback, |this, pb, cx| {
            let now = pb.read(cx).now.as_ref().map(|s| (s.video_id.clone(), s.thumbnail.clone()));
            if now != this.showing {
                this.showing = now;
                cx.notify();
            }
        })
        .detach();
        // The year comes from the queue row, which can learn it after the track starts.
        cx.observe(&models.queue, |_, _, cx| cx.notify()).detach();
        cx.observe(&panels, |_, _, cx| cx.notify()).detach();
        NowPlaying {
            state,
            playback: models.playback.clone(),
            queue: models.queue.clone(),
            panels,
            queue_list,
            lyrics_view,
            cover_lyric,
            flash,
            flash_at,
            showing: None,
        }
    }
}

impl Render for NowPlaying {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (bg, fg, muted) = (theme.background, theme.foreground, theme.muted_foreground);
        let hairline = fg.opacity(0.1);
        let p = self.panels.read(cx);
        let (tab, big) = (p.tab, p.big);
        let side = art_side(window, p);
        let stage = has_stage(window) && !big;
        let pb = self.playback.read(cx);
        let now = pb.now.clone();
        let q = self.queue.read(cx);
        let year = q
            .items
            .get(q.current)
            .filter(|r| Some(&r.video_id) == now.as_ref().map(|n| &n.video_id))
            .and_then(|r| r.year.clone());
        let fill = || StyleRefinement::default().flex_1().min_h_0().flex().flex_col();
        // The next song's big cover, fetched while the view is open.
        if let Some(next) = q.items.get(q.current + 1).cloned() {
            motion::prefetch(&cover_src(&next, 720), window, cx);
        }

        let stage_el = stage.then(|| {
            let panels = self.panels.clone();
            let way_out = icon_button(
                "np-minimize",
                "ArrowDown01Icon",
                20.,
                t("player.minimize_player"),
                muted,
                cx,
                move |_, _, cx| {
                    panels.update(cx, |p, cx| {
                        p.set_player(false);
                        cx.notify();
                    })
                },
            )
            .size(px(36.));
            // A new song's cover fades in over the last one once it has loaded, settling from
            // 104% to its size inside its frame as it does (the web's `in:scale` from 96%, turned
            // inside out: GPUI draws a picture's edges on whole pixels, so a picture smaller than
            // its frame would step; zoomed inside it, it moves by a fraction of a pixel). The 120
            // the bar already has stands in until the 720 lands, or if Google has no 720.
            let radius = theme::radius_2xl();
            let still = motion::still(cx);
            let picture = match &now {
                Some(s) => motion::crossfade(
                    "np-cover",
                    &s.video_id,
                    &[cover_src(s, 720), cover_src(s, 120)],
                    motion::SETTLE,
                    &motion::enter(cx),
                    window,
                    cx,
                    move |art, arrived, cx| match art {
                        Some(a) => {
                            let zoom = if still { 1. } else { 1. + 0.04 * (1. - arrived) };
                            zoomed_cover(a, side, radius, zoom)
                        }
                        None => placeholder(px(side), radius, cx).into_any_element(),
                    },
                )
                .size_full()
                .into_any_element(),
                None => placeholder(px(side), radius, cx).size_full().into_any_element(),
            };
            let title_size = (side * 0.06).clamp(20., 32.);
            let dot = || div().flex_none().text_color(muted.opacity(0.6)).child("•");
            let info = now.as_ref().map(|s| {
                div()
                    .mt_3()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .font_family(theme::heading())
                            .font_weight(FontWeight::BOLD)
                            .text_size(px(title_size))
                            .line_height(relative(1.15))
                            .line_clamp(2)
                            .child(s.title.clone()),
                    )
                    .child(
                        div()
                            .mt_0p5()
                            .min_w_0()
                            .flex()
                            .items_baseline()
                            .gap_2()
                            .text_base()
                            .text_color(muted)
                            .child(div().min_w_0().truncate().child(s.artists.clone()))
                            .when_some(s.album.clone().filter(|a| !a.is_empty()), |d, album| {
                                d.child(dot())
                                    .child(div().min_w_0().truncate().child(album))
                                    .when_some(year.clone(), |d, y| {
                                        d.child(dot()).child(div().flex_none().child(y))
                                    })
                            }),
                    )
            });
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .px(px(stage_pad(window)))
                .pt_4()
                .pb_6()
                .child(div().h_10().flex_none().flex().items_center().child(way_out))
                .child(
                    div().flex_1().min_h_0().flex().items_center().justify_center().child(
                        div()
                            .w(px(side))
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .id("np-art")
                                    .relative()
                                    .size(px(side))
                                    .cursor_pointer()
                                    // Clicking the picture plays or pauses, and flashes which.
                                    .on_click({
                                        let st = self.state.clone();
                                        let (flash, pb) =
                                            (self.flash.clone(), self.playback.clone());
                                        move |_, _, cx| {
                                            // Read before the toggle: its event is a round trip away.
                                            let play = !pb.read(cx).playing;
                                            flash.update(cx, |f, cx| {
                                                f.start(play);
                                                cx.notify();
                                            });
                                            engine(&st, |st| {
                                                Box::pin(async move { st.resume_or_toggle().await })
                                            })
                                        }
                                    })
                                    .child({
                                        let at = self.flash_at.clone();
                                        canvas(move |b, _, _| at.set(Some(b)), |_, _, _, _| {})
                                            .absolute()
                                            .inset_0()
                                    })
                                    .child(picture)
                                    // A hairline inside the picture's edge, so a dark cover keeps its shape.
                                    .child(
                                        div()
                                            .absolute()
                                            .inset_0()
                                            .rounded(theme::radius_2xl())
                                            .border_1()
                                            .border_color(hairline),
                                    ),
                            )
                            .child(self.cover_lyric.clone())
                            .children(info),
                    ),
                )
        });

        let panels = self.panels.clone();
        let enlarge = (tab == Tab::Lyrics).then(|| {
            icon_button(
                "np-enlarge",
                if big { "Minimize01Icon" } else { "Maximize01Icon" },
                16.,
                t(if big { "player.shrink_lyrics" } else { "player.enlarge_lyrics" }),
                muted,
                cx,
                move |_, _, cx| {
                    panels.update(cx, |p, cx| {
                        p.big = !p.big;
                        cx.notify();
                    })
                },
            )
        });
        let tabs = div()
            .flex_none()
            .flex()
            .items_center()
            .gap_2()
            .px_4()
            .pt_3()
            .when(big, |d| d.justify_end())
            .when(!big, |d| {
                let panels = self.panels.clone();
                let tabs = [
                    (Tab::Queue, "Queue01Icon", "player.queue"),
                    (Tab::Lyrics, "Mic01Icon", "player.lyrics"),
                ];
                d.child(
                    TabBar::new("np-tabs")
                        .underline()
                        .flex_1()
                        .selected_index(tabs.iter().position(|(x, ..)| *x == tab).unwrap_or(0))
                        .on_click(move |ix, _, cx| {
                            let to = tabs[*ix].0;
                            panels.update(cx, |p, cx| {
                                p.set_tab(to);
                                cx.notify();
                            })
                        })
                        .children(
                            tabs.iter().map(|&(_, icon_name, key)| icon_tab(icon_name, t(key))),
                        ),
                )
            })
            .children(enlarge);
        let body = match tab {
            Tab::Queue => AnyView::from(self.queue_list.clone()),
            Tab::Lyrics => AnyView::from(self.lyrics_view.clone()),
        };
        let column = div()
            .h_full()
            .flex()
            .flex_col()
            .when(stage, |d| {
                d.w(px(column_w(window))).flex_none().border_l_1().border_color(hairline)
            })
            .when(!stage, |d| d.flex_1().min_w_0())
            .bg(bg.opacity(0.55))
            .child(tabs)
            .child(body.cached(fill()));

        div().size_full().flex().bg(bg).children(stage_el).child(column)
    }
}

/// The play or pause that flashes over the stage's cover when it is clicked (`toggle` in
/// NowPlaying.svelte): in from 70% over 150 ms, out to 130% over 320 ms once 220 ms have passed
/// since the last click, both cubicOut and fading. Its own small view, drawn by the shell over the
/// now-playing view, which never redraws for it (D24): the stage writes where its cover is and
/// this paints there. The plate and the icon are SVGs scaled on the GPU, so they grow by fractions
/// of a pixel where a resized element would step (D25).
pub struct Flash {
    /// When it came in, the last click, and whether that click played.
    shown: Option<(Instant, Instant, bool)>,
    /// The stage cover's bounds as last laid out, in window coordinates.
    at: Rc<Cell<Option<Bounds<Pixels>>>>,
}

const FLASH_IN: Duration = Duration::from_millis(150);
const FLASH_HOLD: Duration = Duration::from_millis(220);
const FLASH_OUT: Duration = Duration::from_millis(320);
/// The plate (`rounded-full bg-black/55 p-3.5` round a 28px icon), its edge a pixel-wide ramp so
/// it grows smoothly when scaled (front.rs `soften` says why).
const PLATE: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 56 56"><radialGradient id="g" cx="28" cy="28" r="28" gradientUnits="userSpaceOnUse"><stop offset="0.964"/><stop offset="1" stop-opacity="0"/></radialGradient><circle cx="28" cy="28" r="28" fill="url(#g)"/></svg>"#;

impl Flash {
    pub fn new() -> Self {
        Flash { shown: None, at: Rc::default() }
    }

    /// A click while it shows keeps it up with the new icon; once it is leaving, it comes back in.
    fn start(&mut self, play: bool) {
        let now = Instant::now();
        let came = self.shown.filter(|s| now - s.1 < FLASH_HOLD).map_or(now, |s| s.0);
        self.shown = Some((came, now, play));
    }
}

impl Render for Flash {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some((came, last, play)) = self.shown else { return div() };
        let now = Instant::now();
        let out = now.saturating_duration_since(last + FLASH_HOLD).as_secs_f32()
            / FLASH_OUT.as_secs_f32();
        if out >= 1. {
            self.shown = None;
            return div();
        }
        window.request_animation_frame();
        let ease = motion::enter(cx);
        let (grow, alpha) = if out > 0. {
            let e = ease.sample(out);
            (1. + 0.3 * e, 1. - e)
        } else {
            let e = ease.sample(((now - came).as_secs_f32() / FLASH_IN.as_secs_f32()).min(1.));
            (0.7 + 0.3 * e, e)
        };
        let grow = if motion::still(cx) { 1. } else { grow };
        let at = self.at.get();
        let icon = if play { "soft/icons/PlayIcon.svg" } else { "soft/icons/PauseIcon.svg" };
        let icon = SharedString::from(icon);
        div().child(
            canvas(
                |_, _, _| {},
                move |_, _, window, cx| {
                    let Some(b) = at else { return };
                    let (c, sf) = (b.center(), window.scale_factor());
                    // About the cover's centre, as `Svg::with_transformation` does.
                    let m = TransformationMatrix::unit()
                        .translate(c.scale(sf))
                        .scale(size(grow, grow))
                        .translate(c.scale(-sf));
                    let plate = Bounds::centered_at(c, size(px(56.), px(56.)));
                    let shade = gpui::black().opacity(0.55 * alpha);
                    let _ =
                        window.paint_svg(plate, "flash-plate".into(), Some(PLATE), m, shade, cx);
                    let glyph = Bounds::centered_at(c, size(px(28.), px(28.)));
                    let white = gpui::white().opacity(alpha);
                    let _ = window.paint_svg(glyph, icon.clone(), None, m, white, cx);
                },
            )
            .absolute()
            .size_0(),
        )
    }
}
