//! Moving songs within a playlist of yours, in its own order: by dragging rows (a mouse anywhere on
//! the row, a pen or a finger by its number, D107) and with the row menu's Move to the top and Move
//! to the bottom. The rows move at once and YouTube follows.
//!
//! Past the web (D39): ticked rows move together; a filtered list can be put in order too; one move
//! never waits for the last (they queue and go out as one request, YouTube's order put back if it
//! refuses); a row held at an edge keeps the list scrolling, long lists loading as they go.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashSet};
use std::ops::Range;
use std::rc::Rc;

use gpui::{
    canvas, div, point, prelude::*, px, AnyElement, App, Context, DragMoveEvent, HitboxBehavior,
    Pixels, Point, TouchDragEvent, TouchPhase, WeakEntity, Window,
};
use limusic_core::state::is_local_playlist;
use limusic_core::writes;

use super::{sort, Data, DetailPage, Page, Row, Then};
use crate::i18n::{t, tf};
use crate::ui::sidebar::Dragged;
use crate::ui::{motion, nav, queue, toast};

/// How close to the list's top or bottom a held row pulls it along, and how fast at the very
/// edge, in pixels a second.
const EDGE: f32 = 56.;
const PULL: f32 = 1100.;
/// The column header pinned over the top of the list.
pub(super) const PINNED: f32 = 40.;
/// A pen or a finger that travelled no further than this tapped the row.
const TAP: f32 = 8.;

/// A song by its `set_video_id`, and the one it goes in front of (none: the end).
type Move = (String, Option<String>);

/// Moves on their way to YouTube.
#[derive(Default)]
pub(super) struct Moves {
    /// Made while a request is in the air: they go out together after it.
    queue: Rc<RefCell<Vec<Move>>>,
    pub(super) sending: bool,
    /// The songs in the order YouTube last took, to go back to if it refuses the next. Those that
    /// came in since (a page, a song added) follow, as they came ([`record`]).
    settled: Vec<Option<String>>,
}

/// Rows being dragged to a new place.
pub(super) struct Held {
    /// Their places in the playlist.
    pub(super) rows: BTreeSet<usize>,
    /// The pointer, in the window.
    at: Point<Pixels>,
    /// The list row they would go in front of; none where letting go does nothing.
    pub(super) slot: Option<usize>,
    /// By a pen or a finger: GPUI draws no card for those, so the page does.
    pub(super) touch: bool,
}

/// `n` places with the `moving` ones taken out and put back together in front of place `before`
/// (`n` for the end): the old places in their new order. None when nothing would move.
fn reordered(n: usize, moving: &BTreeSet<usize>, before: usize) -> Option<Vec<usize>> {
    let stays = |r: Range<usize>| r.filter(|i| !moving.contains(i));
    let order: Vec<usize> = stays(0..before.min(n))
        .chain(moving.iter().copied())
        .chain(stays(before.min(n)..n))
        .collect();
    (order.len() == n && order.iter().enumerate().any(|(at, &i)| at != i)).then_some(order)
}

/// How fast to scroll for a row held at `y`: nothing between the edges, faster the closer
/// it is to one, and at full speed past it.
pub(in crate::ui) fn pull(y: f32, top: f32, bottom: f32) -> f32 {
    let up = ((top + EDGE - y) / EDGE).clamp(0., 1.);
    let down = ((y - (bottom - EDGE)) / EDGE).clamp(0., 1.);
    PULL * (down - up)
}

impl DetailPage {
    /// Your playlist: songs can leave it, and move in it.
    pub(super) fn mine(&self, cx: &App) -> bool {
        match (&self.data, &self.page) {
            (Some(Data::Playlist(p)), Page::Playlist(id)) => {
                crate::ui::playlists::editable(id, p, cx)
            }
            _ => false,
        }
    }

    /// The rows can move: your playlist, in its own order.
    pub(super) fn reorderable(&self, cx: &App) -> bool {
        self.sort == sort::DEFAULT && !self.desc && !self.resorting && self.mine(cx)
    }

    /// The songs a drag or a move of the row `handle` takes: every ticked one when it is ticked, as
    /// its menu does. None for a song that is no row of this list.
    fn lifted(&self, handle: &str) -> Option<BTreeSet<usize>> {
        let songs = self.songs();
        let at = songs.iter().position(|s| s.set_video_id.as_deref() == Some(handle))?;
        if !(self.selecting && self.picked.keys.contains(&at)) {
            return Some(BTreeSet::from([at]));
        }
        // One added a moment ago has no handle to move it by yet.
        let has = |i: &&usize| songs.get(**i).is_some_and(|s| s.set_video_id.is_some());
        Some(self.picked.keys.iter().filter(has).copied().collect())
    }

