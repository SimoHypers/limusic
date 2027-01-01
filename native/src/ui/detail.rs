//! The album, playlist and artist pages (`routes/album`, `routes/playlist`, `routes/artist`): a
//! header with the art and the play buttons, the songs, then the shelves under them. One list, so
//! the header scrolls away with the songs and a 5,000-song playlist only draws what is on screen.

use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    canvas, div, img, linear_color_stop, linear_gradient, list, point, prelude::*, px, relative,
    Anchor, AnyElement, App, BoxShadow, ClickEvent, Context, Div, Entity, Font, FontFeatures,
    FontStyle, FontWeight, Hsla, ListAlignment, ListState, MouseButton, Pixels, RenderImage,
    ScrollHandle, SharedString, Subscription, TextRun, WeakEntity, Window,
};
use gpui_component::button::{Button, ButtonCustomVariant, ButtonVariants as _};
use gpui_component::input::{Escape, InputEvent, InputState};
use gpui_component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_component::popover::Popover;
use gpui_component::{ActiveTheme as _, Disableable as _, Icon, Side, Sizable as _};
use innertube::{
    AlbumPage, ArtistCarousel, ArtistPage, BrowseItem, PlaylistPage, Rating, SongItem,
};
use limusic_core::folders::bare;
use limusic_core::state::{is_local_playlist, is_mix, AppState, Rest, Shuffle, ON_REPEAT_ID};
use limusic_core::writes::{self, LIKED_MUSIC_ID};

use super::columns::{self, Col, Set};
use super::nav::{self, fetch, Page};
use super::playlists::Edit;
use super::select::{self, Picking, Selection};
use super::share::ShareItem;
use super::sidebar::Dragged;
use super::sort::{self, Key};
use super::tracks::{self, Hi, RowOpts};
use super::widgets::*;
use super::{cards, hover, motion, room};
use crate::i18n::{t, tf};
use crate::model::{clock_secs, rest, Playback, Queue};
use crate::theme;

mod cursor;
pub(super) mod picks;
mod playing;
mod reorder;
pub(super) use reorder::pull;

/// A song row's height (`tracks::row_face`): every one is as tall, so what a long list has never
/// drawn can still be placed.
const ROW: f32 = 56.;

thread_local! {
    /// Each artist's "Appears on" shelf, kept for the session: it costs a second browse, and an
    /// artist page opened again draws it at once.
    static APPEARS: std::cell::RefCell<HashMap<String, Vec<BrowseItem>>> = Default::default();
}

enum Data {
    Album(AlbumPage),
    Playlist(PlaylistPage),
    Artist(ArtistPage),
}

#[derive(Clone, Copy)]
enum Row {
    Header,
    /// An AI artist's page: what the lists say, Not AI and where to report a mistake (D128).
    AiBanner,
    /// An artist's top songs beside their latest release and their radio, one row.
    Songs,
    /// The column header over an album's or playlist's songs (`TrackColumns`), which start one
    /// row below.
    Columns,
    Track(usize),
    Shelf(usize),
    /// An artist's description, after their shelves.
    About,
    /// Other artists' releases the artist is on, with their own releases' shelves.
    Appears,
    /// The suggestions under a playlist of yours: the card's header, a suggestion, its foot.
    PicksHead,
    Pick(usize),
    PicksFoot,
    Footer,
}

/// What waits for every page of a long playlist.
enum Then {
    /// Scroll to bottom.
    End,
    /// The page menu's Add to queue, or Play next (true).
    Queue(bool),
    /// Move to the bottom, of the row with this `set_video_id`.
    Bottom(String),
}

pub struct DetailPage {
    state: Arc<AppState>,
    page: Page,
    data: Option<Data>,
    error: Option<String>,
    rows: Vec<Row>,
    pub(super) list: ListState,
    loading_more: bool,
    /// The last page of a long playlist failed: the footer offers a retry and nothing asks again
    /// by itself, or the end of the list would fetch for as long as it stayed in view.
    more_failed: bool,
    /// Each shelf's sideways scroll, by its place in the page's shelves.
    shelf_scroll: Vec<ScrollHandle>,
    now: Option<String>,
    /// The mode the queue plays this page in, for the header's shuffle control: none while it plays
    /// another page, or autoplay has moved past this page's end (`shuffle_now`).
    shuffle: Option<Shuffle>,
    /// The queue plays this page (`plays`), and the player is playing: the header's Play is Pause.
    here: bool,
    playing: bool,
    /// The header's shuffle menu is open, so its chevron points back up and the click that closes
    /// it reads as the same control.
    shuffle_open: bool,
    /// The engine's queue as the window sees it, which the shuffle control reads the mode from.
    queue: Entity<Queue>,
    /// The description shown whole (More) rather than in two lines.
    expanded: bool,
    /// The header's wash (the album's, or a playlist's blurred backdrop) and what it was baked
    /// from, and the one it replaced (dropped a bake later, once no frame can still be drawing it).
    wash: Option<(u64, Arc<RenderImage>)>,
    spent: Option<Arc<RenderImage>>,
    /// A playlist's backdrop when it has no cover of its own: one of its songs' art, picked once.
    backdrop: Option<String>,
    /// The artist's subscription as this page last set it, over what the page reported.
    subscribed: Option<bool>,
    /// This device's plays of the artist, counted as the stats page counts them; none at zero.
    artist_plays: Option<i64>,
    /// The filter box over an album's or playlist's songs (`TrackFilter`), made on the header's
    /// first draw: `new` has no window to make an input with.
    filter: Option<(Entity<InputState>, Subscription)>,
    /// What the songs are narrowed by, trimmed and lowercased.
    query: String,
    /// The filter was used: a long playlist walks its remaining pages, so a query covers it all.
    walk: bool,
    /// Select mode (the header's toggle): rows tick instead of playing, and the bar is up.
    selecting: bool,
    /// The ticked songs.
    picked: Selection,
    /// Select all is fetching the rest of a long playlist first.
    select_all: bool,
    /// The bar's Remove is in the air.
    removing: bool,
    /// Single-row removes in the air. A failed remove puts rows back by their place, so a bulk
    /// remove and a single one never run at once: either would move the other's places.
    singles: usize,
    /// The bar's Remove was clicked once and waits for its confirming click.
    confirm: bool,
    /// The bar, which the shell draws over the page and its hovers.
    pub(super) select_bar: Entity<select::SelectBar<DetailPage>>,
    /// A playlist's sort (`ui/src/lib/sort.ts`) and its direction.
    sort: Key,
    desc: bool,
    /// The order YouTube sent the rows on screen in, when it is one we can name: picking a sort
    /// that asks for the same order again sends nothing.
    fetched: Option<(innertube::PlaylistSort, bool)>,
    /// The newest sort request; an older one landing late is dropped.
    sort_gen: u64,
    /// The playlist holds more than the rows here say: its next visit reads it again.
    pub(super) stale: bool,
    /// A YouTube sort is in the air: the rows on screen are the old order, dimmed meanwhile.
    resorting: bool,
    /// This device's plays by video id, for "Most played", read when it is picked.
    plays: Option<HashMap<String, i64>>,
    /// A play waiting for the rest of a sorted playlist (or its play counts): the clicked song, by
    /// its video and playlist row ids (a sort fetched meanwhile moves its place), or none for Play.
    pending: Option<Option<(String, Option<String>)>>,
    /// Shuffle and dynamic as that waiting play asked for them.
    pending_mode: (bool, Option<bool>),
    /// Songs from AI artists folded away in another's playlist (D128), shown once asked, and the
    /// filter's generation the rows were laid out for.
    ai_hidden: usize,
    show_ai: bool,
    ai_seen: u64,
    /// The play counts are being read.
    plays_loading: bool,
    /// The columns the rows show: the ones chosen that this list fills and its width fits, set
    /// each render.
    cols: Set,
    /// Which column picker is open: the header's in the list, or its pinned copy.
    cols_open: Option<&'static str>,
    /// Date added in the app's language.
    dates: super::stats::Dates,
    /// A playlist imported from a Spotify link: whether it follows Spotify on its own. Read when
    /// the page opens; `None` for any other page.
    spotify: Option<bool>,
    /// An "Update from Spotify" of this playlist is running.
    spotify_busy: bool,
    /// The suggestions under a playlist of yours, and the dock the shell draws for them.
    picks: Option<picks::Picks>,
    pub(super) dock: Entity<picks::Dock>,
    /// The songs that just landed (a suggestion, moved rows), lit for a moment, how many times that
    /// happened, and how far the last has faded.
    landed: Range<usize>,
    landings: u32,
    land_t: f32,
    /// How far select mode is in (0..1): the rows make room for their boxes, and take it back.
    boxes: f32,
    /// Yours to change, and in the order its rows can be moved in. Read once a draw, for the rows.
    own: bool,
    movable: bool,
    /// Rows being dragged, and moves YouTube has yet to take.
    held: Option<reorder::Held>,
    moves: reorder::Moves,
    /// The list on its way to a row, and the playing row off screen: above it (true) or below.
    glide: Option<playing::Glide>,
    away: Option<bool>,
    /// The keyboard's place in the songs, on a page that has one; the list row that wears its ring,
    /// set each render; and the player view was over the page then.
    cursor: Option<super::rows::Cursor<cursor::Id>>,
    ring: Option<usize>,
    pub(super) covered: bool,
    /// The Esc being handled was pressed in the songs: one that closed a dialog has given them the
    /// focus by the time the shell hears it, and must not take it away again.
    pub(super) leaving: bool,
    /// The way back to the playing row, drawn by the shell over the page and its hovers.
    pub(super) now_pill: Entity<playing::Pill>,
    /// What runs once every page is in.
    then: Vec<Then>,
    /// The artist's "Appears on" shelf, once fetched.
    appears: Vec<BrowseItem>,
}

impl DetailPage {
    pub(super) fn new(
        state: Arc<AppState>,
        page: Page,
        playback: &Entity<Playback>,
        queue: &Entity<Queue>,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(playback, |this, pb, cx| {
            let now = pb.read(cx).now.as_ref().map(|s| s.video_id.clone());
            let playing = pb.read(cx).playing;
            if now != this.now || (playing != this.playing && this.here) {
                cx.notify();
            }
            (this.now, this.playing) = (now, playing);
        })
        .detach();
        // A like or a dislike anywhere shows on its row.
        cx.observe_global::<super::rating::Ratings>(|_, cx| cx.notify()).detach();
        // Only a change of shuffle mode, or of whether the queue plays this page, redraws the header,
        // not every track start or append.
        cx.observe(queue, |this, _, cx| this.read_queue(cx)).detach();
        // The header's wash is GPUI's to keep in its atlas until dropped: the page going takes it.
        cx.on_release(|this, cx| {
            for art in this.wash.take().map(|(_, art)| art).into_iter().chain(this.spent.take()) {
                super::covers::release(art, cx);
            }
        })
        .detach();
        // Only a change to this playlist's update redraws the page, not every import event.
        let imports = super::import::model(cx);
        cx.observe(&imports, |this, m, cx| {
            let Page::Playlist(id) = &this.page else { return };
            let busy = m.read(cx).updating(id);
            if busy != this.spotify_busy {
                this.spotify_busy = busy;
                cx.notify();
            }
        })
        .detach();
        let spotify = match &page {
            Page::Playlist(id) => limusic_core::import::source_info(&state, id).map(|s| s.auto),
            _ => None,
        };
        let list = ListState::new(1, ListAlignment::Top, px(800.));
        let this = cx.entity().downgrade();
        list.set_scroll_handler(move |ev, _, cx| {
            let near = ev.visible_range.end + 20 >= ev.count;
            let _ = this.update(cx, |this, cx| {
                this.scrolled(cx);
                if near {
                    this.load_more(cx);
                }
            });
        });
        let mut me = DetailPage {
            state,
            cursor: DetailPage::has_cursor(&page).then(|| super::rows::Cursor::new(cx)),
            ring: None,
            covered: false,
            leaving: false,
            page,
            data: None,
            error: None,
            rows: vec![Row::Footer],
            list,
            loading_more: false,
            more_failed: false,
            shelf_scroll: Vec::new(),
            now: playback.read(cx).now.as_ref().map(|s| s.video_id.clone()),
            shuffle: None,
            here: false,
            playing: playback.read(cx).playing,
            shuffle_open: false,
            queue: queue.clone(),
            expanded: false,
            wash: None,
            spent: None,
            backdrop: None,
            subscribed: None,
            artist_plays: None,
            filter: None,
            query: String::new(),
            walk: false,
            selecting: false,
            picked: Selection::default(),
            select_all: false,
            removing: false,
            singles: 0,
            confirm: false,
            select_bar: {
                let page = cx.entity();
                cx.new(|cx| select::SelectBar::new(&page, cx))
            },
            sort: sort::DEFAULT,
            desc: false,
            fetched: None,
            sort_gen: 0,
            stale: false,
            resorting: false,
            plays: None,
            pending: None,
            pending_mode: (false, None),
            ai_hidden: 0,
            show_ai: false,
            ai_seen: 0,
            plays_loading: false,
            cols: Set::default(),
            cols_open: None,
            dates: {
                let st = nav::state(cx);
                super::stats::Dates::new(crate::i18n::current(
                    st.db.get_setting("locale").as_deref(),
                ))
            },
            spotify,
            spotify_busy: false,
            picks: None,
            dock: {
                let page = cx.entity();
                cx.new(|cx| picks::Dock::new(&page, cx))
            },
            landed: 0..0,
            landings: 0,
            land_t: 1.,
            boxes: 0.,
            own: false,
            movable: false,
            held: None,
            moves: Default::default(),
            glide: None,
            away: None,
            now_pill: {
                let page = cx.entity();
                cx.new(|cx| playing::Pill::new(&page, cx))
            },
            then: Vec::new(),
            appears: Vec::new(),
        };
        me.load(cx);
        me
    }

    pub fn page(&self) -> &Page {
        &self.page
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let st = self.state.clone();
        let page = self.page.clone();
        // A sort YouTube keeps is read back off the playlist; one kept here means "ask for this".
        let saved = match &page {
            Page::Playlist(id) => sort::saved(&st, id),
            _ => None,
        };
        (self.sort, self.desc) = saved.unwrap_or((sort::DEFAULT, false));
        let ask = saved.map(|(k, desc)| (sort::fetch_sort(k), server_desc(k, desc)));
        self.fetched = ask;
        // The header's "Played N times", and Most played if that is the sort.
        match &page {
            Page::Artist(id) => self.load_artist_plays(id.clone(), cx),
            _ => self.load_plays(cx),
        }
        fetch(
            cx,
            async move {
                match page {
                    Page::Album(id) => limusic_core::pages::album(&st, id).await.map(Data::Album),
                    Page::Playlist(id) => {
                        limusic_core::pages::playlist(&st, id, ask.map(|a| a.0), ask.map(|a| a.1))
                            .await
                            .map(Data::Playlist)
                    }
                    Page::Artist(id) => {
                        let client = limusic_core::pages::metadata_client(&st)?;
                        st.it.artist(client, &id).await.map(Data::Artist).map_err(|e| e.to_string())
                    }
                    _ => Err("not a detail page".into()),
                }
            },
            move |this, got, cx| {
                match got {
                    Ok(data) => {
                        if let Data::Playlist(p) = &data {
                            this.backdrop = any_cover(&p.items);
                            // Nothing kept here: the list is in the order the account has it in.
                            if saved.is_none() {
                                let selected = p.sort_menu.as_ref().and_then(|m| m.selected);
                                this.sort = selected.map_or(sort::DEFAULT, Key::Server);
                                this.fetched = selected.map(|s| (s, false));
                            }
                        }
                        if let Data::Artist(a) = &data {
                            this.subscribed = Some(a.subscribed);
                        }
                        this.data = Some(data);
                        // The queue may already play this page: the header's Play and shuffle
                        // need to know now, not at the next queue event.
                        this.read_queue(cx);
                        this.load_appears(cx);
                    }
                    Err(e) => this.error = Some(e),
                }
                this.layout();
                this.start_picks(cx);
                // A sort kept here (Most played, a reversed own order) covers the whole list, as
                // picking it does.
                if this.sorting() {
                    this.load_rest(cx);
                }
                cx.notify();
            },
        );
    }

    /// The rows for what is loaded.
    fn layout(&mut self) {
        self.ai_hidden = self.count_hidden();
        self.rows = self.build_rows();
        self.list.reset(self.rows.len());
    }

    /// The rows again after their order changed, laid in from below the row at the top of the
    /// list: a reader keeps their place, where a reset would take them back to the header.
    fn relayout(&mut self) {
        let (old, top) = (self.rows.len(), self.list.logical_scroll_top().item_ix);
        // Both name rows by their place.
        self.glide = None;
        if let Some(held) = &mut self.held {
            held.slot = None;
        }
        self.ai_hidden = self.count_hidden();
        self.rows = self.build_rows();
        let new = self.rows.len();
        if top + 1 < old.min(new) {
            self.list.splice(top + 1..old, new - top - 1);
        } else {
            self.list.reset(new);
        }
    }

    fn build_rows(&self) -> Vec<Row> {
        let mut rows = vec![Row::Header];
        if let Some(Data::Artist(a)) = &self.data {
            if self.ai_artist().is_some() {
                rows.push(Row::AiBanner);
            }
            rows.push(Row::Songs);
            // With the releases, ahead of the related artists.
            let n = a.sections.len();
            let artists =
                a.sections.iter().position(|s| s.items.iter().all(|i| i.kind == "artist"));
            let at = artists.unwrap_or(n);
            rows.extend((0..at).map(Row::Shelf));
            if !self.appears.is_empty() {
                rows.push(Row::Appears);
            }
            rows.extend((at..n).map(Row::Shelf));
            if a.description.as_deref().is_some_and(|d| !d.trim().is_empty()) {
                rows.push(Row::About);
            }
            rows.push(Row::Footer);
            return rows;
        }
        let shelves = match &self.data {
            Some(Data::Album(a)) => a.sections.len(),
            _ => 0,
        };
        let all = self.songs();
        let order = self.order().into_iter();
        let at = rows.len();
        let fold = self.folds();
        rows.extend(
            order
                .filter(|&i| matches(&all[i], &self.query) && !(fold && self.hides(&all[i])))
                .map(Row::Track),
        );
        if rows.len() > at {
            rows.insert(at, Row::Columns);
        }
        if let Some(p) = self.picks.as_ref().filter(|_| self.picks_inline()) {
            rows.push(Row::PicksHead);
            if !p.hidden {
                rows.extend((0..p.items.len()).map(Row::Pick));
                rows.push(Row::PicksFoot);
            }
        }
        rows.extend((0..shelves).map(Row::Shelf));
        rows.push(Row::Footer);
        rows
    }

    /// The rows are put in order on this side (`sorting`), which is only honest once every page is
    /// in. A YouTube sort covers the whole list (its next pages carry on in that order), which
    /// leaves "Most played" and a reversed own order, and any sort on a list YouTube offers none
    /// for.
    fn sorting(&self) -> bool {
        let Some(Data::Playlist(p)) = &self.data else { return false };
        if p.sort_menu.is_some() && self.sort != Key::Plays {
            self.sort == sort::DEFAULT && self.desc
        } else {
            self.sort != sort::DEFAULT || self.desc
        }
    }

    /// Another's playlist, or YouTube's, folds songs from AI artists away and Play leaves them out
    /// (D128). The listener's own, Liked Music, On Repeat, those on this machine and albums only
    /// badge them.
    fn folds(&self) -> bool {
        let (Some(Data::Playlist(p)), Page::Playlist(id)) = (&self.data, &self.page) else {
            return false;
        };
        !self.show_ai
            && !p.owned
            && id != LIKED_MUSIC_ID
            && id != ON_REPEAT_ID
            && !is_local_playlist(id)
            && limusic_core::aifilter::enabled(&self.state.db)
    }

    fn hides(&self, song: &SongItem) -> bool {
        self.state.it.ai_song(song) == innertube::Ai::Hide
    }

    /// How many of the loaded songs the filter box lets through are folded away.
    fn count_hidden(&self) -> usize {
        if !self.folds() {
            return 0;
        }
        self.songs().iter().filter(|s| matches(s, &self.query) && self.hides(s)).count()
    }

