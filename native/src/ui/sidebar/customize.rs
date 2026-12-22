//! Customize sidebar (D137): what the sidebar shows, and in what order. The links and the
//! library's parts are two lists of rows, each dragged into place and switched on or off; the
//! sidebar's buttons are switches; the cards hidden one by one wait at the foot to be shown again.
//! Every change is kept and drawn at once, in the sidebar itself: the dialog barely dims the window
//! behind it, so the sidebar is its own preview.

use std::collections::HashMap;
use std::time::Instant;

use gpui::{
    div, prelude::*, px, AnyElement, App, Context, CursorStyle, Div, DragMoveEvent, Entity,
    FontWeight, MouseButton, SharedString, Subscription, WeakEntity, Window,
};
use gpui_component::button::ButtonVariants as _;
use gpui_component::menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem};
use gpui_component::switch::Switch;
use gpui_component::tooltip::Tooltip;
use gpui_component::{ActiveTheme as _, Disableable as _, Icon, Sizable as _, WindowExt as _};
use innertube::{BrowseItem, SongItem};

use super::super::tracks::Hi;
use super::super::widgets::{button, cover, ghost, icon};
use super::super::{motion, widgets};
use super::layout::{Layout, Link, TOOLS};
use super::{byline, pin_in, Sidebar};
use crate::i18n::{t, tf};
use crate::theme;

const ROW_H: f32 = 44.;
/// The grip's column, from the row's left edge: where a pen or a finger picks a row up. Anywhere
/// else on the row its drag scrolls the dialog.
const GRIP_W: f32 = 36.;
/// The dialog's width with its two lists side by side, and with one over the other.
const WIDE: f32 = 640.;
const SLIM: f32 = 400.;
/// How much of a dialog's usual dim falls on the window: the sidebar behind is the preview.
const DIM: f32 = 0.35;

pub(in crate::ui) fn open(sidebar: Entity<Sidebar>, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| Customize {
        _sub: cx.observe(&sidebar, |_, _, cx| cx.notify()),
        sidebar,
        lists: Default::default(),
    });
    window.open_dialog(cx, move |dialog, window, cx| {
        let wide = is_wide(window);
        widgets::dialog(dialog, window, cx)
            .title(
                div()
                    .font_family(theme::heading())
                    .text_base()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(t("sidebar.customize")),
            )
            .w(px(if wide { WIDE } else { SLIM }))
            .overlay_dim(DIM)
            .child(view.clone())
    });
}

fn is_wide(window: &Window) -> bool {
    f32::from(window.viewport_size().width) >= WIDE + 64.
}

/// The two lists that keep an order.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Which {
    Links,
    Parts,
}

/// What a row says.
#[derive(Clone)]
struct Face {
    key: &'static str,
    icon: &'static str,
    label: String,
    on: bool,
}

fn faces(which: Which, l: &Layout) -> Vec<Face> {
    let face = |key, icon, label| Face { key, icon, label, on: l.shows(key) };
    match which {
        Which::Links => {
            l.links().into_iter().map(|i| face(i.key(), i.icon(), t(i.label()))).collect()
        }
        Which::Parts => l.parts().into_iter().map(|p| face(p.key(), p.icon(), p.label())).collect(),
    }
}

/// A list's state while its rows move.
#[derive(Default)]
struct List {
    held: Option<Held>,
    /// The rows' glide: where each was drawn last, where each set off from when the order last
    /// changed, and when.
    drawn: HashMap<&'static str, f32>,
    from: HashMap<&'static str, f32>,
    since: Option<Instant>,
}

/// A row a drag holds, and the slot it would land in.
struct Held {
    key: &'static str,
    slot: usize,
    /// Held by a pen or a finger: how far below the row's top, and the pointer's height in the
    /// list. The row is drawn under it, as GPUI draws a dragged view for the mouse only.
    touch: Option<(f32, f32)>,
}

impl List {
    fn glide(&mut self) {
        self.from = self.drawn.clone();
        self.since = Some(Instant::now());
    }
}

/// `rows` with the one named `key` in slot `to`.
fn moved<T>(mut rows: Vec<T>, name: impl Fn(&T) -> &'static str, key: &str, to: usize) -> Vec<T> {
    if let Some(at) = rows.iter().position(|r| name(r) == key) {
        let row = rows.remove(at);
        rows.insert(to.min(rows.len()), row);
    }
    rows
}

/// The slot under a height `y` in a list of `n` rows.
fn slot_at(y: f32, n: usize) -> usize {
    ((y / ROW_H).floor().max(0.) as usize).min(n.saturating_sub(1))
}

