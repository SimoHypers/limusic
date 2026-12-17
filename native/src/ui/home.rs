//! Home (`routes/+page.svelte`, `HomeHero.svelte`, redrawn in D57): the greeting on
//! the playing cover's light, the mood chips, Top picks in tall cards, Home's own rows, and YouTube
//! Music's shelves, more of them loaded as the page nears its end.

use std::cmp::Reverse;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::{Datelike as _, Timelike as _};
use gpui::{
    div, img, list, prelude::*, px, AnyElement, Context, Div, Entity, EventEmitter, FontWeight,
    ListAlignment, ListOffset, ListState, ScrollHandle, SharedString, Window,
};
use gpui_base::Easing;
use gpui_component::button::ButtonVariants as _;
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::skeleton::Skeleton;
use gpui_component::{ActiveTheme as _, Icon, Sizable as _};
use innertube::models::browse::{HomeChip, Section};
use innertube::BrowseItem;
use limusic_core::state::AppState;
use limusic_core::stats::TopArtist;

use super::artists::Known;
use super::nav::{self, fetch, Page};
use super::sky::Sky;
use super::suggest::{self, Host, Typeahead};
use super::tracks::Hi;
use super::widgets::{button, error_state, icon, thumb};
use super::{cards, motion};
use crate::i18n::{t, tf};
use crate::model::{Playback, Queue};
use crate::theme;

enum Status {
    Loading,
    Ready,
    Failed(String),
}

/// A search typed into the header, for the shell to run on the search page.
pub struct Search(pub String);

pub struct HomePage {
    state: Arc<AppState>,
    greeting: String,
    /// The account's picture, signed in only (`HomeHero.svelte`).
    avatar: Option<String>,
    input: Entity<InputState>,
    typeahead: Typeahead,
    chips: Vec<HomeChip>,
    chip_scroll: ScrollHandle,
    /// The chip the feed is for; none is "All".
    selected: Option<String>,
    /// Bumped by every load, so a reply to an earlier one (chip A, B, then A again) is dropped.
    gen: u64,
    sections: Vec<Section>,
    /// Top picks, taken out of `sections` (`take_picks`), and the shelf each came from.
    picks: Vec<BrowseItem>,
    labels: Vec<String>,
    picks_scroll: ScrollHandle,
    /// Jump back in: the albums and playlists plays last started from (`note_recent`), less what
    /// Shortcuts holds (as the web's: a shortcut is already one click away).
    recents: Vec<BrowseItem>,
    /// All of them, for what an empty Shortcuts grid suggests.
    pool: Vec<BrowseItem>,
    /// The playlist the queue plays from, for the shortcut that holds it.
    from: Option<String>,
    recents_scroll: ScrollHandle,
    /// Heavy rotation: the albums this device has played most these 30 days.
    rotation: Vec<BrowseItem>,
    rotation_scroll: ScrollHandle,
    /// Around this hour: the songs this device plays at this time of day.
    hour: Vec<BrowseItem>,
    hour_scroll: ScrollHandle,
    /// Your artists: the artists this device played most this week, or this month when the week
    /// has too few, as the lineup's posters; and whether it is the month (D68).
    lineup: Vec<cards::Poster>,
    lineup_month: bool,
    /// Latest from your artists: the newest release of each artist played most this month, and
    /// each one's photograph and line (D68).
    stories: Vec<BrowseItem>,
    story_of: Vec<cards::Story>,
    stories_scroll: ScrollHandle,
    /// The artists' pages are being read (`load_artists`): a second load in the meantime asks for
    /// none of them again.
    asking: bool,
    continuation: Option<String>,
    status: Status,
    loading_more: bool,
    more_since: Instant,
    more_failed: bool,
    list: ListState,
    /// What shows is the feed saved at the end of the last session (`saved_feed`), while the
    /// fresh one loads behind it.
    stale: bool,
    /// When the feed on screen landed over the skeleton, while its rows arrive (`arriving`).
    landed: Option<Instant>,
    /// Each shelf's sideways scroll, by its place in `sections`.
    shelf_scroll: Vec<ScrollHandle>,
    /// How each shelf in `sections` is drawn (`shapes`).
    shapes: Vec<cards::Shape<'static>>,
    /// What plays: its song's id and its album's, for the card that holds it.
    now: Option<(String, Option<String>)>,
    /// The header's light, drawn by the shell under the page (D58).
    pub(super) sky: Entity<Sky>,
    pub(super) up: Entity<BackToTop>,
}

/// The listener's Shortcuts, under the chips (`shortcuts`), and Top picks.
const SHORTCUTS: usize = 2;
const PICKS: usize = 3;
/// Home's own rows after Top picks (D61, D68): Jump back in, Your artists, Heavy rotation, Latest
/// from your artists, Around this hour.
const JUMP: usize = 4;
const ARTISTS: usize = 5;
const ROTATION: usize = 6;
const LATEST: usize = 7;
const HOUR: usize = 8;
/// Rows before the shelves: the header, the chips, Shortcuts, Top picks and Home's own rows.
const HEAD: usize = 9;
/// A landing feed's rows: how long each takes to fade and rise in, how far it rises, and how long
/// after the row above it it starts.
const ARRIVE: Duration = Duration::from_millis(320);
const RISE: f32 = 12.;
const STAGGER: f32 = 0.045;

