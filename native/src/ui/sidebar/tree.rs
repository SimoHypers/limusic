//! The sidebar's folders (D124): a tree under its own heading, between Recently played and the
//! playlists. A folder's row opens it in place: its rows grow in one after another as a drawer
//! unfolds, and fold away the same way, quicker, as it shuts. A card or a folder dragged onto a
//! folder goes into it, the card's cover flying into the folder; one held over a shut folder (songs
//! too, to reach a playlist inside) springs it open after a moment, the folder peeking open first.
//! A heading takes a drag back out. What sits in a folder still shows in its kind's own part.

use std::collections::HashSet;
use std::time::{Duration, Instant};

use gpui::{
    div, prelude::*, px, radians, Anchor, AnyElement, App, ClickEvent, Context, DragMoveEvent,
    ElementId, FontWeight, Pixels, Point, SharedString, Transformation, Window,
};
use gpui_component::button::ButtonVariants as _;
use gpui_component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu};
use gpui_component::tooltip::Tooltip;
use gpui_component::{ActiveTheme as _, Icon, Sizable as _};
use innertube::{BrowseItem, SongItem};
use limusic_core::folders::{bare, Folder};

use super::super::folders::{self, Moving};
use super::super::nav::{self, Page};
use super::super::tracks::Hi;
use super::super::widgets::{button, ghost, icon};
use super::super::{motion, queue};
use super::{order, own, since, Dragged, Landing, Part, Row, Sidebar, ROW_H};
use crate::i18n::t;
use crate::model::Library;

/// How far each level of the tree steps in.
const INDENT: f32 = 14.;
/// A drag resting on a shut folder this long opens it.
const SPRING: Duration = Duration::from_millis(650);
/// Each row of an unfolding folder starts this much after the one above, ten rows at most.
const CASCADE: f32 = 0.018;
/// What the tree draws while it moves: how far a growing row's content rises into place.
const LIFT: f32 = 6.;
/// Native's own key (D5): the folders open in the tree.
pub(super) const OPEN_KEY: &str = "native_sidebar_folders_open";

/// Where a row sits in the tree.
#[derive(Clone, Default, Debug)]
pub(super) struct Nest {
    pub depth: u8,
    /// The folder holding it.
    pub parent: Option<String>,
    /// The folder shutting over it: the row folds away with it.
    pub leaving: Option<String>,
}

/// A folder's row.
#[derive(Clone, Debug)]
pub(super) struct FolderRow {
    pub id: String,
    pub name: String,
    pub count: usize,
    pub open: bool,
    pub nest: Nest,
    /// The picture the listener chose for it, drawn in its glyph's place.
    pub cover: Option<String>,
}

impl FolderRow {
    pub fn key(&self) -> u64 {
        let n = &self.nest;
        let at = (n.depth, &n.parent, &self.cover);
        motion::hash(("folder", &self.id, &self.name, self.count, self.open, at))
    }
}

/// A card or a folder dragged from the sidebar, to drop in a folder or back out of one.
#[derive(Clone)]
pub(in crate::ui) struct Moved {
    pub what: Moving,
    /// What the dragged card shows: the cover and the name.
    pub card: SongItem,
}

/// The left padding of a row `depth` deep, where its art starts.
pub(super) fn inset(depth: u8) -> f32 {
    8. + f32::from(depth) * INDENT
}

/// What a row is in the tree, kept across a change that alters its look (a rename, a count): a
/// row whose identity is new grows in.
pub(super) fn identity(row: &Row) -> Option<String> {
    match row {
        Row::Folder(f) => Some(format!("f{}", f.id)),
        Row::Item(Part::Folders, i, n) => {
            Some(format!("i{}/{}", n.parent.as_deref().unwrap_or(""), bare(&i.id)))
        }
        _ => None,
    }
}

pub(super) fn nest_of(row: &Row) -> Option<&Nest> {
    match row {
        Row::Folder(f) => Some(&f.nest),
        Row::Item(_, _, n) => Some(n),
        _ => None,
    }
}

