//! Where the window is (the web UI's routes) and what any view needs to reach from a click: going
//! to a page, back, opening the player, the engine.

use std::future::Future;
use std::sync::Arc;

use gpui::{App, AppContext as _, Context, Entity, Global, WeakEntity};
use limusic_core::state::{AppState, Rest};

use super::Panels;
use crate::i18n::{t, tf};

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub enum Page {
    Home,
    Search,
    Library,
    History,
    Stats,
    Album(String),
    Artist(String),
    Playlist(String),
    /// A browse grid (`/list` in the web UI): a title over the cards a browse id answers with,
    /// such as one Moods & Genres tile's playlists.
    Grid {
        id: String,
        params: Option<String>,
        title: String,
    },
    /// One of the listener's folders (D123), by its id.
    Folder(String),
    /// The lyric editor (`/lyrics-editor`), for one song by its video id.
    Editor(String),
    /// The lyrics team (`/team`): admins and review leads choose who reviews.
    Team,
    /// Review lyrics (`/review`): what waits for a reviewer, and one submission at a time.
    Review,
}

/// One search on the way back (`/search?q=..&cat=..` in the web UI's URL): the query and the tab
/// it was on, which the page restores when Back lands on it (`afterNavigate` on the web).
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct SearchRoute {
    pub query: String,
    /// `all`, `songs`, ... as `/search?cat=` spells it.
    pub cat: &'static str,
}

/// One stop on the way, with the search it showed: only a `Page::Search` reads `search`.
#[derive(Clone, PartialEq, Debug)]
struct Stop {
    page: Page,
    search: Option<SearchRoute>,
}

/// The page on screen and the way back to the ones before it, and forward again, as a browser's
/// history (the titlebar's arrows).
pub struct Nav {
    pub page: Page,
    back: Vec<Stop>,
    forward: Vec<Stop>,
    /// The search the page shows, or last showed: the sidebar's Search reopens it (`lastQuery` in
    /// the web UI's module scope), and the entry it lands on keeps it.
    search: Option<SearchRoute>,
}

impl Nav {
    pub fn new() -> Self {
        Nav { page: Page::Home, back: Vec::new(), forward: Vec::new(), search: None }
    }

    /// Whether the page changed. Going where you are is nothing, like clicking a link to the page
    /// you are on. A new page drops the way forward.
    pub fn go(&mut self, page: Page) -> bool {
        if page == self.page {
            return false;
        }
        self.push(page);
        true
    }

    /// A stop is the page being left and the search it showed; the one arriving keeps `search`.
    fn push(&mut self, page: Page) {
        let stop =
            Stop { page: std::mem::replace(&mut self.page, page), search: self.search.clone() };
        self.back.push(stop);
        self.forward.clear();
    }

    /// A submitted search runs on an entry of its own, so Back returns to the previous search
    /// rather than to browse (`goto('/search?q=..')`). What the entry already shows is replaced
    /// instead, like the web's `replaceState` on a URL that does not change.
    pub fn push_search(&mut self, route: SearchRoute) {
        if self.page == Page::Search && self.search.as_ref() == Some(&route) {
            return;
        }
        let search = std::mem::replace(&mut self.search, Some(route));
        let page = std::mem::replace(&mut self.page, Page::Search);
        self.back.push(Stop { page, search });
        self.forward.clear();
    }

    /// The field's X: the empty page is an entry of its own, and the last query is forgotten
    /// (`clearSearch` then `goto('/search')`).
    pub fn clear_search(&mut self) {
        if self.page != Page::Search || self.search.is_none() {
            return;
        }
        let stop = Stop { page: Page::Search, search: self.search.take() };
        self.back.push(stop);
        self.forward.clear();
    }

    /// The search the page shows, if the page on screen is one.
    pub fn search(&self) -> Option<&SearchRoute> {
        self.search.as_ref()
    }

    pub fn back(&mut self) -> bool {
        match self.back.pop() {
            Some(stop) => {
                let left = self.arrive(stop);
                self.forward.push(left);
                true
            }
            None => false,
        }
    }

    pub fn forward(&mut self) -> bool {
        match self.forward.pop() {
            Some(stop) => {
                let left = self.arrive(stop);
                self.back.push(left);
                true
            }
            None => false,
        }
    }

