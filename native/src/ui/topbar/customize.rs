//! Customize layout's Top bar tab (D157): a copy of the bar, whose icons are dragged along it, off
//! it, or onto it from what can be added under it. A click on one shows what can be done with it.
//! The bar itself, behind the dialog, changes with every step.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gpui::{
    canvas, div, img, prelude::*, px, AnyElement, App, Bounds, Context, CursorStyle, Div,
    DragMoveEvent, FontWeight, Hsla, MouseButton, Pixels, Point, SharedString, Subscription,
    TouchDragEvent, TouchPhase, WeakEntity, Window,
};
use gpui_base::ElementExt as _;
use gpui_component::button::ButtonVariants as _;
use gpui_component::switch::Switch;
use gpui_component::tooltip::Tooltip;
use gpui_component::{ActiveTheme as _, Disableable as _, Sizable as _};

use super::super::customize::{group, inner_width, Glide, Tab};
use super::super::widgets::{danger_icon, icon, icon_button};
use super::layout::{Bar, Item, Side};
use super::{arrange, on};
use crate::i18n::{t, tf};
use crate::theme;

/// The copy of the bar: its height, its padding, an icon's and a divider's width while there is
/// room, and what the search field in the middle keeps at least.
const BAR_H: f32 = 52.;
const PAD: f32 = 8.;
const TILE: f32 = 36.;
const RULE: f32 = 14.;
const MIDDLE: f32 = 44.;
/// How far outside the bar the pointer still holds an icon on it.
const REACH: f32 = 24.;
const ROW_H: f32 = 44.;

/// Where a bar's icons go in a copy `w` px wide, `(item, x, width)` from the left, and the middle.
struct Spots {
    items: Vec<(Item, f32, f32)>,
    middle: (f32, f32),
}

fn spots(bar: &Bar, w: f32) -> Spots {
    let (left, right) = (bar.side(Side::Left), bar.side(Side::Right));
    let rules = left.iter().chain(right).filter(|i| i.is_divider()).count() as f32;
    let icons = (left.len() + right.len()) as f32 - rules;
    let tile = ((w - 2. * PAD - MIDDLE - rules * RULE) / icons.max(1.)).min(TILE);
    let wide = |i: Item| if i.is_divider() { RULE } else { tile };
    let mut items = Vec::with_capacity(left.len() + right.len());
    let mut x = PAD;
    for &item in left {
        items.push((item, x, wide(item)));
        x += wide(item);
    }
    let end = x;
    x = w - PAD - right.iter().map(|i| wide(*i)).sum::<f32>();
    let start = x;
    for &item in right {
        items.push((item, x, wide(item)));
        x += wide(item);
    }
    Spots { items, middle: (end, start) }
}

/// The place `x` px into the copy is over, in `bar` without the icon that is held.
fn slot_at(bar: &Bar, w: f32, x: f32) -> (Side, usize) {
    let Spots { items, middle } = spots(bar, w);
    let before = |items: &[(Item, f32, f32)]| {
        items.iter().filter(|(_, left, wide)| left + wide / 2. < x).count()
    };
    let (left, right) = items.split_at(bar.side(Side::Left).len());
    if x < (middle.0 + middle.1) / 2. {
        (Side::Left, before(left))
    } else {
        (Side::Right, before(right))
    }
}

/// An icon a drag holds.
struct Held {
    item: Item,
    /// Where on the bar it would land; off the bar it comes off.
    over: Option<(Side, usize)>,
    /// Held by a pen or a finger: where that is, as GPUI draws a dragged view for the mouse only,
    /// and whether it went anywhere.
    touch: Option<(Point<Pixels>, bool)>,
}

/// What a mouse drag carries.
#[derive(Clone)]
struct Carry(Item);

type Place = Rc<Cell<Bounds<Pixels>>>;

pub(in crate::ui) struct Editor {
    /// The icon whose options show.
    picked: Option<Item>,
    held: Option<Held>,
    glide: Glide,
    /// Where the last frame drew the whole tab, the copy of the bar, and each icon and row.
    at: Place,
    bar_at: Place,
    rows: Rc<RefCell<Vec<(Item, Bounds<Pixels>)>>>,
    _sub: Subscription,
}

