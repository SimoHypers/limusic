//! The window: sidebar, the page or the now-playing view, the queue and lyrics side panels, and
//! the player bar.
//!
//! Every stable region is its own entity drawn through `AnyView::cached`, notified only when its
//! own state changes: GPUI re-renders whatever is not cached on every frame anything asks for, the
//! player bar asks four times a second while playing, and a lyric sweep asks every frame. A cached
//! view is laid out as its own root, so its root element is `size_full()`. A view that animates
//! re-renders its ancestors with it, so those stay cheap: the shell and the now-playing view hold
//! little more than cached children.

mod account;
mod artists;
mod bar;
mod cards;
mod columns;
mod covers;
mod detail;
mod effects;
mod grid;
mod history;
mod home;
mod hover;
mod keys;
mod library;
mod lyrics;
mod mini;
pub mod motion;
pub mod nav;
mod now;
mod palette;
mod picker;
mod playlists;
mod queue;
mod rating;
mod room;
mod search;
mod select;
mod settings;
mod share;
mod skeleton;
mod sky;
mod sort;
mod stats;
mod suggest;
mod theater;
mod toast;
mod together;
mod tracks;
mod video;
mod widgets;

use std::sync::Arc;

use std::sync::LazyLock;
use std::time::Duration;

use gpui::{
    div, img, prelude::*, px, relative, size, AnyView, App, Bounds, Context, ElementId, Entity,
    FocusHandle, FontWeight, Global, ImageSource, KeyDownEvent, MouseButton, MouseDownEvent,
    NavigationDirection, StyleRefinement, Subscription, TitlebarOptions, Window, WindowBounds,
    WindowHandle, WindowOptions,
};
use gpui_component::menu::ContextMenuExt as _;
use gpui_component::{ActiveTheme as _, Icon, Root, TitleBar};
use limusic_core::rt;
use limusic_core::state::AppState;
use serde_json::Value;
use tokio::sync::mpsc::UnboundedReceiver;

use crate::front::Msg;
use crate::i18n::t;
use crate::model::{Library, NowLyrics, Playback, Queue};
pub use bar::PlayerBar;
use detail::DetailPage;
use grid::GridPage;
use history::HistoryPage;
use home::HomePage;
use library::LibraryPage;
pub use lyrics::{CoverLyric, LyricsView};
use nav::{Nav, Page, Ui};
pub use now::NowPlaying;
pub use queue::QueueList;
pub use search::SearchPage;
use stats::StatsPage;
use widgets::*;

/// The room the player bar's card takes at the window's foot: the card, its margin below it and
/// a little air above it. It floats over the page, so every scrolling page and view leaves this
/// much under its last row (D72).
const BAR_H: f32 = bar::CARD_H + bar::CARD_TOP + bar::CARD_SIDE;