    /// Land on `stop`: the page and the search change together, and the stop left keeps both.
    fn arrive(&mut self, stop: Stop) -> Stop {
        Stop {
            page: std::mem::replace(&mut self.page, stop.page),
            search: std::mem::replace(&mut self.search, stop.search),
        }
    }

    pub fn can_back(&self) -> bool {
        !self.back.is_empty()
    }

    pub fn can_forward(&self) -> bool {
        !self.forward.is_empty()
    }
}

/// The window's shared handles, for views several layers down (a card, a menu item).
pub struct Ui {
    pub state: Arc<AppState>,
    pub playback: Entity<crate::model::Playback>,
    pub queue: Entity<crate::model::Queue>,
    pub library: Entity<crate::model::Library>,
    pub lyrics: Entity<crate::model::NowLyrics>,
    pub nav: Entity<Nav>,
    pub panels: Entity<Panels>,
    pub hover: Entity<super::hover::HoverLayer>,
    /// The shell, set once the window has one: a menu that changes what a page shows fetches it
    /// again (`block_artist`).
    pub shell: Option<WeakEntity<super::Shell>>,
}

impl Global for Ui {}

pub fn state(cx: &App) -> Arc<AppState> {
    cx.global::<Ui>().state.clone()
}

/// Go to a page. The player steps down whether or not the page changed: someone who clicked a
/// link wants to see where it goes.
pub fn go(page: Page, cx: &mut App) {
    let (nav, panels) = (cx.global::<Ui>().nav.clone(), cx.global::<Ui>().panels.clone());
    nav.update(cx, |n, cx| {
        if n.go(page) {
            cx.notify();
        }
    });
    panels.update(cx, |p, cx| {
        if p.player {
            p.set_player(false);
            cx.notify();
        }
    });
}

/// A submitted search: its own entry on the way back (`goto('/search?q=..')`), and the search the
/// sidebar's Search reopens.
pub fn push_search(route: SearchRoute, cx: &mut App) {
    let nav = cx.global::<Ui>().nav.clone();
    nav.update(cx, |n, cx| {
        n.push_search(route);
        cx.notify();
    });
}

/// The field's X: back to the empty page as an entry of its own, the last query forgotten.
pub fn clear_search(cx: &mut App) {
    let nav = cx.global::<Ui>().nav.clone();
    nav.update(cx, |n, cx| {
        n.clear_search();
        cx.notify();
    });
}

pub fn back(cx: &mut App) -> bool {
    step(cx, Nav::back)
}

pub fn forward(cx: &mut App) -> bool {
    step(cx, Nav::forward)
}

/// The titlebar's Refresh: the page on screen fetched again, as F5 does (`refreshView`).
pub fn refresh(cx: &mut App) -> bool {
    refetch_page(cx);
    true
}

fn step(cx: &mut App, f: fn(&mut Nav) -> bool) -> bool {
    let nav = cx.global::<Ui>().nav.clone();
    nav.update(cx, |n, cx| {
        let went = f(n);
        if went {
            cx.notify();
        }
        went
    })
}

/// Show the now-playing view, as starting something to listen to does in the web UI
/// (`openPlayer`), unless Settings turned that off (#64): then the music starts where you are.
pub fn open_player(cx: &mut App) {
    let panels = cx.global::<Ui>().panels.clone();
    panels.update(cx, |p, cx| {
        if !p.player && p.open_on_play {
            p.set_player(true);
            cx.notify();
        }
    });
}

/// Run `job` on the engine's runtime and hand its answer to `done` on this view.
pub fn fetch<V: 'static, T: Send + 'static>(
    cx: &mut Context<V>,
    job: impl Future<Output = T> + Send + 'static,
    done: impl FnOnce(&mut V, T, &mut Context<V>) + 'static,
) {
    let job = limusic_core::rt::spawn(job);
    cx.spawn(async move |this, cx| {
        if let Ok(v) = job.await {
            let _ = this.update(cx, |this, cx| done(this, v, cx));
        }
    })
    .detach();
}

