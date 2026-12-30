//! The queue (`QueueList.svelte`), shown in the queue side panel, the now-playing view's Queue tab
//! and theater's column: where it plays from, with its cover, and what is left and until when; a
//! row of shuffle, repeat and autoplay, save to a playlist and clear; Back to; then the rows, the
//! playing one on a card, autoplay's under a divider. Upcoming rows drag to a new place; a pill leads back
//! to the playing row once it scrolls away. Opened, and handed another list of songs, it starts on
//! its playing row. In select mode the rows tick instead of playing, and the row of buttons acts on
//! the ticked ones. A change to the queue glides the rows to their new places (`Shift`).
// shortcut: rows taken out go at once, the rest closing over them. Add the web's `leave` if that
// reads as abrupt.

use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeSet, HashMap, VecDeque};
use std::hash::{Hash, Hasher};
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use gpui::{
    div, point, prelude::*, px, uniform_list, Anchor, AnyElement, App, Context, Div, DragMoveEvent,
    ElementId, Entity, FontWeight, Global, Hsla, MouseButton, Pixels, ScrollStrategy,
    UniformListScrollHandle, Window,
};
use gpui_component::button::ButtonVariants as _;
use gpui_component::scroll::Scrollbar;
use gpui_component::{ActiveTheme as _, Disableable as _, Icon, Sizable as _};
use innertube::SongItem;
use limusic_core::state::AppState;

use super::hover::Look;
use super::select::{self, Selection};
use super::tracks::{self, From, Hi, RowOpts};
use super::widgets::*;
use super::{engine, motion, nav, Panels};
use crate::i18n::{t, tf};
use crate::model::{Playback, Queue};
use crate::theme;
use gpui_component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenuItem};

/// Every row is this tall (`p-2` around a 40px cover), the divider too, so the list can window.
const ROW: f32 = 56.;
/// The list's `pt_1`: where row 0 starts in the scrolled content.
const ROW0: f32 = 4.;
/// How close to the list's top or bottom edge a dragged row pulls it along, and how far a move
/// scrolls it (`dragScroll`).
const EDGE: f32 = 40.;
const PULL: f32 = 12.;

/// What a list row is: a queue row by its index in the queue, the heading of the block that starts
/// at a queue row, autoplay's heading, or the line saying the queue ends.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Row {
    Song(usize),
    From(usize),
    Autoplay,
    Ends,
}

/// Where a queue row came from, for the headings between blocks ("Continue playing"): an
/// album or playlist added with Play next or Add to queue (by its name), songs added one at a
/// time, or the list the queue was started with.
#[derive(PartialEq)]
enum Block<'a> {
    Own,
    Added(Option<&'a str>),
}

fn block(song: &SongItem) -> Block<'_> {
    if song.queued || song.queued_end {
        Block::Added(song.queued_from.as_deref())
    } else {
        Block::Own
    }
}

/// The playlist a queue row can leave and its own id there (`set_video_id`, so a song listed twice
/// loses the right copy): the queue plays from that playlist, it is yours, and the row came with it.
fn own_row(
    row: &SongItem,
    source: Option<&str>,
    yours: impl FnOnce(&str) -> bool,
) -> Option<(String, String)> {
    let added = row.queued || row.queued_end || row.autoplay || row.suggested;
    let playlist = source.filter(|id| !added && yours(id))?;
    Some((playlist.to_owned(), row.set_video_id.clone()?))
}

/// [`own_row`] of `song` at `ix` in the queue, or playing now without one.
pub fn playlist_row(song: &SongItem, ix: Option<usize>, cx: &App) -> Option<(String, String)> {
    let q = cx.global::<nav::Ui>().queue.read(cx);
    let row = q.items.get(ix.unwrap_or(q.current)).filter(|r| r.video_id == song.video_id)?;
    own_row(row, q.source_id.as_deref(), |id| super::rating::saved_to(&song.video_id, id, cx))
}

/// Take a song out of the playlist the queue plays from, the page showing it and the queue. The
/// queue's row waits for the write: a song that stayed in the playlist stays in the queue.
pub fn remove_from_playlist(video: String, (playlist, row): (String, String), cx: &mut App) {
    let (v, r) = (video.clone(), row.clone());
    let gone = move |cx: &mut App| {
        let q = cx.global::<nav::Ui>().queue.read(cx);
        let Some(at) = q.items.iter().position(|s| s.set_video_id.as_ref() == Some(&r)) else {
            return;
        };
        let playing = at == q.current;
        nav::run(cx, move |st| {
            Box::pin(async move {
                // The playing row can't leave the queue, so on to the next one first.
                if playing {
                    st.next_in_queue().await;
                }
                st.remove_many_from_queue(vec![(at, v)]).await
            })
        });
    };
    let shell = cx.global::<nav::Ui>().shell.as_ref().and_then(|s| s.upgrade());
    let page = shell.and_then(|s| s.read(cx).detail.clone());
    let gone = match page {
        Some(page) => page.update(cx, |p, cx| p.remove_listed(&playlist, &row, gone, cx)),
        None => Some(gone),
    };
    if let Some(gone) = gone {
        let done = move |ok: bool, cx: &mut App| {
            if ok {
                gone(cx)
            }
        };
        super::detail::remove_song(playlist, video, row, done, cx);
    }
}

/// The list's rows, and where each queue row sits in them: the queue in order, a heading where
/// the upcoming rows change block (none in front of the playing block's own rows, and none while
/// shuffled, when the blocks are mixed into one list), autoplay's
/// heading before its first track and nothing after it, the end line last when `ends`.
fn layout(
    items: &[SongItem],
    current: usize,
    autoplay_from: Option<usize>,
    ends: bool,
    shuffled: bool,
) -> (Vec<Row>, Vec<usize>) {
    let mut rows = Vec::with_capacity(items.len() + 4);
    let mut at = Vec::with_capacity(items.len());
    for (i, song) in items.iter().enumerate() {
        if Some(i) == autoplay_from {
            rows.push(Row::Autoplay);
        } else if !shuffled
            && i > current
            && autoplay_from.is_none_or(|a| i < a)
            && block(song) != block(&items[i - 1])
        {
            rows.push(Row::From(i));
        }
        at.push(rows.len());
        rows.push(Row::Song(i));
    }
    if ends {
        rows.push(Row::Ends);
    }
    (rows, at)
}

/// The queue index a row dropped `y` px into the list's content goes in front of, kept to the
/// upcoming rows: the playing track and what came before it stay put (the engine clamps the same).
fn drop_slot(y: f32, rows: &[Row], current: usize, len: usize) -> usize {
    let at = (y / ROW).max(0.);
    let (ix, lower) = (at as usize, at.fract() >= 0.5);
    let slot = match rows.get(ix) {
        Some(Row::Song(i)) => Some(i + lower as usize),
        // A heading: in front of the first track under it.
        Some(Row::From(_) | Row::Autoplay) => rows[ix..].iter().find_map(|r| match r {
            Row::Song(i) => Some(*i),
            _ => None,
        }),
        _ => None,
    }
    .unwrap_or(len);
    slot.clamp(current + 1, len)
}

/// A queue row being dragged, by its index.
#[derive(Clone, Copy)]
struct Dragged(usize);

/// What follows the pointer while a row is dragged: its cover and title on a card, the cover under
/// the pointer. Track rows dragged to a sidebar playlist show it too.
pub(super) struct Ghost {
    pub(super) song: SongItem,
    /// Where the pointer took the row, from the row's corner. GPUI draws this view at the row's
    /// corner kept that far from the pointer, so the card is placed back by it.
    pub(super) grab: gpui::Point<Pixels>,
}

impl Ghost {
    /// The cover's side, and where its centre sits in the card: under the pointer.
    pub(super) const COVER: f32 = 28.;
    pub(super) const MIDDLE: f32 = 1. + 6. + Self::COVER / 2.; // border, padding, half the cover
}

