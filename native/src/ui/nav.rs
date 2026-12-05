//! Where the window is (the web UI's routes) and what any view needs to reach from a click: going
//! to a page, back, opening the player, the engine.

use std::future::Future;
use std::sync::Arc;

use gpui::{App, AppContext as _, Context, Entity, Global};
use limusic_core::state::AppState;

use super::Panels;
use crate::i18n::{t, tf};

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub enum Page {
    Home,
    Search,
    Library,
    History,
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
}

/// The page on screen and the way back to the ones before it, and forward again, as a browser's
/// history (the titlebar's arrows).
pub struct Nav {
    pub page: Page,
    back: Vec<Page>,
    forward: Vec<Page>,
}

impl Nav {
    pub fn new() -> Self {
        Nav { page: Page::Home, back: Vec::new(), forward: Vec::new() }
    }

    /// Whether the page changed. Going where you are is nothing, like clicking a link to the page
    /// you are on. A new page drops the way forward.
    pub fn go(&mut self, page: Page) -> bool {
        if page == self.page {
            return false;
        }
        self.back.push(std::mem::replace(&mut self.page, page));
        self.forward.clear();
        true
    }

    pub fn back(&mut self) -> bool {
        match self.back.pop() {
            Some(page) => {
                self.forward.push(std::mem::replace(&mut self.page, page));
                true
            }
            None => false,
        }
    }

    pub fn forward(&mut self) -> bool {
        match self.forward.pop() {
            Some(page) => {
                self.back.push(std::mem::replace(&mut self.page, page));
                true
            }
            None => false,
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
    pub library: Entity<crate::model::Library>,
    pub nav: Entity<Nav>,
    pub panels: Entity<Panels>,
    pub hover: Entity<super::hover::HoverLayer>,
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

pub fn back(cx: &mut App) -> bool {
    step(cx, Nav::back)
}

pub fn forward(cx: &mut App) -> bool {
    step(cx, Nav::forward)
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
/// (`openPlayer`).
// shortcut: always; the web UI's "open the player on play" switch (#64) lives in its localStorage.
pub fn open_player(cx: &mut App) {
    let panels = cx.global::<Ui>().panels.clone();
    panels.update(cx, |p, cx| {
        if !p.player {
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

/// "Play next" or "Add to queue" for songs already in hand, toasting what happened (`enqueue`).
pub fn enqueue(
    cx: &App,
    songs: Vec<innertube::SongItem>,
    next: bool,
    from: Option<String>,
    more: Option<String>,
) {
    try_run(cx, move |st| async move {
        let n = songs.len();
        if next {
            st.play_next(songs, from).await;
        } else {
            st.add_to_queue(songs, from, more).await;
        }
        Ok(Some(queued_toast(n, next)))
    });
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
}
