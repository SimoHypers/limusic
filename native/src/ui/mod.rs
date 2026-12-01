//! The window: sidebar, the page or the now-playing view, the queue and lyrics side panels, and
//! the player bar.
//!
//! Every stable region is its own entity drawn through `AnyView::cached`, notified only when its
//! own state changes: GPUI re-renders whatever is not cached on every frame anything asks for, the
//! player bar asks four times a second while playing, and a lyric sweep asks every frame. A cached
//! view is laid out as its own root, so its root element is `size_full()`. A view that animates
//! re-renders its ancestors with it, so those stay cheap: the shell and the now-playing view hold
//! little more than cached children.

mod bar;
mod lyrics;
mod now;
mod queue;
mod search;
mod widgets;

use std::sync::Arc;

use gpui::{
    div, prelude::*, px, size, AnyView, App, Bounds, Context, Entity, FocusHandle, KeyDownEvent,
    SharedString, StyleRefinement, TitlebarOptions, Window, WindowBounds, WindowOptions,
};
use gpui_component::{ActiveTheme as _, Root};
use limusic_core::rt;
use limusic_core::state::AppState;
use serde_json::Value;
use tokio::sync::mpsc::UnboundedReceiver;

use crate::front::Msg;
use crate::i18n::t;
use crate::model::{NowLyrics, Playback, Queue};
pub use bar::PlayerBar;
pub use lyrics::{CoverLyric, LyricsView};
pub use now::NowPlaying;
pub use queue::QueueList;
pub use search::SearchPage;
use widgets::*;

/// The player bar's height: `py-3` around the transport (36) over the seek row (16), and its border.
const BAR_H: f32 = 81.;
/// The side panels' width (`w-80`).
const PANEL_W: f32 = 320.;

pub fn open(state: Arc<AppState>, mut rx: UnboundedReceiver<Msg>, cx: &mut App) {
    // What happened before the window listened, then only what changes after: drop the events
    // already queued, since the snapshot is at least as new as each of them.
    while rx.try_recv().is_ok() {}
    let (pb, q) =
        rt::block_on(async { (state.playback_snapshot().await, state.queue_snapshot().await) });
    let playback = cx.new(|_| Playback::from_snapshot(&pb));
    let queue = cx.new(|_| Queue::from_snapshot(&q));
    let lyrics = cx.new(|_| NowLyrics::default());

    let bounds = Bounds::centered(None, size(px(1200.), px(800.)), cx);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions { title: Some("Limusic".into()), ..Default::default() }),
        app_id: Some("limusic-native".into()),
        // The app's hard floor (#703).
        window_min_size: Some(size(px(640.), px(620.))),
        ..Default::default()
    };
    let models =
        Models { playback: playback.clone(), queue: queue.clone(), lyrics: lyrics.clone() };
    let st = state.clone();
    let window = cx
        .open_window(options, |window, cx| {
            let shell = cx.new(|cx| Shell::new(st, models, window, cx));
            cx.new(|cx| Root::new(shell, window, cx))
        })
        .expect("could not open the window");

    // No tray yet, so closing the window quits, and quitting saves where the song was.
    cx.on_window_closed(|cx, _| cx.quit()).detach();
    let st = state.clone();
    cx.on_app_quit(move |_| {
        st.flush_position();
        async {}
    })
    .detach();

    cx.spawn(async move |cx| {
        while let Some(msg) = rx.recv().await {
            cx.update(|cx| match msg {
                Msg::Raise => {
                    let _ = window.update(cx, |_, window, _| window.activate_window());
                }
                Msg::Event(name, json) => {
                    let v: Value = serde_json::from_str(&json).unwrap_or(Value::Null);
                    playback.update(cx, |p, cx| {
                        if p.apply(&name, &v) {
                            cx.notify()
                        }
                    });
                    queue.update(cx, |q, cx| {
                        if q.apply(&name, &v) {
                            cx.notify()
                        }
                    });
                    if name == "lyrics-updated" {
                        if let Some(now) = playback.read(cx).now.clone() {
                            if v.as_str() == Some(now.video_id.as_str()) {
                                lyrics.update(cx, |l, cx| l.refresh(&state, &now, cx));
                            }
                        }
                    }
                }
            });
        }
    })
    .detach();
}

