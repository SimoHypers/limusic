//! Library (`routes/library/+page.svelte`): the account's playlists, albums and artists as card
//! grids, the saved songs and the uploads as track lists (`LibrarySongs.svelte`), and the music on
//! this machine (`LocalMusic.svelte`). One `list`: the title and the tabs scroll away with what is
//! under them, and a library of thousands of songs only draws the rows on screen.

use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    canvas, div, img, list, prelude::*, px, Anchor, AnyElement, App, ClickEvent, Context, Corners,
    ElementId, Entity, FontWeight, ListAlignment, ListState, PathPromptOptions, RenderImage, Rgba,
    ScrollHandle, SharedString, Subscription, Window,
};
use gpui_component::button::ButtonVariants as _;
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_component::tab::{Tab as KitTab, TabBar};
use gpui_component::{ActiveTheme as _, Disableable as _, Icon};
use image::RgbaImage;
use innertube::{BrowseItem, Rating, SongItem};
use limusic_core::local::LocalLibrary;
use limusic_core::state::{is_local_playlist, AppState, ON_REPEAT_ID};
use limusic_core::stats::Heard;
use limusic_core::writes::LIKED_MUSIC_ID;

use super::detail::{play_source, Source};
use super::hover::{self, Draw};
use super::nav::{self, fetch};
use super::stats::Dates;
use super::tracks::{self, Hi, RowOpts};
use super::widgets::{
    button, cover, cover_for, cover_src, error_state, ghost, icon, icon_button, icon_tab,
};
use super::{cards, motion, rating, room, skeleton, toast};
use crate::i18n::{t, tf};
use crate::model::{hidden, rest, Library, LOCAL_MUSIC, YOUR_SONGS, YOUR_UPLOADS};
use crate::theme;

/// YouTube's own Library ▸ Songs (despite the name) and Uploads ▸ Songs. Both browse like a
/// playlist with no header and page the same way.
const LIBRARY_SONGS_ID: &str = "FEmusic_liked_videos";
const LIBRARY_UPLOADS_ID: &str = "FEmusic_library_privately_owned_tracks";

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    All,
    Playlists,
    Albums,
    Artists,
    Songs,
    Uploads,
    Local,
}

const TABS: [(Tab, &str, &str); 7] = [
    (Tab::All, "common.all", "SquareStackIcon"),
    (Tab::Playlists, "library.playlists_tab", "Playlist02Icon"),
    (Tab::Albums, "library.albums_tab", "MusicNoteSquare02Icon"),
    (Tab::Artists, "library.artists_tab", "UserSharingIcon"),
    (Tab::Songs, "library.songs_tab", "MusicNote01Icon"),
    (Tab::Uploads, "library.uploads_tab", "CloudUploadIcon"),
    (Tab::Local, "library.local_tab", "DriveIcon"),
];

/// Library ▸ Artists: the artists behind your songs, or the ones you subscribe to.
#[derive(Clone, Copy, PartialEq)]
enum Who {
    Artists,
    Subscriptions,
}

/// Library ▸ Uploads: the songs, or the albums. The web's third tab, All, was the first twenty of
/// one over the other: two taps less, one list too many.
#[derive(Clone, Copy, PartialEq)]
enum Up {
    Songs,
    Albums,
}

/// Library ▸ Playlists: all of them, the account's, or the ones kept on this machine. Offered
/// only while there are both (past the web, D39: it mixed them with a small mark on each).
#[derive(Clone, Copy, PartialEq)]
enum Where {
    All,
    Account,
    Device,
}

impl Where {
    /// On Repeat is this machine's own count of what plays, so it lives here too.
    fn holds(self, p: &BrowseItem) -> bool {
        let device = is_local_playlist(&p.id) || p.id == ON_REPEAT_ID;
        match self {
            Where::All => true,
            Where::Account => !device,
            Where::Device => device,
        }
    }
}

/// A list of cards with its own filter, sort and view.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Slot {
    Playlists,
    Albums,
    Artists,
    Subscriptions,
    UploadAlbums,
}

const SLOTS: [Slot; 5] =
    [Slot::Playlists, Slot::Albums, Slot::Artists, Slot::Subscriptions, Slot::UploadAlbums];

impl Slot {
    /// The sorts it offers. A playlist has no plays of its own to count: only where a play
    /// started from it (Jump back in's list) says it was played.
    fn sorts(self) -> &'static [Sort] {
        use Sort::*;
        match self {
            Slot::Playlists => &[Added, Played, Title, Maker],
            Slot::Albums | Slot::UploadAlbums => &[Added, Played, Plays, Title, Maker],
            Slot::Artists | Slot::Subscriptions => &[Added, Played, Plays, Title],
        }
    }

    fn placeholder(self) -> &'static str {
        match self {
            Slot::Playlists => "library.search_playlists",
            Slot::Albums | Slot::UploadAlbums => "library.search_albums",
            Slot::Artists | Slot::Subscriptions => "library.search_artists",
        }
    }

    /// What an empty one says.
    fn empty(self) -> &'static str {
        match self {
            Slot::Playlists => "library.no_saved_playlists",
            Slot::Albums => "library.no_saved_albums",
            Slot::Artists => "library.no_artists",
            Slot::Subscriptions => "library.no_subscriptions",
            Slot::UploadAlbums => "library.no_upload_albums",
        }
    }

    /// What its cards' ids are made from.
    fn key(self) -> &'static str {
        match self {
            Slot::Playlists => "lib-playlists",
            Slot::Albums => "lib-albums",
            Slot::Artists => "lib-artists",
            Slot::Subscriptions => "lib-subs",
            Slot::UploadAlbums => "lib-up-albums",
        }
    }

    /// Its sort's key in the settings (D5: the native app's own).
    fn setting(self) -> &'static str {
        match self {
            Slot::Playlists => "native_library_sort_playlists",
            Slot::Albums => "native_library_sort_albums",
            Slot::Artists => "native_library_sort_artists",
            Slot::Subscriptions => "native_library_sort_subscriptions",
            Slot::UploadAlbums => "native_library_sort_uploads",
        }
    }
}

/// How a list of cards is ordered. `Added` is YouTube's own order, newest save first.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Sort {
    Added,
    Played,
    Plays,
    Title,
    Maker,
}

impl Sort {
    fn name(self) -> &'static str {
        match self {
            Sort::Added => "added",
            Sort::Played => "played",
            Sort::Plays => "plays",
            Sort::Title => "title",
            Sort::Maker => "maker",
        }
    }

    fn parse(name: &str) -> Option<Sort> {
        [Sort::Added, Sort::Played, Sort::Plays, Sort::Title, Sort::Maker]
            .into_iter()
            .find(|s| s.name() == name)
    }

    fn label(self, slot: Slot) -> String {
        t(match self {
            Sort::Added => "library.sort_added",
            Sort::Played => "library.sort_played",
            Sort::Plays => "sort.plays",
            Sort::Title => "sort.title",
            Sort::Maker if slot == Slot::Playlists => "library.sort_creator",
            Sort::Maker => "sort.artist",
        })
    }
}

/// The overview's shelves (the All tab), top to bottom.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Shelf {
    /// Liked Music, On Repeat and the newest album saved, as wide cards in their covers' light.
    Lead,
    /// What plays last started from (Home's Jump back in).
    Recent,
    Playlists,
    Albums,
    Artists,
}

/// How many cards Quick access holds: a row's worth, so its cards keep Top picks' size.
const QUICK: usize = 10;

const SHELVES: [Shelf; 5] =
    [Shelf::Lead, Shelf::Recent, Shelf::Playlists, Shelf::Albums, Shelf::Artists];

/// The grid or list view of every list of cards, kept between sessions.
const VIEW_SETTING: &str = "native_library_view";

/// Upload albums: asked for when their tab opens, as most accounts have none.
#[derive(Default)]
struct UploadAlbums {
    items: Vec<BrowseItem>,
    loading: bool,
    loaded: bool,
    error: Option<String>,
}

/// Which load a failure belongs to, for its retry.
#[derive(Clone, Copy, PartialEq)]
enum Half {
    Playlists,
    Extras,
    Uploads,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Row {
    /// The title and the tabs.
    Head,
    /// All: one shelf of the overview.
    Shelf(Shelf),
    /// Artists, Uploads and Playlists: the line tabs under the main ones.
    Sub,
    /// A list of cards: its filter, sort and view.
    Tools,
    /// Above cards that did load: the half of the library that didn't, with its retry.
    Notice,
    /// A grid with no cards: loading, failed or empty.
    Grid,
    /// The n-th row of the grid's cards. Its own item, so only the rows on screen are built.
    Cards(usize),
    /// The list view's n-th item.
    Item(usize),
    /// Songs and Uploads: the covers, the play buttons and the filter over the list.
    Band,
    /// Local: the folders card.
    Folders,
    /// Local: the play buttons, the three views and the filter.
    LocalBar,
    /// The n-th song the filter lets through.
    Song(usize),
    /// Under it all: a note, a skeleton, the next page loading, a retry.
    Foot,
}

/// Library ▸ Songs or Uploads: the pages loaded so far, and what the filter lets through.
struct Songs {
    id: &'static str,
    filter: Entity<InputState>,
    items: Vec<SongItem>,
    /// The next page.
    more: Option<String>,
    /// Indexes into `items`.
    shown: Vec<usize>,
    loading: bool,
    loaded: bool,
    error: Option<String>,
    loading_more: bool,
    more_failed: bool,
    /// The filter was opened. It can only match rows that have arrived, so from then on every
    /// page comes in behind it (#316).
    walk: bool,
    /// Saved or taken out while the first page was on its way, which may not know of it.
    late: Vec<SongItem>,
}

impl Songs {
    fn new(id: &'static str, window: &mut Window, cx: &mut App) -> Self {
        Songs {
            id,
            filter: cx
                .new(|cx| InputState::new(window, cx).placeholder(t("common.search_your_songs"))),
            items: Vec::new(),
            more: None,
            shown: Vec::new(),
            loading: false,
            loaded: false,
            error: None,
            loading_more: false,
            more_failed: false,
            walk: false,
            late: Vec::new(),
        }
    }

