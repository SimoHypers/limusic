//! How somebody is, as a mark on their face, and the menu under your own, which is also where your
//! line of text, what you share and the way to the rest live.

use gpui::{div, prelude::*, px, AnyElement, App, Div, ElementId, FontWeight, Hsla, Window};
use gpui_component::input::Input;
use gpui_component::switch::Switch;
use gpui_component::{ActiveTheme as _, Sizable as _};
use limusic_core::friends::{Friend, Me, Status};

use super::super::settings::Tab;
use super::super::widgets::icon;
use super::super::{motion, open_settings_at, topbar};
use super::{act, body, face, fine, hidden, model, profile, show_mine, Face};
use crate::i18n::t;
use crate::theme;

const ALL: [Status; 4] = [Status::On, Status::Idle, Status::Dnd, Status::Off];

pub(super) fn colour(s: Status, cx: &App) -> Hsla {
    let theme = cx.theme();
    match s {
        Status::On => theme.green,
        Status::Idle => theme.warning,
        Status::Dnd => theme.danger,
        Status::Off => theme.muted_foreground,
    }
}

/// What a status is called on a friend. Your own `Off` is "Invisible": theirs could be either.
pub(super) fn word(s: Status) -> String {
    t(match s {
        Status::On => "friends.online",
        Status::Idle => "friends.idle",
        Status::Dnd => "friends.dnd",
        Status::Off => "friends.offline",
    })
}

/// The mark of a status, `side` across, on `base`. Each has a shape of its own, for eyes that do
/// not tell the colours apart: full, a moon, a bar, a ring.
fn mark(s: Status, side: f32, base: Hsla, cx: &App) -> Div {
    let at = div().relative().size(px(side)).flex_none().flex().justify_center();
    let dot = at.items_center().rounded_full().bg(colour(s, cx));
    let hole = |w: f32, h: f32| div().w(px(w)).h(px(h)).rounded_full().bg(base);
    // Even, as `side` is: an odd one cannot stand in its middle.
    let part = |of: f32| (side * of / 2.).round() * 2.;
    match s {
        Status::On => dot,
        Status::Idle => {
            let moon = (side * 0.65).round();
            dot.child(hole(moon, moon).absolute().top(px(-1.)).left(px(-1.)))
        }
        Status::Dnd => dot.child(hole(part(0.65), 2.)),
        Status::Off => dot.child(hole(part(0.5), part(0.5))),
    }
}

/// A face with a mark at its lower right, standing on `base` (opaque).
fn marked(f: &Face, name: &str, mark: Div, side: f32, base: Hsla, cx: &App) -> Div {
    let edge = 2.;
    div().relative().flex_none().child(face(f, name, side, cx)).child(
        div()
            .absolute()
            .right(px(-edge - 1.))
            .bottom(px(-edge - 1.))
            .p(px(edge))
            .rounded_full()
            .bg(base)
            .child(mark),
    )
}

fn mark_side(face: f32) -> f32 {
    ((face * 0.15).round() * 2.).clamp(8., 14.)
}

/// A friend's face with how they are on it, standing on `base` (opaque): the mark of their status,
/// or a note in its colour while they listen. Who is not here steps back and wears nothing.
pub(super) fn worn(f: &Friend, side: f32, base: Hsla, cx: &App) -> Div {
    if f.status == Status::Off {
        return div().flex_none().opacity(0.5).child(face(&f.face, &f.name, side, cx));
    }
    let m = match f.now {
        // A note is thin where a dot is full: a bit larger, it weighs the same.
        Some(_) => div().child(
            icon("Music02IconFill").size(px(mark_side(side) + 3.)).text_color(colour(f.status, cx)),
        ),
        None => mark(f.status, mark_side(side), base, cx),
    };
    marked(&f.face, &f.name, m, side, base, cx)
}

pub(super) fn own(me: &Me, side: f32, base: Hsla, cx: &App) -> Div {
    marked(&me.face, &me.name, mark(me.status, mark_side(side), base, cx), side, base, cx)
}

