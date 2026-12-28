//! The sidebar (`Sidebar.svelte`, built past it, D73): the app's name, the nav, and the library in
//! sections that fold (Pinned, Recently played, Playlists, Albums, Artists), with kind chips, a
//! field that finds a name, a sort for the playlists, and song rows dropped on a playlist to add
//! them. It folds to a rail of icons and covers (its button, Ctrl+B, and always under the web's
//! `lg`). Its own cached view: drawn inline it was rebuilt on every frame of a lyric sweep, a hover,
//! a bar tick.

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::time::{Duration, Instant};

use crate::theme;
use gpui::{
    canvas, div, list, point, prelude::*, px, radians, size, Anchor, AnyElement, App, Bounds,
    ClickEvent, Context, Corners, DragMoveEvent, ElementId, Entity, FontWeight, ListAlignment,
    ListState, MouseButton, Pixels, Point, SharedString, Subscription, Transformation, WeakEntity,
    Window,
};
use gpui_component::button::ButtonVariants as _;
use gpui_component::input::{Enter, Escape, Input, InputEvent, InputState};
use gpui_component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_component::tooltip::Tooltip;
use gpui_component::{ActiveTheme as _, Icon, Sizable as _};
use innertube::{BrowseItem, Rating, SongItem};
use limusic_core::local::is_local_song;
use limusic_core::state::{is_local_playlist, ON_REPEAT_ID};
use limusic_core::writes::LIKED_MUSIC_ID;

use super::customize::{open as open_customize, Tab};
use super::nav::{self, Nav, Page};
use super::tracks::Hi;
use super::widgets::{button, chip, cover, cover_src, ghost, icon};
use super::{
    bar, cards, folders, home, motion, picker, playlists, rating, skeleton, toast, Models, Panels,
};
use crate::i18n::{t, tf};
use crate::model::{hidden, Library, Queue};

pub(super) mod customize;
pub(super) mod layout;
mod own;
mod tree;

use layout::{Layout, Link};
pub(super) use tree::{ghost_of, Moved};

/// The sidebar's width, open.
pub(super) const WIDE: f32 = 240.;
/// Its width folded to icons.
const RAIL: f32 = 64.;
/// Under this window width it is always the rail, as under the web's `lg`.
const NARROW: f32 = 1024.;

thread_local! {
    /// The user folded it (`native_sidebar_folded`). Every page that sizes itself from the window
    /// less the sidebar reads it, so it lives here and not in the view.
    static FOLDED: Cell<bool> = const { Cell::new(false) };
}

/// The rail shows in a window `w` wide.
fn railed(w: f32) -> bool {
    FOLDED.get() || w < NARROW
}

/// The sidebar's width in a window `w` wide.
pub(super) fn width_in(w: f32) -> f32 {
    if railed(w) {
        RAIL
    } else {
        WIDE
    }
}

/// What the sidebar takes of `window`'s width: what a page leaves out.
pub(super) fn width(window: &Window) -> f32 {
    width_in(f32::from(window.viewport_size().width))
}

/// Native's own keys (D5): the Tauri app keeps its pins and its fold in the webview's storage.
pub(super) const FOLDED_KEY: &str = "native_sidebar_folded";
pub(super) const PINS_KEY: &str = "native_sidebar_pins";
const SORT_KEY: &str = "native_sidebar_sort";
const SHUT_KEY: &str = "native_sidebar_shut";
/// The cards kept out of the sidebar one by one, as cards: the list naming them may not be loaded.
const HIDDEN_KEY: &str = "native_sidebar_hidden";
/// More than the web's three: they have a section of their own here.
const MAX_PINS: usize = 6;
/// Recently played shows this many; the rest are a sort away.
const RECENT_ROWS: usize = 5;
/// A play that has not started by now has failed (its toast said so): its cover stops loading.
const START_LIMIT: Duration = Duration::from_secs(8);
const ROW_H: f32 = 52.;

/// A pin's card in the library's list of its kind, and whether that list has loaded.
fn pin_in<'a>(lib: &'a Library, pin: &BrowseItem) -> (Option<&'a BrowseItem>, bool) {
    let (list, loaded) = match pin.kind {
        "album" => (&lib.albums, lib.extras_loaded),
        "artist" => (&lib.artists, lib.extras_loaded),
        _ => (&lib.playlists, lib.loaded),
    };
    (list.iter().find(|i| i.id == pin.id), loaded)
}

/// A part of the library, each under a heading that folds it.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Part {
    Pinned,
    Recent,
    Folders,
    Playlists,
    Albums,
    Artists,
}

impl Part {
    const ALL: [Part; 6] =
        [Part::Pinned, Part::Recent, Part::Folders, Part::Playlists, Part::Albums, Part::Artists];

    fn key(self) -> &'static str {
        match self {
            Part::Pinned => "pinned",
            Part::Recent => "recent",
            Part::Folders => "folders",
            Part::Playlists => "playlists",
            Part::Albums => "albums",
            Part::Artists => "artists",
        }
    }

    fn label(self) -> String {
        t(match self {
            Part::Pinned => "sidebar.pinned",
            Part::Recent => "sidebar.recent",
            Part::Folders => "folders.title",
            Part::Playlists => "library.playlists_tab",
            Part::Albums => "library.albums_tab",
            Part::Artists => "library.artists_tab",
        })
    }

    /// Its heading's icon; the three kinds share the Library page's tab icons.
    fn icon(self) -> &'static str {
        match self {
            Part::Pinned => "Pin02Icon",
            Part::Recent => "HourglassIcon",
            Part::Folders => "FolderLibraryIcon",
            Part::Playlists => "Playlist02Icon",
            Part::Albums => "MusicNoteSquare02Icon",
            Part::Artists => "UserSharingIcon",
        }
    }

    /// The kind of card it lists, for the parts that are one kind.
    fn kind(self) -> Option<&'static str> {
        match self {
            Part::Playlists => Some("playlist"),
            Part::Albums => Some("album"),
            Part::Artists => Some("artist"),
            _ => None,
        }
    }
}

/// The playlists' order.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Sort {
    /// As YouTube lists them, this machine's after On Repeat.
    Library,
    /// What plays last started from first (Jump back in's list), the rest after in library order.
    Recent,
    Az,
    /// As the listener dragged them (`own.rs`).
    Own,
}

impl Sort {
    const ALL: [Sort; 4] = [Sort::Library, Sort::Recent, Sort::Az, Sort::Own];

    fn key(self) -> &'static str {
        match self {
            Sort::Library => "library",
            Sort::Recent => "recent",
            Sort::Az => "az",
            Sort::Own => "own",
        }
    }

    fn label(self) -> String {
        t(match self {
            Sort::Library => "sidebar.sort_library",
            Sort::Recent => "sidebar.sort_recent",
            Sort::Az => "sidebar.sort_az",
            Sort::Own => "sidebar.sort_own",
        })
    }
}

/// `all` in `sort`, On Repeat and Liked Music leading in the two sorts of our own, as a library
/// keeps its own lists on top. `recent`: Jump back in's list, newest first. `own`: the ids as the
/// listener put them.
fn order(
    all: &[BrowseItem],
    sort: Sort,
    recent: &[BrowseItem],
    own: Option<&Vec<String>>,
) -> Vec<BrowseItem> {
    let mut out = all.to_vec();
    let rest = |i: &BrowseItem| i.id != ON_REPEAT_ID && i.id != LIKED_MUSIC_ID;
    match sort {
        Sort::Library => {}
        Sort::Recent => {
            let rank = |i: &BrowseItem| recent.iter().position(|r| r.id == i.id);
            out.sort_by_key(|i| (rest(i), rank(i).unwrap_or(usize::MAX)));
        }
        Sort::Az => out.sort_by_cached_key(|i| (rest(i), i.title.to_lowercase())),
        Sort::Own => own::arrange(&mut out, own, |i| &i.id),
    }
    out
}

/// A row's second line. A playlist keeps its count and drops its owner (`rowSubtitle`): YouTube
/// says "Owner • 20 tracks" and the sidebar is too narrow for both. Anything with no number in it
/// stays whole.
fn byline(item: &BrowseItem) -> Option<String> {
    let s = item.subtitle.as_deref().filter(|s| !s.is_empty())?;
    if item.kind != "playlist" {
        return Some(s.to_owned());
    }
    let mut count = s.split('•').map(str::trim).filter(|p| p.chars().any(|c| c.is_ascii_digit()));
    Some(count.next_back().unwrap_or(s).to_owned())
}

/// Songs dragged from a track row, to drop on a playlist here, or in another place of their own.
#[derive(Clone)]
pub(super) struct Dragged {
    /// The row the pointer took.
    pub song: SongItem,
    /// Every song that goes with it (the ticked ones), read when the drag starts.
    all: std::cell::OnceCell<Vec<SongItem>>,
}

impl Dragged {
    pub fn new(song: SongItem) -> Self {
        Dragged { song, all: Default::default() }
    }

    /// The drag started, with these songs.
    pub fn take(&self, songs: Vec<SongItem>) {
        let _ = self.all.set(songs);
    }

    pub fn songs(&self) -> &[SongItem] {
        self.all.get().map_or(std::slice::from_ref(&self.song), |all| all)
    }

