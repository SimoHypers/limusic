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
mod cards;
mod detail;
mod home;
mod library;
mod lyrics;
pub mod nav;
mod now;
mod queue;
mod search;
mod settings;
mod tracks;
mod widgets;

use std::sync::Arc;

use gpui::{
    div, prelude::*, px, size, AnyView, App, Bounds, Context, Entity, FocusHandle, FontWeight,
    KeyDownEvent, MouseButton, MouseDownEvent, NavigationDirection, StyleRefinement, Subscription,
    TitlebarOptions, Window, WindowBounds, WindowOptions,
};
use gpui_component::menu::ContextMenuExt as _;
use gpui_component::{ActiveTheme as _, Root};
use limusic_core::rt;
use limusic_core::state::AppState;
use serde_json::Value;
use tokio::sync::mpsc::UnboundedReceiver;

use crate::front::Msg;
use crate::i18n::t;
use crate::model::{Library, NowLyrics, Playback, Queue};
pub use bar::PlayerBar;
use detail::DetailPage;
use home::HomePage;
use library::LibraryPage;
pub use lyrics::{CoverLyric, LyricsView};
use nav::{Nav, Page, Ui};
pub use now::NowPlaying;
pub use queue::QueueList;
pub use search::SearchPage;
use settings::{Redraw, SettingsView};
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
    let library = cx.new(|_| Library::default());
    library.update(cx, |l, cx| l.load(&state, cx));

    let preset = state.db.get_setting(crate::theme::THEME_KEY).unwrap_or_else(|| "default".into());
    let dark = crate::theme::is_dark(state.db.get_setting(crate::theme::MODE_KEY).as_deref(), cx);
    crate::theme::apply(&preset, dark, cx);
    let nav = nav::new_nav(cx);
    let panels = cx.new(|_| Panels::default());
    cx.set_global(Ui { state: state.clone(), nav, panels });

    let bounds = Bounds::centered(None, size(px(1200.), px(800.)), cx);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions { title: Some("Limusic".into()), ..Default::default() }),
        app_id: Some("limusic-native".into()),
        // The app's hard floor (#703).
        window_min_size: Some(size(px(640.), px(620.))),
        ..Default::default()
    };
    let models = Models {
        playback: playback.clone(),
        queue: queue.clone(),
        lyrics: lyrics.clone(),
        library: library.clone(),
    };
    let window = cx
        .open_window(options, |window, cx| {
            let shell = cx.new(|cx| Shell::new(models, false, window, cx));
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
    pub library: Entity<Library>,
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
// shortcut: the tabbed layout only; the untabbed and classic layouts are not in the first beta.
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

pub struct Shell {
    state: Arc<AppState>,
    models: Models,
    nav: Entity<Nav>,
    panels: Entity<Panels>,
    home: Entity<HomePage>,
    search: Entity<SearchPage>,
    library: Entity<LibraryPage>,
    /// The album, artist or playlist page on screen, or the last one shown.
    detail: Option<Entity<DetailPage>>,
    settings: Option<(Entity<SettingsView>, Subscription)>,
    queue_list: Entity<QueueList>,
    lyrics_view: Entity<LyricsView>,
    now: Entity<NowPlaying>,
    bar: Entity<PlayerBar>,
    focus: FocusHandle,
    /// The song the bar and the view are showing, so a position tick does not re-render this.
    showing: Option<String>,
}

impl Shell {
    /// Every view of the window, over the models that outlive them. `settings_open`: the window is
    /// being made again from Settings (a new language or theme), which stays open.
    fn new(
        models: Models,
        settings_open: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let ui = cx.global::<Ui>();
        let (state, nav, panels) = (ui.state.clone(), ui.nav.clone(), ui.panels.clone());
        let home = cx.new(|cx| HomePage::new(state.clone(), models.playback.clone(), cx));
        let search = cx.new(|cx| SearchPage::new(state.clone(), window, cx));
        let library = cx.new(|cx| LibraryPage::new(state.clone(), models.library.clone(), cx));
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
        cx.observe(&nav, |this, _, cx| this.show_page(cx)).detach();
        // "System" follows the desktop when it switches between light and dark.
        cx.observe_window_appearance(window, |this, window, cx| {
            let db = &this.state.db;
            if db.get_setting(crate::theme::MODE_KEY).as_deref() == Some("system") {
                let preset = db.get_setting(crate::theme::THEME_KEY).unwrap_or_default();
                crate::theme::apply(&preset, crate::theme::is_dark(Some("system"), cx), cx);
                this.rebuild(window, cx);
            }
        })
        .detach();
        cx.observe(&models.library, |_, _, cx| cx.notify()).detach();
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
        let mut shell = Shell {
            state,
            models,
            nav,
            panels,
            home,
            search,
            library,
            detail: None,
            settings: None,
            queue_list,
            lyrics_view,
            now,
            bar,
            focus,
            showing,
        };
        shell.show_page(cx);
        if settings_open {
            shell.open_settings(window, cx);
        }
        shell
    }

    /// The page `nav` points at: an album, artist or playlist page is made for it (and fetched).
    fn show_page(&mut self, cx: &mut Context<Self>) {
        let page = self.nav.read(cx).page.clone();
        match &page {
            Page::Album(_) | Page::Artist(_) | Page::Playlist(_) => {
                if self.detail.as_ref().is_none_or(|d| *d.read(cx).page() != page) {
                    let (state, pb) = (self.state.clone(), self.models.playback.clone());
                    self.detail = Some(cx.new(|cx| DetailPage::new(state, page, &pb, cx)));
                }
            }
            Page::Library => self.library.update(cx, |l, cx| l.refresh(cx)),
            Page::Home | Page::Search => {}
        }
        cx.notify();
    }

    fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.new(|_| SettingsView::new(self.state.clone()));
        let sub = cx.subscribe_in(&view, window, |this, _, _: &Redraw, window, cx| {
            this.rebuild(window, cx)
        });
        self.settings = Some((view, sub));
        cx.notify();
    }

    /// Make every view again: cached views keep the strings and colors they were drawn with, so a
    /// new language or theme reaches them only this way. The page, the panels and what plays stay.
    fn rebuild(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let models = self.models.clone();
        window.defer(cx, move |window, cx| {
            window.replace_root(cx, |window, cx| {
                let shell = cx.new(|cx| Shell::new(models, true, window, cx));
                Root::new(shell, window, cx)
            });
        });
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

    /// A sidebar entry (`Sidebar.svelte`'s nav): the page's icon and name, lit with a bar at its
    /// left edge while that page is open.
    fn nav_item(
        &self,
        id: &'static str,
        icon_name: &str,
        label: String,
        active: bool,
        cx: &mut Context<Self>,
        on_click: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> impl IntoElement {
        let theme = cx.theme();
        let (primary, fg, wash) =
            (theme.primary, theme.sidebar_foreground, theme.sidebar_accent.opacity(0.5));
        let color = if active { primary } else { fg.opacity(0.7) };
        div()
            .id(id)
            .relative()
            .px_3()
            .py_2()
            .flex()
            .items_center()
            .gap_3()
            .rounded(crate::theme::radius_lg())
            .text_sm()
            .font_weight(FontWeight::MEDIUM)
            .cursor_pointer()
            .text_color(color)
            .when(active, |d| {
                d.bg(primary.opacity(0.1)).child(
                    div()
                        .absolute()
                        .left_0()
                        .top_0()
                        .bottom_0()
                        .flex()
                        .items_center()
                        .child(div().h_5().w_1().rounded_tr_full().rounded_br_full().bg(primary)),
                )
            })
            .when(!active, |d| d.hover(move |s| s.bg(wash).text_color(fg)))
            .on_click(cx.listener(move |this, _, window, cx| on_click(this, window, cx)))
            .child(icon(icon_name).size(px(20.)).text_color(color))
            .child(label)
    }

    fn go(page: Page) -> impl Fn(&mut Self, &mut Window, &mut Context<Self>) {
        move |_, _, cx| nav::go(page.clone(), cx)
    }

    /// The library's playlists under the nav (`Sidebar.svelte`'s list), On Repeat first.
    fn playlists(&self, page: &Page, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, primary, wash) =
            (theme.muted_foreground, theme.primary, theme.sidebar_accent.opacity(0.5));
        let lib = self.models.library.read(cx);
        let rows = lib.playlists.iter().enumerate().map(|(i, pl)| {
            let open = Page::Playlist(pl.id.clone());
            let here = *page == open;
            let art = if pl.id == limusic_core::state::ON_REPEAT_ID {
                div()
                    .size_10()
                    .flex_none()
                    .rounded(crate::theme::radius_md())
                    .bg(primary.opacity(0.1))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon("ListRestartIcon").size(px(20.)).text_color(primary))
                    .into_any_element()
            } else {
                let song =
                    innertube::SongItem { thumbnail: pl.thumbnail.clone(), ..Default::default() };
                cover(&song, 40., crate::theme::radius_md(), 96, cx)
            };
            let local = limusic_core::state::is_local_playlist(&pl.id);
            let item = pl.clone();
            div()
                .id(("playlist", i))
                .py_1p5()
                .pl_2()
                .pr_2()
                .flex()
                .items_center()
                .gap_2p5()
                .rounded(crate::theme::radius_lg())
                .cursor_pointer()
                .when(here, |d| d.bg(wash))
                .hover(move |s| s.bg(wash))
                .on_click(move |_, _, cx| nav::go(open.clone(), cx))
                .child(art)
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .truncate()
                                .text_size(px(13.))
                                .font_weight(FontWeight::MEDIUM)
                                .child(pl.title.clone()),
                        )
                        .when_some(pl.subtitle.clone(), |d, sub| {
                            d.child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .text_xs()
                                    .text_color(muted)
                                    .when(local, |d| {
                                        d.child(
                                            icon("ComputerIcon").size(px(12.)).text_color(muted),
                                        )
                                    })
                                    .child(div().truncate().child(sub)),
                            )
                        }),
                )
                .context_menu(move |m, _, _| cards::item_menu(m, &item))
        });
        div()
            .id("sidebar-playlists")
            .mt_3()
            .pt_3()
            .border_t_1()
            .border_color(theme.sidebar_border)
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .when(lib.loading && lib.playlists.is_empty(), |d| {
                d.child(
                    div().px_3().py_1p5().text_xs().text_color(muted).child(t("common.loading")),
                )
            })
            .children(rows)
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
                            .font_family(crate::theme::heading())
                            .text_sm()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(title),
                    )
                    .children(extra),
            )
            .child(body.cached(fill))
    }

    /// Settings as a dialog over everything (`SettingsDialog.svelte`): a click outside or Esc
    /// closes it.
    fn settings_dialog(
        &self,
        view: &Entity<SettingsView>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.theme();
        let close = icon_button(
            "settings-close",
            "Cancel01Icon",
            16.,
            t("common.close"),
            theme.muted_foreground,
            cx,
            {
                let shell = cx.entity().downgrade();
                move |_, _, cx| {
                    let _ = shell.update(cx, |this, cx| {
                        this.settings = None;
                        cx.notify();
                    });
                }
            },
        );
        div()
            .id("settings-scrim")
            .absolute()
            .inset_0()
            .bg(theme.overlay)
            .flex()
            .items_center()
            .justify_center()
            .on_click(cx.listener(|this, _, _, cx| {
                this.settings = None;
                cx.notify();
            }))
            .child(
                div()
                    .id("settings-dialog")
                    .w(px(680.))
                    .h(gpui::relative(0.8))
                    .max_h(px(720.))
                    .flex()
                    .flex_col()
                    .rounded(crate::theme::radius_2xl())
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.background)
                    .shadow_2xl()
                    .overflow_hidden()
                    // A click inside is not a click on the scrim.
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .flex_none()
                            .px_6()
                            .py_4()
                            .flex()
                            .items_center()
                            .justify_between()
                            .border_b_1()
                            .border_color(theme.border)
                            .child(
                                div()
                                    .font_family(crate::theme::heading())
                                    .text_lg()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(t("settings.title")),
                            )
                            .child(close),
                    )
                    .child(div().flex_1().min_h_0().child(view.clone())),
            )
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
        let page = self.nav.read(cx).page.clone();
        let content = if player {
            AnyView::from(self.now.clone())
        } else {
            match (&page, &self.detail) {
                (Page::Search, _) => AnyView::from(self.search.clone()),
                (Page::Library, _) => AnyView::from(self.library.clone()),
                (Page::Album(_) | Page::Artist(_) | Page::Playlist(_), Some(d)) => {
                    AnyView::from(d.clone())
                }
                _ => AnyView::from(self.home.clone()),
            }
        };
        let on = |p: Page| !player && page == p;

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

        let side = div()
            .w(px(240.))
            .flex_none()
            .p_3()
            .flex()
            .flex_col()
            .bg(sidebar)
            .border_r_1()
            .border_color(border)
            .child(
                div()
                    .px_2()
                    .py_2()
                    .font_family(crate::theme::heading())
                    .text_lg()
                    .font_weight(FontWeight::BOLD)
                    .child("Limusic"),
            )
            .child(
                div()
                    .mt_2()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(self.nav_item(
                        "nav-home",
                        "Home01Icon",
                        t("nav.home"),
                        on(Page::Home),
                        cx,
                        Self::go(Page::Home),
                    ))
                    .child(self.nav_item(
                        "nav-search",
                        "Search01Icon",
                        t("nav.search"),
                        on(Page::Search),
                        cx,
                        Self::go(Page::Search),
                    ))
                    .child(self.nav_item(
                        "nav-library",
                        "LibraryIcon",
                        t("nav.library"),
                        on(Page::Library),
                        cx,
                        Self::go(Page::Library),
                    ))
                    .child(self.nav_item(
                        "nav-settings",
                        "Settings01Icon",
                        t("nav.settings"),
                        false,
                        cx,
                        |this, window, cx| this.open_settings(window, cx),
                    )),
            )
            .child(self.playlists(&page, cx));

        let settings = self.settings.as_ref().map(|(v, _)| v.clone());
        div()
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .bg(bg)
            .text_color(fg)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                let key = ev.keystroke.key.as_str();
                if key == "escape" {
                    if this.settings.take().is_some() {
                        cx.notify();
                        return cx.stop_propagation();
                    }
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
                } else if key == "left" && ev.keystroke.modifiers.alt && nav::back(cx) {
                    cx.stop_propagation();
                }
            }))
            // The mouse's back button, as in a browser.
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Back),
                cx.listener(|_, _: &MouseDownEvent, _, cx| {
                    nav::back(cx);
                }),
            )
            .child(
                div().flex_1().min_h_0().flex().child(side).child(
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
            .when_some(settings, |d, view| d.child(self.settings_dialog(&view, cx)))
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
