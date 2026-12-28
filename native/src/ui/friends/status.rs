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
use super::{act, face, model, profile, show, Face, Menu};
use crate::i18n::t;
use crate::theme;

const ALL: [Status; 4] = [Status::On, Status::Away, Status::Quiet, Status::Off];

fn colour(s: Status, cx: &App) -> Hsla {
    let theme = cx.theme();
    match s {
        Status::On => theme.green,
        Status::Away => theme.warning,
        Status::Quiet => theme.magenta,
        Status::Off => theme.muted_foreground,
    }
}

/// What a status is called on a friend. Your own `Off` is "Hidden": theirs could be either.
pub(super) fn word(s: Status) -> String {
    t(match s {
        Status::On => "friends.online",
        Status::Away => "friends.away",
        Status::Quiet => "friends.quiet",
        Status::Off => "friends.offline",
    })
}

/// The mark of a status in a box `side` across, in a player's own signs: level bars while `playing`,
/// else a dot (here), a pause (away) or a stop (quiet). The shape tells them apart, not only the colour.
fn mark(s: Status, playing: bool, side: f32, cx: &App) -> Div {
    let c = colour(s, cx);
    let bar = |w: f32, h: f32| div().w(px(w)).h(px(h)).rounded(px(1.)).bg(c);
    let at = div().size(px(side)).flex_none().flex().items_center().justify_center();
    match s {
        Status::Off => at.child(icon("ViewOffSlashIcon").size(px(side)).text_color(c)),
        _ if playing => {
            let w = ((side - 2.) / 3.).floor();
            let bars = [0.5, 1., 0.75].map(|h| bar(w, (side * h).round()));
            at.items_end().gap(px(1.)).children(bars)
        }
        Status::On => at.child(div().size_full().rounded_full().bg(c)),
        Status::Away => {
            let w = (side / 3.).round();
            at.gap(px((side - 2. * w).min(3.))).children([bar(w, side), bar(w, side)])
        }
        Status::Quiet => at.child(bar(side - 1., side - 1.).rounded(px((side * 0.3).round()))),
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
            .rounded(px(edge + 3.))
            .bg(base)
            .child(mark),
    )
}

fn mark_side(face: f32) -> f32 {
    (face * 0.28).round().clamp(8., 14.)
}

/// A friend's face with how they are on it, standing on `base` (opaque). Who is not here steps back
/// and wears nothing.
pub(super) fn worn(f: &Friend, side: f32, base: Hsla, cx: &App) -> Div {
    if f.status == Status::Off {
        return div().flex_none().opacity(0.5).child(face(&f.face, &f.name, side, cx));
    }
    let m = mark(f.status, f.now.is_some(), mark_side(side), cx);
    marked(&f.face, &f.name, m, side, base, cx)
}

/// Your own, which says so while you are hidden: it is easy to forget.
pub(super) fn own(me: &Me, side: f32, base: Hsla, cx: &App) -> Div {
    let hidden = me.status == Status::Off;
    let m = mark(me.status, false, mark_side(side) + if hidden { 3. } else { 0. }, cx);
    marked(&me.face, &me.name, m, side, base, cx)
}

/// One line of a menu: what stands at its left in a 20 px box, its words, and its right end.
pub(super) fn line(
    id: impl Into<ElementId>,
    lead: AnyElement,
    label: String,
    hint: Option<String>,
    end: Option<AnyElement>,
    go: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    let id = id.into();
    motion::hovered(id.clone(), move |h, _, cx| {
        let theme = cx.theme();
        let el = div()
            .id(id)
            .w_full()
            .min_h(px(36.))
            .px_2()
            .py(px(6.))
            .flex()
            .items_center()
            .gap_3()
            .rounded(theme::radius_md())
            .bg(theme.accent.opacity(h.t))
            .cursor_pointer()
            .child(
                div().size(px(20.)).flex_none().flex().items_center().justify_center().child(lead),
            )
            .child(div().flex_1().min_w_0().child(div().text_sm().child(label)).children(
                hint.map(|l| div().text_xs().text_color(theme.muted_foreground).child(l)),
            ))
            .children(end.map(|e| div().flex_none().child(e)))
            .on_click(move |_, window, cx| go(window, cx));
        h.track(el).into_any_element()
    })
    .into_any_element()
}

/// A switch at the end of a [`line`], which is a click of its own for the words beside it.
pub(super) fn flick(
    id: impl Into<ElementId>,
    on: bool,
    go: impl Fn(bool, &mut App) + 'static,
) -> AnyElement {
    let id = id.into();
    div()
        .id(motion::key(id.clone(), "box"))
        .child(Switch::new(id).small().checked(on).on_click(move |on, _, cx| go(*on, cx)))
        .on_click(|_, _, cx| cx.stop_propagation())
        .into_any_element()
}

pub(super) fn rule(cx: &App) -> Div {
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
            show(Menu::Shut, window, cx);
            go(window, cx)
        }
    };
    let choices = ALL.map(|s| {
        let (id, label, hint) = match s {
            Status::On => ("friends-on", word(s), None),
            Status::Away => ("friends-away", word(s), None),
            Status::Quiet => ("friends-quiet", word(s), Some(t("friends.quiet_hint"))),
            Status::Off => ("friends-hidden", t("friends.hidden"), Some(t("friends.hidden_hint"))),
        };
        let tick = (me.status == s)
            .then(|| icon("Tick02Icon").size(px(16.)).text_color(primary).into_any_element());
        let side = if s == Status::Off { 16. } else { 12. };
        line(id, mark(s, false, side, cx).into_any_element(), label, hint, tick, move |_, cx| {
            act(cx, move |f| async move { f.set_status(s).await }, |(), _| {})
        })
    });
    let share = |on: bool, cx: &mut App| {
        act(cx, move |s| async move { s.set_sharing(on).await }, |(), _| {})
    };
    let sharing = me.sharing;
    let glyph = |name| icon(name).size(px(18.)).text_color(muted).into_any_element();
    div()
        .flex()
        .flex_col()
        .child(
            div()
                .p_2()
                .pb_3()
                .flex()
                .items_center()
                .gap_3()
                .child(face(&me.face, &me.name, 44., cx))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .truncate()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(me.name.clone()),
                        )
                        .children(note.map(|note| {
                            div().border_b_1().border_color(border).child(
                                Input::new(&note)
                                    .appearance(false)
                                    .h(px(26.))
                                    .px_0()
                                    .py_0()
                                    .text_sm(),
                            )
                        })),
                ),
        )
        .child(rule(cx))
        .children(choices)
        .child(rule(cx))
        .child(line(
            "friends-share",
            glyph("MusicNote03Icon"),
            t("friends.shares"),
            topbar::private(cx).then(|| t("friends.private_on")),
            Some(flick("friends-sharing", sharing, share)),
            move |_, cx| share(!sharing, cx),
        ))
        .child(line(
            "friends-edit",
            glyph("PencilEdit02Icon"),
            t("friends.edit_title"),
            None,
            None,
            shut(|window, cx| profile::open_edit(window, cx)),
        ))
        .child(line(
            "friends-settings",
            glyph("Settings02Icon"),
            t("friends.settings"),
            None,
            None,
            shut(|window, cx| open_settings_at(Tab::Friends, window, cx)),
        ))
        .into_any_element()
}