    fn refilter(&mut self, cx: &App) {
        self.shown = filter_tracks(&self.items, &query(&self.filter, cx));
    }
}

#[derive(Clone, Copy, PartialEq)]
enum View {
    Albums,
    Artists,
    Songs,
}

/// The Local tab: the last scan, and what the filter lets through.
struct Local {
    filter: Entity<InputState>,
    lib: LocalLibrary,
    scanned: bool,
    scanning: bool,
    /// Asked again while a scan ran (a folder was added): one more when it ends.
    again: bool,
    error: Option<String>,
    view: View,
    albums: Vec<BrowseItem>,
    artists: Vec<BrowseItem>,
    songs: Vec<SongItem>,
}

impl Local {
    fn refilter(&mut self, cx: &App) {
        let q = query(&self.filter, cx);
        let card = |c: &BrowseItem| {
            let name = c.title.to_lowercase();
            let hay = format!("{name} {}", c.subtitle.as_deref().unwrap_or("").to_lowercase());
            (name, hay)
        };
        self.albums = ranked(&self.lib.albums, &q, card);
        self.artists = ranked(&self.lib.artists, &q, card);
        self.songs = ranked(&self.lib.songs, &q, |s| {
            let name = s.title.to_lowercase();
            let rest = format!("{} {}", s.artists, s.album.as_deref().unwrap_or(""));
            let hay = format!("{name} {}", rest.to_lowercase());
            (name, hay)
        });
    }
}

pub struct LibraryPage {
    state: Arc<AppState>,
    library: Entity<Library>,
    tab: Tab,
    who: Who,
    up: Up,
    place: Where,
    songs: Songs,
    uploads: Songs,
    upload_albums: UploadAlbums,
    local: Local,
    /// Each list of cards' filter and sort, by `Slot`.
    filters: Vec<Entity<InputState>>,
    sorts: [Sort; 5],
    /// Every list of cards as rows rather than a grid.
    list_view: bool,
    /// How often and how lately each album and artist was heard, read on each visit.
    heard: Arc<Heard>,
    /// What plays last started from, newest first (Home's Jump back in).
    recents: Vec<BrowseItem>,
    /// Recently played's editorial lines, by place in `recents`: the artist's photograph and what
    /// the card is, as Home's Latest from your artists draws them (D68).
    stories: Vec<cards::Story>,
    /// Quick access's cards (`pick_quick`), as last laid out.
    quick: Vec<BrowseItem>,
    /// Counts `read_heard`'s reads, so an older one finishing late leaves a newer one's answer.
    heard_read: u64,
    /// The Settings switches `recents` was read under: a flip reads it again.
    hiding: (bool, bool),
    /// On Repeat's first cover: the lead card draws it where the grid draws an icon.
    repeat_cover: Option<String>,
    dates: Dates,
    rows: Vec<Row>,
    pub(super) list: ListState,
    /// The overview's shelves' scroll, by `Shelf`.
    shelves: Vec<ScrollHandle>,
    /// The grid's cards and the key their ids are made from, as last laid out, and how many fit
    /// across the page.
    grid: (&'static str, Vec<BrowseItem>),
    cols: usize,
    /// The cards' width across the page, as last laid out.
    width: f32,
    /// What plays: the song and its album, for the playing mark on rows and cards.
    now: Option<(String, Option<String>)>,
    wash: BandWash,
    _subs: Vec<Subscription>,
}

impl LibraryPage {
    pub(super) fn new(
        state: Arc<AppState>,
        library: Entity<Library>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let playback = cx.global::<nav::Ui>().playback.clone();
        let songs = Songs::new(LIBRARY_SONGS_ID, window, cx);
        let uploads = Songs::new(LIBRARY_UPLOADS_ID, window, cx);
        let local_filter =
            cx.new(|cx| InputState::new(window, cx).placeholder(t("common.search_your_music")));
        let filters: Vec<Entity<InputState>> = SLOTS
            .iter()
            .map(|s| cx.new(|cx| InputState::new(window, cx).placeholder(t(s.placeholder()))))
            .collect();
        let now_of = |pb: &crate::model::Playback| {
            pb.now.as_ref().map(|s| (s.video_id.clone(), s.album_id.clone()))
        };
        let mut subs = vec![
            cx.observe(&library, |this, _, cx| {
                if this.hiding != crate::model::hiding() {
                    this.hiding = crate::model::hiding();
                    this.read_heard(cx);
                }
                this.layout(false, cx);
                cx.notify();
            }),
            cx.observe(&playback, move |this, pb, cx| {
                let now = now_of(pb.read(cx));
                if now != this.now {
                    this.now = now;
                    cx.notify();
                }
            }),
            cx.subscribe(&local_filter, |this, _, ev: &InputEvent, cx| {
                if let InputEvent::Change = ev {
                    this.local.refilter(cx);
                    this.layout(false, cx);
                    cx.notify();
                }
            }),
        ];
        for (uploads, input) in [(false, &songs.filter), (true, &uploads.filter)] {
            subs.push(cx.subscribe(input, move |this, _, ev: &InputEvent, cx| {
                this.filter_songs(uploads, ev, cx)
            }));
        }
        for input in &filters {
            subs.push(cx.subscribe(input, |this, _, ev: &InputEvent, cx| {
                if let InputEvent::Change = ev {
                    this.layout(false, cx);
                    cx.notify();
                }
            }));
        }
        let list = ListState::new(1, ListAlignment::Top, px(800.));
        let this = cx.entity().downgrade();
        list.set_scroll_handler(move |ev, _, cx| {
            if ev.visible_range.end + 20 >= ev.count {
                let _ = this.update(cx, |this, cx| match this.tab {
                    Tab::Songs => this.more_songs(false, cx),
                    Tab::Uploads if this.up == Up::Songs => this.more_songs(true, cx),
                    _ => {}
                });
            }
        });
        let now = now_of(playback.read(cx));
        let sorts = SLOTS.map(|s| {
            state
                .db
                .get_setting(s.setting())
                .as_deref()
                .and_then(Sort::parse)
                .unwrap_or(Sort::Added)
        });
        let list_view = state.db.get_setting(VIEW_SETTING).as_deref() == Some("list");
        let dates = Dates::new(crate::i18n::current(state.db.get_setting("locale").as_deref()));
        let mut me = LibraryPage {
            local: Local {
                filter: local_filter,
                lib: LocalLibrary {
                    folders: limusic_core::local::folders(&state.db),
                    ..Default::default()
                },
                scanned: false,
                scanning: false,
                again: false,
                error: None,
                view: View::Albums,
                albums: Vec::new(),
                artists: Vec::new(),
                songs: Vec::new(),
            },
            recents: super::home::recents(&state),
            stories: Vec::new(),
            quick: Vec::new(),
            heard_read: 0,
            hiding: crate::model::hiding(),
            state,
            library,
            tab: Tab::All,
            who: Who::Artists,
            up: Up::Songs,
            place: Where::All,
            songs,
            uploads,
            upload_albums: UploadAlbums::default(),
            filters,
            sorts,
            list_view,
            heard: Arc::default(),
            repeat_cover: None,
            dates,
            rows: Vec::new(),
            list,
            shelves: Vec::new(),
            grid: ("lib", Vec::new()),
            cols: cards::columns(content_w(window, cx)),
            width: content_w(window, cx),
            now,
            wash: BandWash::default(),
            _subs: subs,
        };
        me.layout(true, cx);
        me.read_heard(cx);
        me
    }

    /// What the sorts and the list view's notes read from this device: how often and how lately
    /// each album and artist was heard, what plays started from, and On Repeat's cover. Off the
    /// main thread: it reads every listen.
    fn read_heard(&mut self, cx: &mut Context<Self>) {
        let st = self.state.clone();
        self.heard_read += 1;
        let read = self.heard_read;
        fetch(
            cx,
            async move {
                let heard = Heard::new(st.db.song_heard());
                let repeat =
                    limusic_core::pages::on_repeat_songs(&st).into_iter().find_map(|s| s.thumbnail);
                let recents = super::home::recents(&st);
                // The first artist whose page is kept lends the card its photograph: by channel, or
                // by name, as a played album often carries no channel.
                let known = super::artists::load();
                let by_name: HashMap<String, &super::artists::Known> =
                    known.values().map(|k| (k.name.to_lowercase(), k)).collect();
                let photos = recents
                    .iter()
                    .map(|i| {
                        let names =
                            i.artist_runs.iter().map(|a| a.text.as_str()).chain(
                                i.subtitle.iter().flat_map(|s| s.split([',', '•', '·', '&'])),
                            );
                        let k =
                            i.artist_runs.iter().find_map(|a| known.get(a.id.as_ref()?)).or_else(
                                || {
                                    names.clone().find_map(|n| {
                                        by_name.get(&n.trim().to_lowercase()).copied()
                                    })
                                },
                            )?;
                        k.banner.clone().or_else(|| k.avatar.clone())
                    })
                    .collect::<Vec<_>>();
                Ok::<_, String>((heard, recents, photos, repeat))
            },
            move |this, got, cx| {
                let Ok((heard, recents, photos, repeat)) = got else { return };
                if read != this.heard_read {
                    return;
                }
                (this.heard, this.recents, this.repeat_cover) = (Arc::new(heard), recents, repeat);
                this.stories = this
                    .recents
                    .iter()
                    .zip(photos)
                    .map(|(i, photo)| cards::Story { photo, kicker: this.kicker(i) })
                    .collect();
                this.layout(false, cx);
                cx.notify();
            },
        );
    }

    /// Opening the page asks again, as the web UI does: a playlist made or saved elsewhere shows,
    /// and the Local tab rescans. The albums and artists are a load of their own, so one half
    /// failing leaves the other where it is.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let st = self.state.clone();
        self.library.update(cx, |l, cx| {
            l.load(&st, cx);
            l.load_extras(&st, cx);
        });
        self.read_heard(cx);
        self.enter(cx);
    }

    fn open_tab(&mut self, tab: Tab, cx: &mut Context<Self>) {
        self.tab = tab;
        self.layout(true, cx);
        self.enter(cx);
        cx.notify();
    }

    /// What opening the tab asks for. Songs and Uploads load once and keep their pages (the web UI
    /// caches them); files come and go while the app runs, so Local scans every time (a scan of an
    /// unchanged collection is a stat per file).
    fn enter(&mut self, cx: &mut Context<Self>) {
        match self.tab {
            Tab::Songs => self.load_songs(false, cx),
            Tab::Uploads if self.up == Up::Songs => self.load_songs(true, cx),
            Tab::Uploads => self.load_upload_albums(cx),
            Tab::Local => self.rescan(cx),
            _ => {}
        }
    }

    /// A line tab under Artists or Uploads.
    fn open_sub(&mut self, ix: usize, cx: &mut Context<Self>) {
        match self.tab {
            Tab::Artists => self.who = [Who::Artists, Who::Subscriptions][ix.min(1)],
            Tab::Uploads => self.up = [Up::Songs, Up::Albums][ix.min(1)],
            Tab::Playlists => self.place = [Where::All, Where::Account, Where::Device][ix.min(2)],
            _ => return,
        }
        self.layout(true, cx);
        self.enter(cx);
        cx.notify();
    }