    /// A file on this machine goes only into a playlist on this machine, and has nothing to like.
    fn local(&self) -> bool {
        self.songs().iter().any(|s| is_local_song(&s.video_id))
    }
}

#[derive(Clone)]
#[allow(clippy::large_enum_variant)] // a few hundred rows; a Box each would buy nothing
enum Row {
    Head(Part, Option<usize>),
    /// A card, and where it sits in the folders' tree (nowhere outside it).
    Item(Part, BrowseItem, tree::Nest),
    Folder(tree::FolderRow),
    /// A row still loading.
    Ghost,
    Note(String),
    /// The rail's line between its pins and the rest.
    Rule,
}

impl Row {
    /// What the row is, to find where a new list starts to differ from the old one.
    fn key(&self) -> u64 {
        match self {
            Row::Head(p, n) => motion::hash(("head", p.key(), n)),
            Row::Item(p, i, n) => motion::hash((
                p.key(),
                &i.id,
                &i.title,
                &i.subtitle,
                &i.thumbnail,
                n.depth,
                &n.parent,
            )),
            Row::Folder(f) => f.key(),
            Row::Ghost => motion::hash("ghost"),
            Row::Note(s) => motion::hash(("note", s)),
            Row::Rule => motion::hash("rule"),
        }
    }
}

pub struct Sidebar {
    models: Models,
    nav: Entity<Nav>,
    panels: Entity<Panels>,
    shell: WeakEntity<super::Shell>,
    /// A song is loaded, and it plays.
    now: (bool, bool),
    /// The id and the name of what the queue plays from, unless autoplay has moved past its end.
    from: Option<(Option<String>, Option<String>)>,
    rail: bool,
    sort: Sort,
    /// Each list as the listener put it, for `Sort::Own`.
    own: own::Own,
    /// What is dragged over the list from one place in it to another.
    held: Option<own::Held>,
    /// The parts folded shut.
    shut: HashSet<Part>,
    /// The chips on: only these kinds of card. None on lists every kind.
    kinds: HashSet<&'static str>,
    find: Option<Entity<InputState>>,
    finding: bool,
    query: String,
    pins: Vec<BrowseItem>,
    /// What shows and in what order (Customize layout).
    arranged: Layout,
    /// The cards kept out of the sidebar.
    hidden: Vec<BrowseItem>,
    recents: Vec<BrowseItem>,
    /// The playlists a song can be dropped on (`picker::targets`).
    targets: HashSet<String>,
    /// The albums and artists were asked for once this run: a failure is not asked again in a loop.
    extras_asked: bool,
    /// The card whose play is being fetched, and since when.
    starting: Option<(String, Instant)>,
    /// The row a drop just landed on: the song's cover flies into its art, which pops and flashes.
    landing: Option<Landing>,
    /// When each part last unfolded, so its rows fade in.
    opened: [Option<Instant>; 6],
    /// The folders open in the tree (`native_sidebar_folders_open`).
    open: HashSet<String>,
    /// The folders there are, to tell a new one when the list changes.
    folder_ids: HashSet<String>,
    /// Folders shutting, and since when: their rows fold away before they leave the list.
    leaving: HashMap<String, Instant>,
    /// Tree rows growing in, by identity: since when, and their delay in the cascade.
    grown: HashMap<String, (Instant, f32)>,
    /// The next layout lets the tree's new rows grow in.
    arriving: bool,
    /// The folder a drag rests on, and since when: it springs open after a moment.
    spring: Option<(String, Instant)>,
    /// Rows that moved last frame, measured once more when they stop.
    settle: Option<Range<usize>>,
    /// The motion settings as the last frame read them, for the tree's rows.
    still: bool,
    curve: gpui_base::Easing,
    grow_for: Duration,
    shut_for: Duration,
    rows: Vec<Row>,
    keys: Vec<u64>,
    list: ListState,
    /// A Spotify import in the background, under the links (its own view: it moves four times a
    /// second).
    import: Entity<super::import::Pill>,
    _subs: Vec<Subscription>,
}

impl Sidebar {
    pub(super) fn new(
        models: Models,
        shell: WeakEntity<super::Shell>,
        cx: &mut Context<Self>,
    ) -> Self {
        let ui = cx.global::<nav::Ui>();
        let (nav, panels) = (ui.nav.clone(), ui.panels.clone());
        let st = ui.state.clone();
        let folder_model = folders::model(cx);
        let subs = vec![
            cx.observe(&folder_model, |this, _, cx| this.folders_changed(cx)),
            cx.observe(&nav, |_, _, cx| cx.notify()),
            cx.observe(&panels, |_, _, cx| cx.notify()),
            cx.observe(&models.library, |this, _, cx| {
                this.want_extras(cx);
                // Deleting a playlist drops it from the recents, where the last read still names
                // it: the list is read again with the library it changed.
                this.recents = home::recents(&nav::state(cx));
                this.layout(cx);
                cx.notify();
            }),
            // Only whether something is loaded and plays: not on every position tick, which redrew
            // the whole sidebar four times a second.
            cx.observe(&models.playback, |this, pb, cx| {
                let p = pb.read(cx);
                let now = (p.now.is_some(), p.playing);
                if now != this.now {
                    this.now = now;
                    cx.notify();
                }
            }),
            // A new source: a play started, so Recently played and its sort move too.
            cx.observe(&models.queue, |this, q, cx| {
                let from = playing_from(q.read(cx));
                if from != this.from {
                    this.from = from;
                    this.starting = None;
                    this.recents = home::recents(&nav::state(cx));
                    this.layout(cx);
                    cx.notify();
                }
            }),
        ];
        let db = &st.db;
        let folded = db.get_setting(FOLDED_KEY).as_deref() == Some("1");
        FOLDED.set(folded);
        let sort = db
            .get_setting(SORT_KEY)
            .and_then(|s| Sort::ALL.into_iter().find(|k| k.key() == s))
            .unwrap_or(Sort::Library);
        // Albums and artists start shut: opening one asks YouTube for them.
        let shut = match db.get_setting(SHUT_KEY) {
            Some(s) => {
                let keys: Vec<String> = serde_json::from_str(&s).unwrap_or_default();
                Part::ALL.into_iter().filter(|p| keys.iter().any(|k| k == p.key())).collect()
            }
            None => [Part::Albums, Part::Artists].into(),
        };
        let pins = db.get_setting(PINS_KEY).and_then(|s| serde_json::from_str(&s).ok());
        let own = db.get_setting(own::OWN_KEY).and_then(|s| serde_json::from_str(&s).ok());
        let hidden = db.get_setting(HIDDEN_KEY).and_then(|s| serde_json::from_str(&s).ok());
        let arranged = Layout::load(db);
        let open: Vec<String> = db
            .get_setting(tree::OPEN_KEY)
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        let folder_ids = folder_model.read(cx).all.iter().map(|f| f.id.clone()).collect();
        let p = models.playback.read(cx);
        let now = (p.now.is_some(), p.playing);
        let from = playing_from(models.queue.read(cx));
        let mut this = Sidebar {
            models,
            nav,
            panels,
            shell,
            now,
            from,
            rail: folded,
            sort,
            own: own.unwrap_or_default(),
            held: None,
            shut,
            kinds: HashSet::new(),
            find: None,
            finding: false,
            query: String::new(),
            pins: pins.unwrap_or_default(),
            arranged,
            hidden: hidden.unwrap_or_default(),
            recents: home::recents(&st),
            targets: HashSet::new(),
            extras_asked: false,
            starting: None,
            landing: None,
            opened: [None; 6],
            open: open.into_iter().collect(),
            folder_ids,
            leaving: HashMap::new(),
            grown: HashMap::new(),
            arriving: false,
            spring: None,
            settle: None,
            still: motion::still(cx),
            curve: motion::enter(cx),
            grow_for: motion::normal(cx),
            shut_for: motion::fast(cx),
            rows: Vec::new(),
            keys: Vec::new(),
            list: ListState::new(0, ListAlignment::Top, px(400.)),
            import: cx.new(super::import::Pill::new),
            _subs: subs,
        };
        this.layout(cx);
        this
    }

    fn save(&self, key: &str, value: &str, cx: &App) {
        nav::state(cx).db.set_setting(key, value);
    }

    /// Ask for the saved albums and artists once the playlists are in, when a part that lists
    /// them is open. Once a run: the Library page retries a failure.
    fn want_extras(&mut self, cx: &mut Context<Self>) {
        let lib = self.models.library.read(cx);
        // A name being found may be a saved album or artist, unless the chips leave only playlists.
        let finding = !self.query.trim().is_empty()
            && (self.kinds.is_empty() || self.kinds.iter().any(|k| *k != "playlist"));
        let open = |p: Part| self.arranged.shows(p.key()) && !self.shut.contains(&p);
        let wanted = finding
            || self.kinds.iter().any(|k| *k != "playlist")
            || open(Part::Albums)
            || open(Part::Artists);
        if self.extras_asked
            || !wanted
            || !lib.loaded
            || lib.extras_loaded
            || lib.extras_loading
            || !nav::state(cx).it.is_logged_in()
        {
            return;
        }
        self.extras_asked = true;
        let st = nav::state(cx);
        self.models.library.update(cx, |l, cx| l.load_extras(&st, cx));
    }