struct Customize {
    sidebar: Entity<Sidebar>,
    lists: [List; 2],
    _sub: Subscription,
}

/// What a mouse drag carries.
#[derive(Clone)]
struct Dragged {
    which: Which,
    face: Face,
    w: f32,
}

impl Customize {
    fn change(&self, f: impl FnOnce(&mut Layout), cx: &mut Context<Self>) {
        self.sidebar.update(cx, |s, cx| s.arrange(f, cx));
    }

    fn rows(&self, which: Which, cx: &App) -> Vec<Face> {
        faces(which, &self.sidebar.read(cx).arranged)
    }

    fn move_to(&mut self, which: Which, key: &'static str, to: usize, cx: &mut Context<Self>) {
        self.lists[which as usize].glide();
        let rows = moved(self.rows(which, cx), |f| f.key, key, to);
        let keys: Vec<&'static str> = rows.iter().map(|f| f.key).collect();
        self.change(|l| l.set_order(&keys), cx);
        cx.notify();
    }

    fn grab(&mut self, which: Which, key: &'static str, slot: usize, touch: Option<(f32, f32)>) {
        self.lists[which as usize].held = Some(Held { key, slot, touch });
    }

    /// The pointer holding a row is at height `y` in its list.
    fn hold_at(&mut self, which: Which, y: f32, cx: &mut Context<Self>) {
        let n = self.rows(which, cx).len();
        let list = &mut self.lists[which as usize];
        let Some(held) = list.held.as_mut() else { return };
        let slot = slot_at(y, n);
        let new = slot != held.slot;
        held.slot = slot;
        if let Some((_, at)) = held.touch.as_mut() {
            *at = y;
        }
        if new {
            list.glide();
        }
        cx.notify();
    }

    /// The held row is let go, wherever the pointer is: the order it showed is kept.
    fn let_go(&mut self, which: Which, cx: &mut Context<Self>) {
        let Some(held) = self.lists[which as usize].held.take() else { return };
        self.move_to(which, held.key, held.slot, cx);
    }

    /// The system took a pen's or a finger's drag back: the rows go back too.
    fn cancel(&mut self, which: Which, cx: &mut Context<Self>) {
        let list = &mut self.lists[which as usize];
        if list.held.take().is_some() {
            list.glide();
            cx.notify();
        }
    }

    /// The rows of one list, each placed by hand so a change of order can glide.
    fn list(
        &mut self,
        which: Which,
        w: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let rows = self.rows(which, cx);
        let n = rows.len();
        let list = &mut self.lists[which as usize];
        let rows = match &list.held {
            Some(h) => moved(rows, |f| f.key, h.key, h.slot),
            None => rows,
        };
        let p = match list.since {
            Some(at) if !motion::still(cx) => {
                (at.elapsed().as_secs_f32() / motion::normal(cx).as_secs_f32()).min(1.)
            }
            _ => 1.,
        };
        if p < 1. {
            window.request_animation_frame();
        } else {
            list.since = None;
            list.from.clear();
        }
        let e = motion::moving(cx).sample(p);
        let held = list.held.as_ref().map(|h| h.key);
        let lifted = list.held.as_ref().and_then(|h| h.touch).and_then(|(grab, y)| {
            let face = rows.iter().find(|f| Some(f.key) == held)?;
            Some(div().absolute().left_0().top(px(y - grab)).child(lifted(face, w, cx)))
        });
        let me = cx.entity().downgrade();
        let mut cells = Vec::with_capacity(n);
        for (i, face) in rows.into_iter().enumerate() {
            let to = i as f32 * ROW_H;
            let y = list.from.get(face.key).map_or(to, |from| motion::lerp(*from, to, e));
            list.drawn.insert(face.key, y);
            let el = if held == Some(face.key) {
                landing(cx).into_any_element()
            } else {
                live(which, face, i, n, w, me.clone(), cx)
            };
            cells.push(div().absolute().left_0().right_0().top(px(y)).child(el));
        }
        let (over, dropped, out) = (me.clone(), me.clone(), me.clone());
        div()
            .id(("sidebar-list", which as usize))
            .relative()
            .h(px(n as f32 * ROW_H))
            .on_drag_move(move |ev: &DragMoveEvent<Dragged>, _, cx| {
                if ev.drag(cx).which == which {
                    let y = f32::from(ev.event.position.y - ev.bounds.top());
                    let _ = over.update(cx, |s, cx| s.hold_at(which, y, cx));
                }
            })
            .on_drop(move |_: &Dragged, _, cx| {
                let _ = dropped.update(cx, |s, cx| s.let_go(which, cx));
            })
            .on_mouse_up_out(MouseButton::Left, move |_, _, cx| {
                let _ = out.update(cx, |s, cx| s.let_go(which, cx));
            })
            .children(cells)
            .children(lifted)
            .child(touch_layer(which, n, me))
            .into_any_element()
    }