    /// An artist page's channel id and name when the AI filter names the artist (D128).
    fn ai_artist(&self) -> Option<(String, String)> {
        let (Some(Data::Artist(a)), Page::Artist(id)) = (&self.data, &self.page) else {
            return None;
        };
        let name = a.name.clone().unwrap_or_default();
        (self.state.it.ai_artist(Some(id), &name) != innertube::Ai::Clean)
            .then(|| (id.clone(), name))
    }

    /// The songs' places in the order on screen, before the filter (`sortedItems`).
    fn order(&self) -> Vec<usize> {
        match (&self.data, &self.page) {
            (Some(Data::Playlist(p)), Page::Playlist(id)) if self.sorting() => {
                let none = HashMap::new();
                let plays = self.plays.as_ref().unwrap_or(&none);
                sort::order(&p.items, self.sort, id == LIKED_MUSIC_ID, self.desc, plays)
            }
            _ => (0..self.songs().len()).collect(),
        }
    }

    /// Whether pages worth waiting for are still to come. Ask this, not the token: a mix always has
    /// a next page (`endless`), and what is loaded of it is all of it, as the engine's play has it.
    fn rest(&self) -> bool {
        let Page::Playlist(id) = &self.page else { return false };
        matches!(&self.data, Some(Data::Playlist(p)) if p.continuation.is_some()) && !endless(id)
    }

    /// Every page still to come, one after the other.
    fn load_rest(&mut self, cx: &mut Context<Self>) {
        if matches!(&self.page, Page::Playlist(id) if endless(id)) {
            return;
        }
        self.walk = true;
        self.load_more(cx);
    }

    /// The next page of a long playlist, as its end comes into view.
    fn load_more(&mut self, cx: &mut Context<Self>) {
        let Some(Data::Playlist(p)) = &self.data else { return };
        let Some(token) = p.continuation.clone() else { return };
        if self.loading_more || self.more_failed {
            return;
        }
        self.loading_more = true;
        // Walking to the end takes several pages at a time; a scroll takes the next one.
        let count = p.subtitle.as_deref().and_then(crate::model::subtitle_count);
        let total = count.filter(|_| self.walk).unwrap_or(0) as usize;
        let (st, asked) = (self.state.clone(), token.clone());
        fetch(
            cx,
            async move {
                let client = limusic_core::pages::metadata_client(&st)?;
                st.it.playlist_pages(client, &token, total).await.map_err(|e| e.to_string())
            },
            move |this, got, cx| {
                this.loading_more = false;
                let sorted = this.sorting();
                let fold = this.folds();
                let mut redo = sorted;
                let failed = {
                    let Some(Data::Playlist(p)) = &mut this.data else { return };
                    // A sort fetched the list again meanwhile: this page belongs to the old order.
                    if p.continuation.as_ref() != Some(&asked) {
                        if this.walk {
                            this.load_more(cx);
                        }
                        return;
                    }
                    match got {
                        Ok(more) => {
                            let (from, n) = (p.items.len(), more.items.len());
                            p.items.extend(more.items);
                            // An empty page is the end of the list. A page handing back the token
                            // it was fetched with made no progress: the retry asks again with it
                            // and the failure stops anything from asking by itself.
                            let stalled =
                                more.continuation.is_some() && more.continuation == p.continuation;
                            p.continuation = if n == 0 { None } else { more.continuation };
                            // A playlist has no shelves: the new rows go in over the footer.
                            let it = &this.state.it;
                            let new: Vec<Row> = (from..from + n)
                                .filter(|&i| !sorted && matches(&p.items[i], &this.query))
                                .filter(|&i| {
                                    !fold || it.ai_song(&p.items[i]) != innertube::Ai::Hide
                                })
                                .map(Row::Track)
                                .collect();
                            // The first rows shown (the first page all folded or filtered away)
                            // need the column header over them: lay the list out again.
                            if !new.is_empty()
                                && !this.rows.iter().any(|r| matches!(r, Row::Columns))
                            {
                                redo = true;
                            } else {
                                let at = this.rows.len() - 1;
                                this.list.splice(at..at, new.len());
                                this.rows.splice(at..at, new);
                            }
                            stalled
                        }
                        Err(e) => {
                            tracing::warn!("playlist: next page failed: {e}");
                            true
                        }
                    }
                };
                // Sorted here, the new songs land anywhere in the list, not at its end.
                if redo {
                    this.relayout();
                }
                // The footer says how many were folded away: measured again when that moves.
                let hidden = this.count_hidden();
                if hidden != this.ai_hidden {
                    this.ai_hidden = hidden;
                    let n = this.rows.len();
                    this.list.splice(n - 1..n, 1);
                }
                if failed {
                    this.more_failed = true;
                    super::toast::error(cx, t("toasts.could_not_load_more"));
                } else if this.walk {
                    this.load_more(cx);
                }
                // A walk that gives up short selects what did arrive rather than nothing.
                let done = !this.rest();
                if this.select_all && (failed || done) {
                    this.finish_select_all();
                }
                if failed || done {
                    this.play_pending(failed, cx);
                }
                cx.notify();
            },
        );
    }

    /// The artist's "Appears on" shelf (#456), fetched after the page paints: it costs a second
    /// browse, once a session per artist. Releases already on the artist's own shelves (a single
    /// they co-lead) are dropped. A failure leaves the shelf off.
    fn load_appears(&mut self, cx: &mut Context<Self>) {
        let (Some(Data::Artist(a)), Page::Artist(id)) = (&self.data, &self.page) else { return };
        if let Some(hit) = APPEARS.with_borrow(|m| m.get(id).cloned()) {
            self.appears = hit;
            return;
        }
        let Some(songs) = a.top_songs_id.clone() else { return };
        let own: std::collections::HashSet<String> =
            a.sections.iter().flat_map(|s| s.items.iter().map(|i| i.id.clone())).collect();
        let (st, id) = (self.state.clone(), id.clone());
        let artist = id.clone();
        let job = async move {
            let client = limusic_core::pages::metadata_client(&st)?;
            st.it.artist_appears_on(client, &artist, &songs).await.map_err(|e| e.to_string())
        };
        fetch(cx, job, move |this, got, cx| {
            let items: Vec<BrowseItem> = match got {
                Ok(items) => items.into_iter().filter(|i| !own.contains(&i.id)).collect(),
                Err(e) => return tracing::warn!("appears on: {e}"),
            };
            APPEARS.with_borrow_mut(|m| m.insert(id, items.clone()));
            if !items.is_empty() {
                this.appears = items;
                this.relayout();
                cx.notify();
            }
        });
    }

    fn songs(&self) -> &[SongItem] {
        match &self.data {
            Some(Data::Album(a)) => &a.items,
            Some(Data::Playlist(p)) => &p.items,
            Some(Data::Artist(a)) => &a.top_songs,
            None => &[],
        }
    }

    fn shelves(&self) -> &[ArtistCarousel] {
        match &self.data {
            Some(Data::Album(a)) => &a.sections,
            Some(Data::Artist(a)) => &a.sections,
            _ => &[],
        }
    }

    /// What plays the page: its songs, the radio that follows them, its name for "Playing from",
    /// the rest of a long playlist for the engine to walk.
    fn source(&self) -> Source {
        match &self.data {
            Some(Data::Album(a)) => (
                a.items.clone(),
                a.playlist_id.clone(),
                a.title.clone().unwrap_or_default(),
                rest(a.continuation.clone(), None),
            ),
            Some(Data::Playlist(p)) => {
                let Page::Playlist(id) = &self.page else { unreachable!() };
                let source = (id != ON_REPEAT_ID).then(|| id.clone());
                (
                    p.items.clone(),
                    source,
                    p.title.clone().unwrap_or_default(),
                    rest(p.continuation.clone(), p.subtitle.as_deref()),
                )
            }
            Some(Data::Artist(a)) => {
                (a.top_songs.clone(), None, a.name.clone().unwrap_or_default(), None)
            }
            None => Default::default(),
        }
    }

    /// The YouTube playlist a queue started from this page is seeded with, which is what dynamic
    /// shuffle draws its suggestions from: an album's audio playlist, or the playlist's own id.
    /// "On Repeat" is a list kept on this machine, and an artist's page has none of its own.
    fn queue_source(&self) -> Option<String> {
        match &self.data {
            Some(Data::Album(a)) => a.playlist_id.clone(),
            Some(Data::Playlist(_)) => {
                let Page::Playlist(id) = &self.page else { return None };
                (id != ON_REPEAT_ID).then(|| id.clone())
            }
            _ => None,
        }
    }

    /// Take whether the queue plays this page, and in which mode, from the mirror, redrawing only
    /// when either moved.
    fn read_queue(&mut self, cx: &mut Context<Self>) {
        let (queue, source) = (self.queue.read(cx), self.queue_source());
        let here = match &self.page {
            Page::Playlist(id) if id == ON_REPEAT_ID => plays_on_repeat(queue),
            _ => plays(queue, source.as_deref()),
        };
        let now = shuffle_now(queue, source.as_deref());
        if (here, now) != (self.here, self.shuffle) {
            (self.here, self.shuffle) = (here, now);
            cx.notify();
        }
    }

    /// The header's Play: pauses and resumes while the queue plays this page, as the sidebar's
    /// covers do. A list that has run out starts over, as does any page the queue is not playing.
    fn press_play(&mut self, cx: &mut Context<Self>) {
        if !self.here || !toggle_list(cx) {
            self.play(None, false, None, cx)
        }
    }

    /// The header's Play as it reads now: its icon and its word.
    fn play_face(&self) -> (&'static str, &'static str) {
        match self.here && self.playing {
            true => ("PauseIcon", "player.pause"),
            false => ("PlayIcon", "player.play"),
        }
    }

    /// A pick from the header's shuffle menu (`shuffleFrom` in `player.svelte.ts`): the mode
    /// already on changes nothing, the queue playing this page switches in place so the song
    /// carries on, and anything else starts the page shuffled that way.
    fn pick_shuffle(&mut self, mode: Shuffle, cx: &mut Context<Self>) {
        let now = shuffle_now(self.queue.read(cx), self.queue_source().as_deref());
        match shuffle_plan(now, mode) {
            ShufflePlan::Noop => {}
            ShufflePlan::InPlace(mode) => {
                // A play still waiting on the list is the older intent, and landing would put the
                // sticky mode back: the newest pick wins, as in `play`. Pages keep loading.
                self.pending = None;
                cx.notify();
                nav::run(cx, move |st| Box::pin(async move { st.set_shuffle_mode(mode).await }))
            }
            ShufflePlan::Start(mode) => self.play(None, true, Some(mode == Shuffle::Dynamic), cx),
        }
    }

    /// Take a row out of your playlist (the web's `removeTrack`): gone at once, put back where it
    /// was if the write fails. Found by its `set_video_id`, so a duplicate keeps its twin. `gone`
    /// runs once the playlist let go of it.
    fn remove_track(
        &mut self,
        row: String,
        gone: impl FnOnce(&mut App) + 'static,
        cx: &mut Context<Self>,
    ) {
        // A sort fetching the list again would bring the song back (`set_sort`).
        // A move that failed would put the rows back in an order that still has it.
        if self.removing || self.resorting || self.moves.sending {
            return super::toast::info(cx, t("common.loading"));
        }
        let (Some(Data::Playlist(p)), Page::Playlist(id)) = (&mut self.data, &self.page) else {
            return;
        };
        let Some(at) = p.items.iter().position(|s| s.set_video_id.as_deref() == Some(&row)) else {
            return;
        };
        let id = id.clone();
        let Some(song) = self.take(at) else { return };
        self.singles += 1;
        // Rows on their way from before this still have the song.
        self.sort_gen += 1;
        cx.notify();
        let (this, video) = (cx.entity().downgrade(), song.video_id.clone());
        let done = move |ok: bool, cx: &mut App| {
            let _ = this.update(cx, |this, cx| {
                this.singles -= 1;
                if !ok {
                    this.put_back(at, song, cx);
                }
                cx.notify();
            });
            if ok {
                gone(cx);
            }
        };
        remove_song(id, video, row, done, cx);
    }