    /// The pins as the library has them now: a renamed playlist shows its new name, and one taken
    /// out of the library goes once its list has loaded without it (`orderLibrary`).
    fn pinned(&self, lib: &Library) -> Vec<BrowseItem> {
        self.pins
            .iter()
            .filter_map(|p| match pin_in(lib, p) {
                (Some(live), _) => Some(live.clone()),
                // A pin carried from the Tauri app by its id alone waits for the list to name it.
                (None, loaded) if loaded || p.title.is_empty() => None,
                (None, _) => Some(p.clone()),
            })
            .collect()
    }

    /// The rows from the library, the pins, the chip, the field and the folds. A list that starts
    /// the same keeps its rows and its scroll; only where it differs is measured again.
    fn layout(&mut self, cx: &mut Context<Self>) {
        self.targets = picker::targets(&[], cx).into_iter().map(|p| p.id).collect();
        let rows = self.build(cx);
        let old = std::mem::take(&mut self.rows);
        self.mark_grown(&old, &rows);
        let keys: Vec<u64> = rows.iter().map(Row::key).collect();
        let same = self.keys.iter().zip(&keys).take_while(|(a, b)| a == b).count();
        if same < self.keys.len() || same < keys.len() {
            self.list.splice(same..self.keys.len(), keys.len() - same);
        }
        (self.rows, self.keys) = (rows, keys);
    }

    fn build(&self, cx: &App) -> Vec<Row> {
        let lib = self.models.library.read(cx);
        let query = self.query.trim().to_lowercase();
        // The rail has no field: a name typed before it folded waits for the field to come back.
        let finding = !query.is_empty() && !self.rail;
        // Finding reaches what is switched off or hidden too: hiding a thing keeps it out of the
        // way, not out of reach.
        let keep = |i: &BrowseItem| {
            (self.kinds.is_empty() || self.kinds.contains(&*i.kind))
                && (!finding || i.title.to_lowercase().contains(&query))
                && (finding || !self.is_hidden(&i.id))
                && !hidden(&i.id)
        };
        let shows = |p: Part| finding || self.arranged.shows(p.key());
        let pins = self.pinned(lib);
        // With Pinned switched off, its cards go back among their kind.
        let pinned: HashSet<&str> =
            pins.iter().filter(|_| shows(Part::Pinned)).map(|p| p.id.as_str()).collect();
        let all = folders::model(cx).read(cx).all.clone();
        // A card in a folder stays in its kind's part too: a folder groups, it does not hide.
        let fresh = |i: &BrowseItem| !pinned.contains(i.id.as_str()) && keep(i);
        let filtering = finding || !self.kinds.is_empty();
        let mut tree =
            self.tree_rows(&all, lib, &keep, filtering, if finding { &query } else { "" });
        let tops = folders::kids(&all, None).len();
        let signed_in = nav::state(cx).it.is_logged_in();

        let mut parts: Vec<(Part, Vec<BrowseItem>)> = Vec::new();
        for part in self.arranged.parts().into_iter().filter(|p| shows(*p)) {
            let items = match part {
                Part::Pinned => pins.iter().filter(|i| keep(i)).cloned().collect(),
                Part::Recent => {
                    if !self.kinds.is_empty() || finding || self.rail {
                        continue;
                    }
                    self.recents.iter().filter(|i| fresh(i)).take(RECENT_ROWS).cloned().collect()
                }
                Part::Folders => {
                    if tree.is_empty() || (self.rail && !self.kinds.is_empty()) {
                        continue;
                    }
                    Vec::new()
                }
                Part::Playlists | Part::Albums | Part::Artists => {
                    // The rail lists the playlists, or the kinds the chips picked.
                    let shown = if self.kinds.is_empty() {
                        !self.rail || part == Part::Playlists
                    } else {
                        part.kind().is_some_and(|k| self.kinds.contains(k))
                    };
                    if !shown {
                        continue;
                    }
                    let all = match part {
                        Part::Playlists => {
                            order(&lib.playlists, self.sort, &self.recents, self.own.get(""))
                        }
                        Part::Albums => lib.albums.clone(),
                        _ => lib.artists.clone(),
                    };
                    all.into_iter().filter(|i| fresh(i)).collect()
                }
            };
            parts.push((part, items));
        }

        let mut rows = Vec::new();
        let mut any = false;
        for (part, items) in parts {
            if part == Part::Folders {
                any = true;
                if self.rail {
                    if !rows.is_empty() {
                        rows.push(Row::Rule);
                    }
                } else {
                    rows.push(Row::Head(part, (!filtering).then_some(tops)));
                    if !finding && self.shut.contains(&part) {
                        continue;
                    }
                }
                rows.append(&mut tree);
                continue;
            }
            let extras = matches!(part, Part::Albums | Part::Artists);
            let pending = match part {
                Part::Playlists => lib.loading && lib.playlists.is_empty(),
                _ if extras => lib.extras_loading && !lib.extras_loaded,
                _ => false,
            };
            // Before they are asked for, the albums and artists show a heading to open them by.
            let unasked = extras && signed_in && !lib.extras_loaded && !finding;
            if items.is_empty() && !pending && !unasked {
                continue;
            }
            any |= !items.is_empty();
            if self.rail {
                if !rows.is_empty() {
                    rows.push(Row::Rule);
                }
            } else {
                // Signed out, the albums and artists are this machine's, known from the start.
                let known = !extras || lib.extras_loaded || !signed_in;
                // Recently played is a few by design: no count.
                rows.push(Row::Head(part, (known && part != Part::Recent).then_some(items.len())));
                if !finding && self.shut.contains(&part) {
                    continue;
                }
            }
            if items.is_empty() && pending {
                rows.extend((0..if extras { 2 } else { 6 }).map(|_| Row::Ghost));
            }
            rows.extend(items.into_iter().map(|i| Row::Item(part, i, tree::Nest::default())));
        }
        if finding && !any {
            rows.push(Row::Note(t("common.no_matches")));
        } else if rows.is_empty()
            && lib.loaded
            && !self.rail
            && shows(Part::Playlists)
            && self.hidden.is_empty()
        {
            rows.push(Row::Note(t("library.no_playlists_hint")));
        }
        rows
    }

    /// The queue plays from `item`: its id, or for an album (whose queue carries the album's
    /// playlist id) its name. A playlist matches by id only: two may share a name.
    fn is_from(&self, item: &BrowseItem) -> bool {
        let Some((id, name)) = &self.from else { return false };
        let bare = |s: &str| s.strip_prefix("VL").unwrap_or(s).to_owned();
        id.as_deref().is_some_and(|id| bare(id) == bare(&item.id))
            || (item.kind == "album" && name.as_deref() == Some(item.title.as_str()))
    }

    /// Fold to the rail or open again (Ctrl+B). Under the web's `lg` it is always the rail.
    pub(super) fn toggle_rail(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if f32::from(window.viewport_size().width) < NARROW {
            return;
        }
        let folded = !FOLDED.get();
        FOLDED.set(folded);
        self.save(FOLDED_KEY, if folded { "1" } else { "0" }, cx);
        // Every page sizes itself from the window less the sidebar, cached ones too.
        window.refresh();
        cx.notify();
    }

