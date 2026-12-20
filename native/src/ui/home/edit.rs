//! Edit Home (`HomeLayoutDialog.svelte`, redrawn): Home itself folds into one strip per section,
//! each showing a few of its own covers, and the listener drags them into order and switches them
//! off in place. The arrangement lives in `limusic_core::home_layout`.
//!
//! Beyond the web's panel: the web listed section names in a side panel beside a page it could not
//! fit on screen, so a name had to be matched to a shelf somewhere below. Here the page is the
//! list: every section is a strip of its own covers, all of Home in about a screen. A drag parts
//! the strips where the held one would land and every change of order glides (D100's mechanics);
//! a held strip near the page's edge scrolls the page. A switched-off strip stays in its place,
//! dimmed, so it comes back where it was. Every change saves at once and can be undone, one step
//! at a time, from the bar that floats at the page's foot; Done opens the page on the section
//! last touched. The list holds every section Home has shown lately (a shelf from an earlier feed
//! too, kept with `keep_shelves`), not every kind YouTube might ever send. On the page, a
//! right-click on a section moves it up or down or switches it off without opening the editor.

use std::cell::RefCell;
use std::collections::HashMap;
use std::time::Instant;

use gpui::{
    div, prelude::*, px, AnyElement, App, Context, CursorStyle, Div, DragMoveEvent, Entity,
    FontWeight, Hsla, MouseButton, SharedString, Window,
};
use gpui_component::button::ButtonVariants as _;
use gpui_component::menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem};
use gpui_component::switch::Switch;
use gpui_component::{ActiveTheme as _, Disableable as _, Icon, Sizable as _};
use innertube::SongItem;

use super::super::tracks::Hi;
use super::super::widgets::{button, cover, icon, icon_button};
use super::super::{motion, toast};
use super::{shelf_key, HomePage, Layout, Own, Row, ARRIVE, RISE};
use crate::i18n::{t, tf};
use crate::theme;

/// A strip's height and the air between two.
const STRIP_H: f32 = 64.;
const GAP: f32 = 8.;
/// The covers a strip shows of its section, their side, and how far each sits over the one before.
const PEEK: usize = 4;
const PEEK_SIDE: f32 = 40.;
const OVERLAP: f32 = 14.;
/// How near the page's top or bottom edge a held strip starts scrolling it, and its fastest step.
const EDGE: f32 = 64.;
const MOST_STEP: f32 = 18.;
/// How long after the strip above it each strip arrives as Edit Home opens.
const CASCADE: f32 = 0.025;

pub(super) struct Edit {
    /// Every section Home can show, first on the page first; the switched-off ones in their places.
    keys: Vec<String>,
    /// The strip a drag holds, and the slot it would land in.
    drag: Option<(String, usize)>,
    /// While a drag is held: the pointer's height in the window, the strips' top then, and how far
    /// the page was scrolled then. The slot is read from them again as the page scrolls under a
    /// pointer held still at its edge.
    held: Option<(f32, f32, f32)>,
    /// A pen or a finger holds the strip (D107), this far below the strip's top: the strip is
    /// drawn under it, as GPUI draws a dragged view for the mouse only.
    touch: Option<f32>,
    /// The arrangement before each change, newest last (Undo).
    undo: Vec<Layout>,
    /// The section changed last: the page opens on it when editing ends.
    last: Option<String>,
}

impl Edit {
    /// The keys in the order the strips draw them: a drag's strip already in the slot it takes.
    fn order(&self) -> Vec<String> {
        let mut keys = self.keys.clone();
        if let Some((key, slot)) = &self.drag {
            if let Some(at) = keys.iter().position(|k| k == key) {
                let held = keys.remove(at);
                keys.insert((*slot).min(keys.len()), held);
            }
        }
        keys
    }
}

/// What a drag carries: the strip's key, and what the ghost draws.
#[derive(Clone)]
struct Held {
    key: String,
    strip: Strip,
    w: f32,
}

/// What a strip says about its section.
#[derive(Clone)]
struct Strip {
    key: String,
    title: String,
    about: String,
    /// Why it holds nothing now, or why its covers are an earlier feed's.
    note: Option<String>,
    covers: Vec<String>,
    round: bool,
    /// What stands in for the covers when there are none.
    mark: &'static str,
    shown: bool,
}

thread_local! {
    /// The strips' glide (`animate:flip` in the web): where each was drawn last, where each set
    /// off from when the order last changed, and when. Beside the page, not in it (D42).
    static GLIDE: RefCell<Glide> = RefCell::default();
}

#[derive(Default)]
struct Glide {
    drawn: HashMap<String, f32>,
    from: HashMap<String, f32>,
    since: Option<Instant>,
}

/// The order is about to change: every strip sets off from where it is drawn now.
fn glide_now() {
    GLIDE.with_borrow_mut(|g| {
        g.from = g.drawn.clone();
        g.since = Some(Instant::now());
    });
}

/// The slot under a height `y` in the column of `n` strips. A gap belongs to the slot it leads
/// into, so the slot never flickers as the pointer crosses one.
fn slot_at(y: f32, n: usize) -> usize {
    (((y + GAP / 2.) / (STRIP_H + GAP)).floor().max(0.) as usize).min(n.saturating_sub(1))
}

/// A YouTube kind's own name, for a section switched off that no feed has sent lately.
fn kind_label(key: &str) -> Option<String> {
    let full = format!("home.kinds.{key}");
    let label = t(&full);
    (label != full).then_some(label)
}