impl HomePage {
    pub(super) fn new(
        state: Arc<AppState>,
        playback: Entity<Playback>,
        queue: Entity<Queue>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        // Fixed when the page is made: a greeting that flips mid-session is uncanny.
        let hour = chrono::Local::now().hour();
        let key = match hour {
            0..5 => "home.good_night",
            5..12 => "home.good_morning",
            12..18 => "home.good_afternoon",
            _ => "home.good_evening",
        };
        let account = state.account_snapshot();
        let first =
            account["name"].as_str().and_then(|n| n.split(' ').next()).filter(|n| !n.is_empty());
        let greeting = match first {
            Some(name) => format!("{}, {name}", t(key)),
            None => t(key),
        };
        let avatar = account["thumbnail"]
            .as_str()
            .filter(|u| !u.is_empty() && account["signedIn"].as_bool() != Some(false))
            .map(|u| thumb(u, 128));
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(t("common.search")));
        cx.subscribe_in(&input, window, |this, input, ev: &InputEvent, _, cx| match ev {
            InputEvent::PressEnter { .. } => this.submit(cx),
            InputEvent::Change => {
                let typed = input.read(cx).value().trim().to_owned();
                suggest::typed(this, typed, cx);
                cx.notify();
            }
            // Clicking anywhere else moves the focus away, which is when the panel goes.
            InputEvent::Blur if this.typeahead.open.is_some() => {
                this.typeahead.close();
                cx.notify();
            }
            _ => {}
        })
        .detach();
        let list = ListState::new(HEAD + 1, ListAlignment::Top, px(600.));
        let this = cx.entity().downgrade();
        list.set_scroll_handler(move |ev, _, cx| {
            // Near the end: the next page of shelves, as the web UI's sentinel asks for it.
            if ev.visible_range.end + 2 >= ev.count {
                let _ = this.update(cx, |this, cx| this.load_more(cx));
            }
        });
        let page = cx.entity().downgrade();
        let up = cx.new(|_| BackToTop { list: list.clone(), page, on: false });
        let sky = cx.new(|cx| Sky::new(list.clone(), &playback, cx));
        let ids = |pb: &Playback| pb.now.as_ref().map(|s| (s.video_id.clone(), s.album_id.clone()));
        cx.observe(&playback, move |this, pb, cx| {
            // Playback notifies on every tick: only a new song redraws the cards.
            let now = ids(pb.read(cx));
            if now != this.now {
                this.now = now;
                cx.notify();
            }
        })
        .detach();
        // The bell in the header: its count and its card (`bell`).
        cx.observe(&super::bell::model(cx), |_, _, cx| cx.notify()).detach();
        // Shortcuts: pinned or unpinned from anywhere, dragged, gliding. Jump back in gives up
        // what the grid now holds, and takes back what it let go.
        cx.observe(&super::shortcuts::model(cx), |this, _, cx| {
            this.load_recents();
            this.list.splice(SHORTCUTS..SHORTCUTS + 1, 1);
            cx.notify();
        })
        .detach();
        // A playlist renamed, or the library landing: the tiles and the suggestions follow it.
        cx.observe(&cx.global::<nav::Ui>().library.clone(), |this, _, cx| {
            this.list.splice(SHORTCUTS..SHORTCUTS + 1, 1);
            cx.notify();
        })
        .detach();
        let source = |q: &Queue| super::sidebar::playing_from(q).and_then(|(id, _)| id);
        cx.observe(&queue, move |this, q, cx| {
            let from = source(q.read(cx));
            if from != this.from {
                this.from = from;
                cx.notify();
            }
        })
        .detach();
        let from = source(queue.read(cx));
        let now = ids(playback.read(cx));
        let mut page = HomePage {
            state,
            greeting,
            avatar,
            input,
            typeahead: Typeahead::default(),
            chips: Vec::new(),
            chip_scroll: ScrollHandle::new(),
            selected: None,
            gen: 0,
            sections: Vec::new(),
            picks: Vec::new(),
            labels: Vec::new(),
            picks_scroll: ScrollHandle::new(),
            recents: Vec::new(),
            pool: Vec::new(),
            from,
            recents_scroll: ScrollHandle::new(),
            rotation: Vec::new(),
            rotation_scroll: ScrollHandle::new(),
            hour: Vec::new(),
            hour_scroll: ScrollHandle::new(),
            lineup: Vec::new(),
            lineup_month: false,
            stories: Vec::new(),
            story_of: Vec::new(),
            stories_scroll: ScrollHandle::new(),
            asking: false,
            continuation: None,
            status: Status::Loading,
            loading_more: false,
            more_since: Instant::now(),
            more_failed: false,
            list,
            stale: false,
            landed: None,
            shelf_scroll: Vec::new(),
            shapes: Vec::new(),
            now,
            sky,
            up,
        };
        // Before any feed shows: Top picks pass over what Jump back in holds (D63).
        page.load_recents();
        // The last feed at once, the fresh one behind it: a skeleton on every launch is the
        // opposite of premium (D58).
        match saved_feed(&page.state) {
            Some(home) => {
                page.show(home, None);
                page.stale = true;
                page.fetch(None, true, cx);
            }
            None => page.load(None, cx),
        }
        page
    }

    fn rows(&self) -> usize {
        HEAD + self.sections.len() + 1
    }

    /// The shelves again, under the same chip (F5).
    pub(super) fn reload(&mut self, cx: &mut Context<Self>) {
        self.load(self.selected.clone(), cx);
    }

    /// Home is opened again: Jump back in takes in what was played since. Only then, never while
    /// Home is on screen, where the card just played would move under the pointer.
    pub(super) fn shown(&mut self, cx: &mut Context<Self>) {
        if self.load_recents() {
            cx.notify();
        }
        // The hour has moved on, or Stats cleared the history, since Home last showed.
        if self.selected.is_none() {
            self.load_rotation(cx);
            self.load_hour(cx);
            self.load_artists(cx);
        }
    }

    /// Reads Jump back in, shown from four up; whether it changed.
    fn load_recents(&mut self) -> bool {
        self.pool = recents(&self.state);
        let pins = limusic_core::shortcuts::list(&self.state.db);
        let pinned = |i: &&BrowseItem| pins.iter().any(|p| p.id == i.id);
        let list: Vec<BrowseItem> = self.pool.iter().filter(|i| !pinned(i)).cloned().collect();
        let list = if list.len() >= FEWEST { list } else { Vec::new() };
        if list.iter().map(|i| &i.id).eq(self.recents.iter().map(|i| &i.id)) {
            return false;
        }
        self.recents = list;
        self.recents_scroll = ScrollHandle::new();
        self.list.splice(JUMP..JUMP + 1, 1);
        true
    }

    fn load(&mut self, params: Option<String>, cx: &mut Context<Self>) {
        self.fetch(params, false, cx);
    }

    /// The feed for `params` (a chip; none is "All"). `behind`: the saved feed is on screen and
    /// stays until this one lands; otherwise what was there goes at once, so a chip or Refresh
    /// shows its answer coming, not the old feed with a loader under it.
    fn fetch(&mut self, params: Option<String>, behind: bool, cx: &mut Context<Self>) {
        self.selected = params.clone();
        self.loading_more = false;
        self.more_failed = false;
        self.gen += 1;
        let gen = self.gen;
        if !behind {
            self.stale = false;
            self.status = Status::Loading;
            self.sections.clear();
            self.picks.clear();
            self.continuation = None;
            self.list.reset(self.rows());
            cx.notify();
        }
        if params.is_none() {
            self.load_recents();
            self.load_rotation(cx);
            self.load_hour(cx);
            self.load_artists(cx);
        }
        let st = self.state.clone();
        let key = feed_key(&st);
        fetch(
            cx,
            async move {
                let client = limusic_core::pages::metadata_client(&st)?;
                let mut home =
                    st.it.home(client, params.as_deref()).await.map_err(|e| e.to_string())?;
                if params.is_none() {
                    find_mixes(&st, client, &mut home).await;
                    save_feed(&key, &home);
                }
                Ok(home)
            },
            move |this, got: Result<HomeFeed, String>, cx| {
                // A newer load started while this one ran.
                if this.gen != gen {
                    return;
                }
                match got {
                    Ok(home) if behind => this.refresh_behind(home),
                    Ok(home) => {
                        // It lands over the skeleton (a saved feed swapped in arrives as nothing).
                        this.landed = Some(Instant::now());
                        this.show(home, None);
                    }
                    // The saved feed stays: a failed refresh never replaces what is on screen.
                    Err(e) if behind => {
                        tracing::warn!("home: the feed behind the saved one failed: {e}");
                        this.stale = false;
                    }
                    Err(e) => {
                        this.status = Status::Failed(e);
                        this.list.reset(this.rows());
                    }
                }
                cx.notify();
            },
        );
    }

    /// Puts `home` on the page. With no `under`, the list starts again from the top; `under` is
    /// the row the reader is at, which stays where it is with only the rows below it replaced.
    fn show(&mut self, home: HomeFeed, under: Option<usize>) {
        // The chips come with the plain feed; a chip's own feed repeats or drops them.
        if self.selected.is_none() || self.chips.is_empty() {
            self.chips = home.chips;
        }
        let old = self.rows();
        let mut sections = home.sections;
        (self.picks, self.labels) = take_picks(&mut sections, &self.recents);
        self.shapes = shapes(&sections);
        self.sections = sections;
        self.picks_scroll = ScrollHandle::new();
        self.shelf_scroll.clear();
        self.continuation = home.continuation;
        self.status = Status::Ready;
        match under {
            Some(top) => self.list.splice(top + 1..old, self.rows() - top - 1),
            None => self.list.reset(self.rows()),
        }
    }

    /// The fresh feed has come while the saved one shows. Near the top it takes the saved one's
    /// place without moving what the reader sees; further down, where shelves of other heights
    /// would shift under them, the saved shelves stay for now and the fresh feed's next page
    /// carries on after them.
    fn refresh_behind(&mut self, home: HomeFeed) {
        self.stale = false;
        let top = self.list.logical_scroll_top().item_ix;
        let picks = !take_picks(&mut home.sections.clone(), &self.recents).0.is_empty();
        if swaps_in_place(top, !self.picks.is_empty(), picks) {
            self.show(home, Some(top));
        } else {
            self.continuation = home.continuation;
        }
    }

    /// Heavy rotation, from this device's own plays (the Stats page's counts, no request to
    /// YouTube): the albums played three times or more these 30 days, then those played twice until
    /// the row holds `ROW` (D68), shown from four up. YouTube's shelves differ by account; this row
    /// is the one every listener's history fills (D57).
    fn load_rotation(&mut self, cx: &mut Context<Self>) {
        const ROW: usize = 12;
        let st = self.state.clone();
        let now = chrono::Local::now().timestamp();
        let job = async move {
            limusic_core::stats::top_albums(st.db.listened_songs(now - 30 * 86_400, now), 40)
        };
        fetch(cx, job, |this, top, cx| {
            let (mut albums, twice): (Vec<_>, Vec<_>) =
                top.into_iter().filter(|a| a.plays >= 2).partition(|a| a.plays >= 3);
            albums.extend(twice.into_iter().take(ROW.saturating_sub(albums.len())));
            let albums: Vec<BrowseItem> = albums.into_iter().map(rotation_card).collect();
            let albums = if albums.len() >= 4 { albums } else { Vec::new() };
            if same(&albums, &this.rotation) {
                return;
            }
            this.rotation = albums;
            this.rotation_scroll = ScrollHandle::new();
            // Its row was measured empty.
            this.list.splice(ROTATION..ROTATION + 1, 1);
            cx.notify();
        });
    }

    /// Around this hour, from this device's plays (no request to YouTube either): the songs heard
    /// most from an hour before now to two after, these 60 days, shown from six up (D61).
    fn load_hour(&mut self, cx: &mut Context<Self>) {
        let st = self.state.clone();
        let now = chrono::Local::now();
        let (at, hour) = (now.timestamp(), i64::from(now.hour()));
        let job = async move {
            let rows = st.db.hour_songs(at - 60 * 86_400, at, (hour + 23) % 24, (hour + 2) % 24);
            limusic_core::stats::hour_songs(rows, 20)
        };
        fetch(cx, job, |this, songs, cx| {
            let songs: Vec<BrowseItem> = songs
                .into_iter()
                .map(|s| song_card(limusic_core::pages::shed_queue_context(s.song)))
                .collect();
            let songs = if songs.len() >= 6 { songs } else { Vec::new() };
            if same(&songs, &this.hour) {
                return;
            }
            this.hour = songs;
            this.hour_scroll = ScrollHandle::new();
            // Its row was measured empty.
            this.list.splice(HOUR..HOUR + 1, 1);
            cx.notify();
        });
    }

    /// Your artists and Latest from your artists (D68), from this device's plays and the artists'
    /// pages kept between sessions (`artists`): what is kept shows at once, and the pages missing
    /// or a few days old are read behind it, one after another.
    fn load_artists(&mut self, cx: &mut Context<Self>) {
        let st = self.state.clone();
        let now = chrono::Local::now().timestamp();
        let job = async move {
            let top = |days: i64| {
                let songs = st.db.listened_songs(now - days * 86_400, now);
                limusic_core::stats::top_artists(songs, 30)
            };
            (top(7), top(30), super::artists::load())
        };
        let st = self.state.clone();
        fetch(cx, job, move |this, (week, month, known), cx| {
            this.show_artists(&week, &month, &known, cx);
            // The lineup's eight with two to spare (a page can come back unparsed), and the
            // month's eight for their releases.
            let mut ids: Vec<String> = channels(&week).take(10).collect();
            ids.extend(channels(&month).take(8).filter(|id| !ids.contains(id)).collect::<Vec<_>>());
            let stale = super::artists::stale(&known, &ids, now);
            if stale.is_empty() || this.asking {
                return;
            }
            this.asking = true;
            let job = super::artists::refresh(st, stale, now);
            fetch(cx, job, move |this, known, cx| {
                this.asking = false;
                this.show_artists(&week, &month, &known, cx)
            });
        });
    }

    /// Puts the lineup and the releases of the artists in `week` and `month` on the page, as far as
    /// their pages are kept in `known`. The lineup is the week's from three artists up, else the
    /// month's; the releases the month's, newest first, from two up.
    fn show_artists(
        &mut self,
        week: &[TopArtist],
        month: &[TopArtist],
        known: &HashMap<String, Known>,
        cx: &mut Context<Self>,
    ) {
        let (in_week, in_month) = (found(week, known), found(month, known));
        let (list, is_month) =
            if in_week.len() >= 3 { (&in_week, false) } else { (&in_month, true) };
        let lineup: Vec<cards::Poster> = match list.len() {
            3.. => list.iter().map(|&(a, k)| poster(a, k)).collect(),
            _ => Vec::new(),
        };
        let this_year = chrono::Local::now().year();
        let mut stories: Vec<(i32, BrowseItem, cards::Story)> = Vec::new();
        for (_, k) in &in_month {
            let Some(release) = &k.latest else { continue };
            if stories.iter().any(|(_, i, _)| i.id == release.id) {
                continue;
            }
            let year = super::artists::year(release);
            let kicker = match year {
                Some(y) if y >= this_year => format!("{} · {y}", t("home.new_release")),
                Some(y) => format!("{} · {y}", t("home.latest_release")),
                None => t("home.latest_release"),
            };
            let item = BrowseItem { subtitle: Some(k.name.clone()), ..release.clone() };
            let photo = k.banner.clone().or_else(|| k.avatar.clone());
            stories.push((year.unwrap_or(0), item, cards::Story { photo, kicker }));
        }
        // Newest first; the most played first within a year.
        stories.sort_by_key(|(y, _, _)| Reverse(*y));
        if stories.len() < 2 {
            stories.clear();
        }
        let (items, story_of): (Vec<BrowseItem>, Vec<cards::Story>) =
            stories.into_iter().map(|(_, i, s)| (i, s)).unzip();
        let line = |p: &cards::Poster| {
            (p.item.id.clone(), p.line.clone(), p.item.thumbnail.clone(), p.banner.clone())
        };
        let moved =
            |a: &[cards::Poster], b: &[cards::Poster]| !a.iter().map(line).eq(b.iter().map(line));
        if moved(&lineup, &self.lineup) || is_month != self.lineup_month {
            self.lineup = lineup;
            self.lineup_month = is_month;
            // Its row was measured as it was.
            self.list.splice(ARTISTS..ARTISTS + 1, 1);
            cx.notify();
        }
        if !same(&items, &self.stories) || story_of != self.story_of {
            self.stories = items;
            self.story_of = story_of;
            self.stories_scroll = ScrollHandle::new();
            self.list.splice(LATEST..LATEST + 1, 1);
            cx.notify();
        }
    }

    fn load_more(&mut self, cx: &mut Context<Self>) {
        let Some(token) = self.continuation.clone() else { return };
        if self.loading_more || self.more_failed || !matches!(self.status, Status::Ready) {
            return;
        }
        self.loading_more = true;
        self.more_since = Instant::now();
        let st = self.state.clone();
        let gen = self.gen;
        fetch(
            cx,
            async move {
                let client = limusic_core::pages::metadata_client(&st)?;
                st.it.home_continuation(client, &token).await.map_err(|e| e.to_string())
            },
            move |this, got, cx| {
                if this.gen != gen {
                    return;
                }
                this.loading_more = false;
                match got {
                    Ok(more) => {
                        let at = HEAD + this.sections.len();
                        // An empty page would leave the end in view with nothing to show: the end.
                        this.continuation =
                            if more.sections.is_empty() { None } else { more.continuation };
                        let mut sections = more.sections;
                        // The saved shelves can run past where the fresh feed's next page starts.
                        sections.retain(|s| {
                            s.items.len() >= FEWEST
                                && !this.sections.iter().any(|o| o.title == s.title)
                        });
                        let n = sections.len();
                        this.sections.extend(sections);
                        this.shapes = shapes(&this.sections);
                        this.list.splice(at..at, n);
                    }
                    Err(e) => {
                        tracing::warn!("home: more shelves failed: {e}");
                        this.more_failed = true;
                        super::toast::error(cx, t("toasts.could_not_load_more"));
                    }
                }
                cx.notify();
            },
        );
    }

    /// The header (`HomeHero.svelte`): the avatar and the greeting, the bell, History and the
    /// search box at the right. Refresh is in the titlebar, beside back and forward (D65).
    fn header(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let avatar = self.avatar.clone().map(|url| {
            img(super::covers::net(url))
                .size_12()
                .flex_none()
                .rounded_full()
                .shadow_md()
                .into_any_element()
        });
        div()
            .w_full()
            .flex()
            .items_center()
            .justify_between()
            .gap_6()
            .px_6()
            .pt_10()
            .pb_4()
            .child(
                div().flex().min_w_0().items_center().gap_4().children(avatar).child(
                    div()
                        .min_w_0()
                        .truncate()
                        .font_family(theme::heading())
                        .text_size(px(36.))
                        .line_height(px(40.))
                        .font_weight(FontWeight::BOLD)
                        .child(self.greeting.clone()),
                ),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_2()
                    .child(super::bell::button_with_card(window, cx))
                    .child(
                        button("home-history")
                            .outline()
                            .icon(Icon::new(Hi("HistoryIcon")))
                            .with_size(px(20. / 0.75))
                            .size(px(36.))
                            .tooltip(t("nav.history"))
                            .on_click(|_, _, cx| nav::go(Page::History, cx)),
                    )
                    .child(
                        // The panel is wider than the field and hangs off its right edge: its rows
                        // carry artwork and two lines, which 320px can't hold (`HomeHero.svelte`).
                        suggest::keys(div().id("home-search").relative().w(px(320.)), cx)
                            .children(
                                self.typeahead
                                    .open
                                    .as_ref()
                                    .map(|s| suggest::panel(s, 416., true, cx)),
                            )
                            .child(
                                Input::new(&self.input)
                                    .rounded(theme::radius_4xl())
                                    .prefix(icon("Search01Icon").size_4().text_color(muted)),
                            ),
                    ),
            )
    }

    /// The mood chips, tinted at rest and the primary when on (`chipClass`), or their skeletons
    /// while the first feed loads.
    fn chips(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.chips.is_empty() {
            if !matches!(self.status, Status::Loading) {
                return div().into_any_element();
            }
            return div()
                .flex()
                .gap_2()
                .overflow_hidden()
                .children([40., 64., 80., 56., 96., 64.].map(|w| {
                    Skeleton::new().h_8().w(px(w)).flex_none().rounded(theme::radius_4xl())
                }))
                .into_any_element();
        }
        let chip = |key: SharedString, label: String, on: bool, params: Option<String>| {
            super::widgets::chip(key, label, on, cx).on_click(cx.listener(move |this, _, _, cx| {
                if this.selected != params {
                    this.load(params.clone(), cx);
                }
            }))
        };
        div()
            .id("chips")
            .flex()
            .gap_2()
            .overflow_x_scroll()
            .restrict_scroll_to_axis()
            .track_scroll(&self.chip_scroll)
            .child(chip("chip-all".into(), t("common.all"), self.selected.is_none(), None))
            .children(self.chips.iter().enumerate().map(|(i, c)| {
                let on = self.selected.as_deref() == Some(c.params.as_str());
                // Clicking the chip that is on clears it, as the web's does.
                let params = (!on).then(|| c.params.clone());
                chip(SharedString::from(format!("chip-{i}")), c.title.clone(), on, params)
            }))
            .into_any_element()
    }

    /// The end of the feed: its skeletons, its error, the loader while the next page comes, or
    /// what to do about an empty feed.
    fn tail(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, primary) = (theme.muted_foreground, theme.primary);
        let this = cx.entity().downgrade();
        let reload = move |_: &mut Window, cx: &mut gpui::App| {
            let _ = this.update(cx, |h, cx| h.load(h.selected.clone(), cx));
        };
        match &self.status {
            // Every load starts from an empty page (`load`): Top picks' shape, then shelves.
            Status::Loading => div()
                .px_6()
                .pt_4()
                .child(super::skeleton::picks())
                .child(div().pt_12().child(super::skeleton::shelves(2)))
                .into_any_element(),
            Status::Failed(e) => {
                div().px_6().child(error_state("home-error", e, cx, reload)).into_any_element()
            }
            Status::Ready if self.sections.is_empty() => {
                // A dead end needs a way out: signed in, an empty feed is a bad reply that a retry
                // usually fixes.
                let signed_in = self.state.it.is_logged_in();
                div()
                    .px_6()
                    .py_20()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_3()
                    .child(icon("MusicNote01Icon").size_8().text_color(muted.opacity(0.4)))
                    .child(div().max_w(px(384.)).text_sm().text_center().text_color(muted).child(
                        t(if signed_in { "home.feed_empty" } else { "home.signed_out_hint" }),
                    ))
                    .child(if signed_in {
                        button("home-retry")
                            .outline()
                            .small()
                            .label(t("common.try_again"))
                            .on_click(move |_, window, cx| reload(window, cx))
                    } else {
                        button("home-sign-in")
                            .primary()
                            .small()
                            .label(t("common.sign_in_google"))
                            .on_click(|_, window, cx| super::account::sign_in(false, window, cx))
                    })
                    .into_any_element()
            }
            Status::Ready if self.more_failed => div()
                .p_3()
                .flex()
                .justify_center()
                .child(button("home-more").outline().small().label(t("common.try_again")).on_click(
                    cx.listener(|this, _, _, cx| {
                        this.more_failed = false;
                        this.load_more(cx);
                    }),
                ))
                .into_any_element(),
            Status::Ready if self.loading_more => {
                window.request_animation_frame();
                div()
                    .py_10()
                    .flex()
                    .justify_center()
                    .child(div().size_12().child(motion::loader(
                        self.more_since,
                        48.,
                        primary,
                        motion::still(cx),
                    )))
                    .into_any_element()
            }
            Status::Ready => div().h(px(24.)).into_any_element(),
        }
    }

    fn row(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        // The cards mark what plays (`cards::NOW`), here only: Home has no track rows to do it. Its
        // rows reach the page's right edge (`cards::FILL`, D68).
        cards::NOW.set(self.now.clone());
        cards::FILL.set(true);
        let el = self.row_content(ix, window, cx);
        cards::FILL.set(false);
        cards::NOW.set(None);
        // Shortcuts are this device's, there before the feed: they never arrive with it.
        if ix < 2 || ix == SHORTCUTS || ix >= HEAD + self.sections.len() {
            return el;
        }
        self.arriving(ix, el, window, cx)
    }

    /// Row `ix` as it arrives after a load that showed the skeleton: it fades and rises in, a beat
    /// after the row above it, while the skeleton it replaces fades out where it stands, so the
    /// skeleton hands over to the shelves instead of blinking out first.
    fn arriving(
        &self,
        ix: usize,
        el: AnyElement,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(at) = self.landed else { return el };
        let delay = ix.saturating_sub(2).min(6) as f32 * STAGGER;
        let p = ((at.elapsed().as_secs_f32() - delay) / ARRIVE.as_secs_f32()).clamp(0., 1.);
        if p >= 1. {
            return el;
        }
        window.request_animation_frame();
        let shown = motion::enter(cx).sample(p);
        let rise = if motion::still(cx) { 0. } else { RISE * (1. - shown) };
        // The skeleton drew Top picks and two shelves: each fades out over the row that took it.
        let skeleton = match ix {
            PICKS => Some(super::skeleton::picks().pt_4()),
            ix if ix == HEAD || ix == HEAD + 1 => Some(super::skeleton::shelves(1)),
            _ => None,
        };
        div()
            .relative()
            .child(div().relative().top(px(rise)).opacity(shown).child(el))
            .children(skeleton.map(|sk| {
                div()
                    .absolute()
                    .top_0()
                    .left_6()
                    .right_0()
                    .overflow_hidden()
                    .opacity(1. - shown)
                    .child(sk)
            }))
            .into_any_element()
    }

    fn row_content(
        &mut self,
        ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match ix {
            0 => self.header(window, cx).into_any_element(),
            // Scrolls away with the page (D57): pinned, it was a band of chrome over every shelf.
            1 => div().px_6().py(px(10.)).child(self.chips(cx)).into_any_element(),
            // The listener's own, not the feed's: not on a mood's feed (D61).
            SHORTCUTS if self.selected.is_some() => div().into_any_element(),
            SHORTCUTS => div()
                .pt_4()
                .pb_8()
                .child(super::shortcuts::section(&self.pool, self.from.as_deref(), window, cx))
                .into_any_element(),
            PICKS if self.picks.is_empty() => div().into_any_element(),
            PICKS => div()
                .pt_4()
                .pb_12()
                .child(cards::shelf(
                    "home-picks",
                    &t("home.top_picks"),
                    &self.picks,
                    cards::Shape::Picks(&self.labels),
                    None,
                    &self.picks_scroll.clone(),
                    window,
                    cx,
                ))
                .into_any_element(),
            // Home's own rows are not on a mood's feed: it answers the chip, and these are about
            // you. Jump back in is tiles, as Spotify's recents, after Top picks' tall cards.
            JUMP if self.recents.is_empty() || self.selected.is_some() => div().into_any_element(),
            JUMP => div()
                .pb_12()
                .child(cards::shelf(
                    "home-jump",
                    &t("home.jump_back_in"),
                    &self.recents,
                    cards::Shape::Tiles,
                    None,
                    &self.recents_scroll.clone(),
                    window,
                    cx,
                ))
                .into_any_element(),
            ARTISTS if self.lineup.is_empty() || self.selected.is_some() => {
                div().into_any_element()
            }
            // The heading opens Stats, where the counts come from.
            ARTISTS => {
                let title = t(if self.lineup_month {
                    "home.your_artists_month"
                } else {
                    "home.your_artists_week"
                });
                let stats: cards::More = Rc::new(|_, cx| nav::go(Page::Stats, cx));
                div()
                    .pb_12()
                    .child(cards::lineup(
                        "home-artists",
                        title,
                        &self.lineup,
                        Some(stats),
                        window,
                        cx,
                    ))
                    .into_any_element()
            }
            LATEST if self.stories.is_empty() || self.selected.is_some() => {
                div().into_any_element()
            }
            LATEST => div()
                .pb_12()
                .child(cards::shelf(
                    "home-latest",
                    &t("home.latest_from_artists"),
                    &self.stories,
                    cards::Shape::Feature(&self.story_of),
                    None,
                    &self.stories_scroll.clone(),
                    window,
                    cx,
                ))
                .into_any_element(),
            ROTATION if self.rotation.is_empty() || self.selected.is_some() => {
                div().into_any_element()
            }
            ROTATION => div()
                .pb_12()
                .child(cards::shelf(
                    "home-rotation",
                    &t("home.heavy_rotation"),
                    &self.rotation,
                    cards::Shape::Counts,
                    None,
                    &self.rotation_scroll.clone(),
                    window,
                    cx,
                ))
                .into_any_element(),
            // Larger covers than the rows round it: Heavy rotation's cards above, and whatever
            // song shelf YouTube sends first below.
            HOUR if self.hour.is_empty() || self.selected.is_some() => div().into_any_element(),
            HOUR => div()
                .pb_12()
                .child(cards::shelf(
                    "home-hour",
                    &t("home.around_this_hour"),
                    &self.hour,
                    cards::Shape::Large,
                    None,
                    &self.hour_scroll.clone(),
                    window,
                    cx,
                ))
                .into_any_element(),
            ix if ix < HEAD + self.sections.len() => {
                let scroll = cards::shelf_scroll(&mut self.shelf_scroll, ix - HEAD);
                let s = &self.sections[ix - HEAD];
                // Our name for it, as Edit home's: YouTube calls it "Song mixes". Not on a mood feed.
                // YouTube heads its stations "STATION" over "Listen together", which is also the
                // name of our own feature: one word says it (D63), and each card carries the tag.
                let stations = s.kind == Some("listen_together");
                let title = match s.kind {
                    Some("quick_picks") if self.selected.is_none() => t("home.kinds.quick_picks"),
                    _ if stations => t("home.stations"),
                    _ => s.title.clone(),
                };
                let more =
                    cards::see_more(s.more_browse_id.clone(), s.more_params.clone(), &s.title);
                let seed = cards::Seed {
                    strapline: s.strapline.as_deref().filter(|_| !stations),
                    picture: s.seed.as_deref(),
                    round: s.seed_round,
                };
                // Nothing but space between shelves (#319): any closer than 48px and a heading
                // reads as the caption of the row above it. No side padding: a shelf runs to the
                // page's edge and keeps its own margin.
                div()
                    .pb_12()
                    .when(ix == HEAD && self.picks.is_empty(), |d| d.pt_4())
                    .child(cards::seeded_shelf(
                        &format!("home-{ix}"),
                        &title,
                        Some(&seed),
                        &s.items,
                        self.shapes[ix - HEAD],
                        more,
                        &scroll,
                        window,
                        cx,
                    ))
                    .into_any_element()
            }
            _ => self.tail(window, cx),
        }
    }
}