/// The card itself: the cover and the title of what is dragged.
pub(super) fn ghost_card(song: &SongItem, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .max_w(px(260.))
        .flex()
        .items_center()
        .gap_2()
        .p_1p5()
        .pr_3()
        .rounded(crate::theme::radius_lg())
        .border_1()
        .border_color(theme.border)
        // Solid over the rows it passes, as the Now playing pill.
        .bg(Hsla { a: 1., ..theme.popover })
        .shadow_lg()
        .child(cover(song, Ghost::COVER, crate::theme::radius_md(), 96, cx))
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.popover_foreground)
                .child(song.title.clone()),
        )
}

impl Render for Ghost {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let at = self.grab - point(px(Self::MIDDLE), px(Self::MIDDLE));
        div().child(ghost_card(&self.song, cx).absolute().left(at.x).top(at.y))
    }
}

/// "48 min", "1 hr 5 min": how long the rest of the queue plays (`formatLeft`); empty under a
/// minute.
pub(super) fn format_left(secs: f64) -> String {
    let mins = (secs / 60.).round() as u64;
    let (h, m) = (mins / 60, mins % 60);
    let unit = |key, n: u64| (n > 0).then(|| tf(key, &[("count", &n.to_string())]));
    [unit("player.left_hours", h), unit("player.left_minutes", m)]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" ")
}

/// When what is left has played, in seconds since the epoch: the rest of the playing track and
/// `left`'s seconds, at the playing speed. None while paused, when the time would slide, and when
/// nothing is left.
fn ends_at(left: (usize, f64), pb: &Playback) -> Option<f64> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0., |d| d.as_secs_f64());
    let rest = ((pb.duration - pb.position).max(0.) + left.1) / pb.speed.max(0.1);
    (pb.playing && left.0 > 0).then_some(now + rest)
}

/// A new end time replaces the shown one only when it moved by more than half a minute: a tick on
/// either side of a minute's edge would otherwise redraw the list four times a second.
fn moved(shown: Option<f64>, new: Option<f64>) -> bool {
    match (shown, new) {
        (Some(a), Some(b)) => (a - b).abs() > 30.,
        (a, b) => a.is_some() != b.is_some(),
    }
}

/// The setting that keeps [`SourceArt`] between runs.
const ART_KEY: &str = "native_queue_art";

/// The cover each recent queue was started with, by the name "Playing from" shows, newest first.
/// The engine keeps only the name; the page that started the queue had the picture.
#[derive(Default)]
struct SourceArt(Vec<(String, String)>);

impl Global for SourceArt {}

/// A page starts a queue named `name`: the header shows `art` while it plays, after a restart too.
/// A page with no picture forgets an older one of the same name.
pub(super) fn remember_art(name: &str, art: Option<String>, cx: &mut App) {
    let json = {
        let list = &mut cx.default_global::<SourceArt>().0;
        list.retain(|(n, _)| n != name);
        if let Some(art) = art.filter(|a| !a.is_empty()) {
            list.insert(0, (name.to_owned(), art));
        }
        // A few, for Back to; an older queue shows its first song's art.
        list.truncate(8);
        serde_json::to_string(list).unwrap_or_default()
    };
    nav::state(cx).db.set_setting(ART_KEY, &json);
}

/// The picture for the source named `name`: the one its page had, else the first song of its
/// block (an added album's cover), else the queue's first song's (an album's cover, a radio's
/// seed).
fn source_art(name: &str, q: &Queue, cx: &App) -> SongItem {
    let saved = cx.try_global::<SourceArt>().and_then(|a| a.0.iter().find(|(n, _)| n == name));
    let first = q.items.iter().find(|s| s.queued_from.as_deref() == Some(name));
    let thumbnail = saved
        .map(|(_, art)| art.clone())
        .or_else(|| first.or(q.items.first()).and_then(|s| s.thumbnail.clone()));
    SongItem { thumbnail, ..Default::default() }
}

/// A block's heading ("Continue playing", "From Feel Good"): a hairline, the title over what
/// it plays from, its picture at the end. A list row, as tall as the others.
fn heading(title: String, sub: Option<String>, pic: AnyElement, cx: &App) -> AnyElement {
    let theme = cx.theme();
    div()
        .w_full()
        .h(px(ROW))
        .px_2()
        .pt_2()
        .child(
            div()
                .size_full()
                .border_t_1()
                .border_color(theme.border)
                .flex()
                .items_center()
                .gap_3()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .truncate()
                                .child(title),
                        )
                        .children(sub.map(|s| {
                            div().text_xs().text_color(theme.muted_foreground).truncate().child(s)
                        })),
                )
                .child(pic),
        )
        .into_any_element()
}

/// An icon on a 32px tile, where a heading has no picture.
fn badge(name: &'static str, cx: &App) -> AnyElement {
    let theme = cx.theme();
    div()
        .size(px(32.))
        .flex_none()
        .rounded(crate::theme::radius_md())
        .bg(theme.muted)
        .flex()
        .items_center()
        .justify_center()
        .child(icon(name).size(px(16.)).text_color(theme.muted_foreground))
        .into_any_element()
}

/// What "Playing from" names: the block of the playing row when it came from an added album or
/// playlist, else what the queue was started from. The name its picture is kept under, then the
/// one to show.
fn playing_from(q: &Queue) -> Option<(String, String)> {
    match q.items.get(q.current).and_then(|s| s.queued_from.clone()) {
        Some(name) => Some((name.clone(), name)),
        None => q.source_name.clone().zip(q.source_label()),
    }
}

/// The rows a queue event brought, as one number: a reorder changes it, a pointer move does not.
fn list_id(items: &[SongItem]) -> u64 {
    let mut h = DefaultHasher::new();
    items.len().hash(&mut h);
    for song in items {
        song.video_id.hash(&mut h);
    }
    h.finish()
}

/// A queue event that replaced the list of songs with another one, playing a song the panel was
/// not on: it opens on that row instead of following the pointer (`QueueList.svelte` :220-241).
/// A reorder, an append or a click inside the same queue keeps the list where it was.
fn another_list(list: u64, playing: Option<&str>, was: (u64, Option<&str>)) -> bool {
    list != was.0 && playing != was.1
}

/// What each list row shows, as a number to compare: its song and who put it there (a playlist's
/// song and its Play next copy are two), or the block it heads.
fn row_ids(rows: &[Row], items: &[SongItem]) -> Vec<u64> {
    let song = |s: &SongItem| {
        motion::hash((&s.video_id, &s.set_video_id, s.queued, s.queued_end, &s.queued_from))
    };
    let id = |row: &Row| match row {
        Row::Song(i) => song(&items[*i]),
        Row::From(i) => match block(&items[*i]) {
            Block::Own => motion::hash("own"),
            Block::Added(name) => motion::hash(("added", name)),
        },
        Row::Autoplay => motion::hash("autoplay"),
        Row::Ends => motion::hash("ends"),
    };
    rows.iter().map(id).collect()
}

/// The most rows a change left in the same order, as (old, new) places: the others went past them,
/// or came in.
fn in_order(to: &[Option<usize>]) -> Vec<(usize, usize)> {
    let moves: Vec<_> =
        to.iter().enumerate().filter_map(|(old, new)| Some((old, (*new)?))).collect();
    // The longest rising run: for each length, the move the lowest run of it ends on.
    let mut ends: Vec<usize> = Vec::new();
    let mut before = vec![None; moves.len()];
    for (m, &(_, new)) in moves.iter().enumerate() {
        let len = ends.partition_point(|&e| moves[e].1 < new);
        before[m] = len.checked_sub(1).map(|l| ends[l]);
        match ends.get_mut(len) {
            Some(end) => *end = m,
            None => ends.push(m),
        }
    }
    let run = std::iter::successors(ends.last().copied(), |&m| before[m]);
    run.map(|m| moves[m]).collect()
}

/// The rows on their way to where a change of the queue put them (the web's `animate:flip`): how
/// far, in px, each set off from its place, and since when. None for one that came in or went past
/// the others: it fades in where it now is, so no two rows cross.
struct Shift {
    from: Vec<Option<f32>>,
    start: Instant,
}

/// What select mode's buttons go by.
#[derive(Clone, Copy, Default, PartialEq)]
struct Tally {
    rows: usize,
    count: usize,
    /// Of the ticked rows, how many can go (never the playing one), and how many can move.
    removable: usize,
    next: usize,
    /// The queue is this desktop's to change.
    edits: bool,
}

