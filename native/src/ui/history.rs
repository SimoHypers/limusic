//! History (`routes/history/+page.svelte`): YouTube Music's play history (`FEmusic_history`) in
//! its own day buckets, each under a heading that stays pinned while its rows scroll by. Play all
//! runs the whole history, never only what the filter shows.

use std::ops::Range;
use std::sync::Arc;

use gpui::{
    div, list, prelude::*, px, AnyElement, App, Context, Div, Entity, FontWeight, ListAlignment,
    ListState, ScrollEvent, SharedString, Subscription, Window,
};
use gpui_component::button::ButtonVariants as _;
use gpui_component::input::{InputEvent, InputState};
use gpui_component::{ActiveTheme as _, Disableable as _, Icon};
use innertube::SongItem;
use limusic_core::state::AppState;

use super::detail::{play_source, Source};
use super::library::{changed, filter_input, filter_tracks, query, wash_canvas, BandWash};
use super::nav::{self, fetch};
use super::skeleton;
use super::tracks::{self, Hi, RowOpts};
use super::widgets::{button, cover, cover_src, error_state, icon};
use crate::i18n::{t, tf};
use crate::theme;

/// A day heading's height, pinned or in the list (`py-2` around `text-lg`).
const DAY_H: f32 = 44.;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Row {
    /// The covers, the title, the play buttons and the filter.
    Band,
    /// The heading of the n-th day.
    Day(usize),
    /// A song, by its place in the whole history.
    Song(usize),
    /// The skeleton, an error, or a note.
    Foot,
}

pub struct HistoryPage {
    state: Arc<AppState>,
    filter: Entity<InputState>,
    /// Every song, newest first, and each day's title and run of it.
    flat: Vec<SongItem>,
    days: Vec<(String, Range<usize>)>,
    /// How many of each day's songs the filter lets through, and in all.
    counts: Vec<usize>,
    matched: usize,
    loaded: bool,
    loading: bool,
    error: Option<String>,
    rows: Vec<Row>,
    pub(super) list: ListState,
    now: Option<String>,
    wash: BandWash,
    _subs: Vec<Subscription>,
}

