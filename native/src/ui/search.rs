//! Search: one field, pinned over the page, that takes the cursor as the page opens, with the
//! category chips beside it once there is a search. All is a board (`board.rs`): the top result as a
//! photo card beside ten songs, the videos as a mosaic, then a row of each other kind, under a line
//! of related searches. A category on its own is a list or a grid that keeps loading as it scrolls
//! (`Feed`). As you type, YouTube's own suggestions; under an empty field, the recent searches and
//! Moods & Genres (`browse.rs`). Songs and videos can be picked together (`pick.rs`).

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    canvas, div, linear_color_stop, linear_gradient, list, prelude::*, px, relative, AnyElement,
    App, Context, Div, Entity, FontWeight, ListAlignment, ListState, ScrollHandle, SharedString,
    Window,
};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::ActiveTheme as _;
use innertube::models::browse::{MoodSection, SearchResults};
use innertube::{BrowseItem, SongItem};
use limusic_core::state::AppState;

use super::cards::{self, as_song, More};
use super::grid::arriving;
use super::nav::{self, fetch};
use super::select::{self, Selection};
use super::suggest::{self, Host, Typeahead};
use super::tracks::{track_row, RowOpts};
use super::widgets::{cover, error_state, explicit_mark, icon, icon_button};
use super::{hover, motion, skeleton};
use crate::i18n::{t, tf};
use crate::theme;

mod board;
mod browse;
mod pick;
pub(super) mod recent;
mod top;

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
    /// The card categories, by the name `search_cards` takes; songs and videos have none.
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

/// One page of a category's own search.
#[derive(Default)]
struct Batch {
    songs: Vec<SongItem>,
    cards: Vec<BrowseItem>,
    more: Option<String>,
}

/// A category's own search, a page of 20 at a time: the next one is asked for as the end of what
/// is here comes near.
#[derive(Default)]
struct Feed {
    /// Songs and Videos keep rows, the other categories cards.
    songs: Vec<SongItem>,
    cards: Vec<BrowseItem>,
    /// The next page's token, none once everything is here.
    more: Option<String>,
    asked: bool,
    loading: bool,
    error: Option<String>,
}

impl Feed {
    /// A page's rows, less those already here (YouTube repeats a few from page to page). One that
    /// brings nothing new ends the feed: the page after it would be asked for at once, and the
    /// one after that.
    fn add(&mut self, page: Batch) {
        let before = self.songs.len() + self.cards.len();
        let mut seen: HashSet<String> = self
            .songs
            .iter()
            .map(|s| s.video_id.clone())
            .chain(self.cards.iter().map(|c| c.id.clone()))
            .collect();
        self.songs.extend(page.songs.into_iter().filter(|s| seen.insert(s.video_id.clone())));
        self.cards.extend(page.cards.into_iter().filter(|c| seen.insert(c.id.clone())));
        self.more = page.more.filter(|_| self.songs.len() + self.cards.len() > before);
        self.asked = true;
    }

    /// Whether there is anything left to ask for.
    fn open(&self) -> bool {
        !self.asked || self.more.is_some()
    }
}

/// `cat`'s own search for `query`: the page `at` names, or the first.
async fn ask(
    st: Arc<AppState>,
    cat: Cat,
    query: String,
    at: Option<String>,
) -> Result<Batch, String> {
    let client = st.clients.get(innertube::METADATA_CLIENT).ok_or("metadata client missing")?;
    let cards = match (cat.cards(), &at) {
        (Some(_), Some(at)) => Some(st.it.more_cards(client, at).await),
        (Some(name), None) => Some(st.it.search_cards(client, &query, name).await),
        (None, _) => None,
    };
    if let Some(got) = cards {
        let got = got.map_err(|e| e.to_string())?;
        let cards = got.items.iter().map(top::plain).collect();
        return Ok(Batch { cards, more: got.continuation, ..Batch::default() });
    }
    let got = match (&at, cat) {
        (Some(at), _) => st.it.more_songs(client, at).await,
        (None, Cat::Videos) => st.it.search_videos(client, &query).await,
        (None, _) => st.it.search_songs(client, &query, false).await,
    };
    let got = got.map_err(|e| e.to_string())?;
    Ok(Batch { songs: got.items, more: got.continuation, ..Batch::default() })
}

/// The songs to list: those YouTube puts with the top result, then `own`, the songs' own search,
/// each once and with that search's length and plays where it has them. An unfiltered row can name
/// no artist: beside an artist on top it is theirs.
fn song_rows(res: &SearchResults, own: &[SongItem]) -> Vec<SongItem> {
    let with_top = res.top.iter().skip(1).filter(|i| i.kind == "song").map(as_song);
    let rest = match own.is_empty() {
        true => res.songs.iter().map(as_song).collect(),
        false => own.to_vec(),
    };
    let whose = res.top.first().filter(|i| i.kind == "artist");
    let mut seen = HashSet::new();
    with_top
        .map(|s| rest.iter().find(|r| r.video_id == s.video_id).cloned().unwrap_or(s))
        .chain(rest.iter().cloned())
        .filter(|s| seen.insert(s.video_id.clone()))
        .map(|mut s| {
            if let Some(a) = whose.filter(|_| s.artists.is_empty()) {
                s.artists = a.title.clone();
                s.artist_id = Some(a.id.clone());
            }
            s
        })
        .collect()
}