    fn load_upload_albums(&mut self, cx: &mut Context<Self>) {
        let st = self.state.clone();
        let u = &mut self.upload_albums;
        if u.loaded || u.loading || !st.it.is_logged_in() {
            return;
        }
        u.loading = true;
        u.error = None;
        self.layout(false, cx);
        fetch(
            cx,
            async move {
                let client = limusic_core::pages::metadata_client(&st)?;
                st.it.upload_albums(client).await.map_err(|e| e.to_string())
            },
            |this, got, cx| {
                let u = &mut this.upload_albums;
                u.loading = false;
                match got {
                    Ok(items) => {
                        u.items = items;
                        u.loaded = true;
                    }
                    Err(e) => u.error = Some(e),
                }
                this.layout(false, cx);
                cx.notify();
            },
        );
    }

    /// The list of cards the tab shows, if it shows one.
    fn slot(&self) -> Option<Slot> {
        match (self.tab, self.who, self.up) {
            (Tab::Playlists, ..) => Some(Slot::Playlists),
            (Tab::Albums, ..) => Some(Slot::Albums),
            (Tab::Artists, Who::Artists, _) => Some(Slot::Artists),
            (Tab::Artists, Who::Subscriptions, _) => Some(Slot::Subscriptions),
            (Tab::Uploads, _, Up::Albums) => Some(Slot::UploadAlbums),
            _ => None,
        }
    }

    /// Every card of `slot`, in YouTube's order.
    fn items_of(&self, slot: Slot, cx: &App) -> Vec<BrowseItem> {
        let lib = self.library.read(cx);
        match slot {
            Slot::Playlists => {
                let place = if self.splits(cx) { self.place } else { Where::All };
                lib.playlists.iter().filter(|p| place.holds(p) && !hidden(&p.id)).cloned().collect()
            }
            Slot::Albums => lib.albums.clone(),
            Slot::Artists => lib.artists.clone(),
            Slot::Subscriptions => lib.subscriptions.clone(),
            Slot::UploadAlbums => self.upload_albums.items.clone(),
        }
    }

    /// Whether the playlists split into the account's and this machine's: there are both.
    fn splits(&self, cx: &App) -> bool {
        let lib = self.library.read(cx);
        let device = |p: &&BrowseItem| Where::Device.holds(p);
        self.state.it.is_logged_in()
            && lib.playlists.iter().any(|p| is_local_playlist(&p.id))
            && lib.playlists.iter().filter(device).count() < lib.playlists.len()
    }

    /// The cards of `slot` its filter lets through, in its sort.
    fn shown(&self, slot: Slot, cx: &App) -> Vec<BrowseItem> {
        let q = query(&self.filters[slot as usize], cx);
        let mut items = ranked(&self.items_of(slot, cx), &q, |c: &BrowseItem| {
            let name = c.title.to_lowercase();
            (name.clone(), format!("{name} {}", c.subtitle.as_deref().unwrap_or("").to_lowercase()))
        });
        order(&mut items, self.sorts[slot as usize], &self.heard, &self.recents);
        items
    }

    fn set_sort(&mut self, slot: Slot, sort: Sort, cx: &mut Context<Self>) {
        self.sorts[slot as usize] = sort;
        self.state.db.set_setting(slot.setting(), sort.name());
        self.layout(true, cx);
        cx.notify();
    }

    fn set_list_view(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.list_view == on {
            return;
        }
        self.list_view = on;
        self.state.db.set_setting(VIEW_SETTING, if on { "list" } else { "grid" });
        self.layout(true, cx);
        cx.notify();
    }

    /// Takes a song out of Library ▸ Songs by the way it has (`removeSongFromLibrary`): the row's
    /// own token, or else clearing the like that put it there. The row goes once YouTube agrees.
    fn remove_song(&mut self, song: SongItem, cx: &mut Context<Self>) {
        let id = song.video_id.clone();
        if song.library.as_ref().is_some_and(|l| l.remove_token.is_some()) {
            return rating::set_in_library(&song, false, cx);
        }
        let page = cx.entity().downgrade();
        rating::rate(
            &song,
            Rating::Indifferent,
            move |cx| {
                let _ = page.update(cx, |this, cx| this.drop_song(&id, cx));
            },
            cx,
        );
    }

    /// A song was saved to the library or taken out, here or from any other list's menu.
    pub(super) fn song_saved(&mut self, song: SongItem, cx: &mut Context<Self>) {
        if !self.songs.loaded {
            if self.songs.loading {
                self.songs.late.push(song);
            }
            return; // else it is read whole when the tab opens
        }
        let saved = song.library.as_ref().is_some_and(|l| l.in_library);
        let at = self.songs.items.iter().position(|s| s.video_id == song.video_id);
        match (at, saved) {
            (None, true) => self.songs.items.insert(0, song),
            (Some(at), true) => self.songs.items[at].library = song.library,
            (Some(_), false) => return self.drop_song(&song.video_id, cx),
            (None, false) => return,
        }
        self.songs.refilter(cx);
        self.layout(false, cx);
        cx.notify();
    }

    fn drop_song(&mut self, id: &str, cx: &mut Context<Self>) {
        self.songs.items.retain(|s| s.video_id != id);
        self.songs.refilter(cx);
        self.layout(false, cx);
        cx.notify();
    }

    fn list_of(&mut self, uploads: bool) -> &mut Songs {
        if uploads {
            &mut self.uploads
        } else {
            &mut self.songs
        }
    }

    /// The song list the tab shows, for Songs and Uploads.
    fn tab_songs(&self) -> Option<&Songs> {
        match self.tab {
            Tab::Songs => Some(&self.songs),
            Tab::Uploads if self.up == Up::Songs => Some(&self.uploads),
            _ => None,
        }
    }

    fn load_songs(&mut self, uploads: bool, cx: &mut Context<Self>) {
        let st = self.state.clone();
        let s = self.list_of(uploads);
        if s.loaded || s.loading || !st.it.is_logged_in() {
            return;
        }
        s.loading = true;
        s.error = None;
        let id = s.id;
        self.layout(false, cx);
        fetch(
            cx,
            async move { limusic_core::pages::playlist(&st, id.to_owned(), None, None).await },
            move |this, got, cx| {
                let s = this.list_of(uploads);
                s.loading = false;
                let late = std::mem::take(&mut s.late);
                match got {
                    Ok(page) => {
                        s.items = page.items;
                        s.more = page.continuation;
                        s.loaded = true;
                        s.refilter(cx);
                    }
                    Err(e) => s.error = Some(e),
                }
                let walk = s.walk;
                for song in late {
                    this.song_saved(song, cx);
                }
                this.layout(false, cx);
                if walk {
                    this.more_songs(uploads, cx);
                }
                cx.notify();
            },
        );
    }

    /// The next page, as the end comes into view or the filter walks. One at a time.
    fn more_songs(&mut self, uploads: bool, cx: &mut Context<Self>) {
        let s = self.list_of(uploads);
        let Some(token) = s.more.clone() else { return };
        if !s.loaded || s.loading_more || s.more_failed {
            return;
        }
        s.loading_more = true;
        let st = self.state.clone();
        self.layout(false, cx);
        fetch(
            cx,
            async move {
                let client = limusic_core::pages::metadata_client(&st)?;
                st.it.playlist_continuation(client, &token).await.map_err(|e| e.to_string())
            },
            move |this, got, cx| {
                let s = this.list_of(uploads);
                s.loading_more = false;
                match got {
                    Ok(more) => {
                        // An empty page would leave the end in view with nothing to show: that is
                        // the end.
                        s.more = if more.items.is_empty() { None } else { more.continuation };
                        s.items.extend(more.items);
                        s.refilter(cx);
                    }
                    // Stops loading by itself and offers a retry, rather than asking again
                    // while the end stays in view.
                    Err(e) => {
                        tracing::warn!("library songs: next page failed: {e}");
                        s.more_failed = true;
                    }
                }
                let walk = s.walk;
                this.layout(false, cx);
                if walk {
                    this.more_songs(uploads, cx);
                }
                cx.notify();
            },
        );
    }

    fn filter_songs(&mut self, uploads: bool, ev: &InputEvent, cx: &mut Context<Self>) {
        let s = self.list_of(uploads);
        match ev {
            InputEvent::Change => s.refilter(cx),
            // The walk starts when the box takes focus, so it runs while the query is typed.
            InputEvent::Focus => {}
            _ => return,
        }
        s.walk = true;
        self.more_songs(uploads, cx);
        self.layout(false, cx);
        cx.notify();
    }

    fn rescan(&mut self, cx: &mut Context<Self>) {
        if self.local.scanning {
            self.local.again = true;
            return;
        }
        self.local.scanning = true;
        let st = self.state.clone();
        fetch(cx, async move { limusic_core::local::rescan(&st).await }, |this, got, cx| {
            let l = &mut this.local;
            l.scanning = false;
            match got {
                Ok(lib) => {
                    l.lib = lib;
                    l.scanned = true;
                    l.error = None;
                    l.refilter(cx);
                }
                Err(e) => l.error = Some(e),
            }
            let again = std::mem::take(&mut l.again);
            this.layout(false, cx);
            if again {
                this.rescan(cx);
            }
            cx.notify();
        });
        self.layout(false, cx);
        cx.notify();
    }