    /// The sidebar's buttons, a switch each.
    fn tools(&self, cols: u16, cx: &mut Context<Self>) -> Div {
        let shown = &self.sidebar.read(cx).arranged;
        let on: Vec<bool> = TOOLS.iter().map(|(key, ..)| shown.shows(key)).collect();
        let me = cx.entity().downgrade();
        div().grid().grid_cols(cols).gap_x_4().children(TOOLS.iter().zip(on).map(
            |(&(key, icon, label), on)| {
                let face = Face { key, icon, label: t(label), on };
                face_el(&face, cx).pl_3().child(switch(&face, me.clone()))
            },
        ))
    }

    /// The cards hidden one by one, each with its way back.
    fn cards(&self, cx: &mut Context<Self>) -> Option<Div> {
        let s = self.sidebar.read(cx);
        // As the library names them now, so a renamed playlist shows its new name.
        let lib = s.models.library.read(cx);
        let cards: Vec<BrowseItem> =
            s.hidden.iter().map(|h| pin_in(lib, h).0.unwrap_or(h).clone()).collect();
        if cards.is_empty() {
            return None;
        }
        let muted = cx.theme().muted_foreground;
        let rows = cards.into_iter().enumerate().map(|(i, card)| {
            let radius = if card.kind == "artist" { px(16.) } else { theme::radius_md() };
            let song = SongItem { thumbnail: card.thumbnail.clone(), ..Default::default() };
            let id = card.id.clone();
            div()
                .h(px(48.))
                .pl_3()
                .pr_2()
                .flex()
                .items_center()
                .gap_3()
                .child(div().flex_none().child(cover(&song, 32., radius, 96, cx)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(div().truncate().text_sm().child(card.title.clone()))
                        .children(
                            byline(&card)
                                .map(|b| div().truncate().text_xs().text_color(muted).child(b)),
                        ),
                )
                .child(
                    button(("sidebar-show", i))
                        .outline()
                        .small()
                        .flex_none()
                        .label(t("sidebar.show"))
                        .accessibility_label(tf("sidebar.show_named", &[("name", &card.title)]))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.sidebar.update(cx, |s, cx| s.show_card(&id, cx));
                        })),
                )
        });
        Some(div().children(rows))
    }
}

/// A group's name over its card.
fn group(label: String, body: impl IntoElement, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .min_w_0()
        .flex()
        .flex_col()
        .gap_2()
        .child(
            div()
                .px_1()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.muted_foreground)
                .child(label.to_uppercase()),
        )
        .child(
            div()
                .rounded(theme::radius_xl())
                .border_1()
                .border_color(theme.border)
                .bg(theme::extra(cx).card)
                .child(body),
        )
}

/// Where the held row would land.
fn landing(cx: &App) -> Div {
    let primary = cx.theme().primary;
    div().h(px(ROW_H)).p_1().child(
        div()
            .size_full()
            .rounded(theme::radius_lg())
            .border_1()
            .border_color(primary.opacity(0.45))
            .bg(primary.opacity(0.06)),
    )
}

/// A row's look: its icon and name, dimmed while it is switched off.
fn face_el(face: &Face, cx: &App) -> Div {
    let theme = cx.theme();
    let colour = if face.on { theme.foreground } else { theme.muted_foreground.opacity(0.7) };
    div()
        .h(px(ROW_H))
        .pr_3()
        .flex()
        .items_center()
        .gap_3()
        .child(icon(face.icon).size(px(18.)).flex_none().text_color(colour))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_sm()
                .font_weight(FontWeight::MEDIUM)
                .text_color(colour)
                .child(face.label.clone()),
        )
}

/// A list's row: `face_el` after its grip.
fn strip(face: &Face, cx: &App) -> Div {
    let grip = cx.theme().muted_foreground.opacity(0.6);
    div()
        .flex()
        .items_center()
        .child(
            div()
                .w(px(GRIP_W))
                .flex_none()
                .flex()
                .justify_center()
                .child(icon("DragDropVerticalIcon").size_4().text_color(grip)),
        )
        .child(face_el(face, cx).flex_1().min_w_0())
}