    /// The field that finds a name (Ctrl+Shift+F), opening the sidebar if it is folded.
    pub(super) fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if f32::from(window.viewport_size().width) < NARROW {
            return;
        }
        if FOLDED.get() {
            self.toggle_rail(window, cx);
        }
        let input = match &self.find {
            Some(input) => input.clone(),
            None => {
                let input = cx.new(|cx| {
                    InputState::new(window, cx).placeholder(t("sidebar.find_placeholder"))
                });
                let sub = cx.subscribe_in(&input, window, |this, input, ev: &InputEvent, _, cx| {
                    if let InputEvent::Change = ev {
                        this.query = input.read(cx).value().to_string();
                        this.want_extras(cx);
                        this.layout(cx);
                        cx.notify();
                    }
                });
                self._subs.push(sub);
                self.find = Some(input.clone());
                input
            }
        };
        self.finding = true;
        input.update(cx, |i, cx| i.focus(window, cx));
        cx.notify();
    }

    fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(input) = &self.find {
            input.update(cx, |i, cx| i.set_value("", window, cx));
        }
        self.finding = false;
        self.query.clear();
        self.layout(cx);
        cx.notify();
    }

    /// Enter in the field: open the first thing it found.
    fn open_first(&mut self, cx: &mut Context<Self>) {
        if let Some(item) = self.rows.iter().find_map(|r| match r {
            Row::Item(_, i, _) => Some(i.clone()),
            _ => None,
        }) {
            cards::open_item(&item, cx);
        }
    }

    fn set_kind(&mut self, kind: &'static str, cx: &mut Context<Self>) {
        if !self.kinds.remove(kind) {
            self.kinds.insert(kind);
        }
        self.want_extras(cx);
        self.layout(cx);
        self.list.scroll_to(gpui::ListOffset::default());
        cx.notify();
    }

    fn set_sort(&mut self, sort: Sort, cx: &mut Context<Self>) {
        if sort == Sort::Own {
            self.own_order(cx);
        }
        self.sort = sort;
        self.save(SORT_KEY, sort.key(), cx);
        self.layout(cx);
        cx.notify();
    }

    fn toggle_part(&mut self, part: Part, cx: &mut Context<Self>) {
        if !self.query.trim().is_empty() {
            return;
        }
        if !self.shut.remove(&part) {
            self.shut.insert(part);
        } else {
            self.opened[part as usize] = Some(Instant::now());
        }
        self.save_shut(cx);
        self.want_extras(cx);
        self.layout(cx);
        cx.notify();
    }

    fn save_shut(&self, cx: &App) {
        let keys: Vec<&str> =
            Part::ALL.iter().filter(|p| self.shut.contains(p)).map(|p| p.key()).collect();
        self.save(SHUT_KEY, &serde_json::Value::from(keys).to_string(), cx);
    }

    fn toggle_pin(&mut self, item: &BrowseItem, cx: &mut Context<Self>) {
        // A pin its loaded list no longer has stops holding a slot; one whose list has not loaded
        // keeps it, shown or not.
        let lib = self.models.library.read(cx);
        self.pins.retain(|p| !matches!(pin_in(lib, p), (None, true)));
        if let Some(at) = self.pins.iter().position(|p| p.id == item.id) {
            self.pins.remove(at);
        } else if self.pins.len() >= MAX_PINS {
            toast::error(cx, tf("toasts.pins_full", &[("max", &MAX_PINS.to_string())]));
            return;
        } else {
            self.pins.push(BrowseItem { play_count: None, ..item.clone() });
            // Pinning is asking to see it.
            if self.is_hidden(&item.id) {
                self.show_card(&item.id, cx);
            }
            self.arrange(|l| l.set_shown(Part::Pinned.key(), true), cx);
        }
        self.save_cards(PINS_KEY, &self.pins, cx);
        self.layout(cx);
        cx.notify();
    }

    fn save_cards(&self, key: &str, cards: &[BrowseItem], cx: &App) {
        match serde_json::to_string(cards) {
            Ok(json) => self.save(key, &json, cx),
            Err(e) => tracing::warn!("sidebar: could not keep {key}: {e}"),
        }
    }

    /// A change to what shows or to its order, kept at once.
    fn arrange(&mut self, f: impl FnOnce(&mut Layout), cx: &mut Context<Self>) {
        let before = self.arranged.clone();
        f(&mut self.arranged);
        if self.arranged == before {
            return;
        }
        self.arranged.save(&nav::state(cx).db);
        // A part back on fades its rows in.
        for part in Part::ALL {
            if self.arranged.shows(part.key()) && !before.shows(part.key()) {
                self.opened[part as usize] = Some(Instant::now());
            }
        }
        // A chip that went would keep filtering with nothing left to turn it off.
        let chips = self.chips(cx);
        self.kinds.retain(|k| chips.iter().any(|(kind, _)| kind == k));
        self.want_extras(cx);
        self.layout(cx);
        cx.notify();
    }

    /// The kinds the chips offer: signed out there are no albums or artists to pick between, and
    /// one kind alone is nothing to pick.
    fn chips(&self, cx: &App) -> Vec<(&'static str, Part)> {
        if !self.arranged.shows("filters") || !nav::state(cx).it.is_logged_in() {
            return Vec::new();
        }
        let all: Vec<_> = Part::ALL
            .into_iter()
            .filter(|p| self.arranged.shows(p.key()))
            .filter_map(|p| Some((p.kind()?, p)))
            .collect();
        if all.len() > 1 {
            all
        } else {
            Vec::new()
        }
    }

    fn is_hidden(&self, id: &str) -> bool {
        self.hidden.iter().any(|h| h.id == id)
    }

    /// Keeps one card out of the sidebar, wherever in it the card would show, and says how to get
    /// it back.
    fn hide_card(&mut self, item: &BrowseItem, cx: &mut Context<Self>) {
        self.hidden.push(BrowseItem { play_count: None, ..item.clone() });
        self.save_cards(HIDDEN_KEY, &self.hidden, cx);
        // Out of sight, it would still hold one of the pins' few slots.
        if self.pins.iter().any(|p| p.id == item.id) {
            self.pins.retain(|p| p.id != item.id);
            self.save_cards(PINS_KEY, &self.pins, cx);
        }
        toast::info(cx, tf("sidebar.hidden_toast", &[("name", &item.title)]));
        self.layout(cx);
        cx.notify();
    }

    fn show_card(&mut self, id: &str, cx: &mut Context<Self>) {
        self.hidden.retain(|h| h.id != id);
        self.save_cards(HIDDEN_KEY, &self.hidden, cx);
        self.layout(cx);
        cx.notify();
    }

    /// The sidebar's own menu, on a right-click anywhere but on a card or a folder: hide `on` (the
    /// key and the name of the link or the part under the pointer), and Customize sidebar.
    fn own_menu(
        me: WeakEntity<Self>,
        on: Option<(&'static str, String)>,
    ) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
        move |m, _, _| {
            let hide = on.clone().map(|(key, name)| {
                let me = me.clone();
                PopupMenuItem::new(tf("sidebar.hide_named", &[("name", &name)]))
                    .icon(Icon::new(Hi("ViewOffSlashIcon")))
                    .on_click(move |_: &ClickEvent, _, cx: &mut App| {
                        let _ = me.update(cx, |s, cx| {
                            s.arrange(|l| l.set_shown(key, false), cx);
                            toast::info(cx, tf("sidebar.hidden_toast", &[("name", &name)]));
                        });
                    })
            });
            let m = match hide {
                Some(item) => m.item(item),
                None => m,
            };
            m.item(
                PopupMenuItem::new(t("sidebar.customize"))
                    .icon(Icon::new(Hi("DashboardSquareEditIcon")))
                    .on_click(|_: &ClickEvent, window, cx: &mut App| {
                        open_customize(Tab::Sidebar, window, cx)
                    }),
            )
        }
    }

    /// The cover's play button: the queue's own source pauses or resumes, anything else plays.
    fn play(&mut self, item: &BrowseItem, cx: &mut Context<Self>) {
        if self.is_from(item) {
            nav::run(cx, |st| Box::pin(async move { st.resume_or_toggle().await }));
            return;
        }
        if self.starting.is_some() {
            return;
        }
        self.starting = Some((item.id.clone(), Instant::now()));
        cards::play_item(item, false, None, cx);
        cx.notify();
    }

    /// A song row can land on `item`.
    fn takes(&self, item: &BrowseItem, d: &Dragged) -> bool {
        takes(&item.id, self.targets.contains(&item.id), d)
    }

    /// Songs dropped on `item`: Liked Music likes them, a playlist takes them as Save to playlist
    /// would, with its toast.
    fn drop_on(
        &mut self,
        item: &BrowseItem,
        d: &Dragged,
        from: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        if !self.takes(item, d) {
            return;
        }
        if item.id == LIKED_MUSIC_ID {
            for song in d.songs() {
                if rating::rating_of(song, cx) == Rating::Like {
                    toast::info(cx, tf("toasts.already_in", &[("playlist", &item.title)]));
                } else {
                    rating::rate(song, Rating::Like, |_| {}, cx);
                }
            }
        } else {
            picker::add(d.songs().to_vec(), vec![item.clone()], picker::Mode::Skip, false, cx);
        }
        let song = d.song.clone();
        self.landing = Some(Landing { id: item.id.clone(), at: Instant::now(), from, song });
        cx.notify();
    }

    /// A row's menu: the card's, Pin to top for what is in the library, and Hide from sidebar (or
    /// back, for one the field found).
    fn menu(
        this: WeakEntity<Self>,
        m: PopupMenu,
        item: &BrowseItem,
        pinnable: bool,
        at: Option<&own::Spot>,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        let steps = at.map(|at| Self::steps(&this, &folders::Moving::Item(item.clone()), at, cx));
        let (pinned, off) = this.upgrade().map_or((false, false), |s| {
            let s = s.read(cx);
            (s.pins.iter().any(|p| p.id == item.id), s.is_hidden(&item.id))
        });
        let it = item.clone();
        cards::item_menu_and(
            m,
            item,
            move |m| {
                let entry =
                    |label: String,
                     name: &'static str,
                     run: fn(&mut Self, &BrowseItem, &mut Context<Self>)| {
                        let (this, it) = (this.clone(), it.clone());
                        PopupMenuItem::new(label).icon(Icon::new(Hi(name))).on_click(
                            move |_: &ClickEvent, _, cx: &mut App| {
                                let _ = this.update(cx, |s, cx| run(s, &it, cx));
                            },
                        )
                    };
                let m = steps.into_iter().flatten().fold(m.separator(), PopupMenu::item);
                let m = match (pinnable, pinned) {
                    (false, _) => m,
                    (_, true) => m.item(entry(t("player.unpin"), "PinOffIcon", Self::toggle_pin)),
                    (_, false) => {
                        m.item(entry(t("player.pin_to_top"), "PinIcon", Self::toggle_pin))
                    }
                };
                m.item(match off {
                    true => entry(t("sidebar.show_card"), "ViewIcon", |s, it, cx| {
                        s.show_card(&it.id, cx)
                    }),
                    false => entry(t("sidebar.hide_card"), "ViewOffSlashIcon", Self::hide_card),
                })
            },
            window,
            cx,
        )
    }

    /// A nav entry (`Sidebar.svelte`'s nav): the page's icon and name, lit with a bar at its left
    /// edge while that page is open. The tint and colour fade in 150 ms (`transition-colors`), the
    /// bar grows in from 40% over 200 ms (its `transition:scale`), a hover washes in. On the rail
    /// the name is the tooltip.
    /// Switched on or off (Customize layout), it unfolds or folds away and the links under it
    /// close up.
    fn nav_item(
        &self,
        link: Link,
        active: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let el: ElementId = ("nav", link as usize).into();
        let id = el.clone();
        let room = motion::follow(
            motion::key(id.clone(), "room"),
            self.arranged.shows(link.key()),
            motion::normal(cx),
            motion::enter(cx),
            true,
            window,
            cx,
        );
        if room <= 0. {
            return None;
        }
        let label = t(link.label());
        let lit = motion::follow(
            motion::key(id.clone(), "lit"),
            active,
            motion::HOVER,
            motion::hover_curve(),
            false,
            window,
            cx,
        );
        let grow = motion::follow(
            motion::key(id.clone(), "bar"),
            active,
            Duration::from_millis(200),
            motion::enter(cx),
            false,
            window,
            cx,
        );
        let hover = motion::Hover::new(&el, window, cx);
        let material = crate::theme::extra(cx).material;
        let mut squeeze = None;
        let theme = cx.theme();
        let (primary, fg, wash) =
            (theme.primary, theme.sidebar_foreground, theme.sidebar_accent.opacity(0.5));
        // Material You lights the page's item as a secondary pill, with no bar beside it.
        // `a[data-nav-item]`: 18px round, squeezing to 12 under a press.
        let (fill, ink, radius) = if material {
            let press =
                gpui_component::material::Press::new(motion::key(id.clone(), "press"), window, cx);
            let t = gpui_component::material::spring_fast(
                motion::key(id, "squeeze"),
                press.on,
                window,
                cx,
            );
            squeeze = Some(press);
            let theme = cx.theme();
            (theme.secondary, theme.secondary_foreground, px(motion::lerp(18., 12., t).max(0.)))
        } else {
            (primary.opacity(0.1), primary, crate::theme::radius_lg())
        };
        let h = hover.t * (1. - lit);
        let color = motion::mix(motion::mix(fg.opacity(0.7), fg, h), ink, lit);
        let scale = if motion::still(cx) { 1. } else { motion::lerp(0.4, 1., grow) };
        let rail = self.rail;
        let item = div()
            .id(el)
            .relative()
            .h(px(40.))
            .px_3()
            .flex()
            .items_center()
            .when(rail, |d| d.justify_center())
            .gap_3()
            .rounded(radius)
            .text_sm()
            .font_weight(if material && active { FontWeight::SEMIBOLD } else { FontWeight::MEDIUM })
            .cursor_pointer()
            .text_color(color)
            .when(!material, |d| d.bg(fill.opacity(lit)))
            .when(h > 0., |d| {
                d.child(div().absolute().inset_0().rounded(radius).bg(wash).opacity(h))
            })
            .when(grow > 0. && !material, |d| {
                d.child(
                    div().absolute().left_0().top_0().bottom_0().flex().items_center().child(
                        div()
                            .h(px(20. * scale))
                            .w(px(4. * scale))
                            .rounded_tr_full()
                            .rounded_br_full()
                            .bg(primary)
                            .opacity(grow),
                    ),
                )
            })
            .on_click(cx.listener(move |this, _, window, cx| match link.page() {
                Some(page) => {
                    let search = page == nav::Page::Search;
                    nav::go(page, cx);
                    if search {
                        let _ = this.shell.update(cx, |s, cx| s.focus_search(window, cx));
                    }
                }
                None => {
                    let _ = this.shell.update(cx, |s, cx| {
                        s.open_settings(super::settings::Tab::General, None, window, cx)
                    });
                }
            }))
            .child(icon(link.icon()).size(px(20.)).flex_none().text_color(color));
        let name = label.clone();
        let item = if rail {
            item.tooltip(move |window, cx| Tooltip::new(label.clone()).build(window, cx))
        } else {
            item.child(div().min_w_0().truncate().child(label))
        };
        let item = match squeeze {
            Some(p) => p.track(item),
            None => item,
        };
        // Settings stays: its menu offers no way to hide it.
        let on = (link != Link::Settings).then(|| (link.key(), name));
        let item = hover.track(item).context_menu(Self::own_menu(cx.entity().downgrade(), on));
        Some(
            div()
                .h(px(44. * room))
                .pt_1()
                .when(room < 1., |d| d.overflow_hidden().opacity(room))
                .child(item)
                .into_any_element(),
        )
    }

    /// A 28 px ghost button with its name, and its keys where it has some, in the tooltip.
    #[allow(clippy::too_many_arguments)]
    fn tool(
        id: &'static str,
        name: &'static str,
        label: String,
        keys: Option<&'static str>,
        color: gpui::Hsla,
        cx: &mut Context<Self>,
        on_click: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> impl IntoElement {
        let b = button(id)
            .custom(ghost(color, cx))
            .map(|b| {
                // Material You's New playlist (`[data-nav-playlists] > button`, D130): a secondary
                // pill, 16px round, squeezing to 10.
                if id != "sb-new" || !crate::theme::extra(cx).material {
                    return b;
                }
                let theme = cx.theme();
                let (fill, ink) = (theme.secondary, theme.secondary_foreground);
                let lit = fill.blend(ink.opacity(0.1));
                b.custom(
                    gpui_component::button::ButtonCustomVariant::new(cx)
                        .color(theme.transparent)
                        .foreground(ink)
                        .hover(lit)
                        .active(lit),
                )
                .bg(fill)
                .squeeze(Some((px(16.), px(10.))))
            })
            .icon(Icon::new(Hi(name)))
            .with_size(px(16. / 0.75))
            .size(px(28.))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                on_click(this, window, cx)
            }));
        bar::hint(id, label, keys, b)
    }

    /// The name and the window's buttons: Discord, light or dark, fold. Folded, only the way back
    /// out; under `lg`, where it cannot open, the app's mark.
    fn header(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let fold_keys = Some("secondary-b");
        if self.rail {
            let narrow = f32::from(window.viewport_size().width) < NARROW;
            let top = if narrow {
                icon("LogoMark").size(px(24.)).text_color(cx.theme().primary).into_any_element()
            } else {
                Self::tool(
                    "sb-unfold",
                    "SidebarLeftIcon",
                    t("a11y.expand_sidebar"),
                    fold_keys,
                    muted,
                    cx,
                    |this, window, cx| this.toggle_rail(window, cx),
                )
                .into_any_element()
            };
            return div()
                .h(px(36.))
                .flex()
                .items_center()
                .justify_center()
                .child(top)
                .into_any_element();
        }
        let dark = cx.theme().is_dark();
        let on = |key: &str| self.arranged.shows(key);
        div()
            .h(px(36.))
            .pl_2()
            .flex()
            .items_center()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .font_family(crate::theme::heading())
                    .text_lg()
                    .font_weight(FontWeight::BOLD)
                    .child("Limusic"),
            )
            .children(on("customize").then(|| {
                Self::tool(
                    "sb-customize",
                    "DashboardSquareEditIcon",
                    t("customize.title"),
                    None,
                    muted,
                    cx,
                    |_, window, cx| open_customize(Tab::Sidebar, window, cx),
                )
            }))
            .children(on("discord").then(|| {
                Self::tool(
                    "sb-discord",
                    "DiscordIcon",
                    t("nav.discord"),
                    None,
                    muted,
                    cx,
                    |_, _, cx| cx.open_url(super::settings::DISCORD_URL),
                )
            }))
            .children(on("theme").then(|| {
                Self::tool(
                    "sb-theme",
                    if dark { "Moon02Icon" } else { "Sun01Icon" },
                    t("a11y.toggle_theme"),
                    None,
                    muted,
                    cx,
                    |_, _, cx| theme::flip(&nav::state(cx).db, cx),
                )
            }))
            .child(Self::tool(
                "sb-fold",
                "SidebarLeftIcon",
                t("a11y.collapse_sidebar"),
                fold_keys,
                muted,
                cx,
                |this, window, cx| this.toggle_rail(window, cx),
            ))
            .into_any_element()
    }

    /// Over the library's rows: its name, find and New Playlist, the field, the kind chips. On the
    /// rail, New Playlist alone. Nothing once every part is switched off, but while finding.
    fn library_head(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let finding = self.finding && !self.rail;
        if !finding && !Part::ALL.iter().any(|p| self.arranged.shows(p.key())) {
            return None;
        }
        let on = |key: &str| self.arranged.shows(key);
        let theme = cx.theme();
        let (muted, border, fg, primary, field) = (
            theme.muted_foreground,
            theme.sidebar_border,
            theme.sidebar_foreground,
            theme.primary,
            theme.input,
        );
        let new = |_: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
            playlists::open_new(Vec::new(), false, window, cx)
        };
        let new_folder = |_: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
            folders::open_new(None, None, window, cx)
        };
        // Material You's rule over the playlists is fainter (`[data-nav-playlists]`, D130).
        let rule = if crate::theme::extra(cx).material { border.opacity(0.5) } else { border };
        let head = div().mt_3().pt_3().border_t_1().border_color(rule).flex().flex_col();
        if self.rail {
            let new = on("new_playlist").then(|| {
                Self::tool("sb-new", "Add01Icon", t("nav.new_playlist"), None, muted, cx, new)
            });
            let new_folder = on("new_folder").then(|| {
                let label = t("folders.new");
                Self::tool("sb-new-folder", "FolderAddIcon", label, None, muted, cx, new_folder)
            });
            let head = head.items_center().pb_1().children(new).children(new_folder);
            return Some(head.into_any_element());
        }
        let find_keys = Some("secondary-shift-f");
        // The field grows open under the title and folds away again, fading as it goes.
        let shown = motion::follow(
            "sb-find-field",
            self.finding,
            motion::normal(cx),
            motion::enter(cx),
            true,
            window,
            cx,
        );
        let title = div()
            .flex()
            .items_center()
            .pl_2()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(fg)
                    .child(t("sidebar.your_library")),
            )
            .children(on("find").then(|| {
                Self::tool(
                    "sb-find",
                    "Search01Icon",
                    t("sidebar.find"),
                    find_keys,
                    motion::mix(muted, primary, shown),
                    cx,
                    |this, window, cx| {
                        if this.finding {
                            this.close_find(window, cx)
                        } else {
                            this.open_find(window, cx)
                        }
                    },
                )
            }))
            .children(on("new_folder").then(|| {
                let label = t("folders.new");
                Self::tool("sb-new-folder", "FolderAddIcon", label, None, muted, cx, new_folder)
            }))
            .children(on("new_playlist").then(|| {
                Self::tool("sb-new", "Add01Icon", t("nav.new_playlist"), None, muted, cx, new)
            }));
        let field = self.find.clone().filter(|_| shown > 0.).map(|input| {
            div().h(px(40. * shown)).overflow_hidden().opacity(shown).child(
                div()
                    .mt_2()
                    .capture_action(cx.listener(|this, _: &Escape, window, cx| {
                        this.close_find(window, cx);
                        cx.stop_propagation();
                    }))
                    .capture_action(cx.listener(|this, _: &Enter, _, cx| {
                        this.open_first(cx);
                        cx.stop_propagation();
                    }))
                    .child(
                        Input::new(&input)
                            .rounded(theme::radius_4xl())
                            // Not `h`: the kit's Input takes that as a multi-line box's height.
                            .min_h(px(32.))
                            .border_color(field)
                            .bg(field.opacity(0.3))
                            .text_sm()
                            .cleanable(true)
                            .prefix(icon("Search01Icon").size_4().mr_1().text_color(muted)),
                    ),
            )
        });
        let chips = self.chips(cx);
        let chips = (!chips.is_empty()).then(|| {
            div().mt_2().flex().flex_wrap().gap_1().children(chips.into_iter().map(
                |(kind, part)| {
                    let on = self.kinds.contains(kind);
                    // The three share the row, each grown from its own label, so none is cut;
                    // labels too long for one row (Portuguese, Ukrainian) wrap to a second.
                    chip(("sb-chip", part as usize), part.label(), on, cx)
                        .flex_auto()
                        .h(px(28.))
                        .px(px(8.))
                        .text_xs()
                        .on_click(cx.listener(move |this, _, _, cx| this.set_kind(kind, cx)))
                },
            ))
        });
        Some(head.child(title).children(field).children(chips).into_any_element())
    }

    fn row(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(row) = self.rows.get(ix).cloned() else { return div().into_any_element() };
        let el = match row {
            Row::Head(part, n) if !self.rail => self.head(part, n, window, cx),
            Row::Item(part, ref item, ref nest) => self.item(part, item, nest, window, cx),
            Row::Folder(ref f) => self.folder(f, window, cx),
            Row::Ghost if self.rail => div()
                .py_1()
                .flex()
                .justify_center()
                .child(
                    gpui_component::skeleton::Skeleton::new()
                        .size_10()
                        .rounded(crate::theme::radius_md()),
                )
                .into_any_element(),
            Row::Ghost => skeleton::row(true).into_any_element(),
            Row::Note(ref s) => div()
                .px_3()
                .py_2()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(s.clone())
                .into_any_element(),
            Row::Rule => div()
                .py_1p5()
                .px_2()
                .child(div().h(px(1.)).bg(cx.theme().sidebar_border))
                .into_any_element(),
            Row::Head(..) => div().into_any_element(),
        };
        let line = self.aimed(&row, cx).map(|after| own::line(&row, after, cx));
        self.reveal(&row, div().relative().w_full().child(el).children(line).into_any_element())
    }

    /// A part's heading: a chevron that turns as it folds, the name, how many; the playlists' has
    /// the sort.
    fn head(
        &mut self,
        part: Part,
        count: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let el: ElementId = ("sb-head", part as usize).into();
        let hover = motion::Hover::new(&el, window, cx);
        let shut = self.shut.contains(&part) && self.query.trim().is_empty();
        let turn = motion::follow(
            motion::key(el.clone(), "turn"),
            shut,
            motion::HOVER,
            motion::hover_curve(),
            true,
            window,
            cx,
        );
        let theme = cx.theme();
        let (muted, fg) = (theme.muted_foreground, theme.sidebar_foreground);
        let c = motion::mix(muted, fg, hover.t);
        let tool = match part {
            Part::Playlists => Some(self.sort_button(cx).into_any_element()),
            Part::Folders => Some(self.new_folder_button(cx).into_any_element()),
            _ => None,
        };
        let row = div()
            .id(el)
            .h(px(32.))
            .mt_1()
            .px_2()
            .flex()
            .items_center()
            .gap_1p5()
            .rounded(crate::theme::radius_md())
            .cursor_pointer()
            .child(
                icon("ArrowDown01Icon")
                    .size(px(14.))
                    .flex_none()
                    .text_color(c)
                    // A quarter turn back as it shuts. Radians: `percentage` refuses a negative turn.
                    .with_transformation(Transformation::rotate(radians(
                        -std::f32::consts::FRAC_PI_2 * turn,
                    ))),
            )
            .child(icon(part.icon()).size(px(14.)).flex_none().text_color(c))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(c)
                    .child(part.label()),
            )
            .when_some(count, |d, n| {
                d.child(
                    div().flex_none().text_xs().text_color(muted.opacity(0.7)).child(n.to_string()),
                )
            })
            .child(div().flex_1())
            .children(tool)
            .on_click(cx.listener(move |this, _, _, cx| this.toggle_part(part, cx)))
            // A card or a folder dragged here leaves its folder.
            .drag_over::<tree::Moved>(move |s, d, _, cx| {
                if tree::takes_out(part, d, cx) {
                    s.bg(cx.theme().primary.opacity(0.18))
                } else {
                    s
                }
            })
            .on_drop(cx.listener(move |this, d: &tree::Moved, _, cx| this.drop_out(part, d, cx)));
        let menu = Self::own_menu(cx.entity().downgrade(), Some((part.key(), part.label())));
        hover.track(row).context_menu(menu).into_any_element()
    }

    /// The Folders heading's New folder.
    fn new_folder_button(&self, cx: &mut Context<Self>) -> impl IntoElement {
        button("sb-new-folder-head")
            .custom(ghost(cx.theme().muted_foreground, cx))
            .icon(Icon::new(Hi("FolderAddIcon")))
            .with_size(px(14. / 0.75))
            .size(px(24.))
            .tooltip(t("folders.new"))
            .on_click(|_, window, cx| {
                cx.stop_propagation();
                folders::open_new(None, None, window, cx)
            })
    }

    /// The playlists' sort: lit while it is not the library's own order.
    fn sort_button(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let colour =
            if self.sort == Sort::Library { theme.muted_foreground } else { theme.primary };
        let (now, me) = (self.sort, cx.entity().downgrade());
        button("sb-sort")
            .custom(ghost(colour, cx))
            .icon(Icon::new(Hi("Sorting01Icon")))
            .with_size(px(14. / 0.75))
            .size(px(24.))
            .tooltip(t("sort.label"))
            .on_click(|_, _, cx| cx.stop_propagation())
            .dropdown_menu_with_anchor(Anchor::TopRight, move |mut m, _, _| {
                for k in Sort::ALL {
                    let me = me.clone();
                    m = m.item(PopupMenuItem::new(k.label()).checked(k == now).on_click(
                        move |_: &ClickEvent, _, cx: &mut App| {
                            let _ = me.update(cx, |this, cx| this.set_sort(k, cx));
                        },
                    ));
                }
                m
            })
    }

    /// A card in the library: its cover (play on hover), name, byline; lit while it is the page
    /// open, its name in the primary while the queue plays from it (#646), a speaker while that
    /// plays, the ⋯ on hover. On the rail, the cover alone with the name in a tooltip.
    fn item(
        &mut self,
        part: Part,
        item: &BrowseItem,
        nest: &tree::Nest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let el: ElementId = ("sb-row", motion::hash((part.key(), &item.id))).into();
        let hover = motion::Hover::new(&el, window, cx);
        let player = self.panels.read(cx).player && self.now.0;
        let here = !player
            && matches!(&self.nav.read(cx).page,
                Page::Playlist(id) | Page::Album(id) | Page::Artist(id) if *id == item.id);
        let from = self.is_from(item);
        let lit = motion::follow(
            motion::key(el.clone(), "from"),
            from,
            motion::HOVER,
            motion::hover_curve(),
            false,
            window,
            cx,
        );
        // Rows of a part just opened fade in; a row a drop landed on takes the song's cover into
        // its art, which then pops and flashes.
        let shown = since(self.opened[part as usize], motion::normal(cx), window, cx);
        let (flight, flash) = match self.landing.as_ref().filter(|l| l.id == item.id) {
            Some(l) => l.progress(window, cx),
            None => (None, 0.),
        };
        if self.starting.as_ref().is_some_and(|(_, at)| at.elapsed() > START_LIMIT) {
            self.starting = None;
        }
        let starting = self.starting.as_ref().filter(|(id, _)| *id == item.id).map(|(_, at)| *at);
        let theme = cx.theme();
        let (fg, muted, primary) =
            (theme.sidebar_foreground, theme.muted_foreground, theme.primary);
        let wash = theme.sidebar_accent.opacity(0.5);
        let radius = crate::theme::radius_md();
        let round = item.kind == "artist";
        let art = if item.id == ON_REPEAT_ID {
            div()
                .size_10()
                .flex_none()
                .rounded(radius)
                .bg(primary.opacity(0.1))
                .flex()
                .items_center()
                .justify_center()
                .child(icon("ListRestartIcon").size(px(20.)).text_color(primary))
                .into_any_element()
        } else {
            let song = SongItem { thumbnail: item.thumbnail.clone(), ..Default::default() };
            cover(&song, 40., if round { px(20.) } else { radius }, 96, cx)
        };
        let pins = self.pins.iter().any(|p| p.id == item.id);
        let pinnable = pins || self.models.library.read(cx).has(item) || part != Part::Recent;
        let (open, menu_item, me) = (item.clone(), item.clone(), cx.entity().downgrade());
        let at = own::spot(&Row::Item(part, item.clone(), nest.clone()));
        let bg = wash.opacity(if here { 1. } else { hover.t });

        let row = if self.rail {
            div()
                .id(el)
                .h(px(48.))
                .w_full()
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .relative()
                        .flex_none()
                        .size(px(46.))
                        .rounded(crate::theme::radius_lg())
                        .bg(bg)
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(art)
                        .when(lit > 0., |d| {
                            d.child(
                                div()
                                    .absolute()
                                    .inset(px(1.))
                                    .rounded(crate::theme::radius_lg())
                                    .border_2()
                                    .border_color(primary.opacity(lit)),
                            )
                        }),
                )
                .tooltip({
                    let title = SharedString::from(item.title.clone());
                    move |window, cx| Tooltip::new(title.clone()).build(window, cx)
                })
        } else {
            let can_play = item.kind != "artist";
            let veil = if starting.is_some() { 1. } else { hover.t };
            let playing = from && self.now.1;
            let play = (can_play && veil > 0.).then(|| {
                let it = item.clone();
                let mark = match starting {
                    Some(at) => {
                        motion::loader(at, 20., gpui::white(), motion::still(cx)).into_any_element()
                    }
                    None => icon(if playing { "PauseIcon" } else { "PlayIcon" })
                        .size(px(20.))
                        .text_color(gpui::white().opacity(veil))
                        .into_any_element(),
                };
                // A wash over artwork, not a theme surface: the same dark veil as a card's.
                div()
                    .id(motion::key(el.clone(), "play"))
                    .absolute()
                    .inset_0()
                    .rounded(radius)
                    .bg(gpui::black().opacity(0.5 * veil))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(mark)
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.play(&it, cx);
                    }))
            });
            let sub = byline(item).map(|sub| {
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .text_xs()
                    .text_color(muted)
                    .when(is_local_playlist(&item.id), |d| {
                        d.child(icon("ComputerIcon").size(px(12.)).flex_none().text_color(muted))
                    })
                    .child(div().truncate().child(sub))
            });
            let more = {
                let (me, it, at) = (me.clone(), menu_item.clone(), at.clone());
                button(motion::key(el.clone(), "more"))
                    .custom(ghost(muted, cx))
                    .icon(Icon::new(Hi("MoreHorizontalIcon")))
                    .with_size(px(16. / 0.75))
                    .size(px(28.))
                    .tooltip(t("a11y.more_options"))
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .dropdown_menu_with_anchor(Anchor::TopRight, move |m, window, cx| {
                        Self::menu(me.clone(), m, &it, pinnable, at.as_ref(), window, cx)
                    })
            };
            // The speaker gives way to the ⋯ as the pointer comes (`group-hover/row:invisible`). The
            // ⋯ is always there, faded: its menu lives in its element and would close with it.
            let end = div()
                .relative()
                .size(px(28.))
                .flex_none()
                .when(playing, |d| {
                    d.child(
                        div()
                            .absolute()
                            .inset_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .opacity(1. - hover.t)
                            .child(icon("VolumeHighIcon").size(px(16.)).text_color(primary)),
                    )
                })
                .child(div().absolute().inset_0().opacity(hover.t).child(more));
            div()
                .id(el)
                .relative()
                .h(px(ROW_H))
                .pl(px(tree::inset(nest.depth)))
                .pr_1()
                .flex()
                .items_center()
                .gap_2p5()
                .rounded(crate::theme::radius_lg())
                .cursor_pointer()
                .bg(bg)
                .children(tree::guides(nest.depth, cx))
                .child(div().relative().size_10().flex_none().child(art).children(play))
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .truncate()
                                .text_size(px(13.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(motion::mix(fg, primary, lit))
                                .child(item.title.clone()),
                        )
                        .children(sub),
                )
                .child(end)
        };
        let row = row
            .opacity(shown)
            .when(flash > 0., |d| {
                d.child(
                    div()
                        .absolute()
                        .inset_0()
                        .rounded(crate::theme::radius_lg())
                        .bg(primary.opacity(0.25 * flash)),
                )
            })
            .when_some(flight, |d, f| {
                let l = self.landing.clone().expect("a flight has its landing");
                let art = (item.id != ON_REPEAT_ID).then(|| item.thumbnail.clone()).flatten();
                d.child(l.draw(f, art, self.rail, tree::inset(nest.depth)))
            })
            .on_click(move |_, _, cx| cards::open_item(&open, cx));
        // What a folder can hold is dragged into one; the rail's covers stay put.
        let movable = !self.rail
            && limusic_core::folders::holds(item.kind)
            && (self.models.library.read(cx).has(item) || part == Part::Folders);
        let row = if movable {
            let moved = tree::Moved {
                what: folders::Moving::Item(item.clone()),
                card: tree::ghost_of(item),
            };
            row.on_drag(moved, |d, grab, _, cx| {
                cx.new(|_| super::queue::Ghost { song: d.card.clone(), grab })
            })
        } else {
            row
        };
        // Only what a song can go in takes the drop, and lights while one is over it.
        let listed = self.targets.contains(&item.id);
        let row = if item.id == LIKED_MUSIC_ID || listed {
            let (target, id) = (item.clone(), item.id.clone());
            let lit_drop = primary.opacity(0.18);
            row.drag_over::<Dragged>(
                move |s, d, _, _| {
                    if takes(&id, listed, d) {
                        s.bg(lit_drop)
                    } else {
                        s
                    }
                },
            )
            .on_drop(cx.listener(move |this, d: &Dragged, window, cx| {
                this.drop_on(&target, d, window.mouse_position(), cx)
            }))
        } else {
            row
        };
        hover
            .track(row)
            .context_menu(move |m, window, cx| {
                Self::menu(me.clone(), m, &menu_item, pinnable, at.as_ref(), window, cx)
            })
            .into_any_element()
    }
}