impl HomePage {
    /// Every section Home can show now, in the listener's order: its own rows, the shelves the
    /// feed has sent and those kept from earlier feeds, and any kind switched off that neither
    /// holds (so it can be switched back on).
    fn edit_keys(&self) -> Vec<String> {
        let mut keys: Vec<String> = Own::ALL.iter().map(|o| o.key().to_owned()).collect();
        let shelves =
            self.sections.iter().map(shelf_key).chain(self.kept.iter().map(|k| k.0.clone()));
        let off = self.layout.hidden.iter().filter(|k| kind_label(k).is_some()).cloned();
        for key in shelves.chain(off) {
            if !keys.contains(&key) {
                keys.push(key);
            }
        }
        self.layout.arrange(&mut keys, |k| k);
        keys
    }

    pub(super) fn editing(&self) -> bool {
        self.edit.is_some()
    }

    /// Opens Edit Home: the page folds into its strips. On a mood's feed, Home's own comes back
    /// first: that is the one being arranged.
    pub(super) fn start_edit(&mut self, cx: &mut Context<Self>) {
        if self.selected.is_some() {
            self.load(None, cx);
        }
        let keys = self.edit_keys();
        self.edit =
            Some(Edit { keys, drag: None, held: None, touch: None, undo: Vec::new(), last: None });
        self.landed = Some(Instant::now());
        self.over_skeleton = false;
        GLIDE.with_borrow_mut(|g| *g = Glide::default());
        self.reset_rows();
        self.bar_changed(cx);
        cx.notify();
    }

    /// Closes Edit Home: the sections unfold in their new order, the page on the one last touched.
    pub(super) fn end_edit(&mut self, cx: &mut Context<Self>) {
        let last = self.edit.take().and_then(|e| e.last);
        self.landed = Some(Instant::now());
        self.over_skeleton = false;
        self.reset_rows();
        let at = last.and_then(|k| self.rows.iter().position(|r| row_key(r) == Some(k.as_str())));
        if let Some(ix) = at {
            self.list.scroll_to_reveal_item(ix);
        }
        // A shelf just moved up may not have come yet: it is read ahead now.
        self.walked = 0;
        self.walk_ahead(cx);
        self.bar_changed(cx);
        cx.notify();
    }

    /// The floating bar (`BackToTop`, drawn by the shell) says what it shows from the page.
    fn bar_changed(&self, cx: &mut Context<Self>) {
        self.up.update(cx, |_, cx| cx.notify());
    }

    /// Shelves arrived while editing: their strips join the list's end, never mid-drag.
    pub(super) fn take_new_keys(&mut self) {
        let fresh = self.edit_keys();
        let Some(edit) = self.edit.as_mut().filter(|e| e.drag.is_none()) else { return };
        for key in fresh {
            if !edit.keys.contains(&key) {
                edit.keys.push(key);
            }
        }
    }