/// The row under the pointer while it is dragged: the same, lifted off the list.
fn lifted(face: &Face, w: f32, cx: &App) -> Div {
    let theme = cx.theme();
    strip(face, cx)
        .w(px(w))
        .rounded(theme::radius_lg())
        .border_1()
        .border_color(theme.primary.opacity(0.5))
        .bg(theme.popover)
        .shadow_lg()
        .cursor(CursorStyle::ClosedHand)
}

struct Ghost(Dragged);

impl Render for Ghost {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().child(lifted(&self.0.face, self.0.w, cx))
    }
}

fn switch(face: &Face, view: WeakEntity<Customize>) -> Div {
    let key = face.key;
    div().flex_none().child(
        Switch::new(SharedString::from(format!("sidebar-on-{key}")))
            .checked(face.on)
            .small()
            .on_change(move |on, _, cx| {
                let on = *on;
                let _ = view.update(cx, |s, cx| s.change(|l| l.set_shown(key, on), cx));
            }),
    )
}

/// A row on a list: dragged by mouse, or moved from its right-click menu, with its switch.
/// Settings always shows, and says why.
fn live(
    which: Which,
    face: Face,
    at: usize,
    n: usize,
    w: f32,
    view: WeakEntity<Customize>,
    cx: &App,
) -> AnyElement {
    let key = face.key;
    let end = if which == Which::Links && key == Link::Settings.key() {
        div()
            .id("sidebar-settings-stays")
            .w(px(28.))
            .flex_none()
            .flex()
            .justify_center()
            .child(icon("SquareLock02Icon").size_4().text_color(cx.theme().muted_foreground))
            .tooltip(|window, cx| Tooltip::new(t("sidebar.settings_stays")).build(window, cx))
            .into_any_element()
    } else {
        switch(&face, view.clone()).into_any_element()
    };
    let (grabbed, menu) = (view.clone(), view);
    let wash = cx.theme().muted.opacity(0.5);
    strip(&face, cx)
        .id(SharedString::from(format!("sidebar-row-{key}")))
        .pr_3()
        .rounded(theme::radius_xl())
        .cursor(CursorStyle::OpenHand)
        .hover(move |s| s.bg(wash))
        .child(end)
        .on_drag(Dragged { which, face, w }, move |d, _, _, cx| {
            let _ = grabbed.update(cx, |s, cx| {
                s.grab(which, key, at, None);
                cx.notify();
            });
            cx.new(|_| Ghost(d.clone()))
        })
        .context_menu(move |m: PopupMenu, _, _| {
            let go = |label: &str, mark: &'static str, to: usize, ok: bool| {
                let view = menu.clone();
                PopupMenuItem::new(t(label)).icon(Icon::new(Hi(mark))).disabled(!ok).on_click(
                    move |_, _, cx| {
                        let _ = view.update(cx, |s, cx| s.move_to(which, key, to, cx));
                    },
                )
            };
            let last = n.saturating_sub(1);
            m.item(go("home.move_to_top", "ArrowUpDoubleIcon", 0, at > 0))
                .item(go("home.move_up", "ArrowUp01Icon", at.saturating_sub(1), at > 0))
                .item(go("home.move_down", "ArrowDown01Icon", at + 1, at < last))
                .item(go("home.move_to_bottom", "ArrowDownDoubleIcon", last, at < last))
        })
        .into_any_element()
}

