//! A friend's card: who they are and how they are, what they left for you, their song, and what can
//! be done about it. The same one under their face in the title bar and in the list of everyone.

use std::rc::Rc;

use gpui::{div, prelude::*, px, AnyElement, App, Div, FontWeight, Hsla, SharedString};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::tooltip::Tooltip;
use gpui_component::{ActiveTheme as _, Icon, Sizable as _};
use limusic_core::friends::{track_of, Friend, Item, ItemKind, Track, MARKS};

use super::super::tracks::Hi;
use super::super::widgets::{button, cover, ghost, icon, icon_button};
use super::super::{bell, cards, motion, nav, stats};
use super::status::{flick, glyph, line, rule, word, worn};
use super::{
    act, body, emoji, fine, listen_with, mark_name, model, named, part, react, send, song_of,
};
use super::{show, Menu};
use crate::i18n::{t, tf};
use crate::theme;

/// Where a card stands: the two can be on screen at once, and each keeps its own ids.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Place {
    Bar,
    /// In the list, which has what waits at its top.
    Everyone,
}

impl Place {
    fn id(self, what: &str) -> SharedString {
        let place = if self == Place::Bar { "bar" } else { "all" };
        format!("friend-{place}-{what}").into()
    }

    /// What a card stands on.
    pub fn base(self, cx: &App) -> Hsla {
        let theme = cx.theme();
        let lift = if self == Place::Bar { 0. } else { 0.05 };
        theme.popover.blend(theme.foreground.opacity(lift))
    }
}

pub(super) fn card(f: &Friend, place: Place, cx: &mut App) -> AnyElement {
    let (more, left) = {
        let m = model(cx);
        let m = m.read(cx);
        let mut left = m.waiting();
        left.retain(|i| i.from == f.id && place == Place::Bar);
        (m.more.as_ref() == Some(&f.id), left)
    };
    let body = if more { options(f, place, cx) } else { song(f, left.is_empty(), place, cx) };
    let newest = left.first().map(|i| waits(i, f, place, cx));
    let others = (left.len() > 1).then(|| {
        let muted = cx.theme().muted_foreground;
        let label = tf("friends.more_waiting", &[("count", &(left.len() - 1).to_string())]);
        quiet(place.id("others"), muted, cx)
            .label(label)
            .self_start()
            .on_click(|_, window, cx| show(Menu::Everyone, window, cx))
    });
    div()
        .flex()
        .flex_col()
        .gap(px(10.))
        .child(head(f, more, place, cx))
        .when(!more, |d| d.children(newest).children(others))
        .children(body)
        .into_any_element()
}

fn head(f: &Friend, more: bool, place: Place, cx: &App) -> Div {
    let theme = cx.theme();
    let muted = theme.muted_foreground;
    let how = if f.note.is_empty() { word(f.status) } else { f.note.clone() };
    let id = f.id.clone();
    let dots = icon_button(
        place.id("more"),
        "MoreHorizontalIcon",
        16.,
        t("a11y.more_options"),
        if more { theme.foreground } else { muted },
        cx,
        move |_, _, cx| {
            model(cx).update(cx, |m, cx| {
                m.more = (m.more.as_ref() != Some(&id)).then(|| id.clone());
                m.reveal = true;
                cx.notify();
            })
        },
    );
    div()
        .flex()
        .items_center()
        .gap(px(10.))
        .child(worn(f, 32., place.base(cx), cx))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(body().truncate().font_weight(FontWeight::SEMIBOLD).child(f.name.clone()))
                .child(fine().line_clamp(2).text_ellipsis().text_color(muted).child(how)),
        )
        // Its glyph, not its box, ends where the rest does.
        .child(dots.size(px(24.)).flex_none().mr(px(-4.)))
}

/// A button of a card: one size for all of them.
fn small(id: SharedString) -> Button {
    button(id).xsmall().h(px(26.)).px(px(10.)).min_w_0()
}

/// One without a fill, its word on the card's left edge.
fn quiet(id: SharedString, ink: Hsla, cx: &App) -> Button {
    small(id).custom(ghost(ink, cx)).ml(px(-10.))
}

/// The round one that plays.
fn play_button(id: SharedString) -> Button {
    let sign = Icon::new(Hi("PlayIcon")).size(px(14.));
    small(id).icon(sign).w(px(36.)).px_0().flex_none().tooltip(t("player.play"))
}

/// Play next and Add to queue, the two halves of one button. `then` follows either.
pub(super) fn line_up(
    id: SharedString,
    track: &Track,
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
        motion::hovered(id.clone(), move |h, _, cx| {
            let theme = cx.theme();
            let ink = theme.muted_foreground.blend(theme.foreground.opacity(h.t));
            let el = div()
                .id(id)
                .w(px(26.))
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .map(|d| if next { d.rounded_l(round) } else { d.rounded_r(round) })
                .bg(theme.foreground.opacity(0.08 * h.t))
                .cursor_pointer()
                .tooltip(move |window, cx| Tooltip::new(label.clone()).build(window, cx))
                .on_click(move |_, _, cx| {
                    // It can stand on a row with a click of its own.
                    cx.stop_propagation();
                    nav::enqueue(cx, vec![song.clone()], next, None, None);
                    then(cx)
                })
                .child(icon(name).size(px(14.)).text_color(ink));
            h.track(el).into_any_element()
        })
    };
    let border = cx.theme().border;
    div()
        .h(px(26.))
        .flex_none()
        .flex()
        .rounded(round)
        .border_1()
        .border_color(border)
        .child(half(true))
        .child(div().w_px().h_full().bg(border))
        .child(half(false))
}

