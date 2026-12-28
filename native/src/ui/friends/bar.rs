//! Friends in the title bar, which is all the place they have: your own face with your menu under
//! it, the faces of who is here, each with a card, and the list of everyone at the end.

use std::time::Duration;

use gpui::{
    div, prelude::*, px, Anchor, AnyElement, App, Div, ElementId, FontWeight, Hsla, MouseButton,
    Overflow, PointRefinement, SharedString, Window,
};
use gpui_component::button::{Button, ButtonCustomVariant, ButtonVariants as _};
use gpui_component::hover_card::HoverCard;
use gpui_component::input::{InputEvent, InputState};
use gpui_component::popover::Popover;
use gpui_component::{ActiveTheme as _, ThemeStyled as _};
use limusic_core::friends::{Friend, Phase, NOTE_MAX};

use super::super::widgets::{button, icon};
use super::super::{motion, nav};
use super::status::{own, worn};
use super::{card, everyone, model, show, status, Menu};
use crate::i18n::t;
use crate::theme;

const SIDE: f32 = 24.;
/// A face and the room round it for its marks.
const SLOT: f32 = 32.;
const HEIGHT: f32 = 35.;

/// The window's own part: the field in your menu.
pub(in crate::ui) fn attach(window: &mut Window, cx: &mut App) {
    let note = cx.new(|cx| {
        InputState::new(window, cx)
            .placeholder(t("friends.note_placeholder"))
            .validate(|s, _| s.chars().count() <= NOTE_MAX)
    });
    let enter = window.subscribe(&note, cx, |_, ev: &InputEvent, window, cx| {
        if matches!(ev, InputEvent::PressEnter { .. }) {
            show(Menu::Shut, window, cx)
        }
    });
    enter.detach();
    model(cx).update(cx, |f, _| (f.note, f.menu) = (Some(note), Menu::Shut));
}

/// How many friends' faces a window has room for. In the narrowest the list's button counts them.
fn slots(window: f32) -> usize {
    match window {
        w if w < 760. => 0,
        w if w < 1000. => 1,
        w if w < 1200. => 3,
        w if w < 1500. => 4,
        _ => 6,
    }
}

fn room(window: &Window) -> usize {
    slots(f32::from(window.viewport_size().width))
}

/// How wide [`row`] comes out.
pub(in crate::ui) fn width(window: &Window, cx: &App) -> f32 {
    let m = model(cx);
    let f = m.read(cx);
    let n = match f.view.phase {
        Phase::Off => 1,
        _ => 2 + f.faces().len().min(room(window)),
    };
    n as f32 * SLOT + 8.
}

