//! Several songs and videos picked among the results, to act on them together: the playlist's select
//! mode (`ui/select.rs`) over the songs' rows and the videos' cards. The top result has its own
//! buttons, and an album, an artist or a playlist is no song: those open as ever.

use std::rc::Rc;

use gpui::{
    div, prelude::*, px, AnyElement, App, ClickEvent, Context, Div, MouseButton, MouseDownEvent,
    Pixels, SharedString,
};
use gpui_component::menu::ContextMenuExt as _;
use gpui_component::ActiveTheme as _;
use innertube::{BrowseItem, SongItem};

use super::super::select::{self, Bar, Picking, Selection, Tick};
use super::super::tracks::{self, From};
use super::super::{cards, hover};
use super::{as_song, Cat, SearchPage};

/// Where the videos' places start: one selection holds both, so what is done with it goes to all.
pub(super) const VIDEOS: usize = 1 << 20;

/// The ticks move with their songs as the lists behind them change (a page more at the end, songs
/// from AI artists shown or folded away). One that left takes its tick along.
pub(super) fn follow(
    picked: &mut Selection,
    old: (&[SongItem], &[BrowseItem]),
    new: (&[SongItem], &[BrowseItem]),
) {
    picked.remap(|k| match k.checked_sub(VIDEOS) {
        Some(v) => {
            let id = &old.1.get(v)?.id;
            new.1.iter().position(|n| n.id == *id).map(|i| VIDEOS + i)
        }
        None => {
            let id = &old.0.get(k)?.video_id;
            new.0.iter().position(|n| n.video_id == *id)
        }
    });
}

impl SearchPage {
    /// What can be picked on the tab on screen, in its order: what a Shift range covers.
    fn shown(&self) -> Vec<usize> {
        if self.found.is_none() || self.searching || self.error.is_some() {
            return Vec::new();
        }
        match self.cat {
            Cat::All => {
                let videos = self.board_videos_shown();
                let videos = videos.iter().filter_map(|v| self.video_place(&v.id));
                self.board_songs_shown().into_iter().chain(videos).collect()
            }
            Cat::Songs => (0..self.song_rows.len()).collect(),
            Cat::Videos => (VIDEOS..VIDEOS + self.videos.len()).collect(),
            _ => Vec::new(),
        }
    }

    /// Select mode has nothing to work on here.
    pub(super) fn nothing_to_pick(&self) -> bool {
        !self.selecting && self.shown().is_empty()
    }

    fn video_place(&self, id: &str) -> Option<usize> {
        self.videos.iter().position(|v| v.id == id).map(|i| VIDEOS + i)
    }

    fn song_at(&self, key: usize) -> Option<SongItem> {
        match key.checked_sub(VIDEOS) {
            Some(v) => self.videos.get(v).map(as_song),
            None => self.song_rows.get(key).cloned(),
        }
    }

    /// Other results, or another tab: what was picked among the last ones is let go at once.
    pub(super) fn let_go(&mut self) {
        self.selecting = false;
        self.picked = Selection::default();
    }

    /// A click on a song or a video: it plays, or ticks ([`select::ticks`]).
    pub(super) fn click(&mut self, key: usize, ev: &ClickEvent, cx: &mut Context<Self>) {
        match select::ticks(ev, self.selecting, cx) {
            Some(range) => {
                self.selecting = true;
                let shown = self.shown();
                self.picked.toggle(key, &shown, range);
                cx.notify();
            }
            None => {
                if let Some(song) = self.song_at(key) {
                    cards::play_song(song, cx);
                }
            }
        }
    }

    /// What `key`'s row draws of the selection, between the rows `above` and `below` it.
    pub(super) fn tick(
        &self,
        key: usize,
        above: Option<usize>,
        below: Option<usize>,
    ) -> Option<Tick> {
        (self.boxes > 0.).then(|| self.picked.tick(key, above, below, self.boxes))
    }