impl HistoryPage {
    pub(super) fn new(state: Arc<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let playback = cx.global::<nav::Ui>().playback.clone();
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder(t("history.search")));
        let subs = vec![
            cx.observe(&playback, |this, pb, cx| {
                let now = pb.read(cx).now.as_ref().map(|s| s.video_id.clone());
                if now != this.now {
                    this.now = now;
                    cx.notify();
                }
            }),
            cx.subscribe(&filter, |this, _, ev: &InputEvent, cx| {
                if let InputEvent::Change = ev {
                    this.layout(false, cx);
                    cx.notify();
                }
            }),
        ];
        let now = playback.read(cx).now.as_ref().map(|s| s.video_id.clone());
        let mut me = HistoryPage {
            state,
            filter,
            flat: Vec::new(),
            days: Vec::new(),
            counts: Vec::new(),
            matched: 0,
            loaded: false,
            loading: false,
            error: None,
            rows: Vec::new(),
            list: ListState::new(0, ListAlignment::Top, px(800.)),
            now,
            wash: BandWash::default(),
            _subs: subs,
        };
        me.layout(true, cx);
        me
    }

    /// Asked again on every visit: the history grows with every song played. What was there stays
    /// on screen until the answer comes.
    // shortcut: after an account switch the last account's history shows until the new one lands;
    // clear it on `auth-changed` if that flash is ever noticed.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.loading {
            return;
        }
        let st = self.state.clone();
        if !st.it.is_logged_in() {
            self.set(Vec::new(), cx);
            return;
        }
        self.loading = true;
        self.error = None;
        self.layout(false, cx);
        let job = async move {
            let client = limusic_core::pages::metadata_client(&st)?;
            st.it.history(client).await.map_err(|e| e.to_string())
        };
        fetch(cx, job, |this, got, cx| {
            this.loading = false;
            match got {
                Ok(groups) => this.set(groups, cx),
                Err(e) => {
                    this.error = Some(e);
                    this.layout(false, cx);
                }
            }
            cx.notify();
        });
        cx.notify();
    }

    fn set(&mut self, groups: Vec<innertube::HistoryGroup>, cx: &App) {
        self.flat.clear();
        self.days.clear();
        for g in groups {
            let at = self.flat.len();
            self.flat.extend(g.items);
            self.days.push((g.title, at..self.flat.len()));
        }
        // The first answer replaces the lone skeleton row: a splice would keep that row in view,
        // which is now the last one, and open the page at the bottom.
        let first = !self.loaded;
        self.loaded = true;
        self.error = None;
        self.layout(first, cx);
    }

    /// A day heading and its songs for each day the filter leaves any in. A reset scrolls back to
    /// the top; otherwise only the run that changed is measured again.
    fn layout(&mut self, reset: bool, cx: &App) {
        let q = query(&self.filter, cx);
        let mut rows = Vec::new();
        if self.loaded {
            rows.push(Row::Band);
        }
        self.counts = vec![0; self.days.len()];
        for (d, (_, run)) in self.days.iter().enumerate() {
            let hits = filter_tracks(&self.flat[run.clone()], &q);
            if hits.is_empty() {
                continue;
            }
            self.counts[d] = hits.len();
            rows.push(Row::Day(d));
            rows.extend(hits.into_iter().map(|i| Row::Song(run.start + i)));
        }
        self.matched = self.counts.iter().sum();
        rows.push(Row::Foot);
        if reset {
            self.list.reset(rows.len());
        } else {
            let (old, n) = changed(&self.rows, &rows);
            if !old.is_empty() || n > 0 {
                self.list.splice(old, n);
            }
        }
        self.rows = rows;
    }

    /// The whole history in order: a filter finds a song, it does not decide what plays after it.
    /// No source id, so "what you listened to" never lands in the recents.
    fn source(&self) -> Source {
        (self.flat.clone(), None, t("history.title"), None)
    }

    fn row(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        match self.rows.get(ix).copied().unwrap_or(Row::Foot) {
            Row::Band => self.band(window, cx),
            Row::Day(d) => div().w_full().px_6().child(self.day(d, cx)).into_any_element(),
            Row::Song(k) => self.song(k, cx),
            Row::Foot => self.foot(cx),
        }
    }

    /// The face of the page (`LibrarySongs.svelte`'s band): the last sleeves played, what it is,
    /// the play buttons and the filter, over the first cover's wash.
    fn band(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let wash = self.wash.get(&self.flat, window, cx).map(wash_canvas);
        let theme = cx.theme();
        let (muted, border) = (theme.muted_foreground, theme.border);
        let line = if query(&self.filter, cx).is_empty() {
            t("history.subtitle")
        } else {
            tf("history.matching", &[("count", &self.matched.to_string())])
        };
        let none = self.flat.is_empty();
        // Shuffle all leads (primary), Play all follows.
        let pill = |id: &'static str, icon_name: &'static str, label: String, shuffle: bool| {
            button(id)
                .map(|b| if shuffle { b.primary() } else { b.outline() })
                .icon(Icon::new(Hi(icon_name)))
                .label(label)
                .h(px(36.))
                .px_3()
                .disabled(none)
                .when(none, |b| b.cursor_default())
                .on_click(cx.listener(move |this, _, _, cx| {
                    play_source(this.source(), (!shuffle).then_some(0), shuffle, None, cx)
                }))
        };
        div()
            .w_full()
            .px_6()
            .pt_6()
            .pb_6()
            .child(
                div()
                    .relative()
                    .rounded(theme::radius_2xl())
                    .border_1()
                    .border_color(border)
                    .children(wash)
                    .child(
                        div()
                            .p_4()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_4()
                            .child(sleeves(&self.flat, cx))
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .font_family(theme::heading())
                                            .text_2xl()
                                            .font_weight(FontWeight::BOLD)
                                            .child(t("history.title")),
                                    )
                                    .child(div().mt_0p5().text_sm().text_color(muted).child(line))
                                    .child(
                                        div()
                                            .mt_3()
                                            .flex()
                                            .flex_wrap()
                                            .items_center()
                                            .gap_2()
                                            .child(pill(
                                                "history-shuffle",
                                                "ShuffleIcon",
                                                t("common.shuffle_all"),
                                                true,
                                            ))
                                            .child(pill(
                                                "history-play",
                                                "PlayIcon",
                                                t("common.play_all"),
                                                false,
                                            )),
                                    ),
                            )
                            .when(!none, |d| d.child(filter_input(&self.filter, cx))),
                    ),
            )
            .into_any_element()
    }

    /// A day's heading: its name, a rule, and how many of its songs show.
    fn day(&self, d: usize, cx: &App) -> Div {
        let theme = cx.theme();
        let title = self.days.get(d).map(|(t, _)| t.clone()).unwrap_or_default();
        let count = self.counts.get(d).copied().unwrap_or(0);
        div()
            .h(px(DAY_H))
            .flex()
            .items_center()
            .gap_3()
            .child(
                div()
                    .font_family(theme::heading())
                    .text_lg()
                    .font_weight(FontWeight::BOLD)
                    .child(title),
            )
            .child(div().h(px(1.)).flex_1().bg(theme.border))
            .child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(tf("history.songs_count", &[("count", &count.to_string())])),
            )
    }

    fn song(&self, k: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(song) = self.flat.get(k) else { return div().into_any_element() };
        let this = cx.entity().downgrade();
        div()
            .w_full()
            .px_6()
            .child(tracks::track_row(
                SharedString::from(format!("history-song-{k}")),
                song,
                RowOpts {
                    active: self.now.as_deref() == Some(song.video_id.as_str()),
                    ..Default::default()
                },
                tracks::From::List,
                cx,
                move |_, cx| {
                    if let Some(this) = this.upgrade() {
                        let src = this.read(cx).source();
                        play_source(src, Some(k), false, None, cx);
                    }
                },
            ))
            .into_any_element()
    }

    fn foot(&self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        // Every row root is `w_full` (D20), or a skeleton with no width of its own shrinks to nothing.
        let foot = div().w_full().px_6().pb_6().flex().flex_col();
        let body = if let (Some(e), false) = (&self.error, self.loaded) {
            let this = cx.entity().downgrade();
            error_state("history-retry", e, cx, move |_, cx| {
                let _ = this.update(cx, |this, cx| this.refresh(cx));
            })
            .into_any_element()
        } else if !self.loaded {
            div()
                .pt_6()
                .child(skeleton::band())
                .children((0..8).map(|_| skeleton::row(true)))
                .into_any_element()
        } else if self.matched == 0 {
            let key = if !self.flat.is_empty() {
                "common.no_matches"
            } else if self.state.it.is_logged_in() {
                "history.empty"
            } else {
                "history.signed_out"
            };
            div().text_sm().text_color(muted).child(t(key)).into_any_element()
        } else {
            div().into_any_element()
        };
        foot.child(body).into_any_element()
    }
}