/// Run an engine call on its runtime; the result comes back as an event.
pub(super) fn engine(
    state: &Arc<AppState>,
    f: impl FnOnce(Arc<AppState>) -> BoxFuture + Send + 'static,
) {
    let st = state.clone();
    rt::spawn(async move { f(st).await });
}

pub(super) type BoxFuture = std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>;

/// The engine's state as the window sees it, kept current by the event pump in [`open`].
#[derive(Clone)]
pub struct Models {
    pub playback: Entity<Playback>,
    pub queue: Entity<Queue>,
    pub lyrics: Entity<NowLyrics>,
}

#[derive(Clone, Copy, PartialEq, Default, Debug)]
pub enum Tab {
    #[default]
    Queue,
    Lyrics,
}

/// What the window shows besides the page: the now-playing view, its tab, and the two side panels
/// (the web UI's `np` and `+layout`'s panel state). Tabbed, the app's default
/// (`appearance.tabbedPlayer`): the open view carries queue and lyrics as tabs, so the side panels
/// step aside without closing and the bar's two buttons switch its tabs.
// shortcut: the tabbed layout only; the untabbed and classic layouts come with Settings (M3).
#[derive(Default, Debug)]
pub struct Panels {
    pub player: bool,
    pub tab: Tab,
    /// The lyrics enlarged: over the whole view in the player, over the page as a side panel.
    pub big: bool,
    pub queue: bool,
    pub lyrics: bool,
}

