//! Getting around a long album or playlist: the Now playing pill, back to the playing row once it
//! has scrolled away (#366, D47), and Scroll to bottom beside the sort.
//!
//! Past the web (D39): of a song in the list twice, the pill goes to the one playing; it glides, a
//! screen's worth at most, and lands the row mid-page; the wheel takes over at any point.

use std::time::Instant;

use gpui::{
    canvas, div, prelude::*, px, AnyElement, App, Context, Entity, ListOffset, Pixels,
    SharedString, Subscription, WeakEntity, Window,
};

use super::{reorder, DetailPage, Row, SongItem, Then, ROW};
use crate::ui::{motion, nav, queue};

/// The list on its way to a row: `from` and `to` are how much of the list shows above row `ix`.
pub(super) struct Glide {
    ix: usize,
    from: Pixels,
    to: Pixels,
    start: Instant,
    /// Ends on the list's very end.
    end: bool,
}

impl DetailPage {
    /// The list rows of the first and the last song shown.
    pub(super) fn tracks(&self) -> Option<(usize, usize)> {
        let track = |r: &Row| matches!(r, Row::Track(_));
        Some((self.rows.iter().position(track)?, self.rows.iter().rposition(track)?))
    }

    /// This row plays, as the song it lists or as its other version: a list made by YouTube holds
    /// the music video and plays the song, and the Song/Video switch trades them too.
    pub(super) fn is_now(&self, song: &SongItem, cx: &App) -> bool {
        let Some(now) = self.now.as_deref() else { return false };
        if song.video_id == now {
            return true;
        }
        let q = self.queue.read(cx);
        q.items.get(q.current).is_some_and(|playing| {
            playing.video_id == now
                && playing.counterpart.as_ref() == Some(&song.video_id)
                && playing.set_video_id == song.set_video_id
        })
    }

    /// The playing song's list row: the queue's own copy of a song the list holds twice.
    fn playing_row(&self, cx: &App) -> Option<usize> {
        let now = self.now.as_deref()?;
        let q = self.queue.read(cx);
        let copy = q.items.get(q.current).filter(|s| s.video_id == now);
        let copy = copy.and_then(|s| s.set_video_id.as_deref());
        let songs = self.songs();
        let mut first = None;
        for (ix, row) in self.rows.iter().enumerate() {
            let Row::Track(i) = row else { continue };
            if !self.is_now(&songs[*i], cx) {
                continue;
            }
            if copy.is_none() || songs[*i].set_video_id.as_deref() == copy {
                return Some(ix);
            }
            first = first.or(Some(ix));
        }
        first
    }

    /// Drawn over the page after its list: once that has laid out, whether the playing row is off
    /// screen, and which way. Told to the pill as `watch_picks` tells the dock.
    pub(super) fn watch_playing(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let row = self.playing_row(cx);
        if row.is_none() && self.away.is_none() {
            return None;
        }
        let (list, page) = (self.list.clone(), cx.entity().downgrade());
        let watch = canvas(
            move |b, _, cx| {
                let away = row.and_then(|ix| {
                    if ix < list.logical_scroll_top().item_ix {
                        return Some(true);
                    }
                    let Some(r) = list.bounds_for_item(ix) else { return Some(false) };
                    let foot = b.bottom() - px(crate::ui::foot(cx));
                    match r.bottom() <= b.top() + px(reorder::PINNED) {
                        true => Some(true),
                        false => (r.top() >= foot).then_some(false),
                    }
                });
                cx.defer(move |cx| {
                    let _ = page.update(cx, |p, cx| {
                        if p.away != away {
                            p.away = away;
                            cx.notify();
                        }
                    });
                });
            },
            |_, _, _, _| {},
        );
        Some(watch.absolute().top_0().left_0().size_full().into_any_element())
    }

    /// How much of the list shows above row `ix`, by the songs' own height: the list knows the
    /// heights only of rows it has drawn. Endless when that cannot be said.
    pub(super) fn above(&self, ix: usize) -> Pixels {
        let Some((first, last)) = self.tracks() else { return px(0.) };
        let top = self.list.logical_scroll_top();
        let from = |row: usize, y: Pixels| y + px((ix as f32 - row as f32) * ROW);
        if top.item_ix < first {
            let head = self.list.bounds_for_item(first);
            let y = head.map(|b| b.top() - self.list.viewport_bounds().top());
            y.map_or(px(f32::INFINITY), |y| from(first, y))
        } else if top.item_ix <= last + 1 {
            from(top.item_ix, -top.offset_in_item)
        } else {
            px(f32::NEG_INFINITY)
        }
    }