    /// Take `row` out of `playlist` through this page when it lists it, so it goes from the screen
    /// at once. `gone` comes back when it doesn't.
    pub(super) fn remove_listed<F: FnOnce(&mut App) + 'static>(
        &mut self,
        playlist: &str,
        row: &str,
        gone: F,
        cx: &mut Context<Self>,
    ) -> Option<F> {
        let here = matches!(&self.page, Page::Playlist(id) if id == playlist)
            && self.songs().iter().any(|s| s.set_video_id.as_deref() == Some(row));
        if !here {
            return Some(gone);
        }
        self.remove_track(row.to_owned(), gone, cx);
        None
    }

    /// The playlist's song at `at` out of the list, and its row off the page.
    fn take(&mut self, at: usize) -> Option<SongItem> {
        let Some(Data::Playlist(p)) = &mut self.data else { return None };
        if at >= p.items.len() {
            return None;
        }
        let song = p.items.remove(at);
        self.held = None;
        // `Track(i)` draws `items[i]`: the rows after it move up one song.
        let shown = self.rows.iter().position(|r| matches!(r, Row::Track(i) if *i == at));
        for r in &mut self.rows {
            if let Row::Track(i) = r {
                if *i > at {
                    *i -= 1;
                }
            }
        }
        if let Some(ix) = shown {
            self.rows.remove(ix);
            self.list.splice(ix..ix + 1, 0);
        }
        self.picked.removed(at);
        Some(song)
    }

    /// A removed row back at `at` after the write failed.
    fn put_back(&mut self, at: usize, song: SongItem, cx: &mut Context<Self>) {
        let sorted = self.sorting();
        let Some(Data::Playlist(p)) = &mut self.data else { return };
        let at = at.min(p.items.len());
        let shown = matches(&song, &self.query);
        p.items.insert(at, song);
        self.held = None;
        self.picked.inserted(at);
        // Sorted, its row's place comes from the sort, not from its neighbours in the playlist.
        if sorted {
            self.relayout();
            return cx.notify();
        }
        for r in &mut self.rows {
            if let Row::Track(i) = r {
                if *i >= at {
                    *i += 1;
                }
            }
        }
        if shown {
            let ix = self
                .rows
                .iter()
                .position(|r| {
                    matches!(r, Row::Track(i) if *i > at)
                        || matches!(r, Row::PicksHead | Row::Footer)
                })
                .unwrap_or(self.rows.len());
            self.rows.insert(ix, Row::Track(at));
            self.list.splice(ix..ix, 1);
        }
        cx.notify();
    }

    /// The songs the rows on screen draw, in order: what a Shift range and Select all cover.
    fn shown(&self) -> Vec<usize> {
        let track = |r: &Row| match r {
            Row::Track(i) => Some(*i),
            _ => None,
        };
        self.rows.iter().filter_map(track).collect()
    }

    fn pick(&mut self, i: usize, range: bool, cx: &mut Context<Self>) {
        let shown = self.shown();
        self.picked.toggle(i, &shown, range);
        self.confirm = false;
        cx.notify();
    }

    fn finish_select_all(&mut self) {
        self.select_all = false;
        self.confirm = false;
        let shown = self.shown();
        self.picked.select_all(&shown);
    }

    /// The page's name, for "Playing from".
    fn name(&self) -> Option<String> {
        match &self.data {
            Some(Data::Album(a)) => a.title.clone(),
            Some(Data::Playlist(p)) => p.title.clone(),
            _ => None,
        }
    }

    /// The bar's Remove (`removeSelected`): the ticked rows of your playlist go at once, in one
    /// request, all or nothing, and come back ticked where they were if it fails.
    fn remove_ticked(&mut self, cx: &mut Context<Self>) {
        let (Some(Data::Playlist(p)), Page::Playlist(id)) = (&self.data, &self.page) else {
            return;
        };
        if self.removing
            || self.singles > 0
            || self.select_all
            || self.resorting
            || self.moves.sending
        {
            return super::toast::info(cx, t("common.loading"));
        }
        let id = id.clone();
        // Liked Music's rows are the songs themselves.
        let liked = id == LIKED_MUSIC_ID;
        let rows = p.items.iter().enumerate().filter(|(_, s)| liked || s.set_video_id.is_some());
        let targets: Vec<usize> =
            rows.map(|(i, _)| i).filter(|i| self.picked.keys.contains(i)).collect();
        self.confirm = false;
        if targets.is_empty() {
            return cx.notify();
        }
        if liked && targets.len() > writes::UNLIKE_MAX {
            let max = writes::UNLIKE_MAX.to_string();
            super::toast::info(cx, tf("selection.unlike_max", &[("count", &max)]));
            return cx.notify();
        }
        // From the end, so each place still names its song; then back in order.
        let mut gone: Vec<(usize, SongItem)> =
            targets.iter().rev().filter_map(|&at| Some((at, self.take(at)?))).collect();
        gone.reverse();
        self.picked.clear();
        self.removing = true;
        self.sort_gen += 1;
        cx.notify();
        if liked {
            return self.unlike(gone, cx);
        }
        let tracks: Vec<(String, String)> = gone
            .iter()
            .map(|(_, s)| (s.video_id.clone(), s.set_video_id.clone().unwrap_or_default()))
            .collect();
        let (st, job_id) = (self.state.clone(), id.clone());
        let job = limusic_core::rt::spawn(async move {
            writes::remove_many_from_playlist(&st, &job_id, &tracks).await
        });
        cx.spawn(async move |this, cx| {
            let got = job.await.unwrap_or_else(|e| Err(e.to_string()));
            cx.update(|cx| {
                let n = gone.len() as i64;
                let failed = got.is_err();
                let _ = this.update(cx, |this, cx| {
                    this.removing = false;
                    if failed {
                        for (at, song) in gone {
                            this.put_back(at, song, cx);
                            this.picked.keys.insert(at);
                        }
                    }
                    cx.notify();
                });
                match got {
                    Ok(()) => {
                        super::rating::reindex(cx);
                        let (st, library) =
                            (nav::state(cx), cx.global::<nav::Ui>().library.clone());
                        library.update(cx, |l, cx| {
                            if l.bump_track_count(&st, &id, -n) {
                                cx.notify();
                            }
                        });
                        super::toast::success(cx, t("toasts.removed_from_playlist"));
                    }
                    Err(e) => super::toast::error(cx, e),
                }
            })
        })
        .detach();
    }

    /// The likes behind songs already gone from Liked Music, taken back one at a time
    /// (`writes::unlike_many`): the ones YouTube did not take come back, ticked.
    fn unlike(&mut self, gone: Vec<(usize, SongItem)>, cx: &mut Context<Self>) {
        let ids: Vec<String> = gone.iter().map(|(_, s)| s.video_id.clone()).collect();
        let n = ids.len();
        super::rating::show(&ids, Rating::Indifferent, cx);
        if n > 1 {
            super::toast::info(cx, tf("selection.unliking", &[("count", &n.to_string())]));
        }
        let st = self.state.clone();
        let sent = ids.clone();
        let job = limusic_core::rt::spawn(async move { writes::unlike_many(&st, sent).await });
        cx.spawn(async move |this, cx| {
            let (left, why) = job.await.unwrap_or_else(|e| (ids, Some(e.to_string())));
            // The likes and the library are another account's by now: theirs stay as they are.
            let switched = why.as_deref() == Some(writes::SWITCHED);
            cx.update(|cx| {
                if !switched {
                    super::rating::show(&left, Rating::Like, cx);
                }
                super::rating::reindex(cx);
                let _ = this.update(cx, |this, cx| {
                    this.removing = false;
                    // Each song that did go leaves the ones after it a place further up.
                    let mut out = 0;
                    for (at, song) in gone {
                        if left.contains(&song.video_id) {
                            this.put_back(at - out, song, cx);
                            this.picked.keys.insert(at - out);
                        } else {
                            out += 1;
                        }
                    }
                    cx.notify();
                });
                let (st, library) = (nav::state(cx), cx.global::<nav::Ui>().library.clone());
                library.update(cx, |l, cx| {
                    let gone = n as i64 - left.len() as i64;
                    if !switched && l.bump_track_count(&st, LIKED_MUSIC_ID, -gone) {
                        cx.notify();
                    }
                });
                match why {
                    None => super::toast::success(cx, t("toasts.removed_from_liked")),
                    Some(_) if switched => super::toast::error(cx, t("selection.unlike_switched")),
                    Some(e) => {
                        let e = super::import::error_text(&e, cx);
                        super::toast::error(cx, e)
                    }
                }
            })
        })
        .detach();
    }

    /// Your playlist as the Edit dialog opens on it.
    pub(super) fn edit_seed(&self) -> Option<Edit> {
        let (Some(Data::Playlist(p)), Page::Playlist(id)) = (&self.data, &self.page) else {
            return None;
        };
        Some(Edit {
            id: id.clone(),
            title: p.title.clone(),
            description: p.description.clone(),
            privacy: p.privacy.clone(),
            collaborative: Some(p.collaborative),
            cover: Some(p.cover.clone()),
            thumbnail: p.thumbnail.clone(),
        })
    }

    /// A change from the Edit dialog, shown before YouTube confirms it (or put back after it
    /// refused). The name and the art reach the library row too, so the sidebar follows.
    pub(super) fn apply_edit(&mut self, e: Edit, cx: &mut Context<Self>) {
        let (Some(Data::Playlist(p)), Page::Playlist(id)) = (&mut self.data, &self.page) else {
            return;
        };
        // Pinned: turning collaboration off would otherwise drop the menu the dialog came from.
        p.owned = true;
        let row = e.title.is_some() || e.cover.is_some() || e.thumbnail.is_some();
        let switched = e.collaborative.is_some_and(|on| on != p.collaborative);
        p.title = e.title.or(p.title.take());
        p.description = e.description.or(p.description.take());
        p.privacy = e.privacy.or(p.privacy.take());
        p.collaborative = e.collaborative.unwrap_or(p.collaborative);
        p.cover = e.cover.unwrap_or(p.cover.take());
        p.thumbnail = e.thumbnail.or(p.thumbnail.take());
        if row {
            let (id, title, art) =
                (id.clone(), p.title.clone(), p.cover.clone().or(p.thumbnail.clone()));
            let library = cx.global::<nav::Ui>().library.clone();
            library.update(cx, |l, cx| {
                if let Some(r) = l.playlists.iter_mut().find(|r| r.id == id) {
                    r.title = title.unwrap_or(r.title.clone());
                    r.thumbnail = art;
                    cx.notify();
                }
            });
        }
        if switched {
            self.reread(false, cx);
        }
        cx.notify();
    }

    /// Play the page from the song at `start` (its place in the playlist), or from the top. A
    /// sorted playlist plays in its sort, so it waits for every page first (`ready`): the queue is
    /// a snapshot, and the engine walking the rest in would bring them in YouTube's order. Shuffle
    /// is not held: the engine shuffles the real order. `dynamic` is the header's menu pick, which
    /// implies shuffle either way; `None` leaves the mode to the sticky setting.
    fn play(
        &mut self,
        start: Option<usize>,
        shuffle: bool,
        dynamic: Option<bool>,
        cx: &mut Context<Self>,
    ) {
        // The rows on screen are the order being replaced: a click there names the wrong list.
        if self.resorting {
            return;
        }
        if (!shuffle || self.folds()) && !self.ready() {
            let songs = self.songs();
            let song = start.and_then(|i| songs.get(i));
            self.pending = Some(song.map(|s| (s.video_id.clone(), s.set_video_id.clone())));
            self.pending_mode = (shuffle, dynamic);
            self.more_failed = false; // an explicit play gives a failed page another go
            self.load_rest(cx);
            return cx.notify();
        }
        // The newest play wins: a Play still waiting on the list must not replace it later.
        self.pending = None;
        self.start(start, shuffle, dynamic, cx);
    }

    /// Play now, in the sort on screen, with what is loaded.
    fn start(&self, start: Option<usize>, shuffle: bool, dynamic: Option<bool>, cx: &mut App) {
        if let Some(item) = self.as_recent() {
            super::home::note_recent(&nav::state(cx), &item);
        }
        let (src, start) = self.in_order(start, !shuffle && self.sorting());
        super::queue::remember_art(&src.2, self.art(), cx);
        play_source(src, start, shuffle, dynamic, cx)
    }

    /// The page's songs to play or queue, `sorted` as they are on screen, and where the one at
    /// `start` then is.
    fn in_order(&self, mut start: Option<usize>, sorted: bool) -> (Source, Option<usize>) {
        let mut src = self.source();
        if sorted {
            let order = self.order();
            start = start.and_then(|i| order.iter().position(|&k| k == i));
            src.0 = order.into_iter().filter_map(|i| src.0.get(i).cloned()).collect();
            src.3 = None; // walked in already, and the engine would walk YouTube's order
        }
        // What is folded away on screen is not played either (D128).
        if self.folds() {
            start = super::ai::drop_hidden(&mut src.0, start, |s| self.hides(s));
            src.3 = None;
        }
        (src, start)
    }

    /// The page menu's Play next and Add to queue: the list as it is on screen, sorted and without
    /// what is folded away. It waits for every page where that takes them all, and for Play next
    /// always: the engine walks a list's rest in at the queue's end, not after the songs it added.
    fn queue_page(&mut self, next: bool, cx: &mut Context<Self>) {
        if self.resorting || !self.ready() || (next && self.rest()) {
            super::toast::info(cx, t("common.loading"));
            if !self.once_loaded(Then::Queue(next), cx) {
                self.then.push(Then::Queue(next)); // the play counts, or YouTube's sort
            }
            return;
        }
        self.queue_now(next, cx);
    }

    fn queue_now(&self, next: bool, cx: &mut App) {
        let (src, _) = self.in_order(None, self.sorting());
        super::queue::remember_art(&src.2, self.art(), cx);
        cards::enqueue_list(src, next, cx);
    }

    /// Keeps `then` until every page is in, fetching them. False, and nothing kept, when they are.
    fn once_loaded(&mut self, then: Then, cx: &mut Context<Self>) -> bool {
        if !self.rest() {
            return false;
        }
        self.then.push(then);
        self.more_failed = false; // asked for, so a failed page gets another go
        self.load_rest(cx);
        cx.notify();
        true
    }

    /// What waited for the list, once it is in. Where a page never arrived, the end is the last song
    /// that did, a queue takes what is there and says so, and a move to the bottom is dropped: that
    /// is not where the bottom is.
    fn run_then(&mut self, failed: bool, cx: &mut Context<Self>) {
        if self.then.is_empty() || (!failed && (self.rest() || self.resorting || !self.ready())) {
            return;
        }
        for then in std::mem::take(&mut self.then) {
            match then {
                Then::End if failed => {
                    let Some((_, last)) = self.tracks() else { continue };
                    self.list.scroll_to_reveal_item(last);
                }
                Then::End => self.to_end(cx),
                Then::Queue(next) => {
                    if failed {
                        super::toast::error(cx, t("toasts.partial_playlist_queued"));
                    }
                    self.queue_now(next, cx)
                }
                Then::Bottom(_) if failed => {}
                Then::Bottom(handle) => self.move_to(handle, true, cx),
            }
        }
        cx.notify();
    }

    /// Whether a play can start in the sort on screen: nothing ordered here, or every page and
    /// the play counts it ranks by are in.
    fn ready(&self) -> bool {
        let rest = self.rest();
        // Folded songs stay out of the queue only if the engine walks nothing in after it.
        if rest && self.folds() {
            return false;
        }
        // Most played waits for the counts it was picked with, not an older read.
        let counts = self.plays.is_some() && !self.plays_loading;
        !self.sorting() || (!rest && (self.sort != Key::Plays || counts))
    }

    /// The play that waited for the list, once it is in. A page that never arrived plays what
    /// did, and says so, rather than refusing over one failed request.
    fn play_pending(&mut self, failed: bool, cx: &mut Context<Self>) {
        self.run_then(failed, cx);
        if self.pending.is_none() || (!failed && !self.ready()) {
            return;
        }
        let Some(song) = self.pending.take() else { return };
        let start = song.and_then(|(video, row)| {
            self.songs().iter().position(|s| s.video_id == video && s.set_video_id == row)
        });
        if failed {
            super::toast::error(cx, t("toasts.partial_playlist_queued"));
        }
        let (shuffle, dynamic) = self.pending_mode;
        self.start(start, shuffle, dynamic, cx);
    }

    /// This device's play counts, read again each time (they change as you listen).
    fn load_plays(&mut self, cx: &mut Context<Self>) {
        if self.plays_loading {
            return;
        }
        self.plays_loading = true;
        let st = self.state.clone();
        fetch(
            cx,
            async move { st.db.play_counts(0).into_iter().collect::<HashMap<_, _>>() },
            |this, plays, cx| {
                this.plays_loading = false;
                this.plays = Some(plays);
                if this.sorting() {
                    this.relayout();
                }
                this.play_pending(false, cx);
                cx.notify();
            },
        );
    }

    /// This device's plays of the artist (`id`, their channel), for the header's "Played N times".
    fn load_artist_plays(&mut self, id: String, cx: &mut Context<Self>) {
        let st = self.state.clone();
        let job = async move {
            let songs = st.db.listened_songs(0, chrono::Local::now().timestamp());
            let artists = limusic_core::stats::top_artists(songs, usize::MAX);
            artists.into_iter().find(|a| a.id.as_deref() == Some(id.as_str())).map(|a| a.plays)
        };
        fetch(cx, job, |this, plays, cx| {
            this.artist_plays = plays.filter(|&n| n > 0);
            // The header was measured without the badge.
            if this.artist_plays.is_some() && !this.rows.is_empty() {
                this.list.splice(0..1, 1);
            }
            cx.notify();
        });
    }

    /// A playlist's rows fetched again, laid in under what shows.
    fn take_rows(&mut self, fresh: innertube::PlaylistPage, cx: &mut Context<Self>) {
        if let Some(Data::Playlist(p)) = &mut self.data {
            p.items = fresh.items;
            p.continuation = fresh.continuation;
            p.sort_menu = fresh.sort_menu;
        }
        self.more_failed = false;
        // Ticks name places in the old list; a Select all walking it stops.
        self.picked = Selection::default();
        self.select_all = false;
        self.held = None;
        self.relayout();
        if self.sorting() || self.walk || !self.then.is_empty() {
            self.load_rest(cx);
        }
        self.play_pending(false, cx);
    }

    /// Whether the rows can be fetched again now: with a remove or a move in the air, the list
    /// would bring back what is on its way out.
    fn settled(&self) -> bool {
        !(self.removing || self.singles > 0 || self.moves.sending || self.resorting)
    }

    /// Songs went into this playlist from elsewhere (a menu, the dialog, a drop) while it is on
    /// screen.
    // shortcut: YouTube sends 100 rows at a time, so reading a list scrolled past that again would
    // throw the reader back up: there the song shows on the next visit. Read as many pages as were
    // loaded if that is missed.
    pub(super) fn gained(&mut self, cx: &mut Context<Self>) {
        let whole = matches!(&self.page, Page::Playlist(id) if is_local_playlist(id));
        // Still loading: the answer on its way may be from before the songs went in.
        if self.data.is_some() && (whole || self.songs().len() <= 100) {
            self.reread(true, cx);
        } else {
            self.stale = true;
        }
    }

    /// The rows again, after something other than this page changed them: collaboration was switched
    /// (who added each, and which you may take out), or songs were added.
    /// Quietly, as nobody asked for it: when it cannot be, the next visit has them. `gently` leaves
    /// the list as it is when the answer would untick rows or is shorter than what loaded meanwhile.
    fn reread(&mut self, gently: bool, cx: &mut Context<Self>) {
        self.stale = true;
        let (true, Page::Playlist(id)) = (self.settled(), &self.page) else { return };
        self.sort_gen += 1;
        let (st, id, ask, gen) = (self.state.clone(), id.clone(), self.fetched, self.sort_gen);
        fetch(
            cx,
            async move {
                limusic_core::pages::playlist(&st, id, ask.map(|a| a.0), ask.map(|a| a.1)).await
            },
            move |this, got, cx| match got {
                Ok(fresh) if this.sort_gen == gen && this.settled() => {
                    let cut =
                        fresh.continuation.is_some() && fresh.items.len() < this.songs().len();
                    if gently && (cut || !this.picked.keys.is_empty()) {
                        return;
                    }
                    this.stale = false;
                    this.take_rows(fresh, cx);
                    cx.notify();
                }
                Ok(_) => {}
                Err(e) => tracing::warn!("playlist: rows not read again: {e}"),
            },
        );
    }

    /// Pick a sort or a direction (`applySort`). YouTube owns the order of a list it offers a menu
    /// for, so the rows come back from it, the choice stored first on your own playlist so every
    /// other client follows it; the rest is ordered here, over the whole list.
    fn set_sort(&mut self, key: Key, desc: bool, cx: &mut Context<Self>) {
        if (key, desc) == (self.sort, self.desc) {
            return;
        }
        // A list fetched while a remove is in the air would bring the song back, and twice over if
        // the remove then failed and put it back.
        if self.removing || self.singles > 0 || self.moves.sending {
            return super::toast::info(cx, t("common.loading"));
        }
        let (Some(Data::Playlist(p)), Page::Playlist(id)) = (&self.data, &self.page) else {
            return;
        };
        let prev = (self.sort, self.desc);
        (self.sort, self.desc) = (key, desc);
        let (id, menu) = (id.clone(), p.sort_menu.clone());
        // Liked Music has no editable menu, but YouTube remembers the order it was last asked for.
        let keeps = menu.as_ref().is_some_and(|m| m.editable || id == LIKED_MUSIC_ID);
        let remember = {
            let id = id.clone();
            move |st: &AppState, (k, d): (Key, bool)| {
                sort::remember(st, &id, k, d, keeps && sort::stored_exactly(k, d))
            }
        };
        remember(&self.state, (key, desc));
        if key == Key::Plays {
            self.load_plays(cx);
        }
        // Every pick supersedes the one in the air, a pick that needs no request too.
        self.sort_gen += 1;
        self.resorting = false;
        let ask = (sort::fetch_sort(key), server_desc(key, desc));
        match menu {
            Some(menu) if self.fetched != Some(ask) => {
                let store = if menu.editable { sort::persisted(key, desc) } else { None };
                let gen = self.sort_gen;
                self.resorting = true;
                let st = self.state.clone();
                fetch(
                    cx,
                    async move {
                        let mut kept = Ok(());
                        if let Some(order) = store {
                            kept = match writes::editable_playlist(&st, &id) {
                                Ok(client) => st
                                    .it
                                    .playlist_set_sort(client, &id, order)
                                    .await
                                    .map_err(|e| e.to_string()),
                                Err(e) => Err(e),
                            };
                        }
                        let got =
                            limusic_core::pages::playlist(&st, id, Some(ask.0), Some(ask.1)).await;
                        (kept, got)
                    },
                    move |this, (kept, got), cx| {
                        if this.sort_gen != gen {
                            return; // a newer pick owns the page
                        }
                        this.resorting = false;
                        // The order still applies here; only its carry-over to other clients is lost.
                        if let Err(e) = kept {
                            super::toast::error(cx, tf("toasts.sort_not_saved", &[("error", &e)]));
                        }
                        match got {
                            Ok(fresh) => {
                                this.fetched = Some(ask);
                                this.take_rows(fresh, cx);
                            }
                            // The rows are still the old order, so the old sort is what they show.
                            Err(e) => {
                                (this.sort, this.desc) = prev;
                                remember(&this.state, prev);
                                super::toast::error(cx, tf("toasts.sort_failed", &[("error", &e)]));
                                this.run_then(false, cx);
                            }
                        }
                        cx.notify();
                    },
                );
            }
            _ => {
                self.relayout();
                if self.sorting() {
                    self.load_rest(cx);
                }
                // What waited on the request this pick replaced.
                self.play_pending(false, cx);
            }
        }
        cx.notify();
    }

    /// The page's own picture, which the queue's "Playing from" shows while its songs play.
    fn art(&self) -> Option<String> {
        match &self.data {
            Some(Data::Album(a)) => a.thumbnail.clone(),
            Some(Data::Playlist(p)) => p.cover.clone().or(p.thumbnail.clone()),
            Some(Data::Artist(a)) => a.avatar.clone().or_else(|| a.thumbnail.clone()),
            None => None,
        }
    }

    /// The page as Jump back in's card: an album or a playlist, as its header shows it.
    fn as_recent(&self) -> Option<BrowseItem> {
        let (kind, id, title, subtitle, thumbnail) = match (&self.data, &self.page) {
            (Some(Data::Album(a)), Page::Album(id)) => {
                ("album", id, a.title.clone(), a.artist.clone(), a.thumbnail.clone())
            }
            (Some(Data::Playlist(p)), Page::Playlist(id)) => {
                let art = p.cover.clone().or(p.thumbnail.clone());
                ("playlist", id, p.title.clone(), p.subtitle.clone(), art)
            }
            _ => return None,
        };
        Some(BrowseItem {
            kind,
            id: id.clone(),
            title: title?,
            subtitle,
            thumbnail,
            ..header_item()
        })
    }

    /// Subscribe to the artist or leave them (`toggleSub`): the engine's channel subscription.
    /// Leaving takes the artist out of this machine's library too (`noteLibrary`), or a row the
    /// Tauri app saved there would keep it in the library.
    fn set_subscribed(
        &mut self,
        channel: String,
        card: BrowseItem,
        next: bool,
        cx: &mut Context<Self>,
    ) {
        let name = card.title.clone();
        let st = self.state.clone();
        let job = limusic_core::rt::spawn(async move {
            let client = writes::require_login(&st)?;
            st.it.subscribe(client, &channel, next).await.map_err(|e| e.to_string())
        });
        cx.spawn(async move |this, cx| {
            let answer = job.await.unwrap_or_else(|e| Err(e.to_string()));
            let _ = this.update(cx, |this, cx| match answer {
                Ok(()) => {
                    this.subscribed = Some(next);
                    if !next && limusic_core::saved::set(&this.state.db, &card, false) {
                        let db = this.state.db.clone();
                        cx.global::<nav::Ui>().library.clone().update(cx, |l, cx| {
                            // Its row in Artists goes at the next load, unless the songs keep it.
                            l.saved = limusic_core::saved::list(&db);
                            cx.notify();
                        });
                    }
                    let key = if next { "toasts.subscribed" } else { "toasts.unsubscribed" };
                    let msg = match next {
                        true => tf(key, &[("name", &name)]),
                        false => t(key),
                    };
                    super::toast::success(cx, msg);
                    cx.notify();
                }
                Err(e) => super::toast::error(cx, e),
            });
        })
        .detach();
    }

    /// The artist's Play and Shuffle: their songs playlist when the page names one, else the top
    /// songs shown.
    fn play_artist(&self, shuffle: bool, cx: &mut App) {
        let Some(Data::Artist(a)) = &self.data else { return };
        let Some(pid) = a.top_songs_id.clone() else { return self.start(None, shuffle, None, cx) };
        let (fallback, name) = (a.top_songs.clone(), a.name.clone().unwrap_or_default());
        super::queue::remember_art(&name, self.art(), cx);
        nav::open_player(cx);
        nav::run(cx, move |st| {
            Box::pin(async move {
                let (items, source, more) =
                    match limusic_core::pages::playlist(&st, pid.clone(), None, None).await {
                        Ok(p) if !p.items.is_empty() => {
                            (p.items, Some(pid), rest(p.continuation, p.subtitle.as_deref()))
                        }
                        _ => (fallback, None, None),
                    };
                st.play_tracks(items, None, source, Some(name), shuffle, more, None).await
            })
        });
    }

    /// The artist's Shuffle over the songs of theirs this device has not played yet. A notice first:
    /// the whole list is read before one plays.
    fn play_unheard(&self, cx: &mut App) {
        let Some(Data::Artist(a)) = &self.data else { return };
        let (pid, shown) = (a.top_songs_id.clone(), a.top_songs.clone());
        let (name, art) = (a.name.clone().unwrap_or_default(), self.art());
        super::toast::info(cx, t("toasts.finding_unheard"));
        let list = pid.clone();
        nav::try_run_then(
            cx,
            move |st| async move {
                Ok((None, limusic_core::pages::unheard_songs(&st, list, shown).await))
            },
            move |cx, songs| {
                if songs.is_empty() {
                    return super::toast::info(cx, tf("toasts.all_heard", &[("artist", &name)]));
                }
                super::queue::remember_art(&name, art, cx);
                play_source((songs, pid, name, None), None, true, None, cx);
            },
        );
    }

    /// The page's header: the album's blurred cover, the playlist's backdrop or the artist's hero,
    /// each laid out as its web page draws it.
    fn header(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        match &self.data {
            Some(Data::Album(_)) => self.album_header(window, cx),
            Some(Data::Playlist(_)) => self.playlist_header(window, cx),
            Some(Data::Artist(_)) => self.artist_header(window, cx),
            None => div().h(px(1.)).into_any_element(),
        }
    }

    /// The filter box at the end of the header's buttons, over a list with songs (the web's sits
    /// in the header's top right, where the bigger title now runs).
    fn filter_box(
        &mut self,
        placeholder: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        if self.songs().is_empty() {
            return None;
        }
        let input = match &self.filter {
            Some((input, _)) => input.clone(),
            None => {
                let input = cx.new(|cx| InputState::new(window, cx).placeholder(t(placeholder)));
                let sub = cx.subscribe(&input, |this, input, ev: &InputEvent, cx| match ev {
                    InputEvent::Change => this.set_query(input.read(cx).value().to_string(), cx),
                    // The walk starts when the box takes focus, so it runs while the query is typed.
                    InputEvent::Focus => this.load_rest(cx),
                    _ => {}
                });
                self.filter = Some((input.clone(), sub));
                input
            }
        };
        let (this, field) = (cx.entity().downgrade(), input.clone());
        Some(
            div()
                // Escape empties the box, as the web's does; `set_value` sends no `Change`. An empty
                // box lets Escape through.
                .capture_action(move |_: &Escape, window, cx| {
                    if field.read(cx).value().is_empty() {
                        return;
                    }
                    field.update(cx, |i, cx| i.set_value("", window, cx));
                    let _ = this.update(cx, |this, cx| this.set_query(String::new(), cx));
                    cx.stop_propagation();
                })
                .child(super::library::filter_input(&input, cx)),
        )
    }

    fn set_query(&mut self, value: String, cx: &mut Context<Self>) {
        let query = value.trim().to_lowercase();
        if query == self.query {
            return;
        }
        self.query = query;
        self.layout();
        self.load_rest(cx);
        cx.notify();
    }

    /// `routes/album`, redrawn larger: the cover's wash under a big cover, the title sized to fit,
    /// the artist with their picture, the album's facts as badges, the description, then Play,
    /// Shuffle, select and the ⋮, the filter at the row's end.
    fn album_header(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let wash = self.wash_art(window, cx);
        let filter = self.filter_box("common.search_this_album", window, cx);
        let width = page_width(window, cx);
        let plays = self.your_plays();
        let Some(Data::Album(a)) = &self.data else { return div().into_any_element() };
        let theme = cx.theme();
        let (muted, primary) = (theme.muted_foreground, theme.primary);
        let on_primary = theme.primary_foreground;
        let song = SongItem { thumbnail: a.thumbnail.clone(), ..Default::default() };
        let (side, r) = (art_side(width), theme::radius_xl());
        let art = art_frame(r, cover(&song, side, r, 544, cx), cx);
        let artist = a.artist.clone().map(|name| {
            let runs = SongItem {
                artists: name,
                artist_runs: a.artist_runs.clone(),
                ..Default::default()
            };
            byline("album-artist", &runs, a.artist_thumbnail.clone(), cx)
        });
        // "Album • 2021" and "12 songs • 39 minutes", each part its own badge.
        let head = parts(a.subtitle.as_deref());
        let year = head.last().filter(|y| is_year(y)).cloned();
        let kind = head.first().filter(|k| !is_year(k)).cloned();
        let mut badges =
            vec![badge("Vynil02Icon", kind.unwrap_or_else(|| t("common.album_singular")), cx)];
        badges.extend(year.map(|y| badge("Calendar03Icon", y, cx)));
        let counts = parts(a.second_subtitle.as_deref());
        badges.extend(counts.iter().enumerate().map(|(i, p)| {
            badge(if i == 0 { "MusicNote01Icon" } else { "Clock01Icon" }, p.clone(), cx)
        }));
        if a.explicit {
            badges.push(badge("ExplicitIcon", t("a11y.explicit"), cx));
        }
        badges.extend(plays.map(|n| badge("HeadphonesIcon", played(n), cx)));
        let item = BrowseItem {
            kind: "album",
            id: match &self.page {
                Page::Album(id) => id.clone(),
                _ => String::new(),
            },
            title: a.title.clone().unwrap_or_default(),
            // What a card saved from here shows under its title, as a library card does.
            subtitle: a.artist.clone(),
            thumbnail: a.thumbnail.clone(),
            artist_runs: a.artist_runs.clone(),
            ..header_item()
        };
        let none = a.items.is_empty();
        let description = a.description.clone();
        let songs = a.items.clone();
        let partial = a.continuation.is_some();
        let (play_icon, play_word) = self.play_face();
        let controls = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_3()
            .child(
                // The web writes foreground on primary, dark on red in light themes: the theme's pair reads.
                solid("play", play_icon, t(play_word), primary, on_primary, 24., cx)
                    .disabled(none)
                    .on_click(cx.listener(|this, _, _, cx| this.press_play(cx))),
            )
            .child(shuffle_control(
                self.queue_source(),
                self.shuffle,
                self.shuffle_open,
                none,
                muted,
                cx.entity().downgrade(),
            ))
            .child(
                select::toggle_button(
                    "album-select",
                    self.selecting,
                    none,
                    cx.entity().downgrade(),
                    cx,
                )
                .border_1()
                .border_color(cx.theme().border)
                .size(px(40.)),
            )
            .child(more_button("album-more", muted, cx, {
                let page_item = item.clone();
                move |m, window, cx| {
                    let songs = songs.clone();
                    cards::item_menu_and(
                        m,
                        &page_item,
                        move |m| save_to_playlist(m, songs, partial),
                        window,
                        cx,
                    )
                }
            }));
        let name = a.title.clone().unwrap_or_default();
        let size = title_size(title_width(&name, window), title_room(width, side), width);
        let head = div().min_w_0().child(title(name, size)).children(artist.map(|d| d.mt_3()));
        let tools = filter.map(|f| div().flex().child(f));
        let description = self.description(description, true, 2, cx);
        let r_wash = wash.map(|art| {
            canvas(|_, _, _| {}, move |b, _, window, _| room::stretch(window, b, b, art.clone()))
                .absolute()
                .top_0()
                .left_0()
                .size_full()
        });
        div()
            .w_full()
            .relative()
            .overflow_hidden()
            .children(r_wash)
            .child(div().relative().p_6().pt_10().child(hero(
                width,
                art,
                head,
                badge_row(badges),
                controls,
                description,
                tools,
            )))
            .into_any_element()
    }

    /// This device's plays of the page's songs, a song in it twice counted once; none at zero.
    fn your_plays(&self) -> Option<i64> {
        let plays = self.plays.as_ref()?;
        let mut seen = std::collections::HashSet::new();
        let n: i64 = self
            .songs()
            .iter()
            .filter(|s| seen.insert(s.video_id.as_str()))
            .filter_map(|s| plays.get(&s.video_id))
            .sum();
        (n > 0).then_some(n)
    }

    /// The album's wash, see [`wash`].
    fn wash_art(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Arc<RenderImage>> {
        let Some(Data::Album(a)) = &self.data else { return None };
        let thumbnail = a.thumbnail.clone();
        wash(thumbnail, &mut self.wash, &mut self.spent, window, cx)
    }

    /// A playlist's backdrop: its own cover; a cover nobody picked (YouTube's collage, a local
    /// list's first song) gives way to a song's art. Sharp at 1200, or with Blur playlist headers on
    /// (#461) baked once from the 120 into a blurred wash: the web blurs a 96 live, and the sharp
    /// one is never fetched. Nothing until the wash has baked, as the album's.
    fn playlist_backdrop(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<Div> {
        let (Some(Data::Playlist(p)), Page::Playlist(id)) = (&self.data, &self.page) else {
            return None;
        };
        let local = is_local_playlist(id);
        let own =
            p.cover.clone().or_else(|| p.thumbnail.clone().filter(|t| !local && !is_collage(t)));
        let url = own.or_else(|| self.backdrop.clone())?;
        if !cx.global::<nav::Ui>().panels.read(cx).blur_header {
            let song = SongItem { thumbnail: Some(url), ..Default::default() };
            return cover_src(&song, 1200).map(backdrop_img);
        }
        // The header's height at its minimum, in steps so a resize re-bakes now and then.
        let h = (f32::from(super::page_size(window).height) * 0.38 / 64.).round().max(2.) * 64.;
        let art = wash_with(
            Some(url),
            h,
            24.,
            1.,
            |_, _| 0.,
            &mut self.wash,
            &mut self.spent,
            window,
            cx,
        )?;
        Some(
            div().absolute().inset_0().child(
                canvas(
                    |_, _, _| {},
                    move |b, _, window, _| room::stretch(window, b, b, art.clone()),
                )
                .size_full(),
            ),
        )
    }

    /// `routes/playlist`, redrawn larger: its own cover (else a song's) across the header under
    /// two fades, a big cover, the title sized to fit, who made it, the facts as badges, the
    /// description, then Play, Shuffle, select, the ⋮, and the filter and sort at the row's end.
    fn playlist_header(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let backdrop = self.playlist_backdrop(window, cx);
        let filter = self.filter_box("common.search_this_playlist", window, cx);
        let width = page_width(window, cx);
        let plays = self.your_plays();
        let Some(Data::Playlist(p)) = &self.data else { return div().into_any_element() };
        let Page::Playlist(id) = &self.page else { return div().into_any_element() };
        let theme = cx.theme();
        let (muted, primary, bg) = (theme.muted_foreground, theme.primary, theme.background);
        let on_primary = theme.primary_foreground;
        let local = is_local_playlist(id);
        let (side, r) = (art_side(width), theme::radius_xl());
        let art = if id == ON_REPEAT_ID {
            let mark = div()
                .size(px(side))
                .rounded(r)
                .bg(primary.opacity(0.1))
                .flex()
                .items_center()
                .justify_center()
                .child(icon("ListRestartIcon").size(px(side / 2.)).text_color(primary));
            art_frame(r, mark, cx).into_any_element()
        } else {
            let song = SongItem {
                thumbnail: p.cover.clone().or(p.thumbnail.clone()),
                ..Default::default()
            };
            art_frame(r, cover(&song, side, r, 1200, cx), cx).into_any_element()
        };
        let subtitle = if local {
            match p.items.len() {
                1 => Some(t("library.songs_count_one")),
                n => Some(tf("library.songs_count", &[("count", &n.to_string())])),
            }
        } else if p.continuation.is_none() && !p.items.is_empty() {
            // Every row is in, so they are the count, and it follows a removal (the web's
            // `withSubtitleCount`). Until then YouTube's own count is the only total there is.
            p.subtitle
                .as_deref()
                .filter(|s| !s.is_empty())
                .map(|s| crate::model::with_subtitle_count(s, p.items.len()))
        } else {
            p.subtitle.clone().filter(|s| !s.is_empty())
        };
        let mut badges = Vec::new();
        if local {
            badges.push(badge("ComputerIcon", t("library.on_this_device"), cx));
        }
        if p.collaborative {
            badges.push(badge("UserGroupIcon", t("library.collab"), cx));
        }
        // Imported from a Spotify link, and yours to change: bring it up to date from here.
        if self.spotify.is_some() && (local || super::playlists::editable(id, p, cx)) {
            badges.push(spotify_badge(id.clone(), self.spotify_busy, cx));
        }
        badges.extend(
            match p.privacy.as_deref() {
                Some("PUBLIC") => Some(("Globe02Icon", "common.public")),
                Some("PRIVATE") => Some(("SquareLock02Icon", "common.private")),
                Some("UNLISTED") => Some(("Link04Icon", "common.unlisted")),
                _ => None,
            }
            .map(|(i, k)| badge(i, t(k), cx)),
        );
        // "601 views • 305 tracks • 18+ hours": the parts by place, as `with_subtitle_count`
        // reads them, since the words are in the UI's language. The length comes last when
        // there are two or more.
        let counts = parts(subtitle.as_deref());
        let n = counts.len();
        badges.extend(counts.into_iter().enumerate().map(|(i, part)| {
            let icon_name = match n - i {
                1 if n > 1 => "Clock01Icon",
                1 | 2 => "MusicNote01Icon",
                _ => "ViewIcon",
            };
            badge(icon_name, part, cx)
        }));
        if local {
            badges.extend(local_duration(&p.items).map(|d| badge("Clock01Icon", d, cx)));
        }
        // The newest song's day, once every row is in (a page not yet fetched may hold a newer one).
        let newest = p.items.iter().filter_map(|s| s.added_at).max();
        let updated = newest.filter(|_| p.continuation.is_none()).and_then(|at| {
            use chrono::TimeZone as _;
            chrono::Local.timestamp_opt(at, 0).single().map(|d| d.date_naive())
        });
        badges.extend(updated.map(|d| {
            badge("HistoryIcon", tf("common.updated_on", &[("date", &self.dates.medium(d))]), cx)
        }));
        badges.extend(plays.map(|n| badge("HeadphonesIcon", played(n), cx)));
        let owner = p.owner.clone().map(|o| {
            let runs =
                SongItem { artists: o.text.clone(), artist_runs: vec![o], ..Default::default() };
            byline("playlist-owner", &runs, p.owner_thumbnail.clone(), cx)
        });
        let item = BrowseItem {
            kind: "playlist",
            id: id.clone(),
            title: p.title.clone().unwrap_or_default(),
            thumbnail: p.thumbnail.clone(),
            ..header_item()
        };
        let none = p.items.is_empty();
        let mine = super::playlists::editable(id, p, cx).then(|| (id.clone(), item.title.clone()));
        let page = cx.entity().downgrade();
        let description = p.description.clone().filter(|d| !d.is_empty());
        let long = description.as_ref().is_some_and(|d| d.chars().count() > 120);
        let this = cx.entity().downgrade();
        let card = BrowseItem { subtitle: subtitle.clone(), ..item.clone() };
        let songs = p.items.clone();
        let partial = p.continuation.is_some();
        // Walking the rest in for a sorted play, or waiting on YouTube's sort.
        let preparing = self.pending.is_some() || self.resorting;
        let play_off = none || preparing;
        let (play_icon, play_word) = match preparing {
            true => ("PlayIcon", "common.sorting"),
            false => self.play_face(),
        };
        let controls = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_3()
            .child(
                solid("play", play_icon, t(play_word), primary, on_primary, 24., cx)
                    .disabled(play_off)
                    .when(play_off, |b| b.cursor_default())
                    .on_click(cx.listener(|this, _, _, cx| this.press_play(cx))),
            )
            .child(shuffle_control(
                self.queue_source(),
                self.shuffle,
                self.shuffle_open,
                none,
                muted,
                cx.entity().downgrade(),
            ))
            .child(
                select::toggle_button("playlist-select", self.selecting, none, this.clone(), cx)
                    .border_1()
                    .border_color(cx.theme().border)
                    .size(px(40.)),
            )
            .child(more_button("playlist-more", muted, cx, {
                let page_item = item.clone();
                let savable = !local && id != ON_REPEAT_ID;
                let (follows, spot_id) = (self.spotify, id.clone());
                let on_page: cards::OnPage = {
                    let page = page.clone();
                    Rc::new(move |what, cx| {
                        let _ = page.update(cx, |this, cx| match what {
                            cards::Whole::Play(shuffle) => this.play(None, shuffle, None, cx),
                            cards::Whole::Queue(next) => this.queue_page(next, cx),
                        });
                    })
                };
                move |m, window, cx| {
                    let songs = songs.clone();
                    let library = savable.then(|| library_entry(card.clone(), cx));
                    let m = cards::item_menu_then(
                        m,
                        &page_item,
                        on_page.clone(),
                        move |m| {
                            let m = save_to_playlist(m, songs, partial);
                            match library {
                                Some(entry) => m.separator().item(entry),
                                None => m,
                            }
                        },
                        window,
                        cx,
                    );
                    let m = match (follows, mine.is_some() || local) {
                        (Some(on), true) => m.item(
                            PopupMenuItem::new(t("import.keep_updated"))
                                .icon(Icon::new(Hi("SpotifyIcon")))
                                .checked(on)
                                .on_click({
                                    let (pid, page) = (spot_id.clone(), page.clone());
                                    move |_, _, cx| {
                                        let set = limusic_core::import::set_auto(
                                            &nav::state(cx),
                                            &pid,
                                            !on,
                                        );
                                        match set {
                                            Ok(()) => {
                                                let _ = page.update(cx, |this, cx| {
                                                    this.spotify = Some(!on);
                                                    cx.notify();
                                                });
                                            }
                                            Err(e) => super::toast::error(cx, e),
                                        }
                                    }
                                }),
                        ),
                        _ => m,
                    };
                    match mine.clone() {
                        Some((id, name)) => {
                            super::playlists::owner_items(m, page.clone(), id, name)
                        }
                        None => m,
                    }
                }
            }));
        let tools = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .children(filter)
            .child(div().ml_auto().child(self.sort_controls(none, cx)));
        let name = p.title.clone().unwrap_or_default();
        let size = title_size(title_width(&name, window), title_room(width, side), width);
        let head = div().min_w_0().child(title(name, size)).children(owner.map(|d| d.mt_3()));
        let description = self.description(description, long, 2, cx);
        let min_h = super::page_size(window).height * 0.38;
        div()
            .w_full()
            .relative()
            .overflow_hidden()
            .min_h(min_h)
            .flex()
            .flex_col()
            .justify_end()
            .p_6()
            .pt_10()
            .children(backdrop)
            .children(fade(true, [bg, bg.opacity(0.6), bg.opacity(0.2)]))
            .children(fade(false, [bg, bg.opacity(0.5), bg.opacity(0.)]))
            .child(
                hero(width, art, head, badge_row(badges), controls, description, Some(tools))
                    .relative(),
            )
            .into_any_element()
    }

    /// The columns this list can fill: the picker's options.
    fn available_cols(&self) -> Set {
        match &self.data {
            Some(Data::Album(a)) => columns::available(&a.items, true, false),
            Some(Data::Playlist(p)) => columns::available(&p.items, false, p.collaborative),
            _ => Set::default(),
        }
    }

    /// The header over the songs (`TrackColumns`), laid out exactly as a row is, which keeps every
    /// label over its cells; its picker at the end, over the ⋯. `id` tells the one in the list
    /// from its pinned copy.
    fn columns_header(&self, id: &'static str, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, fg, bg, border) =
            (theme.muted_foreground, theme.foreground, theme.background, theme.border);
        let set = self.cols;
        let open = self.cols_open == Some(id);
        let page = cx.entity();
        let weak = page.downgrade();
        let label = |c: Col| {
            let d = div().truncate().child(c.label());
            match c {
                Col::Album => tracks::share(d, 3.),
                _ => d
                    .flex_none()
                    .w(px(c.width()))
                    .when(matches!(c, Col::Plays | Col::Mine), |d| d.text_center()),
            }
        };
        let picker = Popover::new(id)
            .anchor(Anchor::TopRight)
            .open(open)
            .on_open_change(move |on, _, cx| {
                let _ = weak.update(cx, |this, cx| {
                    this.cols_open = on.then_some(id);
                    cx.notify();
                });
            })
            .trigger(
                button(SharedString::from(format!("{id}-btn")))
                    .custom(ghost(if open { fg } else { muted }, cx))
                    .icon(Icon::new(Hi("ArrowDown01Icon")))
                    .with_size(px(16. / 0.75))
                    .size(px(28.))
                    .rounded(theme::radius_md())
                    .tooltip(t("columns.choose")),
            )
            .p_1()
            .content(move |_, _, cx| column_picker(&page, cx));
        div()
            .w_full()
            .flex()
            .items_center()
            .gap_3()
            .px_2()
            .py_1p5()
            .border_b_1()
            .border_color(border)
            .bg(bg)
            .text_xs()
            .font_weight(FontWeight::MEDIUM)
            .text_color(muted)
            // The rows carry a box in front in select mode, so the labels step right with them.
            .when(self.boxes > 0., |d| d.child(select::box_slot(self.boxes)))
            .child(
                tracks::share(div().flex().items_center().gap_3(), 4.)
                    .child(div().flex_none().w_5().text_center().child("#"))
                    // Starts over the artwork, the way the title column reads in a table.
                    .child(div().min_w_0().truncate().child(t("columns.title"))),
            )
            .children(set.iter().map(label))
            .child(
                div()
                    .flex_none()
                    .w(px(tracks::END_W))
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap_2()
                    // Centred over the length, which every row ends on just before the ⋯.
                    .child(
                        div()
                            .flex_none()
                            .min_w(px(34.))
                            .flex()
                            .justify_center()
                            .child(icon("Clock01Icon").size(px(14.)).text_color(muted)),
                    )
                    // As wide as the rows' ⋯, so the clock sits over the length's centre.
                    .child(div().flex_none().w_8().flex().justify_center().child(picker)),
            )
            .into_any_element()
    }

    /// The sort, at the far end of the header's controls, away from the play buttons (`ml-auto`):
    /// the menu's pick, then its direction.
    fn sort_controls(&self, none: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let (muted, fg) = (cx.theme().muted_foreground, cx.theme().foreground);
        let (key, desc) = (self.sort, self.desc);
        let label = if key == sort::DEFAULT { t("sort.label") } else { key.label() };
        let lit = |on: bool| if on { fg } else { muted };
        let page = cx.entity().downgrade();
        let picker = button("playlist-sort")
            .custom(ghost(lit(key != sort::DEFAULT), cx))
            .px_3()
            .icon(Icon::new(Hi("Sorting01Icon")))
            .label(label)
            .disabled(none)
            .when(none, |b| b.cursor_default())
            // Right-anchored: the button sits at the header's end, so a wider menu opens leftwards.
            .dropdown_menu_with_anchor(Anchor::TopRight, move |mut m, _, _| {
                for k in sort::SORTS {
                    let page = page.clone();
                    m = m.item(PopupMenuItem::new(k.label()).checked(k == key).on_click(
                        move |_: &ClickEvent, _, cx: &mut App| {
                            let _ = page.update(cx, |this, cx| this.set_sort(k, this.desc, cx));
                        },
                    ));
                }
                m
            });
        let dir = t(if desc { "sort.descending" } else { "sort.ascending" });
        let flip = icon_button(
            "playlist-sort-dir",
            "ArrowUpDownIcon",
            16.,
            tf("sort.direction", &[("dir", &dir)]),
            lit(desc),
            cx,
            {
                let page = cx.entity().downgrade();
                move |_, _, cx| {
                    let _ = page.update(cx, |this, cx| this.set_sort(this.sort, !this.desc, cx));
                }
            },
        )
        .disabled(none);
        // Still fetching the pages in between: it goes once they are in.
        let going = self.then.iter().any(|t| matches!(t, Then::End));
        let end = icon_button(
            "playlist-to-end",
            "ArrowDownBigIcon",
            16.,
            t(if going { "common.loading" } else { "player.scroll_to_end" }),
            muted,
            cx,
            cx.listener(|this, _, _, cx| this.to_end(cx)),
        )
        .disabled(none || going);
        div().flex().items_center().child(picker).child(flip).child(end)
    }

    /// `routes/artist`, redrawn (D71): the artist's photograph across a tall hero, clear at the
    /// top and fading into the page only toward its foot; the name in display type sized to fit;
    /// the facts as badges; then Play, the heart (subscribe) and the ⋯. The web's Shuffle sits in
    /// the ⋯ and its Radio beside the top songs; the description closes the page (`Row::About`).
    fn artist_header(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let width = page_width(window, cx);
        let tall = hero_height(window);
        let Some(Data::Artist(a)) = &self.data else { return div().into_any_element() };
        let Page::Artist(id) = &self.page else { return div().into_any_element() };
        let theme = cx.theme();
        let (muted, bg, border) = (theme.muted_foreground, theme.background, theme.border);
        let (primary, on_primary, clear) =
            (theme.primary, theme.primary_foreground, theme.transparent);
        // The banner as YouTube sends it, as the web does: `thumb` would ask for a square crop.
        let src = a.thumbnail.clone().and_then(|t| match t.starts_with("http") {
            true => Some(super::covers::net_at(t, width, tall)),
            false => cover_src(&SongItem { thumbnail: Some(t), ..Default::default() }, 1200),
        });
        let has_picture = src.is_some();
        let art = motion::resolve(&src, window, cx).flatten();
        // Fades in as it lands; one already loaded shows at once.
        let key = SharedString::from(format!("artist-hero-{}", cx.entity_id()));
        let shown =
            motion::arrive(key, art.is_some(), motion::slow(cx), &motion::enter(cx), window, cx);
        let picture = art.map(|art| {
            div().absolute().top_0().left_0().size_full().opacity(shown).child(
                canvas(
                    |_, _, _| {},
                    move |b, _, window, _| {
                        let at = cover_at(b, art.size(0));
                        let mask = Some(gpui::ContentMask { bounds: b });
                        window.with_content_mask(mask, |w| room::stretch(w, at, at, art.clone()))
                    },
                )
                .size_full(),
            )
        });
        // Clear at the top; the page's colour rises from the foot, deep under the words.
        let foot = div()
            .absolute()
            .left_0()
            .right_0()
            .bottom_0()
            .h(relative(0.75))
            .children(fade(true, [bg, bg.opacity(0.78), bg.opacity(0.)]));
        let name = a.name.clone().unwrap_or_default();
        let size = name_size(title_width(&name, window), width - 48., width);
        let fact = |text: &Option<String>| text.clone().filter(|s| !s.trim().is_empty());
        let mut badges = Vec::new();
        badges.extend(fact(&a.subscribers).map(|s| badge("UserGroupIcon", s, cx)));
        badges.extend(fact(&a.monthly_listeners).map(|s| badge("Chart02Icon", s, cx)));
        badges.extend(fact(&a.views).map(|s| badge("ViewIcon", s, cx)));
        badges.extend(self.artist_plays.map(|n| badge("HeadphonesIcon", played(n), cx)));
        let none = a.top_songs.is_empty() && a.top_songs_id.is_none();
        let subscribed = self.subscribed.unwrap_or(a.subscribed);
        let account = self.state.it.is_logged_in();
        let share = ShareItem {
            kind: "artist",
            id: id.clone(),
            title: name.clone(),
            subtitle: fact(&a.subscribers),
            thumbnail: a.avatar.clone().or_else(|| a.thumbnail.clone()),
        };
        let play = button("artist-play")
            .custom(
                ButtonCustomVariant::new(cx)
                    .color(clear)
                    .foreground(on_primary)
                    .hover(bg.blend(primary.opacity(0.9)))
                    .active(primary),
            )
            .bg(primary)
            .icon(Icon::new(Hi("PlayIcon")))
            .with_size(px(24. / 0.75))
            .size(px(56.))
            .rounded_full()
            .tooltip(t("player.play"))
            .disabled(none)
            .on_click(cx.listener(|this, _, _, cx| this.play_artist(false, cx)));
        // The heart keeps the artist: signed in it is the subscription, YouTube Music's only way;
        // signed out it is this machine's library (the web's Save to library there).
        let heart = {
            let library = cx.global::<nav::Ui>().library.clone();
            let on = match account {
                true => subscribed,
                false => library.read(cx).saved.iter().any(|s| s.id == *id),
            };
            let tip = match (account, on) {
                (true, true) => "artist.unsubscribe",
                (true, false) => "artist.subscribe",
                (false, true) => "library.remove_from_library",
                (false, false) => "library.save_to_library",
            };
            let card = BrowseItem {
                kind: "artist",
                id: id.clone(),
                title: name.clone(),
                subtitle: fact(&a.subscribers),
                thumbnail: share.thumbnail.clone(),
                ..header_item()
            };
            let channel = a.channel_id.clone();
            button("artist-subscribe")
                .custom(ghost(if on { primary } else { muted }, cx))
                .border_1()
                .border_color(border)
                .icon(Icon::new(Hi(if on { "FavouriteIconFill" } else { "FavouriteIcon" })))
                .with_size(px(20. / 0.75))
                .size(px(40.))
                .tooltip(t(tip))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if account {
                        this.set_subscribed(channel.clone(), card.clone(), !subscribed, cx)
                    } else {
                        cards::set_in_library(card.clone(), !on, library.clone(), cx);
                        cx.notify();
                    }
                }))
        };
        let this = cx.entity().downgrade();
        let card = BrowseItem {
            kind: "artist",
            id: id.clone(),
            title: name.clone(),
            subtitle: fact(&a.subscribers),
            thumbnail: share.thumbnail.clone(),
            ..header_item()
        };
        let more = more_button("artist-more", muted, cx, {
            let (block_id, block_name) = (id.clone(), name.clone());
            move |m, window, cx| {
                let (shuffle, unheard, radio) = (this.clone(), this.clone(), this.clone());
                let m = m
                    .item(
                        PopupMenuItem::new(t("common.shuffle"))
                            .icon(Icon::new(Hi("ShuffleIcon")))
                            .disabled(none)
                            .on_click(move |_: &ClickEvent, _, cx: &mut App| {
                                let _ = shuffle.update(cx, |this, cx| this.play_artist(true, cx));
                            }),
                    )
                    .item(
                        PopupMenuItem::new(t("artist.shuffle_unheard"))
                            .icon(Icon::new(Hi("EarIcon")))
                            .disabled(none)
                            .on_click(move |_: &ClickEvent, _, cx: &mut App| {
                                let _ = unheard.update(cx, |this, cx| this.play_unheard(cx));
                            }),
                    )
                    .item(
                        PopupMenuItem::new(t("player.start_radio"))
                            .icon(Icon::new(Hi("Radio02Icon")))
                            .on_click(move |_: &ClickEvent, _, cx: &mut App| {
                                let _ = radio.update(cx, |this, cx| this.start_artist_radio(cx));
                            }),
                    )
                    .separator();
                let m = super::share::share_entry(m, share.clone());
                // As every card's menu: a shortcut, and a folder (D127).
                let m = super::shortcuts::menu_entry(m, &card, cx);
                let m = super::folders::menu_entry(m, &card, window, cx);
                // The web's artist ⋮ (`routes/artist`), signed in or not: the channel's browseId
                // is the strongest key the list takes.
                if block_name.trim().is_empty() {
                    return m;
                }
                let (id, name) = (Some(block_id.clone()), block_name.clone());
                // One the lists missed, while the filter is on (D128).
                let ai = super::ai::on(cx)
                    && nav::state(cx).it.ai_artist(id.as_deref(), &name) == innertube::Ai::Clean;
                let (ai_id, ai_name) = (id.clone(), name.clone());
                let m = m.when(ai, |m| {
                    m.item(
                        PopupMenuItem::new(t("ai.mark"))
                            .icon(Icon::new(Hi("AiAudioIcon")))
                            .on_click(move |_: &ClickEvent, _, cx: &mut App| {
                                super::ai::mark(cx, ai_id.clone(), ai_name.clone())
                            }),
                    )
                });
                m.item(
                    PopupMenuItem::new(t("player.block_artist"))
                        .icon(Icon::new(Hi("UserBlock01Icon")))
                        .on_click(move |_: &ClickEvent, _, cx: &mut App| {
                            nav::block_artist(cx, id.clone(), name.clone())
                        }),
                )
            }
        });
        let controls = div().flex().items_center().gap_3().child(play).child(heart).child(more);
        div()
            .w_full()
            .relative()
            .overflow_hidden()
            .when(has_picture, |d| d.min_h(px(tall)))
            .flex()
            .flex_col()
            .justify_end()
            .children(picture)
            .when(has_picture, |d| d.child(foot))
            .child(
                div()
                    .relative()
                    .px_6()
                    .pt_16()
                    .pb_8()
                    .child(title(name, size))
                    .when(!badges.is_empty(), |d| d.child(badge_row(badges).mt_4()))
                    .child(controls.mt_6()),
            )
            .into_any_element()
    }

    fn start_artist_radio(&self, cx: &mut App) {
        let Page::Artist(id) = self.page.clone() else { return };
        let name = match &self.data {
            Some(Data::Artist(a)) => a.name.clone(),
            _ => None,
        };
        nav::start_radio(cx, "artist", id, name);
    }

    /// A description clamped to `lines`, with More / Less under it when `toggle`.
    fn description(
        &self,
        text: Option<String>,
        toggle: bool,
        lines: usize,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let text = text?;
        let (muted, fg) = (cx.theme().muted_foreground, cx.theme().foreground);
        let open = self.expanded;
        Some(
            div()
                .max_w(px(672.))
                .child(
                    div()
                        .text_sm()
                        .text_color(fg.opacity(0.8))
                        .when(!open, |d| d.line_clamp(lines).text_ellipsis())
                        .child(super::widgets::selectable("description", text)),
                )
                .when(toggle, |d| {
                    d.child(
                        div()
                            .id("description-toggle")
                            .mt_1()
                            .cursor_pointer()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(muted)
                            .hover(move |s| s.text_color(fg))
                            .child(
                                t(if open { "common.less" } else { "common.more" }).to_uppercase(),
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.expanded = !this.expanded;
                                cx.notify();
                            })),
                    )
                }),
        )
    }

    /// The artist's top songs (D71): ranked rows beside their newest release, a lead card, and
    /// their radio under it; the songs above both on a narrow page. YouTube gives an artist five
    /// songs at most, which ran as five full-width rows with their plays far off at the end.
    fn top_songs(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let width = page_width(window, cx) - 48.;
        let Some(Data::Artist(a)) = &self.data else { return div().into_any_element() };
        let (muted, fg) = (cx.theme().muted_foreground, cx.theme().foreground);
        let beside = width >= 860.;
        let spot_w = if beside { (width * 0.36).clamp(340., 440.) } else { width.min(440.) };
        let heading = |id: &'static str, text: String| {
            div()
                .id(id)
                .min_w_0()
                .truncate()
                .font_family(theme::heading())
                .text_xl()
                .font_weight(FontWeight::BOLD)
                .child(text)
        };
        let open = |id: String| {
            move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| {
                nav::go(Page::Playlist(id.clone()), cx)
            }
        };
        // The title and See all open the songs playlist when the page names one (Shelf's shape).
        let title = div()
            .mb_3()
            .flex()
            .items_baseline()
            .justify_between()
            .gap_3()
            .child(
                heading("top-songs", t("artist.top_songs"))
                    .when_some(a.top_songs_id.clone(), |d, id| {
                        d.cursor_pointer().hover(|s| s.underline()).on_click(open(id))
                    }),
            )
            .when_some(a.top_songs_id.clone(), |d, id| {
                d.child(
                    div()
                        .id("see-all")
                        .group("see-all")
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap_0p5()
                        .cursor_pointer()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(muted)
                        .hover(move |s| s.text_color(fg))
                        .child(t("common.see_all"))
                        .child(
                            icon("ArrowRight01Icon")
                                .size_3p5()
                                .text_color(muted)
                                .group_hover("see-all", move |s| s.text_color(fg)),
                        )
                        .on_click(open(id)),
                )
            });
        let rows = a.top_songs.iter().enumerate().map(|(i, song)| {
            let this = cx.entity().downgrade();
            let opts = RowOpts {
                index: Some(i),
                active: self.is_now(song, cx),
                plays: true,
                album: true,
                ..Default::default()
            };
            tracks::track_row(
                SharedString::from(format!("track-{i}")),
                song,
                opts,
                tracks::From::List,
                cx,
                move |_, cx| {
                    let _ = this.update(cx, |this, cx| this.play(Some(i), false, None, cx));
                },
            )
        });
        let songs = (!a.top_songs.is_empty())
            .then(|| div().flex_1().min_w_0().child(title).children(rows.collect::<Vec<_>>()));
        let latest = super::artists::newest(a);
        let name = a.name.clone().unwrap_or_default();
        let face = SongItem {
            thumbnail: a.thumbnail.as_deref().map(tracks::square),
            ..Default::default()
        };
        let this = cx.entity().downgrade();
        let radio = radio_row(tf("artist.radio_of", &[("name", &name)]), face, cx, move |cx| {
            let _ = this.update(cx, |this, cx| this.start_artist_radio(cx));
        });
        let head = if latest.is_some() { t("home.latest_release") } else { t("common.radio") };
        let card = latest.map(|item| cards::lead_card(&item, spot_w, "artist-latest", window, cx));
        let has_card = card.is_some();
        let spot = div()
            .w(px(spot_w))
            .flex_none()
            .child(heading("artist-spot", head).mb_3())
            .children(card)
            .child(div().when(has_card, |d| d.mt_4()).child(radio));
        div()
            .w_full()
            .px_6()
            .pt_8()
            .flex()
            .map(|d| if beside { d.items_start().gap_8() } else { d.flex_col().gap_8() })
            .children(songs)
            .child(spot)
            .into_any_element()
    }

    /// The artist's description, closing the page: their picture beside it, four lines and More.
    fn about(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(Data::Artist(a)) = &self.data else { return div().into_any_element() };
        let face = SongItem {
            thumbnail: a.thumbnail.as_deref().map(tracks::square),
            ..Default::default()
        };
        let picture = face.thumbnail.is_some().then(|| cover(&face, 96., px(48.), 192, cx));
        div()
            .w_full()
            .px_6()
            .pt_10()
            .child(
                div()
                    .mb_4()
                    .font_family(theme::heading())
                    .text_xl()
                    .font_weight(FontWeight::BOLD)
                    .child(t("artist.about")),
            )
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap_6()
                    .children(picture.map(|p| div().flex_none().child(p)))
                    .child(div().flex_1().min_w_0().children(self.description(
                        a.description.clone(),
                        true,
                        4,
                        cx,
                    ))),
            )
            .into_any_element()
    }

    /// A click on a song: it plays, or ticks ([`select::ticks`]).
    fn click_row(&mut self, i: usize, tick: Option<bool>, cx: &mut Context<Self>) {
        match tick {
            Some(range) => {
                self.selecting = true;
                self.pick(i, range, cx)
            }
            None => self.play(Some(i), false, None, cx),
        }
    }

    /// The songs in `rows` just landed there.
    fn light(&mut self, rows: Range<usize>) {
        self.landed = rows;
        self.landings += 1;
    }

    /// What the menu of the page's song `i` can do beyond the song's own entries.
    fn row_from(&self, i: usize, cx: &Context<Self>) -> tracks::From {
        let Some(song) = self.songs().get(i) else { return tracks::From::List };
        let this = cx.entity().downgrade();
        let yours = song.set_video_id.clone().filter(|_| self.own).map(|row| {
            let this = this.clone();
            let run = move |act: tracks::Act, cx: &mut App| {
                let row = row.clone();
                let _ = this.update(cx, |this, cx| match act {
                    tracks::Act::Remove => this.remove_track(row, |_| {}, cx),
                    tracks::Act::Top => this.move_to(row, false, cx),
                    tracks::Act::Bottom => this.move_to(row, true, cx),
                });
            };
            let whole = matches!(&self.data, Some(Data::Playlist(p)) if p.continuation.is_none());
            let last = whole && i + 1 == self.songs().len();
            tracks::Yours {
                run: Rc::new(run),
                top: self.movable && i > 0,
                bottom: self.movable && !last,
            }
        });
        let ticked = self.picked.keys.contains(&i);
        match yours {
            // A ticked row's menu saves every ticked song (`rowAdd`), not just its own.
            _ if self.selecting && ticked && self.picked.keys.len() > 1 => {
                let page = this.clone();
                let many = move |cx: &App| {
                    page.upgrade().map(|p| p.read(cx).picked_songs()).unwrap_or_default()
                };
                tracks::From::Picked(Rc::new(many), yours)
            }
            Some(yours) => tracks::From::Playlist(yours),
            None => tracks::From::List,
        }
    }

    fn row(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        match self.rows.get(ix).copied().unwrap_or(Row::Footer) {
            Row::Header => self.header(window, cx),
            Row::Songs => self.top_songs(window, cx),
            Row::AiBanner => self.ai_banner(cx),
            Row::About => self.about(cx),
            Row::Columns => {
                let album = matches!(self.data, Some(Data::Album(_)));
                // The web's lists: the album's `p-6 pt-2`, the playlist's `p-4`.
                div()
                    .map(|d| if album { d.px_6().pt_2() } else { d.px_4().pt_4() })
                    .child(self.columns_header("track-cols", cx))
                    .into_any_element()
            }
            Row::Track(i) => {
                let Some(song) = self.songs().get(i) else { return div().into_any_element() };
                let album = matches!(self.data, Some(Data::Album(_)));
                let this = cx.entity().downgrade();
                let from = self.row_from(i, cx);
                let near = |at: Option<usize>| match self.rows.get(at?) {
                    Some(Row::Track(j)) => Some(*j),
                    _ => None,
                };
                let (above, below) = (near(ix.checked_sub(1)), near(ix.checked_add(1)));
                let pick = (self.boxes > 0.).then(|| self.picked.tick(i, above, below, self.boxes));
                // Its place on screen, the sort and the filter applied: the number it wears. The
                // songs start under the column header.
                let n = ix.saturating_sub(2);
                let cells = Some(tracks::Cells {
                    set: self.cols,
                    mine: self.plays.as_ref().and_then(|p| p.get(&song.video_id).copied()),
                    dates: self.dates,
                });
                // Where it just landed: lit, fading out (`primary/15`).
                let primary = cx.theme().primary;
                let glow = (self.landed.contains(&i) && self.land_t < 1.).then(|| {
                    let tint = primary.opacity(0.15 * (1. - self.land_t));
                    div().absolute().inset_0().rounded(theme::radius_lg()).bg(tint)
                });
                // Where held rows would land: a bar across the edge of the row they go in front of.
                // The last row also draws one below itself, for its end.
                let slot = self.held.as_ref().and_then(|h| h.slot);
                let ends = !matches!(self.rows.get(ix + 1), Some(Row::Track(_)));
                let bar = match slot {
                    Some(at) if at == ix => Some(div().top_0()),
                    Some(at) if at == ix + 1 && ends => Some(div().bottom_0()),
                    _ => None,
                };
                let bar =
                    bar.map(|b| b.absolute().left_2().right_2().h_0p5().rounded_full().bg(primary));
                let held = self.held.as_ref().is_some_and(|h| h.rows.contains(&i));
                div()
                    .map(|d| if album { d.px_6() } else { d.px_4() })
                    // A YouTube sort is in the air: these are the old order (`opacity-50`).
                    .when(self.resorting, |d| d.opacity(0.5))
                    .child(
                        div()
                            .relative()
                            .when(held, |d| d.opacity(0.4))
                            .children(glow)
                            .child(tracks::track_row(
                                SharedString::from(format!("track-{i}")),
                                song,
                                RowOpts {
                                    index: Some(n),
                                    hide_thumb: album,
                                    active: self.is_now(song, cx),
                                    wide: window_width(window, cx) >= 1024.,
                                    select: pick,
                                    columns: cells,
                                    ring: self.ring == Some(ix),
                                    ..Default::default()
                                },
                                from,
                                cx,
                                move |ev, cx| {
                                    let _ = this.update(cx, |this, cx| {
                                        let tick = select::ticks(ev, this.selecting, cx);
                                        this.click_row(i, tick, cx)
                                    });
                                },
                            ))
                            .children(bar),
                    )
                    .into_any_element()
            }
            r @ (Row::PicksHead | Row::Pick(_) | Row::PicksFoot) => self.picks_row(r, window, cx),
            Row::Appears => {
                let n = self.shelves().len();
                let scroll = cards::shelf_scroll(&mut self.shelf_scroll, n);
                div()
                    .pt_8()
                    .child(cards::shelf(
                        "detail-appears",
                        &t("artist.appears_on"),
                        &self.appears,
                        cards::Shape::Cards,
                        None,
                        &scroll,
                        window,
                        cx,
                    ))
                    .into_any_element()
            }
            Row::Shelf(i) => {
                let scroll = cards::shelf_scroll(&mut self.shelf_scroll, i);
                let Some(s) = self.shelves().get(i) else { return div().into_any_element() };
                let items: &[BrowseItem] = &s.items;
                // An album rules its shelves off from its songs (`border-t`).
                let first = i == 0 && matches!(self.data, Some(Data::Album(_)));
                let border = cx.theme().border;
                let more =
                    cards::see_more(s.more_browse_id.clone(), s.more_params.clone(), &s.title);
                // No side padding: a shelf runs to the page's edge and keeps its own margin (D57).
                div()
                    .pt_8()
                    .when(first, |d| d.mt_2().border_t_1().border_color(border))
                    .child(cards::shelf(
                        &format!("detail-{i}"),
                        &s.title,
                        items,
                        cards::Shape::Cards,
                        more,
                        &scroll,
                        window,
                        cx,
                    ))
                    .into_any_element()
            }
            Row::Footer => match (&self.data, &self.error) {
                (None, Some(e)) => {
                    let this = cx.entity().downgrade();
                    div()
                        .px_6()
                        .child(error_state("detail-retry", e, cx, move |_, cx| {
                            let _ = this.update(cx, |this, cx| {
                                this.error = None;
                                this.load(cx);
                                cx.notify();
                            });
                        }))
                        .into_any_element()
                }
                (Some(Data::Album(_) | Data::Playlist(_)), _) if self.songs().is_empty() => {
                    // One of yours, so say how to fill it: the add lives on every song's menu,
                    // nowhere near this page (a new playlist on this machine always opens here).
                    let yours = self.own;
                    div()
                        .px_6()
                        .pb_10()
                        .child(div().p_4().text_sm().text_color(muted).child(t(
                            if matches!(self.data, Some(Data::Album(_))) {
                                "library.empty_album"
                            } else {
                                "library.empty_playlist"
                            },
                        )))
                        .when(yours, |d| {
                            d.child(
                                div()
                                    .px_4()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .gap_3()
                                    .child(
                                        div()
                                            .min_w_0()
                                            .text_sm()
                                            .text_color(muted)
                                            .child(t("library.empty_playlist_hint")),
                                    )
                                    .child(
                                        button("empty-search")
                                            .outline()
                                            .icon(Icon::new(Hi("Search01Icon")))
                                            .label(t("nav.search"))
                                            .px_3()
                                            .flex_none()
                                            .on_click(|_, _, cx| nav::go(Page::Search, cx)),
                                    ),
                            )
                        })
                        .into_any_element()
                }
                (None, None) if matches!(self.page, Page::Artist(_)) => {
                    super::skeleton::artist(hero_height(window)).into_any_element()
                }
                (None, None) => super::skeleton::detail(!matches!(self.page, Page::Album(_)), 8)
                    .into_any_element(),
                _ if self.more_failed => div()
                    .p_3()
                    .flex()
                    .justify_center()
                    .child(
                        button("more-retry")
                            .outline()
                            .px_3()
                            .label(t("common.try_again"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.more_failed = false;
                                this.load_more(cx);
                                cx.notify();
                            })),
                    )
                    .into_any_element(),
                _ if self.loading_more => div()
                    .px_4()
                    .children((0..3).map(|_| super::skeleton::row(true)))
                    .into_any_element(),
                _ if !self.query.is_empty()
                    && !self.rows.iter().any(|r| matches!(r, Row::Track(_))) =>
                {
                    div()
                        .px_6()
                        .pb_10()
                        .child(
                            div().p_4().text_sm().text_color(muted).child(t("common.no_matches")),
                        )
                        .into_any_element()
                }
                _ => div().py_10().into_any_element(),
            },
        }
    }

    /// The footer, under the line saying how many songs from AI artists were folded away.
    fn fold_above(&self, foot: AnyElement, cx: &mut Context<Self>) -> AnyElement {
        if self.ai_hidden == 0 {
            return foot;
        }
        let view = cx.entity().downgrade();
        let line = super::ai::fold_line("detail-ai-show", self.ai_hidden, cx, move |cx| {
            let _ = view.update(cx, |this, cx| {
                this.show_ai = true;
                this.relayout();
                cx.notify();
            });
        });
        div().w_full().child(div().px_4().pt_2().child(line)).child(foot).into_any_element()
    }

    /// An AI artist's banner (D128): what the lists say of them, Not AI, and the list's own form
    /// for a mistake (none for an artist the listener marked).
    fn ai_banner(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some((id, name)) = self.ai_artist() else { return div().into_any_element() };
        let theme = cx.theme();
        let (fg, primary, border) = (theme.foreground, theme.primary, theme.border);
        let card = theme::extra(cx).card;
        let report = super::ai::report_url(&id, &name, cx);
        let words = t(if report.is_some() { "ai.banner" } else { "ai.banner_own" });
        let (allow_id, allow_name) = (id.clone(), name.clone());
        let not_ai =
            button("ai-not-ai").outline().label(t("ai.not_ai")).px_3().flex_none().on_click(
                move |_, _, cx| {
                    super::ai::allow(cx, Some(allow_id.clone()), allow_name.clone());
                    super::toast::success(cx, tf("toasts.not_ai", &[("name", &allow_name)]));
                },
            );
        let report = report.map(|url| {
            button("ai-report")
                .custom(super::widgets::ghost(fg, cx))
                .icon(Icon::new(Hi("LinkSquare02Icon")))
                .label(t("ai.report"))
                .px_3()
                .flex_none()
                .on_click(move |_, _, cx| cx.open_url(url))
        });
        div()
            .w_full()
            .px_6()
            .pt_6()
            .child(
                div()
                    .relative()
                    .p_4()
                    .rounded(theme::radius_xl())
                    .bg(card.blend(primary.opacity(0.08)))
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_3()
                    .child(icon("AiAudioIcon").size(px(20.)).flex_none().text_color(primary))
                    .child(
                        div()
                            .flex_1()
                            .flex_basis(px(240.))
                            .min_w_0()
                            .text_sm()
                            .text_color(fg)
                            .child(words),
                    )
                    .child(
                        div()
                            .ml_auto()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .child(not_ai)
                            .children(report),
                    )
                    // Drawn last, over the edge (SCREENS.md rule 3's border).
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .rounded(theme::radius_xl())
                            .border_1()
                            .border_color(border.blend(primary.opacity(0.2))),
                    ),
            )
            .into_any_element()
    }
}

