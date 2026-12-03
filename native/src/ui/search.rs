//! Search (`routes/search/+page.svelte`, `TopResult.svelte`): the title on the primary's wash, the
//! field pinned to the top once the title has scrolled away, the category chips, and the results:
//! on All the top result beside the first songs, then shelves of albums and artists, the videos
//! and the playlists; each category on its own as a list or a card grid.

use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    canvas, div, linear_color_stop, linear_gradient, list, point, prelude::*, px, relative, size,
    Anchor, AnyElement, App, Bounds, Context, Corners, Div, Entity, FontWeight, ListAlignment,
    ListState, Pixels, RenderImage, Rgba, ScrollHandle, SharedString, Window,
};
use gpui_component::button::ButtonVariants as _;
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::menu::DropdownMenu as _;
use gpui_component::skeleton::Skeleton;
use gpui_component::{ActiveTheme as _, Icon, Sizable as _};
use innertube::models::browse::SearchResults;
use innertube::{BrowseItem, SongItem};
use limusic_core::state::AppState;

use super::cards::{self, as_song, More};
use super::nav::{self, fetch};
use super::tracks::{track_row, From, Hi, RowOpts};
use super::widgets::{button, cover_src, error_state, ghost, icon, icon_button};
use super::{motion, room, skeleton};
use crate::i18n::{t, tf};
use crate::theme;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Cat {
    All,
    Songs,
    Videos,
    Albums,
    Artists,
    Playlists,
}

const CATS: [(Cat, &str); 6] = [
    (Cat::All, "common.all"),
    (Cat::Songs, "common.songs"),
    (Cat::Videos, "common.videos"),
    (Cat::Albums, "common.albums"),
    (Cat::Artists, "common.artists"),
    (Cat::Playlists, "common.playlists"),
];

impl Cat {
    /// The card categories, by the name `search_cards` takes.
    fn cards(self) -> Option<&'static str> {
        match self {
            Cat::Albums => Some("albums"),
            Cat::Artists => Some("artists"),
            Cat::Playlists => Some("playlists"),
            _ => None,
        }
    }
}

/// A search's answer: the unfiltered sections, and the songs and videos from their own filtered
/// searches (an unfiltered song row has its artist or its length, never both).
struct Found {
    res: SearchResults,
    songs: Vec<SongItem>,
    videos: Vec<SongItem>,
}