    fn add_folder(&mut self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(t("local.add_folder").into()),
        });
        let st = self.state.clone();
        cx.spawn(async move |this, cx| {
            let path = match picked.await {
                Ok(Ok(Some(paths))) => paths.into_iter().next(),
                Ok(Err(e)) => {
                    let msg = e.to_string();
                    cx.update(|cx| toast::error(cx, msg));
                    None
                }
                _ => None,
            };
            let Some(path) = path else { return };
            limusic_core::local::add_folder(&st.db, path.to_string_lossy().into_owned());
            let _ = this.update(cx, |this, cx| this.rescan(cx));
        })
        .detach();
    }

    fn remove_folder(&mut self, path: &str, cx: &mut Context<Self>) {
        // Nothing on disk is touched: the folder's tracks leave the library on the rescan, and come
        // back if it is added again.
        limusic_core::local::remove_folder(&self.state.db, path);
        toast::success(cx, t("toasts.folder_removed"));
        self.rescan(cx);
    }

    /// What the tab's play buttons play, and the name the engine keeps for it.
    fn source(&self) -> Source {
        match self.tab {
            Tab::Local => (self.local.songs.clone(), None, LOCAL_MUSIC.into(), None),
            Tab::Uploads => (
                self.uploads.items.clone(),
                None,
                YOUR_UPLOADS.into(),
                rest(self.uploads.more.clone(), None),
            ),
            _ => (
                self.songs.items.clone(),
                None,
                YOUR_SONGS.into(),
                rest(self.songs.more.clone(), None),
            ),
        }
    }

    /// What song row `k` plays: the whole list from that song, never only the filtered view (a
    /// filter finds a song, it does not decide what plays after it). Local plays what it shows.
    fn row_source(&self, k: usize) -> Option<(Source, usize)> {
        let start = self.tab_songs().map_or(Some(k), |s| s.shown.get(k).copied())?;
        Some((self.source(), start))
    }

    /// The rows for the tab and what it has loaded. A reset scrolls back to the top; otherwise
    /// only the run that changed is measured again, so a page landing at the end keeps the
    /// scroll where it is.
    fn layout(&mut self, reset: bool, cx: &App) {
        self.quick = self.pick_quick(cx);
        let mut rows = vec![Row::Head];
        let mut grid = None;
        let signed_in = self.state.it.is_logged_in();
        match self.tab {
            Tab::All => {
                let shown: Vec<Shelf> =
                    SHELVES.into_iter().filter(|&s| !self.shelf_items(s, cx).is_empty()).collect();
                if shown.is_empty() {
                    rows.push(Row::Grid);
                } else {
                    if self.half(cx).1.is_some() {
                        rows.push(Row::Notice);
                    }
                    rows.extend(shown.into_iter().map(Row::Shelf));
                }
            }
            Tab::Songs | Tab::Uploads if self.tab_songs().is_some() => {
                if self.tab == Tab::Uploads && signed_in {
                    rows.push(Row::Sub);
                }
                let s = self.tab_songs().expect("a song tab");
                if s.loaded {
                    rows.push(Row::Band);
                    rows.extend((0..s.shown.len()).map(Row::Song));
                }
            }
            Tab::Local => {
                let l = &self.local;
                rows.push(Row::Folders);
                if l.error.is_none() && !l.lib.songs.is_empty() {
                    rows.push(Row::LocalBar);
                    match l.view {
                        View::Albums => grid = Some(("local-albums", l.albums.clone())),
                        View::Artists => grid = Some(("local-artists", l.artists.clone())),
                        View::Songs => rows.extend((0..l.songs.len()).map(Row::Song)),
                    }
                }
            }
            _ => {
                if matches!(self.tab, Tab::Artists | Tab::Uploads) && signed_in
                    || self.tab == Tab::Playlists && self.splits(cx)
                {
                    rows.push(Row::Sub);
                }
                if let Some(slot) = self.slot() {
                    if !self.items_of(slot, cx).is_empty() {
                        rows.push(Row::Tools);
                    }
                    grid = Some((slot.key(), self.shown(slot, cx)));
                }
            }
        }
        if let Some((key, items)) = grid {
            // A failed refresh leaves the cards on screen (the web's `library.error` too), so the
            // error and its retry sit above them rather than in place of them.
            if !items.is_empty() && self.half(cx).1.is_some() {
                rows.push(Row::Notice);
            }
            if items.is_empty() {
                rows.push(Row::Grid);
            } else if self.list_view && self.tab != Tab::Local {
                rows.extend((0..items.len()).map(Row::Item));
            } else {
                rows.extend((0..items.len().div_ceil(self.cols)).map(Row::Cards));
            }
            self.grid = (key, items);
        }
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

    /// What one of the overview's shelves holds. The lead cards are left out of the shelves under
    /// them, so nothing shows twice on one screen.
    fn shelf_items(&self, shelf: Shelf, cx: &App) -> Vec<BrowseItem> {
        let lib = self.library.read(cx);
        let quick = |i: &&BrowseItem| !self.quick.iter().any(|q| q.id == i.id);
        match shelf {
            Shelf::Lead => self.quick.clone(),
            Shelf::Recent => self.recents.clone(),
            Shelf::Playlists => {
                lib.playlists.iter().filter(quick).filter(|i| !hidden(&i.id)).cloned().collect()
            }
            Shelf::Albums => lib.albums.iter().filter(quick).cloned().collect(),
            Shelf::Artists => lib.artists.clone(),
        }
    }

    /// Quick access, picked again on each layout (what it reads only changes then): Liked Music,
    /// On Repeat, then the most played saved albums, then the newest saved albums and playlists.
    fn pick_quick(&self, cx: &App) -> Vec<BrowseItem> {
        let lib = self.library.read(cx);
        let lead = |i: &&BrowseItem| i.id == LIKED_MUSIC_ID || i.id == ON_REPEAT_ID;
        let shown = |i: &BrowseItem| !hidden(&i.id);
        {
            {
                let liked = lib
                    .playlists
                    .iter()
                    .find(|p| p.id == LIKED_MUSIC_ID)
                    .filter(|p| shown(p))
                    .cloned();
                // The grid draws On Repeat an icon; a tall card needs a cover.
                let repeat =
                    lib.playlists.iter().find(|p| p.id == ON_REPEAT_ID).filter(|p| shown(p));
                let repeat = repeat.map(|p| {
                    let thumbnail = p.thumbnail.clone().or_else(|| self.repeat_cover.clone());
                    BrowseItem { thumbnail, ..p.clone() }
                });
                // Then the most played saved albums, then the newest saved, past what Recently
                // played shows (as Home's Top picks pass over Jump back in).
                let fresh =
                    |i: &&BrowseItem| !lead(i) && !self.recents.iter().any(|r| r.id == i.id);
                let mut played: Vec<(i64, &BrowseItem)> = lib
                    .albums
                    .iter()
                    .filter(fresh)
                    .filter_map(|i| Some((heard_of(i, &self.heard, &[])?.0, i)))
                    .filter(|(plays, _)| *plays > 0)
                    .collect();
                played.sort_by_key(|(plays, _)| std::cmp::Reverse(*plays));
                let newest = lib.albums.iter().filter(fresh).take(QUICK);
                let newest = newest.chain(lib.playlists.iter().filter(fresh).take(QUICK));
                let mut out: Vec<BrowseItem> = liked.into_iter().chain(repeat).collect();
                for i in played.into_iter().map(|(_, i)| i).chain(newest) {
                    if out.len() == QUICK {
                        break;
                    }
                    if !out.iter().any(|o| o.id == i.id) {
                        out.push(i.clone());
                    }
                }
                out
            }
        }
    }

    fn row(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        // The overview's rows reach the page's right edge as Home's do (`cards::FILL`, D68).
        cards::FILL.set(self.tab == Tab::All);
        let el = self.row_content(ix, window, cx);
        cards::FILL.set(false);
        el
    }

    fn row_content(
        &mut self,
        ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match self.rows.get(ix).copied().unwrap_or(Row::Foot) {
            Row::Head => self.head(cx),
            Row::Shelf(s) => self.shelf(s, window, cx),
            Row::Sub => self.sub(cx),
            Row::Tools => self.tools(cx),
            Row::Notice => self.notice(cx),
            Row::Grid => self.grid(cx),
            Row::Cards(r) => {
                let (key, items) = &self.grid;
                div()
                    .px_6()
                    .child(cards::grid_row(key, items, r, self.cols, self.width, cx))
                    .into_any_element()
            }
            Row::Item(i) => self.item(i, cx),
            Row::Band => self.band(window, cx),
            Row::Folders => self.folders(cx),
            Row::LocalBar => self.local_bar(cx),
            Row::Song(k) => self.song(k, cx),
            Row::Foot => self.foot(cx),
        }
    }

    fn head(&self, cx: &mut Context<Self>) -> AnyElement {
        let tabs = TabBar::new("library-tabs")
            .segmented()
            .mb_4()
            .self_start()
            // Wider than the page (a long language, a narrow window): the kit's bar scrolls, the
            // wheel moving it sideways, rather than running past the edge.
            .max_w_full()
            .selected_index(TABS.iter().position(|(tab, ..)| *tab == self.tab).unwrap_or(0))
            .on_click(cx.listener(|this, ix: &usize, _, cx| this.open_tab(TABS[*ix].0, cx)))
            .children(TABS.iter().map(|&(_, key, icon_name)| icon_tab(icon_name, t(key), 6.)));
        div()
            .w_full()
            .px_6()
            .pt_6()
            .flex()
            .flex_col()
            .child(
                div()
                    .mb_6()
                    .flex()
                    .flex_wrap()
                    .gap_3()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_family(theme::heading())
                            .text_2xl()
                            .font_weight(FontWeight::BOLD)
                            .child(t("library.title")),
                    )
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                button("lib-history")
                                    .outline()
                                    .icon(Icon::new(Hi("HistoryIcon")))
                                    .label(t("nav.history"))
                                    .px_3()
                                    .on_click(|_, _, cx| nav::go(nav::Page::History, cx)),
                            )
                            .child(
                                button("lib-import")
                                    .outline()
                                    .icon(Icon::new(Hi("SpotifyIcon")))
                                    .label(t("import.button"))
                                    .px_3()
                                    .tooltip(t("import.button_tooltip"))
                                    .on_click(|_, window, cx| {
                                        super::import::open(None, window, cx)
                                    }),
                            )
                            // Signed out too: a playlist can live on this machine with no account.
                            .child(
                                button("lib-new-playlist")
                                    .outline()
                                    .icon(Icon::new(Hi("Add01Icon")))
                                    .label(t("nav.new_playlist"))
                                    .px_3()
                                    .on_click(|_, window, cx| {
                                        super::playlists::open_new(Vec::new(), false, window, cx)
                                    }),
                            ),
                    ),
            )
            .child(tabs)
            .into_any_element()
    }

    /// One of the overview's shelves; its heading opens the tab it summarizes.
    fn shelf(&mut self, shelf: Shelf, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let items = self.shelf_items(shelf, cx);
        // Quick access is Home's Top picks' tall cards, each under why it is there.
        let labels: Vec<String> = items
            .iter()
            .map(|i| match i.id.as_str() {
                LIKED_MUSIC_ID => t("library.pick_liked"),
                ON_REPEAT_ID => t("library.pick_repeat"),
                _ => match heard_of(i, &self.heard, &[]) {
                    Some((plays, _)) if plays > 0 => {
                        tf("library.play_count", &[("count", &plays.to_string())])
                    }
                    _ => t("library.sort_added"),
                },
            })
            .collect();
        let (key, title, shape, tab) = match shelf {
            Shelf::Lead => ("lib-lead", "library.quick_access", cards::Shape::Picks(&labels), None),
            Shelf::Recent => (
                "lib-recent",
                "library.recently_played",
                cards::Shape::Feature(&self.stories),
                None,
            ),
            Shelf::Playlists => (
                "lib-sh-playlists",
                "library.playlists_tab",
                cards::Shape::Cards,
                Some(Tab::Playlists),
            ),
            Shelf::Albums => {
                ("lib-sh-albums", "library.albums_tab", cards::Shape::Cards, Some(Tab::Albums))
            }
            Shelf::Artists => {
                ("lib-sh-artists", "library.artists_tab", cards::Shape::Cards, Some(Tab::Artists))
            }
        };
        let more = tab.map(|tab| {
            let page = cx.entity().downgrade();
            Rc::new(move |_: &mut Window, cx: &mut App| {
                let _ = page.update(cx, |this, cx| this.open_tab(tab, cx));
            }) as cards::More
        });
        let scroll = cards::shelf_scroll(&mut self.shelves, shelf as usize);
        div()
            .w_full()
            .pb_10()
            .child(cards::shelf(key, &t(title), &items, shape, more, &scroll, window, cx))
            .into_any_element()
    }

    /// Artists' and Uploads' line tabs: line, not the pill row above them, which a second pill row
    /// would read as drawn twice (the web's note).
    fn sub(&self, cx: &mut Context<Self>) -> AnyElement {
        let (tabs, at) = match self.tab {
            Tab::Artists => (
                vec![
                    ("UserSharingIcon", "library.artists_tab"),
                    ("UserCheck01Icon", "library.subscriptions_tab"),
                ],
                usize::from(self.who == Who::Subscriptions),
            ),
            Tab::Playlists => (
                vec![
                    ("SquareStackIcon", "common.all"),
                    ("CloudIcon", "dialogs.new_playlist.account"),
                    ("ComputerIcon", "library.on_this_device"),
                ],
                self.place as usize,
            ),
            _ => (
                vec![
                    ("MusicNote01Icon", "common.songs"),
                    ("MusicNoteSquare02Icon", "common.albums"),
                ],
                usize::from(self.up == Up::Albums),
            ),
        };
        div()
            .w_full()
            .px_6()
            .pb_4()
            .child(
                TabBar::new("library-sub")
                    .underline()
                    .self_start()
                    .max_w_full()
                    .selected_index(at)
                    .on_click(cx.listener(|this, ix: &usize, _, cx| this.open_sub(*ix, cx)))
                    .children(tabs.into_iter().map(|(i, k)| icon_tab(i, t(k), 6.))),
            )
            .into_any_element()
    }

    /// Over a list of cards: its filter at the left; its sort and the grid or list view at the
    /// right.
    fn tools(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(slot) = self.slot() else { return div().into_any_element() };
        let (fg, muted) = (cx.theme().foreground, cx.theme().muted_foreground);
        let sort = self.sorts[slot as usize];
        let page = cx.entity().downgrade();
        let picker = button("library-sort")
            .custom(ghost(if sort == Sort::Added { muted } else { fg }, cx))
            .px_3()
            .icon(Icon::new(Hi("Sorting01Icon")))
            .label(sort.label(slot))
            // Right-anchored: the button sits at the row's end, so the menu opens leftwards.
            .dropdown_menu_with_anchor(Anchor::TopRight, move |mut m, _, _| {
                for &k in slot.sorts() {
                    let page = page.clone();
                    m = m.item(PopupMenuItem::new(k.label(slot)).checked(k == sort).on_click(
                        move |_: &ClickEvent, _, cx: &mut App| {
                            let _ = page.update(cx, |this, cx| this.set_sort(slot, k, cx));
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
            .w_full()
            .px_6()
            .pb_4()
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .child(filter_input(&self.filters[slot as usize], cx))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_1()
                    .child(picker)
                    .child(view("lib-view-grid", "GridViewIcon", "library.view_grid", false))
                    .child(view("lib-view-list", "ListViewIcon", "library.view_list", true)),
            )
            .into_any_element()
    }

    /// The list view's row `i`.
    fn item(&self, i: usize, cx: &mut Context<Self>) -> AnyElement {
        let (key, items) = &self.grid;
        let Some(item) = items.get(i) else { return div().into_any_element() };
        let note = self.slot().and_then(|slot| self.note(item, slot));
        // The row pads its cover by 8, so its cover lines up with the page's 24.
        div()
            .w_full()
            .px_4()
            .child(cards::list_row(item, SharedString::from(format!("{key}-row-{i}")), note, cx))
            .into_any_element()
    }

    /// What a list row says at its end: how often it was played under Most played, else when it
    /// was last played. Albums and artists only: a playlist's plays are not counted.
    fn note(&self, item: &BrowseItem, slot: Slot) -> Option<String> {
        let (plays, last) = heard_of(item, &self.heard, &[])?;
        if self.sorts[slot as usize] == Sort::Plays {
            return Some(tf("library.play_count", &[("count", &plays.to_string())]));
        }
        self.played(last)
    }

    /// A Recently played card's line over its title: its kind, and when it was last played where
    /// that is counted (albums).
    fn kicker(&self, item: &BrowseItem) -> String {
        let kind = match item.kind {
            "album" => t("common.album_singular"),
            "playlist" => t("common.playlist_singular"),
            _ => String::new(),
        };
        let when = heard_of(item, &self.heard, &[]).and_then(|(_, last)| self.played(last));
        match when {
            Some(when) if !kind.is_empty() => format!("{kind} · {when}"),
            Some(when) => when,
            None => kind,
        }
    }

    /// "Played today", "Played yesterday" or "Played <date>" for a unix time.
    fn played(&self, last: i64) -> Option<String> {
        let day = chrono::DateTime::from_timestamp(last, 0)?.with_timezone(&chrono::Local);
        let today = chrono::Local::now().date_naive();
        Some(match (today - day.date_naive()).num_days() {
            ..=0 => t("library.played_today"),
            1 => t("library.played_yesterday"),
            _ => tf("library.played_on", &[("date", &self.dates.medium(day.date_naive()))]),
        })
    }

    /// The state of what the tab draws from: whether it is still loading from nothing, why it
    /// failed if it did, and which load that was (`loadLibrary`, `loadLibraryExtras`,
    /// `loadUploadAlbums`). The overview draws both halves of the library, so it reports
    /// whichever failed.
    fn half(&self, cx: &App) -> (bool, Option<String>, Half) {
        let lib = self.library.read(cx);
        let playlists = (lib.loading && !lib.loaded, lib.error.clone(), Half::Playlists);
        let extras =
            (lib.extras_loading && !lib.extras_loaded, lib.extras_error.clone(), Half::Extras);
        match self.tab {
            Tab::Albums | Tab::Artists => extras,
            Tab::Playlists => playlists,
            Tab::Uploads => {
                let u = &self.upload_albums;
                (u.loading && !u.loaded, u.error.clone(), Half::Uploads)
            }
            Tab::All => match (&playlists.1, &extras.1) {
                (Some(_), _) => playlists,
                (None, Some(_)) => extras,
                (None, None) => (playlists.0 || extras.0, None, Half::Playlists),
            },
            _ => (false, None, Half::Playlists),
        }
    }

    /// Cards to show, but none: the skeleton while the list loads, its own error with a retry,
    /// a note that the filter matches nothing, or the note for an empty tab (a filter that leaves
    /// Local with none shows nothing).
    fn grid(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.tab == Tab::Local {
            return div().into_any_element();
        }
        let muted = cx.theme().muted_foreground;
        let (loading, error, half) = self.half(cx);
        let body = if loading && self.tab == Tab::All {
            skeleton::shelves(3).into_any_element()
        } else if loading {
            skeleton::grid(12, self.width).into_any_element()
        } else if let Some(e) = error {
            error_state("lib-retry", &e, cx, self.retry(half, cx)).into_any_element()
        } else {
            let mut typed = String::new();
            let text = match self.slot() {
                Some(slot) => {
                    typed = self.filter_text(&self.filters[slot as usize], cx);
                    if typed.is_empty() && slot == Slot::Playlists && !self.state.it.is_logged_in()
                    {
                        // Signed out, the playlists are the ones made or saved on this machine.
                        t("library.no_playlists_device")
                    } else if typed.is_empty() {
                        t(slot.empty())
                    } else {
                        tf("library.nothing_matches", &[("query", &typed)])
                    }
                }
                None if self.state.it.is_logged_in() => t("library.empty"),
                None => t("library.empty_signed_out"),
            };
            // An empty library is most likely a new one, and a new one is often someone coming
            // from Spotify (#375). Gone once there is anything here, so it never needs dismissing.
            let nudge = typed.is_empty() && matches!(self.tab, Tab::All | Tab::Playlists);
            // No playlists at all: the two ways to have one, right where they are missed.
            let make = typed.is_empty() && self.tab == Tab::Playlists;
            div()
                .child(div().text_sm().text_color(muted).child(text))
                .when(make, |d| d.child(make_buttons()))
                .when(nudge, |d| d.child(nudge_card(cx)))
                .into_any_element()
        };
        div().px_6().child(body).into_any_element()
    }

    /// Above cards that did load: the half of the library that didn't, with its retry. A refresh
    /// that fails leaves what the user was looking at on screen (the web's `library.error`), so the
    /// error sits over the cards rather than replacing them.
    fn notice(&self, cx: &mut Context<Self>) -> AnyElement {
        let (_, Some(e), half) = self.half(cx) else { return div().into_any_element() };
        let retry = self.retry(half, cx);
        div().px_6().pb_4().child(error_state("lib-notice", &e, cx, retry)).into_any_element()
    }

    /// Asking again for the load that failed.
    fn retry(&self, half: Half, cx: &Context<Self>) -> impl Fn(&mut Window, &mut App) + 'static {
        let st = self.state.clone();
        let library = self.library.clone();
        let page = cx.entity().downgrade();
        move |_, cx| match half {
            Half::Playlists => library.update(cx, |l, cx| l.load(&st, cx)),
            Half::Extras => library.update(cx, |l, cx| l.load_extras(&st, cx)),
            Half::Uploads => {
                let _ = page.update(cx, |this, cx| this.load_upload_albums(cx));
            }
        }
    }

    fn wash_art(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Arc<RenderImage>> {
        let items = match self.tab {
            Tab::Songs => &self.songs.items,
            Tab::Uploads if self.up == Up::Songs => &self.uploads.items,
            _ => return None,
        };
        self.wash.get(items, window, cx)
    }

    /// The face of Songs and Uploads (`LibrarySongs.svelte`): covers from the top of the list, what
    /// it is, the play buttons and the filter, over the first cover's wash.
    fn band(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let wash = self.wash_art(window, cx);
        let uploads = self.tab == Tab::Uploads;
        let Some(s) = self.tab_songs() else { return div().into_any_element() };
        let theme = cx.theme();
        let (muted, border) = (theme.muted_foreground, theme.border);
        let line = if query(&s.filter, cx).is_empty() {
            t(if uploads { "library.every_upload" } else { "library.every_song_saved" })
        } else {
            // A count of the pages walked so far says so: it grows until the walk ends.
            let so_far = s.more.is_some() && !s.more_failed;
            let key =
                if so_far { "library.matching_songs_so_far" } else { "library.matching_songs" };
            tf(key, &[("count", &s.shown.len().to_string())])
        };
        let none = s.items.is_empty();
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
                    play_source(this.source(), None, shuffle, None, cx)
                }))
        };
        let art = mosaic(&s.items, if uploads { "CloudUploadIcon" } else { "MusicNote01Icon" }, cx);
        let r = theme::radius_2xl();
        let wash = wash.map(wash_canvas);
        div()
            .px_6()
            .pb_4()
            .child(
                div().relative().rounded(r).border_1().border_color(border).children(wash).child(
                    div()
                        .p_4()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_4()
                        .child(art)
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
                                        .child(t(if uploads {
                                            "library.uploads_tab"
                                        } else {
                                            "common.songs"
                                        })),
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
                                            "shuffle-all",
                                            "ShuffleIcon",
                                            t("common.shuffle_all"),
                                            true,
                                        ))
                                        .child(pill(
                                            "play-all",
                                            "PlayIcon",
                                            t("common.play_all"),
                                            false,
                                        )),
                                ),
                        )
                        .child(filter_input(&s.filter, cx)),
                ),
            )
            .into_any_element()
    }

    fn folders(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (fg, muted, border) = (theme.foreground, theme.muted_foreground, theme.border);
        let card = theme::extra(cx).card;
        let l = &self.local;
        let scan_label = t(if l.scanning { "local.scanning" } else { "local.rescan" });
        let header = div()
            .mb_3()
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .child(
                div()
                    .min_w_0()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .font_weight(FontWeight::MEDIUM)
                            .child(icon("DriveIcon").size_4().text_color(fg))
                            .child(t("local.folders")),
                    )
                    .child(
                        div().mt_0p5().text_xs().text_color(muted).child(t("local.folders_hint")),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .gap_2()
                    .child(
                        button("rescan")
                            .custom(ghost(fg, cx))
                            .px_3()
                            .icon(Icon::new(Hi("Refresh01Icon")))
                            .label(scan_label)
                            .disabled(l.scanning || l.lib.folders.is_empty())
                            .when(l.scanning || l.lib.folders.is_empty(), |b| b.cursor_default())
                            .on_click(cx.listener(|this, _, _, cx| this.rescan(cx))),
                    )
                    .child(
                        button("add-folder")
                            .outline()
                            .px_3()
                            .icon(Icon::new(Hi("Add01Icon")))
                            .label(t("local.add_folder"))
                            .on_click(cx.listener(|this, _, _, cx| this.add_folder(cx))),
                    ),
            );
        let body = if l.lib.folders.is_empty() {
            div().text_sm().text_color(muted).child(t("local.no_folders"))
        } else {
            let this = cx.entity().downgrade();
            div().flex().flex_col().gap_1().children(l.lib.folders.iter().enumerate().map(
                |(i, folder)| {
                    let (this, path) = (this.clone(), folder.clone());
                    folder_row(i, folder, cx, move |cx| {
                        let _ = this.update(cx, |this, cx| this.remove_folder(&path, cx));
                    })
                },
            ))
        };
        div()
            .px_6()
            .pb_5()
            .child(
                div()
                    .rounded(theme::radius_xl())
                    .border_1()
                    .border_color(border)
                    .bg(card.opacity(0.4))
                    .p_4()
                    .child(header)
                    .child(body),
            )
            .into_any_element()
    }

    /// Local's play buttons over the views (on Albums and Artists too, #95), and the filter. The
    /// counts follow the filter, so the tabs say where the matches are.
    fn local_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let l = &self.local;
        let none = l.songs.is_empty();
        let count = |key: &str, n: usize| tf(key, &[("count", &n.to_string())]);
        let views = [
            (View::Albums, count("local.albums_count", l.albums.len())),
            (View::Artists, count("local.artists_count", l.artists.len())),
            (View::Songs, count("local.songs_count", l.songs.len())),
        ];
        let selected = views.iter().position(|(v, _)| *v == l.view).unwrap_or(0);
        let tabs = TabBar::new("local-views")
            .segmented()
            .selected_index(selected)
            .on_click(cx.listener(|this, ix: &usize, _, cx| {
                this.local.view = [View::Albums, View::Artists, View::Songs][*ix];
                this.layout(false, cx);
                cx.notify();
            }))
            .children(
                views.into_iter().map(|(_, label)| KitTab::new().cursor_pointer().label(label)),
            );
        let pill = |id: &'static str, icon_name: &'static str, label: String, shuffle: bool| {
            button(id)
                .map(|b| if shuffle { b.outline() } else { b.primary() })
                .px_3()
                .icon(Icon::new(Hi(icon_name)))
                .label(label)
                .disabled(none)
                .when(none, |b| b.cursor_default())
                .on_click(cx.listener(move |this, _, _, cx| {
                    play_source(this.source(), None, shuffle, None, cx)
                }))
        };
        div()
            .px_6()
            .child(
                div()
                    .mb_3()
                    .flex()
                    .gap_2()
                    .child(pill("local-play", "PlayIcon", t("common.play_all"), false))
                    .child(pill("local-shuffle", "ShuffleIcon", t("common.shuffle"), true)),
            )
            .child(
                div()
                    .mb_4()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(tabs)
                    .child(filter_input(&l.filter, cx)),
            )
            .into_any_element()
    }

    fn song(&self, k: usize, cx: &mut Context<Self>) -> AnyElement {
        let song = match self.tab_songs() {
            Some(s) => s.shown.get(k).and_then(|&i| s.items.get(i)),
            None => self.local.songs.get(k),
        };
        let Some(song) = song else { return div().into_any_element() };
        let this = cx.entity().downgrade();
        // Library ▸ Songs only: an upload leaves by being deleted, a file by its folder.
        let from = if self.tab == Tab::Songs {
            let (page, s) = (this.clone(), song.clone());
            let remove = move |cx: &mut App| {
                let _ = page.update(cx, |this, cx| this.remove_song(s.clone(), cx));
            };
            tracks::From::Library(removable(song, cx).then(|| Rc::new(remove) as Rc<_>))
        } else {
            tracks::From::List
        };
        let playing = self.now.as_ref().map(|(id, _)| id.as_str());
        div()
            .px_6()
            .child(tracks::track_row(
                SharedString::from(format!("lib-song-{k}")),
                song,
                RowOpts {
                    index: Some(k),
                    active: playing == Some(song.video_id.as_str()),
                    ..Default::default()
                },
                from,
                cx,
                move |_, cx| {
                    let Some(this) = this.upgrade() else { return };
                    if let Some((src, start)) = this.read(cx).row_source(k) {
                        play_source(src, Some(start), false, None, cx);
                    }
                },
            ))
            .into_any_element()
    }

    fn foot(&self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let note = |text: String| div().text_sm().text_color(muted).child(text);
        let mut foot = div().px_6().pb_6().flex().flex_col();
        match self.tab {
            Tab::Songs | Tab::Uploads => {
                let uploads = self.tab == Tab::Uploads;
                let Some(s) = self.tab_songs() else { return div().into_any_element() };
                if !self.state.it.is_logged_in() && !s.loaded {
                    let key = if uploads {
                        "library.uploads_signed_out"
                    } else {
                        "library.songs_signed_out"
                    };
                    foot = foot.child(note(t(key)));
                } else if let (Some(e), false) = (&s.error, s.loaded) {
                    let this = cx.entity().downgrade();
                    foot = foot.child(error_state("songs-retry", e, cx, move |_, cx| {
                        let _ = this.update(cx, |this, cx| this.load_songs(uploads, cx));
                    }));
                } else if !s.loaded {
                    foot =
                        foot.child(skeleton::band()).children((0..8).map(|_| skeleton::row(true)));
                } else {
                    let q = query(&s.filter, cx);
                    let walking = s.more.is_some() && !s.more_failed;
                    if s.shown.is_empty() && !q.is_empty() {
                        let still =
                            if walking { t("library.still_loading") } else { String::new() };
                        let text = tf(
                            "library.no_tracks_match_loading",
                            &[
                                ("query", self.filter_text(&s.filter, cx).as_str()),
                                ("loading", &still),
                            ],
                        );
                        foot = foot.child(note(text));
                    } else if s.shown.is_empty() {
                        let key =
                            if uploads { "library.no_uploads" } else { "library.no_library_songs" };
                        foot = foot.child(note(t(key)));
                    }
                    if s.more_failed {
                        let label = t("common.try_again");
                        foot = foot.child(div().p_3().flex().justify_center().child(
                            button("more-retry").outline().px_3().label(label).on_click(
                                cx.listener(move |this, _, _, cx| {
                                    this.list_of(uploads).more_failed = false;
                                    this.more_songs(uploads, cx);
                                    cx.notify();
                                }),
                            ),
                        ));
                    } else if s.loading_more {
                        foot = foot.children((0..4).map(|_| skeleton::row(true)));
                    }
                }
            }
            Tab::Local => {
                let l = &self.local;
                if let Some(e) = &l.error {
                    let this = cx.entity().downgrade();
                    foot = foot.child(error_state("local-retry", e, cx, move |_, cx| {
                        let _ = this.update(cx, |this, cx| this.rescan(cx));
                    }));
                } else if l.scanning && !l.scanned {
                    foot = foot.child(skeleton::grid(6, self.width));
                } else if !l.lib.songs.is_empty() {
                    let q = self.filter_text(&l.filter, cx);
                    let nothing = l.songs.is_empty() && l.albums.is_empty() && l.artists.is_empty();
                    if nothing && !q.is_empty() {
                        foot =
                            foot.child(note(tf("local.nothing_matches_device", &[("query", &q)])));
                    }
                } else if !l.lib.folders.is_empty() && l.scanned {
                    foot = foot.child(note(t("local.nothing_playable")));
                }
            }
            _ => {}
        }
        foot.into_any_element()
    }

    /// What was typed, trimmed but as typed (the notes quote it).
    fn filter_text(&self, input: &Entity<InputState>, cx: &App) -> String {
        input.read(cx).value().trim().to_owned()
    }
}