/// A header's title in the heading face, bold, at `size` (an artist's is the web's `text-5xl`),
/// cut after two lines. The line is 1.2 of the size: the cut clips to the lines, and a tighter
/// one shaved the tails off g, y and p. GPUI has no letter spacing or text shadow, so no
/// `tracking-tight` or `drop-shadow`.
pub(super) fn title(text: String, size: f32) -> Div {
    let line = (size * 1.2).round();
    div()
        .font_family(theme::heading())
        .font_weight(FontWeight::BOLD)
        .text_size(px(size))
        .line_height(px(line))
        .line_clamp(2)
        .text_ellipsis()
        .child(super::widgets::selectable("page-title", text))
}

/// From this page width the cover sits beside everything; under it, beside the title alone.
pub(super) const WIDE: f32 = 1000.;

/// A playlist's header shows its cover blurred (`appearance.blurPlaylistHeader`, #461), off unless
/// turned on. The web keeps it in its localStorage, so this app keeps its own (D5).
pub(super) const BLUR_HEADER_KEY: &str = "native_blur_playlist_header";
/// The Now playing pill, here and in the queue.
pub(super) const NOW_PILL_KEY: &str = "native_now_playing_pill";

/// The narrowest a side panel makes a page: with less left, the panels cover the rest of it.
const MIN_PAGE: f32 = 440.;

