//! Where the window is (the web UI's routes) and what any view needs to reach from a click: going
//! to a page, back, opening the player, the engine.

use std::future::Future;
use std::sync::Arc;

use gpui::{App, AppContext as _, Context, Entity, Global};
use limusic_core::state::AppState;

use super::Panels;

#[derive(Clone, PartialEq, Debug)]
pub enum Page {
    Home,
    Search,
    Library,
    Album(String),
    Artist(String),
    Playlist(String),
}

/// The page on screen and the way back to the ones before it.
pub struct Nav {
    pub page: Page,
    back: Vec<Page>,
}

impl Nav {
    pub fn new() -> Self {
        Nav { page: Page::Home, back: Vec::new() }
    }

    /// Whether the page changed. Going where you are is nothing, like clicking a link to the page
    /// you are on.
    pub fn go(&mut self, page: Page) -> bool {
        if page == self.page {
            return false;
        }
        self.back.push(std::mem::replace(&mut self.page, page));
        true
    }

    pub fn back(&mut self) -> bool {
        match self.back.pop() {
            Some(page) => {
                self.page = page;
                true
            }
            None => false,
        }
    }
}

/// The window's shared handles, for views several layers down (a card, a menu item).
pub struct Ui {
    pub state: Arc<AppState>,
    pub nav: Entity<Nav>,
    pub panels: Entity<Panels>,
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
    let nav = cx.global::<Ui>().nav.clone();
    nav.update(cx, |n, cx| {
        let went = n.back();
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
    }
}