impl EventEmitter<Search> for HomePage {}

impl Host for HomePage {
    fn typeahead(&mut self) -> &mut Typeahead {
        &mut self.typeahead
    }

    fn take_item(&mut self, item: &BrowseItem, cx: &mut Context<Self>) {
        self.typeahead.close();
        cx.notify();
        cards::open_item(item, cx);
    }

    fn take_query(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |s, cx| s.set_value(text, window, cx));
        self.submit(cx);
    }

    /// The search runs on the search page (the shell's `home_search`).
    fn submit(&mut self, cx: &mut Context<Self>) {
        let query = self.input.read(cx).value().trim().to_owned();
        if !query.is_empty() {
            self.typeahead.close();
            cx.notify();
            cx.emit(Search(query));
        }
    }
}

impl Render for HomePage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Hover copies follow their rows as the list scrolls (D85).
        super::hover::follow_list(&self.list);
        let off = -self.list.scroll_px_offset_for_scrollbar().y;
        // Past the first 400px: the way back up shows (drawn by the shell, above the hovers).
        let far = off > px(400.);
        if self.up.read(cx).on != far {
            let up = self.up.clone();
            cx.defer(move |cx| {
                up.update(cx, |u, cx| {
                    u.on = far;
                    cx.notify();
                })
            });
        }

        // The header's light is under the page, drawn by the shell (`sky`).
        // Room under the last row for the player bar's card, which floats over the page (D72).
        list(self.list.clone(), cx.processor(|this, ix, window, cx| this.row(ix, window, cx)))
            .size_full()
            .pb(px(super::BAR_H))
    }
}

