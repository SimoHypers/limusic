//! The listener's own order (D200): a playlist, a pin, a folder or a card in one is dragged between
//! two rows and stays there. Dragging a playlist or a folder switches the sort to My order by itself,
//! starting from what was on screen. Each list keeps an order of its own, so moving a card inside a
//! folder leaves the playlists below as they are.

use std::collections::HashMap;

use gpui::{div, prelude::*, px, AnyElement, App, Context, Pixels, Point, WeakEntity, Window};
use gpui_component::menu::PopupMenuItem;
use gpui_component::{ActiveTheme as _, Icon};
use innertube::BrowseItem;
use limusic_core::folders::{bare, holder, Folder};

use super::super::detail::pull;
use super::super::folders::{self, Moving};
use super::super::motion;
use super::super::tracks::Hi;
use super::{order, tree, Landing, Moved, Part, Row, Sidebar, Sort, PINS_KEY, SORT_KEY};
use crate::i18n::t;

/// Native's own key (D5): each list's order, by its key.
pub(super) const OWN_KEY: &str = "native_sidebar_own";
/// The pins' list; the playlists' is empty, a folder's cards go by its id, and the folders in one by
/// its id behind a slash.
const PINS: &str = "*";
/// How much of a folder's row, at either end, puts a folder beside it; between them it goes in.
const EDGE: f32 = 0.25;

/// The ids of each list, in the order the listener gave it.
pub(super) type Own = HashMap<String, Vec<String>>;

/// A row by the list it is in and its id there.
#[derive(Clone, PartialEq)]
pub(super) struct Spot {
    list: String,
    id: String,
}

/// Something dragged over the list: what, where the pointer is, and where it would go.
pub(super) struct Held {
    moved: Moved,
    at: Point<Pixels>,
    /// The row it would go beside, and whether after it.
    aim: Option<(Spot, bool)>,
}

pub(super) fn folders_in(parent: Option<&str>) -> String {
    format!("/{}", parent.unwrap_or_default())
}

/// `v` as `kept` has it. What came since leads, in the order it came.
pub(super) fn arrange<T>(v: &mut [T], kept: Option<&Vec<String>>, id: impl Fn(&T) -> &str) {
    let Some(kept) = kept else { return };
    v.sort_by_cached_key(|x| {
        let id = bare(id(x));
        kept.iter().position(|k| k == id).map_or(0, |at| at + 1)
    });
}

/// `ids` with `id` next to `by`.
fn beside(mut ids: Vec<String>, id: &str, by: &str, after: bool) -> Vec<String> {
    ids.retain(|i| i != id);
    let at = ids.iter().position(|i| i == by).map_or(ids.len(), |at| at + usize::from(after));
    ids.insert(at, id.to_owned());
    ids
}

pub(super) fn spot(row: &Row) -> Option<Spot> {
    let (list, id) = match row {
        Row::Folder(f) => (folders_in(f.nest.parent.as_deref()), &f.id),
        Row::Item(Part::Folders, i, nest) => (nest.parent.clone()?, &i.id),
        Row::Item(Part::Playlists, i, _) => (String::new(), &i.id),
        Row::Item(Part::Pinned, i, _) => (PINS.to_owned(), &i.id),
        _ => return None,
    };
    Some(Spot { list, id: bare(id).to_owned() })
}

fn id_of(what: &Moving) -> &str {
    match what {
        Moving::Item(i) => bare(&i.id),
        Moving::Folder(id) => id,
    }
}