    /// A change to the arrangement, kept at once and undoable. `f` changes the layout and the
    /// strips' order; it returns the section it touched.
    fn change(
        &mut self,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut Layout, &mut Vec<String>) -> Option<String>,
    ) {
        let before = self.layout.clone();
        let Some(mut edit) = self.edit.take() else { return };
        let touched = f(&mut self.layout, &mut edit.keys);
        let changed = self.layout != before;
        if changed {
            edit.undo.push(before);
            edit.last = touched.or(edit.last.take());
        }
        self.edit = Some(edit);
        if !changed {
            return;
        }
        home_layout_save(self);
        self.splice_strips();
        self.bar_changed(cx);
        cx.notify();
    }

    fn set_shown(&mut self, key: &str, on: bool, cx: &mut Context<Self>) {
        let key = key.to_owned();
        self.change(cx, |layout, _| {
            layout.set_shown(&key, on);
            Some(key)
        });
    }

    /// The sections whose place an order keeps: Home's own, the shelves this feed sent and those
    /// ranked before. A shelf only kept from an earlier feed is ranked once it is moved itself:
    /// ranked, its kept copy comes back onto the page (`layout_rows`), and a strip moving past it
    /// should not bring back a shelf YouTube stopped sending days ago.
    fn rankable(&self) -> std::collections::HashSet<String> {
        let own = Own::ALL.iter().map(|o| o.key().to_owned());
        let sent = self.sections.iter().map(shelf_key);
        own.chain(sent).chain(self.layout.order.iter().cloned()).collect()
    }

    /// Moves `key` to `to` in the strips, gliding.
    fn move_strip(&mut self, key: &str, to: usize, cx: &mut Context<Self>) {
        let key = key.to_owned();
        let keep = self.rankable();
        glide_now();
        self.change(cx, |layout, keys| {
            let at = keys.iter().position(|k| *k == key)?;
            let held = keys.remove(at);
            keys.insert(to.min(keys.len()), held);
            layout.order = ranked(keys, &keep, &key);
            Some(key)
        });
    }

    /// Every section on, or every one off when all are on.
    fn show_all(&mut self, on: bool, cx: &mut Context<Self>) {
        self.change(cx, |layout, keys| {
            for key in keys.iter() {
                layout.set_shown(key, on);
            }
            None
        });
    }

    /// Home as it comes: YouTube's order after Home's own rows, everything on, the chips and the
    /// light back.
    fn reset(&mut self, cx: &mut Context<Self>) {
        let light = self.layout.light;
        glide_now();
        self.change(cx, |layout, _| {
            *layout = Layout::default();
            None
        });
        self.after_restore(light, cx);
    }

    /// The arrangement before the last change.
    fn undo(&mut self, cx: &mut Context<Self>) {
        let Some(before) = self.edit.as_mut().and_then(|e| e.undo.pop()) else { return };
        let light = self.layout.light;
        glide_now();
        self.layout = before;
        home_layout_save(self);
        self.after_restore(light, cx);
        self.bar_changed(cx);
        cx.notify();
    }

    /// The strips follow a layout put back whole, and so do the light and the chips.
    fn after_restore(&mut self, light: bool, cx: &mut Context<Self>) {
        let keys = self.edit_keys();
        if let Some(edit) = self.edit.as_mut() {
            edit.keys = keys;
        }
        if light != self.layout.light {
            let on = self.layout.light;
            self.sky.update(cx, |s, cx| s.set_cover_light(on, cx));
        }
        self.reset_rows();
    }

    /// The chips' row is built again when the page unfolds.
    fn set_chips(&mut self, on: bool, cx: &mut Context<Self>) {
        self.change(cx, |layout, _| {
            layout.chips = on;
            None
        });
    }

    fn set_light(&mut self, on: bool, cx: &mut Context<Self>) {
        self.change(cx, |layout, _| {
            layout.light = on;
            None
        });
        self.sky.update(cx, |s, cx| s.set_cover_light(on, cx));
    }

    // --- the drag ---------------------------------------------------------------------------

    fn grab(&mut self, key: String, at: usize, cx: &mut Context<Self>) {
        if let Some(edit) = self.edit.as_mut() {
            edit.drag = Some((key, at));
            cx.notify();
        }
    }

    /// A pen or a finger took the strip in slot `at`, `grab` below its top, at height `y` in the
    /// window over strips whose top is `top`.
    fn touch_grab(&mut self, at: usize, grab: f32, y: f32, top: f32, cx: &mut Context<Self>) {
        let Some(key) = self.edit.as_ref().and_then(|e| e.keys.get(at).cloned()) else { return };
        self.grab(key, at, cx);
        if let Some(edit) = self.edit.as_mut() {
            edit.touch = Some(grab);
        }
        self.held_at(y, top, cx);
    }

    fn touching(&self) -> bool {
        self.edit.as_ref().is_some_and(|e| e.touch.is_some())
    }

    /// The held strip moved: the pointer's height in the window and the strips' top.
    fn held_at(&mut self, y: f32, top: f32, cx: &mut Context<Self>) {
        let scrolled = self.scrolled();
        let Some(edit) = self.edit.as_mut().filter(|e| e.drag.is_some()) else { return };
        edit.held = Some((y, top, scrolled));
        let slot = slot_at(y - top, edit.keys.len());
        if edit.drag.as_ref().is_some_and(|d| d.1 != slot) {
            glide_now();
            if let Some(d) = edit.drag.as_mut() {
                d.1 = slot;
            }
        }
        cx.notify();
    }

    /// How far the page is scrolled down.
    fn scrolled(&self) -> f32 {
        -f32::from(self.list.scroll_px_offset_for_scrollbar().y)
    }

    /// The held strip is let go over the strips: the order it showed is kept.
    fn drop_here(&mut self, cx: &mut Context<Self>) {
        let Some(edit) = self.edit.as_mut() else { return };
        let Some((key, _)) = edit.drag.clone() else { return };
        let order = edit.order();
        edit.drag = None;
        edit.held = None;
        edit.touch = None;
        let moved = order != edit.keys;
        if !moved {
            cx.notify();
            return;
        }
        let keep = self.rankable();
        self.change(cx, |layout, keys| {
            *keys = order;
            layout.order = ranked(keys, &keep, &key);
            Some(key)
        });
    }

    /// The drag went nowhere: the strips glide back.
    fn cancel_drag(&mut self, cx: &mut Context<Self>) {
        if let Some(edit) = self.edit.as_mut() {
            if edit.drag.take().is_some() {
                edit.held = None;
                edit.touch = None;
                glide_now();
                cx.notify();
            }
        }
    }

    /// Called each frame while a strip is held: near the page's top or bottom edge the page
    /// scrolls, faster the nearer, and the slot follows what passes under the pointer.
    pub(super) fn edge_scroll(&mut self, window: &mut Window) {
        let Some((y, top, at)) = self.edit.as_ref().and_then(|e| e.held) else { return };
        let view = self.list.viewport_bounds();
        let (upper, lower) =
            (f32::from(view.top()), f32::from(view.bottom()) - super::super::BAR_H);
        let step = if y < upper + EDGE {
            -MOST_STEP * ((upper + EDGE - y) / EDGE).min(1.)
        } else if y > lower - EDGE {
            MOST_STEP * ((y - (lower - EDGE)) / EDGE).min(1.)
        } else {
            return;
        };
        // Not past the strips' first or last: the page stops where they do.
        let n = self.edit.as_ref().map_or(0, |e| e.keys.len()) as f32;
        let top_then = top - (self.scrolled() - at);
        let bottom_then = top_then + n * (STRIP_H + GAP) - GAP;
        if (step < 0. && top_then >= upper) || (step > 0. && bottom_then <= lower) {
            return;
        }
        self.list.scroll_by(px(step));
        window.request_animation_frame();
        let now = self.scrolled();
        let top_now = top - (now - at);
        let Some(edit) = self.edit.as_mut() else { return };
        let slot = slot_at(y - top_now, edit.keys.len());
        if let Some(d) = edit.drag.as_mut().filter(|d| d.1 != slot) {
            glide_now();
            d.1 = slot;
        }
    }

    // --- what each strip says ---------------------------------------------------------------

    fn strip(&self, key: &str, cx: &App) -> Strip {
        let shown = self.layout.shows(key);
        let thumbs = |items: &mut dyn Iterator<Item = &innertube::BrowseItem>| {
            items.filter_map(|i| i.thumbnail.clone()).take(PEEK).collect::<Vec<_>>()
        };
        if let Some(own) = Own::of(key) {
            let (title, about, mark, covers, round) = match own {
                Own::Shortcuts => {
                    let model = super::super::shortcuts::model(cx);
                    let covers = thumbs(&mut model.read(cx).items.iter());
                    let about = "home.about_shortcuts";
                    (t("home.shortcuts"), about, "DashboardSquare02Icon", covers, false)
                }
                Own::Picks => {
                    let covers = thumbs(&mut self.picks.iter());
                    (t("home.top_picks"), "home.about_picks", "SparklesIcon", covers, false)
                }
                Own::Jump => {
                    let covers = thumbs(&mut self.recents.iter());
                    (
                        t("home.jump_back_in"),
                        "home.about_recent",
                        "ArrowTurnBackwardIcon",
                        covers,
                        false,
                    )
                }
                Own::Artists => {
                    let title = t(if self.lineup_month {
                        "home.your_artists_month"
                    } else {
                        "home.your_artists_week"
                    });
                    let covers = thumbs(&mut self.lineup.iter().map(|p| &p.item));
                    (title, "home.about_familiar", "UserStar01Icon", covers, true)
                }
                Own::Rotation => {
                    let covers = thumbs(&mut self.rotation.iter());
                    (t("home.heavy_rotation"), "home.about_rotation", "RepeatIcon", covers, false)
                }
                Own::Latest => {
                    let covers = thumbs(&mut self.stories.iter());
                    let title = t("home.latest_from_artists");
                    (title, "home.about_latest", "Calendar03Icon", covers, false)
                }
                Own::Hour => {
                    let covers = thumbs(&mut self.hour.iter());
                    (t("home.around_this_hour"), "home.about_hour", "Clock01Icon", covers, false)
                }
            };
            // Shortcuts offers what to pin when empty: it is never "nothing yet".
            let empty = own != Own::Shortcuts && !self.shows_own(own);
            return Strip {
                key: key.to_owned(),
                title,
                about: t(about),
                note: empty.then(|| t("home.nothing_yet")),
                covers,
                round,
                mark,
                shown,
            };
        }
        let (title, covers, round, note) = match self.shelf(key) {
            Some((s, kept)) => {
                let round = super::super::cards::mode(&s.items) == Some("artist");
                let note = kept.then(|| t("home.not_in_feed"));
                (self.shelf_title(s), thumbs(&mut s.items.iter()), round, note)
            }
            None => {
                let title = kind_label(key).unwrap_or_else(|| key.to_owned());
                (title, Vec::new(), false, Some(t("home.not_in_feed")))
            }
        };
        Strip {
            key: key.to_owned(),
            title,
            about: t("home.from_youtube"),
            note,
            covers,
            round,
            mark: "YoutubeIcon",
            shown,
        }
    }

    // --- drawing ----------------------------------------------------------------------------

    /// Edit Home's top: what to do, then the two switches for the page's look.
    pub(super) fn look(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let width = strips_width(window, cx);
        let theme = cx.theme();
        let (muted, border) = (theme.muted_foreground, theme.border);
        let card = theme::extra(cx).card;
        let page = cx.entity().downgrade();
        let toggle = |id: &'static str,
                      title: String,
                      desc: String,
                      on: bool,
                      set: fn(&mut HomePage, bool, &mut Context<HomePage>)| {
            let page = page.clone();
            div()
                .flex()
                .items_center()
                .gap_4()
                .p_4()
                .rounded(theme::radius_xl())
                .border_1()
                .border_color(border)
                .bg(card)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(div().text_sm().font_weight(FontWeight::MEDIUM).child(title))
                        .child(div().mt_1().text_xs().text_color(muted).child(desc)),
                )
                .child(div().flex_none().child(Switch::new(id).checked(on).on_click(
                    move |v, _, cx| {
                        let v = *v;
                        let _ = page.update(cx, |p, cx| set(p, v, cx));
                    },
                )))
        };
        // Side by side while each keeps room for its words, one over the other below that.
        let cols = if width >= 560. { 2 } else { 1 };
        div()
            .px_6()
            .pb_6()
            .child(
                div()
                    .w(px(width))
                    .flex()
                    .flex_col()
                    .gap_4()
                    .child(div().text_sm().text_color(muted).child(t("home.edit_hint")))
                    .child(
                        div()
                            .grid()
                            .grid_cols(cols)
                            .gap_3()
                            .child(toggle(
                                "home-edit-chips",
                                t("home.mood_chips"),
                                t("home.mood_chips_desc"),
                                self.layout.chips,
                                |p, on, cx| p.set_chips(on, cx),
                            ))
                            .child(toggle(
                                "home-edit-light",
                                t("home.artwork_backdrop"),
                                t("home.artwork_backdrop_desc"),
                                self.layout.light,
                                |p, on, cx| p.set_light(on, cx),
                            )),
                    )
                    .child(
                        div()
                            .pt_2()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(muted)
                            .child(t("home.sections").to_uppercase()),
                    ),
            )
            .into_any_element()
    }

    /// Every section as a strip, each placed by hand so a change of order can glide.
    pub(super) fn strips(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(edit) = self.edit.as_ref() else { return div().into_any_element() };
        let w = strips_width(window, cx);
        let order = edit.order();
        let dragged = edit.drag.as_ref().map(|d| d.0.clone());
        let n = order.len();
        let strips: Vec<Strip> = order.iter().map(|k| self.strip(k, cx)).collect();
        let (from_at, since) = GLIDE.with_borrow(|g| (g.from.clone(), g.since));
        let p = match since {
            Some(s) if !motion::still(cx) => {
                (s.elapsed().as_secs_f32() / motion::normal(cx).as_secs_f32()).min(1.)
            }
            _ => 1.,
        };
        if p < 1. {
            window.request_animation_frame();
        } else if since.is_some() {
            GLIDE.with_borrow_mut(|g| g.since = None);
        }
        let e = motion::moving(cx).sample(p);
        // The strips cascade in as Edit Home opens, each a beat after the one above it.
        let opened = self.landed.map(|at| at.elapsed().as_secs_f32());
        let page = cx.entity().downgrade();
        let mut drawn = HashMap::new();
        let mut cells: Vec<AnyElement> = Vec::with_capacity(n);
        for (i, strip) in strips.into_iter().enumerate() {
            let ty = i as f32 * (STRIP_H + GAP);
            let start = since.and_then(|_| from_at.get(&strip.key).copied());
            let y = match start {
                Some(fy) => motion::lerp(fy, ty, e),
                None => ty,
            };
            drawn.insert(strip.key.clone(), y);
            let arrive = match opened {
                Some(s) => {
                    let q = ((s - i.min(16) as f32 * CASCADE) / ARRIVE.as_secs_f32()).clamp(0., 1.);
                    if q < 1. {
                        window.request_animation_frame();
                    }
                    motion::enter(cx).sample(q)
                }
                None => 1.,
            };
            let rise = if motion::still(cx) { 0. } else { RISE * (1. - arrive) };
            let el = if dragged.as_deref() == Some(strip.key.as_str()) {
                slot_mark(w, cx).into_any_element()
            } else {
                live_strip(strip, i, n, w, page.clone(), cx)
            };
            cells.push(
                div()
                    .absolute()
                    .left_0()
                    .top(px(y + rise))
                    .opacity(arrive)
                    .child(el)
                    .into_any_element(),
            );
        }
        GLIDE.with_borrow_mut(|g| g.drawn = drawn);
        // Held by a pen or a finger: the strip follows it, lifted, over the others.
        let lifted = edit.touch.zip(edit.held).zip(dragged.as_ref()).map(|((grab, held), key)| {
            let (y, top, at) = held;
            let top_now = top - (self.scrolled() - at);
            let strip = self.strip(key, cx);
            div().absolute().left_0().top(px(y - top_now - grab)).child(lifted_face(&strip, w, cx))
        });
        let touch = touch_layer(page.clone(), n);
        let (over, dropped, out) = (page.clone(), page.clone(), page);
        div()
            .px_6()
            .child(
                div()
                    .id("home-strips")
                    .relative()
                    .w(px(w))
                    .h(px(n as f32 * (STRIP_H + GAP) - GAP))
                    .on_drag_move(move |ev: &DragMoveEvent<Held>, _, cx| {
                        let (y, top) = (f32::from(ev.event.position.y), f32::from(ev.bounds.top()));
                        let _ = over.update(cx, |p, cx| p.held_at(y, top, cx));
                    })
                    .on_drop(move |_: &Held, _, cx| {
                        let _ = dropped.update(cx, |p, cx| p.drop_here(cx));
                    })
                    // Let go outside the strips: they go back.
                    .on_mouse_up_out(MouseButton::Left, move |_, _, cx| {
                        let _ = out.update(cx, |p, cx| p.cancel_drag(cx));
                    })
                    .children(cells)
                    .children(lifted)
                    .child(touch),
            )
            .into_any_element()
    }

    /// A section on the page, which a right-click on anything but its cards offers to move or
    /// switch off. `top`: the first that draws, a little clear of the chips.
    pub(super) fn section_menu(
        &self,
        key: &str,
        el: AnyElement,
        top: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let wrapped = div()
            .id(SharedString::from(format!("home-section-{key}")))
            .when(top, |d| d.pt_4())
            .child(el);
        // A mood's feed is the chip's: nothing there is arranged.
        if self.selected.is_some() {
            return wrapped.into_any_element();
        }
        let (page, key) = (cx.entity().downgrade(), key.to_owned());
        let (up, down) = (self.neighbour(&key, -1).is_some(), self.neighbour(&key, 1).is_some());
        wrapped
            .context_menu(move |menu: PopupMenu, _, _| {
                let item = |label: &str, mark: &'static str, by: isize, on: bool| {
                    let (page, key) = (page.clone(), key.clone());
                    PopupMenuItem::new(t(label)).icon(Icon::new(Hi(mark))).disabled(!on).on_click(
                        move |_, _, cx| {
                            let _ = page.update(cx, |p, cx| p.nudge(&key, by, cx));
                        },
                    )
                };
                let (hide, edit) = (page.clone(), page.clone());
                let hidden = key.clone();
                menu.item(item("home.move_up", "ArrowUp01Icon", -1, up))
                    .item(item("home.move_down", "ArrowDown01Icon", 1, down))
                    .item(
                        PopupMenuItem::new(t("home.hide_section"))
                            .icon(Icon::new(Hi("ViewOffSlashIcon")))
                            .on_click(move |_, _, cx| {
                                let _ = hide.update(cx, |p, cx| p.hide_on_page(&hidden, cx));
                            }),
                    )
                    .separator()
                    .item(
                        PopupMenuItem::new(t("home.edit_home"))
                            .icon(Icon::new(Hi("DashboardSquareEditIcon")))
                            .on_click(move |_, _, cx| {
                                let _ = edit.update(cx, |p, cx| p.start_edit(cx));
                            }),
                    )
            })
            .into_any_element()
    }

    /// The section drawn next to `key` on the page, `by` one up (-1) or down (1), if any.
    fn neighbour(&self, key: &str, by: isize) -> Option<String> {
        let drawn: Vec<&str> = self
            .rows
            .iter()
            .filter(|r| match r {
                Row::Own(o) => self.shows_own(*o),
                Row::Shelf { .. } => true,
                _ => false,
            })
            .filter_map(row_key)
            .collect();
        let at = drawn.iter().position(|k| *k == key)? as isize + by;
        drawn.get(usize::try_from(at).ok()?).map(|k| (*k).to_owned())
    }

    /// Moves a section on the page past the one drawn next to it, `by` one up or down: the order
    /// as Edit Home lists it, so sections drawing nothing keep their places among the rest.
    fn nudge(&mut self, key: &str, by: isize, cx: &mut Context<Self>) {
        let Some(other) = self.neighbour(key, by) else { return };
        let mut keys = self.edit_keys();
        let Some(from) = keys.iter().position(|k| k == key) else { return };
        let held = keys.remove(from);
        let Some(to) = keys.iter().position(|k| *k == other) else { return };
        keys.insert(if by > 0 { to + 1 } else { to }, held);
        self.layout.order = ranked(&keys, &self.rankable(), key);
        home_layout_save(self);
        self.relayout();
        if let Some(ix) = self.rows.iter().position(|r| row_key(r) == Some(key)) {
            self.list.scroll_to_reveal_item(ix);
        }
        self.walk_ahead(cx);
        cx.notify();
    }

    /// Switches a section off from the page, saying where it went.
    fn hide_on_page(&mut self, key: &str, cx: &mut Context<Self>) {
        let title = self.strip(key, cx).title;
        self.layout.set_shown(key, false);
        home_layout_save(self);
        self.relayout();
        toast::info(cx, tf("home.section_hidden", &[("title", &title)]));
        cx.notify();
    }

    /// Edit Home's button, leading the chips: a round icon beside them, a labelled pill alone
    /// when the chips are switched off (`chipRow` in the web).
    /// Edit Home in the header, beside the bell: filled while editing, when a click finishes.
    pub(super) fn edit_button(&self, cx: &mut Context<Self>) -> AnyElement {
        let editing = self.edit.is_some();
        button("home-edit")
            .map(|b| if editing { b.primary() } else { b.outline() })
            .icon(Icon::new(Hi("DashboardSquareEditIcon")))
            .with_size(px(20. / 0.75))
            .size(px(36.))
            .tooltip(t(if editing { "common.done" } else { "home.edit_home" }))
            .on_click(cx.listener(move |this, _, _, cx| match editing {
                true => this.end_edit(cx),
                false => this.start_edit(cx),
            }))
            .into_any_element()
    }
}