/// Home's way back to the top, a primary circle at the page's bottom right that fades in once the
/// page is 400px down. Its own view, drawn by the shell above the hover layer: in the page, a lit
/// card's copy covered it.
pub struct BackToTop {
    list: ListState,
    page: gpui::WeakEntity<HomePage>,
    on: bool,
}

impl Render for BackToTop {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shown = motion::follow(
            "home-up",
            self.on,
            Duration::from_millis(150),
            Easing::Linear,
            false,
            window,
            cx,
        );
        let (list, page) = (self.list.clone(), self.page.clone());
        // Above the player bar's card when it is up (D72).
        div().absolute().right_6().bottom(px(24. + super::foot(cx))).when(shown > 0., |d| {
            d.occlude().opacity(shown).child(
                button("home-up")
                    .primary()
                    .icon(Icon::new(Hi("ArrowUpBigIcon")))
                    .with_size(px(20. / 0.75))
                    .size(px(44.))
                    .shadow_lg()
                    .tooltip(t("a11y.back_to_top"))
                    .on_click(move |_, _, cx| {
                        // shortcut: jumps; the web scrolls there smoothly. Animate the list's
                        // offset if it reads as abrupt.
                        list.scroll_to(ListOffset::default());
                        let _ = page.update(cx, |_, cx| cx.notify());
                    }),
            )
        })
    }
}

