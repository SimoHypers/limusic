//! Search (`routes/search/+page.svelte`, `TopResult.svelte`): the title on the primary's wash, the
//! field pinned to the top once the title has scrolled away, the category chips, and the results:
//! on All the top result beside the first songs, then shelves of albums and artists, the videos
//! and the playlists; each category on its own as a list or a card grid. Under the field as you
//! type, YouTube's own suggestions (`SearchSuggest.svelte`); under an empty field, the recent
//! searches and Moods & Genres.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use gpui::{
    anchored, canvas, deferred, div, img, linear_color_stop, linear_gradient, list, point,
    prelude::*, px, relative, size, Anchor, AnyElement, App, Bounds, Context, Corners, Div, Entity,
    FontWeight, ImageSource, ListAlignment, ListState, MouseButton, ObjectFit, Pixels, RenderImage,
    Rgba, ScrollHandle, SharedString, SharedUri, Task, Window,
};
use gpui_component::button::ButtonVariants as _;
use gpui_component::input::{Enter, Escape, Input, InputEvent, InputState, MoveDown, MoveUp};
use gpui_component::menu::{ContextMenuExt as _, DropdownMenu as _};
use gpui_component::skeleton::Skeleton;
use gpui_component::{ActiveTheme as _, Icon, Sizable as _};
use innertube::models::browse::{Mood, MoodSection, SearchResults, SearchSuggestions};
use innertube::{BrowseItem, SongItem};
use limusic_core::state::AppState;

use super::cards::{self, as_song, More};
use super::hover::{self, Draw, Look};
use super::nav::{self, fetch, Page};
use super::tracks::{track_row, From, Hi, RowOpts};
use super::widgets::{
    button, cover, cover_src, error_state, explicit_mark, ghost, icon, icon_button, thumb,
};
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

    /// How `/search?cat=` spells it (the web UI's `Cat`).
    fn key(self) -> &'static str {
        match self {
            Cat::All => "all",
            Cat::Songs => "songs",
            Cat::Videos => "videos",
            Cat::Albums => "albums",
            Cat::Artists => "artists",
            Cat::Playlists => "playlists",
        }
    }

    fn from_key(key: &str) -> Cat {
        CATS.iter().map(|(c, _)| *c).find(|c| c.key() == key).unwrap_or(Cat::All)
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
    /// Under an empty field: the recent searches, then Moods & Genres (a skeleton while they load,
    /// then each section's tiles a row at a time, its heading on its first row).
    Recent,
    MoodsLoading,
    Moods(usize, usize),
    End,
}

/// Where a search started from the field is kept, newest first (`personal.searches` in the web
/// UI, which keeps it in the webview's storage, out of reach here).
const RECENT_KEY: &str = "native_recent_searches";
const MAX_RECENT: usize = 10;
/// Each mood tile's cover and when it was fetched (`limusic:mood-art` in the web UI).
const ART_KEY: &str = "native_mood_art";
/// A category's first playlist changes over weeks: a cover is fetched again after a week.
const ART_TTL: u64 = 7 * 24 * 3600;
/// The browse id every Moods & Genres tile opens with its own `params`.
const MOODS_CATEGORY: &str = "FEmusic_moods_and_genres_category";

/// The three Moods & Genres sections, told apart by position: YouTube ends on Moods & moments, then
/// Genres; anything before is "For you", which only a signed-in account gets.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    ForYou,
    Moods,
    Genres,
}

impl Kind {
    fn of(i: usize, n: usize) -> Kind {
        if i + 1 == n {
            Kind::Genres
        } else if i + 2 == n {
            Kind::Moods
        } else {
            Kind::ForYou
        }
    }

    /// The narrowest a tile gets (`.mood-grid`'s `minmax`) and its height.
    fn min_w(self) -> f32 {
        [272., 216., 184.][self as usize]
    }

    fn height(self) -> f32 {
        [136., 112., 100.][self as usize]
    }

    fn mark(self) -> &'static str {
        ["StarAward02Icon", "SmileIcon", "GuitarIcon"][self as usize]
    }
}

/// The gap between mood tiles (`gap-3`).
const TILE_GAP: f32 = 12.;

/// How many tiles of `kind` go across `width`, as `repeat(auto-fill, minmax(min, 1fr))` fills it,
/// and how wide each is.
fn tile_grid(kind: Kind, width: f32) -> (usize, f32) {
    let cols = (((width + TILE_GAP) / (kind.min_w() + TILE_GAP)).floor() as usize).max(1);
    (cols, (width - TILE_GAP * (cols - 1) as f32) / cols as f32)
}

/// The typeahead under the field: what YouTube suggests for `query`, the row the arrow keys are on.
#[derive(Default)]
struct Suggest {
    query: String,
    loading: bool,
    found: SearchSuggestions,
    active: Option<usize>,
}

impl Suggest {
    fn len(&self) -> usize {
        self.found.items.len() + self.found.queries.len()
    }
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
    /// The results' width last laid out, which the mood tiles are cut to.
    width: f32,
    recent: Vec<String>,
    /// Moods & Genres: none until asked for, which waits for the page to show without a search.
    moods: Option<Vec<MoodSection>>,
    moods_asked: bool,
    /// Each tile's cover (by its `params`) and when it was fetched.
    art: HashMap<String, (String, u64)>,
    /// The Moods and Genres tiles' baked pictures, by `params`, under the key they were baked from.
    tiles: HashMap<String, (u64, Rc<TileBake>, Arc<RenderImage>)>,
    /// The typeahead, open while it is `Some`; the wait before it asks.
    suggest: Option<Suggest>,
    _debounce: Option<Task<()>>,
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
                InputEvent::Change if input.read(cx).value().is_empty() => {
                    this.close_suggest();
                    this.clear(cx)
                }
                InputEvent::Change => {
                    let typed = input.read(cx).value().trim().to_owned();
                    this.typed(typed, cx);
                    cx.notify()
                }
                // Clicking anywhere else moves the focus away, which is when the panel goes.
                InputEvent::Blur if this.suggest.is_some() => {
                    this.close_suggest();
                    cx.notify()
                }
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
        let recent = state.db.get_setting(RECENT_KEY).and_then(|v| serde_json::from_str(&v).ok());
        let art = state.db.get_setting(ART_KEY).and_then(|v| serde_json::from_str(&v).ok());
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
            width: 0.,
            recent: recent.unwrap_or_default(),
            moods: None,
            moods_asked: false,
            art: art.unwrap_or_default(),
            tiles: HashMap::new(),
            suggest: None,
            _debounce: None,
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