    /// What `key`'s menu and a drag of it take: every ticked song when it is one of them.
    pub(super) fn from(&self, key: usize, cx: &Context<Self>) -> From {
        if !self.selecting || self.picked.keys.len() < 2 || !self.picked.keys.contains(&key) {
            return From::List;
        }
        let page = cx.entity().downgrade();
        let many =
            move |cx: &App| page.upgrade().map(|p| p.read(cx).picked_songs()).unwrap_or_default();
        From::Picked(Rc::new(many), None)
    }

    /// A video's `card`, its picture `w` by `h`, as something to tick: in select mode a layer over it
    /// takes the pointer, with the box on the picture's corner; out of it the layer passes every
    /// click but Ctrl's and Shift's on to the card.
    pub(super) fn pickable(
        &self,
        video: &BrowseItem,
        card: AnyElement,
        (w, h, radius): (f32, f32, Pixels),
        cx: &Context<Self>,
    ) -> AnyElement {
        let Some(key) = self.video_place(&video.id) else { return card };
        let id = SharedString::from(format!("search-pick-{}", video.id));
        let layer = div()
            .id(id.clone())
            .absolute()
            .inset_0()
            // Not the card's as well, nor a drag's start on the page under it.
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                    if this.selecting || ev.modifiers.shift || ev.modifiers.secondary(cx) {
                        cx.stop_propagation();
                    }
                }),
            )
            .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| {
                if select::ticks(ev, this.selecting, cx).is_some() {
                    cx.stop_propagation();
                    this.click(key, ev, cx);
                }
            }));
        let layer = match self.tick(key, None, None) {
            Some(tick) if self.selecting => {
                let (song, from) = (as_song(video), self.from(key, cx));
                let lit: hover::Draw = Rc::new(move |look, _, _| {
                    let veil = gpui::white().opacity(0.12 * look.t);
                    let veil = div().w(px(w)).h(px(h)).rounded(radius).bg(veil);
                    div().size_full().child(veil).into_any_element()
                });
                let layer = layer.cursor_pointer().block_mouse_except_scroll();
                let layer = layer.child(mark(tick, w, h, radius, cx));
                hover::report(tracks::carried(layer, &song, &from), id.into(), lit)
                    .context_menu(move |menu, window, cx| {
                        tracks::track_menu(menu, &song, from.clone(), window, cx)
                    })
                    .into_any_element()
            }
            // Fading out: the card has the pointer back already.
            Some(tick) => layer.child(mark(tick, w, h, radius, cx)).into_any_element(),
            None => layer.into_any_element(),
        };
        div().relative().flex_none().child(card).child(layer).into_any_element()
    }
}

/// A tick on a picture: the box on a disc of the page's colour, so it reads over any picture, and a
/// ticked one framed and tinted as a row is.
fn mark(tick: Tick, w: f32, h: f32, radius: Pixels, cx: &App) -> Div {
    let (primary, bg) = (cx.theme().primary, cx.theme().background);
    div()
        .absolute()
        .top_0()
        .left_0()
        .w(px(w))
        .h(px(h))
        .opacity(tick.shown)
        .when(tick.on > 0., |d| {
            let frame = div().absolute().inset_0().rounded(radius).opacity(tick.on);
            d.child(frame.border_2().border_color(primary).bg(primary.opacity(0.15)))
        })
        .child(
            div()
                .absolute()
                .top_2()
                .left_2()
                .size_7()
                .rounded_full()
                .bg(bg.opacity(0.85))
                .flex()
                .items_center()
                .justify_center()
                .child(select::check(tick.on, cx)),
        )
}

impl Picking for SearchPage {
    fn bar_up(&self) -> bool {
        self.selecting
    }

    /// Select all is the songs' or the videos' whole list as far as it is loaded: a search has no
    /// end to walk to. On All it is the songs listed there, never videos further down the page
    /// that nobody looked at.
    fn bar_state(&self, _: &App) -> Bar {
        let shown = self.shown();
        let offer = self.offered(&shown);
        let all = offer.iter().all(|k| self.picked.keys.contains(k));
        Bar {
            count: self.picked.keys.len(),
            hidden: self.picked.hidden(&shown),
            all: (!all).then_some(offer.len()),
            walking: false,
            busy: false,
            remove: None,
        }
    }