/// Whether a fresh feed can take the saved one's place with the reader at row `top`: only above
/// the shelves, and from Top picks down only when they keep their height (both feeds have some, or
/// neither has).
fn swaps_in_place(top: usize, picks_before: bool, picks_now: bool) -> bool {
    top <= SHORTCUTS || (top < HEAD && picks_before == picks_now)
}

type HomeFeed = innertube::models::browse::HomePage;

/// Where the last plain feed is kept between sessions.
fn saved_path() -> std::path::PathBuf {
    crate::data_dir().join("native-home.json")
}

/// Whose feed one is: the account's and in the app's language. Another account's or language's
/// saved feed is never drawn.
fn feed_key(st: &AppState) -> String {
    let a = st.account_snapshot();
    // The first that is there: two accounts can share a name, never a handle or a channel.
    let who = ["channelId", "handle", "email", "name"]
        .iter()
        .find_map(|k| a[k].as_str().filter(|v| !v.is_empty()))
        .unwrap_or("");
    format!("{who}|{}", crate::i18n::current(st.db.get_setting("locale").as_deref()))
}

/// The feed saved at the end of the last load, when it is this account's and language's. Its next
/// page's token is long dead by now: the fresh feed brings one.
fn saved_feed(st: &AppState) -> Option<HomeFeed> {
    let mut saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(saved_path()).ok()?).ok()?;
    if saved["key"].as_str() != Some(feed_key(st).as_str()) {
        return None;
    }
    let home: HomeFeed = serde_json::from_value(saved["home"].take()).ok()?;
    Some(HomeFeed { continuation: None, ..home })
}