    /// A submitted search, on an entry of its own in the way back: Back returns to the previous
    /// search rather than to browse, as the web's `goto('/search?q=..')` leaves it.
    pub(super) fn search(&mut self, cx: &mut Context<Self>) {
        let query = self.input.read(cx).value().trim().to_owned();
        if query.is_empty() {
            return;
        }
        self.latest = query.clone();
        nav::push_search(nav::SearchRoute { query: query.clone(), cat: self.cat.key() }, cx);
        self.start(query, cx);
    }

    /// The three searches the web's page runs at once: the unfiltered one (the one that goes to the
    /// account's history, #203), and songs and videos filtered, which may fail on their own.
    fn start(&mut self, query: String, cx: &mut Context<Self>) {
        self.close_suggest();
        self.note_recent(&query);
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

    /// The field emptied by hand or by its X: back to the empty page as an entry of its own, the
    /// last query forgotten, as the web's `clearSearch` and its `goto('/search')` leave it.
    fn clear(&mut self, cx: &mut Context<Self>) {
        nav::clear_search(cx);
        self.wipe(cx);
    }

    /// The empty page, without touching the way back: a history entry that holds no search lands
    /// here. A search still in flight lands nowhere.
    fn wipe(&mut self, cx: &mut Context<Self>) {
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

    /// Show what the search entry just landed on holds (`afterNavigate` on the web): the query and
    /// the tab it was on, run again unless it is the one already on screen, and browse for an empty
    /// entry.
    pub(super) fn restore(
        &mut self,
        route: Option<nav::SearchRoute>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(route) = route else {
            if !self.input.read(cx).value().is_empty() {
                self.input.update(cx, |s, cx| s.set_value("", window, cx));
            }
            self.wipe(cx);
            return;
        };
        self.cat = Cat::from_key(route.cat);
        // `latest` is what the web compares a landing URL's query with: the same query only moves
        // the tab, a different one runs again.
        if self.latest == route.query {
            // The tab may have moved; a search still in flight loads its own when it lands.
            if !self.searching {
                self.load_cards(cx);
            }
            self.layout();
            cx.notify();
            return;
        }
        self.input.update(cx, |s, cx| s.set_value(route.query.clone(), window, cx));
        self.start(route.query, cx);
    }

    /// The field's text changed by hand: the typeahead opens from two characters, and asks once
    /// typing has paused for 300 ms. Its rows clear as soon as the text moves on, or the old ones
    /// read as the answer for the whole wait.
    fn typed(&mut self, query: String, cx: &mut Context<Self>) {
        if query.chars().count() < 2 {
            self.close_suggest();
            return;
        }
        let s = self.suggest.get_or_insert_with(Suggest::default);
        if s.query == query {
            return;
        }
        *s = Suggest { query: query.clone(), loading: true, ..Suggest::default() };
        let st = self.state.clone();
        self._debounce = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(300)).await;
            let want = query.clone();
            let job = async move {
                let client = st.clients.get(innertube::METADATA_CLIENT)?;
                st.it.search_suggestions(client, &query).await.ok()
            };
            let _ = this.update(cx, |_, cx| {
                fetch(cx, job, move |this: &mut Self, got, cx| {
                    let Some(s) = this.suggest.as_mut().filter(|s| s.query == want) else { return };
                    s.loading = false;
                    s.found = got.unwrap_or_default();
                    cx.notify();
                })
            });
        }));
    }

    fn close_suggest(&mut self) {
        self.suggest = None;
        self._debounce = None;
    }

    /// The arrow keys walk the panel's rows, items first and then the completions, and wrap.
    fn step(&mut self, down: bool, cx: &mut Context<Self>) -> bool {
        let Some(s) = self.suggest.as_mut().filter(|s| s.len() > 0) else { return false };
        let n = s.len();
        s.active = Some(match (s.active, down) {
            (None, true) => 0,
            (None, false) => n - 1,
            (Some(i), true) => (i + 1) % n,
            (Some(i), false) => (i + n - 1) % n,
        });
        cx.notify();
        true
    }

    /// A suggested item: a song plays, anything else opens its page; what was typed is a search
    /// made all the same.
    fn take_item(&mut self, item: &BrowseItem, cx: &mut Context<Self>) {
        let typed = self.input.read(cx).value().trim().to_owned();
        self.close_suggest();
        self.note_recent(&typed);
        cx.notify();
        cards::open_item(item, cx);
    }

    /// A completion runs as if it had been typed.
    fn take_query(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |s, cx| s.set_value(text, window, cx));
        self.search(cx);
    }

    /// The highlighted row, as Enter takes it. False with none, and Enter is the field's search.
    fn take_active(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(s) = &self.suggest else { return false };
        let Some(i) = s.active else { return false };
        let items = s.found.items.len();
        if let Some(item) = s.found.items.get(i).cloned() {
            self.take_item(&item, cx);
        } else if let Some(q) = s.found.queries.get(i - items) {
            let text = q.text.clone();
            self.take_query(text, window, cx);
        }
        true
    }

    fn note_recent(&mut self, query: &str) {
        if note(&mut self.recent, query) {
            self.save_recent();
        }
    }

    fn save_recent(&self) {
        let v = serde_json::to_string(&self.recent).unwrap_or_default();
        self.state.db.set_setting(RECENT_KEY, &v);
    }

    fn forget(&mut self, query: &str, cx: &mut Context<Self>) {
        self.recent.retain(|q| q != query);
        self.save_recent();
        self.layout();
        cx.notify();
    }

    fn clear_recent(&mut self, cx: &mut Context<Self>) {
        self.recent.clear();
        self.save_recent();
        self.layout();
        cx.notify();
    }

    /// Moods & Genres, asked for once the page shows with nothing searched. A failure leaves no
    /// tiles; the recent searches still show.
    fn load_moods(&mut self, cx: &mut Context<Self>) {
        self.moods_asked = true;
        let st = self.state.clone();
        let job = async move {
            let client = st.clients.get(innertube::METADATA_CLIENT)?;
            st.it.moods(client).await.ok()
        };
        fetch(cx, job, |this, got, cx| {
            this.moods = Some(got.unwrap_or_default());
            this.layout();
            this.load_art(0, cx);
            cx.notify();
        });
    }

    /// Covers for section `sec`'s tiles that have none or a stale one, then the next section's, so
    /// the ones on screen land first. YouTube draws the tiles without art: each cover is the first
    /// playlist in that tile's category, six asked at a time. One that fails keeps its tint.
    fn load_art(&mut self, sec: usize, cx: &mut Context<Self>) {
        let Some(section) = self.moods.as_ref().and_then(|m| m.get(sec)) else {
            // Done: whatever YouTube no longer lists ages out of the store.
            let now = limusic_core::db::now_secs() as u64;
            self.art.retain(|_, (_, at)| now.saturating_sub(*at) <= ART_TTL);
            let v = serde_json::to_string(&self.art).unwrap_or_default();
            self.state.db.set_setting(ART_KEY, &v);
            return;
        };
        let now = limusic_core::db::now_secs() as u64;
        let due: Vec<String> = section
            .items
            .iter()
            .map(|m| m.params.clone())
            .filter(|p| self.art.get(p).is_none_or(|(_, at)| now.saturating_sub(*at) > ART_TTL))
            .collect();
        if due.is_empty() {
            return self.load_art(sec + 1, cx);
        }
        let st = self.state.clone();
        let job = async move {
            let mut got = Vec::new();
            for chunk in due.chunks(6) {
                let mut set = tokio::task::JoinSet::new();
                for p in chunk.iter().cloned() {
                    let st = st.clone();
                    set.spawn(async move {
                        let client = st.clients.get(innertube::METADATA_CLIENT)?;
                        let items =
                            st.it.browse_grid(client, MOODS_CATEGORY, Some(&p)).await.ok()?;
                        Some((p, items.into_iter().find_map(|i| i.thumbnail)?))
                    });
                }
                while let Some(r) = set.join_next().await {
                    got.extend(r.ok().flatten());
                }
            }
            got
        };
        fetch(cx, job, move |this, got, cx| {
            for (p, url) in got {
                this.art.insert(p, (url, now));
            }
            cx.notify();
            this.load_art(sec + 1, cx);
        });
    }

    fn pick(&mut self, cat: Cat, cx: &mut Context<Self>) {
        self.cat = cat;
        // A chip or a See all is a search of its own on the way back (`pickCat`'s goto), on the
        // query last submitted: the chips show while one is still in flight.
        let query =
            if self.latest.is_empty() { self.searched.clone() } else { self.latest.clone() };
        if !query.is_empty() {
            nav::push_search(nav::SearchRoute { query, cat: cat.key() }, cx);
        }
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
            None if self.browsing() => {
                if !self.recent.is_empty() {
                    rows.push(Row::Recent);
                }
                match &self.moods {
                    None => rows.push(Row::MoodsLoading),
                    Some(m) => {
                        for (s, sec) in m.iter().enumerate() {
                            let (cols, _) = tile_grid(Kind::of(s, m.len()), self.width);
                            rows.extend(
                                (0..sec.items.len().div_ceil(cols)).map(|r| Row::Moods(s, r)),
                            );
                        }
                        if m.is_empty() && self.recent.is_empty() {
                            rows.push(Row::Body);
                        }
                    }
                }
            }
            _ => rows.push(Row::Body),
        }
        rows.push(Row::End);
        if rows != self.rows {
            self.rows = rows;
            self.list.reset(self.rows.len());
        }
    }

    /// Nothing searched: the page under an empty field.
    fn browsing(&self) -> bool {
        self.found.is_none() && !self.searching && self.error.is_none()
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
    fn field(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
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
                div()
                    .id("search-field")
                    .relative()
                    .max_w(px(672.))
                    // Ahead of the field's own bindings, while the panel is open: the arrows walk
                    // its rows, Enter takes the highlighted one, Escape closes it.
                    .capture_action(cx.listener(|this, _: &MoveDown, _, cx| {
                        if this.step(true, cx) {
                            cx.stop_propagation();
                        }
                    }))
                    .capture_action(cx.listener(|this, _: &MoveUp, _, cx| {
                        if this.step(false, cx) {
                            cx.stop_propagation();
                        }
                    }))
                    .capture_action(cx.listener(|this, _: &Enter, window, cx| {
                        if this.take_active(window, cx) {
                            cx.stop_propagation();
                        }
                    }))
                    .capture_action(cx.listener(|this, _: &Escape, _, cx| {
                        if this.suggest.is_some() {
                            this.close_suggest();
                            cx.notify();
                            cx.stop_propagation();
                        }
                    }))
                    .children(self.suggest.as_ref().map(|s| self.panel(s, window, cx)))
                    .child(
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

    /// The typeahead's panel under the field (`SearchSuggest.svelte`): a few matching songs, artists
    /// and albums, then completions, then "All results". Drawn above the page; rows act on press,
    /// before the field's blur could close the panel under them.
    fn panel(&self, s: &Suggest, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, border, pop, fg) =
            (theme.muted_foreground, theme.border, theme.popover, theme.foreground);
        let (accent, muted_bg) = (theme.accent, theme.muted);
        let width = Self::content_w(window).min(672.);
        // `accent` is the accent at a tenth: the web's `bg-accent/60` for the arrow keys' row and
        // `bg-accent/40` under the pointer.
        let active = s.active;
        let lit =
            move |i: usize, t: f32| accent.opacity(if active == Some(i) { 6. } else { 4. * t });
        let this = cx.entity().downgrade();
        let mut rows: Vec<AnyElement> = Vec::new();
        let items = &s.found.items;
        if s.loading && s.len() == 0 {
            let line = |w: f32, h: f32| Skeleton::new().h(px(h)).w(px(w)).rounded(px(4.));
            rows.extend((0..4).map(|_| {
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .px_3()
                    .py_2()
                    .child(Skeleton::new().size_10().rounded(theme::radius_md()))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(line(160., 12.))
                            .child(line(96., 10.)),
                    )
                    .into_any_element()
            }));
        } else if s.len() == 0 {
            rows.push(
                div()
                    .px_4()
                    .py_3()
                    .text_sm()
                    .text_color(muted)
                    .child(t("common.nothing_quick"))
                    .into_any_element(),
            );
        }
        for (i, item) in items.iter().enumerate() {
            let (take, menu_item, this) = (item.clone(), item.clone(), this.clone());
            let round = item.kind == "artist";
            let r = if round { px(20.) } else { theme::radius_md() };
            let meta = row_meta(item);
            let marked = item.explicit;
            let title = item.title.clone();
            let song = SongItem { thumbnail: item.thumbnail.clone(), ..Default::default() };
            let pic = cover(&song, 40., r, 400, cx);
            rows.push(
                motion::hovered(("suggest-item", i), move |h, _, cx| {
                    let row = div()
                        .id(("suggest-item", i))
                        .flex()
                        .items_center()
                        .gap_3()
                        .px_3()
                        .py_1p5()
                        .cursor_pointer()
                        .bg(lit(i, h.t))
                        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                            cx.stop_propagation();
                            let _ = this.update(cx, |this, cx| this.take_item(&take, cx));
                        })
                        .child(pic)
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .child(div().truncate().text_sm().child(title))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_1()
                                        .min_w_0()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .when(marked, |d| d.child(explicit_mark(12., muted)))
                                        .child(div().min_w_0().truncate().child(meta)),
                                ),
                        );
                    // A right-click opens the same menu the cards and rows do (SearchSuggest's
                    // hidden `ItemMenu`): the row is too small for its own ⋯.
                    h.track(row)
                        .context_menu(move |m, _, cx| cards::item_menu(m, &menu_item, cx))
                        .into_any_element()
                })
                .into_any_element(),
            );
        }
        for (j, q) in s.found.queries.iter().enumerate() {
            let i = items.len() + j;
            let (text, this) = (q.text.clone(), this.clone());
            let mark = if q.history { "HistoryIcon" } else { "Search01Icon" };
            let first = j == 0 && !items.is_empty();
            rows.push(
                motion::hovered(("suggest-query", j), move |h, _, _| {
                    let label = text.clone();
                    let row = div()
                        .id(("suggest-query", j))
                        .flex()
                        .items_center()
                        .gap_3()
                        .px_3()
                        .py_2()
                        .text_sm()
                        .cursor_pointer()
                        .bg(lit(i, h.t))
                        .when(first, |d| d.border_t_1().border_color(border))
                        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                            cx.stop_propagation();
                            let text = text.clone();
                            let _ = this.update(cx, |this, cx| this.take_query(text, window, cx));
                        })
                        .child(icon(mark).size_4().text_color(muted))
                        .child(div().min_w_0().truncate().child(label));
                    h.track(row).into_any_element()
                })
                .into_any_element(),
            );
        }
        let all = tf("common.all_results_for", &[("query", &s.query)]);
        let footer = motion::hovered("suggest-all", move |h, _, _| {
            let colour = motion::mix(muted, fg, h.t);
            let row = div()
                .id("suggest-all")
                .flex()
                .items_center()
                .gap_2()
                .px_3()
                .py_2()
                .border_t_1()
                .border_color(border)
                .bg(muted_bg.opacity(0.3))
                .cursor_pointer()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(colour)
                .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                    cx.stop_propagation();
                    let _ = this.update(cx, |this, cx| this.search(cx));
                })
                .child(icon("Search01Icon").size_3p5().text_color(colour))
                .child(all.clone());
            h.track(row).into_any_element()
        });
        div()
            .absolute()
            .top_full()
            .left_0()
            .child(deferred(
                anchored().child(
                    div()
                        .id("search-suggest")
                        .occlude()
                        .mt_2()
                        .w(px(width))
                        .overflow_hidden()
                        .rounded(theme::radius_xl())
                        .border_1()
                        .border_color(border)
                        .bg(pop)
                        .shadow_xl()
                        // The pointer takes over from the arrow keys, and never arms Enter: a row
                        // left lit on the way back to the field played instead of searching (#334).
                        .on_mouse_move(cx.listener(|this, _, _, cx| {
                            if let Some(s) = this.suggest.as_mut().filter(|s| s.active.is_some()) {
                                s.active = None;
                                cx.notify();
                            }
                        }))
                        .children(rows)
                        .child(footer),
                ),
            ))
            .into_any_element()
    }

    /// The recent searches (`RECENT_KEY`): each a chip that searches it again, with an X that
    /// forgets it, under a heading that clears them all.
    fn recent_row(&self, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let (muted, fg) = (theme.muted_foreground, theme.foreground);
        let clear = div()
            .id("recent-clear")
            .flex_none()
            .cursor_pointer()
            .text_xs()
            .font_weight(FontWeight::MEDIUM)
            .text_color(muted)
            .hover(move |s| s.text_color(fg))
            .on_click(cx.listener(|this, _, _, cx| this.clear_recent(cx)))
            .child(t("search.clear_recent"));
        let head = cards::heading(t("search.recent"), Some("Clock01Icon"), None, cx)
            .child(div().flex_1().min_w_6())
            .child(clear);
        let chips = self.recent.iter().enumerate().map(|(i, q)| {
            let (again, gone) = (q.clone(), q.clone());
            let forget = tf("search.forget", &[("query", q)]);
            div()
                .id(("recent", i))
                .flex()
                .items_center()
                .rounded_full()
                .bg(fg.opacity(0.05))
                .hover(move |s| s.bg(fg.opacity(0.1)))
                .text_sm()
                .child(
                    div()
                        .id(("recent-run", i))
                        .flex()
                        .items_center()
                        .gap_2()
                        .py_1p5()
                        .pl(px(14.))
                        .pr_1p5()
                        .cursor_pointer()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(fg.opacity(0.8))
                        .hover(move |s| s.text_color(fg))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.take_query(again.clone(), window, cx)
                        }))
                        .child(icon("Search01Icon").size_3p5().text_color(muted))
                        .child(q.clone()),
                )
                .child(
                    div()
                        .id(("recent-forget", i))
                        .mr_1()
                        .size_6()
                        .rounded_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .hover(move |s| s.bg(fg.opacity(0.1)))
                        .tooltip(move |window, cx| {
                            gpui_component::tooltip::Tooltip::new(forget.clone()).build(window, cx)
                        })
                        .on_click(cx.listener(move |this, _, _, cx| this.forget(&gone, cx)))
                        .child(icon("Cancel01Icon").size_3().text_color(muted)),
                )
        });
        div().child(head).child(div().flex().flex_wrap().gap_2().children(chips))
    }

    /// Row `r` of section `s`'s mood tiles; its first row carries the section's heading.
    fn mood_row(&mut self, s: usize, r: usize, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let Some(moods) = &self.moods else { return div() };
        let kind = Kind::of(s, moods.len());
        let sec = &moods[s];
        let (cols, w) = tile_grid(kind, self.width);
        let start = (r * cols).min(sec.items.len());
        let items: Vec<Mood> = sec.items[start..(start + cols).min(sec.items.len())].to_vec();
        let head = (r == 0).then(|| cards::heading(sec.title.clone(), Some(kind.mark()), None, cx));
        let tiles: Vec<AnyElement> = items
            .iter()
            .zip(start..)
            .map(|(m, i)| {
                let (bake, art) = self.tile_art(m, kind, window, cx).unzip();
                let uri = (kind == Kind::ForYou)
                    .then(|| self.art.get(&m.params).map(|(u, _)| SharedUri::from(thumb(u, 400))))
                    .flatten();
                let name = format!("mood-{s}-{i}");
                let key: gpui::ElementId = SharedString::from(name.clone()).into();
                let (copy, rest, u) = (m.clone(), art.clone(), uri.clone());
                // The copy moves as the web's tile does under the pointer: the record turns once
                // in 5 s for as long as it stays (and is back at rest when it goes), the sleeve
                // straightens from 16 to 6 degrees as it rises 6 px, For you's cover grows to 106%.
                let draw: Draw = Rc::new(move |look, window, cx| {
                    let still = motion::still(cx);
                    let at = match (&bake, kind) {
                        (Some(b), Kind::Moods) => {
                            let turn = look.since.filter(|_| !still).map(|since| {
                                window.request_animation_frame();
                                since.elapsed().as_secs_f32() * 72. % 360.
                            });
                            moving(&name, turn, window, |v| b.at(v))
                        }
                        (Some(b), Kind::Genres) => {
                            let lift = (look.zoom > 0. && !still).then_some(look.zoom);
                            moving(&name, lift, window, |v| b.at(v))
                        }
                        _ => None,
                    };
                    let zoom = if still { 1. } else { 1. + 0.06 * look.zoom };
                    let cover = decoded(&u, window, cx).map(|art| (art, zoom));
                    let pic = at.or_else(|| rest.clone());
                    tile(&copy, kind, w, look.t, pic, cover, cx).into_any_element()
                });
                let open = m.clone();
                let cover = decoded(&uri, window, cx).map(|art| (art, 1.));
                hover::report(
                    tile(m, kind, w, Look::REST.t, art, cover, cx).id(key.clone()).cursor_pointer(),
                    key,
                    draw,
                )
                .on_click(move |_, _, cx| {
                    let page = Page::Grid {
                        id: MOODS_CATEGORY.into(),
                        params: Some(open.params.clone()),
                        title: open.title.clone(),
                    };
                    nav::go(page, cx)
                })
                .into_any_element()
            })
            .collect();
        // Sections stand 40px apart (`gap-10`), rows of tiles 12px.
        let top = if r > 0 {
            TILE_GAP
        } else if s > 0 || !self.recent.is_empty() {
            40.
        } else {
            16.
        };
        div()
            .w_full()
            .px_6()
            .pt(px(top))
            .children(head)
            .child(div().flex().gap(px(TILE_GAP)).children(tiles))
    }

    /// A Moods or Genres tile's picture, baked once its cover has loaded (or without one), again
    /// when the theme's colours change. For you draws its cover as an image and needs none.
    fn tile_art(
        &mut self,
        m: &Mood,
        kind: Kind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<(Rc<TileBake>, Arc<RenderImage>)> {
        if kind == Kind::ForYou {
            return None;
        }
        let src =
            self.art.get(&m.params).map(|(u, _)| ImageSource::from(SharedUri::from(thumb(u, 200))));
        // Still loading: whatever was baked before stands in.
        let cover = motion::resolve(&src, window, cx);
        let card = theme::extra(cx).card;
        let theme = cx.theme();
        let mood = hex(&m.color).unwrap_or(theme.primary.to_rgb());
        let bg = card.blend(gpui::Hsla::from(mood).opacity(0.14)).to_rgb();
        let ring = theme.foreground.to_rgb();
        let scale = window.scale_factor();
        let radius = f32::from(theme::radius_lg());
        let loaded = matches!(cover, Some(Some(_)));
        let key = motion::hash((
            &m.params,
            loaded,
            [bg, ring, mood].map(|c| [c.r, c.g, c.b].map(f32::to_bits)),
            scale.to_bits(),
            radius.to_bits(),
        ));
        if let Some((k, bake, art)) = self.tiles.get(&m.params) {
            if *k == key || cover.is_none() {
                return Some((bake.clone(), art.clone()));
            }
        }
        let side = if kind == Kind::Moods { DISC_R * 2. } else { SLEEVE_HALF * 2. };
        let n = (side * scale).round() as u32;
        let px = cover.flatten().and_then(|c| room::rgba(&c)).map(|c| square(&c, n));
        let h = kind.height();
        let bake = Rc::new(TileBake { kind, px, n, mood, bg, ring, h, radius, scale });
        let art = bake.at(0.);
        if let Some((_, _, old)) =
            self.tiles.insert(m.params.clone(), (key, bake.clone(), art.clone()))
        {
            self.retire(old, window);
        }
        Some((bake, art))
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
            move |_, cx| cards::play_song(play.clone(), cx),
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
                    // The subtitle line carries the explicit mark in front of it, and the line
                    // shows for the mark alone on a track whose subtitle is empty.
                    .when(!subtitle.is_empty() || item.explicit, |d| {
                        d.child(
                            div()
                                .mt_2()
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .text_sm()
                                .text_color(muted)
                                .when(item.explicit, |d| d.child(explicit_mark(14., muted)))
                                .when(!subtitle.is_empty(), |d| {
                                    d.child(div().min_w_0().truncate().child(subtitle))
                                }),
                        )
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
            Row::Field => self.field(window, cx).into_any_element(),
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
            Row::Recent => pad(div().pt_4().child(self.recent_row(cx))),
            Row::MoodsLoading => {
                let (cols, w) = tile_grid(Kind::Moods, self.width);
                let top = if self.recent.is_empty() { 16. } else { 40. };
                pad(div()
                    .pt(px(top))
                    .child(Skeleton::new().mb_4().h_6().w(px(176.)).rounded(px(4.)))
                    .children((0..2).map(|r| {
                        div().flex().gap(px(TILE_GAP)).when(r > 0, |d| d.pt(px(TILE_GAP))).children(
                            (0..cols).map(|_| {
                                Skeleton::new().w(px(w)).h(px(112.)).rounded(theme::radius_2xl())
                            }),
                        )
                    })))
            }
            Row::Moods(s, r) => self.mood_row(s, r, window, cx).into_any_element(),
            Row::End => div().h_10().into_any_element(),
        }
    }
}

/// A mood tile (`.mood` in layout.css) `w` wide: YouTube's colour for it mixed into the card so the
/// name stays legible on every theme, the name top left, and its cover fading into the card on the
/// right: a panel and the app's mark for For you, a record half off the edge for Moods & moments, a
/// tilted sleeve lit from behind for Genres (`art`, baked). `t` lights its border in the tile's
/// colour. The web spins the record and straightens the sleeve under the pointer; here nothing in a
/// page moves on hover (D25), the border carries it.
fn tile(
    m: &Mood,
    kind: Kind,
    w: f32,
    t: f32,
    art: Option<Arc<RenderImage>>,
    cover: Option<(Arc<RenderImage>, f32)>,
    cx: &App,
) -> Div {
    static ICON: LazyLock<Arc<gpui::Image>> = LazyLock::new(|| {
        Arc::new(gpui::Image::from_bytes(
            gpui::ImageFormat::Png,
            include_bytes!("../../../src-tauri/icons/64x64.png").to_vec(),
        ))
    });
    let theme = cx.theme();
    let (fg, back) = (theme.foreground, theme.background);
    let mood: gpui::Hsla = hex(&m.color).map(Into::into).unwrap_or(theme.primary);
    let bg = theme::extra(cx).card.blend(mood.opacity(0.14));
    let h = kind.height();
    // `calc(var(--radius) * 2 + 0.375rem)`, and the same less the border inside it.
    let r = theme::radius_lg() * 2. + px(6.);
    let (size, share) = match kind {
        Kind::ForYou => (20., 0.58),
        Kind::Moods => (17., 0.58),
        Kind::Genres => (15.6, 0.62),
    };
    let name = div()
        .max_w(relative(share))
        .font_family(theme::heading())
        .font_weight(FontWeight::BOLD)
        .text_size(px(size))
        .line_height(px(size * 1.15))
        .text_color(fg)
        .when(kind == Kind::Genres, |d| {
            d.flex()
                .items_start()
                .gap_2()
                .child(div().mt(px(size * 0.32)).size_2().flex_none().rounded_full().bg(mood))
        })
        .child(div().min_w_0().child(m.title.clone()));
    let foot = match kind {
        Kind::ForYou => Some(
            div()
                .size(px(30.))
                .rounded_full()
                .bg(back.opacity(0.7))
                .border_1()
                .border_color(mood.opacity(0.5))
                .flex()
                .items_center()
                .justify_center()
                .child(img(ImageSource::Image(ICON.clone())).size(px(18.))),
        ),
        Kind::Moods => Some(div().w(px(28.)).h(px(5.)).rounded_full().bg(mood)),
        Kind::Genres => None,
    };
    // For you's cover, the right 58% of the tile to its outer edge, its right corners the tile's,
    // `zoom` times its size inside that frame (the hover's 106%, D25: no element grows).
    let panel = cover.map(|(art, zoom)| {
        let pw = (w - 2.) * 0.58 + 1.;
        let pic = canvas(
            |_, _, _| {},
            move |frame, _, window, _| {
                let fit = ObjectFit::Cover.get_bounds(frame, art.size(0));
                let grown = Bounds::centered_at(fit.center(), fit.size.map(|d| d * zoom));
                let corners = Corners { top_right: r, bottom_right: r, ..Corners::default() };
                let _ = window.paint_image(frame, grown, corners, art.clone(), 0, false);
            },
        )
        .size_full();
        div().absolute().top_0().right_0().w(px(pw)).h(px(h)).child(pic).child(
            // `mask-image: linear-gradient(to right, transparent, #000 70%)`, over a flat card.
            div().absolute().top_0().left_0().size_full().bg(linear_gradient(
                90.,
                linear_color_stop(bg, 0.),
                linear_color_stop(bg.opacity(0.), 0.7),
            )),
        )
    });
    let baked = art.map(|art| {
        let aw = if kind == Kind::Moods { DISC_W } else { SLEEVE_W };
        canvas(|_, _, _| {}, move |b, _, window, _| room::stretch(window, b, b, art.clone()))
            .absolute()
            .top_0()
            .right_0()
            .w(px(aw))
            .h(px(h))
    });
    // Drawn last, over the pictures: GPUI places a child from the tile's outer edge, so a
    // picture at the right edge would cover the border.
    let border = div()
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .rounded(r)
        .border_1()
        .border_color(motion::mix(fg.opacity(0.07), mood.opacity(0.5), t));
    div()
        .relative()
        .flex_none()
        .w(px(w))
        .h(px(h))
        .overflow_hidden()
        .rounded(r)
        .bg(bg)
        .children(panel)
        .children(baked)
        .child(
            div()
                .relative()
                .size_full()
                .px(px(19.))
                .py(px(17.))
                .flex()
                .flex_col()
                .justify_between()
                .items_start()
                .child(name)
                .children(foot),
        )
        .child(border)
}

/// A cover from `uri` once it has loaded.
fn decoded(uri: &Option<SharedUri>, window: &mut Window, cx: &mut App) -> Option<Arc<RenderImage>> {
    let src = uri.clone().map(ImageSource::from);
    motion::resolve(&src, window, cx).flatten()
}

/// The width of the picture a Moods tile's record is baked into, and a Genres tile's sleeve and
/// glow: both sit at the tile's right edge, so neither depends on the tile's width.
const DISC_W: f32 = 96.;
const SLEEVE_W: f32 = 120.;

/// A picture `w` by `h` (the tile's height, from its outer edge) at `scale`, from straight RGBA at each point's
/// distance from the right edge (`x`) and from the top (`y`).
fn bake(w: f32, h: f32, scale: f32, pixel: impl Fn(f32, f32) -> [f32; 4]) -> Arc<RenderImage> {
    let (pw, ph) = ((w * scale).round() as u32, (h * scale).round() as u32);
    room::render(pw, ph, |i| {
        let x = w - ((i as u32 % pw) as f32 + 0.5) / scale;
        let y = ((i as u32 / pw) as f32 + 0.5) / scale;
        let [r, g, b, a] = pixel(x, y);
        [r * 255., g * 255., b * 255., a * 255.]
    })
}

/// How much of a pixel `d` px inside a shape's edge (negative: outside) the shape covers.
fn cover_of(d: f32, scale: f32) -> f32 {
    (d * scale + 0.5).clamp(0., 1.)
}

/// A cover resampled to an `n` px square for `room::sample`.
fn square(cover: &image::RgbaImage, n: u32) -> Vec<f32> {
    room::floats(&image::imageops::resize(cover, n, n, image::imageops::FilterType::Triangle))
}

/// The record's radius, and half the sleeve's side.
const DISC_R: f32 = 60.;
const SLEEVE_HALF: f32 = 42.;

/// What a Moods or Genres tile's picture is baked from, kept to bake it again as it moves: its
/// cover resampled to an `n` px square, the tile's colour, its card, the ring's colour, its height
/// inside the border, the theme's radius, the window's scale.
struct TileBake {
    kind: Kind,
    px: Option<Vec<f32>>,
    n: u32,
    mood: Rgba,
    bg: Rgba,
    ring: Rgba,
    h: f32,
    radius: f32,
    scale: f32,
}

impl TileBake {
    /// The picture with the record turned `v` degrees, or the sleeve `v` of the way up (0: rest).
    fn at(&self, v: f32) -> Arc<RenderImage> {
        if self.kind == Kind::Moods {
            disc(self, v)
        } else {
            sleeve(self, v)
        }
    }
}

thread_local! {
    /// The frames the moving tiles show now (by tile, with what each was baked at), and frames
    /// no longer shown, dropped once no frame on screen can still hold them.
    static MOVING: RefCell<Vec<(String, f32, Arc<RenderImage>)>> = const { RefCell::new(Vec::new()) };
    static SPENT: RefCell<Vec<(Instant, Arc<RenderImage>)>> = const { RefCell::new(Vec::new()) };
}

/// Tile `key`'s picture baked at `v`, the one from last frame when `v` has not changed; `None`
/// puts the tile back at rest (its resting picture is the page's) and lets its last frame go.
fn moving(
    key: &str,
    v: Option<f32>,
    window: &mut Window,
    bake: impl FnOnce(f32) -> Arc<RenderImage>,
) -> Option<Arc<RenderImage>> {
    // A frame is gone from the screen a frame after it was last drawn; 100 ms is several.
    SPENT.with_borrow_mut(|s| {
        s.retain(|(at, art)| {
            let keep = at.elapsed() < Duration::from_millis(100);
            if !keep {
                let _ = window.drop_image(art.clone());
            }
            keep
        })
    });
    MOVING.with_borrow_mut(|m| {
        let i = m.iter().position(|e| e.0 == key);
        if let (Some(i), Some(v)) = (i, v) {
            if m[i].1 == v {
                return Some(m[i].2.clone());
            }
        }
        if let Some(i) = i {
            let (_, _, old) = m.remove(i);
            SPENT.with_borrow_mut(|s| s.push((Instant::now(), old)));
        }
        let v = v?;
        let art = bake(v);
        m.push((key.to_owned(), v, art.clone()));
        Some(art)
    })
}

/// Moods & moments: the cover as a record 120 px across, its centre 32 px in from the tile's right
/// edge, fading in from the left (`linear-gradient(to right, transparent, #000 60%)`), with a
/// spindle hole in the tile's colour ringed in the foreground at 12%, the cover turned `turn`
/// degrees under the fade. No cover: the tile's colour at 45%.
fn disc(b: &TileBake, turn: f32) -> Arc<RenderImage> {
    const R: f32 = DISC_R;
    let TileBake { mood, bg, ring, h, radius, scale, n, .. } = *b;
    let (sin, cos) = turn.to_radians().sin_cos();
    bake(DISC_W, h, scale, |x, y| {
        // From the disc's centre (32 px inside the border), x growing leftwards.
        let (dx, dy) = (x - 33., y - h / 2.);
        let d = dx.hypot(dy);
        let shown = cover_of(R - d, scale);
        if shown <= 0. {
            return [0.; 4];
        }
        let fade = (((R - dx) / (2. * R)) / 0.6).clamp(0., 1.);
        let mut c = [mood.r, mood.g, mood.b];
        let mut a = 0.45;
        if let Some(px) = &b.px {
            // Into the turned record's frame (CSS turns clockwise, y down).
            let (sx, sy) = (-dx, dy);
            let (u, v) = (sx * cos + sy * sin, -sx * sin + sy * cos);
            let at = |v: f32| (v + R) * scale - 0.5;
            c = room::sample(px, n as usize, at(u), at(v)).map(|v| v / 255.);
            a = 1.;
        }
        // The ring (3 px around the 16 px hole), then the hole.
        let ring_a = 0.12 * cover_of(11. - d, scale);
        c = mix3(c, [ring.r, ring.g, ring.b], ring_a);
        let hole = cover_of(8. - d, scale);
        c = mix3(c, [bg.r, bg.g, bg.b], hole);
        a += (1. - a) * hole.max(ring_a);
        let a = a * fade * shown * corners(x, y, h, radius, scale);
        [c[0], c[1], c[2], a]
    })
}

/// Genres: the cover as an 84 px sleeve in the corner, 8 px past the right edge and 20 px past the
/// bottom, turned 16 degrees and fading out to its left (`linear-gradient(to left, #000 45%,
/// transparent)`), over the tile's colour glowing up from the corner behind it
/// (`radial-gradient(55% 95% at 100% 100%, mood 50%, transparent 75%)`, its width taken at a
/// 200 px tile). `lift` of the way to the hover's `rotate(6deg) translateY(-0.375rem)`. The tile's
/// rounded bottom right corner is cut out of it. No cover: the tile's colour at 45%.
fn sleeve(b: &TileBake, lift: f32) -> Arc<RenderImage> {
    const HALF: f32 = SLEEVE_HALF;
    let TileBake { mood, h, radius, scale, n, .. } = *b;
    let rs = radius + 2.;
    let (sin, cos) = (16. - 10. * lift).to_radians().sin_cos();
    // The rise is along the turned sleeve's own up: its centre, 34 px in and 22 px up from inside
    // the border at rest.
    let (cx, cy) = (35. - 6. * lift * sin, h - 23. - 6. * lift * cos);
    bake(SLEEVE_W, h, scale, |x, y| {
        let clip = corners(x, y, h, radius, scale);
        let e = ((x - 1.) / 110.).hypot((h - 1. - y) / (0.95 * (h - 2.)));
        let glow = 0.5 * (1. - e / 0.75).max(0.);
        // Into the sleeve's own frame; screen x runs left here, so undo the turn with x flipped.
        let (dx, dy) = (cx - x, y - cy);
        let (u, v) = (dx * cos + dy * sin, -dx * sin + dy * cos);
        let (ux, uy) = ((u.abs() - (HALF - rs)).max(0.), (v.abs() - (HALF - rs)).max(0.));
        let inside = (u.abs() - (HALF - rs)).max(v.abs() - (HALF - rs)).min(0.);
        let sdf = ux.hypot(uy) + inside - rs;
        let shown = cover_of(-sdf, scale);
        let from_right = (HALF - u) / (2. * HALF);
        let fade = if from_right <= 0.45 { 1. } else { (1. - (from_right - 0.45) / 0.55).max(0.) };
        let (mut c, mut a) = ([mood.r, mood.g, mood.b], 0.45);
        if let Some(px) = &b.px {
            let at = |v: f32| (v + HALF) * scale - 0.5;
            c = room::sample(px, n as usize, at(u), at(v)).map(|v| v / 255.);
            a = 1.;
        }
        let sa = a * shown * fade;
        let out = sa + glow * (1. - sa);
        if out <= 0. {
            return [0.; 4];
        }
        let m = [mood.r, mood.g, mood.b];
        let rgb = [0, 1, 2].map(|i| (c[i] * sa + m[i] * glow * (1. - sa)) / out);
        [rgb[0], rgb[1], rgb[2], out * clip]
    })
}

/// The tile's rounded right corners cut out of a picture at its right edge: a tile clips its
/// children to a plain box.
fn corners(x: f32, y: f32, h: f32, radius: f32, scale: f32) -> f32 {
    let corner = radius * 2. + 6.;
    let (qx, qy) = ((corner - x).max(0.), (corner - y.min(h - y)).max(0.));
    cover_of(corner - qx.hypot(qy), scale)
}

fn mix3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [0, 1, 2].map(|i| a[i] + (b[i] - a[i]) * t)
}