/// The lowercased query in a filter box.
/// A folder row (`LocalMusic.svelte`): the path, and the remove button at its end. The page draws it
/// at rest; its wash, and the remove button's red one, are the hover layer's copies (D24).
fn folder_row(i: usize, path: &str, cx: &App, remove: impl Fn(&mut App) + 'static) -> AnyElement {
    let id = ElementId::from(("folder", i));
    let (copy, key) = (path.to_owned(), id.clone());
    let draw: Draw =
        Rc::new(move |look, _, cx| folder_face(&key, &copy, look.t, None, cx).into_any_element());
    let spot_id = ElementId::from(("remove-folder", i));
    // See-through, over the row's copy: the same icon is under it.
    let spot_draw: Draw = Rc::new(|look, _, cx| remove_face(look.t, cx).into_any_element());
    let spot = div()
        .id(spot_id.clone())
        .flex_none()
        .rounded_full()
        .cursor_pointer()
        .on_click(move |_, _, cx| remove(cx))
        .child(remove_face(0., cx));
    let spot = hover::report(spot, spot_id, spot_draw).into_any_element();
    hover::report(folder_face(&id, path, 0., Some(spot), cx), id, draw).into_any_element()
}

/// A folder row at `t`. With the page's remove `spot` it is the resting row; without, the layer's
/// opaque copy, on the panel's tint.
fn folder_face(
    id: &ElementId,
    path: &str,
    t: f32,
    spot: Option<AnyElement>,
    cx: &App,
) -> gpui::Stateful<gpui::Div> {
    let theme = cx.theme();
    let base = theme.background.blend(theme::extra(cx).card.opacity(0.4));
    let copy = spot.is_none();
    div()
        .id(id.clone())
        .flex()
        .items_center()
        .justify_between()
        .gap_3()
        .rounded(theme::radius_lg())
        .px_2()
        .py_1p5()
        .when(copy, |d| d.bg(base.blend(theme.accent.opacity(t))))
        .child(
            div()
                .min_w_0()
                .flex_1()
                .truncate()
                .font_family(theme.mono_font_family.clone())
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(path.to_owned()),
        )
        .child(spot.unwrap_or_else(|| remove_face(0., cx).into_any_element()))
}

