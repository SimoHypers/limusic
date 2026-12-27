//! A browse grid (`routes/list/+page.svelte`), the page every See all opens: a title over the
//! cards a browse id answers with, such as one Moods & Genres tile's playlists or an artist's
//! albums.
//!
//! Past the web's page: it says how many there are; a grid of songs plays or shuffles from its
//! header; a filter, a sort (a discography by year, newest or oldest first) and the grid or list
//! view sit over the cards; a grid opened again shows at once from what was read last time while
//! it is read again, and a failed refresh keeps it; the cards arrive over the skeleton.

use std::cell::RefCell;
use std::sync::Arc;
use std::time::Instant;

use gpui::{
    div, list, prelude::*, px, Anchor, AnyElement, App, ClickEvent, Context, Entity, FontWeight,
    ListAlignment, ListState, SharedString, Subscription, Window,
};
use gpui_component::button::ButtonVariants as _;
use gpui_component::input::{InputEvent, InputState};
use gpui_component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_component::{ActiveTheme as _, Icon};
use innertube::BrowseItem;
use limusic_core::state::AppState;

use super::artists::year;
use super::detail::play_source;
use super::home::{ARRIVE, RISE, STAGGER};
use super::library::{filter_input, query};
use super::nav::{fetch, Page};
use super::tracks::Hi;
use super::widgets::{button, error_state, ghost, icon_button};
use super::{cards, motion, skeleton};
use crate::i18n::{t, tf};
use crate::theme;

/// Grid or list, for every See all page: its own switch, not Library's.
const VIEW_KEY: &str = "native_see_all_view";
/// The order chosen last, for every See all page.
const SORT_KEY: &str = "native_see_all_sort";
/// Grids kept for opening again at once (Back, F5, the same See all twice).
const KEPT: usize = 8;

thread_local! {
    /// The grids read last, newest at the end, by browse id and params.
    static CACHE: RefCell<Vec<(Key, Vec<BrowseItem>)>> = const { RefCell::new(Vec::new()) };
}

type Key = (String, Option<String>);

fn cached(key: &Key) -> Option<Vec<BrowseItem>> {
    CACHE.with_borrow(|c| c.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone()))
}

fn keep(key: Key, items: Vec<BrowseItem>) {
    CACHE.with_borrow_mut(|c| {
        c.retain(|(k, _)| *k != key);
        c.push((key, items));
        if c.len() > KEPT {
            c.remove(0);
        }
    });
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Sort {
    /// As YouTube sends it.
    Given,
    Title,
    Newest,
    Oldest,
}

impl Sort {
    const ALL: [Sort; 4] = [Sort::Given, Sort::Title, Sort::Newest, Sort::Oldest];

    fn key(self) -> &'static str {
        match self {
            Sort::Given => "given",
            Sort::Title => "title",
            Sort::Newest => "newest",
            Sort::Oldest => "oldest",
        }
    }

    fn label(self) -> String {
        t(match self {
            Sort::Given => "sort.default",
            Sort::Title => "sidebar.sort_az",
            Sort::Newest => "sort.newest",
            Sort::Oldest => "sort.oldest",
        })
    }

    fn by_year(self) -> bool {
        matches!(self, Sort::Newest | Sort::Oldest)
    }
}

/// Whether a year sort means anything here: most cards name one (a discography, not a mood).
fn has_years(items: &[BrowseItem]) -> bool {
    items.len() > 1 && items.iter().filter(|i| year(i).is_some()).count() * 2 >= items.len()
}

/// `items` in `sort`'s order, keeping only what `q` (lowercase) finds in a title or line.
fn arrange(items: &[BrowseItem], sort: Sort, q: &str) -> Vec<BrowseItem> {
    let mut out: Vec<BrowseItem> = items
        .iter()
        .filter(|i| {
            q.is_empty()
                || i.title.to_lowercase().contains(q)
                || i.subtitle.as_deref().is_some_and(|s| s.to_lowercase().contains(q))
        })
        .cloned()
        .collect();
    match sort {
        Sort::Given => {}
        Sort::Title => out.sort_by_cached_key(|i| i.title.to_lowercase()),
        // Stable: cards of one year keep YouTube's order; cards with no year go last.
        Sort::Newest => out.sort_by_key(|i| std::cmp::Reverse(year(i).unwrap_or(0))),
        Sort::Oldest => out.sort_by_key(|i| year(i).unwrap_or(i32::MAX)),
    }
    out
}

