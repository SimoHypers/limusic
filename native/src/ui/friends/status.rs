//! Online, idle, do not disturb, invisible: the dot on a face, and the menu under your own, which
//! is also where your line of text, what you share and the way to the rest live.

use gpui::{
    div, prelude::*, px, Anchor, AnyElement, App, Context, Div, Entity, FontWeight, Hsla,
    Subscription, Window,
};
use gpui_component::button::{ButtonCustomVariant, ButtonVariants as _};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::popover::Popover;
use gpui_component::switch::Switch;
use gpui_component::{ActiveTheme as _, Sizable as _};
use limusic_core::friends::{clean_note, Status, NOTE_MAX};

use super::super::settings::Tab;
use super::super::widgets::{button, icon};
use super::super::{motion, open_settings_at};
use super::{act, face, model, profile, Face};
use crate::i18n::t;
use crate::theme;

const ALL: [Status; 4] = [Status::On, Status::Idle, Status::Dnd, Status::Off];

fn colour(s: Status, cx: &App) -> Hsla {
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

/// The dot of a status, `side` across, on `base`. Each has a shape of its own, for eyes that do
/// not tell the colours apart: full, a moon, a bar, a ring.
fn dot(s: Status, side: f32, base: Hsla, cx: &App) -> Div {
    let c = colour(s, cx);
    let d = div().relative().size(px(side)).flex_none().rounded_full();
    match s {
        Status::On => d.bg(c),
        Status::Off => {
            let hole = div().size(px((side * 0.5).round())).rounded_full().bg(base);
            d.bg(c).flex().items_center().justify_center().child(hole)
        }
        Status::Dnd => {
            let bar = div().w(px((side * 0.6).round())).h(px(2.)).rounded_full().bg(base);
            d.bg(c).flex().items_center().justify_center().child(bar)
        }
        Status::Idle => {
            let bite = div().absolute().top(px(-1.)).left(px(-1.)).size(px((side * 0.65).round()));
            d.bg(c).child(bite.rounded_full().bg(base))
        }
    }
}

/// [`face`] with the dot of its status on it, standing on `base` (opaque). Someone who is not
/// there wears none.
pub(super) fn worn(f: &Face, name: &str, s: Status, side: f32, base: Hsla, cx: &App) -> Div {
    let mark = ((side * 0.27).round()).clamp(8., 14.);
    let edge = if side < 32. { 2. } else { 3. };
    div().relative().flex_none().child(face(f, name, side, cx)).when(s != Status::Off, |d| {
        d.child(
            div()
                .absolute()
                .right(px(-edge))
                .bottom(px(-edge))
                .p(px(edge))
                .rounded_full()
                .bg(base)
                .child(dot(s, mark, base, cx)),
        )
    })
}

/// Your own face at the top of the page, and the menu under it.
pub(super) struct Mine {
    open: bool,
    note: Entity<InputState>,
    _subs: [Subscription; 2],
}

impl Mine {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let note = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(t("friends.note_placeholder"))
                .validate(|s, _| s.chars().count() <= NOTE_MAX)
        });
        let friends = model(cx);
        let subs = [
            cx.subscribe_in(&note, window, |this: &mut Self, _, ev: &InputEvent, window, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    this.set_open(false, window, cx)
                }
            }),
            cx.observe(&friends, |_, _, cx| cx.notify()),
        ];
        Mine { open: false, note, _subs: subs }
    }

    /// The line is kept as the menu closes, however it does.
    fn set_open(&mut self, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.open == open {
            return;
        }
        self.open = open;
        let was = model(cx).read(cx).view.me.note.clone();
        if open {
            self.note.update(cx, |i, cx| i.set_value(was, window, cx));
        } else if let Some(note) = clean_note(&self.note.read(cx).value()).filter(|n| *n != was) {
            act(cx, move |s| async move { s.set_note(&note).await }, |(), _| {});
        }
        cx.notify();
    }
}