impl Found {
    fn song_rows(&self) -> Vec<SongItem> {
        if self.songs.is_empty() {
            self.res.songs.iter().map(as_song).collect()
        } else {
            self.songs.clone()
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Row {
    Title,
    Field,
    /// One block in place of results: the skeleton, an error, a note.
    Body,
    TopSongs,
    Shelf(Cat),
    Videos,
    Song(usize),
    Grid(usize),
    End,
}

/// The wash behind the title (`h-72`).
const WASH_H: f32 = 288.;
/// The All tab's top result and songs go side by side from this content width (`@4xl`).
const SIDE_BY_SIDE: f32 = 896.;

pub struct SearchPage {
    state: Arc<AppState>,
    input: Entity<InputState>,
    /// The query last submitted: a reply for any other is dropped.
    latest: String,
    /// The query `found` answers.
    searched: String,
    found: Option<Found>,
    song_rows: Vec<SongItem>,
    searching: bool,
    error: Option<String>,
    cat: Cat,
    /// A card category's own search, and the query and category it answers.
    cards: Vec<BrowseItem>,
    cards_for: Option<(String, Cat)>,
    cards_loading: bool,
    cards_error: Option<String>,
    rows: Vec<Row>,
    cols: usize,
    /// The window is `lg`: song rows give their plays a column of their own.
    wide: bool,
    list: ListState,
    shelf_scroll: Vec<ScrollHandle>,
    chip_scroll: ScrollHandle,
    now: Option<String>,
    /// Baked pictures under the key they were baked from: the page's wash, the top result's light.
    wash: Option<(u64, Arc<RenderImage>)>,
    light: Option<(u64, Arc<RenderImage>)>,
    spent: Vec<Arc<RenderImage>>,
    /// The title's height last laid out, and the field block's: the field pins once the title has
    /// scrolled away, and leaves its room behind.
    head_h: Pixels,
    field_h: Pixels,
    stuck: bool,
    fill: f32,
    _subs: Vec<gpui::Subscription>,
}

impl SearchPage {
    pub(super) fn new(state: Arc<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input =
            cx.new(|cx| InputState::new(window, cx).placeholder(t("common.search_placeholder")));
        let playback = cx.global::<nav::Ui>().playback.clone();
        let subs = vec![
            cx.subscribe_in(&input, window, |this, input, ev: &InputEvent, _, cx| match ev {
                InputEvent::PressEnter { .. } => this.search(cx),
                // Emptying the field by hand is the X (#647): back to the start, not the old
                // results under an empty box.
                InputEvent::Change if input.read(cx).value().is_empty() => this.clear(cx),
                InputEvent::Change => cx.notify(),
                _ => {}
            }),
            cx.observe(&playback, |this, pb, cx| {
                let now = pb.read(cx).now.as_ref().map(|s| s.video_id.clone());
                if now != this.now {
                    this.now = now;
                    cx.notify();
                }
            }),
        ];
        let now = playback.read(cx).now.as_ref().map(|s| s.video_id.clone());
        let mut me = SearchPage {
            state,
            input,
            latest: String::new(),
            searched: String::new(),
            found: None,
            song_rows: Vec::new(),
            searching: false,
            error: None,
            cat: Cat::All,
            cards: Vec::new(),
            cards_for: None,
            cards_loading: false,
            cards_error: None,
            rows: Vec::new(),
            cols: 1,
            wide: false,
            list: ListState::new(0, ListAlignment::Top, px(800.)),
            shelf_scroll: Vec::new(),
            chip_scroll: ScrollHandle::new(),
            now,
            wash: None,
            light: None,
            spent: Vec::new(),
            head_h: px(0.),
            field_h: px(0.),
            stuck: false,
            fill: 0.,
            _subs: subs,
        };
        me.layout();
        me
    }

    /// Search for `query` as if it had been typed here (Home's search box).
    pub(super) fn run(&mut self, query: String, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |s, cx| s.set_value(query, window, cx));
        self.search(cx);
    }

    /// The three searches the web's page runs at once: the unfiltered one (the one that goes to the
    /// account's history, #203), and songs and videos filtered, which may fail on their own.
    fn search(&mut self, cx: &mut Context<Self>) {
        let query = self.input.read(cx).value().trim().to_owned();
        if query.is_empty() {
            return;
        }
        self.latest = query.clone();
        self.searching = true;
        self.error = None;
        self.layout();
        cx.notify();
        let st = self.state.clone();
        let want = query.clone();
        let job = async move {
            let client =
                st.clients.get(innertube::METADATA_CLIENT).ok_or("metadata client missing")?;
            let (all, songs, videos) = tokio::join!(
                st.it.search_all(client, &query, true),
                st.it.search_songs(client, &query, false),
                st.it.search_videos(client, &query),
            );
            let res = all.map_err(|e| e.to_string())?;
            let items =
                |r: Result<innertube::SearchResult, _>| r.map(|r| r.items).unwrap_or_default();
            Ok::<_, String>(Found { res, songs: items(songs), videos: items(videos) })
        };
        fetch(cx, job, move |this, got, cx| {
            if this.latest != want {
                return;
            }
            this.searching = false;
            match got {
                Ok(found) => this.land(want, found),
                Err(e) => this.error = Some(e),
            }
            this.layout();
            this.list.scroll_to(gpui::ListOffset::default());
            this.load_cards(cx);
            cx.notify();
        });
    }

    fn land(&mut self, query: String, found: Found) {
        self.song_rows = found.song_rows();
        self.found = Some(found);
        self.searched = query;
        self.shelf_scroll.clear();
        self.cards_for = None;
        // The Videos chip is gone with no videos (music videos hidden).
        if self.cat == Cat::Videos && self.videos().is_empty() {
            self.cat = Cat::All;
        }
    }

    /// Back to the empty page; a search still in flight lands nowhere.
    fn clear(&mut self, cx: &mut Context<Self>) {
        self.latest.clear();
        self.searched.clear();
        self.found = None;
        self.song_rows.clear();
        self.searching = false;
        self.error = None;
        self.cat = Cat::All;
        self.cards.clear();
        self.cards_for = None;
        self.layout();
        cx.notify();
    }

    fn pick(&mut self, cat: Cat, cx: &mut Context<Self>) {
        self.cat = cat;
        self.load_cards(cx);
        self.layout();
        // A chip or a See all opens its tab at the top.
        self.list.scroll_to(gpui::ListOffset::default());
        cx.notify();
    }

    /// A card category's own filtered search, once per query and category.
    fn load_cards(&mut self, cx: &mut Context<Self>) {
        let Some(name) = self.cat.cards() else { return };
        let key = (self.searched.clone(), self.cat);
        if self.searched.is_empty() || self.cards_for.as_ref() == Some(&key) {
            return;
        }
        self.cards_for = Some(key.clone());
        self.cards.clear();
        self.cards_loading = true;
        self.cards_error = None;
        let st = self.state.clone();
        let q = key.0.clone();
        let job = async move {
            let client =
                st.clients.get(innertube::METADATA_CLIENT).ok_or("metadata client missing")?;
            st.it.search_cards(client, &q, name).await.map_err(|e| e.to_string())
        };
        fetch(cx, job, move |this, got, cx| {
            if this.cards_for.as_ref() != Some(&key) {
                return;
            }
            this.cards_loading = false;
            match got {
                Ok(items) => this.cards = items,
                Err(e) => this.cards_error = Some(e),
            }
            this.layout();
            cx.notify();
        });
    }

    fn videos(&self) -> &[SongItem] {
        self.found.as_ref().map_or(&[], |f| &f.videos)
    }

    /// The songs a tab shows: five beside the top result on All, every one on Songs.
    fn song_list(&self) -> &[SongItem] {
        let n = if self.cat == Cat::Songs { usize::MAX } else { 5 };
        &self.song_rows[..self.song_rows.len().min(n)]
    }

    fn video_list(&self) -> &[SongItem] {
        let n = if self.cat == Cat::Videos { usize::MAX } else { 4 };
        &self.videos()[..self.videos().len().min(n)]
    }

    fn shelf_items(&self, cat: Cat) -> &[BrowseItem] {
        let Some(f) = &self.found else { return &[] };
        match cat {
            Cat::Albums => &f.res.albums,
            Cat::Artists => &f.res.artists,
            _ => &f.res.playlists,
        }
    }

    /// The rows the list draws for the page's state.
    fn layout(&mut self) {
        let mut rows = vec![Row::Title, Row::Field];
        let found = self.found.as_ref().filter(|_| !self.searching && self.error.is_none());
        let nothing = found.is_some_and(|f| {
            let r = &f.res;
            r.top.is_empty()
                && self.song_rows.is_empty()
                && f.videos.is_empty()
                && r.albums.is_empty()
                && r.artists.is_empty()
                && r.playlists.is_empty()
        });
        match found {
            Some(f) if !nothing => match self.cat {
                Cat::All => {
                    if !f.res.top.is_empty() || !self.song_rows.is_empty() {
                        rows.push(Row::TopSongs);
                    }
                    for cat in [Cat::Albums, Cat::Artists] {
                        if !self.shelf_items(cat).is_empty() {
                            rows.push(Row::Shelf(cat));
                        }
                    }
                    if !f.videos.is_empty() {
                        rows.push(Row::Videos);
                    }
                    if !f.res.playlists.is_empty() {
                        rows.push(Row::Shelf(Cat::Playlists));
                    }
                }
                Cat::Songs | Cat::Videos => {
                    let n = if self.cat == Cat::Songs {
                        self.song_list().len()
                    } else {
                        self.video_list().len()
                    };
                    rows.extend((0..n).map(Row::Song));
                    if n == 0 {
                        rows.push(Row::Body);
                    }
                }
                _ if self.cards_loading || self.cards_error.is_some() || self.cards.is_empty() => {
                    rows.push(Row::Body)
                }
                _ => rows.extend((0..self.cards.len().div_ceil(self.cols)).map(Row::Grid)),
            },
            _ => rows.push(Row::Body),
        }
        rows.push(Row::End);
        if rows != self.rows {
            self.rows = rows;
            self.list.reset(self.rows.len());
        }
    }

    fn title(&self) -> Div {
        div()
            .w_full()
            .px_6()
            .pt_10()
            .font_family(theme::heading())
            .text_size(px(36.))
            .line_height(px(40.))
            .font_weight(FontWeight::BOLD)
            .child(t("common.search"))
    }

    /// The field and, once there is a search, the chips; `fill` of the page's background under
    /// them (opaque once pinned, over the wash at rest).
    fn field(&self, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let (muted, bg) = (theme.muted_foreground, theme.background);
        let card = theme::extra(cx).card;
        let typed = !self.input.read(cx).value().is_empty();
        let this = cx.entity().downgrade();
        let input = self.input.clone();
        let clear = icon_button(
            "search-clear",
            "Cancel01Icon",
            16.,
            t("a11y.clear_search"),
            muted,
            cx,
            move |_, window, cx| {
                input.update(cx, |s, cx| s.set_value("", window, cx));
                let _ = this.update(cx, |this, cx| this.clear(cx));
            },
        );
        let chips = (self.found.is_some() || self.searching).then(|| {
            div()
                .id("search-chips")
                .mt_3()
                .flex()
                .gap_2()
                .overflow_x_scroll()
                .restrict_scroll_to_axis()
                .track_scroll(&self.chip_scroll)
                // No Videos chip with music videos off: there is no such thing as a video search.
                .children(
                    CATS.iter()
                        .filter(|(c, _)| *c != Cat::Videos || !self.videos().is_empty())
                        .map(|&(c, key)| {
                            super::widgets::chip(SharedString::from(key), t(key), self.cat == c, cx)
                                .on_click(cx.listener(move |this, _, _, cx| this.pick(c, cx)))
                        }),
                )
        });
        div()
            .w_full()
            .px_6()
            .pt_4()
            .pb_3()
            .when(self.fill > 0., |d| d.bg(bg.opacity(self.fill)))
            .child(
                div().max_w(px(672.)).child(
                    Input::new(&self.input)
                        .rounded_full()
                        // Not `h`: the kit's Input takes that as a multi-line box's height.
                        .min_h(px(48.))
                        .pl_4()
                        .pr_2()
                        .bg(card.opacity(0.8))
                        .shadow_sm()
                        .text_base()
                        .prefix(icon("Search01Icon").size_5().mr_2().text_color(muted))
                        .when(typed, |i| i.suffix(clear)),
                ),
            )
            .children(chips)
    }

    /// The width the results get: the sidebar and the page's padding come off.
    fn content_w(window: &Window) -> f32 {
        f32::from(window.viewport_size().width) - super::now::SIDEBAR_W - 48.
    }

    fn body(&self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let note = |text: String| div().text_sm().text_color(muted).child(text).into_any_element();
        let this = cx.entity().downgrade();
        if let Some(e) = &self.error {
            return error_state("search-error", e, cx, move |_, cx| {
                let _ = this.update(cx, |this, cx| this.search(cx));
            })
            .into_any_element();
        }
        if self.searching {
            let line = |w: f32| Skeleton::new().mb_4().h_6().w(px(w)).rounded(px(4.));
            return div()
                .flex()
                .flex_col()
                .gap_10()
                .child(div().child(line(160.)).children((0..5).map(|_| skeleton::row(true))))
                .child(skeleton::shelves(1))
                .into_any_element();
        }
        let Some(_) = &self.found else { return note(t("common.search_prompt")) };
        match self.cat {
            Cat::All => note(tf("common.no_results", &[("query", &self.searched)])),
            Cat::Songs | Cat::Videos => note(t("common.nothing_found")),
            _ if self.cards_loading => skeleton::grid(12).into_any_element(),
            _ => match &self.cards_error {
                Some(e) => error_state("search-cards-error", e, cx, move |_, cx| {
                    let _ = this.update(cx, |this, cx| {
                        this.cards_for = None;
                        this.load_cards(cx);
                        this.layout();
                        cx.notify();
                    });
                })
                .into_any_element(),
                None => note(t("common.nothing_found")),
            },
        }
    }

    fn see_all(&self, cat: Cat, cx: &mut Context<Self>) -> More {
        let this = cx.entity().downgrade();
        Rc::new(move |_, cx| {
            let _ = this.update(cx, |this, cx| this.pick(cat, cx));
        })
    }

    /// A song row, lit while it plays.
    fn song(&self, key: &str, ix: usize, song: &SongItem, compact: bool, cx: &App) -> AnyElement {
        let play = song.clone();
        let active = self.now.as_deref() == Some(song.video_id.as_str());
        let opts = RowOpts { active, compact, plays: true, wide: self.wide, ..RowOpts::default() };
        track_row(
            SharedString::from(format!("{key}-{ix}")),
            song,
            opts,
            From::List,
            cx,
            move |cx| cards::play_song(play.clone(), cx),
        )
    }

    /// A section of song rows under its heading and See all (the All tab's Songs and Videos).
    fn song_section(
        &self,
        cat: Cat,
        mark: &'static str,
        songs: &[SongItem],
        cx: &mut Context<Self>,
    ) -> Div {
        let (key, title) = if cat == Cat::Songs {
            ("songs", t("common.songs"))
        } else {
            ("videos", t("common.videos"))
        };
        let more = self.see_all(cat, cx);
        let head = cards::heading(title, Some(mark), Some(&more), cx)
            .child(div().flex_1().min_w_6())
            .child(cards::see_all(key, more, cx));
        div()
            .min_w_0()
            .child(head)
            .children(songs.iter().enumerate().map(|(i, s)| self.song(key, i, s, false, cx)))
    }

    /// The top result (`TopResult.svelte`): lit by its own artwork, the picture large, the title at
    /// display size, a play button that does what the kind means, and up to three of the songs
    /// YouTube pairs with it.
    fn top_result(
        &mut self,
        item: &BrowseItem,
        width: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = cx.theme();
        let (muted, border) = (theme.muted_foreground, theme.border);
        let card = theme::extra(cx).card;
        let related: Vec<SongItem> = self
            .found
            .as_ref()
            .map(|f| {
                f.res.top.iter().skip(1).filter(|r| r.kind == "song").take(3).map(as_song).collect()
            })
            .unwrap_or_default();
        let round = item.kind == "artist";
        let subtitle = if item.kind == "song" {
            [Some(t("common.song_singular")), item.subtitle.clone()]
                .into_iter()
                .flatten()
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(" • ")
        } else {
            item.subtitle.clone().unwrap_or_default()
        };
        // The light's size: the card's, near enough (its blur throws the rest away).
        let height = 152. + if related.is_empty() { 0. } else { 13. + 56. * related.len() as f32 };
        let light = self.light(item, card.to_rgb(), width, height, window, cx);
        let r = theme::radius_2xl();
        let paint = light.map(|art| {
            canvas(
                |_, _, _| {},
                move |b, _, window, _| {
                    room::stretch_round(window, b, b, art.clone(), Corners::all(r - px(1.)));
                    super::hover::BACKDROP.with_borrow_mut(|v| v.push((art, b)));
                },
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full()
        });
        let song = as_song(item);
        let art_r = if round { px(56.) } else { theme::radius_xl() };
        let pic = div()
            .size(px(112.))
            .flex_none()
            .rounded(art_r)
            .shadow_xl()
            .child(super::widgets::cover(&song, 112., art_r, 224, cx));
        let title_px = if item.title.chars().count() > 28 { 24. } else { 30. };
        let (open, play, menu_item) = (item.clone(), item.clone(), item.clone());
        let tip = if item.kind == "artist" { t("player.start_radio") } else { t("player.play") };
        let lead = div()
            .id("top-open")
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap_5()
            .cursor_pointer()
            .on_click(move |_, _, cx| cards::open_item(&open, cx))
            .child(pic)
            .child(
                div()
                    .min_w_0()
                    .child(
                        div()
                            .line_clamp(2)
                            .font_family(theme::heading())
                            .text_size(px(title_px))
                            .line_height(px(title_px * 1.25))
                            .font_weight(FontWeight::BOLD)
                            .child(item.title.clone()),
                    )
                    .when(!subtitle.is_empty(), |d| {
                        d.child(div().mt_2().text_sm().text_color(muted).truncate().child(subtitle))
                    }),
            );
        let play_button = button("top-play")
            .primary()
            .icon(Icon::new(Hi("PlayIcon")))
            .with_size(px(20. / 0.75))
            .size(px(48.))
            .rounded_full()
            .shadow_lg()
            .tooltip(tip)
            .on_click(move |_, _, cx| {
                // An artist has nothing to play in order: its radio is what play means.
                if play.kind == "artist" {
                    nav::start_radio(cx, "artist", play.id.clone(), Some(play.title.clone()));
                } else {
                    cards::play_item(&play, false, None, cx);
                }
            });
        let more = button("top-more")
            .custom(ghost(muted, cx))
            .icon(Icon::new(Hi("MoreVerticalIcon")))
            .with_size(px(20. / 0.75))
            .size(px(36.))
            .rounded_full()
            .tooltip(t("a11y.more_options"))
            .dropdown_menu_with_anchor(Anchor::TopRight, move |m, _, cx| {
                cards::item_menu(m, &menu_item, cx)
            });
        let rows = (!related.is_empty()).then(|| {
            div().border_t_1().border_color(border.opacity(0.6)).px_2().py_1p5().children(
                related.iter().enumerate().map(|(i, s)| self.song("top-song", i, s, true, cx)),
            )
        });
        div()
            .relative()
            .overflow_hidden()
            .rounded(r)
            .border_1()
            .border_color(border)
            .bg(card)
            .children(paint)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_4()
                    .p_5()
                    .child(lead)
                    .child(play_button)
                    .child(more),
            )
            .children(rows)
    }

    /// The top result's light for its cover in a `w` by `h` card, baked once the cover has loaded
    /// and again when the card's colour or size step changes.
    fn light(
        &mut self,
        item: &BrowseItem,
        card: Rgba,
        w: f32,
        h: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Arc<RenderImage>> {
        let (w, h) = ((w / 64.).round().max(1.) * 64., (h / 32.).round().max(1.) * 32.);
        let key = motion::hash((
            &item.thumbnail,
            w as u32,
            h as u32,
            [card.r, card.g, card.b].map(f32::to_bits),
        ));
        if self.light.as_ref().is_none_or(|(k, _)| *k != key) {
            let Some(Some(cover)) = motion::resolve(&cover_src(&as_song(item), 120), window, cx)
            else {
                // Still loading, or none: no light (the plain card), as the web's failed wash.
                return self.light.as_ref().filter(|(k, _)| *k == key).map(|(_, a)| a.clone());
            };
            let Some(rgba) = room::rgba(&cover) else { return None };
            // from-card/30 via-card/75 to-card, downwards, over the cover at 60%.
            let fade =
                |_: f32, v: f32| if v < 0.5 { 0.3 + 0.9 * v } else { 0.75 + 0.5 * (v - 0.5) };
            let art = room::wash(&rgba, card, w, h, 0.6, fade);
            if let Some((_, old)) = self.light.replace((key, art)) {
                self.retire(old, window);
            }
        }
        self.light.as_ref().map(|(_, a)| a.clone())
    }

    /// A picture this page no longer draws, dropped a frame later (the hover layer may still draw
    /// it this one).
    fn retire(&mut self, old: Arc<RenderImage>, window: &mut Window) {
        if self.spent.len() > 1 {
            let _ = window.drop_image(self.spent.remove(0));
        }
        self.spent.push(old);
    }

    /// The page's wash for its width and the theme.
    fn wash_art(&mut self, window: &mut Window, cx: &App) -> Arc<RenderImage> {
        let theme = cx.theme();
        let (bg, primary) = (theme.background.to_rgb(), theme.primary.to_rgb());
        let width = (Self::content_w(window) + 48.).max(256.);
        let width = (width / 128.).round() * 128.;
        let colours = [bg.r, bg.g, bg.b, primary.r, primary.g, primary.b].map(f32::to_bits);
        let key = motion::hash((width as u32, colours));
        if self.wash.as_ref().is_none_or(|(k, _)| *k != key) {
            if let Some((_, old)) = self.wash.replace((key, wash(bg, primary, width))) {
                self.retire(old, window);
            }
        }
        self.wash.as_ref().map(|(_, a)| a.clone()).expect("baked above")
    }

    fn row(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let row = self.rows.get(ix).copied().unwrap_or(Row::End);
        let pad = |d: Div| d.w_full().px_6().into_any_element();
        match row {
            Row::Title => self.title().into_any_element(),
            // Pinned: the overlay draws it, and this keeps its room.
            Row::Field if self.stuck => div().h(self.field_h).into_any_element(),
            Row::Field => self.field(cx).into_any_element(),
            Row::Body => pad(div().pt_4().child(self.body(cx))),
            Row::TopSongs => {
                let width = Self::content_w(window);
                let top = self.found.as_ref().and_then(|f| f.res.top.first().cloned());
                let songs = self.song_list().to_vec();
                let side = top.is_some() && !songs.is_empty() && width >= SIDE_BY_SIDE;
                // grid-cols-[5fr_7fr] gap-x-8, else stacked gap-y-10.
                let left = if side { (width - 32.) * 5. / 12. } else { width };
                let top = top.map(|item| {
                    div()
                        .min_w_0()
                        .when(side, |d| d.w(px(left)).flex_none())
                        .child(cards::heading(
                            t("common.top_result"),
                            Some("SparklesIcon"),
                            None,
                            cx,
                        ))
                        .child(self.top_result(&item, left, window, cx))
                });
                let songs = (!songs.is_empty())
                    .then(|| self.song_section(Cat::Songs, "MusicNote01Icon", &songs, cx).flex_1());
                pad(div()
                    .pt_4()
                    .pb_10()
                    .flex()
                    .when(side, |d| d.gap_8())
                    .when(!side, |d| d.flex_col().gap_10())
                    .children(top)
                    .children(songs))
            }
            Row::Shelf(cat) => {
                let i = match cat {
                    Cat::Albums => 0,
                    Cat::Artists => 1,
                    _ => 2,
                };
                let scroll = cards::shelf_scroll(&mut self.shelf_scroll, i);
                let title = t(CATS.iter().find(|(c, _)| *c == cat).map_or("", |(_, k)| k));
                let more = self.see_all(cat, cx);
                let items = self.shelf_items(cat).to_vec();
                pad(div().pb_10().child(cards::shelf(
                    &format!("search-{i}"),
                    &title,
                    None,
                    &items,
                    self.now.as_deref(),
                    Some(more),
                    &scroll,
                    window,
                    cx,
                )))
            }
            Row::Videos => {
                let videos = self.video_list().to_vec();
                pad(div().pb_10().child(self.song_section(Cat::Videos, "Video01Icon", &videos, cx)))
            }
            Row::Song(i) => {
                let list =
                    if self.cat == Cat::Songs { self.song_list() } else { self.video_list() };
                let Some(song) = list.get(i).cloned() else { return div().into_any_element() };
                pad(div()
                    .when(i == 0, |d| d.pt_4())
                    .child(self.song("result", i, &song, false, cx)))
            }
            Row::Grid(r) => pad(div().when(r == 0, |d| d.pt_4()).child(cards::grid_row(
                "search-card",
                &self.cards,
                r,
                self.cols,
                cx,
            ))),
            Row::End => div().h_10().into_any_element(),
        }
    }
}

impl Render for SearchPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let bg = cx.theme().background;
        let cols = cards::columns(Self::content_w(window));
        self.wide = window.viewport_size().width >= px(1024.);
        if cols != self.cols {
            self.cols = cols;
            self.layout();
        }
        if let Some(b) = self.list.bounds_for_item(0) {
            self.head_h = b.size.height;
        }
        if let Some(b) = self.list.bounds_for_item(1).filter(|_| !self.stuck) {
            self.field_h = b.size.height;
        }
        let off = -self.list.scroll_px_offset_for_scrollbar().y;
        self.stuck = self.head_h > px(0.) && off >= self.head_h;
        // Its background fades in as it pins and out as it lets go (`transition-colors`).
        let ease = motion::hover_curve();
        self.fill = motion::follow(
            "search-pin",
            self.stuck,
            Duration::from_millis(200),
            ease,
            false,
            window,
            cx,
        );

        let art = self.wash_art(window, cx);
        let at_top = self.list.clone();
        // Behind the list, scrolled with it.
        let backdrop = canvas(
            |_, _, _| {},
            move |b, _, window, _| {
                let top = b.origin.y + at_top.scroll_px_offset_for_scrollbar().y;
                let at = Bounds::new(point(b.origin.x, top), size(b.size.width, px(WASH_H)));
                let shown = at.bottom() > b.origin.y;
                if shown {
                    room::stretch(window, b, at, art.clone());
                }
                super::hover::BACKDROP.set(if shown { vec![(art, at)] } else { Vec::new() });
            },
        )
        .absolute()
        .size_full();

        let pinned = self.stuck.then(|| {
            // Under it, a short fade instead of a rule.
            let fade = linear_gradient(
                180.,
                linear_color_stop(bg, 0.),
                linear_color_stop(bg.opacity(0.), 1.),
            );
            div()
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .child(self.field(cx))
                .child(div().absolute().left_0().right_0().top(relative(1.)).h_5().bg(fade))
        });
        div()
            .size_full()
            .relative()
            .child(backdrop)
            .child(
                list(
                    self.list.clone(),
                    cx.processor(|this, ix, window, cx| this.row(ix, window, cx)),
                )
                .size_full(),
            )
            .children(pinned)
    }
}

/// The wash behind the title for a page `width` wide, as one opaque picture over `bg`: the primary
/// as `radial-gradient(90% 75% at 10% 0%, primary 0%, transparent 70%)` at 18%, under
/// `from-transparent to-background` downwards. Small: nothing in it is sharp.
fn wash(bg: Rgba, primary: Rgba, width: f32) -> Arc<RenderImage> {
    const W: u32 = 96;
    let h = ((W as f32 * WASH_H / width).round() as u32).clamp(12, 96);
    let rgb = |c: Rgba| [c.r * 255., c.g * 255., c.b * 255.];
    let (back, prim) = (rgb(bg), rgb(primary));
    room::render(W, h, |i| {
        let x = ((i as u32 % W) as f32 + 0.5) / W as f32 * width;
        let y = ((i as u32 / W) as f32 + 0.5) / h as f32 * WASH_H;
        let mut c = back;
        let d = ((x - 0.1 * width) / (0.9 * width)).hypot(y / (0.75 * WASH_H));
        room::over(&mut c, prim, 0.18 * (1. - d / 0.7).max(0.));
        room::over(&mut c, back, y / WASH_H);
        [c[0], c[1], c[2], 255.]
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_wash_is_primary_at_the_top_left_and_background_at_its_foot() {
        let (bg, primary) =
            (Rgba { r: 0., g: 0., b: 0., a: 1. }, Rgba { r: 1., g: 0., b: 0., a: 1. });
        let art = wash(bg, primary, 1024.);
        let s = art.size(0);
        let b = art.as_bytes(0).unwrap();
        let at = |x: u32, y: u32| &b[((y * s.width.0 as u32 + x) * 4) as usize..][..4];
        // BGRA: red near the top left, nothing left at the bottom row.
        assert!(at(9, 0)[2] > 30, "{:?}", at(9, 0));
        assert!(at(9, s.height.0 as u32 - 1)[2] < 4);
        assert!(at(95, 0)[2] < at(9, 0)[2]);
    }
}