fn nothing_in(r: &SearchResults) -> bool {
    [&r.top, &r.songs, &r.albums, &r.artists, &r.playlists].iter().all(|l| l.is_empty())
}

#[derive(Clone, Copy, PartialEq)]
enum Row {
    /// The room the field takes: it is drawn over the list, never in it.
    Field,
    /// One block in place of results: the skeleton, an error, a note.
    Body,
    /// Other searches one press away, on every tab.
    Related,
    /// All's board: the top result beside the songs, the videos' mosaic, a row of one kind across
    /// the page, or the albums and the artists side by side.
    Top,
    Videos,
    Shelf(Cat),
    Pair,
    Song(usize),
    Grid(usize),
    /// The end of what a category has here: drawing it asks for the next page.
    More,
    /// Under an empty field: the recent searches, then Moods & Genres (a skeleton while they load,
    /// then each section's posters a row at a time, its heading on its first row).
    Recent,
    MoodsLoading,
    Moods(usize, usize),
    /// How many songs from AI artists were folded away, and Show (D128): over a list that keeps
    /// loading, under the board.
    AiFold,
    End,
}

/// The field, the room over and under it, and what the chips add on a page too narrow to have
/// them beside it.
const FIELD_H: f32 = 48.;
const FIELD_PAD: f32 = 16.;
const CHIPS_H: f32 = 44.;
/// The chips go beside the field from this content width.
const ONE_LINE: f32 = 900.;

pub struct SearchPage {
    state: Arc<AppState>,
    input: Entity<InputState>,
    /// The query last submitted: a reply for any other is dropped.
    latest: String,
    /// The query `found` answers.
    searched: String,
    found: Option<SearchResults>,
    /// Each category's own search (All's is unused), and which search they belong to: a page that
    /// lands for an earlier one is dropped.
    feeds: [Feed; 6],
    run: u64,
    song_rows: Vec<SongItem>,
    /// The videos shown, as cards: the search's less what the AI filter folds away.
    videos: Vec<BrowseItem>,
    /// Songs and videos from AI artists folded away, behind a line that shows them (D128).
    ai_hidden: (usize, usize),
    show_ai: bool,
    /// The AI filter's generation the fold was made for.
    ai_seen: u64,
    searching: bool,
    error: Option<String>,
    cat: Cat,
    /// Searches YouTube completes this one to, `None` while they are on their way.
    related: Option<Vec<String>>,
    artist: top::TopArtist,
    rows: Vec<Row>,
    /// The window is `lg`: song rows give their plays a column of their own.
    wide: bool,
    pub(super) list: ListState,
    chip_scroll: ScrollHandle,
    /// When the results last landed over their skeleton: they rise in from then.
    landed: Option<Instant>,
    now: Option<String>,
    /// The results' width last laid out, the room the field takes over them, and the field's own.
    width: f32,
    head_h: f32,
    field_w: Rc<Cell<f32>>,
    recents: recent::Recents,
    /// Moods & Genres: none until asked for, which waits for the page to show without a search.
    moods: Option<Vec<MoodSection>>,
    moods_asked: bool,
    /// What each category's poster shows, by its `params`.
    art: HashMap<String, browse::Art>,
    typeahead: Typeahead,
    /// Select mode, what is ticked in it (`pick.rs`), and how far the boxes have come in, 0..1.
    selecting: bool,
    picked: Selection,
    boxes: f32,
    pub(super) select_bar: Entity<select::SelectBar<SearchPage>>,
    _subs: Vec<gpui::Subscription>,
}