/// The remove button's face, its red wash and colour at `t`.
fn remove_face(t: f32, cx: &App) -> gpui::Div {
    let (muted, danger) = (cx.theme().muted_foreground, cx.theme().danger);
    div()
        .size(px(28.))
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .when(t > 0., |d| d.bg(danger.opacity(0.1 * t)))
        .child(icon("Delete02Icon").size_4().text_color(motion::mix(muted, danger, t)))
}

pub(super) fn query(input: &Entity<InputState>, cx: &App) -> String {
    input.read(cx).value().trim().to_lowercase()
}

/// `TrackFilter.svelte`: a round box with a search icon, cleared with its ✕.
pub(super) fn filter_input(state: &Entity<InputState>, cx: &App) -> Input {
    Input::new(state)
        .prefix(icon("SearchList01Icon").size_4().text_color(cx.theme().muted_foreground))
        .cleanable(true)
        .rounded(theme::radius_4xl())
        .w(px(240.))
}

/// Four different covers from the top of the list in a square, one when there are fewer, the
/// tab's icon on a tinted square when there are none.
fn mosaic(songs: &[SongItem], icon_name: &str, cx: &App) -> AnyElement {
    let (side, r) = (112., theme::radius_xl());
    let mut seen: Vec<&str> = Vec::new();
    let mut faces: Vec<&SongItem> = Vec::new();
    for s in songs.iter().take(60) {
        let Some(thumb) = s.thumbnail.as_deref() else { continue };
        if !seen.contains(&thumb) && cover_src(s, 400).is_some() {
            seen.push(thumb);
            faces.push(s);
            if faces.len() == 4 {
                break;
            }
        }
    }
    let theme = cx.theme();
    match faces.as_slice() {
        [] => div()
            .size(px(side))
            .flex_none()
            .rounded(r)
            .bg(theme.primary.opacity(0.1))
            .flex()
            .items_center()
            .justify_center()
            .child(icon(icon_name).size_10().text_color(theme.primary))
            .into_any_element(),
        [one, _, _] | [one, _] | [one] => div()
            .flex_none()
            .rounded(r)
            .shadow_lg()
            .child(cover(one, side, r, 400, cx))
            .into_any_element(),
        four => {
            let muted = theme.muted;
            div()
                .size(px(side))
                .flex_none()
                // Not a wrap: scaled, two tiles can round to a pixel more than the square.
                .grid()
                .grid_cols(2)
                .rounded(r)
                .shadow_lg()
                .children(four.iter().enumerate().filter_map(|(i, s)| {
                    let tile = img(cover_for(s, 400, side / 2., side / 2.)?)
                        .size(px(side / 2.))
                        .object_fit(gpui::ObjectFit::Cover)
                        .with_fallback(move || div().size_full().bg(muted).into_any_element());
                    // Rounded on its outer corner only: a clip on the square would be square.
                    Some(match i {
                        0 => tile.rounded_tl(r),
                        1 => tile.rounded_tr(r),
                        2 => tile.rounded_bl(r),
                        _ => tile.rounded_br(r),
                    })
                }))
                .into_any_element()
        }
    }
}