    fn hold(
        &mut self,
        rows: BTreeSet<usize>,
        at: Point<Pixels>,
        touch: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        // The pointer may rest at an edge, so the list is pulled each frame until the drag ends.
        let this = cx.weak_entity();
        motion::each_frame(window, move |dt, _, cx| {
            this.update(cx, |this, cx| this.pull_list(dt, cx)).unwrap_or(false)
        });
        self.glide = None;
        self.held = Some(Held { rows, at, slot: None, touch });
        cx.notify();
    }

    fn hold_at(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let slot = self.held.as_ref().and_then(|h| {
            let slot = self.slot_at(at, cx)?;
            self.place(slot, &h.rows).map(|_| slot)
        });
        let Some(held) = &mut self.held else { return };
        held.at = at;
        if held.slot != slot || held.touch {
            held.slot = slot;
            cx.notify();
        }
    }

    /// The list row a drop at `at` goes in front of, kept to the songs. None outside the list.
    fn slot_at(&self, at: Point<Pixels>, cx: &App) -> Option<usize> {
        let view = self.list.viewport_bounds();
        if !view.contains(&at) || at.y > view.bottom() - px(crate::ui::foot(cx)) {
            return None;
        }
        let (first, last) = self.tracks()?;
        for ix in self.list.logical_scroll_top().item_ix.max(first)..=last {
            match self.list.bounds_for_item(ix) {
                Some(b) if at.y >= b.center().y => {}
                _ => return Some(ix),
            }
        }
        Some(last + 1)
    }

    /// The song `moving` would go in front of, dropped at list row `slot`; the playlist's length for
    /// its end. None where YouTube cannot be told: after the last song loaded with more to come, or
    /// in front of one just added, which has no handle yet.
    fn place(&self, slot: usize, moving: &BTreeSet<usize>) -> Option<usize> {
        let Some(Data::Playlist(p)) = &self.data else { return None };
        let at = match (self.rows.get(slot), slot.checked_sub(1).and_then(|s| self.rows.get(s))) {
            (Some(Row::Track(i)), _) => *i,
            // Under the last row, which a filter may leave far from the playlist's end.
            (_, Some(Row::Track(i))) => i + 1,
            _ => return None,
        };
        match (at..p.items.len()).find(|i| !moving.contains(i)) {
            Some(i) => p.items[i].set_video_id.is_some().then_some(i),
            None => p.continuation.is_none().then_some(p.items.len()),
        }
    }

    /// Scrolls the list while a held row is at its edge. False once none is held.
    fn pull_list(&mut self, dt: f32, cx: &mut Context<Self>) -> bool {
        let Some(at) = self.held.as_ref().map(|h| h.at) else { return false };
        let view = self.list.viewport_bounds();
        if at.x < view.left() || at.x > view.right() {
            return true;
        }
        let bottom = view.bottom() - px(crate::ui::foot(cx));
        let speed = pull(f32::from(at.y), f32::from(view.top()) + PINNED, f32::from(bottom));
        if speed == 0. {
            return true;
        }
        self.list.scroll_by(px(speed * dt));
        // The footer is laid out, so the end is near: only a wheel asks for the next page by itself.
        if self.list.bounds_for_item(self.rows.len() - 1).is_some() {
            self.load_more(cx);
        }
        self.hold_at(at, cx);
        cx.notify();
        true
    }

    /// Songs are dragged somewhere in the window.
    pub(super) fn drag_moved(
        &mut self,
        ev: &DragMoveEvent<Dragged>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let at = ev.event.position;
        if self.held.is_none() && self.movable {
            let handle = ev.drag(cx).song.set_video_id.clone();
            let Some(rows) = handle.and_then(|h| self.lifted(&h)) else { return };
            self.hold(rows, at, false, window, cx);
        }
        self.hold_at(at, cx);
    }