/// The tree's lines: one down the gutter of each level a row sits under.
pub(super) fn guides(depth: u8, cx: &App) -> impl Iterator<Item = AnyElement> {
    let line = cx.theme().sidebar_border;
    (0..depth).map(move |k| {
        div()
            .absolute()
            .top_0()
            .bottom_0()
            .left(px(inset(k) + INDENT / 2.))
            .w(px(1.))
            .bg(line)
            .into_any_element()
    })
}

/// The dragged card: its cover (a folder has none) and name.
pub(in crate::ui) fn ghost_of(item: &BrowseItem) -> SongItem {
    SongItem { title: item.title.clone(), thumbnail: item.thumbnail.clone(), ..Default::default() }
}

impl Sidebar {
    /// The tree's rows. Filtering (a name being found, or chips on), only folders holding a match
    /// show, open, with only the matches; a folder whose own name is found shows too. The rail
    /// lists the folders at the top as tiles.
    pub(super) fn tree_rows(
        &self,
        all: &[Folder],
        lib: &Library,
        keep: &dyn Fn(&BrowseItem) -> bool,
        filtering: bool,
        query: &str,
    ) -> Vec<Row> {
        let mut out = Vec::new();
        if self.rail {
            for f in self.folder_kids(all, None) {
                if filtering && !holds_match(all, f, lib, keep, query) {
                    continue;
                }
                let count = folders::size(all, f, lib);
                let (id, name, cover) = (f.id.clone(), f.name.clone(), f.cover.clone());
                out.push(Row::Folder(FolderRow {
                    id,
                    name,
                    count,
                    open: false,
                    nest: Nest::default(),
                    cover,
                }));
            }
            return out;
        }
        let mut seen = HashSet::new();
        self.walk(all, lib, keep, filtering, query, None, 0, None, &mut seen, &mut out);
        out
    }

    #[allow(clippy::too_many_arguments)] // one level of a recursive walk: the walk's state
    fn walk(
        &self,
        all: &[Folder],
        lib: &Library,
        keep: &dyn Fn(&BrowseItem) -> bool,
        filtering: bool,
        query: &str,
        parent: Option<&str>,
        depth: u8,
        leaving: Option<&str>,
        seen: &mut HashSet<String>,
        out: &mut Vec<Row>,
    ) {
        for f in self.folder_kids(all, parent) {
            // A cycle written by hand into the setting stops here instead of looping.
            if !seen.insert(f.id.clone()) {
                continue;
            }
            let found = !query.is_empty() && f.name.to_lowercase().contains(query);
            let matched = filtering && holds_match(all, f, lib, keep, query);
            if filtering && !matched && !found {
                continue;
            }
            let open = if filtering { matched } else { self.open.contains(&f.id) };
            let shutting = !open && !filtering && self.leaving.contains_key(&f.id);
            out.push(Row::Folder(FolderRow {
                id: f.id.clone(),
                name: f.name.clone(),
                count: folders::size(all, f, lib),
                open,
                nest: Nest {
                    depth,
                    parent: parent.map(str::to_owned),
                    leaving: leaving.map(str::to_owned),
                },
                cover: f.cover.clone(),
            }));
            if !open && !shutting {
                continue;
            }
            let leave = leaving.or(shutting.then_some(f.id.as_str()));
            let deeper = depth.saturating_add(1);
            self.walk(all, lib, keep, filtering, query, Some(&f.id), deeper, leave, seen, out);
            let items =
                order(&folders::shown(f, lib), self.sort, &self.recents, self.own.get(&f.id));
            out.extend(items.into_iter().filter(|i| keep(i)).map(|i| {
                let nest = Nest {
                    depth: deeper,
                    parent: Some(f.id.clone()),
                    leaving: leave.map(str::to_owned),
                };
                Row::Item(Part::Folders, i, nest)
            }));
        }
    }

    /// Opens or shuts a folder, remembered. Shutting keeps its rows a moment to fold them away.
    pub(super) fn set_open(&mut self, id: &str, open: bool, cx: &mut Context<Self>) {
        let changed = if open { self.open.insert(id.to_owned()) } else { self.open.remove(id) };
        if !changed {
            return;
        }
        if open {
            self.leaving.remove(id);
            self.arriving = true;
        } else if !motion::still(cx) {
            self.leaving.insert(id.to_owned(), Instant::now());
        }
        self.save_open(cx);
        self.layout(cx);
        cx.notify();
    }