/// Keeps `home` for the next launch, off the main thread (the caller runs on the engine's). Written
/// whole and then moved into place, so a crash mid-write leaves the last good one.
fn save_feed(key: &str, home: &HomeFeed) {
    static WRITES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let saved = serde_json::json!({ "key": key, "home": home });
    // Its own file per write: a launch refresh and a Refresh can overlap.
    let n = WRITES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let (path, tmp) = (saved_path(), saved_path().with_extension(format!("json.{n}.tmp")));
    let written = serde_json::to_vec(&saved)
        .map_err(std::io::Error::other)
        .and_then(|bytes| std::fs::write(&tmp, bytes))
        .and_then(|_| std::fs::rename(&tmp, &path));
    if let Err(e) = written {
        tracing::warn!("home: could not keep the feed: {e}");
    }
}

/// How Home draws each shelf, so a glance tells one from another on any account's feed (D60 to
/// D63). A kind Home knows keeps its own shape. Any other takes one from what it holds (albums wide
/// lead cards, playlists are banners, tiles or large cards, songs cards), the one the page
/// has drawn least so far and never the look of the shelf above: YouTube names each account's
/// shelves its own way, but no two running look alike and no look takes over the page.
fn shapes(sections: &[Section]) -> Vec<cards::Shape<'static>> {
    use cards::Shape::{Banner, Cards, Grid, Large, Lead, Mixes, Ranked, Stations, Tiles};
    let mut above = None;
    let mut used: Vec<cards::Shape<'static>> = Vec::new();
    sections
        .iter()
        .map(|s| {
            let mode = cards::mode(&s.items);
            // Plain cards look like what they hold: 16:9 videos and posters are no square covers.
            let look = |shape| (shape, mode.filter(|_| shape == Cards));
            let shape = match s.kind {
                Some("quick_picks") if mode == Some("song") => Grid,
                Some("trending") => Ranked,
                Some("new_releases" | "fresh_finds") => Lead,
                Some("listen_again") => Large,
                Some("listen_together") => Stations,
                Some("mixed_for_you") => Mixes,
                _ => {
                    let options: &[cards::Shape<'static>] = match mode {
                        Some("album") => &[Lead, Cards],
                        Some("playlist") => &[Banner, Large, Tiles],
                        Some("song") => &[Cards, Large],
                        _ => &[Cards],
                    };
                    let count = |o: &cards::Shape| used.iter().filter(|&u| u == o).count();
                    let fresh = options.iter().filter(|&&o| Some(look(o)) != above);
                    *fresh.min_by_key(|&o| count(o)).unwrap_or(&options[0])
                }
            };
            above = Some(look(shape));
            used.push(shape);
            shape
        })
        .collect()
}