/// YouTube's `#rrggbb` for a tile.
fn hex(s: &str) -> Option<Rgba> {
    let v = u32::from_str_radix(s.strip_prefix('#')?, 16).ok().filter(|_| s.len() == 7)?;
    Some(gpui::rgb(v))
}

/// A suggested item's second line (`rowMeta`): a song says so before its artist, anything else
/// shows its subtitle or what kind it is.
fn row_meta(i: &BrowseItem) -> String {
    let sub = i.subtitle.clone().filter(|s| !s.is_empty());
    match i.kind {
        "song" => [Some(t("common.song_singular")), sub]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" • "),
        "album" => sub.unwrap_or_else(|| t("common.album_singular")),
        "artist" => sub.unwrap_or_else(|| t("common.artist_singular")),
        "playlist" => sub.unwrap_or_else(|| t("common.playlist_singular")),
        _ => sub.unwrap_or_default(),
    }
}

/// `noteSearch`: `query` to the front of `list`, its runs of spaces collapsed, an earlier copy in
/// any case dropped, at most [`MAX_RECENT`]. False for a blank one.
fn note(list: &mut Vec<String>, query: &str) -> bool {
    let q = query.split_whitespace().collect::<Vec<_>>().join(" ");
    if q.is_empty() {
        return false;
    }
    let key = q.to_lowercase();
    list.retain(|s| s.to_lowercase() != key);
    list.insert(0, q);
    list.truncate(MAX_RECENT);
    true
}