/// The page's width, from the window as every page sizes itself (D32): its own last layout lags a
/// resize until something redraws. Less the sidebar, and the side panels the shell lays beside
/// the page from 1024 px up (under that they float over it).
pub(super) fn page_width(window: &Window, cx: &App) -> f32 {
    let w = f32::from(super::page_size(window).width);
    let p = cx.global::<nav::Ui>().panels.read(cx);
    let open = p.show_queue() as u8 + p.show_lyrics() as u8 + p.friends as u8;
    let room = w - super::sidebar::width_in(w);
    if w < 1024. || open == 0 {
        room
    } else {
        (room - super::PANEL_W * open as f32).max(MIN_PAGE)
    }
}

/// The window's width without what the side panels take of it: what a page's steps go by where
/// they are written for the window's (`lg` and the like).
pub(super) fn window_width(window: &Window, cx: &App) -> f32 {
    page_width(window, cx) + super::sidebar::width(window)
}

/// An album's or playlist's cover: wide, a quarter of the page (250 to 320 px); compact, 184
/// beside the title, or 120 on the narrowest pages.
pub(super) fn art_side(width: f32) -> f32 {
    match width {
        w if w >= WIDE => (w * 0.25).clamp(250., 320.),
        w if w >= 560. => 184.,
        _ => 120.,
    }
}

