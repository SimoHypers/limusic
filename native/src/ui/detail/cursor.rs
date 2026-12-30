//! A playlist's songs with the keyboard (D210): what `rows.rs` needs to know of this page. Albums
//! and artists come after it.

use std::collections::BTreeSet;

use gpui::{point, px, AnyElement, Context, DismissEvent, Pixels, Window};
use gpui_component::menu::PopupMenu;

use super::{nav, reorder, tracks, DetailPage, Page, Row, SongItem, ROW};
use crate::ui::rows::{self, Key};

/// What tells one song of a list from another: its video and its place in the playlist.
pub(super) type Id = (String, Option<String>);

impl DetailPage {
    /// The song `n` places down the ones shown, and its place in the page's songs.
    fn nth(&self, first: usize, n: usize) -> Option<(usize, &SongItem)> {
        match self.rows.get(first + n) {
            Some(Row::Track(i)) => self.songs().get(*i).map(|s| (*i, s)),
            _ => None,
        }
    }

    fn id_of(&self, first: usize, n: usize) -> Option<Id> {
        self.nth(first, n).map(|(_, s)| (s.video_id.clone(), s.set_video_id.clone()))
    }

    /// The cursor's place among the songs shown.
    fn cursor_at(&mut self) -> Option<usize> {
        let (first, last) = self.tracks()?;
        // Out of the page, so that it can ask the page about its songs.
        let mut cursor = self.cursor.take()?;
        let at = cursor.place(last + 1 - first, |n| self.id_of(first, n));
        self.cursor = Some(cursor);
        at
    }

    /// Where a whole row shows: the highest and the lowest its top can be, under the column header's
    /// pinned copy and over the player bar.
    fn in_view(&self, cx: &Context<Self>) -> (Pixels, Pixels) {
        let high = self.list.viewport_bounds().size.height;
        (px(reorder::PINNED), high - px(crate::ui::foot(cx) + ROW))
    }

    /// Focus the songs, if this page has the keyboard's rows and any song shows.
    pub(in crate::ui) fn focus_rows(&self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(cursor) = self.cursor.as_ref().filter(|_| self.tracks().is_some()) else {
            return false;
        };
        cursor.focus.focus(window, cx);
        true
    }

    /// The songs have the focus.
    pub(in crate::ui) fn rows_focused(&self, window: &Window) -> bool {
        self.cursor.as_ref().is_some_and(|c| c.focus.is_focused(window))
    }

    /// Before the list lays out: which row wears the ring, and the tab stop to draw beside the list.
    /// With the focus elsewhere this reads nothing that could redraw the page.
    pub(super) fn watch_cursor(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        self.ring = None;
        let (first, last) = self.tracks()?;
        let (on, came) = self.cursor.as_mut()?.watch(window);
        // Tab can walk the page while the player view covers it: the arrows are the volume's there.
        self.covered = on && cx.global::<nav::Ui>().panels.read(cx).player;
        if came && !self.covered {
            self.land(first, last, cx);
        }
        if on && !self.covered && window.last_input_was_keyboard() {
            self.ring = self.cursor_at().map(|n| first + n);
        }
        let live = !self.covered;
        Some(self.cursor.as_ref()?.stop(live, Self::row_key, window, cx))
    }

    /// The keyboard came: to the row it left if that still shows, else the first one in view.
    fn land(&mut self, first: usize, last: usize, cx: &mut Context<Self>) {
        let (top, bottom) = self.in_view(cx);
        let y = self.above(first);
        let left = self.cursor_at().filter(|n| {
            let y = y + px(*n as f32 * ROW);
            rows::reveal(y, top, bottom).is_none()
        });
        let n = left.unwrap_or_else(|| rows::first_shown(y, top, ROW, last + 1 - first));
        self.point_at(first, n);
        self.show_row(first + n, cx);
    }