impl Editor {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Editor {
            picked: None,
            held: None,
            glide: Glide::default(),
            at: Default::default(),
            bar_at: Default::default(),
            rows: Default::default(),
            _sub: cx.observe_global::<Bar>(|_, cx| cx.notify()),
        }
    }

    pub fn reset(&mut self, cx: &mut Context<Self>) {
        self.picked = None;
        self.change(|bar| *bar = Bar::default(), cx);
    }

    fn change(&mut self, f: impl FnOnce(&mut Bar), cx: &mut Context<Self>) {
        self.glide.start();
        arrange(f, cx);
        cx.notify();
    }

    fn add(&mut self, item: Item, cx: &mut Context<Self>) {
        self.picked = Some(item);
        self.change(|bar| bar.add(item), cx);
    }

    fn remove(&mut self, item: Item, cx: &mut Context<Self>) {
        self.picked = None;
        self.change(|bar| bar.remove(item), cx);
    }

    /// Show an icon's options, or put them away.
    fn pick(&mut self, item: Item, cx: &mut Context<Self>) {
        self.picked = (self.picked != Some(item)).then_some(item);
        cx.notify();
    }

    fn grab(&mut self, item: Item, touch: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        let over = cx.global::<Bar>().find(item);
        self.held = Some(Held { item, over, touch: touch.map(|p| (p, false)) });
        cx.notify();
    }

    /// The pointer holding an icon is at `p` in the window.
    fn hold_at(&mut self, p: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(held) = self.held.as_mut() else { return };
        let mut rest = cx.global::<Bar>().clone();
        rest.take(held.item);
        let at = self.bar_at.get();
        let near = at.dilate(px(REACH)).contains(&p);
        let over =
            near.then(|| slot_at(&rest, f32::from(at.size.width), f32::from(p.x - at.origin.x)));
        // The account cannot come off: it waits where it was last over the bar.
        let over = over.or(held.over.filter(|_| held.item == Item::Account));
        if let Some((at, moved)) = held.touch.as_mut() {
            (*at, *moved) = (p, true);
        }
        if held.over != over {
            held.over = over;
            self.glide.start();
        }
        cx.notify();
    }

    /// The held icon is let go, wherever the pointer is: what the copy showed is kept.
    fn let_go(&mut self, cx: &mut Context<Self>) {
        let Some(Held { item, over, touch }) = self.held.take() else { return };
        // A pen or a finger that went nowhere: a tap.
        if matches!(touch, Some((_, false))) {
            match cx.global::<Bar>().has(item) {
                true => self.pick(item, cx),
                false => self.add(item, cx),
            }
            return;
        }
        match over {
            Some((side, at)) => {
                self.picked = Some(item);
                self.change(|bar| bar.put(item, side, at), cx);
            }
            None => self.remove(item, cx),
        }
    }

    /// The system took a pen's or a finger's drag back: the icon goes back too.
    fn cancel(&mut self, cx: &mut Context<Self>) {
        if self.held.take().is_some() {
            self.glide.start();
            cx.notify();
        }
    }

    /// The copy of the bar, with the held icon where it would land.
    fn copy(&mut self, w: f32, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let mut bar = cx.global::<Bar>().clone();
        let held = self.held.as_ref().map(|h| h.item);
        if let Some(h) = &self.held {
            bar.take(h.item);
            if let Some((side, at)) = h.over {
                bar.put(h.item, side, at);
            }
        }
        let e = self.glide.step(window, cx);
        let Spots { items, middle } = spots(&bar, w);
        let theme = cx.theme();
        let (border, fill) = (theme.border, theme.title_bar);
        let mut cells = Vec::with_capacity(items.len() + 1);
        if bar.has(Item::Search) {
            let (x0, x1) = (middle.0 + 6., middle.1 - 6.);
            let field = self.search(x1 - x0, held == Some(Item::Search), cx);
            cells.push(div().absolute().left(px(x0)).top(px((BAR_H - 32.) / 2.)).child(field));
        }
        for (item, x, wide) in items {
            let x = self.glide.place(item.key(), x, e);
            let el = if held == Some(item) {
                landing(cx).w(px(wide)).into_any_element()
            } else {
                self.tile(item, wide, cx)
            };
            cells.push(div().absolute().left(px(x)).top(px((BAR_H - TILE) / 2.)).child(el));
        }
        let at = self.bar_at.clone();
        div()
            .relative()
            .w(px(w))
            .h(px(BAR_H))
            .rounded(theme::radius_xl())
            .border_1()
            .border_color(border)
            .bg(fill)
            .on_prepaint(move |b, _, _| at.set(b))
            .children(cells)
            .into_any_element()
    }

    /// Reports where `item` was drawn, for a pen's or a finger's press.
    fn spot(&self, item: Item) -> impl FnOnce(Bounds<Pixels>, &mut Window, &mut App) + 'static {
        let rows = self.rows.clone();
        move |b, _, _| rows.borrow_mut().push((item, b))
    }

    /// The search field, as wide as what the icons leave it.
    fn search(&self, w: f32, held: bool, cx: &mut Context<Self>) -> AnyElement {
        if held {
            return landing(cx).w(px(w)).h(px(32.)).into_any_element();
        }
        let theme = cx.theme();
        let (fg, muted) = (theme.foreground, theme.muted_foreground);
        let picked = self.picked == Some(Item::Search);
        let me = cx.entity().downgrade();
        div()
            .id("topbar-search")
            .w(px(w))
            .h(px(32.))
            .px(px(if w > 64. { 12. } else { 0. }))
            .flex()
            .items_center()
            .when(w <= 64., |d| d.justify_center())
            .gap_2()
            .rounded(theme::radius_4xl())
            .border_1()
            .border_color(if picked { theme.primary } else { theme.border })
            .bg(if picked { theme.primary.opacity(0.1) } else { fg.opacity(0.05) })
            .cursor(CursorStyle::OpenHand)
            .hover(|s| s.bg(fg.opacity(0.08)))
            .child(icon("Search01Icon").size(px(14.)).flex_none().text_color(muted))
            .when(w > 110., |d| {
                let words = t("dialogs.link.search_or_paste");
                d.child(div().min_w_0().truncate().text_xs().text_color(muted).child(words))
            })
            .on_prepaint(self.spot(Item::Search))
            .on_click(cx.listener(|this, _, _, cx| this.pick(Item::Search, cx)))
            .on_drag(Carry(Item::Search), move |c, at, _, cx| carry(&me, c.0, at, cx))
            .into_any_element()
    }

    /// An icon on the copy. A service that shows only while it is on, and is not, is faint.
    fn tile(&self, item: Item, w: f32, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let picked = self.picked == Some(item);
        let faint = !on(item, cx) && !cx.global::<Bar>().always(item);
        let ink = if picked { theme.primary } else { theme.foreground.opacity(0.85) };
        let wash = theme.accent;
        let me = cx.entity().downgrade();
        div()
            .id(SharedString::from(format!("topbar-tile-{}", item.key())))
            .w(px(w))
            .h(px(TILE))
            .flex()
            .items_center()
            .justify_center()
            .rounded(theme::radius_lg())
            .border_1()
            .border_color(if picked { theme.primary } else { theme.transparent })
            .when(picked, |d| d.bg(theme.primary.opacity(0.1)))
            .cursor(CursorStyle::OpenHand)
            .when(!picked, |d| d.hover(move |s| s.bg(wash)))
            .tooltip(move |window, cx| Tooltip::new(item.name()).build(window, cx))
            .child(div().when(faint, |d| d.opacity(0.4)).child(mark(item, 17., ink, cx)))
            .on_prepaint(self.spot(item))
            .on_click(cx.listener(move |this, _, _, cx| this.pick(item, cx)))
            .on_drag(Carry(item), move |c, at, _, cx| carry(&me, c.0, at, cx))
            .into_any_element()
    }

    /// What can be done with the icon that is picked. As tall with none, so nothing moves.
    fn options(&self, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let (fg, muted) = (theme.foreground, theme.muted_foreground);
        let card = div()
            .min_h(px(60.))
            .px_3()
            .py_2()
            .flex()
            .items_center()
            .gap_3()
            .rounded(theme::radius_xl())
            .bg(theme.muted.opacity(0.4));
        let Some(item) = self.picked else {
            return card
                .justify_center()
                .child(div().text_sm().text_color(muted).child(t("customize.pick")));
        };
        let bar = cx.global::<Bar>();
        let always = bar.always(item);
        let note = match item {
            Item::Account => Some("customize.account_stays"),
            Item::Search => Some("customize.search_stays"),
            Item::Divider(_) => Some("customize.divider_between"),
            _ if always => Some("customize.always_on"),
            Item::Discord => Some("customize.when_discord"),
            Item::Friends => Some("customize.when_friends"),
            Item::LastFm | Item::ListenBrainz => Some("customize.when_connected"),
            _ => None,
        };
        let words = div()
            .flex_1()
            .min_w_0()
            .child(
                div()
                    .truncate()
                    .text_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(fg)
                    .child(item.name()),
            )
            .children(note.map(|n| div().text_xs().text_color(muted).child(t(n))));
        let step = |id: &'static str, glyph: &'static str, label: &str, right: bool| {
            let to = bar.next_to(item, right);
            icon_button(
                id,
                glyph,
                16.,
                t(label),
                fg,
                cx,
                cx.listener(move |this, _, _, cx| {
                    if let Some((side, at)) = to {
                        this.change(|bar| bar.put(item, side, at), cx);
                    }
                }),
            )
            .flex_none()
            .disabled(to.is_none())
            .when(to.is_none(), |b| b.cursor_default())
        };
        let steps = (item != Item::Search).then(|| {
            [
                step("topbar-left", "ArrowLeft01Icon", "customize.move_left", false),
                step("topbar-right", "ArrowRight01Icon", "customize.move_right", true),
            ]
        });
        let switch = item.is_service().then(|| {
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap_2()
                .child(div().text_xs().text_color(muted).child(t("customize.always")))
                .child(Switch::new("topbar-always").checked(always).small().on_change(cx.listener(
                    move |this, on: &bool, _, cx| {
                        let on = *on;
                        this.change(|bar| bar.set_always(item, on), cx);
                    },
                )))
        });
        let off = (item != Item::Account).then(|| {
            icon_button(
                "topbar-off",
                "Cancel01Icon",
                16.,
                t("customize.take_off"),
                muted,
                cx,
                cx.listener(move |this, _, _, cx| this.remove(item, cx)),
            )
            .custom(danger_icon(muted, cx))
            .flex_none()
        });
        card.child(
            div()
                .size_9()
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .bg(theme.primary.opacity(0.12))
                .child(mark(item, 17., theme.primary, cx)),
        )
        .child(words)
        .children(switch)
        .child(
            div()
                .flex_none()
                .flex()
                .items_center()
                .children(steps.into_iter().flatten())
                .children(off),
        )
    }

    /// What is not on the bar: a click puts it there, a drag puts it in its place.
    fn tray(&self, cols: u16, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let (fg, muted, wash) =
            (theme.foreground, theme.muted_foreground, theme.muted.opacity(0.5));
        let held = self.held.as_ref().map(|h| h.item);
        let cells = cx.global::<Bar>().missing().into_iter().map(|item| {
            let me = cx.entity().downgrade();
            let name = item.name();
            let label = tf("customize.add_named", &[("name", &name)]);
            div()
                .id(SharedString::from(format!("topbar-add-{}", item.key())))
                .h(px(ROW_H))
                .min_w_0()
                .px_3()
                .flex()
                .items_center()
                .gap_3()
                .rounded(theme::radius_xl())
                .cursor(CursorStyle::OpenHand)
                .hover(move |s| s.bg(wash))
                .when(held == Some(item), |d| d.opacity(0.4))
                .tooltip(move |window, cx| Tooltip::new(label.clone()).build(window, cx))
                .child(
                    div()
                        .w(px(18.))
                        .flex_none()
                        .flex()
                        .justify_center()
                        .child(mark(item, 17., fg, cx)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(fg)
                        .child(name),
                )
                .child(icon("Add01Icon").size(px(14.)).flex_none().text_color(muted))
                .on_prepaint(self.spot(item))
                .on_click(cx.listener(move |this, _, _, cx| this.add(item, cx)))
                .on_drag(Carry(item), move |c, at, _, cx| carry(&me, c.0, at, cx))
        });
        div().grid().grid_cols(cols).children(cells)
    }
}