impl Sidebar {
    /// The folders in `parent`, A to Z or as the listener put them.
    pub(super) fn folder_kids<'a>(
        &self,
        all: &'a [Folder],
        parent: Option<&str>,
    ) -> Vec<&'a Folder> {
        let mut out = folders::kids(all, parent);
        if self.sort == Sort::Own {
            arrange(&mut out, self.own.get(&folders_in(parent)), |f| &f.id);
        }
        out
    }

    /// The ids of `list` as they stand, those the sidebar leaves out (hidden, pinned) too.
    fn ids_in(&self, list: &str, cx: &App) -> Vec<String> {
        let lib = self.models.library.read(cx);
        let all = &folders::model(cx).read(cx).all;
        if list == PINS {
            return self.pins.iter().map(|p| bare(&p.id).to_owned()).collect();
        }
        if let Some(parent) = list.strip_prefix('/') {
            let kids = self.folder_kids(all, Some(parent).filter(|p| !p.is_empty()));
            return kids.into_iter().map(|f| f.id.clone()).collect();
        }
        let cards = match all.iter().find(|f| f.id == list) {
            Some(f) => folders::shown(f, lib),
            None => lib.playlists.clone(),
        };
        let cards = order(&cards, self.sort, &self.recents, self.own.get(list));
        cards.iter().map(|i| bare(&i.id).to_owned()).collect()
    }

    /// Switches to the listener's own order. A list they never ordered starts as it stands; one
    /// they did comes back as they left it.
    pub(super) fn own_order(&mut self, cx: &App) {
        if self.sort == Sort::Own {
            return;
        }
        let ids = folders::model(cx).read(cx).all.iter().map(|f| f.id.clone()).collect::<Vec<_>>();
        for list in ids.into_iter().chain([String::new()]) {
            if !self.own.contains_key(&list) {
                let now = self.ids_in(&list, cx);
                // Not loaded yet, or empty: nothing to keep.
                if !now.is_empty() {
                    self.own.insert(list, now);
                }
            }
        }
        self.sort = Sort::Own;
        self.save(SORT_KEY, Sort::Own.key(), cx);
        self.save_own(cx);
    }

    fn save_own(&self, cx: &App) {
        self.save(OWN_KEY, &serde_json::json!(self.own).to_string(), cx);
    }

    /// `what` can go beside `by`: a folder among folders, a card among cards, a pin among pins.
    fn fits(&self, what: &Moving, by: &Spot, cx: &App) -> bool {
        let all = &folders::model(cx).read(cx).all;
        if id_of(what) == by.id {
            return false;
        }
        match (what, by.list.strip_prefix('/')) {
            (Moving::Folder(_), Some("")) => true,
            (Moving::Folder(id), Some(parent)) => {
                let there = |f: &Folder| f.id == *id && f.parent.as_deref() == Some(parent);
                all.iter().any(there) || folders::takes(all, what, parent)
            }
            (Moving::Item(i), None) => {
                let is = |x: &BrowseItem| bare(&x.id) == bare(&i.id);
                let pinned = self.pins.iter().any(is);
                match by.list.as_str() {
                    PINS => pinned,
                    "" => {
                        !(pinned && self.arranged.shows(Part::Pinned.key()))
                            && self.models.library.read(cx).playlists.iter().any(is)
                    }
                    folder => {
                        holder(all, &i.id).is_some_and(|f| f.id == folder)
                            || folders::takes(all, what, folder)
                    }
                }
            }
            _ => false,
        }
    }

    /// The row a drop at `at` goes beside, and whether after it. None where it would do something
    /// else (into a folder, out of one by a heading) or nothing.
    fn aim_at(&self, what: &Moving, at: Point<Pixels>, cx: &App) -> Option<(Spot, bool)> {
        if self.rail || !self.list.viewport_bounds().contains(&at) {
            return None;
        }
        let first = self.list.logical_scroll_top().item_ix;
        let (row, b) = (first..self.rows.len())
            .map_while(|ix| Some((&self.rows[ix], self.list.bounds_for_item(ix)?)))
            .find(|(_, b)| at.y < b.bottom())?;
        let y = (at.y - b.top()) / b.size.height;
        let after = match row {
            // Under an open folder come its own rows, so only its top end is beside it.
            Row::Folder(f) if y > EDGE => (!f.open && y > 1. - EDGE).then_some(true)?,
            Row::Folder(_) => false,
            _ => y >= 0.5,
        };
        let by = spot(row)?;
        self.fits(what, &by, cx).then_some((by, after))
    }

    /// Where the thing dragged would go, if `row` is what it goes beside: before or after it.
    pub(super) fn aimed(&self, row: &Row, cx: &App) -> Option<bool> {
        let (by, after) = self.held.as_ref()?.aim.as_ref()?;
        (cx.has_active_drag() && spot(row).as_ref() == Some(by)).then_some(*after)
    }

    /// The thing dragged would go between two rows.
    pub(super) fn aiming(&self) -> bool {
        self.held.as_ref().is_some_and(|h| h.aim.is_some())
    }

    pub(super) fn drag_moved(
        &mut self,
        moved: Moved,
        at: Point<Pixels>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let aim = self.aim_at(&moved.what, at, cx);
        let new = self.held.is_none();
        if self.held.as_ref().is_none_or(|h| h.aim != aim) {
            cx.notify();
        }
        self.held = Some(Held { moved, at, aim });
        if new {
            // The pointer may rest at an edge, so the list is pulled each frame until the drag ends.
            let this = cx.weak_entity();
            motion::each_frame(window, move |dt, _, cx| {
                this.update(cx, |this, cx| this.pull_list(dt, cx)).unwrap_or(false)
            });
        }
    }

    /// Scrolls the list while something dragged is at its edge. False once the drag is over.
    fn pull_list(&mut self, dt: f32, cx: &mut Context<Self>) -> bool {
        if !cx.has_active_drag() {
            self.held = None;
        }
        let Some(h) = &self.held else { return false };
        let (at, view) = (h.at, self.list.viewport_bounds());
        if at.x < view.left() || at.x > view.right() || at.y < view.top() {
            return true;
        }
        let speed = pull(f32::from(at.y), f32::from(view.top()), f32::from(view.bottom()));
        if speed != 0. {
            let aim = self.aim_at(&h.moved.what, at, cx);
            self.list.scroll_by(px(speed * dt));
            if let Some(h) = &mut self.held {
                h.aim = aim;
            }
            cx.notify();
        }
        true
    }

    /// Let go between two rows. False when it was not: the row under it decides.
    pub(super) fn drop_between(
        &mut self,
        d: &Moved,
        from: Point<Pixels>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some((by, after)) = self.held.take().and_then(|h| h.aim) else { return false };
        self.put(&d.what, &by, after, cx);
        let id = match &d.what {
            Moving::Item(i) => i.id.clone(),
            Moving::Folder(id) => id.clone(),
        };
        let at = std::time::Instant::now();
        self.landing = Some(Landing { id, at, from, song: d.card.clone() });
        true
    }

    /// Puts `what` before or after `by`, in the folder `by` is in.
    fn put(&mut self, what: &Moving, by: &Spot, after: bool, cx: &mut Context<Self>) {
        if by.list != PINS {
            self.own_order(cx);
        }
        let mut ids = beside(self.ids_in(&by.list, cx), id_of(what), &by.id, after);
        // What is not here now keeps its place for when it is: another account's playlists, or all
        // of YouTube's while it can't be reached.
        let gone = self.own.remove(&by.list).unwrap_or_default();
        let gone: Vec<String> = gone.into_iter().filter(|i| !ids.contains(i)).collect();
        ids.extend(gone);
        if by.list == PINS {
            arrange(&mut self.pins, Some(&ids), |p| &p.id);
            self.save_cards(PINS_KEY, &self.pins, cx);
        } else {
            self.own.insert(by.list.clone(), ids);
            self.save_own(cx);
            let folder = by.list.strip_prefix('/').unwrap_or(&by.list);
            // A card put among the playlists stays in its folder: it shows in both.
            if by.list.starts_with('/') || !folder.is_empty() {
                folders::move_to(what, Some(folder).filter(|f| !f.is_empty()), cx);
            }
        }
        self.layout(cx);
        cx.notify();
    }

    /// The row above or below `at` in its list, as the sidebar shows it.
    fn next_to(&self, at: &Spot, down: bool) -> Option<Spot> {
        let list: Vec<Spot> =
            self.rows.iter().filter_map(spot).filter(|s| s.list == at.list).collect();
        let ix = list.iter().position(|s| s == at)?;
        list.get(if down { ix + 1 } else { ix.checked_sub(1)? }).cloned()
    }

    /// Move up and Move down, for a pen, a finger or a keyboard: in a row's menu while the
    /// listener's own order is on, and in a pin's always.
    pub(super) fn steps(
        this: &WeakEntity<Self>,
        what: &Moving,
        at: &Spot,
        cx: &App,
    ) -> Vec<PopupMenuItem> {
        let Some(s) = this.upgrade() else { return Vec::new() };
        let s = s.read(cx);
        if s.sort != Sort::Own && at.list != PINS {
            return Vec::new();
        }
        let ways =
            [(false, "home.move_up", "ArrowUp01Icon"), (true, "home.move_down", "ArrowDown01Icon")];
        ways.into_iter()
            .filter_map(|(down, label, name)| {
                let by = s.next_to(at, down)?;
                let (this, what) = (this.clone(), what.clone());
                let item = PopupMenuItem::new(t(label)).icon(Icon::new(Hi(name)));
                Some(item.on_click(move |_, _, cx: &mut App| {
                    let _ = this.update(cx, |s, cx| s.put(&what, &by, down, cx));
                }))
            })
            .collect()
    }
}