/// `keys` less the ones an order does not keep (`rankable`), but for `moved`.
fn ranked(keys: &[String], keep: &std::collections::HashSet<String>, moved: &str) -> Vec<String> {
    keys.iter().filter(|k| *k == moved || keep.contains(*k)).cloned().collect()
}

/// The key of the section a row draws.
pub(super) fn row_key(r: &Row) -> Option<&str> {
    match r {
        Row::Own(o) => Some(o.key()),
        Row::Shelf { key, .. } => Some(key),
        _ => None,
    }
}

fn home_layout_save(p: &HomePage) {
    limusic_core::home_layout::save(&p.state.db, &p.layout);
}

/// The strips' column: the page's width, less its padding, as every other row of Home takes it.
fn strips_width(window: &mut Window, cx: &App) -> f32 {
    column_width(super::super::detail::page_width(window, cx))
}

/// A page this wide gives the editor its room inside the `px_6` padding, and no less than a
/// strip can still be read in.
fn column_width(page: f32) -> f32 {
    (page - 48.).max(200.)
}

/// Where the held strip would land: its outline in the primary.
fn slot_mark(w: f32, cx: &App) -> Div {
    let primary = cx.theme().primary;
    div()
        .w(px(w))
        .h(px(STRIP_H))
        .rounded(theme::radius_xl())
        .border_2()
        .border_color(primary.opacity(0.45))
        .bg(primary.opacity(0.06))
}