/// An icon by itself: the app's logo, a line for a divider, else its HugeIcon.
fn mark(item: Item, size: f32, ink: Hsla, cx: &App) -> AnyElement {
    match item {
        Item::Logo => img(crate::appicon::logo()).size(px(size)).into_any_element(),
        Item::Divider(_) => {
            div().w(px(2.)).h(px(size)).rounded_full().bg(ink.opacity(0.4)).into_any_element()
        }
        Item::Theme if !cx.theme().is_dark() => {
            icon("Sun01Icon").size(px(size)).text_color(ink).into_any_element()
        }
        _ => icon(item.icon()).size(px(size)).text_color(ink).into_any_element(),
    }
}

/// Where the held icon would land.
fn landing(cx: &App) -> Div {
    let primary = cx.theme().primary;
    div()
        .h(px(TILE))
        .rounded(theme::radius_lg())
        .border_1()
        .border_color(primary.opacity(0.45))
        .bg(primary.opacity(0.06))
}

/// A mouse drag starts: the copy lets go of the icon and the pointer takes it.
fn carry(
    view: &WeakEntity<Editor>,
    item: Item,
    at: Point<Pixels>,
    cx: &mut App,
) -> gpui::Entity<Ghost> {
    let _ = view.update(cx, |s, cx| s.grab(item, None, cx));
    let view = view.clone();
    cx.new(|_| Ghost { item, at, view })
}