/// The line between two rows where the thing dragged would go, from where the row's art starts.
pub(super) fn line(row: &Row, after: bool, cx: &App) -> AnyElement {
    let depth = tree::nest_of(row).map_or(0, |n| n.depth);
    div()
        .absolute()
        .when(after, |d| d.bottom(px(-1.)))
        .when(!after, |d| d.top(px(-1.)))
        .left(px(tree::inset(depth)))
        .right_1()
        .h(px(2.))
        .rounded_full()
        .bg(cx.theme().primary)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_keeps_its_order_and_what_is_new_leads() {
        let ids = |s: &str| s.chars().map(String::from).collect::<Vec<_>>();
        let sorted = |s: &str, kept: &str| {
            let mut v = ids(s);
            arrange(&mut v, Some(&ids(kept)), |x| x);
            v.concat()
        };
        assert_eq!(sorted("abcd", "dcba"), "dcba");
        // x and y came since; q left.
        assert_eq!(sorted("xaybc", "cqba"), "xycba");
        assert_eq!(beside(ids("abcd"), "d", "b", false).concat(), "adbc");
        assert_eq!(beside(ids("abcd"), "a", "b", true).concat(), "bacd");
        // From another list, or beside one that has just gone.
        assert_eq!(beside(ids("ab"), "z", "a", true).concat(), "azb");
        assert_eq!(beside(ids("ab"), "z", "gone", true).concat(), "abz");
        // YouTube's own prefix comes and goes.
        let mut v = ["VLb", "a"];
        arrange(&mut v, Some(&ids("ba")), |x| x);
        assert_eq!(v, ["VLb", "a"]);
    }
}