/// A strip on the page: it drags, its switch turns the section on and off, and a right-click
/// moves it to the top or the bottom or one step.
fn live_strip(
    strip: Strip,
    at: usize,
    n: usize,
    w: f32,
    page: gpui::WeakEntity<HomePage>,
    cx: &App,
) -> AnyElement {
    let key = strip.key.clone();
    let shown = strip.shown;
    let switch = {
        let (page, key) = (page.clone(), key.clone());
        Switch::new(SharedString::from(format!("home-strip-on-{key}"))).checked(shown).on_click(
            move |v, _, cx| {
                let v = *v;
                let _ = page.update(cx, |p, cx| p.set_shown(&key, v, cx));
            },
        )
    };
    let hover = if cx.theme().is_dark() { cx.theme().muted.opacity(0.5) } else { cx.theme().muted };
    let held = Held { key: key.clone(), strip: strip.clone(), w };
    let grabbed = page.clone();
    let menu_page = page;
    face(&strip, w, cx)
        .id(SharedString::from(format!("home-strip-{key}")))
        .cursor(CursorStyle::OpenHand)
        .hover(move |s| s.bg(hover))
        .child(div().flex_none().child(switch))
        .on_drag(held, move |h, _, _, cx| {
            let key = h.key.clone();
            let _ = grabbed.update(cx, |p, cx| p.grab(key, at, cx));
            cx.new(|_| Ghost { strip: h.strip.clone(), w: h.w })
        })
        .context_menu(move |menu: PopupMenu, _, _| {
            let go = |label: &str, mark: &'static str, to: usize, on: bool| {
                let (page, key) = (menu_page.clone(), key.clone());
                PopupMenuItem::new(t(label)).icon(Icon::new(Hi(mark))).disabled(!on).on_click(
                    move |_, _, cx| {
                        let _ = page.update(cx, |p, cx| p.move_strip(&key, to, cx));
                    },
                )
            };
            let last = n.saturating_sub(1);
            let (page, key) = (menu_page.clone(), key.clone());
            let (label, mark) = match shown {
                true => ("home.hide_section", "ViewOffSlashIcon"),
                false => ("home.show_on_home", "ViewIcon"),
            };
            menu.item(go("home.move_to_top", "ArrowUpDoubleIcon", 0, at > 0))
                .item(go("home.move_up", "ArrowUp01Icon", at.saturating_sub(1), at > 0))
                .item(go("home.move_down", "ArrowDown01Icon", at + 1, at < last))
                .item(go("home.move_to_bottom", "ArrowDownDoubleIcon", last, at < last))
                .separator()
                .item(PopupMenuItem::new(t(label)).icon(Icon::new(Hi(mark))).on_click(
                    move |_, _, cx| {
                        let _ = page.update(cx, |p, cx| p.set_shown(&key, !shown, cx));
                    },
                ))
        })
        .into_any_element()
}