/// A song's cover, `side` across, with a play sign on it as far as the pointer is in.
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

/// Their song, or their last one: a click plays it.
fn about_song(
    label: String,
    track: &Track,
    id: SharedString,
    end: Option<AnyElement>,
    go: Rc<dyn Fn(&mut App)>,
    cx: &App,
) -> AnyElement {
    let (track, muted) = (track.clone(), cx.theme().muted_foreground);
    let whole = motion::hovered(id.clone(), move |h, _, cx| {
        let art = played(&track, 44., h.t, cx);
        let words = div()
            .flex_1()
            .min_w_0()
            .child(fine().truncate().text_color(muted).child(label))
            .child(body().truncate().font_weight(FontWeight::MEDIUM).child(track.title.clone()))
            .child(fine().truncate().text_color(muted).child(track.artist.clone()));
        let el = div()
            .id(id)
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(10.))
            .cursor_pointer()
            .on_click(move |_, _, cx| go(cx))
            .child(art)
            .child(words);
        h.track(el).into_any_element()
    });
    div().flex().items_center().gap_1().child(whole).children(end).into_any_element()
}

/// What they play and what can be done with it; without a song, what they played last. `first`:
/// nothing above it asks for more.
fn song(f: &Friend, first: bool, place: Place, cx: &mut App) -> Vec<AnyElement> {
    let mut out = Vec::new();
    let row = || div().flex().items_center().gap(px(6.));
    if let Some(s) = f.now.as_ref().or(f.last.as_ref()) {
        let label = match f.now {
            Some(_) => t("friends.listening_to"),
            None => {
                let last = t("friends.last_played");
                super::since(s.at, &dates(cx)).map_or(last.clone(), |ago| format!("{last} · {ago}"))
            }
        };
        let song = song_of(&s.track);
        let go: Rc<dyn Fn(&mut App)> = Rc::new(move |cx| cards::play_song(song.clone(), cx));
        out.push(about_song(label, &s.track, place.id("song"), None, go.clone(), cx));
        let play = play_button(place.id("play"))
            .map(|b| if first { b.primary() } else { b.outline() })
            .on_click(move |_, _, cx| go(cx));
        let join = f.now.is_some().then(|| {
            let (with, asking) = (f.clone(), model(cx).read(cx).view.asked.contains_key(&f.id));
            small(place.id("join"))
                .outline()
                .flex_1()
                .label(t(if asking { "friends.asking" } else { "friends.listen_along" }))
                .when(!asking, |b| b.on_click(move |_, _, cx| listen_with(&with, cx)))
        });
        let line_up = line_up(place.id("line-up"), &s.track, |_| {}, cx);
        out.push(row().child(play).child(line_up).children(join).into_any_element());
    }
    if let Some(s) = &f.now {
        out.push(marks(&f.id, &s.track, place, cx));
    } else if plays(cx) {
        let to = f.id.clone();
        let send = small(place.id("send"))
            .outline()
            .label(t("friends.send_playing"))
            .on_click(move |_, _, cx| send::playing_to(vec![to.clone()], cx));
        out.push(row().child(send.flex_1()).into_any_element());
    }
    out
}

/// Something plays here that can be sent.
fn plays(cx: &App) -> bool {
    let now = cx.global::<nav::Ui>().playback.read(cx).now.clone();
    now.as_ref().is_some_and(|s| track_of(s).is_some())
}

fn dates(cx: &App) -> stats::Dates {
    let lang = nav::state(cx).db.get_setting("locale");
    stats::Dates::new(crate::i18n::current(lang.as_deref()))
}

/// The five emoji for one song of theirs, the one you gave it lit.
pub(super) fn marks(friend: &str, track: &Track, place: Place, cx: &App) -> AnyElement {
    let fg = cx.theme().foreground;
    let m = model(cx);
    let chosen = m.read(cx).view.mark(friend, &track.id).map(str::to_owned);
    let all = MARKS.map(|m| {
        let (friend, track) = (friend.to_owned(), track.clone());
        let on = chosen.as_deref() == Some(m);
        let id = place.id(&format!("{m}-{}", track.id));
        motion::hovered(id.clone(), move |h, _, _| {
            let el = div()
                .id(id)
                .size(px(28.))
                .rounded_full()
                .bg(fg.opacity(if on { 0.16 } else { 0.08 * h.t }))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .tooltip(move |window, cx| Tooltip::new(mark_name(m)).build(window, cx))
                .on_click(move |_, _, cx| react(friend.clone(), track.clone(), m, cx))
                .child(emoji(m, 18.));
            h.track(el).into_any_element()
        })
    });
    div().flex().justify_between().children(all).into_any_element()
}