    /// Let go over the list.
    pub(super) fn dropped(&mut self, d: &Dragged, at: Point<Pixels>, cx: &mut Context<Self>) {
        if self.held.is_some() {
            return self.put_down(cx);
        }
        // Yours, but sorted: say why the row went back instead of doing nothing.
        if self.reorderable(cx) || self.resorting || !self.mine(cx) {
            return;
        }
        let song = d.song.set_video_id.as_deref();
        let from = self.rows.iter().position(|r| {
            matches!(r, Row::Track(i) if song.is_some() && self.songs()[*i].set_video_id.as_deref() == song)
        });
        let (Some(from), Some(slot)) = (from, self.slot_at(at, cx)) else { return };
        if slot != from && slot != from + 1 {
            toast::info(cx, t("library.reorder_needs_default"));
        }
    }

    fn put_down(&mut self, cx: &mut Context<Self>) {
        let Some(held) = self.held.take() else { return };
        cx.notify();
        if let Some(before) = held.slot.and_then(|slot| self.place(slot, &held.rows)) {
            self.move_rows(held.rows, before, cx);
        }
    }

    /// The drag went nowhere, or the rows it named moved under it.
    pub(super) fn end_drag(&mut self, cx: &mut Context<Self>) {
        if self.held.take().is_some() {
            cx.notify();
        }
    }

    /// The row menu's Move to the top and Move to the bottom. The bottom is only known once every
    /// page is in.
    pub(super) fn move_to(&mut self, handle: String, bottom: bool, cx: &mut Context<Self>) {
        if bottom && self.once_loaded(Then::Bottom(handle.clone()), cx) {
            return toast::info(cx, t("common.loading"));
        }
        if !self.reorderable(cx) {
            return;
        }
        let Some(rows) = self.lifted(&handle) else { return };
        let n = self.songs().len();
        let top = || (0..n).find(|i| !rows.contains(i)).unwrap_or(n);
        let before = if bottom { n } else { top() };
        self.cursor_stays(&rows);
        self.move_rows(rows, before, cx);
    }

    /// The songs at `rows` in front of the one at `before` (the playlist's length: the end), at once,
    /// lit where they land, and YouTube told.
    fn move_rows(&mut self, rows: BTreeSet<usize>, before: usize, cx: &mut Context<Self>) {
        // A remove in the air puts its songs back by their place if it fails.
        if self.removing || self.singles > 0 || self.resorting {
            return toast::info(cx, t("common.loading"));
        }
        let handles = self.handles();
        let Some(order) = reordered(handles.len(), &rows, before) else { return };
        let next = handles.get(before).cloned().flatten();
        if before < handles.len() && next.is_none() {
            return;
        }
        let moves = rows.iter().filter_map(|&i| Some((handles[i].clone()?, next.clone())));
        self.moves.queue.borrow_mut().extend(moves);
        if !self.moves.sending {
            self.moves.settled.clear();
        }
        record(&mut self.moves.settled, &handles);
        self.permute(&order);
        let at = order.iter().position(|i| rows.contains(i)).unwrap_or(0);
        self.light(at..at + rows.len());
        self.send_moves(cx);
        cx.notify();
    }

    fn handles(&self) -> Vec<Option<String>> {
        self.songs().iter().map(|s| s.set_video_id.clone()).collect()
    }

    /// The songs in the order of their old places, the ticks going with them.
    fn permute(&mut self, order: &[usize]) {
        let Some(Data::Playlist(p)) = &mut self.data else { return };
        let mut old: Vec<_> = std::mem::take(&mut p.items).into_iter().map(Some).collect();
        p.items = order.iter().filter_map(|&i| old[i].take()).collect();
        let mut new = vec![0; order.len()];
        for (at, &i) in order.iter().enumerate() {
            new[i] = at;
        }
        self.picked.moved(&new);
        self.held = None;
        // As many rows as before and every song's as tall, so the list keeps its place.
        self.rows = self.build_rows();
    }

