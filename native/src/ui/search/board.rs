//! All, as a board: panels of different shapes that show everything a search found on about one
//! screen. The top result's photo card beside ten songs, one big video among small ones, albums and
//! artists side by side, playlists by their four covers. Over it, and over every other tab, the
//! searches YouTube completes this one to.

use std::rc::Rc;

use gpui::{div, prelude::*, px, AnyElement, App, Context, Div, ElementId, SharedString, Window};
use gpui_component::skeleton::Skeleton;
use innertube::BrowseItem;

use super::super::nav::fetch;
use super::super::widgets::icon;
use super::super::{cards, hover, skeleton};
use super::browse::{pill, PILL_H};
use super::{Cat, Host as _, Row, SearchPage, CATS};
use crate::i18n::t;
use crate::theme;

/// The gap between panels.
pub(super) const GAP: f32 = 24.;
/// A heading (28 px and its margin) over five song rows: the board's first row, which the top
/// result's card fills.
const ROWS: usize = 5;
const TOP_H: f32 = 40. + 56. * ROWS as f32;
/// The content widths from which the songs stand beside the top result, and the albums beside the
/// artists.
const BESIDE: f32 = 760.;
const PAIR: f32 = 1100.;
/// The narrowest a small video gets.
const VIDEO_W: f32 = 224.;
const VIDEO_GAP: f32 = 16.;

/// How wide the top result's card is on a page `w` wide, and how many columns of songs it leaves
/// room for: none beside it on a narrow page, where they go under it.
fn split(w: f32) -> (f32, usize) {
    if w < BESIDE {
        return (w, 0);
    }
    let card = (0.34 * w).clamp(340., 560.).round();
    (card, if w - card - GAP >= 720. { 2 } else { 1 })
}

/// How `n` videos make a mosaic `w` wide: the columns, the first video taking two of them and two
/// rows, and a small one's width. `None` when there are too few of them to fill it.
fn mosaic(n: usize, w: f32) -> Option<(usize, f32)> {
    let fits = ((w + VIDEO_GAP) / (VIDEO_W + VIDEO_GAP)).floor() as usize;
    let cols = fits.clamp(2, 5).min(2 + n.saturating_sub(1) / 2);
    // Two columns are the big one over a pair, for a page with room for nothing else.
    let ok = n >= 3 && (cols > 2 || fits <= 2);
    ok.then(|| (cols, ((w - VIDEO_GAP * (cols - 1) as f32) / cols as f32).floor()))
}

/// How many of `n` videos the board shows, `w` wide.
fn videos_shown(n: usize, w: f32) -> usize {
    match mosaic(n, w) {
        Some((2, _)) => 3,
        Some((cols, _)) => 1 + 2 * (cols - 2),
        None => n.min(cards::wide_columns(w)),
    }
}

impl SearchPage {
    /// The songs beside the top result, by their place in the songs: the one it already is does not
    /// show again.
    pub(super) fn board_songs_shown(&self) -> Vec<usize> {
        let top = self.top().map(|i| i.id.as_str());
        let songs = self.song_rows.iter().enumerate();
        let songs = songs.filter(|(_, s)| top != Some(s.video_id.as_str())).map(|(i, _)| i);
        songs.take(ROWS * split(self.width).1.max(1)).collect()
    }

    /// The videos on the board, the big one first.
    pub(super) fn board_videos_shown(&self) -> Vec<BrowseItem> {
        let mut items = self.some(Cat::Videos, 7);
        items.truncate(videos_shown(items.len(), self.width));
        items
    }

    pub(super) fn board_rows(&self) -> Vec<Row> {
        let has = |cat| !self.some(cat, 1).is_empty();
        let mut rows = Vec::new();
        if self.top().is_some() || !self.song_rows.is_empty() {
            rows.push(Row::Top);
        }
        if has(Cat::Videos) {
            rows.push(Row::Videos);
        }
        match (has(Cat::Albums), has(Cat::Artists)) {
            (true, true) if self.width >= PAIR => rows.push(Row::Pair),
            (albums, artists) => {
                rows.extend(albums.then_some(Row::Shelf(Cat::Albums)));
                rows.extend(artists.then_some(Row::Shelf(Cat::Artists)));
            }
        }
        rows.extend(has(Cat::Playlists).then_some(Row::Shelf(Cat::Playlists)));
        rows
    }