/// A header's cover, lifted off the page: a close shadow and a wide soft one all round, and a
/// hairline of the foreground over the picture's edge, which reads as a lighter rim of the
/// cover's own colour (the border has to sit over the picture: GPUI paints it under children).
pub(super) fn art_frame(r: Pixels, art: impl IntoElement, cx: &App) -> Div {
    let shadow = |y: f32, blur: f32, a: f32| BoxShadow {
        color: gpui::black().opacity(a),
        offset: point(px(0.), px(y)),
        blur_radius: px(blur),
        spread_radius: px(0.),
        inset: false,
    };
    div()
        .relative()
        .flex_none()
        .rounded(r)
        .shadow(vec![shadow(2., 6., 0.3), shadow(14., 40., 0.45)])
        .child(art)
        .child(
            div()
                .absolute()
                .inset_0()
                .rounded(r)
                .border_1()
                .border_color(cx.theme().foreground.opacity(0.14)),
        )
}

/// The width the title has beside the cover: the page less its padding, the cover and the gap.
pub(super) fn title_room(width: f32, side: f32) -> f32 {
    width - 48. - side - if width >= WIDE { 24. } else { 20. }
}

/// The title's width on one line at 64 px in the heading face, bold. Other sizes scale it.
pub(super) fn title_width(text: &str, window: &Window) -> f32 {
    let line = text.replace('\n', " ");
    let run = TextRun {
        len: line.len(),
        font: Font {
            family: theme::heading(),
            weight: FontWeight::BOLD,
            style: FontStyle::Normal,
            features: FontFeatures::default(),
            fallbacks: None,
        },
        ..Default::default()
    };
    f32::from(window.text_system().shape_line(line.into(), px(64.), &[run], None).width())
}

/// The title's size from its width at 64 px: the largest display size whose one line fits
/// `room`, else the largest whose two lines do (a wrap wastes some of the second), else the
/// smallest, cut after two lines. A compact page tops out at 44.
pub(super) fn title_size(at_64: f32, room: f32, width: f32) -> f32 {
    let max = if width >= WIDE { 64. } else { 44. };
    let fits = |s: &f32, lines: f32| *s <= max && at_64 * s / 64. <= room * lines;
    [64., 56., 48., 44., 40.]
        .into_iter()
        .find(|s| fits(s, 1.))
        .or_else(|| [40., 34.].into_iter().find(|s| fits(s, 1.75)))
        .unwrap_or(28.)
}

/// An artist's name (D71): display sizes up to 96 px on a wide page, the largest whose one line
/// fits `room`, else the sizes of an album's title.
fn name_size(at_64: f32, room: f32, width: f32) -> f32 {
    let max = if width >= WIDE { 96. } else { 0. };
    [96., 88., 80., 72.]
        .into_iter()
        .filter(|s| *s <= max)
        .find(|s| at_64 * s / 64. <= room)
        .unwrap_or_else(|| title_size(at_64, room, width))
}

/// The artist hero's height: a little over half the window, within reason.
fn hero_height(window: &Window) -> f32 {
    (f32::from(super::page_size(window).height) * 0.56).clamp(340., 600.)
}

/// Where a picture of `img`'s size lies to cover `b` (`object-fit: cover`), its spare height cut
/// mostly from the foot: a photograph's faces sit high.
fn cover_at(
    b: gpui::Bounds<gpui::Pixels>,
    img: gpui::Size<gpui::DevicePixels>,
) -> gpui::Bounds<gpui::Pixels> {
    let (w, h) = (img.width.0.max(1) as f32, img.height.0.max(1) as f32);
    let (bw, bh) = (f32::from(b.size.width), f32::from(b.size.height));
    let k = (bw / w).max(bh / h);
    let (dw, dh) = (w * k, h * k);
    let origin = b.origin + gpui::point(px((bw - dw) / 2.), px((bh - dh) * 0.3));
    gpui::Bounds::new(origin, gpui::size(px(dw), px(dh)))
}

/// The artist's radio (D71): a quiet row under their latest release, their picture wearing the
/// radio's mark, its name and what it plays. It lights through the hover layer, as a song row does.
fn radio_row(
    name: String,
    face: SongItem,
    cx: &App,
    on: impl Fn(&mut App) + 'static,
) -> AnyElement {
    let key: gpui::ElementId = "artist-radio".into();
    let (name, face) = (SharedString::from(name), Rc::new(face));
    let draw: hover::Draw = {
        let (key, name, face) = (key.clone(), name.clone(), face.clone());
        Rc::new(move |look, _, cx| radio_face(&key, &name, &face, look.t, cx).into_any_element())
    };
    let row =
        radio_face(&key, &name, &face, 0., cx).cursor_pointer().on_click(move |_, _, cx| on(cx));
    hover::report(row, key, draw).into_any_element()
}

fn radio_face(
    id: &gpui::ElementId,
    name: &SharedString,
    face: &SongItem,
    lit: f32,
    cx: &App,
) -> gpui::Stateful<Div> {
    let theme = cx.theme();
    let (muted, fg, primary, on_primary) =
        (theme.muted_foreground, theme.foreground, theme.primary, theme.primary_foreground);
    // Opaque, so the lit copy covers the row under it.
    let card = theme.background.blend(theme::extra(cx).card).blend(theme.accent.opacity(lit));
    let radius = theme::radius_lg();
    // The border is an overlay, not the row's own: a border insets the bounds the hover layer
    // reads, and the lit copy landed a pixel off the row, jumping as it came and went.
    let edge = div().absolute().inset_0().rounded(radius).border_1().border_color(theme.border);
    div()
        .id(id.clone())
        .relative()
        .w_full()
        .h(px(56.))
        .p(px(9.))
        .flex()
        .items_center()
        .gap_3()
        .rounded(radius)
        .bg(card)
        .child(
            div()
                .relative()
                .size(px(40.))
                .flex_none()
                .child(cover(face, 40., px(20.), 96, cx))
                .child(
                    div()
                        .absolute()
                        .right(px(-3.))
                        .bottom(px(-3.))
                        .size(px(18.))
                        .rounded_full()
                        .border_2()
                        .border_color(card)
                        .bg(primary)
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon("Radio02Icon").size(px(10.)).text_color(on_primary)),
                ),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(
                    div().text_sm().font_weight(FontWeight::MEDIUM).truncate().child(name.clone()),
                )
                .child(div().text_xs().text_color(muted).truncate().child(t("artist.radio_hint"))),
        )
        .child(
            div()
                .flex_none()
                .size_8()
                .flex()
                .items_center()
                .justify_center()
                .child(icon("PlayIcon").size(px(16.)).text_color(muted.blend(fg.opacity(lit)))),
        )
        .child(edge)
}

/// The header for the page's width (D66). Wide: the cover beside the title, maker, badges and
/// buttons, whose column ends level with the cover and never rises above its top. Compact: a
/// smaller cover beside the title and maker, the badges and buttons under both. The description
/// and the tools (filter, sort) close it at the page's width.
pub(super) fn hero(
    width: f32,
    art: impl IntoElement,
    head: Div,
    badges: Div,
    controls: Div,
    description: Option<Div>,
    tools: Option<Div>,
) -> Div {
    let top = if width >= WIDE {
        let column = div()
            .min_w_0()
            .flex_1()
            .min_h(px(art_side(width)))
            .flex()
            .flex_col()
            .justify_end()
            .child(head)
            .child(badges.mt_4())
            .child(controls.mt_5());
        div().flex().items_start().gap_6().child(art).child(column)
    } else {
        div()
            .flex()
            .flex_col()
            .child(div().flex().items_center().gap_5().child(art).child(head.flex_1()))
            .child(badges.mt_5())
            .child(controls.mt_5())
    };
    div()
        .flex()
        .flex_col()
        .child(top)
        .children(description.map(|d| d.mt_6()))
        .children(tools.map(|d| d.mt_6()))
}

/// A header's wash of `thumbnail` (`thumb(.., 96)` at 50%, `blur-2xl`, under `from-background
/// via-background/75 to-background/40` bottom to top), see [`wash_with`].
pub(super) fn wash(
    thumbnail: Option<String>,
    kept: &mut Option<(u64, Arc<RenderImage>)>,
    spent: &mut Option<Arc<RenderImage>>,
    window: &mut Window,
    cx: &mut App,
) -> Option<Arc<RenderImage>> {
    let fade = |_: f32, v: f32| if v > 0.5 { 0.75 + 0.5 * (v - 0.5) } else { 0.4 + 0.7 * v };
    wash_with(thumbnail, 240., 40., 0.5, fade, kept, spent, window, cx)
}