/// A strip's look: the grip, a few of its section's covers fanned out (or its mark), its name and
/// where it comes from. Switched off, all of it dims but the grip.
fn face(strip: &Strip, w: f32, cx: &App) -> Div {
    let theme = cx.theme();
    let (fg, muted, border) = (theme.foreground, theme.muted_foreground, theme.border);
    let card = Hsla { a: 1., ..theme::extra(cx).card };
    let dim = if strip.shown { 1. } else { 0.45 };
    let about = match &strip.note {
        Some(note) => format!("{} \u{b7} {note}", strip.about),
        None => strip.about.clone(),
    };
    div()
        .w(px(w))
        .h(px(STRIP_H))
        .flex()
        .items_center()
        .gap_3()
        .pl_2()
        .pr_4()
        .rounded(theme::radius_xl())
        .border_1()
        .border_color(border)
        .bg(card)
        .child(
            icon("DragDropVerticalIcon").size(px(18.)).flex_none().text_color(muted.opacity(0.7)),
        )
        .child(div().flex_none().opacity(dim).child(peek(strip, card, cx)))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .opacity(dim)
                .child(
                    div()
                        .truncate()
                        .text_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(if strip.shown { fg } else { muted })
                        .child(strip.title.clone()),
                )
                .child(div().truncate().text_xs().text_color(muted).child(about)),
        )
}