/// Songs dropped on a sidebar row (D73): the first one's cover flies from where they were let go
/// into the row's art, which then pops a little and the row flashes, as a like pops the heart.
#[derive(Clone)]
struct Landing {
    id: String,
    at: Instant,
    /// Where the pointer let go, the dragged card's cover centred on it (`queue::Ghost`).
    from: Point<Pixels>,
    song: SongItem,
}

/// How far a landing has got.
#[derive(Clone, Copy)]
struct Flight {
    /// The cover's way from the pointer to the art, eased 0..1; 1 once it is in.
    t: f32,
    /// The art's scale as it takes the song.
    pop: f32,
}

impl Landing {
    /// The flight while it runs (`None` once the pop is over too), and the row's flash. Asks for
    /// frames until both are done; under reduced motion the cover does not travel.
    fn progress(&self, window: &mut Window, cx: &App) -> (Option<Flight>, f32) {
        let still = motion::still(cx);
        let way = if still { Duration::ZERO } else { motion::normal(cx) };
        let gone = self.at.elapsed();
        if gone < way {
            let t = since(Some(self.at), way, window, cx);
            return (Some(Flight { t, pop: 1. }), 0.);
        }
        let landed = self.at + way;
        let flash = 1. - since(Some(landed), motion::slow(cx) * 2, window, cx);
        let p = (gone - way).as_secs_f32() / motion::POP.as_secs_f32();
        if still || p >= 1. {
            return (None, flash);
        }
        window.request_animation_frame();
        // The heart's pop (to 140%) cut to a quarter: the art grows to 110% and settles.
        let pop = 1. + (motion::pop(p) - 1.) * 0.25;
        (Some(Flight { t: 1., pop }), flash)
    }