/// The last few different sleeves played, overlapping, the newest on top (history has no artwork
/// of its own); the history icon on a tinted square before there are any.
fn sleeves(songs: &[SongItem], cx: &App) -> AnyElement {
    let (side, step, r) = (80., 60., theme::radius_xl());
    let mut seen: Vec<&str> = Vec::new();
    let mut faces: Vec<&SongItem> = Vec::new();
    for s in songs.iter().take(40) {
        let Some(thumb) = s.thumbnail.as_deref() else { continue };
        if !seen.contains(&thumb) && cover_src(s, 400).is_some() {
            seen.push(thumb);
            faces.push(s);
            if faces.len() == 5 {
                break;
            }
        }
    }
    let theme = cx.theme();
    if faces.is_empty() {
        return div()
            .size(px(side))
            .flex_none()
            .rounded(r)
            .bg(theme.primary.opacity(0.1))
            .flex()
            .items_center()
            .justify_center()
            .child(icon("HistoryIcon").size_8().text_color(theme.primary))
            .into_any_element();
    }
    // `ring-2 ring-background`: a 2px frame in the page's colour around each, so the stack reads.
    let ring = 2.;
    let width = side + step * (faces.len() - 1) as f32 + 2. * ring;
    let bg = theme.background;
    div()
        .relative()
        .flex_none()
        .w(px(width))
        .h(px(side + 2. * ring))
        // Painted last to first, so the newest lands on top.
        .children(faces.iter().enumerate().rev().map(|(i, s)| {
            div()
                .absolute()
                .top_0()
                .left(px(step * i as f32))
                .p(px(ring))
                .rounded(r + px(ring))
                .bg(bg)
                .shadow_lg()
                .child(cover(s, side, r, 400, cx))
        }))
        .into_any_element()
}

/// The day the row at `ix` belongs to, once the band has scrolled away.
fn day_at(rows: &[Row], ix: usize) -> Option<usize> {
    rows.get(..=ix)?.iter().rev().find_map(|r| match r {
        Row::Day(d) => Some(Some(*d)),
        Row::Band => Some(None),
        _ => None,
    })?
}

impl Render for HistoryPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Hover copies follow their rows as the list scrolls (D85).
        super::hover::follow_list(&self.list);
        // The list redraws this view as it scrolls, so the pinned heading follows the top row.
        let top = self.list.logical_scroll_top();
        let pinned = day_at(&self.rows, top.item_ix).filter(|_| top.item_ix > 0);
        // Pinned, the rows are clipped below the heading, so neither they nor their hover copies
        // show through it; the list itself never moves.
        let h = px(if pinned.is_some() { DAY_H } else { 0. });
        let bg = cx.theme().background;
        div()
            .relative()
            .size_full()
            .child(
                div().absolute().top(h).bottom_0().left_0().right_0().overflow_hidden().child(
                    list(
                        self.list.clone(),
                        cx.processor(|this, ix, window, cx| this.row(ix, window, cx)),
                    )
                    .absolute()
                    .top(-h)
                    .bottom_0()
                    // Room under the last row for the player bar's card, which floats over the
                    // page (D72).
                    .pb(px(super::bar_h()))
                    .left_0()
                    .right_0(),
                ),
            )
            .children(pinned.map(|d| {
                div()
                    .id("history-pinned-day")
                    .absolute()
                    .top_0()
                    .left_0()
                    .right_0()
                    .px_6()
                    .bg(bg)
                    .child(self.day(d, cx))
                    // The list is clipped under it: a wheel over the heading scrolls it anyway.
                    .on_scroll(cx.listener(|this, ev: &ScrollEvent, _, cx| {
                        this.list.scroll_by(-ev.delta.pixel_delta(px(20.)).y);
                        cx.notify();
                    }))
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pinned_day_is_the_one_above_the_top_row() {
        let rows = [Row::Band, Row::Day(0), Row::Song(0), Row::Day(1), Row::Song(1), Row::Foot];
        assert_eq!(day_at(&rows, 0), None);
        assert_eq!(day_at(&rows, 2), Some(0));
        assert_eq!(day_at(&rows, 4), Some(1));
        assert_eq!(day_at(&rows, 5), Some(1));
        assert_eq!(day_at(&rows, 9), None);
    }
}