/// `thumbnail` blurred as `blur` CSS pixels blur it, at `alpha` under `fade` (`room::wash_at`),
/// baked for the page's width in steps and stretched over a header whose height `h` it guesses:
/// nothing in it is sharp. A playlist's blurred backdrop (#461) is the cover whole at 24 px, its
/// two fades drawn over it. `kept` holds the bake and what it was baked from; until a new cover
/// has loaded the last one stays. The bake it replaces waits in `spent` a frame before its
/// texture is dropped.
#[allow(clippy::too_many_arguments)]
pub(super) fn wash_with(
    thumbnail: Option<String>,
    h: f32,
    blur: f32,
    alpha: f32,
    fade: fn(f32, f32) -> f32,
    kept: &mut Option<(u64, Arc<RenderImage>)>,
    spent: &mut Option<Arc<RenderImage>>,
    window: &mut Window,
    cx: &mut App,
) -> Option<Arc<RenderImage>> {
    thumbnail.as_ref()?;
    let song = SongItem { thumbnail, ..Default::default() };
    let bg = cx.theme().background.to_rgb();
    let width = ((f32::from(super::page_size(window).width) - super::sidebar::width(window))
        / 128.)
        .round()
        .max(4.)
        * 128.;
    let key = motion::hash((
        &song.thumbnail,
        width as u32,
        h as u32,
        [bg.r, bg.g, bg.b].map(f32::to_bits),
    ));
    let stale = kept.as_ref().is_none_or(|(k, _)| *k != key);
    let cover = stale.then(|| motion::resolve(&cover_src(&song, 120), window, cx)).flatten();
    if let Some(cover) = cover {
        let art = cover
            .and_then(|c| room::rgba(&c))
            .map(|c| (key, room::wash_at(&c, bg, width, h, blur, alpha, fade)));
        if let Some((_, old)) = std::mem::replace(kept, art) {
            if let Some(older) = spent.replace(old) {
                let _ = window.drop_image(older);
            }
        }
    }
    kept.as_ref().map(|(_, a)| a.clone())
}

/// Who made the page: their picture, then the name or names, each linking to its channel.
fn byline(id: &'static str, runs: &SongItem, picture: Option<String>, cx: &App) -> Div {
    let face = SongItem { thumbnail: picture, ..Default::default() };
    div()
        .min_w_0()
        .flex()
        .items_center()
        .gap_2()
        .text_base()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(cx.theme().foreground)
        .when(face.thumbnail.is_some(), |d| d.child(cover(&face, 28., px(14.), 120, cx)))
        .child(artist_line(id, runs, None, cx))
}

/// One fact about the page in a pill (the year, the length, your plays): its icon and a few
/// words, on a veil of the page's background so it reads over a playlist's picture too.
pub(super) fn badge(
    icon_name: &'static str,
    label: impl Into<SharedString>,
    cx: &App,
) -> AnyElement {
    let (fg, bg) = (cx.theme().foreground, cx.theme().background);
    let label = label.into();
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap_1p5()
        .h(px(26.))
        .px_2p5()
        .rounded(theme::radius_4xl())
        .bg(bg.opacity(0.35))
        .border_1()
        .border_color(fg.opacity(0.14))
        .text_xs()
        .font_weight(FontWeight::MEDIUM)
        .text_color(fg.opacity(0.9))
        .child(icon(icon_name).size(px(13.)).text_color(fg.opacity(0.7)))
        .child(super::widgets::selectable(label.clone(), label))
        .into_any_element()
}

/// "From Spotify · Update" (#375): the badge's look in the primary, and a click brings the
/// playlist up to date with its Spotify playlist.
fn spotify_badge(id: String, busy: bool, cx: &App) -> AnyElement {
    let primary = cx.theme().primary;
    let word = t(if busy { "import.updating" } else { "import.update" });
    div()
        .id("spotify-update")
        .flex()
        .flex_none()
        .items_center()
        .gap_1p5()
        .h(px(26.))
        .px_2p5()
        .rounded(theme::radius_4xl())
        .bg(primary.opacity(0.15))
        .text_xs()
        .font_weight(FontWeight::MEDIUM)
        .text_color(primary)
        .when(busy, |d| d.opacity(0.6))
        .when(!busy, |d| {
            d.cursor_pointer().on_click(move |_, _, cx| super::import::update(id.clone(), cx))
        })
        .tooltip(|window, cx| {
            gpui_component::tooltip::Tooltip::new(t("import.update_tooltip")).build(window, cx)
        })
        .child(icon("SpotifyIcon").size(px(13.)).text_color(primary))
        .child(t("import.from_spotify"))
        .child(div().opacity(0.7).child(word))
        .into_any_element()
}

pub(super) fn badge_row(badges: Vec<AnyElement>) -> Div {
    div().flex().flex_wrap().items_center().gap_1p5().children(badges)
}

/// A subtitle's parts ("Album • 2021" is two), trimmed, the empty ones dropped.
fn parts(subtitle: Option<&str>) -> Vec<String> {
    subtitle
        .unwrap_or_default()
        .split('\u{2022}')
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(str::to_owned)
        .collect()
}

fn is_year(s: &str) -> bool {
    s.len() == 4 && s.bytes().all(|b| b.is_ascii_digit())
}

/// Total length of a local playlist's tracks, formatted like the queue's time left; `None` when
/// no track has a length, any track lacks one (to avoid showing a misleading partial sum), or the
/// total rounds to under a minute.
fn local_duration(items: &[SongItem]) -> Option<String> {
    let mut secs = 0.;
    for song in items {
        secs += song.duration.as_deref().and_then(clock_secs)?;
    }
    let label = super::queue::format_left(secs);
    (!label.is_empty()).then_some(label)
}

/// "Played 34 times": this device's plays of the page's songs.
fn played(n: i64) -> String {
    match n {
        1 => t("common.played_once"),
        n => tf("common.played_times", &[("count", &n.to_string())]),
    }
}

/// A header's filled pill (`rounded-full px-* py-2.5 text-sm font-semibold hover:opacity-90`):
/// `text` on `fill`, `pad` either side.
pub(super) fn solid(
    id: &'static str,
    icon_name: &'static str,
    label: String,
    fill: Hsla,
    text: Hsla,
    pad: f32,
    cx: &App,
) -> Button {
    let theme = cx.theme();
    let variant = ButtonCustomVariant::new(cx)
        .color(theme.transparent)
        .foreground(text)
        .hover(theme.background.blend(fill.opacity(0.9)))
        .active(fill);
    button(id)
        .custom(variant)
        .bg(fill)
        .icon(Icon::new(Hi(icon_name)))
        .label(label)
        .h(px(40.))
        .px(px(pad))
        .font_weight(FontWeight::SEMIBOLD)
}

/// A header's ⋮ (`h-10 w-10 rounded-full border text-muted-foreground`): the page's menu, which
/// starts from the item's own (`ItemMenu.svelte`) and adds what only the page can act on.
pub(super) fn more_button(
    id: &'static str,
    muted: Hsla,
    cx: &App,
    menu: impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static,
) -> impl IntoElement {
    button(id)
        .custom(ghost(muted, cx))
        .border_1()
        .border_color(cx.theme().border)
        .icon(Icon::new(Hi("MoreVerticalIcon")))
        .with_size(px(20. / 0.75))
        .size(px(40.))
        .tooltip(t("a11y.more_options"))
        .dropdown_menu_with_anchor(Anchor::TopLeft, menu)
}

/// A page menu's "Save to playlist": every song the page holds, not just the rows scrolled past.
fn save_to_playlist(menu: PopupMenu, songs: Vec<SongItem>, partial: bool) -> PopupMenu {
    if songs.is_empty() {
        return menu;
    }
    menu.item(
        PopupMenuItem::new(t("player.save_to_playlist"))
            .icon(Icon::new(Hi("PlayListAddIcon")))
            .on_click(move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                super::picker::open_many(songs.clone(), partial, window, cx)
            }),
    )
}

/// A playlist menu's library row: save it, or take it back out. The header's button on the web,
/// kept in the menu here, where the page has its other actions. Read as the menu opens, so it says
/// what the library holds now.
fn library_entry(card: BrowseItem, cx: &App) -> PopupMenuItem {
    let library = cx.global::<nav::Ui>().library.clone();
    let saved = library.read(cx).has(&card);
    PopupMenuItem::new(t(if saved {
        "library.remove_from_library"
    } else {
        "library.save_to_library"
    }))
    .icon(Icon::new(Hi(if saved { "BookmarkMinus02Icon" } else { "BookmarkAdd02Icon" })))
    .on_click(move |_: &ClickEvent, _, cx: &mut App| {
        cards::set_in_library(card.clone(), !saved, library.clone(), cx)
    })
}

/// A three-stop fade (`bg-gradient-to-t` when `up`, else `bg-gradient-to-r`) as two halves: GPUI's
/// gradients take two stops.
pub(super) fn fade(up: bool, [from, via, to]: [Hsla; 3]) -> [Div; 2] {
    let half = |d: Div, a: Hsla, b: Hsla| {
        let angle = if up { 0. } else { 90. };
        d.absolute().bg(linear_gradient(angle, linear_color_stop(a, 0.), linear_color_stop(b, 1.)))
    };
    if up {
        [
            half(div().left_0().right_0().bottom_0().h(relative(0.5)), from, via),
            half(div().left_0().right_0().top_0().h(relative(0.5)), via, to),
        ]
    } else {
        [
            half(div().top_0().bottom_0().left_0().w(relative(0.5)), from, via),
            half(div().top_0().bottom_0().right_0().w(relative(0.5)), via, to),
        ]
    }
}

/// A picture across its box (`absolute inset-0 h-full w-full object-cover`). An `img` takes its
/// picture's proportions for any size that isn't fixed (a percentage height counts), so it grows
/// into a flex column here, with no minimum, where nothing but the box's height is left to it.
fn backdrop_img(src: gpui::ImageSource) -> Div {
    div()
        .absolute()
        .inset_0()
        .flex()
        .flex_col()
        .child(img(src).w_full().flex_1().min_h_0().object_fit(gpui::ObjectFit::Cover))
}

/// YouTube's 2x2 collage of a playlist's first songs (`COLLAGE` in routes/playlist): off yt3 with an
/// `=s<size>` suffix, where a cover somebody chose comes as `=w..-h..` or off i.ytimg.
fn is_collage(url: &str) -> bool {
    (url.contains("yt3.ggpht.com/") || url.contains("yt3.googleusercontent.com/"))
        && url.split("=s").skip(1).any(|r| r.starts_with(|c: char| c.is_ascii_digit()))
}

/// Take a song out of one of your playlists, by its row there (`set_video_id`), and say how it
/// went. `done` runs with whether it did.
pub(super) fn remove_song(
    playlist: String,
    video: String,
    row: String,
    done: impl FnOnce(bool, &mut App) + 'static,
    cx: &mut App,
) {
    let (st, id) = (nav::state(cx), playlist.clone());
    let job = limusic_core::rt::spawn(async move {
        writes::remove_from_playlist(&st, &id, &video, &row).await
    });
    cx.spawn(async move |cx| {
        let got = job.await.unwrap_or_else(|e| Err(e.to_string()));
        let _ = cx.update(|cx| {
            done(got.is_ok(), cx);
            if let Err(e) = got {
                return super::toast::error(cx, e);
            }
            super::rating::reindex(cx);
            let (st, library) = (nav::state(cx), cx.global::<nav::Ui>().library.clone());
            library.update(cx, |l, cx| {
                if l.bump_track_count(&st, &playlist, -1) {
                    cx.notify();
                }
            });
            super::toast::success(cx, t("toasts.removed_from_playlist"));
        });
    })
    .detach();
}

/// The header's page as a card, for its ⋮ menu.
/// The filter's match (`filterTracks`): `query`, already lowercased, in the title, the artists or
/// the album.
fn matches(song: &SongItem, query: &str) -> bool {
    let has = |s: &str| s.to_lowercase().contains(query);
    query.is_empty()
        || has(&song.title)
        || has(&song.artists)
        || song.album.as_deref().is_some_and(has)
}

pub(super) fn header_item() -> BrowseItem {
    BrowseItem {
        kind: "album",
        id: String::new(),
        title: String::new(),
        subtitle: None,
        thumbnail: None,
        duration: None,
        album_id: None,
        artist_runs: Vec::new(),
        play_count: None,
        is_video: false,
        explicit: false,
        is_upload: false,
        avatar: None,
    }
}

/// One of the songs' art, picked at random (`pickCover`).
fn any_cover(items: &[SongItem]) -> Option<String> {
    let with: Vec<&String> = items.iter().filter_map(|s| s.thumbnail.as_ref()).collect();
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos() as usize);
    (!with.is_empty()).then(|| with[nanos % with.len()].clone())
}

/// Songs, the playlist behind them, the name "Playing from" shows, the rest of the list to walk.
pub(super) type Source = (Vec<SongItem>, Option<String>, String, Option<Rest>);

/// Play a page's songs from `start` (none: the top, or a random one when shuffled).
/// The direction to ask YouTube for. Its own order has none, and "Most played" ranks that order:
/// reversing either is done here.
fn server_desc(key: Key, desc: bool) -> bool {
    desc && !matches!(key, Key::Plays | Key::Server(innertube::PlaylistSort::Default))
}

pub(super) fn play_source(
    src: Source,
    start: Option<usize>,
    shuffle: bool,
    dynamic: Option<bool>,
    cx: &mut App,
) {
    let (items, source, name, more) = src;
    if items.is_empty() {
        return;
    }
    nav::open_player(cx);
    nav::run(cx, move |st| {
        Box::pin(async move {
            st.play_tracks(items, start, source, Some(name), shuffle, more, dynamic).await
        })
    });
}

/// The queue plays the page `source` names (`playingFrom` in `player.svelte.ts`).
fn plays(queue: &Queue, source: Option<&str>) -> bool {
    source.is_some_and(|id| queue.source_id.as_deref().map(bare) == Some(bare(id))) && within(queue)
}

/// The queue plays On Repeat, which has no id to give it: only its name, in English from its page
/// and in the window's language from a card.
fn plays_on_repeat(queue: &Queue) -> bool {
    let named = |name: &str| name == "On Repeat" || name == t("library.on_repeat");
    queue.source_id.is_none() && queue.source_name.as_deref().is_some_and(named) && within(queue)
}

/// The queue is still in the page it was started from. The first row autoplay added ends that page:
/// the queue still names it, but plays another.
fn within(queue: &Queue) -> bool {
    queue.items.get(queue.current).is_some_and(|row| !row.autoplay)
}

/// The album and the playlist the queue plays from, as their cards know them. An album goes by its
/// page, where the queue holds its audio playlist: each of its own songs carries the page's id, one
/// put between them may be another album's. On Repeat goes by the id only its card has.
pub(super) fn source_of(queue: &Queue) -> (Option<String>, Option<String>) {
    if plays_on_repeat(queue) {
        return (None, Some(ON_REPEAT_ID.into()));
    }
    let from = queue.source_id.clone().filter(|_| within(queue));
    if !from.as_deref().is_some_and(|id| bare(id).starts_with("OLAK5uy_")) {
        return (None, from);
    }
    let own = |r: &&SongItem| !(r.queued || r.queued_end || r.suggested || r.autoplay);
    (queue.items.iter().find(own).and_then(|r| r.album_id.clone()), from)
}

/// Pauses or resumes the list the queue plays, for that list's own Play button. False once it has
/// run out: it starts over.
pub(super) fn toggle_list(cx: &mut App) -> bool {
    let ui = cx.global::<nav::Ui>();
    if ran_out(ui.queue.read(cx), ui.playback.read(cx)) {
        return false;
    }
    nav::run(cx, |st| Box::pin(async move { st.resume_or_toggle().await }));
    true
}

/// The queue's last song played to its end and nothing followed. Resuming would only play that one
/// song again.
fn ran_out(queue: &Queue, playback: &Playback) -> bool {
    !playback.playing
        && queue.current + 1 >= queue.items.len()
        && playback.duration > 0.
        && playback.position + 1. >= playback.duration
}

/// The mode the queue plays `source` in, or none when it plays another page, or autoplay has moved
/// past this page's end (`shuffleModeFor` in `player.svelte.ts`).
fn shuffle_now(queue: &Queue, source: Option<&str>) -> Option<Shuffle> {
    if !plays(queue, source) {
        return None;
    }
    Some(match (queue.shuffle, queue.dynamic) {
        (false, _) => Shuffle::Off,
        (true, false) => Shuffle::On,
        (true, true) => Shuffle::Dynamic,
    })
}

/// Whether YouTube hands out another page of this playlist for as long as it is asked: the mixes it
/// makes for a listener (#1091). The playlists its editors make carry a mix's prefix, and end.
fn endless(id: &str) -> bool {
    is_mix(Some(id)) && !id.strip_prefix("VL").unwrap_or(id).starts_with("RDCLAK5uy_")
}

/// Whether a page can offer dynamic shuffle: it needs a YouTube playlist behind it to seed the
/// radio from. A playlist on this machine, On Repeat, an album on this machine and a mix (`VLRD…`)
/// have none, the same rule core's `QueueState::dynamic_allowed` applies to the queue.
fn shuffle_offer(source: Option<&str>) -> bool {
    source.is_some_and(|id| id != ON_REPEAT_ID && !is_local_playlist(id) && !is_mix(Some(id)))
}

/// What a pick from a page's shuffle menu does (`shuffleFrom` in `player.svelte.ts`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ShufflePlan {
    /// The mode is already on for the page that's playing.
    Noop,
    /// The queue plays this page: change its mode in place, and the song carries on.
    InPlace(Shuffle),
    /// The queue plays something else, or nothing: start this page from the top, shuffled.
    Start(Shuffle),
}

fn shuffle_plan(now: Option<Shuffle>, mode: Shuffle) -> ShufflePlan {
    match now {
        Some(now) if now == mode => ShufflePlan::Noop,
        Some(_) => ShufflePlan::InPlace(mode),
        None => ShufflePlan::Start(mode),
    }
}

/// A page header's Shuffle pill (`ShuffleMenu.svelte`): where the page has a radio to draw
/// suggestions from, it opens the two modes, and where it has none it shuffles straight away as
/// the button always has. It wears the dynamic mark once that is the mode on, and lights in the
/// primary colour while the queue plays this page shuffled.
fn shuffle_control(
    source: Option<String>,
    now: Option<Shuffle>,
    open: bool,
    disabled: bool,
    muted: Hsla,
    page: WeakEntity<DetailPage>,
) -> AnyElement {
    let offered = shuffle_offer(source.as_deref());
    let dynamic = now == Some(Shuffle::Dynamic);
    let lit = now.is_some_and(|mode| mode != Shuffle::Off);
    let variant =
        if lit { button("shuffle").primary().outline() } else { button("shuffle").outline() };
    let pill = variant
        .icon(Icon::new(Hi(if dynamic { "DynamicShuffleIcon" } else { "ShuffleIcon" })))
        .label(t("common.shuffle"))
        .h(px(40.))
        .px(px(20.))
        .font_weight(FontWeight::SEMIBOLD)
        .tooltip(t(if dynamic { "player.dynamic_shuffle" } else { "common.shuffle" }))
        .disabled(disabled)
        // The chevron says the click opens a menu before it is clicked, and points back up while
        // the menu is out, as the player view's does in the bar.
        .when(offered, |pill| {
            let chevron = if open { "ArrowUp01Icon" } else { "ArrowDown01Icon" };
            pill.child(Icon::new(Hi(chevron)).size(px(14.)).text_color(muted))
        });
    if !offered {
        return pill
            .on_click(move |_, _, cx| {
                let _ = page.update(cx, |this, cx| this.play(None, true, None, cx));
            })
            .into_any_element();
    }
    // Below the pill, left edges aligned, as the header's ⋯ opens its own.
    let (in_menu, in_open) = (page.clone(), page);
    pill.dropdown_menu_with_anchor(Anchor::TopLeft, move |menu, _, cx| {
        let (primary, muted) = (cx.theme().primary, cx.theme().muted_foreground);
        let row = |mode: Shuffle, icon: &'static str, label: &'static str, hint: &'static str| {
            let (on, page) = (now == Some(mode), in_menu.clone());
            let (label, hint) = (t(label), t(hint));
            PopupMenuItem::element(move |_, _| {
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .child(
                        div()
                            .truncate()
                            .when(on, |d| d.text_color(primary).font_weight(FontWeight::MEDIUM))
                            .child(label.clone()),
                    )
                    .child(div().text_xs().text_color(muted).child(hint.clone()))
            })
            .icon(Icon::new(Hi(icon)))
            .checked(on)
            .on_click(move |_, _, cx| {
                let _ = page.update(cx, |this, cx| this.pick_shuffle(mode, cx));
            })
        };
        // The tick goes on the right, so each row keeps its own mark on the left.
        menu.max_w(px(320.))
            .check_side(Side::Right)
            .item(row(Shuffle::On, "ShuffleIcon", "player.shuffle", "player.shuffle_hint"))
            .item(row(
                Shuffle::Dynamic,
                "DynamicShuffleIcon",
                "player.dynamic_shuffle",
                "player.dynamic_shuffle_hint",
            ))
    })
    .on_open_change(move |open, _, cx| {
        let _ = in_open.update(cx, |this, cx| {
            if this.shuffle_open != *open {
                this.shuffle_open = *open;
                cx.notify();
            }
        });
    })
    .into_any_element()
}