pub(in crate::ui) fn row(anchor: Anchor, window: &mut Window, cx: &mut App) -> AnyElement {
    let (there, me, menu, mut faces) = {
        let m = model(cx);
        let f = m.read(cx);
        (f.view.phase != Phase::Off, f.view.me.clone(), f.menu, f.faces())
    };
    let rest = faces.split_off(faces.len().min(room(window)));
    let mine = there.then(|| {
        let id = "title-friends-mine";
        let trigger =
            trigger(id, t("friends.your_status"), menu == Menu::Mine, cx, move |base, cx| {
                own(&me, SIDE, base, cx).into_any_element()
            });
        popup(Menu::Mine, menu, anchor, trigger)
            .w(px(232.))
            .p(px(6.))
            .content(|_, _, cx| status::menu(cx))
    });
    let faces: Vec<_> = faces.into_iter().map(|f| one(f, anchor, window, cx)).collect();
    let everyone = {
        let id = "title-friends-everyone";
        let label = t(if there { "friends.everyone" } else { "friends.title" });
        let asks = rest.iter().any(|f| model(cx).read(cx).wants(&f.id));
        let more = rest.len();
        let trigger = trigger(id, label, menu == Menu::Everyone, cx, move |base, cx| {
            let muted = cx.theme().muted_foreground;
            let el = match more {
                0 => div().child(icon("UserMultiple02Icon").size(px(16.)).text_color(muted)),
                n => div()
                    .text_size(px(12.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(muted)
                    .child(format!("+{n}")),
            };
            div()
                .relative()
                .size(px(SIDE))
                .flex()
                .items_center()
                .justify_center()
                .child(el)
                .when(asks, |d| d.child(bell(1., base, cx)))
                .into_any_element()
        });
        popup(Menu::Everyone, menu, anchor, trigger)
            .w(px(everyone::width(cx)))
            .p_0()
            .content(|_, window, cx| everyone::panel(window, cx))
    };
    div()
        .h_full()
        .px_1()
        .flex()
        .items_center()
        .children(mine)
        .children(faces)
        .child(everyone)
        .into_any_element()
}

/// One place in the row. `draw` gets the colour it stands on, which the marks on a face are cut
/// out of.
fn slot(
    id: ElementId,
    open: bool,
    draw: impl FnOnce(Hsla, &App) -> AnyElement + 'static,
) -> impl IntoElement {
    motion::hovered(id.clone(), move |h, _, cx| {
        let theme = cx.theme();
        let lit = if open { 1. } else { h.t };
        let base = theme.title_bar.blend(theme.accent.opacity(lit));
        let el = div()
            .id(id)
            .w(px(SLOT))
            .h(px(HEIGHT))
            .flex()
            .items_center()
            .justify_center()
            .bg(base)
            .when(theme::extra(cx).material, |d| d.rounded_full())
            .child(draw(base, cx));
        h.track(el).into_any_element()
    })
}

/// [`slot`] as the button a popover needs, without the kit's own wash.
fn trigger(
    id: &'static str,
    label: String,
    open: bool,
    cx: &App,
    draw: impl FnOnce(Hsla, &App) -> AnyElement + 'static,
) -> Button {
    let clear = gpui::transparent_black();
    let bare = ButtonCustomVariant::new(cx).color(clear).hover(clear).active(clear);
    button(id).custom(bare).w(px(SLOT)).h(px(HEIGHT)).p_0().tooltip(label).child(slot(
        motion::key(id, "slot"),
        open,
        draw,
    ))
}

fn popup(which: Menu, now: Menu, anchor: Anchor, trigger: Button) -> Popover {
    let id = if which == Menu::Mine { "friends-mine" } else { "friends-everyone" };
    Popover::new(id)
        .anchor(anchor)
        .open(now == which)
        .on_open_change(move |open, window, cx| {
            let now = model(cx).read(cx).menu;
            match open {
                true => show(which, window, cx),
                // The other one may have opened by the same press.
                false if now == which => show(Menu::Shut, window, cx),
                false => {}
            }
        })
        .trigger(trigger)
        .rounded(theme::radius_xl())
}

/// Something of theirs waits: a small bell over the upper right corner, on `base`.
fn bell(shown: f32, base: Hsla, cx: &App) -> Div {
    let ink = base.blend(cx.theme().foreground.opacity(0.8));
    div()
        .absolute()
        .top(px(-5.))
        .right(px(-6.))
        .p(px(1.5))
        .rounded_full()
        .bg(base)
        .opacity(shown)
        .child(icon("Notification01IconFill").size(px(12.)).text_color(ink))
}

/// A friend's face, and their card under it while the pointer is on either.
fn one(f: Friend, anchor: Anchor, window: &mut Window, cx: &mut App) -> AnyElement {
    let id: ElementId = SharedString::from(format!("title-friend-{}", f.id)).into();
    let m = model(cx);
    let (open, moving, asks) = {
        let m = m.read(cx);
        let open = m.card.as_ref() == Some(&f.id) && m.menu == Menu::Shut;
        (open, m.card.is_some(), m.wants(&f.id))
    };
    let (fast, normal, enter) = (motion::fast(cx), motion::normal(cx), motion::enter(cx));
    let come = motion::arrive(motion::key(id.clone(), "in"), open, normal, &enter, window, cx);
    let rings =
        motion::follow(motion::key(id.clone(), "bell"), asks, fast, enter, false, window, cx);
    let (who, whose) = (f.id.clone(), f.id.clone());
    let mut card = HoverCard::new(motion::key(id.clone(), "card"));
    // The kit cuts it off at its edge, where the frame draws its own line and shadow.
    let visible = Some(Overflow::Visible);
    card.style().overflow = PointRefinement { x: visible, y: visible };
    card.anchor(anchor)
        // From one face to the next there is nothing to wait for.
        .open_delay(Duration::from_millis(if moving { 40 } else { 220 }))
        .close_delay(Duration::from_millis(180))
        .appearance(false)
        .on_open_change(move |open, _, cx| {
            if *open && model(cx).read(cx).wants(&whose) {
                nav::state(cx).friends.mark_seen();
            }
            model(cx).update(cx, |m, cx| {
                if *open {
                    (m.card, m.more) = (Some(whose.clone()), None);
                } else if m.card.as_ref() == Some(&whose) {
                    m.card = None;
                    m.done.clear();
                }
                cx.notify();
            })
        })
        .trigger(slot(id, open, move |base, cx| {
            div()
                .relative()
                // The kit's bar starts a window move on a press anywhere in it.
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(worn(&f, SIDE, base, cx))
                .when(rings > 0., |d| d.child(bell(rings, base, cx)))
                .into_any_element()
        }))
        .content(move |_, _, cx| {
            // The card before this one is on its way out, and a menu is enough by itself.
            let f = open.then(|| model(cx).read(cx).view.friend(&who).cloned()).flatten();
            let Some(f) = f else { return div() };
            // A fade and a few pixels down.
            div()
                .opacity(come)
                .mt(px(-6. * (1. - come)))
                .w(px(264.))
                .popover_style(cx)
                .rounded(theme::radius_xl())
                .p_3()
                .child(card::card(&f, card::Place::Bar, cx))
        })
        .into_any_element()
}