    /// Sends what is queued, one request at a time, each carrying every move made meanwhile. It
    /// outlives the page: leaving right after a drag loses nothing.
    fn send_moves(&mut self, cx: &mut Context<Self>) {
        let Page::Playlist(id) = &self.page else { return };
        if std::mem::replace(&mut self.moves.sending, true) {
            return;
        }
        self.sort_gen += 1;
        let (st, id, queue) = (self.state.clone(), id.clone(), self.moves.queue.clone());
        cx.spawn(async move |this, cx| {
            loop {
                let batch = queue.take();
                if batch.is_empty() {
                    break;
                }
                let after = this.update(cx, |this, _| this.handles());
                let (job_st, job_id) = (st.clone(), id.clone());
                let job = limusic_core::rt::spawn(async move {
                    writes::move_in_playlist(&job_st, &job_id, &batch).await
                });
                match job.await.unwrap_or_else(|e| Err(e.to_string())) {
                    Ok(()) => {
                        let _ = this.update(cx, |this, _| {
                            let settled = &mut this.moves.settled;
                            let was = std::mem::replace(settled, after.unwrap_or_default());
                            record(settled, &was);
                        });
                        if is_local_playlist(&id) {
                            // Its cover is its first song's.
                            let _ = this.update(cx, |this, cx| {
                                if let Some(Data::Playlist(p)) = &mut this.data {
                                    p.thumbnail = p.items.first().and_then(|s| s.thumbnail.clone());
                                    cx.notify();
                                }
                            });
                            let _ = cx.update(|cx| {
                                let fresh = crate::model::local_playlists(&nav::state(cx));
                                let library = cx.global::<nav::Ui>().library.clone();
                                library.update(cx, |l, cx| {
                                    l.set_local(fresh);
                                    cx.notify();
                                });
                            });
                        }
                    }
                    Err(e) => {
                        // What was made since stands on the move that failed.
                        queue.take();
                        let _ = this.update(cx, |this, cx| this.settle(cx));
                        let _ = cx.update(|cx| toast::error(cx, e));
                        break;
                    }
                }
            }
            let _ = this.update(cx, |this, _| this.moves.sending = false);
        })
        .detach();
    }

    /// Back to the order YouTube has; songs nothing has moved since they came in stay last.
    fn settle(&mut self, cx: &mut Context<Self>) {
        let was: std::collections::HashMap<_, _> =
            self.moves.settled.iter().enumerate().map(|(at, h)| (h, at)).collect();
        let place = |h: &Option<String>| h.as_ref().and_then(|_| was.get(h).copied());
        let handles = self.handles();
        let mut order: Vec<usize> = (0..handles.len()).collect();
        order.sort_by_key(|&i| place(&handles[i]).unwrap_or(usize::MAX));
        self.permute(&order);
        cx.notify();
    }

    /// The song whose number `at` is on, for a pen or a finger to hold it by.
    fn grip_at(&self, at: Point<Pixels>, cx: &App) -> Option<usize> {
        let view = self.list.viewport_bounds();
        // The list's and the row's padding, the box in select mode, the number.
        let grip = px(16. + 8. + 20. + 6. + if self.selecting { 28. } else { 0. });
        let (top, bottom) = (view.top() + px(PINNED), view.bottom() - px(crate::ui::foot(cx)));
        if !(view.left()..view.left() + grip).contains(&at.x) || !(top..bottom).contains(&at.y) {
            return None;
        }
        let (first, last) = self.tracks()?;
        let ix = (self.list.logical_scroll_top().item_ix.max(first)..=last)
            .map_while(|ix| self.list.bounds_for_item(ix).map(|b| (ix, b)))
            .take_while(|(_, b)| b.top() <= at.y)
            .find(|(_, b)| b.contains(&at))?
            .0;
        match self.rows.get(ix) {
            Some(Row::Track(i)) => Some(*i),
            _ => None,
        }
    }

    /// The card under a pen or a finger holding rows.
    pub(super) fn touch_card(&self, cx: &App) -> Option<AnyElement> {
        let held = self.held.as_ref().filter(|h| h.touch)?;
        let mut song = self.songs().get(*held.rows.first()?)?.clone();
        if held.rows.len() > 1 {
            song.title = tf("selection.count", &[("count", &held.rows.len().to_string())]);
        }
        let at = held.at
            - self.list.viewport_bounds().origin
            - point(px(queue::Ghost::MIDDLE), px(queue::Ghost::MIDDLE));
        let card = queue::ghost_card(&song, cx);
        Some(div().absolute().left(at.x).top(at.y).child(card).into_any_element())
    }
}