    /// Scrolls so `above` of the list shows over row `ix`.
    pub(super) fn show_at(&self, ix: usize, above: Pixels) {
        let Some((first, last)) = self.tracks() else { return };
        let y = ix.saturating_sub(first) as f32 * ROW - f32::from(above);
        if y < 0. {
            // Into the header, which has been drawn: the page opens on it.
            self.list.scroll_to(ListOffset { item_ix: first, offset_in_item: px(0.) });
            return self.list.scroll_by(px(y));
        }
        let row = ((y / ROW) as usize).min(last + 1 - first);
        let offset_in_item = px(y - row as f32 * ROW);
        self.list.scroll_to(ListOffset { item_ix: first + row, offset_in_item });
    }

    pub(super) fn glide_to(&mut self, ix: usize, to: Pixels, end: bool, cx: &mut Context<Self>) {
        let from = match motion::still(cx) {
            true => to,
            false => queue::glide_from(self.above(ix), to, self.list.viewport_bounds().size.height),
        };
        self.glide = Some(Glide { ix, from, to, start: Instant::now(), end });
        cx.notify();
    }

    /// The glide's end, now.
    pub(super) fn end_glide(&mut self) {
        if let Some(g) = self.glide.take() {
            self.show_at(g.ix, g.to);
        }
    }

    /// One frame of the glide, before the list lays out, so this frame draws it.
    pub(super) fn step_glide(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(g) = &self.glide else { return };
        let p = g.start.elapsed().as_secs_f32() / motion::slow(cx).as_secs_f32();
        let done = p >= 1. || g.from == g.to;
        let at = if done { g.to } else { g.from + (g.to - g.from) * motion::moving(cx).sample(p) };
        self.show_at(g.ix, at);
        if !done {
            return window.request_animation_frame();
        }
        if g.end {
            self.list.scroll_to_end();
        }
        self.glide = None;
    }

    /// The wheel or the scrollbar moved the list: a glide, or one still waiting for the rest of the
    /// list, gives way. Runs inside the list's own scroll, so it must not touch the list.
    pub(super) fn scrolled(&mut self, cx: &mut Context<Self>) {
        let waiting = self.then.len();
        self.then.retain(|t| !matches!(t, Then::End));
        if self.glide.take().is_some() || self.then.len() != waiting {
            cx.notify();
        }
    }

    /// The pill: the playing row mid-page.
    fn to_playing(&mut self, cx: &mut Context<Self>) {
        let Some(ix) = self.playing_row(cx) else { return };
        let room = self.list.viewport_bounds().size.height - px(crate::ui::foot(cx) + ROW);
        self.glide_to(ix, (room / 2.).max(px(0.)), false, cx);
    }

    /// Scroll to bottom: the last song, every page of a long playlist fetched first.
    pub(super) fn to_end(&mut self, cx: &mut Context<Self>) {
        if self.once_loaded(Then::End, cx) {
            return;
        }
        let Some((_, last)) = self.tracks() else { return };
        // The suggestions' header shows under the last song; without them it ends the list.
        let shelf = matches!(self.rows.get(last + 1), Some(Row::PicksHead));
        let under = ROW + if shelf { 2. * ROW } else { 0. };
        let room = self.list.viewport_bounds().size.height - px(crate::ui::foot(cx) + under);
        self.glide_to(last, room.max(px(0.)), !shelf, cx);
    }
}

/// The Now playing pill as its own view, drawn by the shell above the hover layer (rule 12).
pub(in crate::ui) struct Pill {
    page: WeakEntity<DetailPage>,
    /// Which way the arrow points, kept while the pill fades out.
    above: bool,
    _sub: Subscription,
}

impl Pill {
    pub(super) fn new(page: &Entity<DetailPage>, cx: &mut Context<Self>) -> Self {
        let _sub = cx.observe(page, |_, _, cx| cx.notify());
        Pill { page: page.downgrade(), above: false, _sub }
    }
}

impl Render for Pill {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(page) = self.page.upgrade() else { return div() };
        let p = page.read(cx);
        // The selection bar takes this place, and a dragged row would land under it.
        let quiet = p.selecting || p.held.is_some() || p.glide.is_some();
        let on = cx.global::<nav::Ui>().panels.read(cx).now_pill && !quiet;
        let (away, docked) = (p.away.filter(|_| on), p.docked());
        self.above = away.unwrap_or(self.above);
        let id = SharedString::from(format!("now-pill-{}", cx.entity_id()));
        let shown = motion::follow(
            id,
            away.is_some(),
            motion::fast(cx),
            motion::enter(cx),
            false,
            window,
            cx,
        );
        if shown <= 0. {
            return div();
        }
        let page = self.page.clone();
        let pill = queue::now_pill("detail-now-pill", self.above, move |cx| {
            let _ = page.update(cx, |p, cx| p.to_playing(cx));
        });
        // On a narrow page the suggestions' dock reaches the middle: the pill sits over it.
        let up = if docked && super::page_width(window, cx) < 640. { 56. } else { 0. };
        div()
            .absolute()
            .left_0()
            .right_0()
            .bottom(px(24. + crate::ui::foot(cx) + up))
            .flex()
            .justify_center()
            .opacity(shown)
            .child(pill)
    }
}
