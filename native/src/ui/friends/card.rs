//! A friend's card, under their face in the title bar: who they are, what they left for you, their
//! song and what can be done with it. The side panel (`panel.rs`) draws with the same parts.

use std::rc::Rc;

use gpui::{div, prelude::*, px, AnyElement, App, Div, FontWeight, SharedString};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::menu::{PopupMenu, PopupMenuItem};
use gpui_component::tooltip::Tooltip;
use gpui_component::{ActiveTheme as _, Disableable as _, Icon, Side, Sizable as _};
use limusic_core::friends::{track_of, Friend, Item, ItemKind, Track};

use super::super::tracks::Hi;
use super::super::widgets::{button, cover, ghost, icon, icon_button};
use super::super::{bell, cards, motion, nav, stats};
use super::status::{colour, word, worn};
use super::{
    act, ask, body, call, dismiss, fine, hidden, invite, listen_with, model, named, open_panel,
    part, send, song_of, Call,
};
use crate::i18n::{t, tf};
use crate::theme;

pub(super) const WIDTH: f32 = 280.;

/// The buttons of a card run from edge to edge, all as high as this.
const TALL: f32 = 28.;

fn at(what: &str) -> SharedString {
    format!("friend-card-{what}").into()
}

pub(super) fn card(f: &Friend, cx: &mut App) -> AnyElement {
    let mut left = model(cx).read(cx).waiting();
    left.retain(|i| i.from == f.id);
    let muted = cx.theme().muted_foreground;
    let newest = left.first().map(|i| waits(i, f, cx));
    let others = (left.len() > 1).then(|| {
        button(at("others"))
            .custom(ghost(muted, cx))
            .xsmall()
            .h(px(24.))
            .px_2()
            .self_start()
            .label(tf("friends.more_waiting", &[("count", &(left.len() - 1).to_string())]))
            .on_click(|_, window, cx| open_panel(window, cx))
    });
    let head =
        div().flex().items_center().gap(px(10.)).child(worn(f, 32., cx.theme().popover, cx)).child(
            div()
                .flex_1()
                .min_w_0()
                .child(body().truncate().font_weight(FontWeight::SEMIBOLD).child(f.name.clone()))
                .child(fine().line_clamp(2).text_ellipsis().text_color(muted).child(how(f))),
        );
    div()
        .flex()
        .flex_col()
        .gap(px(10.))
        .child(head)
        .children(newest)
        .children(others)
        .children(song(f, left.is_empty(), cx))
        .into_any_element()
}

/// The line under a name: their own, else how they are.
pub(super) fn how(f: &Friend) -> String {
    if f.note.is_empty() {
        word(f.status)
    } else {
        f.note.clone()
    }
}

/// A button of a card with words on it.
fn wide(id: SharedString) -> Button {
    button(id).xsmall().w_full().h(px(TALL)).min_w_0()
}