/// Run an engine call that answers through events, from anywhere.
pub fn run(cx: &App, job: impl FnOnce(Arc<AppState>) -> super::BoxFuture + Send + 'static) {
    super::engine(&state(cx), job);
}

/// Run a fallible engine call from anywhere. `Ok(Some(msg))` shows a success toast, an error shows
/// an error toast, `Ok(None)` shows nothing.
pub fn try_run<F>(cx: &App, job: impl FnOnce(Arc<AppState>) -> F + Send + 'static)
where
    F: Future<Output = Result<Option<String>, String>> + Send + 'static,
{
    try_run_then(cx, move |st| async move { job(st).await.map(|msg| (msg, ())) }, |_, ()| {});
}

/// `try_run` for a write whose outcome the window acts on once it lands, on the UI thread: the
/// toast to word (if any), then whatever the job handed back, such as a count to move.
pub fn try_run_then<T, F, G>(
    cx: &App,
    job: impl FnOnce(Arc<AppState>) -> F + Send + 'static,
    then: G,
) where
    T: Send + 'static,
    F: Future<Output = Result<(Option<String>, T), String>> + Send + 'static,
    G: FnOnce(&mut App, T) + Send + 'static,
{
    let st = state(cx);
    let job = limusic_core::rt::spawn(async move { job(st).await });
    cx.spawn(async move |cx| {
        let answer = job.await;
        let _ = cx.update(|cx| match answer {
            Ok(Ok((msg, out))) => {
                if let Some(msg) = msg {
                    super::toast::success(cx, msg);
                }
                then(cx, out);
            }
            Ok(Err(e)) => super::toast::error(cx, e),
            _ => {}
        });
    })
    .detach();
}

/// Start a radio and show the player (`startRadio`): a notice first, since it takes a moment.
pub fn start_radio(cx: &mut App, kind: &'static str, id: String, name: Option<String>) {
    super::toast::info(cx, t("toasts.starting_radio"));
    open_player(cx);
    try_run(cx, move |st| async move { st.start_radio(kind, &id, name, None).await.map(|_| None) });
}

/// Block an artist and make it act now (`blockArtist`): the stored list and the fetch filter, the
/// queue in hand, and the page on screen, which fetched before the block and still holds their
/// rows. `id` is the channel browseId when the row that was blocked linked one; a name alone is a
/// key in its own right (`BlockList` matches both).
pub fn block_artist(cx: &mut App, id: Option<String>, name: String) {
    let name = name.trim().to_owned();
    if name.is_empty() {
        return;
    }
    let st = state(cx);
    let entry = limusic_core::blocked::BlockedArtist {
        id: id.filter(|i| !i.is_empty()),
        name: name.clone(),
    };
    limusic_core::blocked::block(&st.db, entry);
    let filter = limusic_core::blocked::block_list(&st.db);
    st.it.set_blocked(filter.clone());
    // The filter only covers what is fetched from here on. The queue in hand is cleaned out the
    // way the Tauri app's `block_artist` does it, and the page goes through F5's path.
    super::engine(&st, move |st| {
        Box::pin(async move {
            st.purge_blocked(&filter).await;
        })
    });
    super::toast::success(cx, tf("toasts.blocked_artist", &[("name", &name)]));
    refetch_page(cx);
}

/// Library ▸ Songs has `song` now, or has it no longer, by its own toggle.
pub fn song_saved(song: innertube::SongItem, cx: &mut App) {
    let shell = cx.global::<Ui>().shell.as_ref().and_then(|s| s.upgrade());
    let Some(library) = shell.map(|s| s.read(cx).library.clone()) else { return };
    library.update(cx, |page, cx| page.song_saved(song, cx));
}

/// These playlists took songs, from the dialog, a menu or a drop: the page that lists one of them
/// shows them too.
pub(super) fn songs_added(playlists: &[&str], cx: &mut App) {
    if let Some(shell) = cx.global::<Ui>().shell.as_ref().and_then(|s| s.upgrade()) {
        shell.update(cx, |s, cx| s.songs_added(playlists, cx));
    }
}

/// Fetch the page on screen again the way F5 does, once whatever asked has returned: a menu that
/// changes the list it was opened from (a block) closes over the page being replaced.
fn refetch_page(cx: &mut App) {
    let shell = cx.global::<Ui>().shell.clone();
    let window = cx.active_window();
    cx.defer(move |cx| {
        let (Some(shell), Some(window)) = (shell.as_ref().and_then(|s| s.upgrade()), window) else {
            return;
        };
        let _ = window.update(cx, |_, window, cx| {
            let _ = shell.update(cx, |shell, cx| shell.refresh(window, cx));
        });
    });
}

/// "Play next" or "Add to queue" for songs already in hand, toasting what happened (`enqueue`).
pub fn enqueue(
    cx: &App,
    songs: Vec<innertube::SongItem>,
    next: bool,
    from: Option<String>,
    more: Option<Rest>,
) {
    try_run(cx, move |st| async move { Ok(add(&st, songs, next, from, more).await) });
}

/// Queue `songs`, next or at the end. Answers the toast to show, if any.
pub async fn add(
    st: &Arc<AppState>,
    songs: Vec<innertube::SongItem>,
    next: bool,
    from: Option<String>,
    more: Option<Rest>,
) -> Option<String> {
    let n = songs.len();
    if next {
        st.play_next(songs, from).await;
    } else {
        st.add_to_queue(songs, from, more).await;
    }
    // A guest's songs go to the host as suggestions, which the engine says itself.
    (!st.lt.is_guest().await).then(|| queued_toast(n, next))
}

pub fn queued_toast(n: usize, next: bool) -> String {
    let count = n.to_string();
    match (next, n) {
        (true, 1) => t("toasts.playing_next_one"),
        (true, _) => tf("toasts.playing_next", &[("count", &count)]),
        (false, 1) => t("toasts.added_to_queue_one"),
        (false, _) => tf("toasts.added_to_queue", &[("count", &count)]),
    }
}

pub fn new_nav(cx: &mut App) -> Entity<Nav> {
    cx.new(|_| Nav::new())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn back_retraces_the_way_here() {
        let mut n = Nav::new();
        assert!(!n.go(Page::Home), "already there");
        assert!(n.go(Page::Album("a".into())));
        assert!(n.go(Page::Artist("b".into())));
        assert!(n.back() && n.page == Page::Album("a".into()));
        assert!(n.back() && n.page == Page::Home);
        assert!(!n.back());
        assert!(n.forward() && n.page == Page::Album("a".into()));
        assert!(n.can_back() && n.can_forward());
        // A new page drops the way forward, as in a browser.
        assert!(n.go(Page::Search) && !n.can_forward() && !n.forward());
    }

    fn route(query: &str, cat: &'static str) -> SearchRoute {
        SearchRoute { query: query.into(), cat }
    }

    #[test]
    fn each_search_is_its_own_way_back() {
        let mut n = Nav::new();
        assert!(n.go(Page::Search), "the sidebar's Search is one entry");
        n.push_search(route("a", "all"));
        n.push_search(route("b", "songs"));
        assert_eq!(n.search().map(|r| r.query.as_str()), Some("b"));
        // Back walks the searches, each on its own tab, before browse and then the page.
        assert!(n.back() && n.page == Page::Search && n.search() == Some(&route("a", "all")));
        assert!(n.back() && n.page == Page::Search && n.search().is_none());
        assert!(n.back() && n.page == Page::Home);
        assert!(n.forward() && n.page == Page::Search && n.search().is_none());
        assert!(n.forward() && n.search() == Some(&route("a", "all")));
        // The same search again replaces its entry instead of stacking one.
        n.push_search(route("a", "all"));
        assert!(n.back() && n.search().is_none(), "the replaced entry is the one behind it");
    }

    #[test]
    fn clearing_the_field_forgets_the_search_and_is_one_more_entry() {
        let mut n = Nav::new();
        n.push_search(route("a", "all"));
        n.clear_search();
        assert!(n.search().is_none(), "the last query is forgotten");
        assert!(n.back() && n.search() == Some(&route("a", "all")));
        // An empty page with nothing to clear is no entry of its own.
        let mut n = Nav::new();
        n.go(Page::Search);
        n.clear_search();
        assert!(n.back() && n.page == Page::Home);
    }
}