/// Takes a pen's or a finger's drag that starts on a row's number (D107, SCREENS rule 20): GPUI
/// sends those to `TouchDragEvent` or to the list's scroll, never to `on_drag`. Anywhere else on the
/// row it still scrolls the list.
pub(super) fn touch_layer(page: WeakEntity<DetailPage>) -> impl IntoElement {
    canvas(
        |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |_, hitbox, window, _| {
            window.on_mouse_event(move |ev: &TouchDragEvent, phase, window: &mut Window, cx| {
                if !phase.bubble() {
                    return;
                }
                let ours = page
                    .upgrade()
                    .is_some_and(|p| p.read(cx).held.as_ref().is_some_and(|h| h.touch));
                match ev.phase {
                    TouchPhase::Started => {
                        if window.default_prevented() || !hitbox.is_hovered(window) {
                            return;
                        }
                        let start = ev.start_position;
                        let rows = page.upgrade().and_then(|p| {
                            let p = p.read(cx);
                            let i = p.grip_at(start, cx)?;
                            p.lifted(p.songs().get(i)?.set_video_id.as_deref()?)
                        });
                        let Some(rows) = rows else { return };
                        window.prevent_default();
                        cx.stop_propagation();
                        let _ =
                            page.update(cx, |p, cx| p.hold(rows, ev.position, true, window, cx));
                    }
                    _ if !ours => {}
                    TouchPhase::Moved => {
                        cx.stop_propagation();
                        let _ = page.update(cx, |p, cx| p.hold_at(ev.position, cx));
                    }
                    TouchPhase::Ended => {
                        cx.stop_propagation();
                        let tapped = (ev.position - ev.start_position).magnitude() < TAP as f64;
                        let _ = page.update(cx, |p, cx| match tapped {
                            // Taking the drag took the tap with it: it still plays, or ticks.
                            true => {
                                p.end_drag(cx);
                                if let Some(i) = p.grip_at(ev.start_position, cx) {
                                    p.click_row(i, p.selecting.then_some(false), cx);
                                }
                            }
                            false => p.put_down(cx),
                        });
                    }
                    TouchPhase::Cancelled => {
                        cx.stop_propagation();
                        let _ = page.update(cx, |p, cx| p.end_drag(cx));
                    }
                }
            });
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

/// The songs of `seen` that `settled` lacks, after the ones it has, in the order given.
fn record(settled: &mut Vec<Option<String>>, seen: &[Option<String>]) {
    let have: HashSet<_> = settled.iter().cloned().collect();
    settled.extend(seen.iter().filter(|h| !have.contains(*h)).cloned());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refused_move_leaves_songs_that_came_in_meanwhile_as_they_came() {
        let songs = |s: &str| s.chars().map(|c| Some(c.to_string())).collect::<Vec<_>>();
        // B went before A; C and D came in while that was sent, and D goes before C.
        let mut settled = songs("AB");
        record(&mut settled, &songs("BACD"));
        assert_eq!(settled, songs("ABCD"), "what a refusal of the first goes back to");
        // YouTube took the first.
        let was = std::mem::replace(&mut settled, songs("BA"));
        record(&mut settled, &was);
        assert_eq!(settled, songs("BACD"), "and of the second");
    }

    #[test]
    fn moved_rows_land_together_in_front_of_the_place() {
        let go = |moving: &[usize], before| reordered(5, &moving.iter().copied().collect(), before);
        assert_eq!(go(&[3], 0), Some(vec![3, 0, 1, 2, 4]), "up");
        assert_eq!(go(&[0], 3), Some(vec![1, 2, 0, 3, 4]), "down");
        assert_eq!(go(&[1], 5), Some(vec![0, 2, 3, 4, 1]), "to the end");
        assert_eq!(go(&[0, 3], 2), Some(vec![1, 0, 3, 2, 4]), "apart, they land together");
        assert_eq!(go(&[0, 1], 5), Some(vec![2, 3, 4, 0, 1]), "in the order they had");
        assert_eq!(go(&[2], 2), None, "where it is");
        assert_eq!(go(&[2], 3), None, "in front of the next one");
        assert_eq!(go(&[3, 4], 5), None, "already last");
        assert_eq!(go(&[7], 0), None, "no such row");
    }

    #[test]
    fn a_held_row_pulls_the_list_harder_the_closer_to_the_edge() {
        let at = |y| pull(y, 100., 700.);
        assert_eq!(at(400.), 0.);
        assert_eq!(at(100. + EDGE), 0., "just inside");
        assert!(at(110.) < at(140.) && at(140.) < 0., "up, faster at the edge");
        assert!(at(690.) > at(660.) && at(660.) > 0., "down");
        assert_eq!((at(0.), at(900.)), (-PULL, PULL), "past it, full speed");
    }
}