impl Render for Mine {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let me = model(cx).read(cx).view.me.clone();
        let theme = cx.theme();
        let base = theme.background;
        let ink = if self.open { theme.foreground } else { theme.muted_foreground };
        // Invisible shows on yourself: it is easy to forget.
        let own = worn(&me.face, &me.name, me.status, 32., base, cx).when(
            me.status == Status::Off,
            |d| {
                let ring = div().absolute().right(px(-3.)).bottom(px(-3.)).p(px(3.));
                d.child(ring.rounded_full().bg(base).child(dot(Status::Off, 9., base, cx)))
            },
        );
        // No wash under it: the dot stands on the page's own colour.
        let clear = gpui::transparent_black();
        let bare = ButtonCustomVariant::new(cx).color(clear).hover(clear).active(clear);
        let trigger = button("friends-me")
            .custom(bare)
            .h(px(44.))
            .px(px(6.))
            .tooltip(t("friends.your_status"))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(own)
                    .child(icon("ArrowDown01Icon").size(px(14.)).text_color(ink)),
            );
        let this = cx.entity();
        Popover::new("friends-me-menu")
            .anchor(Anchor::TopRight)
            .open(self.open)
            .on_open_change(
                cx.listener(|this, open: &bool, window, cx| this.set_open(*open, window, cx)),
            )
            .trigger(trigger)
            .w(px(296.))
            .p_2()
            .rounded(theme::radius_xl())
            .content(move |_, _, cx| menu(&this, cx))
    }
}

/// One line of the menu: what stands at its left in a 20 px box, its words, and its right end.
fn line(
    id: &'static str,
    lead: AnyElement,
    label: String,
    hint: Option<String>,
    end: Option<AnyElement>,
    go: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    motion::hovered(id, move |h, _, cx| {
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

fn menu(this: &Entity<Mine>, cx: &mut App) -> AnyElement {
    let me = model(cx).read(cx).view.me.clone();
    let note = this.read(cx).note.clone();
    let theme = cx.theme();
    let (muted, primary, border) = (theme.muted_foreground, theme.primary, theme.border);
    let base = theme.popover;
    let rule = || div().h_px().mx_2().my_1().bg(border.opacity(0.6));
    let shut = |go: fn(&mut Window, &mut App)| {
        let this = this.clone();
        move |window: &mut Window, cx: &mut App| {
            this.update(cx, |m, cx| m.set_open(false, window, cx));
            go(window, cx)
        }
    };
    let choices = ALL.map(|s| {
        let (id, label, hint) = match s {
            Status::On => ("friends-on", word(s), None),
            Status::Idle => ("friends-idle", word(s), None),
            Status::Dnd => ("friends-dnd", word(s), Some(t("friends.dnd_hint"))),
            Status::Off => {
                ("friends-off", t("friends.invisible"), Some(t("friends.invisible_hint")))
            }
        };
        let tick = (me.status == s)
            .then(|| icon("Tick02Icon").size(px(16.)).text_color(primary).into_any_element());
        line(id, dot(s, 12., base, cx).into_any_element(), label, hint, tick, move |_, cx| {
            act(cx, move |f| async move { f.set_status(s).await }, |(), _| {})
        })
    });
    let share =
        |on: bool, cx: &App| act(cx, move |s| async move { s.set_sharing(on).await }, |(), _| {});
    let sharing = me.sharing;
    let glyph = |name| icon(name).size(px(18.)).text_color(muted).into_any_element();
    let switch = Switch::new("friends-sharing")
        .small()
        .checked(sharing)
        .on_click(move |on, _, cx| share(*on, cx));
    // The line is a click of its own, for the words beside it.
    let switch = div()
        .id("friends-sharing-box")
        .child(switch)
        .on_click(|_, _, cx| cx.stop_propagation())
        .into_any_element();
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
                        .child(div().border_b_1().border_color(border).child(
                            Input::new(&note).appearance(false).h(px(26.)).px_0().py_0().text_sm(),
                        )),
                ),
        )
        .child(rule())
        .children(choices)
        .child(rule())
        .child(line(
            "friends-share",
            glyph("MusicNote03Icon"),
            t("friends.shares"),
            None,
            Some(switch),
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
