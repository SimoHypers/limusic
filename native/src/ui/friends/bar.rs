//! Friends in the title bar: your own face with your menu under it, the faces of who is here, each
//! with a card, and at the end the button of the side panel with everyone.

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
use limusic_core::friends::{Friend, Phase, Status, NOTE_MAX};

use super::super::widgets::{button, icon};
use super::super::{motion, nav};
use super::status::{own, worn};
use super::{card, model, open_panel, panel_open, show_mine, status, toggle_panel};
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
            show_mine(false, window, cx)
        }
    });
    enter.detach();
    model(cx).update(cx, |f, _| (f.note, f.mine) = (Some(note), false));
}

/// How many friends' faces a window has room for. In the narrowest the panel's button counts them.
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
    slots(f32::from(crate::ui::page_size(window).width))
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
    let (phase, mut me, mine, mut faces) = {
        let m = model(cx);
        let f = m.read(cx);
        (f.view.phase, f.view.me.clone(), f.mine, f.faces())
    };
    let there = phase != Phase::Off;
    // Cut off, friends see us as away: a green dot would say something else.
    if matches!(phase, Phase::Offline | Phase::Full | Phase::Update) {
        me.status = Status::Off;
    }
    let rest = faces.split_off(faces.len().min(room(window)));
    let mine = there.then(|| {
        let id = "title-friends-mine";
        let trigger = press(id, t("friends.your_status"), mine, cx, move |base, cx| {
            own(&me, SIDE, base, cx).into_any_element()
        });
        Popover::new("friends-mine")
            .anchor(anchor)
            .open(mine)
            .on_open_change(|open, window, cx| show_mine(*open, window, cx))
            .trigger(trigger)
            .rounded(theme::radius_xl())
            .w(px(232.))
            .p(px(6.))
            .content(|_, _, cx| status::menu(cx))
    });
    let faces: Vec<_> = faces.into_iter().map(|f| one(f, anchor, window, cx)).collect();
    let everyone = {
        let id = "title-friends-everyone";
        let asks = rest.iter().any(|f| model(cx).read(cx).wants(&f.id));
        let more = rest.len();
        press(id, t("friends.title"), panel_open(cx), cx, move |base, cx| {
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
        })
        .on_click(|_, window, cx| toggle_panel(window, cx))
    };
    div()
        .h_full()
        .px_1()
        .flex()
        .items_center()
        // The kit's bar takes a press anywhere in it for a window move, and on Windows the click
        // never comes. Here for the whole row: the kit's own button lets the press through.
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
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

/// [`slot`] as a button, without the kit's own wash.
fn press(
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
        let open = m.card.as_ref() == Some(&f.id) && !m.mine;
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
                    m.card = Some(whose.clone());
                } else if m.card.as_ref() == Some(&whose) {
                    m.card = None;
                }
                cx.notify();
            })
        })
        .trigger(slot(id, open, move |base, cx| {
            div()
                .id("face")
                .relative()
                .cursor_pointer()
                .on_click(|_, window, cx| open_panel(window, cx))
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
                .w(px(card::WIDTH))
                .popover_style(cx)
                .rounded(theme::radius_xl())
                .p_3()
                .child(card::card(&f, cx))
        })
        .into_any_element()
}