    pub(super) fn save_open(&self, cx: &App) {
        let mut ids: Vec<&String> = self.open.iter().collect();
        ids.sort();
        let ids: Vec<String> = ids.into_iter().cloned().collect();
        self.save(OPEN_KEY, &serde_json::Value::from(ids).to_string(), cx);
    }

    /// The folders changed: new ones show where they were made (their folders open), and the
    /// tree's new rows grow in. Folders deleted stop being remembered as open.
    pub(super) fn folders_changed(&mut self, cx: &mut Context<Self>) {
        let all = folders::model(cx).read(cx).all.clone();
        let ids: HashSet<String> = all.iter().map(|f| f.id.clone()).collect();
        let mut opened = false;
        for f in all.iter().filter(|f| !self.folder_ids.contains(&f.id)) {
            let mut up = f.parent.clone();
            while let Some(p) = up {
                opened |= self.open.insert(p.clone());
                up = all.iter().find(|x| x.id == p).and_then(|x| x.parent.clone());
            }
        }
        let made = all.iter().any(|f| !self.folder_ids.contains(&f.id));
        let before = self.open.len();
        self.open.retain(|id| ids.contains(id));
        if opened || self.open.len() != before {
            self.save_open(cx);
        }
        self.folder_ids = ids;
        // The part shut while a folder is made would hide it.
        if made && self.shut.remove(&Part::Folders) {
            self.save_shut(cx);
        }
        self.arriving = true;
        self.layout(cx);
        cx.notify();
    }

    /// How far a tree row has grown in (or folded away): 1 at rest.
    fn reveal_t(&self, row: &Row) -> f32 {
        let Some(nest) = nest_of(row) else { return 1. };
        if let Some(at) = nest.leaving.as_ref().and_then(|id| self.leaving.get(id)) {
            let p = at.elapsed().as_secs_f32() / self.shut_for.as_secs_f32();
            return 1. - self.curve.sample(p.clamp(0., 1.));
        }
        let Some((at, delay)) = identity(row).and_then(|k| self.grown.get(&k).copied()) else {
            return 1.;
        };
        let p = (at.elapsed().as_secs_f32() - delay) / self.grow_for.as_secs_f32();
        self.curve.sample(p.clamp(0., 1.))
    }

    /// A tree row while it moves: its height grows with it (the list measures it again each
    /// frame), its content rising the last few pixels into place as it fades in.
    pub(super) fn reveal(&self, row: &Row, el: AnyElement) -> AnyElement {
        let t = self.reveal_t(row);
        if t >= 1. {
            return el;
        }
        div()
            .w_full()
            .h(px(ROW_H * t))
            .overflow_hidden()
            .child(div().relative().top(px(-LIFT * (1. - t))).opacity(t).child(el))
            .into_any_element()
    }

    /// Before layout: rows whose identity is new since the last one grow in, one after another.
    pub(super) fn mark_grown(&mut self, old: &[Row], new: &[Row]) {
        if !std::mem::take(&mut self.arriving) || self.still {
            return;
        }
        let before: HashSet<String> = old.iter().filter_map(identity).collect();
        let now = Instant::now();
        let mut n = 0;
        for row in new {
            if nest_of(row).is_some_and(|n| n.leaving.is_some()) {
                continue;
            }
            if let Some(id) = identity(row).filter(|id| !before.contains(id)) {
                self.grown.insert(id, (now, n.min(10) as f32 * CASCADE));
                n += 1;
            }
        }
    }

    /// Each frame: folds that ended leave the list, rows still moving are measured again, and the
    /// last of them once more when they stop.
    pub(super) fn tick_tree(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.still = motion::still(cx);
        self.curve = motion::enter(cx);
        (self.grow_for, self.shut_for) = (motion::normal(cx), motion::fast(cx));
        let (grow, shut) = (self.grow_for, self.shut_for);
        let before = self.leaving.len();
        self.leaving.retain(|_, at| at.elapsed() < shut);
        self.grown
            .retain(|_, (at, delay)| at.elapsed().as_secs_f32() < *delay + grow.as_secs_f32());
        if self.leaving.len() != before {
            self.layout(cx);
        }
        let moving: Vec<usize> =
            (0..self.rows.len()).filter(|&i| self.reveal_t(&self.rows[i]) < 1.).collect();
        let n = self.rows.len();
        match (moving.first(), moving.last()) {
            (Some(&a), Some(&b)) => {
                let range = a..b + 1;
                self.list.remeasure_items(range.clone());
                self.settle = Some(range);
                window.request_animation_frame();
            }
            _ => {
                if let Some(r) = self.settle.take() {
                    let r = r.start.min(n)..r.end.min(n);
                    if !r.is_empty() {
                        self.list.remeasure_items(r);
                    }
                }
            }
        }
    }