impl Render for SearchPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let bg = cx.theme().background;
        let width = Self::content_w(window);
        // The pinned field says what it covers of the list.
        hover::uncover();
        let cols = cards::columns(width);
        self.wide = window.viewport_size().width >= px(1024.);
        let tiles = |w: f32| [Kind::ForYou, Kind::Moods, Kind::Genres].map(|k| tile_grid(k, w).0);
        if cols != self.cols || tiles(width) != tiles(self.width) {
            self.cols = cols;
            self.width = width;
            self.layout();
        }
        self.width = width;
        if self.browsing() && !self.moods_asked {
            self.load_moods(cx);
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
                    // The clip is the picture's own box, never the page: `stretch` draws one
                    // texel past the box so the atlas neighbour is cut, and with the page as the
                    // clip that texel row lands on screen as a strip across the results.
                    room::stretch(window, at.intersect(&b), at, art.clone());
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
                .child(
                    // Says where the list runs under the field, so no copy is drawn over it.
                    canvas(|b, _, _| hover::cover(b), |_, _, _, _| {})
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full(),
                )
                .child(self.field(window, cx))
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

    #[test]
    fn a_recent_search_moves_to_the_front_once_and_the_list_stays_short() {
        let mut list = Vec::new();
        assert!(!note(&mut list, "   "), "a blank query is not a search");
        note(&mut list, "radiohead");
        note(&mut list, "daft punk");
        note(&mut list, "  RadioHead ");
        assert_eq!(list, ["RadioHead", "daft punk"]);
        note(&mut list, "lo   fi  beats");
        assert_eq!(list[0], "lo fi beats");
        for i in 0..30 {
            note(&mut list, &format!("q{i}"));
        }
        assert_eq!((list.len(), list[0].as_str()), (MAX_RECENT, "q29"));
    }

    #[test]
    fn mood_sections_are_told_apart_from_the_end_and_fill_the_width() {
        assert!(Kind::of(0, 3) == Kind::ForYou && Kind::of(1, 3) == Kind::Moods);
        assert!(Kind::of(0, 2) == Kind::Moods && Kind::of(1, 2) == Kind::Genres);
        // minmax(13.5rem, 1fr) with a 12px gap.
        assert_eq!(tile_grid(Kind::Moods, 215.).0, 1);
        let (cols, w) = tile_grid(Kind::Moods, 900.);
        assert_eq!(cols, 4);
        assert!((w * 4. + 36. - 900.).abs() < 0.01);
        assert_eq!(hex("#ff8000").map(|c| (c.r, c.b)), Some((1., 0.)));
        assert!(hex("ff8000").is_none() && hex("#ff80").is_none());
    }

    #[test]
    fn a_record_and_a_sleeve_sit_at_the_right_edge_and_fade_out_to_the_left() {
        let red = Rgba { r: 1., g: 0., b: 0., a: 1. };
        let grey = Rgba { r: 0.5, g: 0.5, b: 0.5, a: 1. };
        let alpha = |art: &RenderImage, x: u32, y: u32| {
            let s = art.size(0);
            art.as_bytes(0).unwrap()[((y * s.width.0 as u32 + x) * 4 + 3) as usize]
        };
        let tile = |kind, h| TileBake {
            kind,
            px: None,
            n: 0,
            mood: red,
            bg: grey,
            ring: grey,
            h,
            radius: 7.2,
            scale: 1.,
        };
        let rec = tile(Kind::Moods, 110.).at(0.);
        // Its right side is the tint at 45%, the spindle hole is filled in (under the fade, as
        // the web's mask covers it too), and both its far left and the top right corner are clear.
        assert!((110..120).contains(&alpha(&rec, 90, 55)));
        assert!(alpha(&rec, 96 - 32, 55) > 200);
        assert_eq!(alpha(&rec, 0, 55), 0);
        assert_eq!(alpha(&rec, 95, 0), 0);
        let sl = tile(Kind::Genres, 98.).at(0.);
        // The tint over the glow near the corner, nothing at the top left.
        assert!(alpha(&sl, 100, 90) > 140);
        assert!(alpha(&sl, 119, 50) > 0);
        assert_eq!(alpha(&sl, 0, 0), 0);
        // The tile's rounded corner is cut out.
        assert_eq!(alpha(&sl, 119, 97), 0);
        // Lifted and straighter, its top edge covers a point that was only glow at rest.
        let up = tile(Kind::Genres, 98.).at(1.);
        assert!(alpha(&sl, 97, 33) < 20 && alpha(&up, 97, 33) > 80);
    }
}