/// Something they left: a song, or a question that wants a yes.
fn waits(item: &Item, from: &Friend, place: Place, cx: &mut App) -> AnyElement {
    let theme = cx.theme();
    let (fg, muted) = (theme.foreground, theme.muted_foreground);
    let at = |what: &str| place.id(&format!("{what}-{}", item.id));
    let gone = item.id.clone();
    let away = move |cx: &mut App| super::put_away(&gone, cx);
    let boxed = div()
        .p(px(10.))
        .flex()
        .flex_col()
        .gap(px(10.))
        .rounded(theme::radius_lg())
        .bg(fg.opacity(0.06));
    let yes = super::action_of(item);
    let Some(track) = item.track.as_ref().filter(|_| item.kind == ItemKind::Song) else {
        let (line, hint) = match item.kind {
            ItemKind::Room => ("friends.invites", "friends.invites_hint"),
            _ => ("friends.knocks", "friends.knocks_hint"),
        };
        let words = div()
            .child(body().child(named(line, &from.name, fg)))
            .child(fine().mt(px(2.)).text_color(muted).child(t(hint)));
        let yes = yes.map(|(label, go)| {
            small(at("yes")).primary().label(label).on_click(move |_, _, cx| go(cx))
        });
        let no = small(at("no"))
            .custom(ghost(muted, cx))
            .label(t("friends.not_now"))
            .on_click(move |_, _, cx| away(cx));
        return boxed
            .child(words)
            .child(div().flex().gap_2().children(yes).child(no))
            .into_any_element();
    };
    let done = model(cx).read(cx).is_done(&item.id);
    let ago = bell::ago(item.at, chrono::Utc::now().timestamp(), &dates(cx));
    let said = t("friends.sent_you");
    let play = yes.map_or_else(|| Rc::new(|_: &mut App| {}) as Rc<dyn Fn(&mut App)>, |(_, go)| go);
    let cross = icon_button(at("away"), "Cancel01Icon", 14., t("common.remove"), muted, cx, {
        move |_, _, cx| away(cx)
    });
    let cross = cross.size(px(24.)).flex_none().mr(px(-4.)).into_any_element();
    let (go, i) = (play.clone(), item.clone());
    // Played or queued: what is left to say is how it was.
    let foot = match done {
        true => marks(&from.id, track, place, cx),
        false => div()
            .flex()
            .gap(px(6.))
            .child(play_button(at("play")).primary().on_click(move |_, _, cx| go(cx)))
            .child(line_up(at("line-up"), track, move |cx| super::done(&i, cx), cx))
            .into_any_element(),
    };
    boxed
        .child(about_song(format!("{said} · {ago}"), track, at("song"), Some(cross), play, cx))
        .child(foot)
        .into_any_element()
}

/// What else can be done about a friend, in place of the song.
fn options(f: &Friend, place: Place, cx: &mut App) -> Vec<AnyElement> {
    let theme = cx.theme();
    let (muted, red) = (theme.muted_foreground, theme.danger);
    let see = {
        let id = f.id.clone();
        move |on: bool, cx: &mut App| {
            let id = id.clone();
            act(cx, move |s| async move { s.set_shows(&id, on).await }, |(), _| {})
        }
    };
    let (shows, flip) = (f.shows, see.clone());
    let mut rows = vec![line(
        place.id("sees"),
        glyph("ViewIcon", muted),
        t("friends.sees"),
        None,
        Some(flick(place.id("sees-switch"), shows, see)),
        move |_, cx| flip(!shows, cx),
    )];
    if plays(cx) {
        let to = f.id.clone();
        rows.push(line(
            place.id("send"),
            glyph("SendIcon", muted),
            t("friends.send_playing"),
            None,
            None,
            move |_, cx| send::playing_to(vec![to.clone()], cx),
        ));
    }
    let told = f.id.clone();
    let report = line(
        place.id("report"),
        glyph("Alert02Icon", muted),
        t("friends.report"),
        None,
        None,
        move |_, cx| {
            let id = told.clone();
            let thanks = |(), cx: &mut App| super::toast::success(cx, t("friends.reported"));
            act(cx, move |s| async move { s.report(&id).await }, thanks)
        },
    );
    let leave = |what, name, key, ink, block| {
        let f = f.clone();
        line(place.id(what), glyph(name, ink), t(key), None, None, move |window, cx| {
            show(Menu::Shut, window, cx);
            part(f.clone(), block, window, cx)
        })
    };
    rows.push(rule(cx).into_any_element());
    rows.push(report);
    rows.push(leave("block", "UserBlock01Icon", "friends.block", muted, true));
    let remove = leave("remove", "UserRemove01Icon", "friends.remove", red, false);
    rows.push(div().text_color(red).child(remove).into_any_element());
    // The words stand under the name's left edge less the wash, which runs past it.
    vec![div().mx(px(-8.)).mb(px(-4.)).flex().flex_col().children(rows).into_any_element()]
}