    /// A drag over the folder `id` (`inside` it or not): resting there, the folder springs open.
    fn spring_over(&mut self, id: &str, inside: bool, cx: &mut Context<Self>) {
        let here = self.spring.as_ref().is_some_and(|(s, _)| s == id);
        if !inside {
            if here {
                self.spring = None;
                cx.notify();
            }
            return;
        }
        if here || self.open.contains(id) {
            return;
        }
        let at = Instant::now();
        self.spring = Some((id.to_owned(), at));
        cx.notify();
        let id = id.to_owned();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SPRING).await;
            let _ = this.update(cx, |this, cx| {
                let resting = this.spring.as_ref().is_some_and(|(s, a)| *s == id && *a == at);
                if resting && cx.has_active_drag() {
                    this.spring = None;
                    this.set_open(&id, true, cx);
                }
            });
        })
        .detach();
    }

    /// A card or a folder dropped on the folder `id`: it goes in, the card's cover flying into
    /// the folder's tile, which flashes.
    fn drop_in(&mut self, id: &str, d: &Moved, from: Point<Pixels>, cx: &mut Context<Self>) {
        self.spring = None;
        if !folders::takes(&folders::model(cx).read(cx).all, &d.what, id) {
            cx.notify();
            return;
        }
        folders::move_to(&d.what, Some(id), cx);
        self.landing =
            Some(Landing { id: id.to_owned(), at: Instant::now(), from, song: d.card.clone() });
        cx.notify();
    }

    /// Songs dropped on the folder `id`: they go in (D127), the first one's cover flying into the
    /// folder's tile.
    fn songs_in(&mut self, id: &str, d: &Dragged, from: Point<Pixels>, cx: &mut Context<Self>) {
        self.spring = None;
        folders::put_songs(d.songs(), id, cx);
        let song = d.song.clone();
        self.landing = Some(Landing { id: id.to_owned(), at: Instant::now(), from, song });
        cx.notify();
    }

    /// A card or a folder dropped on a heading: out of its folder. The Folders heading takes a
    /// folder to the top; a kind's heading takes back a card of its kind.
    pub(super) fn drop_out(&mut self, part: Part, d: &Moved, cx: &mut Context<Self>) {
        if takes_out(part, d, cx) {
            folders::move_to(&d.what, None, cx);
        }
    }

    /// A folder's row: its tile (the glyph, which opens with it), the name and how much it holds,
    /// a chevron that turns as it opens and gives way to the ⋯ on hover. A click opens or shuts
    /// it; a double click, or the tile's arrow, opens its page. On the rail, the tile alone.
    pub(super) fn folder(
        &mut self,
        f: &FolderRow,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let el: ElementId = ("sb-folder", motion::hash(&f.id)).into();
        let hover = motion::Hover::new(&el, window, cx);
        let springing = self.spring.as_ref().is_some_and(|(s, _)| *s == f.id);
        let (normal, fast) = (motion::normal(cx), motion::HOVER);
        let open_t = motion::follow(
            motion::key(el.clone(), "open"),
            f.open,
            normal,
            motion::enter(cx),
            true,
            window,
            cx,
        );
        // A drag resting on it lifts the lid a little before it springs open.
        let peek = motion::follow(
            motion::key(el.clone(), "peek"),
            springing,
            fast,
            motion::hover_curve(),
            true,
            window,
            cx,
        );
        let player = self.panels.read(cx).player && self.now.0;
        let here = !player && matches!(&self.nav.read(cx).page, Page::Folder(id) if *id == f.id);
        let shown = since(self.opened[Part::Folders as usize], motion::normal(cx), window, cx);
        let (flight, flash) = match self.landing.as_ref().filter(|l| l.id == f.id) {
            Some(l) => l.progress(window, cx),
            None => (None, 0.),
        };
        let theme = cx.theme();
        let (fg, muted, primary) =
            (theme.sidebar_foreground, theme.muted_foreground, theme.primary);
        let wash = theme.sidebar_accent.opacity(0.5);
        let bg = wash.opacity(if here { 1. } else { hover.t });
        let lit = primary.opacity(0.18);
        let tile = match &f.cover {
            // A picture of the listener's own stays put as it opens; the chevron says it.
            Some(c) => {
                let song = SongItem { thumbnail: Some(c.clone()), ..Default::default() };
                super::super::widgets::cover(&song, 40., crate::theme::radius_md(), 96, cx)
            }
            None => folders::glyph(40., open_t.max(peek * 0.6), crate::theme::radius_md(), cx),
        };
        let id = f.id.clone();
        let rail = self.rail;
        let menu = {
            let (id, me) = (id.clone(), cx.entity().downgrade());
            let at = own::spot(&Row::Folder(f.clone()));
            move |m: PopupMenu, window: &mut Window, cx: &mut Context<PopupMenu>| {
                let what = Moving::Folder(id.clone());
                let steps = at.as_ref().map(|at| Self::steps(&me, &what, at, cx));
                folders::folder_menu(m, &id, steps.unwrap_or_default(), window, cx)
            }
        };
        let row = if rail {
            div()
                .id(el.clone())
                .h(px(48.))
                .w_full()
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .flex_none()
                        .size(px(46.))
                        .rounded(crate::theme::radius_lg())
                        .bg(bg)
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(tile),
                )
                .tooltip({
                    let name = SharedString::from(f.name.clone());
                    move |window, cx| Tooltip::new(name.clone()).build(window, cx)
                })
                .on_click({
                    let id = id.clone();
                    move |_, _, cx| nav::go(Page::Folder(id.clone()), cx)
                })
        } else {
            let veil = (hover.t > 0.).then(|| {
                let id = id.clone();
                // The tile's own action, as a cover's play: into the folder's page.
                div()
                    .id(motion::key(el.clone(), "page"))
                    .absolute()
                    .inset_0()
                    .rounded(crate::theme::radius_md())
                    .bg(gpui::black().opacity(0.45 * hover.t))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        icon("ArrowUpRight01Icon")
                            .size(px(20.))
                            .text_color(gpui::white().opacity(hover.t)),
                    )
                    .tooltip(|window, cx| Tooltip::new(t("folders.open")).build(window, cx))
                    .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        nav::go(Page::Folder(id.clone()), cx)
                    })
            });
            let more = {
                let menu = menu.clone();
                button(motion::key(el.clone(), "more"))
                    .custom(ghost(muted, cx))
                    .icon(Icon::new(Hi("MoreHorizontalIcon")))
                    .with_size(px(16. / 0.75))
                    .size(px(28.))
                    .tooltip(t("a11y.more_options"))
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .dropdown_menu_with_anchor(Anchor::TopRight, menu)
            };
            let chevron = icon("ArrowDown01Icon")
                .size(px(14.))
                .text_color(muted)
                // Right while shut, a quarter turn down as it opens (the headings' turn).
                .with_transformation(Transformation::rotate(radians(
                    -std::f32::consts::FRAC_PI_2 * (1. - open_t),
                )));
            let end = div()
                .relative()
                .size(px(28.))
                .flex_none()
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .opacity(1. - hover.t)
                        .child(chevron),
                )
                .child(div().absolute().inset_0().opacity(hover.t).child(more));
            div()
                .id(el.clone())
                .relative()
                .h(px(ROW_H))
                .pl(px(inset(f.nest.depth)))
                .pr_1()
                .flex()
                .items_center()
                .gap_2p5()
                // Material You's `a[data-nav-item]` is 18px round (D130).
                .rounded(if crate::theme::extra(cx).material {
                    gpui::px(18.)
                } else {
                    crate::theme::radius_lg()
                })
                .cursor_pointer()
                .bg(bg)
                .children(guides(f.nest.depth, cx))
                .child(div().relative().size_10().flex_none().child(tile).children(veil))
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
                                .text_color(fg)
                                .child(f.name.clone()),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_xs()
                                .text_color(muted)
                                .child(folders::count_label(f.count)),
                        ),
                )
                .child(end)
                .on_click(cx.listener({
                    let (id, open) = (id.clone(), f.open);
                    move |this, ev: &ClickEvent, _, cx| {
                        if ev.click_count() >= 2 {
                            // The first click of the two flipped it: a double click leaves it open.
                            this.set_open(&id, true, cx);
                            nav::go(Page::Folder(id.clone()), cx);
                        } else {
                            this.set_open(&id, !open, cx);
                        }
                    }
                }))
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
            .when_some(flight, |d, fl| {
                let l = self.landing.clone().expect("a flight has its landing");
                d.child(l.draw(fl, None, rail, inset(f.nest.depth)))
            })
            // Dragged onto: a card, a folder or songs go in; resting here springs it open.
            .drag_over::<Moved>({
                let (id, between) = (id.clone(), self.aiming());
                move |s, d, _, cx| {
                    if !between && folders::takes(&folders::model(cx).read(cx).all, &d.what, &id) {
                        s.bg(lit)
                    } else {
                        s
                    }
                }
            })
            .on_drop(cx.listener({
                let id = id.clone();
                move |this, d: &Moved, window, cx| {
                    let at = window.mouse_position();
                    if !this.drop_between(d, at, cx) {
                        this.drop_in(&id, d, at, cx)
                    }
                }
            }))
            .on_drag_move::<Moved>(cx.listener({
                let id = id.clone();
                move |this, ev: &DragMoveEvent<Moved>, _, cx| {
                    let inside = ev.bounds.contains(&ev.event.position) && !this.aiming();
                    this.spring_over(&id, inside, cx)
                }
            }))
            .drag_over::<Dragged>(move |s, _, _, _| s.bg(lit))
            .on_drop(cx.listener({
                let id = id.clone();
                move |this, d: &Dragged, window, cx| {
                    this.songs_in(&id, d, window.mouse_position(), cx)
                }
            }))
            .on_drag_move::<Dragged>(cx.listener({
                let id = id.clone();
                move |this, ev: &DragMoveEvent<Dragged>, _, cx| {
                    this.spring_over(&id, ev.bounds.contains(&ev.event.position), cx)
                }
            }));
        let row = if rail {
            row
        } else {
            let moved = Moved {
                what: Moving::Folder(id.clone()),
                card: SongItem { title: f.name.clone(), ..Default::default() },
            };
            row.on_drag(moved, |d, grab, _, cx| {
                cx.new(|_| queue::Ghost { song: d.card.clone(), grab })
            })
        };
        hover.track(row).context_menu(menu).into_any_element()
    }
}