    /// The flight over its row: the song's cover shrinking from the pointer into the art, then the
    /// row's own `art` (its thumbnail) drawn grown over it. Painted, so neither waits on layout.
    fn draw(self, f: Flight, art: Option<String>, rail: bool, left: f32) -> impl IntoElement {
        canvas(
            |_, _, _| {},
            move |b, _, window, cx| {
                let side = 40.;
                // The art: centred in the rail's square; on a row, after its 8 px of padding.
                let centre = if rail {
                    b.center()
                } else {
                    point(b.left() + px(left + side / 2.), b.center().y)
                };
                let square = |c: Point<Pixels>, s: f32| {
                    Bounds::new(c - point(px(s / 2.), px(s / 2.)), size(px(s), px(s)))
                };
                let radius = Corners::all(crate::theme::radius_md());
                if f.pop > 1. {
                    let src = cover_src(&SongItem { thumbnail: art, ..Default::default() }, 96);
                    if let Some(Some(img)) = motion::resolve(&src, window, cx) {
                        let at = square(centre, side * f.pop);
                        let _ = window.paint_image(at, at, radius, img, 0, false);
                    }
                }
                if f.t < 1. {
                    let src = cover_src(&self.song, 96);
                    if let Some(Some(img)) = motion::resolve(&src, window, cx) {
                        let c = self.from + (centre - self.from) * f.t;
                        let s =
                            super::queue::Ghost::COVER + (12. - super::queue::Ghost::COVER) * f.t;
                        let at = square(c, s);
                        let _ = window.paint_image(at, at, radius, img, 0, false);
                    }
                }
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
    }
}

/// Songs `d` can go in the playlist `id`, `listed` among those a song can be added to: Liked Music
/// likes them, which a file on this machine cannot be, and one at a time, a request each; a file goes
/// only in a playlist on this machine.
fn takes(id: &str, listed: bool, d: &Dragged) -> bool {
    if id == LIKED_MUSIC_ID {
        return !d.local() && d.songs().len() == 1;
    }
    listed && (!d.local() || is_local_playlist(id))
}

/// Eased 0..1 over `dur` since `at`, asking for frames until it is done; 1 with no `at`. A fade that
/// starts on an event, for rows whose element state may not exist yet when it happens.
fn since(at: Option<Instant>, dur: Duration, window: &mut Window, cx: &App) -> f32 {
    let Some(at) = at else { return 1. };
    let p = at.elapsed().as_secs_f32() / dur.as_secs_f32().max(1e-3);
    if p >= 1. {
        return 1.;
    }
    window.request_animation_frame();
    motion::enter(cx).sample(p)
}

/// What the queue plays from, unless autoplay has moved on past its end (`playingFrom`).
pub(super) fn playing_from(q: &Queue) -> Option<(Option<String>, Option<String>)> {
    let now = q.items.get(q.current)?;
    if now.autoplay || (q.source_id.is_none() && q.source_name.is_none()) {
        return None;
    }
    Some((q.source_id.clone(), q.source_name.clone()))
}

impl Render for Sidebar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rail = railed(f32::from(window.viewport_size().width));
        if rail != self.rail {
            self.rail = rail;
            self.layout(cx);
        }
        self.tick_tree(window, cx);
        let theme = cx.theme();
        let (bg, border) = (theme.sidebar, theme.sidebar_border);
        // Material You's frame runs on into the titlebar: no rule between them and the page.
        let edge = !crate::theme::extra(cx).material;
        let player = self.panels.read(cx).player && self.now.0;
        let page = self.nav.read(cx).page.clone();
        // Folding swaps the whole layout: it fades in rather than cutting.
        let shown =
            motion::arrive("sb-mode", rail, motion::normal(cx), &motion::enter(cx), window, cx);
        let material = crate::theme::extra(cx).material;
        let mut active_ix = None;
        let mut links: Vec<AnyElement> = Vec::new();
        for l in self.arranged.links() {
            let active = !player && l.page().is_some_and(|p| p == page);
            if let Some(el) = self.nav_item(l, active, window, cx) {
                if active {
                    active_ix = Some(links.len());
                }
                links.push(el);
            }
        }
        let nav_pill = material.then(|| {
            let last = window.use_keyed_state("sidebar-nav-last", cx, |_, _| 0usize);
            if let Some(i) = active_ix {
                if *last.read(cx) != i {
                    last.update(cx, |v, _| *v = i);
                }
            }
            let target_y = *last.read(cx) as f32 * 44. + 4.;
            let y = gpui_base::spring(
                "sidebar-nav-pill",
                target_y,
                gpui_component::material::DEFAULT_SPATIAL,
                window,
                cx,
            );
            let shown = gpui_component::material::spring_effects(
                "sidebar-nav-pill-on",
                active_ix.is_some(),
                window,
                cx,
            );
            div()
                .absolute()
                .top(px(y))
                .left_0()
                .w_full()
                .h(px(40.))
                .rounded(px(20.))
                .bg(cx.theme().secondary)
                .opacity(shown)
        });
        // Each link carries the 4 px over it, so it takes them along as it folds away.
        let nav_items =
            div().relative().mt_1().flex().flex_col().children(nav_pill).children(links);
        let rows =
            list(self.list.clone(), cx.processor(|this, ix, window, cx| this.row(ix, window, cx)))
                .size_full()
                // On a narrow window the player bar's card spans the sidebar's foot (D72).
                .pb(px(super::bar_h()));
        let foot =
            if self.now.0 { super::bar::under_card(0., width(window), window, cx) } else { 0. };
        let root = div().id("sidebar").size_full().bg(bg).border_color(border);
        root.when(edge, |d| d.border_r_1())
            .child(
                div()
                    .size_full()
                    .p_3()
                    // The rail's 46 px cover ring needs more than its 39 px between 12 px sides.
                    .when(rail, |d| d.px_2())
                    .flex()
                    .flex_col()
                    .opacity(motion::lerp(0.25, 1., shown))
                    .child(self.header(window, cx))
                    .child(nav_items)
                    .child(self.import.clone())
                    .children(self.library_head(window, cx))
                    .child(
                        div()
                            .id("sb-rows")
                            .mt_1()
                            .flex_1()
                            .min_h_0()
                            .on_drag_move(cx.listener(
                                |this, ev: &DragMoveEvent<Moved>, window, cx| {
                                    let moved = ev.drag(cx).clone();
                                    this.drag_moved(moved, ev.event.position, window, cx)
                                },
                            ))
                            .on_drop(cx.listener(|this, d: &Moved, window, cx| {
                                this.drop_between(d, window.mouse_position(), cx);
                            }))
                            .child(rows),
                    )
                    // In the padding beside the rows, not over their ends.
                    .child(super::scrollbar::over(&self.list, if rail { -8. } else { -12. }, foot)),
            )
            .context_menu(Self::own_menu(cx.entity().downgrade(), None))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card(kind: &'static str, id: &str, title: &str, subtitle: Option<&str>) -> BrowseItem {
        BrowseItem {
            kind,
            id: id.into(),
            title: title.into(),
            subtitle: subtitle.map(Into::into),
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

    fn item(id: &str, title: &str) -> BrowseItem {
        card("playlist", id, title, None)
    }

    #[test]
    fn the_sorts_keep_the_libraries_own_lists_on_top() {
        let all = [
            item("b", "beta"),
            item(ON_REPEAT_ID, "On Repeat"),
            item("a", "Alpha"),
            item(LIKED_MUSIC_ID, "Liked Music"),
            item("c", "gamma"),
        ];
        let ids = |v: Vec<BrowseItem>| v.into_iter().map(|i| i.id).collect::<Vec<_>>();
        assert_eq!(
            ids(order(&all, Sort::Library, &[], None)),
            ["b", ON_REPEAT_ID, "a", LIKED_MUSIC_ID, "c"]
        );
        assert_eq!(
            ids(order(&all, Sort::Az, &[], None)),
            [LIKED_MUSIC_ID, ON_REPEAT_ID, "a", "b", "c"]
        );
        // Played ones first, newest first; the rest keep the library's order.
        let recent = [item("c", ""), item("x", ""), item("a", "")];
        assert_eq!(
            ids(order(&all, Sort::Recent, &recent, None)),
            [ON_REPEAT_ID, LIKED_MUSIC_ID, "c", "a", "b"]
        );
    }

    #[test]
    fn a_playlist_keeps_its_count_and_drops_its_owner() {
        let with = |kind, s: &str| card(kind, "x", "x", Some(s));
        assert_eq!(
            byline(&with("playlist", "Simo Hypers • 22 tracks")).as_deref(),
            Some("22 tracks")
        );
        assert_eq!(byline(&with("playlist", "Auto playlist")).as_deref(), Some("Auto playlist"));
        assert_eq!(
            byline(&with("album", "Album • Night Tapes • 2021")).as_deref(),
            Some("Album • Night Tapes • 2021")
        );
        assert_eq!(byline(&with("playlist", "")), None);
    }

    #[test]
    fn the_rail_shows_folded_or_under_lg() {
        assert!(!railed(1280.) && railed(1000.));
        assert_eq!(width_in(1280.), WIDE);
        FOLDED.set(true);
        assert_eq!(width_in(1920.), RAIL);
        FOLDED.set(false);
    }
}