/// Where each `old` row sits in `new`, None once it left: the rows no change reached from either
/// end keep their song, and the ones between are found by it, a second copy as a second copy.
fn places(old: &[u64], new: &[u64]) -> Vec<Option<usize>> {
    let head = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    let ends = old[head..].iter().rev().zip(new[head..].iter().rev());
    let tail = ends.take_while(|(a, b)| a == b).count();
    let mut between: HashMap<u64, VecDeque<usize>> = HashMap::new();
    for i in head..new.len() - tail {
        between.entry(new[i]).or_default().push_back(i);
    }
    let place = |(i, id): (usize, &u64)| match i {
        _ if i < head => Some(i),
        _ if i >= old.len() - tail => Some(new.len() - (old.len() - i)),
        _ => between.get_mut(id)?.pop_front(),
    };
    old.iter().enumerate().map(place).collect()
}

pub struct QueueList {
    state: Arc<AppState>,
    queue: Entity<Queue>,
    playback: Entity<Playback>,
    /// `Queue::left` as of the last queue event, so a playback tick never walks the rows.
    left: (usize, f64),
    /// When what is left has played (`ends_at`), as the header shows it.
    ends: Option<f64>,
    /// What holds this list: the queue tab, the side panel or theater's column. Each of them
    /// leaves and comes back, and every return opens on the playing row (`onMount`).
    panels: Entity<Panels>,
    scroll: UniformListScrollHandle,
    /// The playing row, as last drawn, so a track change can keep it where the eye is.
    current: usize,
    /// The rows the list last saw, and the song they play: another list of songs opens on its
    /// playing row, where a reorder of these does not.
    list: u64,
    playing: Option<String>,
    /// The panel had this list on screen at the last look. Cleared when it goes away, so the next
    /// draw puts the list back on the playing row.
    open: bool,
    /// The rows being dragged, and the queue index they would land in front of.
    held: BTreeSet<usize>,
    drop_at: Option<usize>,
    /// Select mode: a click ticks a row instead of playing it.
    selecting: bool,
    /// How far it is in (0..1): the numbers give way to boxes, one row of buttons to the other.
    boxes: f32,
    /// The ticked rows, by queue index. A change to the queue moves the ticks with their songs.
    picked: Selection,
    /// Remove waits for its second click. Kept past select mode, so the question fades as it was.
    confirm: bool,
    /// What select mode's buttons said last, for while they fade out.
    tally: Tally,
    /// [`row_ids`] as of the last queue event.
    ids: Vec<u64>,
    shift: Option<Shift>,
    /// The pill's glide back to the playing row, run a frame at a time from `render`.
    glide: Option<Glide>,
    /// The list's rows as of the last queue event (`layout`), and where each queue row sits in
    /// them: a scroll frame reads these, never walks the queue.
    rows: Vec<Row>,
    at: Vec<usize>,
}

/// The rows `layout` gives the queue as it is.
fn layout_of(q: &Queue, left: usize) -> (Vec<Row>, Vec<usize>) {
    let autoplay_from = q.autoplay_from();
    let ends = left == 0 && autoplay_from.is_none() && !q.autoplay && q.repeat == "off";
    layout(&q.items, q.current, autoplay_from, ends, q.shuffle)
}

/// A scroll from `from` to `to` (list offsets), started at `start`. `last` is the offset the
/// previous frame set: a wheel or a drag of the scrollbar that moves the list off it ends the glide.
#[derive(Clone, Copy)]
struct Glide {
    from: Pixels,
    to: Pixels,
    last: Pixels,
    start: Instant,
}

/// Where a glide to `target` starts: where the list is, or a screen short of the target when the
/// list is further away than two screens, so the glide never draws every row in between
/// (`toPlaying`).
pub(super) fn glide_from(now: Pixels, target: Pixels, view: Pixels) -> Pixels {
    let gap = now - target;
    if gap.abs() > view * 2. {
        target + if gap > px(0.) { view } else { -view }
    } else {
        now
    }
}

/// The way back to the playing row once it has scrolled off (D47): solid over the rows, its arrow
/// pointing where the row is. The queue draws it, and an album's or playlist's page.
pub(super) fn now_pill(
    id: &'static str,
    above: bool,
    go: impl Fn(&mut App) + 'static,
) -> impl IntoElement {
    motion::hovered(id, move |h, _, cx| {
        let theme = cx.theme();
        // Solid, whatever the theme: rows scroll under it. The hover wash is see-through,
        // so it is mixed over the fill, never put in its place.
        let fill = Hsla { a: 1., ..theme.popover };
        let fg = theme.popover_foreground;
        let pill = div()
            .id(id)
            // A click stays with the pill, and never also plays the row under it.
            .occlude()
            .cursor_pointer()
            .flex()
            .items_center()
            .gap_1p5()
            .px_3()
            .py_1p5()
            .rounded(theme::radius_4xl())
            .border_1()
            .border_color(theme.border)
            .bg(fill.blend(theme.accent.opacity(h.t)))
            .shadow_lg()
            .text_xs()
            .font_weight(FontWeight::MEDIUM)
            .text_color(fg)
            .child(
                icon(if above { "ArrowUp01Icon" } else { "ArrowDown01Icon" })
                    .size(px(14.))
                    .text_color(fg),
            )
            .child(t("player.now_playing"))
            .on_click(move |_, _, cx| go(cx));
        h.track(pill).into_any_element()
    })
}

impl QueueList {
    pub(super) fn new(
        state: Arc<AppState>,
        queue: Entity<Queue>,
        panels: Entity<Panels>,
        cx: &mut Context<Self>,
    ) -> Self {
        let playback = cx.global::<nav::Ui>().playback.clone();
        cx.observe(&queue, |this, q, cx| {
            let q = q.read(cx);
            this.left = q.left();
            this.ends = ends_at(this.left, this.playback.read(cx));
            // Where the playing row was, before a heading coming or going moves it.
            let was = this.row_of(this.current);
            let top = this.scroll.0.borrow().base_handle.offset().y;
            let (rows, at) = layout_of(q, this.left.0);
            let ids = row_ids(&rows, &q.items);
            let to = (ids != this.ids).then(|| places(&this.ids, &ids));
            (this.rows, this.ids) = (rows, ids);
            let at = std::mem::replace(&mut this.at, at);
            let list = list_id(&q.items);
            let playing = q.items.get(q.current).map(|song| song.video_id.clone());
            let another =
                another_list(list, playing.as_deref(), (this.list, this.playing.as_deref()));
            if another {
                this.current = q.current;
                this.place(this.row_of(q.current));
            } else if q.current != this.current {
                this.follow(was, this.row_of(q.current));
                this.current = q.current;
            }
            if let Some(to) = to {
                // For an edit to the queue: a song ending moves the list under the playing row.
                let edit = !another && this.playing == playing;
                match edit && this.open && !motion::still(cx) {
                    true => this.glide_rows(&to, top, cx),
                    false => this.shift = None,
                }
                this.follow_ticks(&to, &at, another);
            }
            (this.list, this.playing) = (list, playing);
            cx.notify();
        })
        .detach();
        // The ticked songs went to a playlist, from the picker or a row's menu: done with them.
        cx.observe_global::<super::picker::Sent>(|this, cx| {
            let sent = cx.global::<super::picker::Sent>().0;
            if this.selecting && sent == super::picker::sent_id(&this.ticked_songs(cx)) {
                this.set_selecting(false, cx);
            }
        })
        .detach();
        // A room's host takes the queue's controls from its guests, or hands them over.
        cx.observe(&super::together::model(cx), |_, _, cx| cx.notify()).detach();
        // Only the end time follows playback, and only when it moved: never a redraw per tick.
        let follow = |this: &mut Self, cx: &mut Context<Self>| {
            let ends = ends_at(this.left, this.playback.read(cx));
            if moved(this.ends, ends) {
                this.ends = ends;
                cx.notify();
            }
        };
        cx.observe(&playback, move |this, _, cx| follow(this, cx)).detach();
        crate::model::on_tick(&playback, cx, follow).detach();
        // The panel left: the next time this list draws, it opens on the playing row again.
        cx.observe(&panels, |this, panels, cx| {
            if !panels.read(cx).queue_open() {
                this.open = false;
                this.set_selecting(false, cx);
            }
        })
        .detach();
        let (current, list, playing, left, rows, at, ids) = {
            let q = queue.read(cx);
            let playing = q.items.get(q.current).map(|s| s.video_id.clone());
            let left = q.left();
            let (rows, at) = layout_of(q, left.0);
            let ids = row_ids(&rows, &q.items);
            (q.current, list_id(&q.items), playing, left, rows, at, ids)
        };
        let ends = ends_at(left, playback.read(cx));
        let saved = state.db.get_setting(ART_KEY).and_then(|s| serde_json::from_str(&s).ok());
        cx.set_global(SourceArt(saved.unwrap_or_default()));
        QueueList {
            state,
            queue,
            playback,
            left,
            ends,
            panels,
            scroll: UniformListScrollHandle::new(),
            current,
            list,
            playing,
            open: false,
            held: BTreeSet::new(),
            drop_at: None,
            selecting: false,
            boxes: 0.,
            picked: Selection::default(),
            confirm: false,
            tally: Tally::default(),
            ids,
            shift: None,
            glide: None,
            rows,
            at,
        }
    }