#[derive(Clone, Copy, PartialEq)]
enum Row {
    Head,
    /// The skeleton, an error, or a note in place of cards.
    Body,
    Grid(usize),
    Item(usize),
    End,
}

/// A row of cards as it lands over the skeleton: it fades and rises in, a beat after the row
/// above it, as Home's shelves do.
pub(super) fn arriving(
    landed: Option<Instant>,
    nth: usize,
    el: AnyElement,
    window: &mut Window,
    cx: &App,
) -> AnyElement {
    let Some(at) = landed else { return el };
    let delay = nth.min(6) as f32 * STAGGER;
    let p = ((at.elapsed().as_secs_f32() - delay) / ARRIVE.as_secs_f32()).clamp(0., 1.);
    if p >= 1. {
        return el;
    }
    window.request_animation_frame();
    let shown = motion::enter(cx).sample(p);
    let rise = if motion::still(cx) { 0. } else { RISE * (1. - shown) };
    div().relative().top(px(rise)).opacity(shown).child(el).into_any_element()
}

pub struct GridPage {
    state: Arc<AppState>,
    page: Page,
    items: Option<Vec<BrowseItem>>,
    /// What shows: `items` filtered and sorted.
    shown: Vec<BrowseItem>,
    error: Option<String>,
    filter: Entity<InputState>,
    sort: Sort,
    list_view: bool,
    /// When cards landed over the skeleton, while they arrive.
    landed: Option<Instant>,
    rows: Vec<Row>,
    cols: usize,
    /// The cards' width across the page, as last laid out.
    width: f32,
    pub(super) list: ListState,
    _subs: Vec<Subscription>,
}