/// Up to four of the section's covers, each over the one before with a ring of the card's colour
/// between them; its mark on a soft square when it holds none.
fn peek(strip: &Strip, ring: Hsla, cx: &App) -> AnyElement {
    let radius = if strip.round { px(PEEK_SIDE / 2.) } else { theme::radius_md() };
    if strip.covers.is_empty() {
        let theme = cx.theme();
        return div()
            .size(px(PEEK_SIDE))
            .rounded(radius)
            .bg(theme.muted)
            .flex()
            .items_center()
            .justify_center()
            .child(icon(strip.mark).size(px(18.)).text_color(theme.muted_foreground))
            .into_any_element();
    }
    let n = strip.covers.len();
    let width = PEEK_SIDE + (n - 1) as f32 * (PEEK_SIDE - OVERLAP);
    div()
        .relative()
        .w(px(width))
        .h(px(PEEK_SIDE))
        .children(
            strip
                .covers
                .iter()
                .enumerate()
                .map(|(i, url)| {
                    let song = SongItem { thumbnail: Some(url.clone()), ..Default::default() };
                    // The first on top: the eye reads the fan from its left.
                    div()
                        .absolute()
                        .top_0()
                        .left(px(i as f32 * (PEEK_SIDE - OVERLAP)))
                        .rounded(radius)
                        .border_2()
                        .border_color(ring)
                        .child(cover(&song, PEEK_SIDE - 4., radius, 120, cx))
                })
                .rev(),
        )
        .into_any_element()
}

/// The strip under the pointer while it is dragged: the same face, lifted.
struct Ghost {
    strip: Strip,
    w: f32,
}

impl Render for Ghost {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().child(lifted_face(&self.strip, self.w, cx))
    }
}

/// A held strip: its face, lifted off the page.
fn lifted_face(strip: &Strip, w: f32, cx: &App) -> Div {
    let primary = cx.theme().primary;
    face(strip, w, cx)
        .border_color(primary.opacity(0.5))
        .shadow_lg()
        .cursor(CursorStyle::ClosedHand)
}