impl SearchPage {
    pub(super) fn new(state: Arc<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input =
            cx.new(|cx| InputState::new(window, cx).placeholder(t("dialogs.link.search_or_paste")));
        let playback = cx.global::<nav::Ui>().playback.clone();
        let subs = vec![
            cx.subscribe_in(&input, window, |this, input, ev: &InputEvent, _, cx| match ev {
                InputEvent::PressEnter { .. } => this.search(cx),
                // Emptying the field by hand is the X (#647): back to the start, not the old
                // results under an empty box.
                InputEvent::Change if input.read(cx).value().is_empty() => {
                    this.typeahead.close();
                    this.clear(cx)
                }
                InputEvent::Change => {
                    let typed = input.read(cx).value().trim().to_owned();
                    suggest::typed(this, typed, cx);
                    cx.notify()
                }
                // Clicking anywhere else moves the focus away, which is when the panel goes.
                InputEvent::Blur if this.typeahead.is_open() => {
                    this.typeahead.close();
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
            // Searches from a linked device show here at once, as the ones made here do.
            cx.observe(&recent::model(cx), |this, _, cx| this.follow_recents(cx)),
        ];
        let now = playback.read(cx).now.as_ref().map(|s| s.video_id.clone());
        let recents = recent::model(cx).read(cx).clone();
        let art = browse::kept_art(&state.db);
        let mut me = SearchPage {
            state,
            input,
            latest: String::new(),
            searched: String::new(),
            found: None,
            feeds: Default::default(),
            run: 0,
            song_rows: Vec::new(),
            videos: Vec::new(),
            ai_hidden: (0, 0),
            show_ai: false,
            ai_seen: 0,
            searching: false,
            error: None,
            cat: Cat::All,
            related: None,
            artist: Default::default(),
            rows: Vec::new(),
            wide: false,
            list: ListState::new(0, ListAlignment::Top, px(800.)),
            chip_scroll: ScrollHandle::new(),
            landed: None,
            now,
            width: 0.,
            head_h: 0.,
            field_w: Default::default(),
            recents,
            moods: None,
            moods_asked: false,
            art,
            typeahead: Typeahead::default(),
            selecting: false,
            picked: Selection::default(),
            boxes: 0.,
            select_bar: {
                let page = cx.entity();
                cx.new(|cx| select::SelectBar::new(&page, cx))
            },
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

    /// Three searches at once: the unfiltered one (the one that goes to the account's history,
    /// #203), and the first songs and videos, which may fail on their own.
    fn start(&mut self, query: String, cx: &mut Context<Self>) {
        let related = self.typeahead.completions(&query);
        self.typeahead.close();
        self.latest = query.clone();
        self.let_go();
        self.searching = true;
        self.error = None;
        self.feeds = Default::default();
        self.run += 1;
        let run = self.run;
        self.load_related(&query, related, cx);
        self.layout();
        cx.notify();
        let st = self.state.clone();
        let want = query.clone();
        let job = async move {
            let client =
                st.clients.get(innertube::METADATA_CLIENT).ok_or("metadata client missing")?;
            let (all, songs, videos) = tokio::join!(
                st.it.search_all(client, &query, true),
                ask(st.clone(), Cat::Songs, query.clone(), None),
                ask(st.clone(), Cat::Videos, query.clone(), None),
            );
            Ok::<_, String>((all.map_err(|e| e.to_string())?, songs, videos))
        };
        fetch(cx, job, move |this, got, cx| {
            if this.run != run {
                return;
            }
            this.searching = false;
            match got {
                Ok((found, songs, videos)) => {
                    for (cat, page) in [(Cat::Songs, songs), (Cat::Videos, videos)] {
                        if let Ok(page) = page {
                            this.feeds[cat as usize].add(page);
                        }
                    }
                    this.land(want, found, cx)
                }
                Err(e) => this.error = Some(e),
            }
            this.open_tab(cx);
            this.layout();
            this.list.scroll_to(gpui::ListOffset::default());
            this.landed = Some(Instant::now());
            cx.notify();
        });
    }

    fn land(&mut self, query: String, found: SearchResults, cx: &mut Context<Self>) {
        let first = found.top.first().or(found.songs.first()).cloned();
        recent::change(cx, |r| r.note(&query, first.as_ref(), recent::now()));
        self.found = Some(found);
        self.show_ai = false;
        self.fold();
        self.searched = query;
        // The Videos chip is gone with no videos (music videos hidden).
        if self.cat == Cat::Videos && self.videos.is_empty() {
            self.cat = Cat::All;
        }
        self.load_top_artist(cx);
    }

    /// The first page of the tab on screen, where the search did not bring it.
    fn open_tab(&mut self, cx: &mut Context<Self>) {
        if !self.feeds[self.cat as usize].asked {
            self.load(self.cat, cx);
        }
    }

    /// The next page of `cat`'s own search, or its first: one at a time.
    fn load(&mut self, cat: Cat, cx: &mut Context<Self>) {
        // While a new search is out, what is `found` is the last one's: a page of that would land in
        // this one's feed.
        let found = self.found.is_some() && self.searched == self.latest;
        let (run, feed) = (self.run, &mut self.feeds[cat as usize]);
        if cat == Cat::All || !found || feed.loading || !feed.open() {
            return;
        }
        feed.loading = true;
        feed.error = None;
        let first = !feed.asked;
        let job = ask(self.state.clone(), cat, self.searched.clone(), feed.more.clone());
        fetch(cx, job, move |this, got, cx| {
            if this.run != run {
                return;
            }
            let feed = &mut this.feeds[cat as usize];
            feed.loading = false;
            match got {
                Ok(page) => feed.add(page),
                Err(e) => feed.error = Some(e),
            }
            if first && this.cat == cat {
                this.landed = Some(Instant::now());
            }
            this.fold();
            this.layout();
            cx.notify();
        });
    }

    /// Asks for `cat`'s next page unless the last one failed: that one waits for Try again.
    fn load_on(&mut self, cat: Cat, cx: &mut Context<Self>) {
        if self.feeds[cat as usize].error.is_none() {
            self.load(cat, cx);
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
        self.let_go();
        self.latest.clear();
        self.searched.clear();
        self.found = None;
        self.feeds = Default::default();
        self.run += 1;
        self.song_rows.clear();
        self.videos.clear();
        self.ai_hidden = (0, 0);
        self.searching = false;
        self.error = None;
        self.cat = Cat::All;
        self.layout();
        cx.notify();
    }

    /// The cursor in the field, with what it holds selected: typing starts a new search over it.
    pub(super) fn focus_field(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |s, cx| {
            s.focus(window, cx);
            s.select_all(window, cx);
        });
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
            // Nothing searched: the page is its field, and typing starts at once.
            self.focus_field(window, cx);
            return;
        };
        self.cat = Cat::from_key(route.cat);
        // `latest` is what the web compares a landing URL's query with: the same query only moves
        // the tab, a different one runs again.
        if self.latest == route.query {
            // Back from another page or another tab.
            self.let_go();
            // The tab may have moved; a search still in flight loads its own when it lands.
            self.open_tab(cx);
            self.layout();
            cx.notify();
            return;
        }
        self.input.update(cx, |s, cx| s.set_value(route.query.clone(), window, cx));
        self.start(route.query, cx);
    }

    fn pick(&mut self, cat: Cat, cx: &mut Context<Self>) {
        self.let_go();
        self.cat = cat;
        // A chip or a See all is a search of its own on the way back (`pickCat`'s goto), on the
        // query last submitted: the chips show while one is still in flight.
        let query =
            if self.latest.is_empty() { self.searched.clone() } else { self.latest.clone() };
        if !query.is_empty() {
            nav::push_search(nav::SearchRoute { query, cat: cat.key() }, cx);
        }
        self.open_tab(cx);
        self.layout();
        // A chip or a See all opens its tab at the top.
        self.list.scroll_to(gpui::ListOffset::default());
        cx.notify();
    }

    /// The top result, on All.
    fn top(&self) -> Option<&BrowseItem> {
        self.found.as_ref()?.top.first()
    }

    /// The songs and videos to show, songs from AI artists folded away unless shown (D128).
    fn fold(&mut self) {
        let Some(res) = &self.found else { return };
        let songs = song_rows(res, &self.feeds[Cat::Songs as usize].songs);
        let videos = self.feeds[Cat::Videos as usize].songs.clone();
        let (songs, a) = super::ai::fold(songs, self.show_ai, &self.state.it);
        let (videos, b) = super::ai::fold(videos, self.show_ai, &self.state.it);
        // A video's row has its views where a song's has its album.
        let video = |s: SongItem| BrowseItem {
            is_video: true,
            play_count: s.album.clone(),
            ..super::home::song_card(s)
        };
        let videos: Vec<BrowseItem> = videos.into_iter().map(video).collect();
        pick::follow(&mut self.picked, (&self.song_rows, &self.videos), (&songs, &videos));
        (self.song_rows, self.videos, self.ai_hidden) = (songs, videos, (a, b));
    }

    /// How many the tab on screen folded away.
    fn hidden_here(&self) -> usize {
        match self.cat {
            Cat::All => self.ai_hidden.0 + self.ai_hidden.1,
            Cat::Songs => self.ai_hidden.0,
            Cat::Videos => self.ai_hidden.1,
            _ => 0,
        }
    }

    /// The first `n` of `cat` on All, less the top result, which is on the page already: what the
    /// unfiltered search found, then the category's own search once it is here.
    fn some(&self, cat: Cat, n: usize) -> Vec<BrowseItem> {
        let Some(f) = &self.found else { return Vec::new() };
        let own = &self.feeds[cat as usize].cards;
        let (first, rest): (&[BrowseItem], &[BrowseItem]) = match cat {
            Cat::Videos => (&self.videos, &[]),
            Cat::Albums => (&f.albums, own),
            Cat::Artists => (&f.artists, own),
            _ => (&f.playlists, own),
        };
        let mut seen: HashSet<&str> = self.top().map(|i| i.id.as_str()).into_iter().collect();
        let items = first.iter().chain(rest).filter(|i| seen.insert(&i.id));
        items.take(n).map(top::plain).collect()
    }

    /// The rows the list draws for the page's state. What stands before the first that changed
    /// keeps its place, so a page added at the end moves nothing on screen.
    pub(super) fn layout(&mut self) {
        let mut rows = vec![Row::Field];
        let found = self.found.as_ref().filter(|_| !self.searching && self.error.is_none());
        let some = found.is_some_and(|f| {
            !nothing_in(f) || !self.song_rows.is_empty() || !self.videos.is_empty()
        });
        if (some || self.searching) && self.related.as_ref().is_none_or(|r| !r.is_empty()) {
            rows.push(Row::Related);
        }
        let ai = some && self.hidden_here() > 0;
        if ai && self.cat != Cat::All {
            rows.push(Row::AiFold);
        }
        match found {
            Some(_) if !some => rows.push(Row::Body),
            Some(_) if self.cat == Cat::All => rows.extend(self.board_rows()),
            Some(_) => {
                let n = match self.cat {
                    Cat::Songs => self.song_rows.len(),
                    _ => self.grid().len(),
                };
                let feed = &self.feeds[self.cat as usize];
                match (n, self.cat) {
                    (0, _) => rows.push(Row::Body),
                    (_, Cat::Songs) => rows.extend((0..n).map(Row::Song)),
                    _ => {
                        let cols = self.grid_columns(self.width);
                        rows.extend((0..n.div_ceil(cols)).map(Row::Grid))
                    }
                }
                if n > 0 && feed.open() {
                    rows.push(Row::More);
                }
            }
            None if self.browsing() => {
                rows.extend((!self.recents.is_empty()).then_some(Row::Recent));
                match &self.moods {
                    None => rows.push(Row::MoodsLoading),
                    Some(m) if m.is_empty() && self.recents.is_empty() => rows.push(Row::Body),
                    Some(_) => {
                        rows.extend(self.mood_rows().into_iter().map(|(s, r)| Row::Moods(s, r)))
                    }
                }
            }
            None => rows.push(Row::Body),
        }
        if ai && self.cat == Cat::All {
            rows.push(Row::AiFold);
        }
        rows.push(Row::End);
        let same = rows.iter().zip(&self.rows).take_while(|(a, b)| a == b).count();
        if same < rows.len().max(self.rows.len()) {
            self.list.splice(same..self.rows.len(), rows.len() - same);
            self.rows = rows;
        }
    }

    /// The cards a category's tab lays out in a grid.
    fn grid(&self) -> &[BrowseItem] {
        if self.cat == Cat::Videos {
            &self.videos
        } else {
            &self.feeds[self.cat as usize].cards
        }
    }

    fn grid_columns(&self, width: f32) -> usize {
        match self.cat {
            Cat::Videos => cards::wide_columns(width),
            Cat::Playlists => cards::banner_columns(width),
            _ => cards::columns(width),
        }
    }

    /// `rows` rows of the tab's grid while they load.
    fn grid_skeleton(&self, rows: usize) -> Div {
        let (w, cols) = (self.width, self.grid_columns(self.width));
        match self.cat {
            Cat::Videos => skeleton::wide(rows, cols, w, true),
            Cat::Playlists => skeleton::wide(rows, cols, w, false),
            _ => skeleton::grid(rows * cols, w),
        }
    }

    /// Nothing searched: the page under an empty field.
    fn browsing(&self) -> bool {
        self.found.is_none() && !self.searching && self.error.is_none()
    }

    /// The field and, once there is a search, the chips: beside it, or under it on a narrow page.
    /// `chips` is how far they have come in: the field gives them their room as they do.
    fn field(&self, chips: f32, cx: &mut Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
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
                let _ = this.update(cx, |this, cx| {
                    this.clear(cx);
                    this.focus_field(window, cx);
                });
            },
        );
        let one_line = self.width >= ONE_LINE;
        let row = (chips > 0.).then(|| {
            let line = div()
                .id("search-chips")
                .flex()
                .gap_2()
                .min_w_0()
                .overflow_x_scroll()
                .restrict_scroll_to_axis()
                .track_scroll(&self.chip_scroll)
                .when(one_line, |d| d.max_w(px(0.6 * self.width * chips)))
                // No Videos chip with music videos off: there is no such thing as a video search.
                .children(
                    CATS.iter().filter(|(c, _)| *c != Cat::Videos || !self.videos.is_empty()).map(
                        |&(c, key)| {
                            super::widgets::chip(SharedString::from(key), t(key), self.cat == c, cx)
                                .on_click(cx.listener(move |this, _, _, cx| this.pick(c, cx)))
                        },
                    ),
                );
            // Beside the chips, not in them: it stays in reach however far they scroll, and in
            // its place on a tab with nothing to pick, where it is off.
            let (page, off) = (cx.entity().downgrade(), self.nothing_to_pick());
            let toggle = select::toggle_button("search-select", self.selecting, off, page, cx);
            div()
                .flex()
                .items_center()
                .min_w_0()
                .gap_2()
                .opacity(chips)
                .map(|d| if one_line { d.ml_4() } else { d.mt_3() })
                .child(line)
                .child(div().flex_none().child(toggle))
        });
        let measured = self.field_w.clone();
        let panel_w = match self.field_w.get() {
            w if w > 0. => w,
            _ => self.width,
        };
        div()
            .px_6()
            .pt(px(FIELD_PAD))
            .pb(px(FIELD_PAD))
            .when(one_line, |d| d.flex().items_center())
            .child(
                suggest::keys(div().id("search-field").relative(), cx)
                    .flex_1()
                    .min_w(px(280.))
                    .max_w(px(880.))
                    .child(
                        canvas(
                            move |b, _, _| measured.set(f32::from(b.size.width)),
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .size_full(),
                    )
                    .children(suggest::panel(&self.typeahead, panel_w, false, cx))
                    .child(
                        Input::new(&self.input)
                            .rounded(theme::radius_4xl())
                            // Not `h`: the kit's Input takes that as a multi-line box's height.
                            .min_h(px(FIELD_H))
                            .pl_4()
                            .pr_2()
                            .bg(card)
                            .text_base()
                            .prefix(icon("Search01Icon").size_5().mr_2().text_color(muted))
                            .when(typed, |i| i.suffix(clear)),
                    ),
            )
            .children(row)
    }

    /// The width the results get: the page's, less its padding.
    fn content_w(window: &Window, cx: &App) -> f32 {
        super::detail::page_width(window, cx) - 48.
    }

    /// The page with no result to show: why, in the middle of it.
    fn nothing(&self, line: String, hint: Option<String>, cx: &App) -> AnyElement {
        let (muted, primary) = (cx.theme().muted_foreground, cx.theme().primary);
        div()
            .py_20()
            .flex()
            .flex_col()
            .items_center()
            .gap_3()
            .text_center()
            .child(
                div()
                    .size_16()
                    .rounded(theme::radius_2xl())
                    .bg(primary.opacity(0.1))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon("Search01Icon").size_8().text_color(primary)),
            )
            .child(
                div()
                    .max_w(px(480.))
                    .font_family(theme::heading())
                    .text_xl()
                    .font_weight(FontWeight::BOLD)
                    .child(line),
            )
            .children(hint.map(|h| div().max_w(px(384.)).text_sm().text_color(muted).child(h)))
            .into_any_element()
    }

    fn body(&self, cx: &mut Context<Self>) -> AnyElement {
        let this = cx.entity().downgrade();
        if let Some(e) = &self.error {
            return error_state("search-error", e, cx, move |_, cx| {
                let _ = this.update(cx, |this, cx| this.search(cx));
            })
            .into_any_element();
        }
        if self.searching {
            return self.skeleton().into_any_element();
        }
        if self.found.is_none() {
            return self.nothing(t("common.search_prompt"), None, cx);
        }
        let cat = self.cat;
        let feed = &self.feeds[cat as usize];
        if feed.loading {
            return self.skeleton().into_any_element();
        }
        if let Some(e) = &feed.error {
            return error_state("search-feed-error", e, cx, move |_, cx| {
                let _ = this.update(cx, |this, cx| {
                    this.load(cat, cx);
                    this.layout();
                    cx.notify();
                });
            })
            .into_any_element();
        }
        let line = tf("common.no_results", &[("query", &self.searched)]);
        self.nothing(line, Some(t("search.no_results_hint")), cx)
    }

    /// What is coming, in its own shape: the tab's list or grid, or All's board.
    fn skeleton(&self) -> Div {
        match self.cat {
            Cat::All => self.board_skeleton(),
            Cat::Songs => div().children((0..10).map(|_| skeleton::row(true))),
            _ => self.grid_skeleton(3),
        }
    }

    /// The end of a category's list: the next page asked for, its skeleton while it comes, or why
    /// it did not and Try again.
    fn more(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let cat = self.cat;
        self.load_on(cat, cx);
        if self.feeds[cat as usize].error.is_some() {
            let muted = cx.theme().muted_foreground;
            return div()
                .py_6()
                .flex()
                .flex_col()
                .items_center()
                .gap_3()
                .text_sm()
                .text_color(muted)
                .child(t("toasts.could_not_load_more"))
                .child(
                    super::widgets::chip("search-more-retry", t("common.try_again"), false, cx)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.load(cat, cx);
                            cx.notify();
                        })),
                )
                .into_any_element();
        }
        match cat {
            Cat::Songs => div().children((0..3).map(|_| skeleton::row(true))),
            _ => div().pt_4().child(self.grid_skeleton(1)),
        }
        .into_any_element()
    }

    fn see_all(&self, cat: Cat, cx: &mut Context<Self>) -> More {
        let this = cx.entity().downgrade();
        Rc::new(move |_, cx| {
            let _ = this.update(cx, |this, cx| this.pick(cat, cx));
        })
    }

    /// The song at `ix` as a row, lit while it plays, between the rows of the songs `near` it.
    fn song(
        &self,
        key: &str,
        ix: usize,
        near: (Option<usize>, Option<usize>),
        wide: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let Some(song) = self.song_rows.get(ix) else { return div().into_any_element() };
        let active = self.now.as_deref() == Some(song.video_id.as_str());
        let page = cx.entity().downgrade();
        let select = self.tick(ix, near.0, near.1);
        track_row(
            SharedString::from(format!("{key}-{ix}")),
            song,
            RowOpts { active, plays: true, wide, select, ..RowOpts::default() },
            self.from(ix, cx),
            cx,
            move |ev, cx| {
                let _ = page.update(cx, |page, cx| page.click(ix, ev, cx));
            },
        )
    }

    fn row(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let row = self.rows.get(ix).copied().unwrap_or(Row::End);
        let pad = |d: Div| d.w_full().px_6().into_any_element();
        let landed = self.landed;
        let rise = |nth, el, window: &mut Window, cx: &mut Context<Self>| {
            arriving(landed, nth, el, window, cx)
        };
        match row {
            Row::Field => div().h(px(self.head_h)).into_any_element(),
            Row::Body => pad(div().child(self.body(cx))),
            Row::Related => pad(self.related_row(cx)),
            Row::Top => pad(div().pb_10().child(self.board_top(window, cx))),
            Row::Videos => {
                let el = pad(div().pb_10().child(self.board_videos(cx)));
                rise(1, el, window, cx)
            }
            Row::Shelf(cat) => {
                let el = pad(div().pb_10().child(self.board_shelf(cat, self.width, window, cx)));
                rise(ix.saturating_sub(2), el, window, cx)
            }
            Row::Pair => {
                let w = ((self.width - board::GAP) / 2.).floor();
                let half = |d: Div| div().w(px(w)).flex_none().child(d);
                let row = div()
                    .pb_10()
                    .flex()
                    .gap(px(board::GAP))
                    .child(half(self.board_shelf(Cat::Albums, w, window, cx)))
                    .child(half(self.board_shelf(Cat::Artists, w, window, cx)));
                rise(2, pad(row), window, cx)
            }
            Row::Song(i) => {
                let next = Some(i + 1).filter(|&n| n < self.song_rows.len());
                let song = self.song("result", i, (i.checked_sub(1), next), self.wide, cx);
                // The rows' covers line up with the field: a row pads its own by 8 px.
                let el = div().w_full().px_4().child(song);
                rise(i, el.into_any_element(), window, cx)
            }
            Row::Grid(r) => {
                let el = pad(self.grid_row(r, window, cx));
                rise(r, el, window, cx)
            }
            Row::More => pad(div().child(self.more(cx))),
            Row::Recent => pad(self.recent_row(cx)),
            Row::MoodsLoading => pad(self.moods_loading()),
            Row::Moods(s, r) => pad(self.mood_row(s, r, window, cx)),
            Row::AiFold => {
                let view = cx.entity().downgrade();
                pad(div().pb_2().child(super::ai::fold_line(
                    "search-ai-show",
                    self.hidden_here(),
                    cx,
                    move |cx| {
                        let _ = view.update(cx, |this, cx| {
                            this.show_ai = true;
                            this.fold();
                            this.layout();
                            cx.notify();
                        });
                    },
                )))
            }
            Row::End => div().h_10().into_any_element(),
        }
    }
}