/// [`BAR_H`] while the card is up (something is loaded), else nothing: for what floats at the
/// page's foot itself (the selection bar, Home's way up), which sits above the card.
pub(super) fn foot(cx: &App) -> f32 {
    if cx.global::<Ui>().playback.read(cx).now.is_some() {
        BAR_H
    } else {
        0.
    }
}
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

    crate::theme::apply_saved(&state.db, cx);
    let nav = nav::new_nav(cx);
    let panels = cx.new(|_| Panels::load(&state.db));
    let hover = cx.new(|_| hover::HoverLayer::new());
    cx.set_global(Ui {
        state: state.clone(),
        playback: playback.clone(),
        library: library.clone(),
        nav,
        panels,
        hover,
        shell: None,
    });
    cx.set_global(rating::Ratings::load(&state.db));
    let account = account::init(cx);
    together::init(cx);

    let bounds = Bounds::centered(None, size(px(1200.), px(800.)), cx);
    let models = Models {
        playback: playback.clone(),
        queue: queue.clone(),
        lyrics: lyrics.clone(),
        library: library.clone(),
    };
    let (st, pb, q) = (state.clone(), playback.clone(), queue.clone());
    let video = move |window: &mut Window, cx: &mut App| video::init(&st, &pb, &q, window, cx);
    let window = main_window(models, WindowBounds::Windowed(bounds), video, cx)
        .expect("could not open the window");
    // A sign-in left waiting for its channel when the app last closed.
    // Untyped, as in `toast::show`: a dialog opened in a typed handle's update reads the held root.
    let main = gpui::AnyWindowHandle::from(window);
    let _ = main.update(cx, |_, window, cx| account::want_channel(window, cx));

    crate::probe::watch(cx);
    // Closing the main window quits, and quitting saves where the song was. Not when the mini
    // player or the tray stands in for it (`Main::window` is `None` then), nor when the mini player
    // closes. GPUI's own rule, quit on the last window, would end the app in the tray.
    cx.set_quit_mode(gpui::QuitMode::Explicit);
    cx.on_window_closed(|cx, id| {
        if cx.global::<Main>().window.is_some_and(|w| w.window_id() == id) {
            cx.quit()
        }
    })
    .detach();
    let st = state.clone();
    cx.on_app_quit(move |_| {
        st.flush_position();
        async {}
    })
    .detach();

    cx.spawn(async move |cx| {
        while let Some(msg) = rx.recv().await {
            cx.update(|cx| match msg {
                Msg::Raise => show_main(cx),
                Msg::Quit => cx.quit(),
                // The relaunch waits for this process to end, so it finds the single-instance
                // name free.
                Msg::Restart => cx.restart(),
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
                    // The web UI toasts both (`player.svelte.ts`): a track that failed, and one it
                    // skipped because it could not play. A playlist cover that stayed on this
                    // machine says so too.
                    match (name.as_str(), v["message"].as_str()) {
                        ("playback-error" | "cover-error", Some(m)) => toast::error(cx, m),
                        ("playback-notice", Some(m)) => toast::info(cx, m.to_owned()),
                        _ => {}
                    }
                    // Someone signed in, out or switched: the library, the likes and every page are
                    // the new account's (`onAuthChanged`).
                    if name == "auth-changed" {
                        account.update(cx, |a, cx| a.changed(cx));
                        library.update(cx, |l, cx| {
                            *l = Library::default();
                            l.load(&state, cx);
                        });
                        cx.set_global(rating::Ratings::load(&state.db));
                    }
                    if name.starts_with("video-") {
                        video::on_event(&video::videos(cx), &name, v.as_str(), cx);
                    }
                    if name == "rating" {
                        if let Some(id) = v["videoId"].as_str() {
                            rating::Ratings::forget(id, cx);
                        }
                    }
                    settings::scrobbling_event(&name, &v, cx);
                    together::on_event(&name, &v, cx);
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

/// Open the main window over the app's models, `init` running in it before its views are made.
/// The mini player closes it and builds it again: GPUI cannot hide a window, and Hyprland and sway
/// ignore a minimize. The pages are made again too (their subscriptions die with their window), on
/// the page the app was on, since where it is lives in the `Nav` global.
fn main_window(
    models: Models,
    bounds: WindowBounds,
    init: impl FnOnce(&mut Window, &mut App),
    cx: &mut App,
) -> anyhow::Result<WindowHandle<Root>> {
    let options = WindowOptions {
        window_bounds: Some(bounds),
        titlebar: Some(TitlebarOptions {
            title: Some("Limusic".into()),
            ..TitleBar::title_bar_options()
        }),
        // The app draws its own titlebar, as the Tauri app does (`decorations: false`). A
        // compositor that insists on drawing one gets the kit's bar without window buttons.
        window_decorations: Some(gpui::WindowDecorations::Client),
        app_id: Some("limusic-native".into()),
        // The app's hard floor (#703).
        window_min_size: Some(size(px(640.), px(620.))),
        ..TitleBar::window_options()
    };
    let mut made = None;
    let keep = models.clone();
    let window = cx.open_window(options, |window, cx| {
        init(window, cx);
        // ✕ from the desktop (a WM shortcut, a compositor's own frame).
        window.on_window_should_close(cx, |window, cx| {
            close_main(window, cx);
            false
        });
        let shell = cx.new(|cx| Shell::new(models, window, cx));
        cx.global_mut::<Ui>().shell = Some(shell.downgrade());
        made = Some(shell.clone());
        let focus = shell.read(cx).focus.clone();
        window.focus(&focus, cx);
        cx.new(|cx| Root::new(shell, window, cx))
    })?;
    if let Some(shell) = made {
        let keys = keys::init(shell.downgrade(), cx);
        let shell = Some((shell, keys));
        cx.set_global(Main { window: Some(window), models: keep, tray: None, _shell: shell });
    }
    Ok(window)
}

/// ✕ on the main window, from its titlebar or the desktop: into the tray while an icon is showing
/// and Settings allows it (`close_to_tray`, on unless turned off), otherwise quit. GPUI cannot hide
/// a window, so it closes, and [`show_main`] opens it again where it was, on the same page, as
/// after the mini player. Its pages go with it, and their pictures: nothing draws them there.
pub(crate) fn close_main(window: &mut Window, cx: &mut App) {
    let hide = crate::tray::available()
        && nav::state(cx).db.get_setting("close_to_tray").as_deref() != Some("false");
    if !hide {
        cx.quit();
        return;
    }
    // A fullscreen window comes back as a window: theater mode, its reason, is gone.
    let at = match window.window_bounds() {
        WindowBounds::Fullscreen(b) => WindowBounds::Windowed(b),
        b => b,
    };
    theater::set_open(false, window, cx);
    let main = cx.global_mut::<Main>();
    main.window = None;
    main.tray = Some(at);
    main._shell = None;
    window.remove_window();
}

/// Bring the main window back from the tray or the mini player, or forward when it is open: the
/// tray, a second launch, an MPRIS Raise (`tray::show_main` in the Tauri app).
fn show_main(cx: &mut App) {
    let main = cx.global::<Main>();
    if let Some(window) = main.window {
        let _ = window.update(cx, |_, window, _| window.activate_window());
        return;
    }
    let Some(at) = main.tray else { return mini::back(cx) };
    match main_window(main.models.clone(), at, |_, _| {}, cx) {
        Ok(window) => {
            let _ = window.update(cx, |_, window, _| window.activate_window());
            cx.activate(true);
        }
        // Still in the tray, which can try again.
        Err(e) => tracing::error!("tray: the main window would not open again: {e:#}"),
    }
}

/// The main window and its shell. The shell is kept while the mini player stands in for the
/// window, so the shortcuts still play from there, and let go in the tray, where nothing can type
/// into it; the next main window replaces it.
pub(crate) struct Main {
    pub(crate) window: Option<WindowHandle<Root>>,
    models: Models,
    /// Where the window was when ✕ closed it into the tray, while it is there.
    tray: Option<WindowBounds>,
    _shell: Option<(Entity<Shell>, Subscription)>,
}

impl Global for Main {}

/// Settings over the main window, from a view that has no way to the shell (the lyrics footer).
pub(super) fn open_settings(window: &mut Window, cx: &mut App) {
    let shell = cx.try_global::<Main>().and_then(|m| m._shell.as_ref()).map(|(s, _)| s.clone());
    if let Some(shell) = shell {
        shell.update(cx, |s, cx| s.open_settings(window, cx));
    }
}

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

/// The ambient light (`prefs.ambient`): the Tauri app keeps it in the SQLite settings both apps
/// read, so native keeps the same key rather than one of its own (D5).
pub(super) const AMBIENT_KEY: &str = "ambient_light";

/// What the window shows besides the page: the now-playing view, its tab, and the two side panels
/// (the web UI's `np` and `+layout`'s panel state). Tabbed, the app's default
/// (`appearance.tabbedPlayer`): the open view carries queue and lyrics as tabs, so the side panels
/// step aside without closing and the bar's two buttons switch its tabs. Untabbed, the bar's
/// buttons only ever open the side panels, which stay over the open view.
#[derive(Debug)]
pub struct Panels {
    pub player: bool,
    pub tab: Tab,
    /// The lyrics enlarged: over the whole view in the player, over the page as a side panel.
    pub big: bool,
    pub queue: bool,
    pub lyrics: bool,
    /// The classic player layout (`appearance.classicPlayer`).
    pub classic: bool,
    /// Queue and lyrics stay side panels while the view is open (`appearance.tabbedPlayer` off).
    pub untabbed: bool,
    /// Theater mode is up (theater.rs), and whether opening it made the window fullscreen.
    pub theater: bool,
    pub theater_fs: bool,
    /// Theater's two columns, as last switched.
    pub theater_lyrics: bool,
    pub theater_queue: bool,
    /// The stage's album and year line (`appearance.playerAlbum`).
    pub album: bool,
    /// A click on empty space closes the player view, and one on the bar toggles it
    /// (`appearance.emptyClickTogglesPlayer`).
    pub empty_click: bool,
    /// The view glows with the music video's colours (`ambient_light`, in the settings the Tauri
    /// app shares).
    pub ambient: bool,
}

impl Default for Panels {
    fn default() -> Self {
        Panels {
            player: false,
            tab: Tab::Queue,
            big: false,
            queue: false,
            lyrics: false,
            classic: false,
            untabbed: false,
            theater: false,
            theater_fs: false,
            theater_lyrics: false,
            theater_queue: false,
            album: true,
            empty_click: true,
            ambient: false,
        }
    }
}

impl Panels {
    /// The player view's switches, as Settings left them.
    fn load(db: &limusic_core::db::Db) -> Self {
        Panels {
            classic: db.get_setting(now::CLASSIC_KEY).as_deref() == Some("1"),
            untabbed: db.get_setting(now::TABBED_KEY).as_deref() == Some("0"),
            theater_lyrics: db.get_setting(theater::LYRICS_KEY).as_deref() != Some("0"),
            theater_queue: db.get_setting(theater::QUEUE_KEY).as_deref() == Some("1"),
            album: db.get_setting(now::ALBUM_KEY).as_deref() != Some("0"),
            empty_click: db.get_setting(now::EMPTY_CLICK_KEY).as_deref() != Some("0"),
            // The Tauri app's own key: "true" or "false" (Settings ▸ Playback ▸ Ambient light).
            ambient: db.get_setting(AMBIENT_KEY).as_deref() == Some("true"),
            ..Default::default()
        }
    }
    /// The open view carries the queue and lyrics as its tabs.
    fn tabs(&self) -> bool {
        self.player && !self.untabbed
    }
    pub fn show_queue(&self) -> bool {
        self.queue && !self.tabs()
    }
    pub fn show_lyrics(&self) -> bool {
        self.lyrics && !self.tabs()
    }
    /// The queue list is on screen: the view's queue tab (tabbed), the side panel (untabbed), or
    /// theater's queue column. Theater always covers the side panels, so it stands alone.
    pub fn queue_open(&self) -> bool {
        if self.theater {
            self.theater_queue
        } else {
            self.queue_lit()
        }
    }
    /// The bar's queue button reads as pressed.
    pub fn queue_lit(&self) -> bool {
        if self.tabs() {
            self.tab == Tab::Queue
        } else {
            self.queue
        }
    }
    pub fn lyrics_lit(&self) -> bool {
        if self.tabs() {
            self.tab == Tab::Lyrics
        } else {
            self.lyrics
        }
    }
    pub fn toggle_queue(&mut self) {
        if self.tabs() {
            self.set_tab(Tab::Queue)
        } else {
            self.queue = !self.queue
        }
    }
    pub fn toggle_lyrics(&mut self) {
        if self.tabs() {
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
    /// The line under the cover: the enlarged lyrics tab, which Esc steps back out of; untabbed,
    /// the lyrics panel.
    pub fn open_lyrics(&mut self) {
        if self.untabbed {
            self.lyrics = true;
            return;
        }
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
        self.player || self.show_lyrics() || (self.theater && self.theater_lyrics)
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
    history: Entity<HistoryPage>,
    stats: Entity<StatsPage>,
    /// The album, artist or playlist page on screen, or the last one shown.
    detail: Option<Entity<DetailPage>>,
    /// The browse grid on screen, or the last one shown.
    grid: Option<Entity<GridPage>>,
    queue_list: Entity<QueueList>,
    lyrics_view: Entity<LyricsView>,
    now: Entity<NowPlaying>,
    /// The now-playing view's tabs and its lit room, siblings of `now` (now.rs says why).
    np_column: Entity<now::NpColumn>,
    room: Entity<room::Room>,
    /// The play or pause flashed over the stage's cover, drawn above the view.
    flash: Entity<now::Flash>,
    /// The music video's picture, drawn above the view at the stage's box, or over the window.
    picture: Entity<video::Picture>,
    videos: Entity<video::Videos>,
    bar: Entity<PlayerBar>,
    sidebar: Entity<Sidebar>,
    /// Theater mode's views and its own room (theater.rs).
    theater: Entity<theater::Stage>,
    chrome: Entity<theater::Chrome>,
    calm: Entity<theater::Calm>,
    theater_room: Entity<room::Room>,
    focus: FocusHandle,
    /// The song the bar and the view are showing, so a position tick does not re-render this.
    showing: Option<String>,
    /// In a Listen Together room: the titlebar's button reads so.
    in_room: bool,
    /// The account the pages were made for (`account::Account::epoch`).
    epoch: u32,
    /// Held, not detached: a rebuild replaces this Shell in place and drops the old ones.
    _subs: Vec<Subscription>,
}

impl Shell {
    /// Every view of the window, over the models that outlive them.
    fn new(models: Models, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let ui = cx.global::<Ui>();
        let (state, nav, panels) = (ui.state.clone(), ui.nav.clone(), ui.panels.clone());
        let home = cx.new(|cx| HomePage::new(state.clone(), models.playback.clone(), window, cx));
        let search = cx.new(|cx| SearchPage::new(state.clone(), window, cx));
        // A search typed into Home's header runs on the search page.
        let to_search = search.clone();
        let home_search =
            cx.subscribe_in(&home, window, move |_, _, ev: &home::Search, window, cx| {
                to_search.update(cx, |s, cx| s.run(ev.0.clone(), window, cx));
                nav::go(Page::Search, cx);
            });
        let library =
            cx.new(|cx| LibraryPage::new(state.clone(), models.library.clone(), window, cx));
        let history = cx.new(|cx| HistoryPage::new(state.clone(), window, cx));
        let stats = cx.new(|cx| StatsPage::new(state.clone(), cx));
        let queue_list =
            cx.new(|cx| QueueList::new(state.clone(), models.queue.clone(), panels.clone(), cx));
        let lyrics_view =
            cx.new(|cx| LyricsView::new(state.clone(), &models, panels.clone(), window, cx));
        let cover_lyric = cx.new(|cx| CoverLyric::new(&models, panels.clone(), cx));
        let flash = cx.new(|_| now::Flash::new());
        let glow = room::Glow::default();
        let vh = cx.global::<video::Handle>();
        let (videos, picture, video_glow) =
            (vh.videos.clone(), vh.picture.clone(), vh.glow.clone());
        let now = cx.new(|cx| {
            NowPlaying::new(
                state.clone(),
                &models,
                panels.clone(),
                cover_lyric,
                flash.clone(),
                glow.clone(),
                videos.clone(),
                picture.clone(),
                cx,
            )
        });
        let np_column = cx.new(|cx| {
            now::NpColumn::new(panels.clone(), queue_list.clone(), lyrics_view.clone(), cx)
        });
        let (pb, stage) = (models.playback.clone(), now.entity_id());
        let room = cx.new(|cx| {
            let vg = video_glow.clone();
            room::Room::new(pb, panels.clone(), stage, false, glow, videos.clone(), vg, cx)
        });
        picture.update(cx, |p, _| p.room = room.downgrade());
        let bar = cx.new(|cx| PlayerBar::new(state.clone(), &models, panels.clone(), window, cx));
        let calm = cx.new(|cx| theater::Calm::new(&models.playback, &panels, cx));
        let theater_glow = room::Glow::default();
        let theater = cx.new(|cx| {
            let (lv, ql) = (lyrics_view.clone(), queue_list.clone());
            let (p, c, f, g) = (panels.clone(), calm.clone(), flash.clone(), theater_glow.clone());
            theater::Stage::new(state.clone(), &models, p, c, f, g, lv, ql, cx)
        });
        let chrome = cx.new(|cx| {
            theater::Chrome::new(
                state.clone(),
                &models,
                panels.clone(),
                calm.clone(),
                bar.clone(),
                cx,
            )
        });
        let theater_room = cx.new(|cx| {
            let (pb, stage) = (models.playback.clone(), theater.entity_id());
            room::Room::new(
                pb,
                panels.clone(),
                stage,
                true,
                theater_glow,
                videos.clone(),
                video_glow,
                cx,
            )
        });
        let me = cx.entity().downgrade();
        let sidebar = cx.new(|cx| Sidebar::new(models.clone(), me, cx));
        let mut subs = vec![cx.observe(&panels, |this, _, cx| {
            this.want_lyrics(cx);
            cx.notify();
        })];
        // Going anywhere closes theater: a fullscreen view over the page would only hide it.
        subs.push(cx.observe_in(&nav, window, |this, _, window, cx| {
            if this.panels.read(cx).theater {
                theater::set_open(false, window, cx);
            }
            this.show_page(window, cx)
        }));
        subs.push(cx.observe(&videos, |_, _, cx| cx.notify()));
        subs.push(home_search);
        // "System" follows the desktop when it switches between light and dark.
        subs.push(cx.observe_window_appearance(window, |this, _, cx| {
            let db = &this.state.db;
            if db.get_setting(crate::theme::MODE_KEY).as_deref() == Some("system") {
                crate::theme::apply_saved(&db, cx);
            }
        }));
        subs.push(cx.observe(&models.library, |_, _, cx| cx.notify()));
        subs.push(cx.observe(&models.playback, |this, pb, cx| {
            let id = pb.read(cx).now.as_ref().map(|s| s.video_id.clone());
            if id != this.showing {
                this.showing = id;
                this.want_lyrics(cx);
                cx.notify();
            }
        }));
        let focus = cx.focus_handle();
        let showing = models.playback.read(cx).now.as_ref().map(|s| s.video_id.clone());
        let lt = together::model(cx);
        let in_room = lt.read(cx).in_room();
        subs.push(cx.observe(&lt, |this: &mut Shell, lt, cx| {
            let on = lt.read(cx).in_room();
            if on != this.in_room {
                this.in_room = on;
                cx.notify();
            }
        }));
        let account = account::entity(cx);
        let epoch = account.read(cx).epoch;
        subs.push(cx.observe_in(&account, window, |this, account, window, cx| {
            let epoch = account.read(cx).epoch;
            if epoch != this.epoch {
                this.epoch = epoch;
                // Afterwards: making the views again drops the subscription running this.
                cx.defer_in(window, |this, window, cx| this.rebuild(window, cx));
            }
            cx.notify();
        }));
        let mut shell = Shell {
            state,
            models,
            nav,
            panels,
            home,
            search,
            library,
            detail: None,
            history,
            stats,
            grid: None,
            queue_list,
            lyrics_view,
            now,
            np_column,
            room,
            flash,
            picture,
            videos,
            bar,
            sidebar,
            theater,
            chrome,
            calm,
            theater_room,
            focus,
            showing,
            in_room,
            epoch,
            _subs: subs,
        };
        shell.show_page(window, cx);
        shell
    }

    /// The page `nav` points at: an album, artist or playlist page is made for it (and fetched).
    fn show_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let layer = cx.global::<Ui>().hover.clone();
        layer.update(cx, |l, cx| {
            l.clear();
            cx.notify();
        });
        // Home draws its header canvas again when it shows.
        hover::BACKDROP.take();
        hover::uncover();
        let page = self.nav.read(cx).page.clone();
        match &page {
            Page::Album(_) | Page::Artist(_) | Page::Playlist(_) => {
                if self.detail.as_ref().is_none_or(|d| *d.read(cx).page() != page) {
                    let (state, pb) = (self.state.clone(), self.models.playback.clone());
                    self.detail = Some(cx.new(|cx| DetailPage::new(state, page, &pb, cx)));
                }
            }
            Page::Grid { .. } => {
                if self.grid.as_ref().is_none_or(|g| *g.read(cx).page() != page) {
                    let state = self.state.clone();
                    self.grid = Some(cx.new(|cx| GridPage::new(state, page, cx)));
                }
            }
            Page::Library => self.library.update(cx, |l, cx| l.refresh(cx)),
            Page::History => self.history.update(cx, |h, cx| h.refresh(cx)),
            Page::Stats => self.stats.update(cx, |s, cx| s.refresh(cx)),
            Page::Search => {
                // Back and the sidebar land on the search this entry holds (`afterNavigate`).
                let route = self.nav.read(cx).search().cloned();
                self.search.update(cx, |s, cx| s.restore(route, window, cx));
            }
            Page::Home => self.home.update(cx, |h, cx| h.shown(cx)),
        }
        cx.notify();
    }

    fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (shell, win) = (cx.entity().downgrade(), window.window_handle());
        let redraw = move |cx: &mut App| {
            let shell = shell.clone();
            // After the click that made the change: the window is busy until it returns.
            cx.defer(move |cx| {
                let _ = win.update(cx, |_, window, cx| {
                    let _ = shell.update(cx, |this, cx| this.rebuild(window, cx));
                });
            });
        };
        settings::open(self.state.clone(), redraw, window, cx);
    }

    /// Make every view again, for a new language: strings stored when a view was made (input
    /// placeholders) and pages YouTube answered in the old one. A theme needs none of this: the
    /// kit's theme update repaints every view, cached ones included. The page, the panels and what
    /// plays stay, and so does an open dialog (the kit's root holds it; this Shell is replaced in
    /// place).
    fn rebuild(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let focus = self.focus.clone();
        *self = Shell::new(self.models.clone(), window, cx);
        self.focus = focus;
        cx.notify();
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

    /// The window's titlebar (`Titlebar.svelte`), on the kit's: the app's icon, back and forward,
    /// the name in the middle; the window buttons are the kit's, drawn only where the app draws
    /// its own frame, theater mode and the account at the right (`AccountMenu.svelte`). The mini
    /// player, Listen Together, Discord and Last.fm come with those features.
    /// Where the music video shows this frame, and whether anyone can see it (`np`: how far the
    /// now-playing view is open; theater always shows it). Whether it fills the screen (theater's
    /// cinema), returned. Nothing shows it: mpv stops decoding, and the picture fades in again
    /// when it is back.
    fn video(
        &mut self,
        np: f32,
        theater: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let v = self.videos.read(cx);
        let on_stage = v.on_stage(self.models.playback.read(cx).now.as_ref());
        let (asked, frames) = (v.cinema, v.frames.clone());
        // The video went (Song picked, a song without one): cinema goes with it.
        if asked && !on_stage {
            self.videos.update(cx, |v, cx| {
                v.cinema = false;
                cx.notify();
            });
        }
        let cinema = asked && on_stage && theater;
        let staged = on_stage
            && !cinema
            && (theater || (np > 0. && now::parts(self.panels.read(cx), window).0));
        // The room only shows past the view's fly.
        frames.set_glow(staged && (theater || np >= 1.));
        // The room on screen bakes its light from the video's frames.
        let room = if theater { &self.theater_room } else { &self.room };
        let room = room.downgrade();
        self.picture.update(cx, |p, _| p.room = room);
        let pic = self.picture.read(cx);
        if !staged {
            pic.stage_at.set(None);
        }
        if !cinema {
            pic.full_at.set(None);
        }
        if !staged && !cinema {
            self.picture.update(cx, |p, _| p.hide());
        }
        cinema
    }

    /// The window's root: its focus, keys and the mouse's back and forward buttons.
    fn root(&self, bg: gpui::Hsla, fg: gpui::Hsla, cx: &mut Context<Self>) -> gpui::Div {
        div()
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .bg(bg)
            .text_color(fg)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                let key = ev.keystroke.key.as_str();
                let alt = ev.keystroke.modifiers.alt;
                let v = this.videos.read(cx);
                let (cinema, playing) = (v.cinema, this.models.playback.read(cx).now.clone());
                let on_stage = v.on_stage(playing.as_ref());
                let p = this.panels.read(cx);
                let theater = p.theater;
                let staged = on_stage && (theater || (p.player && now::parts(p, window).0));
                let plain = !ev.keystroke.modifiers.modified() && !ev.is_held;
                if theater {
                    this.calm.update(cx, |c, cx| c.wake(cx));
                }
                // F: fullscreen video, while the video is on the stage (`(F)` in its tooltips):
                // theater's cinema, which the player view opens theater into.
                if key == "f" && plain && staged {
                    video::set_cinema(!(cinema && theater), &this.videos, window, cx);
                    cx.stop_propagation();
                } else if key == "escape" && theater {
                    theater::set_open(false, window, cx);
                    cx.stop_propagation();
                } else if key == "escape" {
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
                } else if (key == "left" && alt && nav::back(cx))
                    || (key == "right" && alt && nav::forward(cx))
                {
                    cx.stop_propagation();
                }
            }))
            // The mouse's back and forward buttons, as in a browser.
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Back),
                cx.listener(|_, _: &MouseDownEvent, _, cx| {
                    nav::back(cx);
                }),
            )
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Forward),
                cx.listener(|_, _: &MouseDownEvent, _, cx| {
                    nav::forward(cx);
                }),
            )
    }

    fn titlebar(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        static ICON: LazyLock<Arc<gpui::Image>> = LazyLock::new(|| {
            Arc::new(gpui::Image::from_bytes(
                gpui::ImageFormat::Png,
                include_bytes!("../../../src-tauri/icons/64x64.png").to_vec(),
            ))
        });
        let nav = self.nav.read(cx);
        let (can_back, can_forward) = (nav.can_back(), nav.can_forward());
        let arrow = |id: &'static str,
                     name: &'static str,
                     size: f32,
                     label: String,
                     on: bool,
                     go: fn(&mut App) -> bool| {
            motion::hovered(id, move |h, _, cx| {
                let fg = cx.theme().foreground;
                let t = if on { h.t } else { 0. };
                let el = div()
                    .id(id)
                    .w_9()
                    .h_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(cx.theme().accent.opacity(t))
                    .when(!on, |d| d.opacity(0.25))
                    .when(on, |d| d.cursor_pointer())
                    .tooltip(move |window, cx| {
                        gpui_component::tooltip::Tooltip::new(label.clone()).build(window, cx)
                    })
                    // The kit's bar starts a window move on a press anywhere in it.
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(move |_, _, cx| {
                        if on {
                            go(cx);
                        }
                    })
                    .child(icon(name).size(px(size)).text_color(motion::mix(
                        fg.opacity(0.8),
                        fg,
                        t,
                    )));
                h.track(el).into_any_element()
            })
        };
        // Theater mode, off with nothing playing: there would be nothing to show.
        let on = self.showing.is_some();
        let theater_button = motion::hovered("title-theater", move |h, _, cx| {
            let fg = cx.theme().foreground;
            let t_ = if on { h.t } else { 0. };
            let el = div()
                .id("title-theater")
                .w_8()
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(cx.theme().accent.opacity(t_))
                .when(!on, |d| d.opacity(0.25))
                .when(on, |d| d.cursor_pointer())
                .tooltip(move |window, cx| {
                    gpui_component::tooltip::Tooltip::new(t("player.theater_mode"))
                        .build(window, cx)
                })
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(move |_, window, cx| {
                    if on {
                        theater::set_open(true, window, cx);
                    }
                })
                .child(icon("CameraVideoIcon").size(px(16.)).text_color(motion::mix(
                    cx.theme().muted_foreground,
                    fg,
                    t_,
                )));
            h.track(el).into_any_element()
        });
        let models = self.models.clone();
        let mini_button = motion::hovered("title-mini", move |h, _, cx| {
            let models = models.clone();
            let el = div()
                .id("title-mini")
                .w_8()
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(cx.theme().accent.opacity(h.t))
                .cursor_pointer()
                .tooltip(move |window, cx| {
                    gpui_component::tooltip::Tooltip::new(t("a11y.toggle_mini")).build(window, cx)
                })
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(move |_, window, cx| mini::open(models.clone(), window, cx))
                .child(icon("MinimizeScreenIcon").size(px(16.)).text_color(motion::mix(
                    cx.theme().muted_foreground,
                    cx.theme().foreground,
                    h.t,
                )));
            h.track(el).into_any_element()
        });
        let wide = window.viewport_size().width >= px(800.);
        let muted = cx.theme().muted_foreground;
        TitleBar::new().h(px(36.)).on_close_window(|_, window, cx| close_main(window, cx)).child(
            div()
                .relative()
                .flex_1()
                .h_full()
                .flex()
                .items_center()
                .child(img(ImageSource::Image(ICON.clone())).size_4().ml_1().mr_1().flex_none())
                .child(arrow(
                    "title-back",
                    "ArrowLeft01Icon",
                    20.,
                    t("common.back"),
                    can_back,
                    nav::back,
                ))
                .child(arrow(
                    "title-forward",
                    "ArrowRight01Icon",
                    20.,
                    t("common.forward"),
                    can_forward,
                    nav::forward,
                ))
                // Third in the browser's own group, never off: the page it fetches is always there.
                .child(arrow(
                    "title-refresh",
                    "Refresh03Icon",
                    16.,
                    t("common.refresh"),
                    true,
                    nav::refresh,
                ))
                // Below about 800px the buttons would run into it (#688).
                .when(wide, |d| {
                    d.child(
                        div()
                            .absolute()
                            .inset_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(muted)
                            .child("Limusic"),
                    )
                })
                // After the name, so it draws over it in a narrow window.
                .child(div().flex_1())
                .child(together::title_button(cx))
                .child(theater_button)
                .child(mini_button)
                .child(account::control(window, cx)),
        )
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
            // The page goes on under a panel: without this, the cards and rows the panel covers
            // still take the pointer's hovers, and the hover layer draws them unseen.
            .occlude()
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
}

/// The sidebar (`Sidebar.svelte`): the app's name, the nav, the library's playlists. Its own cached
/// view: any animation re-renders every view above it, and the shell is above everything, so
/// drawn inline the sidebar was rebuilt on every frame of a lyric sweep, a hover, a bar tick.
pub struct Sidebar {
    models: Models,
    nav: Entity<Nav>,
    panels: Entity<Panels>,
    shell: gpui::WeakEntity<Shell>,
    playing: bool,
    _subs: Vec<Subscription>,
}

impl Sidebar {
    fn new(models: Models, shell: gpui::WeakEntity<Shell>, cx: &mut Context<Self>) -> Self {
        let ui = cx.global::<Ui>();
        let (nav, panels) = (ui.nav.clone(), ui.panels.clone());
        let subs = vec![
            cx.observe(&nav, |_, _, cx| cx.notify()),
            cx.observe(&panels, |_, _, cx| cx.notify()),
            cx.observe(&models.library, |_, _, cx| cx.notify()),
            // Only whether something plays: the nav reads as lit unless the player covers it. Not on
            // every position tick, which redrew the whole sidebar four times a second.
            cx.observe(&models.playback, |this, pb, cx| {
                let playing = pb.read(cx).now.is_some();
                if playing != this.playing {
                    this.playing = playing;
                    cx.notify();
                }
            }),
        ];
        let playing = models.playback.read(cx).now.is_some();
        Sidebar { models, nav, panels, shell, playing, _subs: subs }
    }

    /// A sidebar entry (`Sidebar.svelte`'s nav): the page's icon and name, lit with a bar at its
    /// left edge while that page is open. The tint and colour fade in 150 ms (`transition-colors`),
    /// the bar grows in from 40% over 200 ms (its `transition:scale`), a hover washes in.
    #[allow(clippy::too_many_arguments)]
    fn nav_item(
        &self,
        id: &'static str,
        icon_name: &str,
        label: String,
        active: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
        on_click: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> impl IntoElement {
        let el: ElementId = id.into();
        let lit = motion::follow(
            motion::key(id, "lit"),
            active,
            motion::HOVER,
            motion::hover_curve(),
            false,
            window,
            cx,
        );
        let grow = motion::follow(
            motion::key(id, "bar"),
            active,
            Duration::from_millis(200),
            motion::enter(cx),
            false,
            window,
            cx,
        );
        let hover = motion::Hover::new(&el, window, cx);
        let theme = cx.theme();
        let (primary, fg, wash) =
            (theme.primary, theme.sidebar_foreground, theme.sidebar_accent.opacity(0.5));
        let h = hover.t * (1. - lit);
        let color = motion::mix(motion::mix(fg.opacity(0.7), fg, h), primary, lit);
        let scale = if motion::still(cx) { 1. } else { motion::lerp(0.4, 1., grow) };
        let item = div()
            .id(el)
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
            .bg(primary.opacity(0.1 * lit))
            .when(h > 0., |d| {
                d.child(
                    div()
                        .absolute()
                        .inset_0()
                        .rounded(crate::theme::radius_lg())
                        .bg(wash)
                        .opacity(h),
                )
            })
            .when(grow > 0., |d| {
                d.child(
                    div().absolute().left_0().top_0().bottom_0().flex().items_center().child(
                        div()
                            .h(px(20. * scale))
                            .w(px(4. * scale))
                            .rounded_tr_full()
                            .rounded_br_full()
                            .bg(primary)
                            .opacity(grow),
                    ),
                )
            })
            .on_click(cx.listener(move |this, _, window, cx| on_click(this, window, cx)))
            .child(icon(icon_name).size(px(20.)).text_color(color))
            .child(label);
        hover.track(item)
    }

    fn go(page: Page) -> impl Fn(&mut Self, &mut Window, &mut Context<Self>) {
        move |_, _, cx| nav::go(page.clone(), cx)
    }

    /// The library's playlists under the nav (`Sidebar.svelte`'s list), On Repeat first.
    fn playlists(
        &self,
        page: &Page,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let lib = self.models.library.read(cx).playlists.clone();
        let hovers: Vec<motion::Hover> = (0..lib.len())
            .map(|i| motion::Hover::new(&ElementId::from(("playlist", i)), window, cx))
            .collect();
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
            let row = div()
                .id(("playlist", i))
                .py_1p5()
                .pl_2()
                .pr_2()
                .flex()
                .items_center()
                .gap_2p5()
                .rounded(crate::theme::radius_lg())
                .cursor_pointer()
                .bg(wash.opacity(if here { 1. } else { hovers[i].t }))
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
                );
            hovers[i]
                .track(row)
                .context_menu(move |m, window, cx| cards::item_menu(m, &item, window, cx))
        });
        // Always there, signed out too: a playlist can live on this machine with no account.
        let new = widgets::button("new-playlist")
            .outline()
            .icon(Icon::new(tracks::Hi("Add01Icon")))
            .label(t("nav.new_playlist"))
            .w_full()
            .px_3()
            .mb_2()
            .rounded_full()
            .on_click(|_, window, cx| playlists::open_new(Vec::new(), false, window, cx));
        div()
            .mt_3()
            .pt_3()
            .border_t_1()
            .border_color(theme.sidebar_border)
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(new)
            .child(
                div()
                    .id("sidebar-playlists")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    // On a narrow window the player bar's card spans the sidebar's foot (D72).
                    .pb(px(BAR_H))
                    .flex()
                    .flex_col()
                    .when(lib.loading && lib.playlists.is_empty(), |d| {
                        d.child(
                            div()
                                .px_3()
                                .py_1p5()
                                .text_xs()
                                .text_color(muted)
                                .child(t("common.loading")),
                        )
                    })
                    .children(rows),
            )
    }
}