impl GridPage {
    pub(super) fn new(
        state: Arc<AppState>,
        page: Page,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder(t("see_all.filter")));
        let subs = vec![cx.subscribe(&filter, |this, _, ev: &InputEvent, cx| {
            if let InputEvent::Change = ev {
                this.layout(cx);
                cx.notify();
            }
        })];
        let db = &state.db;
        let list_view = db.get_setting(VIEW_KEY).as_deref() == Some("list");
        let sort = db
            .get_setting(SORT_KEY)
            .and_then(|s| Sort::ALL.into_iter().find(|k| k.key() == s))
            .unwrap_or(Sort::Given);
        let mut me = GridPage {
            state,
            page,
            items: None,
            shown: Vec::new(),
            error: None,
            filter,
            sort,
            list_view,
            landed: None,
            rows: Vec::new(),
            cols: 1,
            width: 0.,
            list: ListState::new(0, ListAlignment::Top, px(800.)),
            _subs: subs,
        };
        me.load(cx);
        me
    }

    pub fn page(&self) -> &Page {
        &self.page
    }

    /// Reads the grid (again, for F5). What was read before shows meanwhile, and stays when the
    /// read fails.
    pub(super) fn load(&mut self, cx: &mut Context<Self>) {
        let Page::Grid { id, params, .. } = self.page.clone() else { return };
        let key = (id.clone(), params.clone());
        if self.items.is_none() {
            self.items = cached(&key);
        }
        self.error = None;
        self.layout(cx);
        let st = self.state.clone();
        let job = async move {
            let client =
                st.clients.get(innertube::METADATA_CLIENT).ok_or("metadata client missing")?;
            st.it.browse_grid(client, &id, params.as_deref()).await.map_err(|e| e.to_string())
        };
        fetch(cx, job, move |this, got, cx| {
            match got {
                Ok(items) => {
                    if this.items.is_none() {
                        this.landed = Some(Instant::now());
                    }
                    keep(key, items.clone());
                    this.items = Some(items);
                }
                Err(e) if this.items.is_none() => this.error = Some(e),
                Err(e) => tracing::warn!("see all: refresh failed, keeping the grid: {e}"),
            }
            this.layout(cx);
            cx.notify();
        });
    }

    /// The sort in force: a year sort falls back to YouTube's order where cards name no year.
    fn sort_now(&self) -> Sort {
        let years = self.items.as_deref().is_some_and(has_years);
        if self.sort.by_year() && !years {
            Sort::Given
        } else {
            self.sort
        }
    }

    /// The rows for what shows now: the cards filtered and sorted, as a grid or a list.
    fn layout(&mut self, cx: &App) {
        let q = query(&self.filter, cx);
        let sort = self.sort_now();
        self.shown = self.items.as_deref().map_or_else(Vec::new, |i| arrange(i, sort, &q));
        let mut rows = vec![Row::Head];
        if self.shown.is_empty() {
            rows.push(Row::Body);
        } else if self.list_view {
            rows.extend((0..self.shown.len()).map(Row::Item));
        } else {
            rows.extend((0..self.shown.len().div_ceil(self.cols)).map(Row::Grid));
        }
        rows.push(Row::End);
        if rows != self.rows {
            self.rows = rows;
            self.list.reset(self.rows.len());
        }
    }

    fn set_sort(&mut self, sort: Sort, cx: &mut Context<Self>) {
        self.sort = sort;
        self.state.db.set_setting(SORT_KEY, sort.key());
        self.layout(cx);
        cx.notify();
    }

    fn set_list_view(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.list_view == on {
            return;
        }
        self.list_view = on;
        self.state.db.set_setting(VIEW_KEY, if on { "list" } else { "grid" });
        self.layout(cx);
        cx.notify();
    }

    fn row(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let row = self.rows.get(ix).copied().unwrap_or(Row::End);
        let pad = |d: gpui::Div| d.w_full().px_6().into_any_element();
        match row {
            Row::Head => self.head(cx),
            Row::Body => {
                let this = cx.entity().downgrade();
                let muted = cx.theme().muted_foreground;
                let body = match (&self.items, &self.error) {
                    (_, Some(e)) => error_state("grid-error", e, cx, move |_, cx| {
                        let _ = this.update(cx, |this, cx| {
                            this.load(cx);
                            cx.notify();
                        });
                    })
                    .into_any_element(),
                    (None, None) => skeleton::grid(12, self.width).into_any_element(),
                    (Some(items), None) => {
                        let key = if items.is_empty() {
                            "common.nothing_here"
                        } else {
                            "common.no_matches"
                        };
                        div().text_sm().text_color(muted).child(t(key)).into_any_element()
                    }
                };
                pad(div().child(body))
            }
            Row::Grid(r) => {
                let el = pad(div().child(cards::grid_row(
                    "grid-card",
                    &self.shown,
                    r,
                    self.cols,
                    self.width,
                    cx,
                )));
                arriving(self.landed, r, el, window, cx)
            }
            Row::Item(i) => {
                let Some(item) = self.shown.get(i) else { return div().into_any_element() };
                // The row pads its cover by 8, so its cover lines up with the page's 24.
                let el = div()
                    .w_full()
                    .px_4()
                    .child(cards::list_row(
                        item,
                        SharedString::from(format!("grid-row-{i}")),
                        None,
                        cx,
                    ))
                    .into_any_element();
                arriving(self.landed, i / 4, el, window, cx)
            }
            Row::End => div().h_6().into_any_element(),
        }
    }

    /// The title, how many there are, Play and Shuffle for a grid of songs; the filter, the sort
    /// and the view at the right, under it once the page is narrow.
    fn head(&self, cx: &mut Context<Self>) -> AnyElement {
        let Page::Grid { title, .. } = &self.page else { return div().into_any_element() };
        let theme = cx.theme();
        let (fg, muted) = (theme.foreground, theme.muted_foreground);
        let total = self.items.as_ref().map_or(0, Vec::len);
        let count = match (total, self.shown.len()) {
            (0, _) => None,
            (n, s) if s < n => Some(tf(
                "see_all.count_filtered",
                &[("count", &s.to_string()), ("total", &n.to_string())],
            )),
            (1, _) => Some(t("see_all.count_one")),
            (n, _) => Some(tf("see_all.count", &[("count", &n.to_string())])),
        };
        // Songs and videos only: an album or a playlist plays from its own card.
        let songs = !self.shown.is_empty() && self.shown.iter().all(|i| i.kind == "song");
        let pill = |id: &'static str, icon_name: &'static str, label: String, shuffle: bool| {
            button(id)
                .map(|b| if shuffle { b.primary() } else { b.outline() })
                .icon(Icon::new(Hi(icon_name)))
                .label(label)
                .h(px(36.))
                .px_3()
                .flex_none()
                .on_click(cx.listener(move |this, _, _, cx| {
                    let Page::Grid { title, .. } = &this.page else { return };
                    let songs = this.shown.iter().map(cards::as_song).collect();
                    play_source((songs, None, title.clone(), None), None, shuffle, None, cx)
                }))
        };
        // Still there while it filters: a refresh down to one card must not trap the query.
        let tools = (total > 1 || !query(&self.filter, cx).is_empty()).then(|| {
            let sort = self.sort_now();
            let years = self.items.as_deref().is_some_and(has_years);
            let page = cx.entity().downgrade();
            let picker = button("see-all-sort")
                .custom(ghost(if sort == Sort::Given { muted } else { fg }, cx))
                .px_3()
                .icon(Icon::new(Hi("Sorting01Icon")))
                .label(sort.label())
                // Right-anchored: the button sits at the row's end, so the menu opens leftwards.
                .dropdown_menu_with_anchor(Anchor::TopRight, move |mut m, _, _| {
                    for k in Sort::ALL.into_iter().filter(|k| years || !k.by_year()) {
                        let page = page.clone();
                        m = m.item(PopupMenuItem::new(k.label()).checked(k == sort).on_click(
                            move |_: &ClickEvent, _, cx: &mut App| {
                                let _ = page.update(cx, |this, cx| this.set_sort(k, cx));
                            },
                        ));
                    }
                    m
                });
            let view = |id: &'static str, name: &'static str, label: &str, list: bool| {
                let page = cx.entity().downgrade();
                let on = self.list_view == list;
                icon_button(
                    id,
                    name,
                    16.,
                    t(label),
                    if on { fg } else { muted },
                    cx,
                    move |_, _, cx| {
                        let _ = page.update(cx, |this, cx| this.set_list_view(list, cx));
                    },
                )
            };
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_1()
                .child(div().min_w_0().child(filter_input(&self.filter, cx).w(px(220.))))
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap_1()
                        .ml_auto()
                        .child(picker)
                        .child(view("see-all-grid", "GridViewIcon", "library.view_grid", false))
                        .child(view("see-all-list", "ListViewIcon", "library.view_list", true)),
                )
        });
        div()
            .w_full()
            .px_6()
            .pt_6()
            .pb_6()
            .flex()
            .flex_wrap()
            .items_end()
            .justify_between()
            .gap_4()
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .flex_basis(px(240.))
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .font_family(theme::heading())
                            .text_2xl()
                            .font_weight(FontWeight::BOLD)
                            .child(title.clone()),
                    )
                    .children(count.map(|c| div().mt_0p5().text_sm().text_color(muted).child(c)))
                    .when(songs, |d| {
                        d.child(
                            div()
                                .mt_3()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap_2()
                                .child(pill(
                                    "see-all-shuffle",
                                    "ShuffleIcon",
                                    t("common.shuffle_all"),
                                    true,
                                ))
                                .child(pill(
                                    "see-all-play",
                                    "PlayIcon",
                                    t("common.play_all"),
                                    false,
                                )),
                        )
                    }),
            )
            .children(tools)
            .into_any_element()
    }
}