/// Play next and Add to queue, the two halves of one button: in words across a card, or as two
/// icons at the end of a row. `then` follows either.
pub(super) fn line_up(
    id: SharedString,
    track: &Track,
    words: bool,
    then: impl Fn(&mut App) + Clone + 'static,
    cx: &App,
) -> Div {
    let round = cx.theme().radius_full();
    let half = |next: bool| {
        let (what, name, label) = match next {
            true => ("next", "ArrowUpNarrowWideIcon", t("player.play_next")),
            false => ("last", "ArrowDownWideNarrowIcon", t("player.add_to_queue")),
        };
        let id = SharedString::from(format!("{id}-{what}"));
        let (song, then) = (song_of(track), then.clone());
        let half = motion::hovered(id.clone(), move |h, _, cx| {
            let theme = cx.theme();
            let ink = theme.muted_foreground.blend(theme.foreground.opacity(h.t));
            let tip = label.clone();
            let el = div()
                .id(id)
                .size_full()
                .px_2()
                .flex()
                .items_center()
                .justify_center()
                .map(|d| if next { d.rounded_l(round) } else { d.rounded_r(round) })
                .bg(theme.foreground.opacity(0.08 * h.t))
                .cursor_pointer()
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                .on_click(move |_, _, cx| {
                    // It can stand on a row with a click of its own.
                    cx.stop_propagation();
                    nav::enqueue(cx, vec![song.clone()], next, None, None);
                    then(cx)
                })
                .child(match words {
                    true => div()
                        .min_w_0()
                        .truncate()
                        .text_size(px(12.))
                        .text_color(theme.foreground)
                        .child(label)
                        .into_any_element(),
                    false => icon(name).size(px(14.)).text_color(ink).into_any_element(),
                });
            h.track(el).into_any_element()
        });
        div().h_full().map(|d| if words { d.flex_1().min_w_0() } else { d.w(px(28.)) }).child(half)
    };
    let theme = cx.theme();
    div()
        .flex()
        .flex_none()
        .map(|d| if words { d.w_full().h(px(TALL)) } else { d.h(px(24.)) })
        .rounded(round)
        .border_1()
        .border_color(theme.border)
        .child(half(true))
        .child(div().w_px().h_full().flex_none().bg(theme.border))
        .child(half(false))
}

/// A song's cover, `side` across, with a play sign on it as far as `lit`.
pub(super) fn played(track: &Track, side: f32, lit: f32, cx: &App) -> AnyElement {
    let r = theme::radius_md();
    let sign = icon("PlayIcon").size(px(16.)).text_color(gpui::white());
    let over = div().absolute().inset_0().rounded(r).bg(gpui::black().opacity(0.5)).opacity(lit);
    div()
        .relative()
        .flex_none()
        .child(cover(&song_of(track), side, r, 226, cx))
        .child(over.flex().items_center().justify_center().child(sign))
        .into_any_element()
}