impl Render for Sidebar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (sidebar, border) = (theme.sidebar, theme.sidebar_border);
        let player = self.panels.read(cx).player && self.playing;
        let page = self.nav.read(cx).page.clone();
        let on = |p: Page| !player && page == p;
        let nav_items = div()
            .mt_2()
            .flex()
            .flex_col()
            .gap_1()
            .child(self.nav_item(
                "nav-home",
                "Home01Icon",
                t("nav.home"),
                on(Page::Home),
                window,
                cx,
                Self::go(Page::Home),
            ))
            .child(self.nav_item(
                "nav-search",
                "Search01Icon",
                t("nav.search"),
                on(Page::Search),
                window,
                cx,
                Self::go(Page::Search),
            ))
            .child(self.nav_item(
                "nav-library",
                "LibraryIcon",
                t("nav.library"),
                on(Page::Library),
                window,
                cx,
                Self::go(Page::Library),
            ))
            .child(self.nav_item(
                "nav-stats",
                "Chart02Icon",
                t("nav.stats"),
                on(Page::Stats),
                window,
                cx,
                Self::go(Page::Stats),
            ))
            .child(self.nav_item(
                "nav-settings",
                "Settings01Icon",
                t("nav.settings"),
                false,
                window,
                cx,
                |this, window, cx| {
                    let _ = this.shell.update(cx, |s, cx| s.open_settings(window, cx));
                },
            ));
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
            .child(nav_items)
            .child(self.playlists(&page, window, cx));
        side.size_full()
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::probe::begin();
        let theme = cx.theme();
        let (bg, fg) = (theme.background, theme.foreground);
        let muted = theme.muted_foreground;
        let fill = || StyleRefinement::default().flex_1().min_w_0().min_h_0().flex().flex_col();
        let playing = self.showing.is_some();
        let p = self.panels.read(cx);
        let (player, show_queue, show_lyrics, big) =
            (p.player && playing, p.show_queue(), p.show_lyrics(), p.big);
        // Theater covers everything, the titlebar and the bar included: fullscreen means
        // fullscreen. With nothing playing there is nothing to show, and it closes.
        let theater = p.theater;
        if theater && !playing {
            cx.defer_in(window, |_, window, cx| theater::set_open(false, window, cx));
        }
        if theater && playing {
            let cinema = self.video(0., true, window, cx);
            let calm = self.calm.clone();
            return self
                .root(bg, fg, cx)
                .on_mouse_move(move |ev: &gpui::MouseMoveEvent, _, cx| {
                    calm.update(cx, |c, cx| c.moved(ev.position, cx))
                })
                .child(crate::probe::mark())
                .child(
                    div()
                        .relative()
                        .size_full()
                        .when(!cinema, |d| {
                            d.child(
                                div().absolute().inset_0().child(
                                    AnyView::from(self.theater_room.clone())
                                        .cached(StyleRefinement::default().size_full()),
                                ),
                            )
                        })
                        .child(
                            div().absolute().inset_0().child(
                                AnyView::from(self.theater.clone())
                                    .cached(StyleRefinement::default().size_full()),
                            ),
                        )
                        .child(div().absolute().size_0().child(AnyView::from(self.picture.clone())))
                        .child(div().absolute().size_0().child(AnyView::from(self.flash.clone())))
                        .child(
                            div().absolute().inset_0().child(AnyView::from(self.chrome.clone())),
                        ),
                )
                .child(motion::smooth_wheel())
                .child(crate::probe::end());
        }
        let page = self.nav.read(cx).page.clone();
        let still = motion::still(cx);
        let (enter, normal) = (motion::enter(cx), motion::normal(cx));

        // A page comes in with a fade and an 8px rise (the web's `content-in`, with the rise GPUI
        // can afford); the now-playing view slides up over it and back down (`fly y: 100%`).
        let arrive = motion::arrive("page-in", &page, normal, &enter, window, cx);
        let rise = if still { 0. } else { 8. * (1. - arrive) };
        let np = motion::follow("np", player, motion::slow(cx), enter.clone(), false, window, cx);
        // Untabbed, open side panels take their width off the view from `lg` up.
        let np_inset = now::inset(self.panels.read(cx), window);
        let np_view = (np > 0.)
            .then(|| now::view(&self.now, &self.np_column, &self.room, &self.panels, window, cx));
        self.video(np, false, window, cx);
        // An album's or playlist's selection bar, above the hover layer like Home's way up.
        let select_bar = match (&page, &self.detail) {
            (Page::Album(_) | Page::Playlist(_), Some(d)) => Some(d.read(cx).select_bar.clone()),
            _ => None,
        };
        let page_view = match (&page, &self.detail) {
            (Page::Search, _) => AnyView::from(self.search.clone()),
            (Page::Library, _) => AnyView::from(self.library.clone()),
            (Page::History, _) => AnyView::from(self.history.clone()),
            (Page::Stats, _) => AnyView::from(self.stats.clone()),
            (Page::Album(_) | Page::Artist(_) | Page::Playlist(_), Some(d)) => {
                AnyView::from(d.clone())
            }
            (Page::Grid { .. }, _) => {
                self.grid.clone().map_or_else(|| AnyView::from(self.home.clone()), AnyView::from)
            }
            _ => AnyView::from(self.home.clone()),
        };

        // The side panels slide 32px in from the right as they fade (`fly x: 32`), and back out.
        let q = motion::follow("queue-panel", show_queue, normal, enter.clone(), false, window, cx);
        let l =
            motion::follow("lyrics-panel", show_lyrics, normal, enter.clone(), false, window, cx);
        // Below the web's `lg`, a panel covers most of the page: a scrim closes it.
        let narrow = window.viewport_size().width < px(1024.);
        let scrim = if narrow { q.max(l) } else { 0. };
        let slide = |t: f32| if still { 0. } else { 32. * (1. - t) };

        // Each panel runs to the window's foot, under the bar's card; where the card is over it,
        // its content stops above the card (D72).
        let w = f32::from(window.viewport_size().width);
        let queue_w = if show_queue { PANEL_W } else { 0. };
        let lyrics_x0 = if big { now::SIDEBAR_W } else { w - queue_w - PANEL_W };
        let lyrics_foot =
            if playing { bar::under_card(lyrics_x0, w - queue_w, window) } else { 0. };
        let queue_foot = if playing { bar::under_card(w - PANEL_W, w, window) } else { 0. };

        let lyrics_panel = (l > 0.).then(|| {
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
            )
            .relative()
            .left(px(slide(l)))
            .opacity(l)
            .pb(px(lyrics_foot));
            // Enlarged, it covers the page up to the queue panel.
            if big {
                panel.flex_1().min_w_0()
            } else {
                panel.w(px(PANEL_W)).flex_none()
            }
        });
        let queue_panel = (q > 0.).then(|| {
            Self::side_panel(t("queue.title"), AnyView::from(self.queue_list.clone()), None, cx)
                .w(px(PANEL_W))
                .flex_none()
                .relative()
                .left(px(slide(q)))
                .opacity(q)
                .pb(px(queue_foot))
        });

        // The bar rises 64px into place the first time something plays (`in:fly y: 64`); it
        // leaves at once, as the web's does. Its card floats centred in the window, over the
        // side panels, which run under it to the window's foot (D72).
        let bar_in = motion::follow("bar-in", playing, motion::RISE, enter, false, window, cx);
        let (card_x, card_w, _) = bar::card_box(f32::from(window.viewport_size().width));
        let titlebar = self.titlebar(window, cx);

        let main = div()
            .flex_1()
            .min_w_0()
            .relative()
            .flex()
            .flex_col()
            .child({
                let origin = cx.global::<Ui>().hover.read(cx).origin.clone();
                gpui::canvas(move |b, _, _| origin.set(b.origin), |_, _, _, _| {})
                    .absolute()
                    .size_full()
            })
            // Under a view that covers it all, the page is not drawn at all.
            .when(np < 1., |d| {
                d.child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .flex_col()
                        .relative()
                        .opacity(arrive)
                        // Home's header light, under the page so the page stays cached while it
                        // moves (D58).
                        .when(page == Page::Home, |d| {
                            d.child(
                                div()
                                    .absolute()
                                    .top(px(rise))
                                    .left_0()
                                    .size_full()
                                    .child(AnyView::from(self.home.read(cx).sky.clone())),
                            )
                        })
                        .child(page_view.cached(fill().relative().top(px(rise)))),
                )
            })
            // Hovers over the page, under everything that covers it (D24).
            .when(np < 1., |d| d.child(hover::layer(&cx.global::<Ui>().hover)))
            .when(np < 1. && page == Page::Home, |d| {
                d.child(AnyView::from(self.home.read(cx).up.clone()))
            })
            .when_some(select_bar.filter(|_| np < 1.), |d, bar| d.child(AnyView::from(bar)))
            .when(np > 0., |d| {
                d.child(
                    div()
                        .absolute()
                        .left_0()
                        .right(px(np_inset))
                        .h_full()
                        .top(relative(if still { 0. } else { 1. - np }))
                        .opacity(np)
                        .flex()
                        .flex_col()
                        .children(np_view),
                )
                .child(div().absolute().size_0().child(AnyView::from(self.picture.clone())))
                .child(div().absolute().size_0().child(AnyView::from(self.flash.clone())))
            })
            .when(scrim > 0., |d| {
                let panels = self.panels.clone();
                d.child(
                    div()
                        .id("panel-scrim")
                        .absolute()
                        .inset_0()
                        .bg(gpui::black().opacity(0.4 * scrim))
                        .on_click(move |_, _, cx| {
                            panels.update(cx, |p, cx| {
                                p.queue = false;
                                p.lyrics = false;
                                p.big = false;
                                cx.notify();
                            })
                        }),
                )
            })
            // The panels float over the page rather than squeezing it: lyrics on the left, queue
            // on the right.
            .when(lyrics_panel.is_some() || queue_panel.is_some(), |d| {
                d.child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .right_0()
                        .when(big && l > 0., |d| d.left_0())
                        .flex()
                        .children(lyrics_panel)
                        .children(queue_panel),
                )
            });

        self.root(bg, fg, cx)
            .child(crate::probe::mark())
            .child(titlebar)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(
                        AnyView::from(self.sidebar.clone())
                            .cached(StyleRefinement::default().w(px(240.)).h_full().flex_none()),
                    )
                    .child(main),
            )
            // Over everything the window draws, the hover layer and the panels included.
            .when(playing, |d| {
                d.child(
                    div()
                        .absolute()
                        .left(px(card_x))
                        .bottom(px(bar::CARD_SIDE))
                        .w(px(card_w))
                        .h(px(bar::CARD_H))
                        .opacity(bar_in)
                        .child(AnyView::from(self.bar.clone()).cached(
                            StyleRefinement::default().size_full().relative().top(px(if still {
                                0.
                            } else {
                                64. * (1. - bar_in)
                            })),
                        )),
                )
            })
            .child(motion::smooth_wheel())
            .child(crate::probe::end())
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

    #[test]
    fn untabbed_panels_stay_over_the_view() {
        let mut p = Panels { queue: true, untabbed: true, ..Default::default() };
        p.set_player(true);
        assert!(p.show_queue() && p.queue_lit());
        p.toggle_queue();
        assert!(!p.queue && !p.show_queue() && !p.queue_lit());
        p.open_lyrics();
        assert!(p.show_lyrics() && !p.big && p.tab == Tab::Queue);
    }
}
