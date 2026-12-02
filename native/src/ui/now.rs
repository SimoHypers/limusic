//! The now-playing view (`NowPlaying.svelte`), new layout, tabbed: the cover and what is playing
//! on the stage, the queue and the lyrics as tabs in a column beside it. It covers the page, not
//! the sidebar or the player bar.
// shortcut: the new tabbed layout only. The classic layout, the untabbed one, theater mode and the
// mini player are not ported; nor is the cover-lit room behind the stage (a blurred wash of the
// cover, its glow), which needs the cover baked into a small blurred bitmap per track.

use std::sync::Arc;

use gpui::{
    div, img, prelude::*, px, relative, AnyView, Context, Entity, FontWeight, SharedUri,
    StyleRefinement, Window,
};
use gpui_component::ActiveTheme as _;
use limusic_core::state::AppState;

use super::widgets::*;
use super::{engine, CoverLyric, LyricsView, Models, Panels, QueueList, Tab, BAR_H};
use crate::i18n::t;
use crate::model::{Playback, Queue};
use crate::theme;

/// The sidebar's width, which the view does not cover.
const SIDEBAR_W: f32 = 240.;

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
        cx: &mut Context<Self>,
    ) -> Self {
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
            showing: None,
        }
    }

    fn tab(
        &self,
        tab: Tab,
        icon_name: &str,
        label: String,
        active: bool,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.theme();
        let (fg, muted) = (theme.foreground, theme.muted_foreground);
        let panels = self.panels.clone();
        div()
            .id(("np-tab", tab as usize))
            .relative()
            .h(px(36.))
            .px_0p5()
            .flex()
            .items_center()
            .gap_2()
            .text_sm()
            .font_weight(FontWeight::MEDIUM)
            .cursor_pointer()
            .text_color(if active { fg } else { muted })
            .hover(move |s| s.text_color(fg))
            .on_click(move |_, _, cx| {
                panels.update(cx, |p, cx| {
                    p.set_tab(tab);
                    cx.notify();
                })
            })
            .child(icon(icon_name).size(px(16.)).text_color(if active { fg } else { muted }))
            .child(label)
            // The line under the open tab.
            .when(active, |d| {
                d.child(div().absolute().left_0().right_0().bottom(px(1.)).h(px(2.)).bg(fg))
            })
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

        let stage_el = stage.then(|| {
            let panels = self.panels.clone();
            let way_out = bare_icon_button(
                "np-minimize",
                "ArrowDown01Icon",
                20.,
                t("player.minimize_player"),
                muted,
                move |_, _, cx| {
                    panels.update(cx, |p, cx| {
                        p.set_player(false);
                        cx.notify();
                    })
                },
            )
            .size(px(36.))
            .hover(move |s| s.bg(hairline));
            let picture = match now
                .as_ref()
                .and_then(|s| s.thumbnail.clone())
                .filter(|u| u.starts_with("http"))
            {
                // Google's CDN does not serve every size for every image: the 120 the bar has
                // already loaded stands in when the big one fails.
                Some(url) => {
                    let small = SharedUri::from(thumb(&url, 120));
                    let radius = theme::radius_2xl();
                    img(SharedUri::from(thumb(&url, 720)))
                        .size_full()
                        .rounded(radius)
                        .object_fit(gpui::ObjectFit::Cover)
                        .with_fallback(move || {
                            img(small.clone())
                                .size_full()
                                .rounded(radius)
                                .object_fit(gpui::ObjectFit::Cover)
                                .into_any_element()
                        })
                        .into_any_element()
                }
                None => {
                    placeholder(px(side), theme::radius_2xl(), cx).size_full().into_any_element()
                }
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
                                    // Clicking the picture plays or pauses.
                                    .on_click({
                                        let st = self.state.clone();
                                        move |_, _, _| {
                                            engine(&st, |st| {
                                                Box::pin(async move { st.resume_or_toggle().await })
                                            })
                                        }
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
            bare_icon_button(
                "np-enlarge",
                if big { "Minimize01Icon" } else { "Maximize01Icon" },
                16.,
                t(if big { "player.shrink_lyrics" } else { "player.enlarge_lyrics" }),
                muted,
                move |_, _, cx| {
                    panels.update(cx, |p, cx| {
                        p.big = !p.big;
                        cx.notify();
                    })
                },
            )
            .hover(move |s| s.bg(hairline))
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
                d.child(
                    div()
                        .flex_1()
                        .flex()
                        .items_center()
                        .gap_5()
                        .child(self.tab(
                            Tab::Queue,
                            "Queue01Icon",
                            t("player.queue"),
                            tab == Tab::Queue,
                            cx,
                        ))
                        .child(self.tab(
                            Tab::Lyrics,
                            "Mic01Icon",
                            t("player.lyrics"),
                            tab == Tab::Lyrics,
                            cx,
                        )),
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