    /// The top result and the songs, beside each other where there is room.
    pub(super) fn board_top(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let (w, cols) = split(self.width);
        let top = self.top().cloned();
        let songs = self.board_songs_shown();
        let (w, h) = if cols > 0 { (w, TOP_H) } else { (w, 260.) };
        let card = top.map(|i| self.top_card(&i, w, h, window, cx));
        div()
            .flex()
            .when(cols == 0, |d| d.flex_col())
            .gap(px(GAP))
            .children(card)
            .when(!songs.is_empty(), |d| {
                d.child(div().flex_1().min_w_0().child(self.board_songs(&songs, cx)))
            })
    }

    /// The songs, down one column and then the next, under their heading and See all.
    fn board_songs(&self, songs: &[usize], cx: &mut Context<Self>) -> Div {
        let more = self.see_all(Cat::Songs, cx);
        let columns = songs.chunks(ROWS).map(|songs| {
            let near = |i: usize| (i.checked_sub(1).map(|i| songs[i]), songs.get(i + 1).copied());
            let rows = songs.iter().enumerate();
            div()
                .flex_1()
                .min_w_0()
                .children(rows.map(|(i, &s)| self.song("songs", s, near(i), false, cx)))
        });
        div()
            .child(cards::heading(t("common.songs"), None, Some(&more), cx))
            // The rows' covers line up with the heading: a row pads its own by 8 px.
            .child(div().mx(px(-8.)).flex().gap_4().children(columns.collect::<Vec<_>>()))
    }

    /// One big video with small ones beside it, or a plain row of them when there are too few.
    pub(super) fn board_videos(&self, cx: &mut Context<Self>) -> Div {
        let more = self.see_all(Cat::Videos, cx);
        let items = self.board_videos_shown();
        let head = cards::heading(t("common.videos"), None, Some(&more), cx);
        let Some((cols, w)) = mosaic(items.len(), self.width) else {
            let cols = cards::wide_columns(self.width);
            return div().child(head).child(self.video_row("search-video", &items, 0, cols, cx));
        };
        let h = (w * 9. / 16.).round();
        let tile = |i: usize, w: f32, h: f32| {
            let id: ElementId = ("search-video", i).into();
            let card = cards::video_tile(&items[i], w, h, id, cx);
            self.pickable(&items[i], card, (w, h, theme::radius_xl()), cx)
        };
        let row = || div().flex().gap(px(VIDEO_GAP));
        let big = tile(0, 2. * w + VIDEO_GAP, 2. * h + VIDEO_GAP);
        let side = cols - 2;
        let small = if side == 0 {
            vec![row().children((1..3).map(|i| tile(i, w, h)))]
        } else {
            (0..2)
                .map(|r| row().children((0..side).map(|c| tile(1 + r * side + c, w, h))))
                .collect()
        };
        let small = div().flex().flex_col().gap(px(VIDEO_GAP)).children(small);
        div().child(head).child(row().when(side == 0, |d| d.flex_col()).child(big).child(small))
    }

    /// One row of `cat` across `w`, under its heading and See all. The unfiltered search finds a few
    /// of each: a row they do not fill asks for the category's own.
    pub(super) fn board_shelf(
        &mut self,
        cat: Cat,
        w: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let cols = match cat {
            Cat::Playlists => cards::banner_columns(w),
            _ => cards::columns(w),
        };
        let items = self.some(cat, cols);
        if items.len() < cols && !self.feeds[cat as usize].asked {
            self.load_on(cat, cx);
        }
        let title = t(CATS.iter().find(|(c, _)| *c == cat).map_or("", |(_, k)| k));
        let more = self.see_all(cat, cx);
        let head = cards::heading(title, None, Some(&more), cx);
        let row = match cat {
            Cat::Playlists => cards::banner_row("search-list", &items, 0, cols, w, window, cx),
            Cat::Artists => cards::poster_row("search-artist", &items, 0, cols, w, cx),
            _ => cards::grid_row("search-album", &items, 0, cols, w, cx),
        };
        div().child(head).child(row)
    }