impl Panels {
    pub fn show_queue(&self) -> bool {
        self.queue && !self.player
    }
    pub fn show_lyrics(&self) -> bool {
        self.lyrics && !self.player
    }
    /// The bar's queue button reads as pressed.
    pub fn queue_lit(&self) -> bool {
        if self.player {
            self.tab == Tab::Queue
        } else {
            self.queue
        }
    }
    pub fn lyrics_lit(&self) -> bool {
        if self.player {
            self.tab == Tab::Lyrics
        } else {
            self.lyrics
        }
    }
    pub fn toggle_queue(&mut self) {
        if self.player {
            self.set_tab(Tab::Queue)
        } else {
            self.queue = !self.queue
        }
    }
    pub fn toggle_lyrics(&mut self) {
        if self.player {
            self.set_tab(Tab::Lyrics)
        } else {
            self.lyrics = !self.lyrics;
            self.big &= self.lyrics;
        }
    }
    pub fn set_tab(&mut self, tab: Tab) {
        self.tab = tab;
        // Nothing to enlarge on the queue tab.
        self.big &= tab == Tab::Lyrics;
    }
    pub fn set_player(&mut self, open: bool) {
        self.player = open;
        self.big = false;
    }
    /// The line under the cover: the enlarged lyrics tab, which Esc steps back out of.
    pub fn open_lyrics(&mut self) {
        self.set_tab(Tab::Lyrics);
        self.big = true;
    }
    /// Esc: out of the enlarged lyrics, then out of the view. Whether it did anything.
    pub fn back(&mut self) -> bool {
        if self.big {
            self.big = false;
        } else if self.player {
            self.player = false;
        } else {
            return false;
        }
        true
    }
    /// Something on screen reads the playing song's lyrics: only then are they fetched.
    pub fn wants_lyrics(&self) -> bool {
        self.player || self.show_lyrics()
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Page {
    Search,
}

pub struct Shell {
    state: Arc<AppState>,
    models: Models,
    panels: Entity<Panels>,
    page: Page,
    search: Entity<SearchPage>,
    queue_list: Entity<QueueList>,
    lyrics_view: Entity<LyricsView>,
    now: Entity<NowPlaying>,
    bar: Entity<PlayerBar>,
    focus: FocusHandle,
    /// The song the bar and the view are showing, so a position tick does not re-render this.
    showing: Option<String>,
}

impl Shell {
    fn new(
        state: Arc<AppState>,
        models: Models,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let panels = cx.new(|_| Panels::default());
        let search = cx.new(|cx| SearchPage::new(state.clone(), window, cx));
        let queue_list = cx.new(|cx| QueueList::new(state.clone(), models.queue.clone(), cx));
        let lyrics_view = cx.new(|cx| LyricsView::new(state.clone(), &models, panels.clone(), cx));
        let cover_lyric = cx.new(|cx| CoverLyric::new(&models, panels.clone(), cx));
        let now = cx.new(|cx| {
            NowPlaying::new(
                state.clone(),
                &models,
                panels.clone(),
                queue_list.clone(),
                lyrics_view.clone(),
                cover_lyric,
                cx,
            )
        });
        let bar = cx.new(|cx| PlayerBar::new(state.clone(), &models, panels.clone(), window, cx));
        cx.observe(&panels, |this, _, cx| {
            this.want_lyrics(cx);
            cx.notify();
        })
        .detach();
        cx.observe(&models.playback, |this, pb, cx| {
            let id = pb.read(cx).now.as_ref().map(|s| s.video_id.clone());
            if id != this.showing {
                this.showing = id;
                this.want_lyrics(cx);
                cx.notify();
            }
        })
        .detach();
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let showing = models.playback.read(cx).now.as_ref().map(|s| s.video_id.clone());
        Shell {
            state,
            models,
            panels,
            page: Page::Search,
            search,
            queue_list,
            lyrics_view,
            now,
            bar,
            focus,
            showing,
        }
    }

    /// Fetch the playing song's lyrics once something on screen shows them.
    fn want_lyrics(&mut self, cx: &mut Context<Self>) {
        if !self.panels.read(cx).wants_lyrics() {
            return;
        }
        let Some(song) = self.models.playback.read(cx).now.clone() else { return };
        let state = self.state.clone();
        self.models.lyrics.update(cx, |l, cx| l.want(&state, &song, cx));
    }

    fn nav_item(
        &self,
        page: Page,
        icon_name: &str,
        label: String,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.theme();
        let active = self.page == page && !self.panels.read(cx).player;
        div()
            .id(SharedString::from(icon_name.to_owned()))
            .h(px(36.))
            .px_3()
            .flex()
            .items_center()
            .gap_3()
            .rounded(crate::theme::radius_md())
            .text_sm()
            .cursor_pointer()
            .text_color(if active {
                theme.sidebar_accent_foreground
            } else {
                theme.muted_foreground
            })
            .when(active, |d| d.bg(theme.sidebar_accent))
            .hover(|s| s.bg(theme.sidebar_accent))
            .on_click(cx.listener(move |this, _, _, cx| {
                // Going somewhere means the user wants that page: the player steps down.
                this.page = page;
                this.panels.update(cx, |p, cx| {
                    p.set_player(false);
                    cx.notify();
                });
                cx.notify();
            }))
            .child(icon(icon_name).size(px(20.)).text_color(if active {
                theme.sidebar_accent_foreground
            } else {
                theme.muted_foreground
            }))
            .child(label)
    }

    /// A side panel over the page's right edge: the card at 95%, a border and a shadow.
    fn side_panel(
        title: String,
        body: AnyView,
        extra: Option<gpui::AnyElement>,
        cx: &App,
    ) -> gpui::Div {
        let theme = cx.theme();
        let fill = StyleRefinement::default().flex_1().min_h_0().flex().flex_col();
        div()
            .h_full()
            .flex()
            .flex_col()
            .bg(crate::theme::extra(cx).card.opacity(0.95))
            .border_l_1()
            .border_color(theme.border)
            .shadow_2xl()
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px_4()
                    .py_3()
                    .border_b_1()
                    .border_color(theme.border)
                    .child(
                        div()
                            .font_family(crate::theme::HEADING)
                            .text_sm()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(title),
                    )
                    .children(extra),
            )
            .child(body.cached(fill))
    }
}

impl Render for Shell {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (bg, fg, sidebar, border) =
            (theme.background, theme.foreground, theme.sidebar, theme.sidebar_border);
        let muted = theme.muted_foreground;
        let fill = || StyleRefinement::default().flex_1().min_w_0().min_h_0().flex().flex_col();
        let playing = self.showing.is_some();
        let p = self.panels.read(cx);
        let (player, show_queue, show_lyrics, big) =
            (p.player && playing, p.show_queue(), p.show_lyrics(), p.big);
        let content = if player {
            AnyView::from(self.now.clone())
        } else {
            match self.page {
                Page::Search => AnyView::from(self.search.clone()),
            }
        };