/// A folder holds, somewhere inside, a card `keep` lets through, or a folder whose name holds
/// `query` (lowercase), so the way down to it stays open.
fn holds_match(
    all: &[Folder],
    f: &Folder,
    lib: &Library,
    keep: &dyn Fn(&BrowseItem) -> bool,
    query: &str,
) -> bool {
    fn walk(
        all: &[Folder],
        f: &Folder,
        lib: &Library,
        keep: &dyn Fn(&BrowseItem) -> bool,
        query: &str,
        depth: usize,
    ) -> bool {
        depth <= all.len()
            && (folders::shown(f, lib).iter().any(keep)
                || folders::kids(all, Some(&f.id)).into_iter().any(|k| {
                    (!query.is_empty() && k.name.to_lowercase().contains(query))
                        || walk(all, k, lib, keep, query, depth + 1)
                }))
    }
    walk(all, f, lib, keep, query, 0)
}

/// The heading `part` takes `d` out of its folder.
pub(super) fn takes_out(part: Part, d: &Moved, cx: &App) -> bool {
    let all = &folders::model(cx).read(cx).all;
    match &d.what {
        Moving::Folder(id) => {
            part == Part::Folders && all.iter().any(|f| f.id == *id && f.parent.is_some())
        }
        Moving::Item(i) => {
            limusic_core::folders::holder(all, &i.id).is_some()
                && (part == Part::Folders || part.kind() == Some(i.kind))
        }
    }
}