    /// Row `r` of `items`' cards, `cols` across the page, each one to tick.
    fn video_row(
        &self,
        key: &str,
        items: &[BrowseItem],
        r: usize,
        cols: usize,
        cx: &Context<Self>,
    ) -> Div {
        cards::video_row(key, items, r, cols, self.width, cx, |item, card, w, h| {
            self.pickable(item, card, (w, h, theme::radius_lg()), cx)
        })
    }

    /// Row `r` of the grid on a category's own tab.
    pub(super) fn grid_row(&self, r: usize, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let (items, w, cols) = (self.grid(), self.width, self.grid_columns(self.width));
        match self.cat {
            Cat::Videos => self.video_row("search-card", items, r, cols, cx),
            Cat::Artists => cards::poster_row("search-card", items, r, cols, w, cx),
            Cat::Playlists => cards::banner_row("search-card", items, r, cols, w, window, cx),
            _ => cards::grid_row("search-card", items, r, cols, w, cx),
        }
    }

    /// The board while the search is out.
    pub(super) fn board_skeleton(&self) -> Div {
        let (w, cols) = split(self.width);
        let line = || Skeleton::new().h_6().w(px(120.)).rounded(theme::radius_md());
        let songs = div().flex_1().min_w_0().child(line().mb_4()).child(
            div().flex().gap_4().children((0..cols.max(1)).map(|_| {
                div().flex_1().min_w_0().children((0..ROWS).map(|_| skeleton::row(true)))
            })),
        );
        let h = if cols > 0 { TOP_H } else { 260. };
        let card = Skeleton::new().w(px(w)).h(px(h)).flex_none().rounded(theme::radius_2xl());
        let (n, small) = mosaic(7, self.width).unwrap_or((2, self.width / 2.));
        let vh = (small * 9. / 16.).round();
        let video = |w: f32, h: f32| {
            Skeleton::new().w(px(w)).h(px(h)).flex_none().rounded(theme::radius_xl())
        };
        div()
            .child(
                div()
                    .flex()
                    .when(cols == 0, |d| d.flex_col())
                    .gap(px(GAP))
                    .child(card)
                    .child(songs),
            )
            .child(line().mt_10().mb_4())
            .child(
                div()
                    .flex()
                    .gap(px(VIDEO_GAP))
                    .child(video(2. * small + VIDEO_GAP, 2. * vh + VIDEO_GAP))
                    .children((2..n).map(|_| {
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(VIDEO_GAP))
                            .children((0..2).map(|_| video(small, vh)))
                    })),
            )
    }

    /// Asks what `query` completes to, unless the suggestions under the field already said.
    pub(super) fn load_related(
        &mut self,
        query: &str,
        known: Option<Vec<String>>,
        cx: &mut Context<Self>,
    ) {
        let own = query.to_lowercase();
        let others = move |all: Vec<String>| -> Vec<String> {
            all.into_iter().filter(|q| q.to_lowercase() != own).collect()
        };
        self.related = known.map(&others);
        if self.related.is_some() {
            return;
        }
        let (st, run, query) = (self.state.clone(), self.run, query.to_owned());
        let job = async move {
            let client = st.clients.get(innertube::METADATA_CLIENT)?;
            st.it.search_suggestions(client, &query).await.ok()
        };
        fetch(cx, job, move |this, got, cx| {
            if this.run == run {
                let found = got.unwrap_or_default().queries;
                this.related = Some(others(found.into_iter().map(|q| q.text).collect()));
                this.layout();
                cx.notify();
            }
        });
    }

    /// Other searches to go on with, one line of them: what does not fit is left out whole.
    pub(super) fn related_row(&self, cx: &mut Context<Self>) -> Div {
        let line = div().flex().flex_wrap().gap_2().h(px(PILL_H)).overflow_hidden();
        let line = match &self.related {
            None => line.children(
                [140., 190., 160., 210.]
                    .map(|w| Skeleton::new().w(px(w)).h(px(PILL_H)).rounded_full()),
            ),
            Some(all) => {
                let typed = self.latest.clone();
                line.children(all.iter().enumerate().map(|(i, q)| related_pill(i, q, &typed, cx)))
            }
        };
        div().pb_5().child(line)
    }
}