    fn picked_songs(&self) -> Vec<SongItem> {
        self.picked.keys.iter().filter_map(|&k| self.song_at(k)).collect()
    }

    fn set_selecting(&mut self, on: bool, cx: &mut Context<Self>) {
        self.selecting = on;
        if !on {
            self.picked.clear();
        }
        cx.notify();
    }

    fn select_all(&mut self, cx: &mut Context<Self>) {
        let shown = self.shown();
        self.picked.select_all(self.offered(&shown));
        cx.notify();
    }

    fn clear_selection(&mut self, cx: &mut Context<Self>) {
        self.picked.clear();
        cx.notify();
    }
}

impl SearchPage {
    /// What Select all ticks of `shown`.
    fn offered<'a>(&self, shown: &'a [usize]) -> &'a [usize] {
        match self.cat {
            Cat::All => songs_of(shown),
            _ => shown,
        }
    }
}

/// The songs, which come before the videos.
fn songs_of(shown: &[usize]) -> &[usize] {
    &shown[..shown.partition_point(|&k| k < VIDEOS)]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn songs(ids: &[&str]) -> Vec<SongItem> {
        let song = |id: &&str| SongItem { video_id: (*id).into(), ..Default::default() };
        ids.iter().map(song).collect()
    }

    fn videos(ids: &[&str]) -> Vec<BrowseItem> {
        let video = |s| super::super::super::home::song_card(s);
        songs(ids).into_iter().map(video).collect()
    }

    fn keys(s: &Selection) -> Vec<usize> {
        s.keys.iter().copied().collect()
    }

    #[test]
    fn ticks_stay_on_their_songs_as_the_lists_change() {
        let (s, v) = (songs(&["a", "b", "c"]), videos(&["x", "y"]));
        let shown = [0, 1, 2, VIDEOS, VIDEOS + 1];
        let mut picked = Selection::default();
        picked.toggle(1, &shown, false);
        picked.toggle(2, &shown, false);
        picked.toggle(VIDEOS + 1, &shown, false);
        // More of each at the end: nothing moves.
        let (more, clips) = (songs(&["a", "b", "c", "d"]), videos(&["x", "y", "z"]));
        follow(&mut picked, (&s, &v), (&more, &clips));
        assert_eq!(keys(&picked), [1, 2, VIDEOS + 1]);
        // One came in ahead of them, one ticked was folded away, and the videos went.
        let other = songs(&["n", "a", "c", "d"]);
        follow(&mut picked, (&more, &clips), (&other, &[]));
        assert_eq!(keys(&picked), [2], "c, where it is now");
    }

    #[test]
    fn a_range_starts_over_when_its_song_is_gone() {
        let (s, less) = (songs(&["a", "b", "c", "d"]), songs(&["a", "c", "d"]));
        let mut picked = Selection::default();
        picked.toggle(1, &[0, 1, 2, 3], false);
        follow(&mut picked, (&s, &[]), (&less, &[]));
        picked.toggle(2, &[0, 1, 2], true);
        assert_eq!(keys(&picked), [2], "b was the anchor: only the row clicked");
    }

    #[test]
    fn a_range_runs_from_the_songs_into_the_videos_and_select_all_stops_before_them() {
        // The board: the song at 1 is its top result, so its row is not there.
        let shown = [0, 2, 3, VIDEOS, VIDEOS + 1];
        let mut picked = Selection::default();
        picked.toggle(3, &shown, false);
        picked.toggle(VIDEOS + 1, &shown, true);
        assert_eq!(keys(&picked), [3, VIDEOS, VIDEOS + 1]);
        assert_eq!(songs_of(&shown), [0, 2, 3]);
        assert!(songs_of(&shown[3..]).is_empty());
    }
}