    /// Into or out of select mode, nothing ticked either way.
    fn set_selecting(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.selecting == on {
            return;
        }
        if on {
            self.confirm = false;
        } else {
            self.tally = self.count_up(cx);
        }
        self.selecting = on;
        self.picked.clear();
        cx.notify();
    }

    fn count_up(&self, cx: &App) -> Tally {
        let q = self.queue.read(cx);
        let count = self.picked.keys.len();
        Tally {
            rows: q.items.len(),
            count,
            removable: count - self.picked.keys.contains(&q.current) as usize,
            next: self.ticked_next(cx).len(),
            edits: super::together::model(cx).read(cx).edits_queue(),
        }
    }

    /// The queue changed under the ticks: each stays on its song, or goes with it. `to`: where the
    /// list's rows went, `at`: where each queue row sat among them. `another` queue with none of
    /// the ticked songs in it ends select mode.
    fn follow_ticks(&mut self, to: &[Option<usize>], at: &[usize], another: bool) {
        let rows = &self.rows;
        // Left select mode or not: what still fades goes with its song too.
        self.picked.remap(|k| match rows[to[*at.get(k)?]?] {
            Row::Song(i) => Some(i),
            _ => None,
        });
        if self.selecting {
            self.confirm = false;
            self.selecting = !(another && self.picked.keys.is_empty());
        }
    }

    /// The rows set off for where a change put them, `to` for each old row, from where they are
    /// drawn now; `top` is the scroll before it. The scroll stops where the new list ends, so a
    /// shorter one does not jump under them.
    fn glide_rows(&mut self, to: &[Option<usize>], top: Pixels, cx: &App) {
        let handle = &self.scroll.0.borrow().base_handle;
        let (offset, view) = (handle.offset(), handle.bounds().size.height);
        if view <= px(0.) {
            return;
        }
        let end = px(ROW0 + (self.rows.len() + 1) as f32 * ROW) - view;
        let y = offset.y.max(-end.max(px(0.)));
        handle.set_offset(point(offset.x, y));
        let (scrolled, view) = (f32::from(top - y), f32::from(view));
        let mut from = vec![None; self.rows.len()];
        for (old, new) in in_order(to) {
            let gone = (old as f32 - new as f32) * ROW + scrolled + self.adrift(old, cx).0;
            // From no further than the list's edge.
            from[new] = Some(gone.clamp(-view, view));
        }
        self.shift = Some(Shift { from, start: Instant::now() });
    }

    /// How far list row `at` is from its place in px, and how far it has faded in.
    fn adrift(&self, at: usize, cx: &App) -> (f32, f32) {
        let Some(shift) = &self.shift else { return (0., 1.) };
        let p = shift.start.elapsed().as_secs_f32() / motion::normal(cx).as_secs_f32();
        let t = motion::enter(cx).sample(p.min(1.));
        match shift.from.get(at) {
            Some(Some(from)) => ((from * (1. - t)).round(), 1.),
            // Once the others have made room.
            Some(None) => (0., ((t - 0.6) / 0.4).max(0.)),
            None => (0., 1.),
        }
    }

    /// A click on a row: it plays, or ticks in select mode (`range`: from the last one ticked).
    fn click_row(&mut self, ix: usize, range: bool, cx: &mut Context<Self>) {
        if !self.selecting {
            return engine(&self.state, move |st| {
                Box::pin(async move { st.play_index_at(ix, None).await })
            });
        }
        let all: Vec<usize> = (0..self.queue.read(cx).items.len()).collect();
        self.picked.toggle(ix, &all, range);
        self.confirm = false;
        cx.notify();
    }