/// A band's wash (Library ▸ Songs and Uploads, History) and what it was baked from, and the one it
/// replaced (dropped a bake later, once no frame draws it).
#[derive(Default)]
pub(super) struct BandWash {
    art: Option<(u64, Arc<RenderImage>)>,
    spent: Option<Arc<RenderImage>>,
}

impl BandWash {
    /// The wash for the first cover in `songs`, the theme and the page's width, baked when one of
    /// them changed and the cover has loaded (until then, the last one stays). None without a
    /// cover, or when it failed, as the web drops it.
    pub(super) fn get(
        &mut self,
        songs: &[SongItem],
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Arc<RenderImage>> {
        let first = songs.iter().take(60).find(|s| s.thumbnail.is_some())?;
        let bg = cx.theme().background.to_rgb();
        // In steps: it is stretched over the band, and its blur hides the rest.
        let width =
            ((f32::from(super::page_size(window).width) - super::sidebar::width(window) - 48.)
                / 128.)
                .round()
                .max(4.)
                * 128.;
        let key =
            motion::hash((&first.thumbnail, width as u32, [bg.r, bg.g, bg.b].map(f32::to_bits)));
        let stale = self.art.as_ref().is_none_or(|(k, _)| *k != key);
        // None while it loads: the last one stays.
        let cover = stale.then(|| motion::resolve(&cover_src(first, 120), window, cx)).flatten();
        if let Some(cover) = cover {
            let art = cover.and_then(|c| room::rgba(&c)).map(|c| (key, wash(&c, bg, width)));
            if let Some((_, old)) = std::mem::replace(&mut self.art, art) {
                if let Some(older) = self.spent.replace(old) {
                    let _ = window.drop_image(older);
                }
            }
        }
        self.art.as_ref().map(|(_, a)| a.clone())
    }
}

/// The band's wash painted inside its border, as the web's `absolute inset-0` sits.
pub(super) fn wash_canvas(art: Arc<RenderImage>) -> impl IntoElement {
    let r = theme::radius_2xl();
    canvas(
        |_, _, _| {},
        move |b, _, window, _| {
            room::stretch_round(window, b, b, art.clone(), Corners::all(r - px(1.)))
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

/// The Songs band's height at rest (`p-4` around the 112px covers): the wash is baked for it.
const BAND_H: f32 = 144.;

/// `LibrarySongs.svelte`'s wash as one small opaque picture for a band `width` wide: the cover at
/// 60%, filling the band at 110% (so the band shows a stripe across its middle) and blurred as
/// `blur-2xl` blurs it there, under the fade from the background on the left to 40% of it on the
/// right. Stretched over the band; small, since nothing in it is sharp.
fn wash(cover: &RgbaImage, bg: Rgba, width: f32) -> Arc<RenderImage> {
    // from-background via-background/80 to-background/40, left to right
    room::wash(cover, bg, width, BAND_H, 0.6, |u, _| {
        if u < 0.5 {
            1. - 0.4 * u
        } else {
            0.8 - 0.8 * (u - 0.5)
        }
    })
}

/// `filterTracks` (`TrackFilter.svelte`): the rows whose title, artists or album hold `q`
/// (lowercased), all of them for an empty one.
pub(super) fn filter_tracks(items: &[SongItem], q: &str) -> Vec<usize> {
    let holds = |s: &SongItem| {
        [Some(&s.title), Some(&s.artists), s.album.as_ref()]
            .into_iter()
            .flatten()
            .any(|f| f.to_lowercase().contains(q))
    };
    (0..items.len()).filter(|&i| q.is_empty() || holds(&items[i])).collect()
}

/// `match` in `localsearch.ts`: every word of `q` (lowercased) somewhere in an item, best first:
/// the title is the query, starts with it, holds it, then a match only elsewhere. Stable, so equal
/// ranks keep library order. An empty query lets everything through. `text` gives an item's
/// lowercased title and everything worth matching.
pub(super) fn ranked<T: Clone, S: AsRef<str>>(
    items: &[T],
    q: &str,
    text: impl Fn(&T) -> (S, S),
) -> Vec<T> {
    if q.is_empty() {
        return items.to_vec();
    }
    let terms: Vec<&str> = q.split_whitespace().collect();
    let mut hits: Vec<(u8, &T)> = items
        .iter()
        .filter_map(|item| {
            let (name, hay) = text(item);
            let (name, hay) = (name.as_ref(), hay.as_ref());
            terms.iter().all(|w| hay.contains(w)).then(|| {
                let rank = if name == q {
                    0
                } else if name.starts_with(q) {
                    1
                } else if name.contains(q) {
                    2
                } else {
                    3
                };
                (rank, item)
            })
        })
        .collect();
    hits.sort_by_key(|(rank, _)| *rank);
    hits.into_iter().map(|(_, item)| item.clone()).collect()
}

/// Whether a row of Library ▸ Songs can leave it (`songLibraryRemoval`): by the token its menu
/// came with, or else by clearing the like that put it there. A song there only because its album
/// is saved has neither: YouTube sends it with no menu, the album is what holds it.
fn removable(song: &SongItem, cx: &App) -> bool {
    song.library.as_ref().is_some_and(|l| l.remove_token.is_some())
        || rating::rating_of(song, cx) == Rating::Like
}

/// `(plays, last played_at)` for a card: an album's or artist's from what was heard; a
/// playlist's only by its place in what plays started from (`recents`, newest first), its plays
/// uncounted.
fn heard_of(item: &BrowseItem, heard: &Heard, recents: &[BrowseItem]) -> Option<(i64, i64)> {
    match item.kind {
        "album" => heard.of(&item.id, None),
        "artist" => heard.of(&item.id, Some(&item.title)),
        _ => recents.iter().position(|r| r.id == item.id).map(|at| (0, i64::MAX - at as i64)),
    }
}

/// `items` in `sort`. Stable: what ties keeps YouTube's order, and what was never played goes
/// last.
fn order(items: &mut [BrowseItem], sort: Sort, heard: &Heard, recents: &[BrowseItem]) {
    use std::cmp::Reverse;
    let of = |i: &BrowseItem| heard_of(i, heard, recents);
    match sort {
        Sort::Added => {}
        Sort::Played => items.sort_by_cached_key(|i| Reverse(of(i).map(|h| h.1))),
        Sort::Plays => items.sort_by_cached_key(|i| Reverse(of(i).map(|h| h.0).filter(|&p| p > 0))),
        Sort::Title => items.sort_by_cached_key(|i| i.title.to_lowercase()),
        Sort::Maker => items.sort_by_cached_key(|i| (maker(i), i.title.to_lowercase())),
    }
}

/// Who made a card, lowercased: its first linked artist, else its subtitle's second part ("Album
/// • Daft Punk • 2013", "Playlist • You • 12 songs"), else its first.
pub(super) fn maker(i: &BrowseItem) -> String {
    // "On this device • 12 songs": the place is who made it, never the count.
    if is_local_playlist(&i.id) {
        return t("library.on_this_device").to_lowercase();
    }
    if let Some(r) = i.artist_runs.first() {
        return r.text.to_lowercase();
    }
    let parts: Vec<&str> = i.subtitle.as_deref().unwrap_or("").split(" • ").collect();
    parts.get(1).or(parts.first()).map_or_else(String::new, |p| p.trim().to_lowercase())
}

/// The rows that changed between `old` and `new`: the run between their common head and tail, as
/// the range it replaces in `old` and how many rows take its place.
pub(super) fn changed<T: PartialEq>(old: &[T], new: &[T]) -> (Range<usize>, usize) {
    let head = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    let tail =
        old[head..].iter().rev().zip(new[head..].iter().rev()).take_while(|(a, b)| a == b).count();
    (head..old.len() - tail, new.len() - head - tail)
}

/// The width the cards get: the page's, less its padding.
fn content_w(window: &Window, cx: &App) -> f32 {
    super::detail::page_width(window, cx) - 48.
}

impl Render for LibraryPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Hover copies follow their rows as the list scrolls (D85).
        super::hover::follow_list(&self.list);
        // A resize redraws a cached view, so this is where the grid learns the page's new width.
        // The list forgets its rows' heights when its width changes, so a wider card re-measures.
        self.width = content_w(window, cx);
        let cols = cards::columns(self.width);
        if cols != self.cols {
            self.cols = cols;
            self.layout(false, cx);
        }
        div().size_full().child(
            // Room under the last row for the player bar's card, which floats over the page (D72).
            list(self.list.clone(), cx.processor(|this, ix, window, cx| this.row(ix, window, cx)))
                .size_full()
                .pb(px(super::bar_h())),
        )
    }
}

/// New playlist and Import a file, under an empty Playlists tab.
fn make_buttons() -> AnyElement {
    div()
        .mt_3()
        .flex()
        .flex_wrap()
        .gap_2()
        .child(
            button("lib-empty-new")
                .outline()
                .icon(Icon::new(Hi("Add01Icon")))
                .label(t("nav.new_playlist"))
                .px_3()
                .on_click(|_, window, cx| {
                    super::playlists::open_new(Vec::new(), false, window, cx)
                }),
        )
        .child(
            button("lib-empty-import")
                .outline()
                .icon(Icon::new(Hi("FileImportIcon")))
                .label(t("library.import_file"))
                .px_3()
                .tooltip(t("library.import_file_tooltip"))
                .on_click(|_, _, cx| super::playlists::pick_file(cx)),
        )
        .into_any_element()
}

/// "Coming from Spotify?" under an empty library: opens the import. Its wash is the hover layer's
/// copy (D24).
fn nudge_card(cx: &App) -> AnyElement {
    let key = ElementId::from("lib-nudge");
    let draw: Draw = Rc::new(|look, _, cx| nudge_face(look.t, cx).into_any_element());
    let face = nudge_face(0., cx)
        .cursor_pointer()
        .on_click(|_, window, cx| super::import::open(None, window, cx));
    div().mt_4().max_w(px(448.)).child(hover::report(face, key, draw)).into_any_element()
}

fn nudge_face(lit: f32, cx: &App) -> gpui::Stateful<gpui::Div> {
    let theme = cx.theme();
    let (primary, muted, border) = (theme.primary, theme.muted_foreground, theme.border);
    let r = theme::radius_2xl();
    div()
        .id("lib-nudge-card")
        .relative()
        .flex()
        .items_center()
        .gap_4()
        .rounded(r)
        .bg(theme.background.blend(theme.accent.opacity(lit)))
        .p_4()
        .child(icon("SpotifyIcon").size(px(32.)).flex_none().text_color(primary))
        .child(
            div()
                .min_w_0()
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .text_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .child(t("import.nudge_title"))
                        .child(super::settings::rows::badge(t("import.experimental"), cx)),
                )
                .child(div().text_xs().text_color(muted).child(t("import.nudge_desc"))),
        )
        .child(div().absolute().inset_0().rounded(r).border_1().border_color(border))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card(kind: &'static str, id: &str, title: &str) -> BrowseItem {
        BrowseItem {
            kind,
            id: id.into(),
            title: title.into(),
            subtitle: None,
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
    fn sorts_put_the_played_first_and_keep_youtubes_order_on_ties() {
        let song = |id: &str, album: &str| {
            serde_json::to_string(&SongItem {
                video_id: id.into(),
                album_id: Some(album.into()),
                ..Default::default()
            })
            .unwrap()
        };
        let heard = Heard::new(vec![(song("a", "MPREb"), 1, 500), (song("b", "MPREc"), 9, 100)]);
        let mut items = vec![
            card("album", "MPREa", "zed"),
            card("album", "MPREb", "Alpha"),
            card("album", "MPREc", "mid"),
        ];
        let ids = |items: &[BrowseItem]| items.iter().map(|i| i.id.clone()).collect::<Vec<_>>();
        order(&mut items, Sort::Played, &heard, &[]);
        assert_eq!(ids(&items), ["MPREb", "MPREc", "MPREa"]);
        order(&mut items, Sort::Plays, &heard, &[]);
        assert_eq!(ids(&items), ["MPREc", "MPREb", "MPREa"]);
        order(&mut items, Sort::Title, &heard, &[]);
        assert_eq!(ids(&items), ["MPREb", "MPREc", "MPREa"]);
        // A playlist was played by where a play started from it.
        let recents = [card("playlist", "VLy", ""), card("playlist", "VLx", "")];
        let mut lists = vec![
            card("playlist", "VLx", ""),
            card("playlist", "VLz", ""),
            card("playlist", "VLy", ""),
        ];
        order(&mut lists, Sort::Played, &heard, &recents);
        assert_eq!(ids(&lists), ["VLy", "VLx", "VLz"]);
    }

    #[test]
    fn the_band_wash_fades_in_from_the_background() {
        let bg = Rgba { r: 0.1, g: 0.1, b: 0.1, a: 1. };
        let cover = RgbaImage::from_pixel(32, 32, image::Rgba([0, 0, 255, 255]));
        let art = wash(&cover, bg, 1280.);
        let (w, bytes) = (art.size(0).width.0 as usize, art.as_bytes(0).unwrap());
        let at = |x: usize| &bytes[(12 * w + x) * 4..(12 * w + x) * 4 + 4];
        // BGRA. The left edge is the page's own colour; the right shows the cover at 60% under 40%.
        assert!(at(0)[..3].iter().all(|c| c.abs_diff(26) <= 1) && at(0)[3] == 255, "{:?}", at(0));
        assert!(at(w - 1)[0] > 100 && at(w - 1)[2] < 20, "{:?}", at(w - 1));
    }

    #[test]
    fn a_page_landing_at_the_end_splices_only_the_new_rows() {
        let old = [Row::Head, Row::Band, Row::Song(0), Row::Song(1), Row::Foot];
        let new = [Row::Head, Row::Band, Row::Song(0), Row::Song(1), Row::Song(2), Row::Foot];
        assert_eq!(changed(&old, &new), (4..4, 1));
        assert_eq!(changed(&new, &new), (6..6, 0));
        // A narrower filter drops rows from the end of the run.
        assert_eq!(changed(&new, &old), (4..5, 0));
        // A grid one row longer adds that row only.
        let grid = [Row::Head, Row::Cards(0), Row::Foot];
        assert_eq!(
            changed(&grid, &[Row::Head, Row::Cards(0), Row::Cards(1), Row::Foot]),
            (2..2, 1)
        );
    }

    #[test]
    fn local_search_needs_every_word_and_ranks_the_title_first() {
        let songs =
            ["Yellow Submarine|beatles", "Yellow|coldplay", "Submarine Song|beatles yellow"];
        let text = |s: &&str| {
            let (title, rest) = s.split_once('|').unwrap();
            (title.to_lowercase(), format!("{} {rest}", title.to_lowercase()))
        };
        assert_eq!(ranked(&songs, "beatles yellow", text), [songs[0], songs[2]]);
        assert_eq!(ranked(&songs, "yellow", text), [songs[1], songs[0], songs[2]]);
        assert_eq!(ranked(&songs, "", text), songs);
        assert!(ranked(&songs, "nothing", text).is_empty());
    }

    #[test]
    fn the_song_filter_reads_title_artists_and_album() {
        let song = |title: &str, artists: &str, album: Option<&str>| SongItem {
            title: title.into(),
            artists: artists.into(),
            album: album.map(Into::into),
            ..Default::default()
        };
        let items = [
            song("One", "U2", Some("Achtung Baby")),
            song("Two", "Someone", None),
            song("x", "y", None),
        ];
        assert_eq!(filter_tracks(&items, "achtung"), [0]);
        assert_eq!(filter_tracks(&items, "some"), [1]);
        assert_eq!(filter_tracks(&items, ""), [0, 1, 2]);
    }
}