    fn point_at(&mut self, first: usize, n: usize) {
        let id = self.id_of(first, n);
        if let Some(c) = &mut self.cursor {
            c.set(n, id);
        }
    }

    /// The songs at `moving` are about to be moved by a row's menu: if the cursor is on one, it stays
    /// where it is.
    pub(super) fn cursor_stays(&mut self, moving: &BTreeSet<usize>) {
        let (Some((first, _)), Some(at)) = (self.tracks(), self.cursor_at()) else { return };
        let on_one = self.nth(first, at).is_some_and(|(i, _)| moving.contains(&i));
        if let Some(c) = self.cursor.as_mut().filter(|_| on_one) {
            c.stay();
        }
    }

    /// Scrolls as little as shows all of row `ix`, at once: a held arrow must not outrun it.
    fn show_row(&mut self, ix: usize, cx: &mut Context<Self>) {
        let (top, bottom) = self.in_view(cx);
        // Where it is headed, not where a glide has got to.
        self.end_glide();
        if let Some(to) = rows::reveal(self.above(ix), top, bottom) {
            self.show_at(ix, to);
        }
    }

    fn row_key(&mut self, key: Key, window: &mut Window, cx: &mut Context<Self>) {
        if key == Key::Leave {
            self.leaving = true;
            return;
        }
        let (Some((first, last)), Some(at)) = (self.tracks(), self.cursor_at()) else { return };
        let len = last + 1 - first;
        let (top, bottom) = self.in_view(cx);
        let page = (f32::from(bottom - top) / ROW) as usize;
        let n = rows::step(at, key, len, page);
        self.point_at(first, n);
        let ix = first + n;
        match key {
            Key::Line(_) => self.show_row(ix, cx),
            Key::Page(_) => {
                self.end_glide();
                if let Some(to) = rows::reveal(self.above(ix), top, bottom) {
                    self.glide_to(ix, to, false, cx);
                }
            }
            // As low as it goes: over the first song the page's header shows, as Home always did.
            Key::First | Key::Last => self.glide_to(ix, bottom.max(top), false, cx),
            Key::Press => {
                self.show_row(ix, cx);
                if let Some((i, _)) = self.nth(first, n) {
                    self.click_row(i, self.selecting.then_some(false), cx);
                }
            }
            Key::Menu => {
                self.show_row(ix, cx);
                self.open_row_menu(first, n, window, cx);
            }
            Key::Leave => {}
        }
        // Only a wheel or the scrollbar tells the list's own handler that its end is near.
        if n + 20 >= len {
            self.load_more(cx);
        }
        cx.notify();
    }

    /// The row's own menu, under its ⋯.
    fn open_row_menu(
        &mut self,
        first: usize,
        n: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((i, song)) = self.nth(first, n) else { return };
        let song = song.clone();
        let Some(focus) = self.cursor.as_ref().map(|c| c.focus.clone()) else { return };
        let from = self.row_from(i, cx);
        let view = self.list.viewport_bounds();
        // The list's padding and the row's.
        let at = point(view.right() - px(24.), view.top() + self.above(first + n) + px(ROW - 8.));
        let page = cx.entity();
        // Once this page is done with the key: the menu asks it what is ticked.
        window.defer(cx, move |window, cx| {
            let menu = PopupMenu::build(window, cx, |menu, window, cx| {
                tracks::track_menu(menu.action_context(focus), &song, from, window, cx)
            });
            page.update(cx, |this, cx| {
                let closed = cx.subscribe(&menu, |this, _, _: &DismissEvent, cx| {
                    if let Some(c) = &mut this.cursor {
                        c.closed();
                    }
                    cx.notify();
                });
                if let Some(c) = &mut this.cursor {
                    c.open(menu, at, closed, window, cx);
                }
                cx.notify();
            });
        });
    }

    /// Only a playlist's page has it so far.
    pub(super) fn has_cursor(page: &Page) -> bool {
        matches!(page, Page::Playlist(_))
    }
}