    /// The ticked rows with their songs, in the queue's order.
    fn ticked<'a>(&'a self, cx: &'a App) -> impl Iterator<Item = (usize, &'a SongItem)> {
        let items = &self.queue.read(cx).items;
        self.picked.keys.iter().filter_map(|&i| Some((i, items.get(i)?)))
    }

    fn ticked_songs(&self, cx: &App) -> Vec<SongItem> {
        self.ticked(cx).map(|(_, song)| song.clone()).collect()
    }

    /// The ticked rows still to play, the ones that can move.
    fn ticked_next(&self, cx: &App) -> Vec<usize> {
        let current = self.queue.read(cx).current;
        self.picked.keys.iter().copied().filter(|&i| i > current).collect()
    }

    /// Play next: the ticked songs still to play go right behind the playing one, moved, where a
    /// page's Play next would add a second copy.
    fn play_ticked_next(&mut self, cx: &mut Context<Self>) {
        let (rows, first) = (self.ticked_next(cx), self.queue.read(cx).current + 1);
        super::toast::success(cx, nav::queued_toast(rows.len(), true));
        engine(&self.state, move |st| {
            Box::pin(async move { st.move_many_in_queue(rows, first).await })
        });
        self.set_selecting(false, cx);
    }

    /// The second click on Remove: every ticked row goes at once. The playing one stays.
    fn remove_ticked(&mut self, cx: &mut Context<Self>) {
        let rows = self.ticked(cx).map(|(i, song)| (i, song.video_id.clone())).collect();
        engine(&self.state, move |st| {
            Box::pin(async move { st.remove_many_from_queue(rows).await })
        });
        self.set_selecting(false, cx);
    }

    /// The rows a drag of row `ix` takes: every ticked one still to play when it is ticked.
    fn lifted(&self, ix: usize, cx: &App) -> BTreeSet<usize> {
        match self.picked.keys.contains(&ix) {
            true => self.ticked_next(cx).into_iter().collect(),
            false => BTreeSet::from([ix]),
        }
    }

    /// Where queue row `i` sits in the list; past the end, the end.
    fn row_of(&self, i: usize) -> usize {
        self.at.get(i).copied().unwrap_or(self.rows.len())
    }

    /// The list on its playing row, at the top, with what plays next under it (`toPlaying`). A
    /// strict scroll, so a row already on screen still comes back up to the top.
    fn place(&mut self, playing: usize) {
        self.glide = None;
        self.scroll.scroll_to_item_strict(playing, ScrollStrategy::Top);
    }

    /// The playing row keeps its place on screen when the track changes: the list scrolls by the
    /// rows the pointer moved. Only while that row was in view, so someone reading the far end of
    /// a long playlist is not dragged back every three minutes (`followPlaying`).
    /// `from` and `to` are list rows: where the playing row was drawn, and where it is now.
    fn follow(&self, from: usize, to: usize) {
        let handle = &self.scroll.0.borrow().base_handle;
        let (offset, view) = (handle.offset(), handle.bounds().size.height);
        let top = px(from as f32 * ROW);
        let shown = top + px(ROW) > -offset.y && top < -offset.y + view;
        if !shown || view <= px(0.) {
            return;
        }
        let moved = px((to as f32 - from as f32) * ROW);
        let y = (offset.y - moved).clamp(-handle.max_offset().y, px(0.));
        handle.set_offset(point(offset.x, y));
    }

    fn row(&self, row: Row, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, primary) = (theme.muted_foreground, theme.primary);
        let ix = match row {
            Row::Song(i) => i,
            // Said once, where the list stops, rather than leaving it to look unfinished.
            Row::Ends => {
                return div()
                    .w_full()
                    .h(px(ROW))
                    .px_2()
                    .pt_3()
                    .text_xs()
                    .text_color(muted)
                    .child(t("player.queue_ends"))
                    .into_any_element();
            }
            Row::Autoplay => {
                let pic = badge("InfinityIcon", cx);
                return heading(t("player.autoplay"), Some(t("player.autoplay_more")), pic, cx);
            }
            Row::From(i) => {
                let q = self.queue.read(cx);
                let from = |n: &str| tf("player.from_source", &[("name", n)]);
                let (title, sub, name) = match block(&q.items[i]) {
                    Block::Added(Some(n)) => (t("player.up_next"), Some(from(n)), Some(n)),
                    // In a room each row says who added it.
                    Block::Added(None) => {
                        let room = super::together::model(cx).read(cx).in_room();
                        let by = if room { "player.added_by_room" } else { "player.added_by_you" };
                        (t("player.up_next"), Some(t(by)), None)
                    }
                    Block::Own => {
                        let n = q.source_name.as_deref();
                        (t("player.continue_playing"), q.source_label().as_deref().map(from), n)
                    }
                };
                let pic = match name {
                    Some(n) => cover(&source_art(n, q, cx), 32., crate::theme::radius_md(), 96, cx),
                    None => badge("Queue01Icon", cx),
                };
                return heading(title, sub, pic, cx);
            }
        };
        let q = self.queue.read(cx);
        let (len, song) = (q.items.len(), q.items[ix].clone());
        let current = ix == q.current;
        let ticked = self.picked.keys.contains(&ix);
        let near = |at: Option<usize>| match self.rows.get(at?) {
            Some(Row::Song(j)) => Some(*j),
            _ => None,
        };
        let (above, below) = (near(self.at[ix].checked_sub(1)), near(Some(self.at[ix] + 1)));
        let pick = (self.boxes > 0.).then(|| self.picked.tick(ix, above, below, self.boxes));
        let (list, held) = (cx.entity().downgrade(), song.clone());
        // A ticked row's menu saves every ticked song, not just its own.
        let many = (ticked && self.picked.keys.len() > 1).then(|| {
            let list = list.clone();
            let songs = move |cx: &App| {
                list.upgrade().map(|l| l.read(cx).ticked_songs(cx)).unwrap_or_default()
            };
            Rc::new(songs) as tracks::Many
        });
        // The playing row can't be taken out, and only upcoming rows move.
        let from = match (current, many) {
            (true, Some(many)) => From::Picked(many, None),
            (true, None) => From::Playing,
            (false, many) => From::Queue(ix, many),
        };
        let movable = ix > q.current;
        let opts = RowOpts {
            index: Some(ix),
            active: current,
            queue: true,
            select: pick,
            ..Default::default()
        };
        let id = ElementId::from(("queue", ix));
        // The playing row sits on a card of its own, under the hover wash like any row.
        let card = current.then(|| cx.theme().muted.opacity(0.6));
        // A TrackRow like any other, faded in place: this list is a small view of its own, so a
        // hover frame redraws only it and the shell (D24).
        let face = motion::hovered(id.clone(), move |h, _, cx| {
            let look = Look { t: h.t, ..Look::REST };
            let clicked = list.clone();
            let row = tracks::row_face(&id, &song, opts, look, true, card, cx)
                .on_click(move |ev, _, cx| {
                    let range = ev.modifiers().shift;
                    clicked.update(cx, |this, cx| this.click_row(ix, range, cx)).ok();
                })
                .when(movable, |r| {
                    r.on_drag(Dragged(ix), move |d, grab, _, cx| {
                        let from = d.0;
                        let lifted = list.update(cx, |this, cx| {
                            this.held = this.lifted(from, cx);
                            cx.notify();
                            this.held.len()
                        });
                        let mut song = held.clone();
                        if let Ok(n @ 2..) = lifted {
                            song.title = tf("selection.count", &[("count", &n.to_string())]);
                        }
                        cx.new(|_| Ghost { song, grab })
                    })
                });
            h.track(row)
                .context_menu(move |m, window, cx| {
                    tracks::track_menu(m, &song, from.clone(), window, cx)
                })
                .into_any_element()
        });
        // Where the drop lands: a bar across the edge of the row it goes in front of. The last
        // row also draws one below itself: nothing else can show a drop at the end.
        let bar = match self.drop_at {
            Some(at) if at == ix => Some(div().top_0()),
            Some(at) if at == len && ix + 1 == len => Some(div().bottom_0()),
            _ => None,
        };
        div()
            .relative()
            .w_full()
            .when(self.held.contains(&ix), |d| d.opacity(0.4))
            .child(face)
            .children(
                bar.map(|b| b.absolute().left_2().right_2().h_0p5().rounded_full().bg(primary)),
            )
            .into_any_element()
    }

    /// A dragged row moves over the list: mark where it would land, and pull the list along at
    /// its edges.
    // shortcut: the edge pulls once per pointer move, not on a timer; a row held still at the edge
    // stops scrolling. A timer loop if long queues need it.
    fn drag_move(&mut self, ev: &DragMoveEvent<Dragged>, cx: &mut Context<Self>) {
        let (pos, b) = (ev.event.position, ev.bounds);
        let at = if b.contains(&pos) {
            let handle = &self.scroll.0.borrow().base_handle;
            let mut offset = handle.offset();
            if pos.y < b.top() + px(EDGE) {
                offset.y = (offset.y + px(PULL)).min(px(0.));
            } else if pos.y > b.bottom() - px(EDGE) {
                offset.y = (offset.y - px(PULL)).max(-handle.max_offset().y);
            }
            if offset != handle.offset() {
                handle.set_offset(offset);
                cx.notify();
            }
            let q = self.queue.read(cx);
            let y = f32::from(pos.y - b.top() - offset.y) - ROW0;
            // A drop on the end line lands at the end all the same.
            let len = q.items.len();
            Some(drop_slot(y, &self.rows, q.current, len))
        } else {
            None
        };
        if at != self.drop_at {
            self.drop_at = at;
            cx.notify();
        }
    }

    /// The rows let go over the list: they move where the bar was.
    fn drop(&mut self, cx: &mut Context<Self>) {
        if let Some(slot) = self.drop_at {
            let rows = self.held.iter().copied().collect();
            engine(&self.state, move |st| {
                Box::pin(async move { st.move_many_in_queue(rows, slot).await })
            });
        }
        self.end_drag(cx);
    }

    /// The pill: glide to the playing row at the top, with what plays next under it. Reduced
    /// motion jumps there.
    fn to_playing(&mut self, cx: &mut Context<Self>) {
        let q = self.queue.read(cx);
        let top = px(self.row_of(q.current) as f32 * ROW);
        let handle = &self.scroll.0.borrow().base_handle;
        let to = (-top).clamp(-handle.max_offset().y, px(0.));
        let now = handle.offset().y;
        if motion::still(cx) {
            handle.set_offset(point(handle.offset().x, to));
        } else {
            let from = glide_from(now, to, handle.bounds().size.height);
            self.glide = Some(Glide { from, to, last: now, start: Instant::now() });
        }
        cx.notify();
    }

    /// One frame of the glide: sets the offset before the list lays out, so this frame draws it.
    fn step_glide(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(mut g) = self.glide else { return };
        let handle = &self.scroll.0.borrow().base_handle;
        let at = handle.offset();
        if at.y != g.last {
            // The wheel took over.
            self.glide = None;
            return;
        }
        let p = g.start.elapsed().as_secs_f32() / motion::slow(cx).as_secs_f32();
        let y =
            if p >= 1. { g.to } else { g.from + (g.to - g.from) * motion::moving(cx).sample(p) };
        handle.set_offset(point(at.x, y));
        g.last = y;
        self.glide = (p < 1.).then_some(g);
        if p < 1. {
            window.request_animation_frame();
        }
    }

    fn end_drag(&mut self, cx: &mut Context<Self>) {
        if self.drop_at.take().is_some() | !std::mem::take(&mut self.held).is_empty() {
            cx.notify();
        }
    }

    /// Back to the queue a song click or a clear replaced, while the engine keeps it.
    fn back(&self, cx: &App) -> Option<gpui_component::button::Button> {
        let muted = cx.theme().muted_foreground;
        let q = self.queue.read(cx);
        q.prev_track.clone().map(|title| {
            super::widgets::button("queue-back")
                .custom(ghost(muted, cx))
                .xsmall()
                .h_7()
                .px_2()
                .rounded(crate::theme::radius_md())
                .min_w_0()
                .flex_shrink(1.)
                .icon(Icon::new(Hi("ArrowTurnBackwardIcon")))
                .label(tf("player.back_to", &[("title", &title)]))
                .on_click(|_, _, cx| {
                    nav::run(cx, |st| {
                        Box::pin(async move {
                            st.restore_prev_context().await;
                        })
                    })
                })
        })
    }

    /// The header: the source's cover, where it plays from and what is left until when; the
    /// queue's buttons, or select mode's in their place; Back to while there is a queue to go back
    /// to.
    fn header(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let q = self.queue.read(cx);
        let (count, secs) = self.left;
        let repeating = q.repeat == "all" || q.repeat == "one";
        // A queue on repeat never ends.
        let until = self
            .ends
            .filter(|_| !repeating)
            .and_then(|at| chrono::DateTime::from_timestamp(at as i64, 0))
            .map(|at| {
                let time =
                    super::theater::time_of_day(&self.state, at.with_timezone(&chrono::Local));
                tf("player.left_until", &[("time", &time)])
            });
        // "12 songs left · 48 min · until 5:00 PM": what plays before the queue ends or autoplay
        // takes over.
        let left = match count {
            0 => None,
            1 => Some(t("player.songs_left_one")),
            n => Some(tf("player.songs_left", &[("count", &n.to_string())])),
        }
        .map(|songs| {
            [Some(songs), Some(format_left(secs)).filter(|s| !s.is_empty()), until]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(" · ")
        });
        // The playing row's block: an album added with Play next names itself while it plays.
        let from = playing_from(q);
        let art = from.as_ref().map(|(name, _)| {
            cover(&source_art(name, q, cx), 48., crate::theme::radius_md(), 96, cx)
        });
        let top = div()
            .flex_none()
            .px_4()
            .pt_3()
            .pb_1()
            .flex()
            .items_center()
            .gap_3()
            .children(art)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .when_some(from, |d, (_, name)| {
                        d.child(div().text_xs().text_color(muted).child(t("player.playing_from")))
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .truncate()
                                    .child(name),
                            )
                    })
                    .when_some(left, |d, left| {
                        d.child(div().text_xs().text_color(muted).truncate().child(left))
                    }),
            );

        // One row of buttons fades out for the other to fade in, in the same place.
        let tools = if self.boxes > 0.5 { self.select_tools(window, cx) } else { self.tools(cx) };
        let shown = (2. * self.boxes - 1.).abs();
        let back = self.back(cx);
        div()
            .flex_none()
            .flex()
            .flex_col()
            .child(top)
            .child(tools.flex_none().px_2().pb_1().flex().items_center().gap_0p5().opacity(shown))
            .children(back.map(|b| div().flex_none().flex().px_2().pb_1().child(b)))
    }

    /// Select mode's buttons, where [`Self::tools`] were: the box that ticks every row, over the
    /// rows' own, what is ticked, what to do with it, and the way out. In the header and not in a
    /// bar over the list, as a page's (`select::bar`): this column is too narrow for that one, and
    /// a bar would cover the rows and the pill.
    fn select_tools(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let n = if self.selecting { self.count_up(cx) } else { self.tally };
        let all = n.count == n.rows;
        let (dur, ease) = (motion::normal(cx), motion::enter(cx));
        let some = n.count > 0;
        let acts = motion::follow("queue-acts", some, dur, ease.clone(), true, window, cx);
        let armed =
            motion::follow("queue-armed", self.confirm, dur, ease.clone(), true, window, cx);
        let said = motion::arrive("queue-count", some, dur, &ease, window, cx);
        let ink = motion::follow(
            "queue-all",
            all,
            motion::HOVER,
            motion::hover_curve(),
            false,
            window,
            cx,
        );
        let theme = cx.theme();
        let (fg, muted) = (theme.foreground, theme.muted_foreground);
        let act = |id: &'static str,
                   name: &'static str,
                   label: &str,
                   off: bool,
                   f: fn(&mut Self, &mut Window, &mut Context<Self>)| {
            let list = cx.entity().downgrade();
            icon_button(id, name, 16., t(label), fg, cx, move |_, window, cx| {
                list.update(cx, |this, cx| f(this, window, cx)).ok();
            })
            .disabled(off)
            .when(off, |b| b.cursor_default())
        };
        let list = cx.entity().downgrade();
        let every = super::widgets::button("queue-select-all")
            .custom(ghost(fg, cx))
            .size(px(32.))
            .p_0()
            // Over the rows' boxes, in the middle of their number's column.
            .ml_0p5()
            .flex_none()
            .tooltip(match all {
                true => t("selection.clear"),
                false => tf("selection.select_all", &[("count", &n.rows.to_string())]),
            })
            .child(select::check(ink, cx))
            .on_click(move |_, _, cx| {
                list.update(cx, |this, cx| {
                    let rows: Vec<usize> = (0..this.queue.read(cx).items.len()).collect();
                    match this.picked.keys.len() == rows.len() {
                        true => this.picked.clear(),
                        false => this.picked.select_all(&rows),
                    }
                    this.confirm = false;
                    cx.notify();
                })
                .ok();
            });
        // The count, out of the way of the question that says it again.
        let status = div().flex_1().min_w_0().px_1().text_sm().truncate();
        let status = status.opacity(said * (1. - armed)).map(|d| match n.count {
            0 => d.text_color(muted).child(t("selection.hint")),
            n => d
                .font_weight(FontWeight::MEDIUM)
                .child(tf("selection.count", &[("count", &n.to_string())])),
        });
        let add = act(
            "queue-select-add",
            "PlayListAddIcon",
            "player.add_to_playlist",
            false,
            |this, window, cx| super::picker::open_many(this.ticked_songs(cx), false, window, cx),
        );
        let next = n.edits.then(|| {
            act(
                "queue-select-next",
                "ArrowUpNarrowWideIcon",
                "player.play_next",
                n.next == 0,
                |this, _, cx| this.play_ticked_next(cx),
            )
        });
        let remove = n.edits.then(|| {
            let list = cx.entity().downgrade();
            select::remove_button(
                "queue-select-remove",
                32.,
                armed,
                n.removable,
                t("player.remove_from_queue"),
                n.removable == 0,
                window,
                cx,
                move |cx| {
                    list.update(cx, |this, cx| match this.confirm {
                        true => this.remove_ticked(cx),
                        false => {
                            this.confirm = true;
                            cx.notify();
                        }
                    })
                    .ok();
                },
            )
        });
        // Armed, Remove takes the room of the two before it: its question is long in some languages.
        let mut rest: Vec<_> = next.map(|b| (32., b.into_any_element())).into_iter().collect();
        rest.push((32., add.into_any_element()));
        if armed > 0. {
            let w = 34. * rest.len() as f32 - 2.;
            let rest_of = select::unfold(rest, 2., true, 1. - armed);
            rest = rest_of.map(|d| (w, d.into_any_element())).into_iter().collect();
        }
        rest.extend(remove.map(|b| (32., b.into_any_element())));
        div()
            .child(every)
            .child(status)
            .children(select::unfold(rest, 2., true, acts))
            // The way out, or back from the question.
            .child(act(
                "queue-select-exit",
                "Cancel01Icon",
                if self.confirm { "common.cancel" } else { "selection.exit" },
                false,
                |this, _, cx| match this.confirm {
                    true => {
                        this.confirm = false;
                        cx.notify();
                    }
                    false => this.set_selecting(false, cx),
                },
            ))
    }

    /// The queue's own buttons: shuffle, repeat and autoplay; select, save to a playlist and clear.
    fn tools(&self, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let (muted, primary) = (theme.muted_foreground, theme.primary);
        let q = self.queue.read(cx);
        let repeating = q.repeat == "all" || q.repeat == "one";
        // The modes light up when on, as in the player bar.
        let lit = |on: bool| if on { primary } else { muted };
        let (shuffle, dynamic, autoplay) = (q.shuffle, q.dynamic, q.autoplay);
        let (repeat_icon, next_mode, repeat_label) = super::bar::repeat_step(&q.repeat);
        let (st, queue, save) = (self.state.clone(), self.queue.clone(), self.queue.clone());
        let clear = self.queue.clone();
        let st_repeat = st.clone();
        let list = cx.entity().downgrade();
        div()
            .child(icon_button(
                "queue-shuffle",
                if dynamic { "DynamicShuffleIcon" } else { "ShuffleIcon" },
                16.,
                t(if dynamic { "player.dynamic_shuffle" } else { "player.shuffle" }),
                lit(shuffle),
                cx,
                move |_, _, _| engine(&st, |st| Box::pin(async move { st.toggle_shuffle().await })),
            ))
            .child(icon_button(
                "queue-repeat",
                repeat_icon,
                16.,
                repeat_label,
                lit(repeating),
                cx,
                move |_, _, _| {
                    engine(&st_repeat, move |st| {
                        Box::pin(async move { st.set_repeat(next_mode).await })
                    })
                },
            ))
            .child(icon_button(
                "queue-autoplay",
                "InfinityIcon",
                16.,
                t("player.autoplay"),
                lit(autoplay),
                cx,
                move |_, _, cx| {
                    let on = !autoplay;
                    queue.update(cx, |q, cx| {
                        q.autoplay = on;
                        cx.notify();
                    });
                    // shortcut: always this desktop's autoplay; the Tauri command flips a linked
                    // phone's while the bar shows it. Native has no phone link yet.
                    nav::run(cx, move |st| {
                        Box::pin(async move {
                            st.db.set_setting("autoplay", if on { "true" } else { "false" });
                            st.autoplay_changed(on).await
                        })
                    });
                },
            ))
            .child(div().flex_1())
            .child(icon_button(
                "queue-select",
                "CursorMagicSelection04Icon",
                16.,
                t("selection.enter"),
                muted,
                cx,
                move |_, _, cx| {
                    list.update(cx, |this, cx| this.set_selecting(true, cx)).ok();
                },
            ))
            // The queue as it plays, without what autoplay brought.
            .child(icon_button(
                "queue-save",
                "PlayListAddIcon",
                16.,
                t("player.save_queue"),
                muted,
                cx,
                move |_, window, cx| {
                    let songs = {
                        let q = save.read(cx);
                        q.items[..q.autoplay_from().unwrap_or(q.items.len())].to_vec()
                    };
                    super::picker::open_many(songs, false, window, cx);
                },
            ))
            // What was added by hand (Play next, Add to queue), or everything, playing song too.
            .child(
                // Not `icon_button`: it keeps its mouse-down, which is what opens a dropdown.
                super::widgets::button("queue-clear")
                    .custom(super::widgets::danger_icon(muted, cx))
                    .icon(Icon::new(Hi("Delete02Icon")))
                    .with_size(px(16. / 0.75))
                    .size(px(32.))
                    .tooltip(t("player.clear_queue"))
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .dropdown_menu_with_anchor(Anchor::TopRight, move |m, _, cx| {
                        let added = clear.read(cx).queued();
                        let item = |label: String, icon: &'static str| {
                            PopupMenuItem::new(label).icon(Icon::new(Hi(icon))).danger(true)
                        };
                        m.item(
                            item(t("player.clear_added"), "PlayListRemoveIcon")
                                .disabled(added == 0)
                                .on_click(|_, _, cx| {
                                    nav::run(cx, |st| {
                                        Box::pin(async move { st.clear_queued().await })
                                    })
                                }),
                        )
                        .item(
                            item(t("player.clear_all"), "Delete02Icon").on_click(|_, _, cx| {
                                nav::run(cx, |st| Box::pin(async move { st.clear_queue().await }))
                            }),
                        )
                    }),
            )
    }
}