/// The first eight of `top` whose page is kept and parsed, with it.
fn found<'a>(
    top: &'a [TopArtist],
    known: &'a HashMap<String, Known>,
) -> Vec<(&'a TopArtist, &'a Known)> {
    top.iter()
        .filter_map(|a| {
            let k = known.get(a.id.as_deref().filter(|id| id.starts_with("UC"))?)?;
            (!k.name.is_empty()).then_some((a, k))
        })
        .take(8)
        .collect()
}

/// The channels among `top`, most played first.
fn channels(top: &[TopArtist]) -> impl Iterator<Item = String> + '_ {
    top.iter().filter_map(|a| a.id.clone()).filter(|id| id.starts_with("UC"))
}

/// An artist in the lineup: their page's name and pictures, and this window's play count and time.
fn poster(a: &TopArtist, k: &Known) -> cards::Poster {
    let plays = tf("library.play_count", &[("count", &a.plays.to_string())]);
    cards::Poster {
        item: BrowseItem {
            kind: "artist",
            id: a.id.clone().unwrap_or_default(),
            title: k.name.clone(),
            subtitle: None,
            thumbnail: k.avatar.clone(),
            duration: None,
            album_id: None,
            artist_runs: Vec::new(),
            play_count: Some(a.plays.to_string()),
            is_video: false,
            is_upload: false,
            explicit: false,
            avatar: None,
        },
        banner: k.banner.clone(),
        line: format!("{plays} · {}", super::stats::listened(a.secs)),
    }
}

/// Whether two of Home's own rows hold the same items in the same order.
fn same(a: &[BrowseItem], b: &[BrowseItem]) -> bool {
    a.iter().map(|i| &i.id).eq(b.iter().map(|i| &i.id))
}

/// A Heavy rotation card: the album, its artist, and how often it was played, which the card sets
/// as big type (`Shape::Counts`).
fn rotation_card(a: limusic_core::stats::TopAlbum) -> BrowseItem {
    BrowseItem {
        kind: "album",
        id: a.id,
        title: a.title,
        subtitle: Some(a.artist).filter(|s| !s.is_empty()),
        thumbnail: a.thumbnail,
        duration: None,
        album_id: None,
        artist_runs: Vec::new(),
        play_count: Some(a.plays.to_string()),
        is_video: false,
        is_upload: false,
        explicit: false,
        avatar: None,
    }
}

/// The fewest cards a YouTube shelf shows with: a row of one to three reads as a scrap, and the
/// maintainer chose to drop them (D61). Top picks and Home's own rows have their own floors.
const FEWEST: usize = 4;

/// YouTube can send the account's mixes pages below the first (one account's first page held three
/// shelves, its mixes two pages on). Up to two more pages come before the feed draws, so the mixes
/// lead the shelves instead of waiting far down (D61, D63). Scrolling would load the same pages.
async fn find_mixes(st: &AppState, client: &innertube::YouTubeClient, home: &mut HomeFeed) {
    for _ in 0..2 {
        if home.sections.iter().any(|s| s.kind == Some("mixed_for_you")) {
            return;
        }
        let Some(token) = home.continuation.take() else { return };
        match st.it.home_continuation(client, &token).await {
            Ok(more) => {
                home.continuation = if more.sections.is_empty() { None } else { more.continuation };
                home.sections.extend(more.sections);
            }
            Err(e) => {
                // The page stays for scrolling to ask for again.
                tracing::warn!("home: the page after the first failed: {e}");
                home.continuation = Some(token);
                return;
            }
        }
    }
}

/// Notes that a play started from `item`, an album or a playlist, for Jump back in (D61). The list
/// itself lives in `limusic_core::recents`, where deleting a playlist drops its card.
pub(super) fn note_recent(st: &AppState, item: &BrowseItem) {
    limusic_core::recents::note(&st.db, item);
}

/// Jump back in: what plays last started from, newest first. The sidebar's Recently played too.
pub(super) fn recents(st: &AppState) -> Vec<BrowseItem> {
    limusic_core::recents::list(&st.db)
}

/// A song from this device's history as a card.
pub(super) fn song_card(s: innertube::SongItem) -> BrowseItem {
    BrowseItem {
        kind: "song",
        id: s.video_id,
        title: s.title,
        subtitle: Some(s.artists).filter(|a| !a.is_empty()),
        thumbnail: s.thumbnail,
        duration: s.duration,
        album_id: s.album_id,
        artist_runs: s.artist_runs,
        play_count: None,
        is_video: false,
        is_upload: s.is_upload,
        explicit: s.explicit,
        avatar: None,
    }
}