impl Host for SearchPage {
    fn typeahead(&mut self) -> &mut Typeahead {
        &mut self.typeahead
    }

    fn field(&self) -> &Entity<InputState> {
        &self.input
    }

    /// A suggested item: a song plays, anything else opens its page. It is a search made all the
    /// same, kept under the name it found.
    fn take_item(&mut self, item: &BrowseItem, cx: &mut Context<Self>) {
        self.typeahead.close();
        recent::change(cx, |r| r.note(&item.title, Some(item), recent::now()));
        cx.notify();
        cards::open_item(item, cx);
    }

    /// A completion runs as if it had been typed.
    fn take_query(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |s, cx| s.set_value(text, window, cx));
        self.search(cx);
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        self.search(cx);
    }
}

/// A suggested item's cover and its two lines, as the typeahead and the Ctrl+K palette draw it.
pub(super) fn suggest_face(item: &BrowseItem, cx: &App) -> (AnyElement, Div) {
    let muted = cx.theme().muted_foreground;
    let r = if item.kind == "artist" { px(20.) } else { theme::radius_md() };
    let song = SongItem { thumbnail: item.thumbnail.clone(), ..Default::default() };
    let text =
        div().min_w_0().flex_1().child(div().truncate().text_sm().child(item.title.clone())).child(
            div()
                .flex()
                .items_center()
                .gap_1()
                .min_w_0()
                .text_xs()
                .text_color(muted)
                .when(item.explicit, |d| d.child(explicit_mark(12., muted)))
                .child(div().min_w_0().truncate().child(row_meta(item))),
        );
    (cover(&song, 40., r, 400, cx), text)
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

impl Render for SearchPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Hover copies follow their rows as the list scrolls (D85).
        hover::follow_list(&self.list);
        // The field says what it covers of the list.
        hover::uncover();
        let bg = cx.theme().background;
        // The AI filter changed (the switch, a correction): fold again, no new search.
        if super::ai::stale(&mut self.ai_seen, cx) {
            self.fold();
            self.layout();
        }
        self.wide = window.viewport_size().width >= px(1024.);
        let (dur, ease) = (motion::normal(cx), motion::enter(cx));
        self.boxes = motion::follow("search-boxes", self.selecting, dur, ease, true, window, cx);
        if self.picked.fading() {
            window.request_animation_frame();
        }
        let width = Self::content_w(window, cx);
        // Every grid is cut to the width, so its rows are too.
        if width != self.width {
            self.width = width;
            self.layout();
        }
        if self.browsing() && !self.moods_asked {
            self.load_moods(cx);
        }
        let on = self.found.is_some() || self.searching;
        let chips = motion::follow(
            "search-chips-in",
            on,
            motion::normal(cx),
            motion::moving(cx),
            true,
            window,
            cx,
        );
        let under = on && self.width < ONE_LINE;
        let head_h = FIELD_H + 2. * FIELD_PAD + if under { CHIPS_H } else { 0. };
        if head_h != self.head_h {
            self.head_h = head_h;
            self.list.splice(0..1, 1);
        }
        // Its background comes in as the results reach it (`transition-colors`).
        let off = -self.list.scroll_px_offset_for_scrollbar().y;
        let fill = motion::follow(
            "search-pin",
            off > px(4.),
            Duration::from_millis(200),
            motion::hover_curve(),
            false,
            window,
            cx,
        );
        // Under it, a short fade instead of a rule.
        let fade = linear_gradient(
            180.,
            linear_color_stop(bg.opacity(fill), 0.),
            linear_color_stop(bg.opacity(0.), 1.),
        );
        div()
            .size_full()
            .relative()
            .child(
                // Room under the last row for the player bar's card, which floats over the page
                // (D72), and for the selection bar over that.
                list(
                    self.list.clone(),
                    cx.processor(|this, ix, window, cx| this.row(ix, window, cx)),
                )
                .size_full()
                .pb(px(super::bar_h() + select::BAR_ROOM * self.boxes)),
            )
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .right_0()
                    .h(px(head_h))
                    .bg(bg.opacity(fill))
                    // A press on the field or a chip never reaches the card scrolled under it.
                    .block_mouse_except_scroll()
                    .child(
                        // Says where the list runs under the field, so no copy is drawn over it.
                        canvas(|b, _, _| hover::cover(b), |_, _, _, _| {})
                            .absolute()
                            .top_0()
                            .left_0()
                            .size_full(),
                    )
                    .child(self.field(chips, cx))
                    .child(div().absolute().left_0().right_0().top(relative(1.)).h_5().bg(fade)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn songs_lead_with_the_top_results_own_and_show_once() {
        let card = |id: &str| BrowseItem {
            kind: "song",
            id: id.into(),
            title: id.into(),
            ..super::super::detail::header_item()
        };
        let song = |id: &str| SongItem {
            video_id: id.into(),
            duration: Some("3:12".into()),
            ..Default::default()
        };
        let artist = BrowseItem { kind: "artist", ..card("UC") };
        let res = SearchResults {
            top: vec![artist, card("b"), card("x")],
            songs: vec![card("a")],
            albums: Vec::new(),
            artists: Vec::new(),
            playlists: Vec::new(),
        };
        let ids = |own: &[SongItem]| {
            song_rows(&res, own).into_iter().map(|s| s.video_id).collect::<Vec<_>>()
        };
        let own = [song("a"), song("b")];
        assert_eq!(ids(&own), ["b", "x", "a"]);
        let rows = song_rows(&res, &own);
        assert!(rows[0].duration.is_some(), "the filtered row has the length");
        assert_eq!(rows[1].artists, "UC", "a row that names nobody is the artist's on top");
        // Its own search failed: the unfiltered rows stand in.
        assert_eq!(ids(&[]), ["b", "x", "a"]);
    }

    #[test]
    fn a_feed_grows_by_what_is_new_and_ends_when_nothing_is() {
        let page = |ids: &[&str], more: &str| Batch {
            songs: ids
                .iter()
                .map(|id| SongItem { video_id: (*id).into(), ..Default::default() })
                .collect(),
            more: Some(more.into()),
            ..Batch::default()
        };
        let mut feed = Feed::default();
        assert!(feed.open(), "nothing asked yet");
        feed.add(page(&["a", "b"], "2"));
        feed.add(page(&["b", "c", "c"], "3"));
        assert_eq!(
            feed.songs.iter().map(|s| s.video_id.as_str()).collect::<Vec<_>>(),
            ["a", "b", "c"]
        );
        assert!(feed.open());
        feed.add(page(&["a"], "4"));
        assert!(!feed.open(), "a page of repeats is the end");
    }
}