/// One line of a menu, as high as the app's other menus: what stands at its left (it gets the
/// colour it stands on), its words, and its right end.
fn line(
    id: impl Into<ElementId>,
    lead: impl FnOnce(Hsla, &App) -> AnyElement + 'static,
    label: String,
    hint: Option<String>,
    end: Option<AnyElement>,
    go: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    let id = id.into();
    motion::hovered(id.clone(), move |h, _, cx| {
        let theme = cx.theme();
        let wash = theme.accent.opacity(h.t);
        let lead = lead(theme.popover.blend(wash), cx);
        let el = div()
            .id(id)
            .w_full()
            .min_h(px(28.))
            .px_2()
            .py(px(5.))
            .flex()
            .items_center()
            .gap_2()
            .rounded(theme::radius_md())
            .bg(wash)
            .cursor_pointer()
            .child(
                div().size(px(16.)).flex_none().flex().items_center().justify_center().child(lead),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(body().child(label))
                    .children(hint.map(|l| fine().text_color(theme.muted_foreground).child(l))),
            )
            .children(end.map(|e| div().flex_none().child(e)))
            .on_click(move |_, window, cx| go(window, cx));
        h.track(el).into_any_element()
    })
    .into_any_element()
}

/// An icon as the start of a [`line`].
fn glyph(name: &'static str, ink: Hsla) -> impl FnOnce(Hsla, &App) -> AnyElement {
    move |_, _| icon(name).size(px(16.)).text_color(ink).into_any_element()
}

/// A switch at the end of a [`line`], which is a click of its own for the words beside it.
fn flick(id: impl Into<ElementId>, on: bool, go: impl Fn(bool, &mut App) + 'static) -> AnyElement {
    let id = id.into();
    div()
        .id(motion::key(id.clone(), "box"))
        .child(Switch::new(id).small().checked(on).on_click(move |on, _, cx| go(*on, cx)))
        .on_click(|_, _, cx| cx.stop_propagation())
        .into_any_element()
}

fn rule(cx: &App) -> Div {
    div().h_px().mx_2().my_1().bg(cx.theme().border.opacity(0.6))
}

pub(super) fn menu(cx: &mut App) -> AnyElement {
    let (me, note) = {
        let m = model(cx);
        let f = m.read(cx);
        (f.view.me.clone(), f.note.clone())
    };
    let theme = cx.theme();
    let (muted, primary, border) = (theme.muted_foreground, theme.primary, theme.border);
    let shut = |go: fn(&mut Window, &mut App)| {
        move |window: &mut Window, cx: &mut App| {
            show_mine(false, window, cx);
            go(window, cx)
        }
    };
    let choices = ALL.map(|s| {
        let (id, label) = match s {
            Status::On => ("friends-on", word(s)),
            Status::Idle => ("friends-idle", word(s)),
            Status::Dnd => ("friends-dnd", word(s)),
            Status::Off => ("friends-invisible", t("friends.invisible")),
        };
        let tick = (me.status == s)
            .then(|| icon("Tick02Icon").size(px(14.)).text_color(primary).into_any_element());
        let lead = move |base, cx: &App| mark(s, 10., base, cx).into_any_element();
        line(id, lead, label, None, tick, move |_, cx| {
            act(cx, move |f| async move { f.set_status(s).await }, hidden)
        })
    });
    let share =
        |on: bool, cx: &mut App| act(cx, move |s| async move { s.set_sharing(on).await }, hidden);
    let sharing = me.sharing;
    div()
        .flex()
        .flex_col()
        .child(
            div()
                .px_2()
                .pt(px(6.))
                .pb_2()
                .flex()
                .items_center()
                .gap(px(10.))
                .child(face(&me.face, &me.name, 32., cx))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(
                            body()
                                .truncate()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(me.name.clone()),
                        )
                        .children(note.map(|note| {
                            div().border_b_1().border_color(border).child(
                                Input::new(&note)
                                    .appearance(false)
                                    .h(px(20.))
                                    .px_0()
                                    .py_0()
                                    .xsmall(),
                            )
                        })),
                ),
        )
        .child(rule(cx))
        .children(choices)
        .child(rule(cx))
        .child(line(
            "friends-share",
            glyph("MusicNote03Icon", muted),
            t("friends.shares"),
            topbar::private(cx).then(|| t("friends.private_on")),
            Some(flick("friends-sharing", sharing, share)),
            move |_, cx| share(!sharing, cx),
        ))
        .child(line(
            "friends-edit",
            glyph("PencilEdit02Icon", muted),
            t("friends.edit_title"),
            None,
            None,
            shut(|window, cx| profile::open_edit(window, cx)),
        ))
        .child(line(
            "friends-settings",
            glyph("Settings02Icon", muted),
            t("friends.settings"),
            None,
            None,
            shut(|window, cx| open_settings_at(Tab::Friends, window, cx)),
        ))
        .into_any_element()
}