/// The icon under the pointer while it is dragged. Off the bar, a mark says it comes off.
struct Ghost {
    item: Item,
    /// Where it was grabbed: GPUI draws this view at the corner of what was, a whole row at times.
    at: Point<Pixels>,
    view: WeakEntity<Editor>,
}

impl Render for Ghost {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let off = self.view.upgrade().is_some_and(|v| v.read(cx).comes_off(cx));
        div().child(under(self.at, lifted(self.item, off, cx)))
    }
}

impl Editor {
    /// Let go here, the held icon leaves the bar.
    fn comes_off(&self, cx: &App) -> bool {
        self.held.as_ref().is_some_and(|h| h.over.is_none() && cx.global::<Bar>().has(h.item))
    }
}

/// `el`, a lifted icon, centred on `at`.
fn under(at: Point<Pixels>, el: Div) -> Div {
    let half = px(TILE / 2. + 2.);
    div().absolute().left(at.x - half).top(at.y - half).child(el)
}

fn lifted(item: Item, off: bool, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .relative()
        .size(px(TILE + 4.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(theme::radius_lg())
        .border_1()
        .border_color(if off { theme.danger.opacity(0.6) } else { theme.primary.opacity(0.5) })
        .bg(theme.popover)
        .shadow_lg()
        .cursor(CursorStyle::ClosedHand)
        .child(mark(item, 17., theme.foreground, cx))
        .when(off, |d| {
            d.child(
                div()
                    .absolute()
                    .top(px(-7.))
                    .right(px(-7.))
                    .size(px(16.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .bg(theme.danger)
                    .child(icon("Cancel01Icon").size(px(10.)).text_color(theme.danger_foreground)),
            )
        })
}

/// Takes a pen's or a finger's drag that starts on an icon or a row (D107, SCREENS rule 20): GPUI
/// sends those to `TouchDragEvent` or to the dialog's scroll, never to `on_drag`. Anywhere else it
/// scrolls.
fn touch_layer(view: WeakEntity<Editor>) -> impl IntoElement {
    canvas(
        |bounds, window, _| window.insert_hitbox(bounds, gpui::HitboxBehavior::Normal),
        move |_, hitbox, window, _| {
            window.on_mouse_event(move |ev: &TouchDragEvent, phase, window, cx| {
                if !phase.bubble() {
                    return;
                }
                if ev.phase == TouchPhase::Started {
                    if window.default_prevented() || !hitbox.is_hovered(window) {
                        return;
                    }
                    let _ = view.update(cx, |s, cx| {
                        let at =
                            s.rows.borrow().iter().find_map(|(item, b)| {
                                b.contains(&ev.start_position).then_some(*item)
                            });
                        if let Some(item) = at {
                            window.prevent_default();
                            cx.stop_propagation();
                            s.grab(item, Some(ev.start_position), cx);
                        }
                    });
                    return;
                }
                let ours = view
                    .upgrade()
                    .is_some_and(|v| v.read(cx).held.as_ref().is_some_and(|h| h.touch.is_some()));
                if !ours {
                    return;
                }
                cx.stop_propagation();
                let _ = view.update(cx, |s, cx| match ev.phase {
                    TouchPhase::Moved => s.hold_at(ev.position, cx),
                    TouchPhase::Ended => s.let_go(cx),
                    _ => s.cancel(cx),
                });
            });
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

impl Render for Editor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.rows.borrow_mut().clear();
        let w = inner_width(Tab::TopBar, window);
        let muted = cx.theme().muted_foreground;
        let copy = self.copy(w, window, cx);
        let options = self.options(cx);
        let tray = self.tray(if w >= 600. { 3 } else { 2 }, cx);
        let origin = self.at.get().origin;
        let off = self.comes_off(cx);
        // Under the pen or the finger, over everything else in the tab.
        let lifted = self.held.as_ref().and_then(|h| Some((h.item, h.touch?.0)));
        let lifted = lifted.map(|(item, p)| under(p - origin, self::lifted(item, off, cx)));
        let me = cx.entity().downgrade();
        let (over, dropped, out) = (me.clone(), me.clone(), me.clone());
        let at = self.at.clone();
        div()
            .id("topbar-editor")
            .relative()
            .flex()
            .flex_col()
            .gap_5()
            .on_prepaint(move |b, _, _| at.set(b))
            .on_drag_move(move |ev: &DragMoveEvent<Carry>, _, cx| {
                let _ = over.update(cx, |s, cx| s.hold_at(ev.event.position, cx));
            })
            .on_drop(move |_: &Carry, _, cx| {
                let _ = dropped.update(cx, |s, cx| s.let_go(cx));
            })
            .on_mouse_up_out(MouseButton::Left, move |_, _, cx| {
                let _ = out.update(cx, |s, cx| s.let_go(cx));
            })
            .child(div().text_sm().text_color(muted).child(t("customize.topbar_hint")))
            .child(div().flex().flex_col().gap_2().child(copy).child(options))
            .child(group(t("customize.add"), tray, cx))
            .child(div().text_xs().text_color(muted).child(t("customize.narrow")))
            .children(lifted)
            .child(touch_layer(me))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_copy_holds_every_icon_and_a_held_one_lands_under_the_pointer() {
        let mut bar = Bar::default();
        let w = 608.;
        assert_eq!(slot_at(&bar, w, 0.), (Side::Left, 0));
        assert_eq!(slot_at(&bar, w, PAD + TILE), (Side::Left, 1));
        assert_eq!(slot_at(&bar, w, w), (Side::Right, 10));
        let Spots { middle, .. } = spots(&bar, w);
        assert_eq!(slot_at(&bar, w, middle.0 + 1.), (Side::Left, 4));
        assert_eq!(slot_at(&bar, w, middle.1 - 1.), (Side::Right, 0));
        // Everything there is, in the narrowest dialog: still inside it, the middle kept.
        while let Some(item) = bar.missing().first().copied() {
            bar.add(item);
        }
        let Spots { items, middle } = spots(&bar, 576.);
        assert_eq!(items.len(), Item::ALL.len() - 1);
        assert!(middle.1 - middle.0 >= MIDDLE - 0.01);
        assert!(items.iter().all(|(_, x, w)| *x >= PAD - 0.01 && x + w <= 576. - PAD + 0.01));
    }
}