/// Takes a pen's or a finger's drag that starts on the strips (D107): GPUI sends those to
/// `TouchDragEvent` or to the page's scroll, never to `on_drag`. Claimed as the slider claims
/// them, through a hitbox, so a layer over the strips (the bar) keeps its own touches.
fn touch_layer(page: gpui::WeakEntity<HomePage>, n: usize) -> impl IntoElement {
    gpui::canvas(
        |bounds, window, _| window.insert_hitbox(bounds, gpui::HitboxBehavior::Normal),
        move |bounds, hitbox, window, _| {
            let page = page.clone();
            let top = f32::from(bounds.top());
            window.on_mouse_event(move |ev: &gpui::TouchDragEvent, phase, window, cx| {
                if !phase.bubble() {
                    return;
                }
                let y = f32::from(ev.position.y);
                let ours = page.upgrade().is_some_and(|p| p.read(cx).touching());
                match ev.phase {
                    gpui::TouchPhase::Started => {
                        if window.default_prevented() || !hitbox.is_hovered(window) {
                            return;
                        }
                        window.prevent_default();
                        cx.stop_propagation();
                        let from = f32::from(ev.start_position.y) - top;
                        let at = slot_at(from, n);
                        let grab = from - at as f32 * (STRIP_H + GAP);
                        let _ = page.update(cx, |p, cx| p.touch_grab(at, grab, y, top, cx));
                    }
                    _ if !ours => {}
                    gpui::TouchPhase::Moved => {
                        cx.stop_propagation();
                        let _ = page.update(cx, |p, cx| p.held_at(y, top, cx));
                    }
                    gpui::TouchPhase::Ended => {
                        cx.stop_propagation();
                        let _ = page.update(cx, |p, cx| p.drop_here(cx));
                    }
                    gpui::TouchPhase::Cancelled => {
                        cx.stop_propagation();
                        let _ = page.update(cx, |p, cx| p.cancel_drag(cx));
                    }
                }
            });
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

/// Edit Home's bar at the page's foot: how many sections show, all on or off, Undo, Reset and
/// Done. Drawn by `BackToTop`, the shell's view above the hover layer.
pub(super) fn bar(page: &Entity<HomePage>, shown: f32, window: &mut Window, cx: &mut App) -> Div {
    let p = page.read(cx);
    let Some(edit) = p.edit.as_ref() else { return div() };
    let on = edit.keys.iter().filter(|k| p.layout.shows(k)).count();
    let total = edit.keys.len();
    let (can_undo, default) = (!edit.undo.is_empty(), p.layout.is_default());
    let theme = cx.theme();
    let (fg, muted, border) = (theme.foreground, theme.muted_foreground, theme.border);
    let fill = Hsla { a: 1., ..theme::extra(cx).card };
    let weak = page.downgrade();
    let run = move |f: fn(&mut HomePage, &mut Context<HomePage>)| {
        let weak = weak.clone();
        move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| {
            let _ = weak.update(cx, |p, cx| f(p, cx));
        }
    };
    let ghost = super::super::widgets::ghost(fg, cx);
    let rule = || div().mx_1().h_5().w(px(1.)).flex_none().bg(border);
    let all_on = on == total;
    let row = div()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_center()
        .gap_1()
        .child(div().px_2().text_sm().whitespace_nowrap().text_color(muted).child(tf(
            "home.sections_shown",
            &[("shown", &on.to_string()), ("total", &total.to_string())],
        )))
        .child(
            button("home-edit-all")
                .custom(ghost.clone())
                .px_3()
                .label(t(if all_on { "home.turn_all_off" } else { "home.turn_all_on" }))
                .on_click(match all_on {
                    true => run(|p, cx| p.show_all(false, cx)),
                    false => run(|p, cx| p.show_all(true, cx)),
                }),
        )
        .child(rule())
        .child(
            icon_button(
                "home-edit-undo",
                "Undo02Icon",
                16.,
                t("home.undo_change"),
                fg,
                cx,
                run(|p, cx| p.undo(cx)),
            )
            .size(px(36.))
            .disabled(!can_undo)
            .when(!can_undo, |b| b.cursor_default()),
        )
        .child(
            button("home-edit-reset")
                .custom(ghost)
                .px_3()
                .icon(Icon::new(Hi("Refresh01Icon")))
                .label(t("common.reset"))
                .tooltip(t("home.reset_desc"))
                .disabled(default)
                .when(default, |b| b.cursor_default())
                .on_click(run(|p, cx| p.reset(cx))),
        )
        .child(
            button("home-edit-done")
                .primary()
                .px_4()
                .ml_1()
                .icon(Icon::new(Hi("Tick02Icon")))
                .label(t("common.done"))
                .on_click(run(|p, cx| p.end_edit(cx))),
        );
    // Centred by a flex row, not a half-width shift (#75); it rises as it fades in, as the
    // selection bar does. The row is held to the strips' column so the bar centres where the
    // page does and the side panels, which float over the page's right, leave it clear.
    div()
        .absolute()
        .left_0()
        .right_0()
        .bottom(px(16. + super::super::foot(cx) - 16. * (1. - shown)))
        .px_6()
        .flex()
        .opacity(shown)
        .child(
            div().w(px(strips_width(window, cx))).flex().justify_center().child(
                div()
                    .id("home-edit-bar")
                    .occlude()
                    .max_w(px(704.))
                    .rounded(theme::radius_2xl())
                    .border_1()
                    .border_color(border)
                    .bg(fill)
                    .shadow_lg()
                    .p_2()
                    .text_color(fg)
                    .child(row),
            ),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_held_strip_lands_in_the_slot_under_it_and_the_gaps_lead_into_the_next() {
        assert_eq!(slot_at(-30., 5), 0);
        assert_eq!(slot_at(STRIP_H / 2., 5), 0);
        assert_eq!(slot_at(STRIP_H + GAP / 2., 5), 1);
        assert_eq!(slot_at(STRIP_H + GAP / 2. - 1., 5), 0);
        assert_eq!(slot_at(10_000., 5), 4);
    }

    #[test]
    fn an_order_ranks_a_shelf_kept_from_an_earlier_feed_only_once_it_is_moved() {
        let keys = ["@shortcuts", "old", "trending", "older"].map(String::from).to_vec();
        let keep = ["@shortcuts", "trending"].map(String::from).into_iter().collect();
        assert_eq!(ranked(&keys, &keep, "trending"), ["@shortcuts", "trending"]);
        assert_eq!(ranked(&keys, &keep, "old"), ["@shortcuts", "old", "trending"]);
    }

    #[test]
    fn the_column_follows_the_page_whatever_its_width() {
        assert_eq!(column_width(1838.), 1790.);
        assert_eq!(column_width(640.), 592.);
        assert_eq!(column_width(240.), 200.);
    }

    #[test]
    fn the_strips_show_a_drag_where_it_would_land() {
        let keys = ["a", "b", "c", "d"].map(String::from).to_vec();
        let mut edit =
            Edit { keys, drag: None, held: None, touch: None, undo: Vec::new(), last: None };
        edit.drag = Some(("a".into(), 2));
        assert_eq!(edit.order(), ["b", "c", "a", "d"]);
        edit.drag = Some(("d".into(), 0));
        assert_eq!(edit.order(), ["d", "a", "b", "c"]);
    }
}