impl Render for QueueList {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.step_glide(window, cx);
        let (dur, ease) = (motion::normal(cx), motion::enter(cx));
        self.boxes = motion::follow("queue-boxes", self.selecting, dur, ease, false, window, cx);
        self.shift = self.shift.take().filter(|s| s.start.elapsed() < dur);
        if self.picked.fading() | self.shift.is_some() {
            window.request_animation_frame();
        }
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let q = self.queue.read(cx);
        if q.items.is_empty() {
            // After Clear entire queue, Back to brings it all back.
            let back = self.back(cx).map(|b| div().flex().ml(px(-8.)).child(b));
            return div()
                .size_full()
                .p_4()
                .flex()
                .flex_col()
                .gap_2()
                .text_sm()
                .text_color(muted)
                .child(t("player.empty_queue"))
                .children(back)
                .into_any_element();
        }
        let count = self.rows.len();
        let playing = self.row_of(q.current);
        if self.panels.read(cx).queue_open() && !self.open {
            // Opened: the playing row at the top, with what plays next under it. Only on the way
            // in, so the panel never takes back a scroll the user made while it stayed open.
            self.open = true;
            self.place(playing);
        }
        // The playing row is off screen: a pill offers the way back. Scrolling notifies this
        // view, so the arithmetic runs once a scroll frame.
        let on = self.panels.read(cx).now_pill && self.held.is_empty();
        let away = {
            let handle = &self.scroll.0.borrow().base_handle;
            let (top, view) = (-handle.offset().y, handle.bounds().size.height);
            let y = px(ROW0 + playing as f32 * ROW);
            let above = y < top;
            (on && view > px(0.) && (y + px(ROW) <= top || y >= top + view)).then_some(above)
        };
        let list_view = cx.entity().downgrade();
        let pill = away.map(|above| {
            let face = now_pill("queue-pill", above, move |cx| {
                list_view.update(cx, |this, cx| this.to_playing(cx)).ok();
            });
            // Centred by a flex row, not a half-width shift: a half pixel blurs the text (#75).
            div().absolute().left_0().right_0().bottom_3().flex().justify_center().child(face)
        });
        if !cx.has_active_drag() && !self.held.is_empty() {
            // A drag that ended anywhere this list did not hear about.
            self.held.clear();
            self.drop_at = None;
        }
        // One empty row after the last, so at the end of the list the pill covers no row. Not
        // bottom padding: a uniform_list draws rows only down to its padding, which left an empty
        // band under the pill while scrolling.
        let list = uniform_list(
            "queue",
            count + 1,
            cx.processor(move |this, range: Range<usize>, _, cx| {
                range
                    .map(|ix| {
                        if ix >= count {
                            return div().w_full().h(px(ROW)).into_any_element();
                        }
                        let row = this.row(this.rows[ix], cx);
                        match this.adrift(ix, cx) {
                            (0., 1.) => row,
                            (dy, seen) => {
                                let row = div().relative().w_full().top(px(dy)).child(row);
                                row.opacity(seen).into_any_element()
                            }
                        }
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.scroll)
        .flex_1()
        .px_2()
        .pt_1();
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(self.header(window, cx))
            .child(
                div()
                    .id("queue-rows")
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(list)
                    .on_drag_move(cx.listener(|this, ev, _, cx| this.drag_move(ev, cx)))
                    .on_drop(cx.listener(|this, _: &Dragged, _, cx| this.drop(cx)))
                    // Let go outside the list, or the drop went nowhere: the bar goes.
                    .on_mouse_up_out(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| this.end_drag(cx)),
                    )
                    .child(Scrollbar::vertical(&self.scroll))
                    .children(pill),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Songs by id; `a` autoplay's, `n:X` added with Play next from X, `n` added alone.
    fn songs(spec: &[&str]) -> Vec<SongItem> {
        spec.iter()
            .enumerate()
            .map(|(i, k)| SongItem {
                video_id: i.to_string(),
                autoplay: *k == "a",
                queued: k.starts_with('n'),
                queued_from: k.strip_prefix("n:").map(str::to_owned),
                ..Default::default()
            })
            .collect()
    }

    #[test]
    fn only_a_row_of_the_playlist_playing_can_leave_it() {
        let row = SongItem { set_video_id: Some("S".into()), ..Default::default() };
        let from = Some("VLPL1");
        let mine = |id: &str| id == "VLPL1";
        assert_eq!(own_row(&row, from, mine), Some(("VLPL1".into(), "S".into())));
        assert_eq!(own_row(&row, None, mine), None, "a radio or a single song");
        assert_eq!(own_row(&row, Some("VLPL9"), mine), None, "not yours, or not in it");
        assert_eq!(own_row(&SongItem::default(), from, mine), None, "which copy is unknown");
        // Added by hand or by autoplay: its id is a row of the playlist it came from.
        for added in [
            SongItem { queued: true, ..row.clone() },
            SongItem { queued_end: true, ..row.clone() },
            SongItem { autoplay: true, ..row.clone() },
            SongItem { suggested: true, ..row.clone() },
        ] {
            assert_eq!(own_row(&added, from, mine), None);
        }
    }

    #[test]
    fn headings_sit_where_the_block_changes() {
        use Row::*;
        // Plain list, autoplay after the fourth song: only autoplay's heading.
        let items = songs(&["", "", "", "", "a", "a"]);
        let (rows, at) = layout(&items, 1, Some(4), false, false);
        assert_eq!(rows, [Song(0), Song(1), Song(2), Song(3), Autoplay, Song(4), Song(5)]);
        assert_eq!((at[3], at[4]), (3, 5));
        // Playing the list's first song, an album added next, one song added alone, the list again.
        let items = songs(&["", "n:X", "n:X", "n", "", ""]);
        let (rows, at) = layout(&items, 0, None, true, false);
        assert_eq!(
            rows,
            [Song(0), From(1), Song(1), Song(2), From(3), Song(3), From(4), Song(4), Song(5), Ends]
        );
        assert_eq!((at[0], at[1], at[5]), (0, 2, 8));
        // Playing inside the album: its own rows need no heading; the list after it does.
        let (rows, _) = layout(&items, 1, None, false, false);
        assert_eq!(rows[..4], [Song(0), Song(1), Song(2), From(3)]);
        // History never gets headings.
        let (rows, _) = layout(&items, 4, None, false, false);
        assert_eq!(rows[..5], [Song(0), Song(1), Song(2), Song(3), Song(4)]);
        // Shuffled: one list, autoplay's heading kept.
        let mixed = songs(&["", "n:X", "", "n", "n:X", "a"]);
        let (rows, _) = layout(&mixed, 0, Some(5), false, true);
        assert_eq!(rows, [Song(0), Song(1), Song(2), Song(3), Song(4), Autoplay, Song(5)]);
    }

    #[test]
    fn a_new_list_of_songs_opens_on_its_playing_row() {
        let row = |id: &str| SongItem { video_id: id.into(), ..Default::default() };
        let (a, b) = (vec![row("a"), row("b"), row("c")], vec![row("c"), row("b")]);
        let was = (list_id(&a), Some("a"));
        // Another album, playing another song: open on it.
        assert!(another_list(list_id(&b), Some("c"), was));
        // The same rows reordered by a drag or a shuffle, and an append: only the order moved.
        assert!(!another_list(list_id(&a), Some("a"), was));
        let longer = vec![row("a"), row("b"), row("c"), row("d")];
        assert!(!another_list(list_id(&longer), Some("a"), was));
        // A click inside the same queue: the same rows, another row playing.
        assert!(!another_list(list_id(&a), Some("b"), was));
    }

    #[test]
    fn the_end_time_moves_only_by_more_than_half_a_minute() {
        assert!(!moved(Some(1000.), Some(1020.)), "tick jitter at a minute's edge");
        assert!(moved(Some(1000.), Some(1090.)), "a seek");
        assert!(moved(Some(1000.), None), "paused");
        assert!(moved(None, Some(1000.)), "playing again");
        assert!(!moved(None, None));
    }

    #[test]
    fn a_far_glide_starts_a_screen_short() {
        let view = px(500.);
        assert_eq!(glide_from(px(-300.), px(-100.), view), px(-300.), "near: from where it is");
        assert_eq!(glide_from(px(-5000.), px(-100.), view), px(-600.), "far below: a screen under");
        assert_eq!(glide_from(px(0.), px(-4000.), view), px(-3500.), "far above: a screen over");
    }

    #[test]
    fn drops_land_among_the_upcoming_rows() {
        let half = ROW / 2.;
        // Six rows, the third playing, autoplay from the fifth: list rows 0 1 2 3 [div] 4 5.
        let (rows, _) = layout(&songs(&["", "", "", "", "a", "a"]), 2, Some(4), false, false);
        let at = |y: f32| drop_slot(y, &rows, 2, 6);
        assert_eq!(at(0.), 3, "never in front of the playing row");
        assert_eq!(at(3. * ROW + 1.), 3, "upper half of row 3: in front of it");
        assert_eq!(at(3. * ROW + half + 1.), 4, "lower half: after it");
        assert_eq!(at(4. * ROW + 1.), 4, "the divider: in front of autoplay's first");
        assert_eq!(at(99. * ROW), 6, "past the end: the end");
    }

    #[test]
    fn ticks_stay_on_their_songs() {
        let at = |old: &[u64], new: &[u64]| places(old, new);
        let old = [1, 2, 3, 4, 5];
        assert_eq!(at(&old, &[1, 2, 3, 4, 5, 6]), [0, 1, 2, 3, 4].map(Some), "autoplay's append");
        assert_eq!(at(&old, &[2, 3, 4, 5]), [None, Some(0), Some(1), Some(2), Some(3)]);
        assert_eq!(at(&old, &[1, 4, 2, 3, 5]), [0, 2, 3, 1, 4].map(Some), "a drag");
        assert_eq!(at(&old, &[5, 9, 2]), [None, Some(2), None, None, Some(0)], "another queue");
        assert_eq!(at(&old, &[]), [None; 5]);
        // One of two copies leaves: the other keeps its tick, whichever side it was on.
        assert_eq!(at(&[7, 1, 7, 2], &[1, 7, 2]), [None, Some(0), Some(1), Some(2)]);
        assert_eq!(at(&[7, 1, 7, 2], &[7, 1, 2]), [Some(0), Some(1), None, Some(2)]);
        assert_eq!(at(&[7, 7, 7], &[7, 7]), [Some(0), Some(1), None]);
    }

    #[test]
    fn a_songs_play_next_copy_is_a_row_of_its_own() {
        let own = SongItem { video_id: "a".into(), ..Default::default() };
        let copy = SongItem { queued: true, ..own.clone() };
        let ids = |items: &[SongItem]| row_ids(&[Row::Song(0), Row::Song(1)], items);
        // The copy dragged past the playlist's own: a tick on it goes along.
        let to = places(&ids(&[copy.clone(), own.clone()]), &ids(&[own, copy]));
        assert_eq!(to, [Some(1), Some(0)]);
    }

    #[test]
    fn rows_that_kept_their_order_glide_and_the_rest_fade_in() {
        let kept = |to: &[Option<usize>]| {
            let mut kept = in_order(to);
            kept.sort_unstable();
            kept
        };
        // Two songs of six brought to the front: the four they went past glide.
        let to = [2, 3, 4, 0, 1, 5].map(Some);
        assert_eq!(kept(&to), [(0, 2), (1, 3), (2, 4), (5, 5)]);
        // One taken out: all the others do.
        assert_eq!(kept(&[Some(0), None, Some(1), Some(2)]), [(0, 0), (2, 1), (3, 2)]);
        assert_eq!(kept(&[Some(2), Some(1), Some(0)]).len(), 1, "turned round: one stays");
        assert!(kept(&[None, None]).is_empty() && kept(&[]).is_empty());
    }
}