        let lyrics_panel = show_lyrics.then(|| {
            let panels = self.panels.clone();
            let toggle = icon_button(
                "lyrics-size",
                if big { "Minimize01Icon" } else { "Maximize01Icon" },
                16.,
                t(if big { "a11y.shrink_lyrics" } else { "a11y.expand_lyrics" }),
                muted,
                cx,
                move |_, _, cx| {
                    panels.update(cx, |p, cx| {
                        p.big = !p.big;
                        cx.notify();
                    })
                },
            )
            .size(px(24.));
            let panel = Self::side_panel(
                t("lyrics.title"),
                AnyView::from(self.lyrics_view.clone()),
                Some(toggle.into_any_element()),
                cx,
            );
            // Enlarged, it covers the page up to the queue panel.
            if big {
                panel.flex_1().min_w_0()
            } else {
                panel.w(px(PANEL_W)).flex_none()
            }
        });
        let queue_panel = show_queue.then(|| {
            Self::side_panel(t("queue.title"), AnyView::from(self.queue_list.clone()), None, cx)
                .w(px(PANEL_W))
                .flex_none()
        });

        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(bg)
            .text_color(fg)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                if ev.keystroke.key == "escape" {
                    let stepped = this.panels.update(cx, |p, cx| {
                        let stepped = p.back();
                        if stepped {
                            cx.notify();
                        }
                        stepped
                    });
                    if stepped {
                        cx.stop_propagation();
                    }
                }
            }))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(
                        div()
                            .w(px(240.))
                            .flex_none()
                            .p_3()
                            .gap_1()
                            .flex()
                            .flex_col()
                            .bg(sidebar)
                            .border_r_1()
                            .border_color(border)
                            .child(self.nav_item(
                                Page::Search,
                                "Search01Icon",
                                t("nav.search"),
                                cx,
                            )),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .relative()
                            .flex()
                            .flex_col()
                            .child(content.cached(fill()))
                            // The panels float over the page rather than squeezing it: lyrics on
                            // the left, queue on the right.
                            .when(show_queue || show_lyrics, |d| {
                                d.child(
                                    div()
                                        .absolute()
                                        .top_0()
                                        .bottom_0()
                                        .right_0()
                                        .when(big && show_lyrics, |d| d.left_0())
                                        .flex()
                                        .children(lyrics_panel)
                                        .children(queue_panel),
                                )
                            }),
                    ),
            )
            .when(playing, |d| {
                d.child(
                    AnyView::from(self.bar.clone())
                        .cached(StyleRefinement::default().w_full().h(px(BAR_H)).flex_none()),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::{Panels, Tab};

    #[test]
    fn panels_follow_the_tabbed_rules() {
        let mut p = Panels { queue: true, ..Default::default() };
        assert!(p.show_queue() && p.queue_lit());
        // The view opens: the panel steps aside, the bar's buttons switch its tabs.
        p.set_player(true);
        assert!(!p.show_queue() && p.queue_lit() && p.wants_lyrics());
        p.toggle_lyrics();
        assert_eq!(p.tab, Tab::Lyrics);
        assert!(!p.lyrics);
        p.open_lyrics();
        assert!(p.big);
        p.toggle_queue();
        assert!(!p.big, "nothing to enlarge on the queue tab");
        p.open_lyrics();
        assert!(p.back() && !p.big && p.player);
        assert!(p.back() && !p.player);
        // The panel comes back as it was.
        assert!(p.show_queue() && !p.back());
        assert!(!p.wants_lyrics());
        p.toggle_lyrics();
        assert!(p.show_lyrics() && p.wants_lyrics());
    }
}