/// A related search: the words it shares with the one made, muted, before what it adds.
fn related_pill(i: usize, query: &str, typed: &str, cx: &mut Context<SearchPage>) -> AnyElement {
    let (shared, adds) = added(query, typed);
    let (shared, adds) = (SharedString::from(shared), SharedString::from(adds));
    let id: ElementId = ("search-related", i).into();
    let face = Rc::new(move |t: f32, over: bool, cx: &App| {
        let muted = gpui_component::ActiveTheme::theme(cx).muted_foreground;
        let mark = icon("Search01Icon").size(px(13.)).flex_none().text_color(muted);
        pill(t, over, cx).pl_3().pr(px(14.)).child(mark).child(
            // One run each: the space between them is the first one's own.
            div()
                .flex()
                .whitespace_nowrap()
                .child(div().text_color(muted).child(shared.clone()))
                .child(adds.clone()),
        )
    });
    let copy = face.clone();
    let draw: hover::Draw = Rc::new(move |look, _, cx| copy(look.t, true, cx).into_any_element());
    let query = query.to_owned();
    let el = face(0., false, cx).id(id.clone()).cursor_pointer().on_click(
        cx.listener(move |this, _, window, cx| this.take_query(query.clone(), window, cx)),
    );
    hover::report(el, id, draw).into_any_element()
}

/// `query` cut after the words of `typed` it starts with, or not at all when it starts otherwise.
fn added(query: &str, typed: &str) -> (String, String) {
    let n = typed.trim().chars().count();
    let at = query.char_indices().nth(n).map_or(query.len(), |(i, _)| i);
    let (head, rest) = query.split_at(at);
    if head.to_lowercase() == typed.trim().to_lowercase() && rest.starts_with(' ') {
        // A no-break space: a trailing plain one has no width of its own at a run's end.
        (format!("{head}\u{a0}"), rest.trim_start().to_owned())
    } else {
        (String::new(), query.to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_board_fills_its_width_and_folds_on_a_narrow_page() {
        assert_eq!((split(592.).1, split(994.).1, split(1630.).1), (0, 1, 2));
        for w in [592., 760., 994., 1300., 1630., 2300.] {
            let (cols, small) = mosaic(7, w).unwrap();
            let row = small * cols as f32 + VIDEO_GAP * (cols - 1) as f32;
            assert!(row <= w && row > w - cols as f32, "{w}: {cols} of {small}");
            assert!(cols == 2 || 1 + 2 * (cols - 2) <= 7, "{w}: {cols}");
        }
        // What is picked from is what is drawn: a mosaic leaves out what does not fill it.
        let shown = |n, w| videos_shown(n, w);
        assert_eq!((shown(7, 1630.), shown(6, 1630.), shown(7, 592.)), (7, 5, 3));
        assert_eq!((shown(2, 1630.), shown(1, 592.)), (2, 1));
        // Four videos fill the big one's side with two, on any page; two are a plain row.
        assert_eq!(mosaic(4, 1630.).map(|m| m.0), Some(3));
        assert_eq!((mosaic(2, 1630.), mosaic(2, 592.)), (None, None));
    }

    #[test]
    fn a_related_search_marks_what_it_adds() {
        let cut = |q, typed| added(q, typed);
        let two = |a: &str, b: &str| (a.to_owned(), b.to_owned());
        assert_eq!(cut("J Cole live", "j cole"), two("J Cole\u{a0}", "live"));
        assert_eq!(cut("jcoleworld", "jcole"), two("", "jcoleworld"));
        assert_eq!(cut("kendrick", "j cole"), two("", "kendrick"));
        assert_eq!(cut("é", "élan vital"), two("", "é"));
    }
}