impl Render for GridPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Hover copies follow their rows as the list scrolls (D85).
        super::hover::follow_list(&self.list);
        let width = super::detail::page_width(window, cx) - 48.;
        // The list forgets its rows' heights when its width changes, so a wider card re-measures.
        self.width = width;
        let cols = cards::columns(width);
        if cols != self.cols {
            self.cols = cols;
            self.layout(cx);
        }
        // Room under the last row for the player bar's card, which floats over the page (D72).
        list(self.list.clone(), cx.processor(|this, ix, window, cx| this.row(ix, window, cx)))
            .size_full()
            .pb(px(super::bar_h()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card(title: &str, line: &str) -> BrowseItem {
        BrowseItem {
            kind: "album",
            id: title.into(),
            title: title.into(),
            subtitle: Some(line.into()),
            thumbnail: None,
            duration: None,
            album_id: None,
            artist_runs: Vec::new(),
            play_count: None,
            is_video: false,
            is_upload: false,
            explicit: false,
            avatar: None,
        }
    }

    #[test]
    fn years_sort_and_filter() {
        let items = [card("b", "Album • 2019"), card("a", "Single • 2021"), card("c", "EP")];
        assert_eq!(year(&items[0]), Some(2019));
        assert_eq!(year(&items[2]), None);
        assert!(has_years(&items));
        let titles = |v: Vec<BrowseItem>| v.into_iter().map(|i| i.title).collect::<Vec<_>>();
        assert_eq!(titles(arrange(&items, Sort::Newest, "")), ["a", "b", "c"]);
        assert_eq!(titles(arrange(&items, Sort::Oldest, "")), ["b", "a", "c"]);
        assert_eq!(titles(arrange(&items, Sort::Title, "")), ["a", "b", "c"]);
        assert_eq!(titles(arrange(&items, Sort::Given, "single")), ["a"]);
    }
}