/// A song on a card, in a box of its own: a click anywhere on it plays it. `lead` stands before the
/// label, `end` in the corner.
fn about(
    id: SharedString,
    lead: Option<AnyElement>,
    label: String,
    track: &Track,
    end: Option<AnyElement>,
    go: Rc<dyn Fn(&mut App)>,
) -> AnyElement {
    let track = track.clone();
    motion::hovered(id.clone(), move |h, _, cx| {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let label = div()
            .flex()
            .items_center()
            .gap_1()
            .text_color(muted)
            .children(lead)
            .child(fine().flex_1().min_w_0().truncate().child(label))
            .children(end);
        let el = div()
            .id(id)
            .p_2()
            .flex()
            .items_center()
            .gap(px(10.))
            .rounded(theme::radius_lg())
            .bg(theme.foreground.opacity(0.05 + 0.04 * h.t))
            .cursor_pointer()
            .on_click(move |_, _, cx| go(cx))
            .child(played(&track, 48., 0.7 + 0.3 * h.t, cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(label)
                    .child(
                        body()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .child(track.title.clone()),
                    )
                    .child(fine().truncate().text_color(muted).child(track.artist.clone())),
            );
        h.track(el).into_any_element()
    })
    .into_any_element()
}

/// What they play and what can be done with it; without a song, what they played last. `first`:
/// nothing above it asks for more.
fn song(f: &Friend, first: bool, cx: &mut App) -> Vec<AnyElement> {
    let mut out = Vec::new();
    if let Some(s) = f.now.as_ref().or(f.last.as_ref()) {
        let (lead, label) = match f.now {
            Some(_) => {
                let ink = colour(f.status, cx);
                let note = icon("Music02IconFill").size(px(11.)).text_color(ink);
                (Some(note.into_any_element()), t("friends.listening_to"))
            }
            None => (None, last_played(s.at, &dates(cx))),
        };
        let song = song_of(&s.track);
        let go: Rc<dyn Fn(&mut App)> = Rc::new(move |cx| cards::play_song(song.clone(), cx));
        out.push(about(at("song"), lead, label, &s.track, None, go));
        if first {
            let line_up = line_up(at("line-up"), &s.track, true, |_| {}, cx);
            out.push(line_up.into_any_element());
        }
    }
    let asking = model(cx).read(cx).view.asked.contains_key(&f.id);
    if joinable(f, cx) {
        let with = f.clone();
        let join = wide(at("join"))
            .icon(
                Icon::new(Hi(if asking { "Cancel01Icon" } else { "HeadphonesIcon" })).size(px(14.)),
            )
            .label(t(if asking { "friends.asking" } else { "friends.listen_along" }))
            .when(asking, |b| b.tooltip(t("friends.stop_asking")))
            .map(|b| if first && !asking { b.primary() } else { b.outline() })
            .on_click(move |_, _, cx| listen_with(&with, cx));
        out.push(join.into_any_element());
    } else if f.now.is_none() && plays(cx) {
        let to = f.id.clone();
        let send = wide(at("send"))
            .outline()
            .icon(Icon::new(Hi("SendIcon")).size(px(14.)))
            .label(t("friends.send_playing"))
            .on_click(move |_, _, cx| send::playing_to(vec![to.clone()], cx));
        out.push(send.into_any_element());
    }
    let called = call(f, cx);
    if matches!(called, Call::Can | Call::Called) {
        let (who, done) = (f.clone(), called == Call::Called);
        let glyph = if done { "Tick02Icon" } else { "UserGroup02Icon" };
        let invite = wide(at("invite"))
            .outline()
            .icon(Icon::new(Hi(glyph)).size(px(14.)))
            .label(t(if done { "friends.invited" } else { "friends.invite_along" }))
            .disabled(done)
            .on_click(move |_, _, cx| invite(&who, cx));
        out.push(invite.into_any_element());
    }
    out
}

/// They play something and nobody is in a room yet, or they were asked and have not answered.
pub(super) fn joinable(f: &Friend, cx: &App) -> bool {
    let in_room = super::super::together::model(cx).read(cx).in_room();
    f.now.is_some() && !in_room || model(cx).read(cx).view.asked.contains_key(&f.id)
}

pub(super) fn last_played(at: i64, dates: &stats::Dates) -> String {
    let last = t("friends.last_played");
    super::since(at, dates).map_or(last.clone(), |ago| format!("{last} · {ago}"))
}

/// Something plays here that can be sent.
pub(super) fn plays(cx: &App) -> bool {
    let now = cx.global::<nav::Ui>().playback.read(cx).now.clone();
    now.as_ref().is_some_and(|s| track_of(s).is_some())
}

pub(super) fn dates(cx: &App) -> stats::Dates {
    let lang = nav::state(cx).db.get_setting("locale");
    stats::Dates::new(crate::i18n::current(lang.as_deref()))
}

/// Something they left: a song, or a question that wants a yes.
fn waits(item: &Item, from: &Friend, cx: &mut App) -> AnyElement {
    let theme = cx.theme();
    let (fg, muted) = (theme.foreground, theme.muted_foreground);
    let gone = item.id.clone();
    let away = move |cx: &mut App| dismiss(vec![gone.clone()], cx);
    let yes = super::action_of(item);
    if let (ItemKind::Song, Some(track), Some((_, go))) = (item.kind, &item.track, &yes) {
        let ago = bell::ago(item.at, chrono::Utc::now().timestamp(), &dates(cx));
        let said = format!("{} · {ago}", t("friends.sent_you"));
        let done = away.clone();
        let cross = icon_button(at("away"), "Cancel01Icon", 12., t("common.remove"), muted, cx, {
            move |_, _, cx| away(cx)
        });
        let cross = cross.size(px(15.)).flex_none().into_any_element();
        return div()
            .flex()
            .flex_col()
            .gap_2()
            .child(about(at("sent"), None, said, track, Some(cross), go.clone()))
            .child(line_up(at("sent-line-up"), track, true, done, cx))
            .into_any_element();
    }
    let (line, hint) = match item.kind {
        ItemKind::Room => ("friends.invites", "friends.invites_hint"),
        _ => ("friends.knocks", "friends.knocks_hint"),
    };
    let yes = yes
        .map(|(label, go)| wide(at("yes")).primary().label(label).on_click(move |_, _, cx| go(cx)));
    let no =
        wide(at("no")).outline().label(t("friends.not_now")).on_click(move |_, _, cx| away(cx));
    let half = |b: Button| div().flex_1().min_w_0().child(b);
    div()
        .p(px(10.))
        .flex()
        .flex_col()
        .gap(px(10.))
        .rounded(theme::radius_lg())
        .bg(fg.opacity(0.05))
        .child(
            div()
                .child(body().child(named(line, &from.name, fg)))
                .child(fine().mt(px(2.)).text_color(muted).child(t(hint))),
        )
        .child(div().flex().gap_2().children(yes.map(half)).child(half(no)))
        .into_any_element()
}

/// What can be done about a friend: the menu of their row in the side panel.
pub(super) fn menu(menu: PopupMenu, id: &str, cx: &App) -> PopupMenu {
    let m = model(cx);
    let view = &m.read(cx).view;
    let Some(f) = view.friend(id).cloned() else { return menu };
    let item = |key: &str, glyph| PopupMenuItem::new(t(key)).icon(Icon::new(Hi(glyph)));
    let mut menu = menu.min_w(px(200.)).check_side(Side::Right);
    let mut any = false;
    let asking = view.asked.contains_key(id);
    if joinable(&f, cx) {
        let with = f.clone();
        let along = match asking {
            true => item("friends.stop_asking", "Cancel01Icon"),
            false => item("friends.listen_along", "HeadphonesIcon"),
        };
        menu = menu.item(along.on_click(move |_, _, cx| listen_with(&with, cx)));
        any = true;
    }
    match call(&f, cx) {
        Call::Can => {
            let who = f.clone();
            let call = item("friends.invite_along", "UserGroup02Icon");
            menu = menu.item(call.on_click(move |_, _, cx| invite(&who, cx)));
            any = true;
        }
        Call::Called => {
            menu = menu.item(item("friends.invited", "Tick02Icon").disabled(true));
            any = true;
        }
        Call::No | Call::Here => {}
    }
    if plays(cx) {
        let to = f.id.clone();
        let send = item("friends.send_playing", "SendIcon");
        menu = menu.item(send.on_click(move |_, _, cx| send::playing_to(vec![to.clone()], cx)));
        any = true;
    }
    if any {
        menu = menu.separator();
    }
    let (who, shows) = (f.id.clone(), f.shows);
    let sees = item("friends.sees", "ViewIcon").checked(shows).on_click(move |_, _, cx| {
        let id = who.clone();
        act(cx, move |s| async move { s.set_shows(&id, !shows).await }, hidden)
    });
    let who = f.clone();
    let report = item("friends.report", "Alert02Icon").on_click(move |_, window, cx| {
        let title = tf("friends.report_title", &[("name", &who.name)]);
        let (desc, ok, id) = (t("friends.report_desc"), t("friends.report"), who.id.clone());
        ask(title, desc, ok, "Alert02Icon", false, window, cx, move |_, cx| {
            let id = id.clone();
            let thanks = |(), cx: &mut App| super::toast::success(cx, t("friends.reported"));
            act(cx, move |s| async move { s.report(&id).await }, thanks)
        })
    });
    let leave = |key, glyph, block| {
        let f = f.clone();
        item(key, glyph).on_click(move |_, window, cx| part(f.clone(), block, window, cx))
    };
    menu.item(sees)
        .separator()
        .item(report)
        .item(leave("friends.block", "UserBlock01Icon", true))
        .item(leave("friends.remove", "UserRemove01Icon", false).danger(true))
}