impl Picking for DetailPage {
    /// The selection bar shows: in select mode, out of the way of a row being dragged.
    fn bar_up(&self) -> bool {
        self.selecting && self.held.is_none()
    }

    /// What the bar shows.
    fn bar_state(&self, cx: &App) -> select::Bar {
        let shown = self.shown();
        let complete = !self.rest();
        let all =
            complete && !shown.is_empty() && shown.iter().all(|k| self.picked.keys.contains(k));
        // Until the last page is in, the rows on screen are not the number to offer: YouTube's own
        // count stands in, unless a filter narrows it (typing one walks the list anyway).
        let offer = match &self.data {
            Some(Data::Playlist(p)) if !complete && self.query.is_empty() => p
                .subtitle
                .as_deref()
                .and_then(crate::model::subtitle_count)
                .map_or(shown.len(), |n| n as usize),
            _ => shown.len(),
        };
        let liked = matches!(&self.page, Page::Playlist(id) if id == LIKED_MUSIC_ID);
        let mine = liked || self.mine(cx);
        select::Bar {
            count: self.picked.keys.len(),
            hidden: self.picked.hidden(&shown),
            all: (!all).then_some(offer),
            walking: self.select_all,
            // Likes go back one at a time: queueing and saving do not wait for them.
            busy: (self.removing && !liked) || self.singles > 0,
            remove: mine.then_some(self.confirm),
        }
    }

    /// The ticked songs, in the list's order (the sort's, when there is one).
    fn picked_songs(&self) -> Vec<SongItem> {
        let songs = self.songs();
        let picked = self.order().into_iter().filter(|i| self.picked.keys.contains(i));
        picked.filter_map(|i| songs.get(i).cloned()).collect()
    }

    /// Into or out of select mode. Leaving drops what was ticked.
    fn set_selecting(&mut self, on: bool, cx: &mut Context<Self>) {
        self.selecting = on;
        if !on {
            self.clear_selection(cx);
        }
        cx.notify();
    }

    /// Every row, the pages a long playlist still lacks fetched first.
    fn select_all(&mut self, cx: &mut Context<Self>) {
        if self.select_all {
            return;
        }
        match &self.data {
            Some(Data::Playlist(_)) if self.rest() && !self.more_failed => {
                self.select_all = true;
                self.load_rest(cx);
            }
            _ => self.finish_select_all(),
        }
        cx.notify();
    }

    /// Untick everything. Also the newer instruction over a Select all still fetching.
    fn clear_selection(&mut self, cx: &mut Context<Self>) {
        self.picked.clear();
        self.select_all = false;
        self.confirm = false;
        cx.notify();
    }

    fn source(&self, cx: &mut Context<Self>) -> Option<String> {
        let name = self.name();
        if let Some(name) = &name {
            super::queue::remember_art(name, self.art(), cx);
        }
        name
    }

    fn confirm_remove(&mut self, cx: &mut Context<Self>) {
        self.confirm = true;
        cx.notify();
    }

    fn remove_selected(&mut self, cx: &mut Context<Self>) {
        self.remove_ticked(cx)
    }
}

impl Render for DetailPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Hover copies follow their rows as the list scrolls (D85).
        super::hover::follow_list(&self.list);
        // The AI filter changed (the switch, a correction): fold again, no new fetch.
        if super::ai::stale(&mut self.ai_seen, cx) {
            self.relayout();
        }
        let id = SharedString::from(format!("landed-{}", cx.entity_id()));
        self.land_t =
            motion::arrive(id, self.landings, motion::CARD_ZOOM, &motion::enter(cx), window, cx);
        let id = SharedString::from(format!("boxes-{}", cx.entity_id()));
        let (dur, ease) = (motion::normal(cx), motion::enter(cx));
        self.boxes = motion::follow(id, self.selecting, dur, ease, true, window, cx);
        if self.picked.fading() {
            window.request_animation_frame();
        }
        self.own = self.mine(cx);
        self.movable = self.reorderable(cx);
        if !cx.has_active_drag() && self.held.as_ref().is_some_and(|h| !h.touch) {
            self.held = None; // it ended somewhere this page did not hear about
        }
        let stop = self.watch_cursor(window, cx);
        self.step_glide(window, cx);
        // The pinned column header says what it covers of the list.
        hover::uncover();
        let album = matches!(self.data, Some(Data::Album(_)));
        // Which columns fit goes by the list's own width (`fitColumns`), so it follows the sidebar
        // and the queue panel as well as the window. The row at the top is always laid out.
        let top = self.list.logical_scroll_top();
        let width = self.list.bounds_for_item(top.item_ix).map_or_else(
            || f32::from(super::page_size(window).width) - super::sidebar::width(window),
            |b| f32::from(b.size.width),
        ) - if album { 48. } else { 32. };
        let chosen = columns::chosen(cx);
        self.cols = columns::fit(self.available_cols().and(chosen), width);
        if self.cols.has(Col::Mine) && self.plays.is_none() {
            self.load_plays(cx);
        }
        // Sticky (`sticky top-0`): once the header has scrolled up past the top, a copy of it
        // stays over the rows.
        let at = self.rows.iter().position(|r| matches!(r, Row::Columns));
        let pad = px(if album { 8. } else { 16. });
        let stuck =
            at.is_some_and(|c| top.item_ix > c || (top.item_ix == c && top.offset_in_item > pad));
        let pinned = stuck.then(|| {
            div()
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .occlude()
                .bg(cx.theme().background)
                .map(|d| if album { d.px_6() } else { d.px_4() })
                .child(
                    canvas(|b, _, _| hover::cover(b), |_, _, _, _| {})
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full(),
                )
                .child(self.columns_header("track-cols-pinned", cx))
        });
        div()
            .id("detail-page")
            .size_full()
            .relative()
            .on_drag_move(cx.listener(|this, ev, window, cx| this.drag_moved(ev, window, cx)))
            .on_drop(cx.listener(|this, d: &Dragged, window, cx| {
                this.dropped(d, window.mouse_position(), cx)
            }))
            // Let go outside the list, or on nothing: the bar goes.
            .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, cx| this.end_drag(cx)))
            .child(
                // Room under the last row for the player bar's card, which floats over the page
                // (D72).
                list(
                    self.list.clone(),
                    cx.processor(|this, ix, window, cx| {
                        let row = this.row(ix, window, cx);
                        if ix + 1 == this.rows.len() {
                            this.fold_above(row, cx)
                        } else {
                            row
                        }
                    }),
                )
                .size_full()
                .pb(px(super::bar_h())),
            )
            .children(stop)
            .children(pinned)
            .children(self.watch_picks(cx))
            .children(self.watch_playing(cx))
            .when(self.movable, |d| d.child(reorder::touch_layer(cx.entity().downgrade())))
            .children(self.touch_card(cx))
    }
}

/// The column picker's list (`TrackColumns`): what this list can fill, each with its box. It
/// stays open while you tick, like any checklist; the choice holds on every list.
fn column_picker(page: &Entity<DetailPage>, cx: &mut App) -> AnyElement {
    let avail = page.read(cx).available_cols();
    let chosen = columns::chosen(cx);
    let (muted, accent) = (cx.theme().muted_foreground, cx.theme().accent);
    div()
        .min_w(px(192.))
        .flex()
        .flex_col()
        .child(
            div()
                .px_2()
                .pt_1p5()
                .pb_1()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(muted)
                .child(t("columns.label")),
        )
        .children(avail.iter().map(|c| {
            let page = page.clone();
            div()
                .id(("track-col", c as usize))
                .flex()
                .items_center()
                .justify_between()
                .gap_6()
                .rounded(theme::radius_md())
                .px_2()
                .py_1p5()
                .text_sm()
                .cursor_pointer()
                .hover(move |s| s.bg(accent))
                .child(c.label())
                .child(select::check(f32::from(chosen.has(c)), cx))
                .on_click(move |_, window, cx| {
                    columns::toggle(c, cx);
                    page.update(cx, |_, cx| cx.notify());
                    window.refresh();
                })
        }))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A queue row as the mirror holds it: a video id, and whether autoplay added it.
    fn row(video_id: &str, autoplay: bool) -> SongItem {
        SongItem { video_id: video_id.into(), autoplay, ..Default::default() }
    }

    fn queue(source: Option<&str>, shuffle: bool, dynamic: bool, rows: Vec<SongItem>) -> Queue {
        Queue {
            items: rows,
            shuffle,
            dynamic,
            source_id: source.map(str::to_owned),
            ..Default::default()
        }
    }

    /// The same queue with the playing row moved: what a page's queue looks like once autoplay has
    /// taken it past the page's own songs.
    fn at(mut q: Queue, current: usize) -> Queue {
        q.current = current;
        q
    }

    #[test]
    fn nothing_waits_for_the_end_of_a_mix() {
        assert!(endless("VLRDTMAK5uy_mySupermix"));
        assert!(endless("RDAMVMxyz"));
        // An editors' playlist ends, so a play that leaves songs out still takes all of it.
        assert!(!endless("VLRDCLAK5uy_abc"));
        assert!(!endless("VLPL123"));
        assert!(!endless(LIKED_MUSIC_ID));
    }

    #[test]
    fn shuffle_offer_needs_a_youtube_radio() {
        // An album's audio playlist, or a playlist on YouTube: a radio to seed from.
        assert!(shuffle_offer(Some("OLAK5uy_kAlbumAudioPlaylist")));
        assert!(shuffle_offer(Some("PLREmix123")));
        // A playlist on this machine, On Repeat's id, no page id at all, and a mix, which is all
        // suggestions already, have none.
        assert!(!shuffle_offer(Some("LOCALPLAYLIST:7")));
        assert!(!shuffle_offer(Some(ON_REPEAT_ID)));
        assert!(!shuffle_offer(None));
        assert!(!shuffle_offer(Some("VLRDCLAK5uy_mix")));
    }

    #[test]
    fn shuffle_snapshot_names_the_mode_playing_the_page() {
        let rows = || vec![row("a", false), row("b", false)];
        let playing = |shuffle, dynamic| queue(Some("PL1"), shuffle, dynamic, rows());
        assert_eq!(shuffle_now(&playing(false, false), Some("PL1")), Some(Shuffle::Off));
        assert_eq!(shuffle_now(&playing(true, false), Some("PL1")), Some(Shuffle::On));
        assert_eq!(shuffle_now(&playing(true, true), Some("PL1")), Some(Shuffle::Dynamic));
        // Another page's queue, or none: nothing to draw.
        assert_eq!(shuffle_now(&playing(true, false), Some("PL2")), None);
        assert_eq!(shuffle_now(&playing(true, false), None), None);
        // Autoplay past this page's end keeps the page's id on the queue but plays something else.
        let past = queue(Some("PL1"), true, false, vec![row("a", false), row("b", true)]);
        assert_eq!(shuffle_now(&at(past, 1), Some("PL1")), None);
        // An empty queue names a page but has no row to stand on.
        assert_eq!(shuffle_now(&queue(Some("PL1"), true, false, Vec::new()), Some("PL1")), None);
    }

    #[test]
    fn a_page_knows_the_queue_plays_it() {
        let rows = || vec![row("a", false), row("b", true)];
        let from = |source| queue(source, false, false, rows());
        assert!(plays(&from(Some("PL1")), Some("PL1")));
        assert!(plays(&from(Some("PL1")), Some("VLPL1")), "the library lists it with a VL");
        assert!(!plays(&from(Some("PL1")), Some("PL2")));
        assert!(!plays(&from(None), None), "an artist's page has no source to match");
        assert!(!plays(&at(from(Some("PL1")), 1), Some("PL1")), "autoplay took over");
        // On Repeat has only its name, and a playlist called the same has an id.
        let named = |source| Queue { source_name: Some("On Repeat".into()), ..from(source) };
        assert!(plays_on_repeat(&named(None)));
        assert!(!plays_on_repeat(&named(Some("PL1"))));
        assert!(!plays_on_repeat(&from(None)));
        assert!(!plays_on_repeat(&at(named(None), 1)));
    }

    #[test]
    fn a_card_knows_the_queue_plays_from_it() {
        let of = |id, album: &str| SongItem { album_id: Some(album.into()), ..row(id, false) };
        let rows = || {
            let next = SongItem { queued: true, ..of("n", "MPREother") };
            vec![next, of("a", "MPRE1"), row("b", true)]
        };
        let from = |source, current| source_of(&at(queue(source, false, false, rows()), current));
        let some = |id: &str| Some(id.to_owned());
        let album = "OLAK5uy_1";
        assert_eq!(from(Some(album), 1), (some("MPRE1"), some(album)));
        assert_eq!(from(Some(album), 0), (some("MPRE1"), some(album)), "a song put in between");
        assert_eq!(from(Some(album), 2), (None, None), "autoplay took over");
        assert_eq!(from(Some("PL1"), 1), (None, some("PL1")), "a playlist with the album's song");
        assert_eq!(from(None, 1), (None, None));
        let repeat = Queue {
            source_name: Some("On Repeat".into()),
            ..queue(None, false, false, vec![of("a", "MPRE1")])
        };
        assert_eq!(source_of(&repeat), (None, some(ON_REPEAT_ID)));
    }

    #[test]
    fn a_list_that_ran_out_starts_over() {
        let q = |current| {
            at(queue(None, false, false, vec![row("a", false), row("b", false)]), current)
        };
        let pb = |playing, position| Playback {
            playing,
            position,
            duration: 200.,
            ..Default::default()
        };
        assert!(ran_out(&q(1), &pb(false, 199.8)));
        assert!(!ran_out(&q(1), &pb(false, 120.)), "paused in the last song");
        assert!(!ran_out(&q(1), &pb(true, 199.8)), "still playing");
        assert!(!ran_out(&q(0), &pb(false, 199.8)), "another song follows");
        assert!(!ran_out(&q(1), &Playback::default()), "nothing loaded yet: a restored queue");
    }

    #[test]
    fn picking_the_mode_already_on_changes_nothing() {
        let shuf = Shuffle::On;
        let dyn_shuf = Shuffle::Dynamic;
        assert_eq!(shuffle_plan(Some(shuf), shuf), ShufflePlan::Noop);
        assert_eq!(shuffle_plan(Some(dyn_shuf), dyn_shuf), ShufflePlan::Noop);
    }

    #[test]
    fn picking_another_mode_switches_in_place_while_the_page_plays() {
        assert_eq!(
            shuffle_plan(Some(Shuffle::On), Shuffle::Dynamic),
            ShufflePlan::InPlace(Shuffle::Dynamic)
        );
        assert_eq!(
            shuffle_plan(Some(Shuffle::Off), Shuffle::On),
            ShufflePlan::InPlace(Shuffle::On)
        );
        assert_eq!(
            shuffle_plan(Some(Shuffle::Dynamic), Shuffle::On),
            ShufflePlan::InPlace(Shuffle::On)
        );
    }

    #[test]
    fn picking_a_mode_from_another_page_starts_the_page() {
        assert_eq!(shuffle_plan(None, Shuffle::On), ShufflePlan::Start(Shuffle::On));
        assert_eq!(shuffle_plan(None, Shuffle::Dynamic), ShufflePlan::Start(Shuffle::Dynamic));
    }

    #[test]
    fn a_title_takes_the_largest_size_that_fits() {
        // 400 px wide at 64: one line at 64 on a wide page, 44 at most on a compact one.
        assert_eq!(title_size(400., 500., 1200.), 64.);
        assert_eq!(title_size(400., 500., 800.), 44.);
        // Too long for one line at 40: two lines at the largest size they hold.
        assert_eq!(title_size(1000., 500., 1200.), 40.);
        assert_eq!(title_size(1500., 500., 1200.), 34.);
        assert_eq!(title_size(3000., 500., 1200.), 28.);
    }

    #[test]
    fn an_artist_name_runs_to_display_sizes_only_on_a_wide_page() {
        // "J. Cole" at 64 is about 230 px: 96 fits a wide page's 1100.
        assert_eq!(name_size(230., 1100., 1200.), 96.);
        // 800 px at 64 is 1200 at 96, too wide for 1100: 88 fits.
        assert_eq!(name_size(800., 1100., 1200.), 88.);
        // Past 72, an album title's sizes; a compact page never goes past them.
        assert_eq!(name_size(1200., 1100., 1200.), 56.);
        assert_eq!(name_size(230., 700., 800.), 44.);
    }

    #[test]
    fn a_hero_picture_covers_its_box_and_keeps_its_top() {
        let b = gpui::Bounds::new(gpui::point(px(0.), px(0.)), gpui::size(px(1000.), px(500.)));
        // 2:1 into 2:1: exactly the box.
        assert_eq!(cover_at(b, gpui::size(gpui::DevicePixels(2000), gpui::DevicePixels(1000))), b);
        // 4:3 is too tall: full width, 250 px spare, 30% of it cut from the top.
        let at = cover_at(b, gpui::size(gpui::DevicePixels(400), gpui::DevicePixels(300)));
        assert_eq!((at.size.width, at.size.height), (px(1000.), px(750.)));
        assert_eq!((at.origin.x, at.origin.y), (px(0.), px(-75.)));
        // 4:1 is too wide: full height, centred.
        let at = cover_at(b, gpui::size(gpui::DevicePixels(2000), gpui::DevicePixels(500)));
        assert_eq!((at.origin.x, at.size.height), (px(-500.), px(500.)));
    }

    #[test]
    fn the_filter_finds_title_artist_or_album() {
        let song = SongItem {
            title: "Blue Line".into(),
            artists: "Kay".into(),
            album: Some("Night Drives".into()),
            ..Default::default()
        };
        assert!(matches(&song, ""));
        assert!(matches(&song, "blue"));
        assert!(matches(&song, "kay"));
        assert!(matches(&song, "drives"));
        assert!(!matches(&song, "red"));
    }

    #[test]
    fn only_youtubes_collage_counts_as_one() {
        assert!(is_collage("https://yt3.ggpht.com/abc=s576"));
        assert!(is_collage("https://yt3.googleusercontent.com/x/y=s1200-c-k"));
        assert!(!is_collage("https://yt3.ggpht.com/abc=w544-h544-l90-rj"));
        assert!(!is_collage("https://i.ytimg.com/vi/abc/hqdefault.jpg"));
    }

    #[test]
    fn a_local_playlist_sums_its_track_lengths() {
        let song = |duration: Option<&str>| SongItem {
            duration: duration.map(str::to_owned),
            ..Default::default()
        };
        assert_eq!(local_duration(&[]), None);
        assert_eq!(local_duration(&[song(Some("0:20"))]), None);
        assert_eq!(
            local_duration(&[song(Some("3:30")), song(Some("1:02:30"))]),
            Some("1 hr 6 min".into())
        );
        assert_eq!(
            local_duration(&[song(Some("2:00")), song(None), song(Some("4:00"))]),
            None,
            "missing duration hides partial total"
        );
        assert_eq!(
            local_duration(&[song(Some("2:00")), song(Some("bad"))]),
            None,
            "invalid duration hides partial total"
        );
    }
}