/// Top picks out of a feed's first pages (D63, D68): dealt one at a time from each shelf of albums
/// or playlists in the feed's order, round after round, up to ten, each under the title of the
/// shelf it came from and taken out of it so nothing shows twice. A shelf gives up to `EACH` and
/// keeps `FEWEST`. What Jump back in already shows (`skip`) is passed over. Never the mixes: they
/// lead the shelves in a row of their own. Fewer than two shelves that give, and there are no Top
/// picks: a row of one shelf's is that shelf. YouTube sends each account its own home, so no
/// particular shelf is counted on (D57). Every shelf under `FEWEST` goes (D61).
fn take_picks(sections: &mut Vec<Section>, skip: &[BrowseItem]) -> (Vec<BrowseItem>, Vec<String>) {
    const EACH: usize = 3;
    const MOST: usize = 10;
    // The mixes lead the shelves: they were Top picks once, and the maintainer wanted them apart.
    if let Some(i) = sections.iter().position(|s| s.kind == Some("mixed_for_you")) {
        let mixes = sections.remove(i);
        sections.insert(0, mixes);
    }
    let gives = |s: &Section| {
        s.kind != Some("mixed_for_you")
            && s.items.len() > FEWEST
            && matches!(cards::mode(&s.items), Some("album" | "playlist"))
    };
    // What each shelf can give, by place, past what Jump back in shows; counted before taking.
    let offers: Vec<(usize, Vec<usize>)> = sections
        .iter()
        .enumerate()
        .filter(|(_, s)| gives(s))
        .map(|(at, s)| {
            let fresh = |(_, i): &(usize, &BrowseItem)| !skip.iter().any(|r| r.id == i.id);
            let room = EACH.min(s.items.len() - FEWEST);
            (at, s.items.iter().enumerate().filter(fresh).map(|(i, _)| i).take(room).collect())
        })
        .filter(|(_, items): &(usize, Vec<usize>)| !items.is_empty())
        .collect();
    // Dealt: each shelf's first, then each one's second, and so on.
    let mut dealt: Vec<(usize, usize)> = Vec::new();
    if offers.len() >= 2 {
        for round in 0..EACH {
            dealt.extend(offers.iter().filter_map(|(at, items)| Some((*at, *items.get(round)?))));
        }
        dealt.truncate(MOST);
    }
    let mut took: Vec<Option<(BrowseItem, String)>> = vec![None; dealt.len()];
    for (at, _) in &offers {
        let s = &mut sections[*at];
        let mut mine: Vec<(usize, usize)> =
            dealt.iter().enumerate().filter(|(_, d)| d.0 == *at).map(|(k, d)| (k, d.1)).collect();
        // From the back, so the places in front stay where they were.
        mine.sort_by_key(|&(_, i)| Reverse(i));
        for (k, i) in mine {
            took[k] = Some((s.items.remove(i), s.title.clone()));
        }
    }
    sections.retain(|s| s.items.len() >= FEWEST);
    took.into_iter().flatten().unzip()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shelf(title: &str, kind: Option<&'static str>, items: &[&'static str]) -> Section {
        let item = |k: &'static str| BrowseItem {
            kind: k,
            id: "x".into(),
            title: format!("{title} {k}"),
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
        };
        Section {
            title: title.into(),
            kind,
            items: items.iter().map(|&k| item(k)).collect(),
            more_browse_id: None,
            more_params: None,
            strapline: None,
            seed: None,
            seed_round: false,
        }
    }

    #[test]
    fn top_picks_are_dealt_from_each_shelf_of_cards_and_the_mixes_lead_the_shelves() {
        let mut again = shelf("Listen again", Some("listen_again"), &["playlist"; 8]);
        again.items[0].id = "played".into();
        let jump = vec![again.items[0].clone()];
        let mut feed = vec![
            shelf("Quick picks", Some("quick_picks"), &["song"; 8]),
            again,
            shelf("New releases", Some("new_releases"), &["album"; 6]),
            shelf("Thin", None, &["album"; 3]),
            shelf("Mixed for you", Some("mixed_for_you"), &["playlist"; 5]),
            shelf("Albums", None, &["album"; 7]),
        ];
        let (picks, labels) = take_picks(&mut feed, &jump);
        let (again, new, albums) = ("Listen again", "New releases", "Albums");
        assert_eq!(labels, [again, new, albums, again, new, albums, again, albums]);
        // What Jump back in shows stays in its shelf.
        assert!(picks.iter().all(|p| p.id != "played"));
        let left: Vec<_> = feed.iter().map(|s| (s.title.as_str(), s.items.len())).collect();
        assert_eq!(
            left,
            [
                ("Mixed for you", 5),
                ("Quick picks", 8),
                ("Listen again", 5),
                ("New releases", 4),
                ("Albums", 4)
            ]
        );
    }

    #[test]
    fn one_shelf_to_pick_from_gives_no_top_picks() {
        let mut feed = vec![
            shelf("Songs", None, &["song"; 8]),
            shelf("Calm albums", None, &["album"; 8]),
            shelf("Short", None, &["playlist"; 4]),
        ];
        assert!(take_picks(&mut feed, &[]).0.is_empty());
        assert_eq!(feed.iter().map(|s| s.items.len()).collect::<Vec<_>>(), [8, 8, 4]);
        // A shelf whose every item Jump back in shows gives nothing, and is not counted.
        let mut played = shelf("Played", None, &["album"; 6]);
        for (n, i) in played.items.iter_mut().enumerate() {
            i.id = format!("p{n}");
        }
        let jump = played.items.clone();
        let mut feed = vec![played.clone(), shelf("Albums", None, &["album"; 6])];
        assert!(take_picks(&mut feed, &jump).0.is_empty());
        let mut feed =
            vec![played, shelf("A", None, &["album"; 6]), shelf("B", None, &["album"; 6])];
        assert_eq!(take_picks(&mut feed, &jump).0.len(), 4);
    }

    #[test]
    fn a_shelf_takes_its_shape_from_what_it_holds_and_never_repeats_the_one_above() {
        use cards::Shape::*;
        let feed = [
            shelf("Quick picks", Some("quick_picks"), &["song"; 20]),
            shelf("Forgotten favorites", Some("forgotten"), &["song"; 8]),
            shelf("Daily discover", None, &["song"; 8]),
            shelf("More songs", None, &["song"; 8]),
            shelf("Albums", None, &["album"; 6]),
            shelf("From your library", Some("from_library"), &["playlist"; 6]),
            shelf("From the community", Some("community"), &["playlist"; 6]),
            shelf("Other playlists", None, &["playlist"; 6]),
            shelf("Artists", None, &["artist"; 6]),
            shelf("More artists", None, &["artist"; 6]),
        ];
        let named = [
            shelf("Mixed for you", Some("mixed_for_you"), &["playlist"; 6]),
            shelf("Listen together", Some("listen_together"), &["song"; 5]),
        ];
        assert_eq!(shapes(&named), [Mixes, Stations]);
        assert_eq!(
            shapes(&feed),
            [Grid, Cards, Large, Cards, Lead, Banner, Tiles, Banner, Cards, Cards]
        );
    }

    #[test]
    fn a_fresh_feed_replaces_the_saved_one_only_where_nothing_moves() {
        assert!(swaps_in_place(0, true, false));
        assert!(swaps_in_place(1, false, true));
        assert!(swaps_in_place(SHORTCUTS, true, false));
        assert!(swaps_in_place(PICKS, true, true));
        assert!(!swaps_in_place(PICKS, true, false));
        assert!(swaps_in_place(JUMP, false, false));
        assert!(!swaps_in_place(HEAD, true, true));
    }
}