/// Takes a pen's or a finger's drag that starts on a row's grip (D107, SCREENS rule 20): GPUI
/// sends those to `TouchDragEvent` or to the dialog's scroll, never to `on_drag`.
fn touch_layer(which: Which, n: usize, view: WeakEntity<Customize>) -> impl IntoElement {
    gpui::canvas(
        |bounds, window, _| window.insert_hitbox(bounds, gpui::HitboxBehavior::Normal),
        move |bounds, hitbox, window, _| {
            window.on_mouse_event(move |ev: &gpui::TouchDragEvent, phase, window, cx| {
                if !phase.bubble() {
                    return;
                }
                let y = f32::from(ev.position.y - bounds.top());
                if ev.phase == gpui::TouchPhase::Started {
                    let start = ev.start_position - bounds.origin;
                    if window.default_prevented()
                        || !hitbox.is_hovered(window)
                        || f32::from(start.x) >= GRIP_W
                    {
                        return;
                    }
                    window.prevent_default();
                    cx.stop_propagation();
                    let _ = view.update(cx, |s, cx| {
                        let from = f32::from(start.y);
                        let at = slot_at(from, n);
                        let Some(key) = s.rows(which, cx).get(at).map(|f| f.key) else { return };
                        s.grab(which, key, at, Some((from - at as f32 * ROW_H, y)));
                        s.hold_at(which, y, cx);
                    });
                    return;
                }
                let ours = view.upgrade().is_some_and(|v| {
                    let held = v.read(cx).lists[which as usize].held.as_ref();
                    held.is_some_and(|h| h.touch.is_some())
                });
                if !ours {
                    return;
                }
                cx.stop_propagation();
                let _ = view.update(cx, |s, cx| match ev.phase {
                    gpui::TouchPhase::Moved => s.hold_at(which, y, cx),
                    gpui::TouchPhase::Ended => s.let_go(which, cx),
                    _ => s.cancel(which, cx),
                });
            });
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

impl Render for Customize {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let wide = is_wide(window);
        let cols = if wide { 2 } else { 1 };
        // A list's width: the dialog less its padding, the gap between two and a card's border.
        let w = if wide { (WIDE - 32. - 16.) / 2. - 2. } else { SLIM - 32. - 2. };
        let links = self.list(Which::Links, w, window, cx);
        let parts = self.list(Which::Parts, w, window, cx);
        let tools = self.tools(cols, cx);
        let cards = self.cards(cx);
        let muted = cx.theme().muted_foreground;
        let as_it_comes = self.sidebar.read(cx).arranged == Layout::default();
        let note = |key: &str| div().text_xs().text_color(muted).child(t(key));
        let hidden = match cards {
            Some(cards) => {
                group(t("sidebar.hidden_cards"), cards, cx).child(note("sidebar.hidden_cards_hint"))
            }
            None => note("sidebar.hidden_cards_hint"),
        };
        let body = div()
            .flex()
            .flex_col()
            .gap_5()
            .child(div().text_sm().text_color(muted).child(t("sidebar.customize_hint")))
            .child(
                div()
                    .grid()
                    .grid_cols(cols)
                    .gap_4()
                    .child(group(t("sidebar.links"), links, cx))
                    .child(group(t("sidebar.your_library"), parts, cx)),
            )
            .child(group(t("sidebar.buttons"), tools, cx))
            .child(hidden);
        let foot = div()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                button("sidebar-reset")
                    .custom(ghost(muted, cx))
                    .flex_none()
                    .h(px(36.))
                    .px_3()
                    .icon(Icon::new(Hi("ArrowTurnBackwardIcon")))
                    .label(t("common.reset"))
                    .tooltip(t("sidebar.reset_hint"))
                    .disabled(as_it_comes)
                    .when(as_it_comes, |b| b.cursor_default())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.lists.iter_mut().for_each(List::glide);
                        this.change(|l| *l = Layout::default(), cx);
                    })),
            )
            .child(
                button("sidebar-done")
                    .primary()
                    .flex_none()
                    .h(px(36.))
                    .px_4()
                    .label(t("common.done"))
                    .on_click(|_, window, cx| window.close_dialog(cx)),
            );
        // The title and the dialog's own padding take the rest of the window's height.
        let room = f32::from(window.viewport_size().height) - 120.;
        div()
            .max_h(px(room))
            .flex()
            .flex_col()
            .gap_4()
            .child(div().id("sidebar-customize").flex_1().min_h_0().overflow_y_scroll().child(body))
            .child(foot)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_held_row_lands_in_the_slot_under_it() {
        assert_eq!(slot_at(-30., 6), 0);
        assert_eq!(slot_at(ROW_H * 1.5, 6), 1);
        assert_eq!(slot_at(9_000., 6), 5);
        assert_eq!(moved(vec!["a", "b", "c"], |k| *k, "a", 2), ["b", "c", "a"]);
        assert_eq!(moved(vec!["a", "b", "c"], |k| *k, "c", 0), ["c", "a", "b"]);
        assert_eq!(moved(vec!["a", "b"], |k| *k, "z", 0), ["a", "b"]);
    }

    /// A switch or a row whose name is missing from the catalog would show its key.
    #[test]
    fn everything_offered_has_a_name() {
        let l = Layout::default();
        let rows = faces(Which::Links, &l).into_iter().chain(faces(Which::Parts, &l));
        for f in rows {
            assert!(!f.label.contains('.'), "{}", f.label);
        }
        for (_, _, label) in TOOLS {
            assert_ne!(t(label), label);
        }
    }
}
