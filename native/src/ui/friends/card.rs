//! A friend's card: who they are and how they are, what they left for you, their song, and what can
//! be done about it. The same one under their face in the title bar and in the list of everyone.

use std::rc::Rc;

use gpui::{div, prelude::*, px, AnyElement, App, Div, FontWeight, Hsla, SharedString};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::tooltip::Tooltip;
use gpui_component::ActiveTheme as _;
use limusic_core::friends::{track_of, Friend, Item, ItemKind, Track, MARKS};

use super::super::widgets::{button, cover, ghost, icon, icon_button};
use super::super::{bell, cards, motion, nav, stats};
use super::status::{flick, line, rule, word, worn};
use super::{act, emoji, listen_with, mark_name, model, named, part, react, send, song_of};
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
        .gap_3()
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
        .gap_3()
        .child(worn(f, 40., place.base(cx), cx))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(div().truncate().font_weight(FontWeight::SEMIBOLD).child(f.name.clone()))
                .child(div().line_clamp(2).text_ellipsis().text_xs().text_color(muted).child(how)),
        )
        // Its glyph, not its box, ends where the rest does.
        .child(dots.size(px(28.)).flex_none().mr(px(-6.)))
}

/// A button of a card: one size for all of them.
fn small(id: SharedString) -> Button {
    button(id).h(px(30.)).px_3().text_xs().min_w_0()
}

/// One without a fill, its word on the card's left edge.
fn quiet(id: SharedString, ink: Hsla, cx: &App) -> Button {
    small(id).custom(ghost(ink, cx)).ml(px(-8.)).px_2()
}

/// A song's cover, `side` across, with a play sign on it as far as the pointer is in.
pub(super) fn played(track: &Track, side: f32, lit: f32, cx: &App) -> AnyElement {
    let r = theme::radius_md();
    let sign = icon("PlayIcon").size(px(20.)).text_color(gpui::white());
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
        let art = played(&track, 52., h.t, cx);
        let words = div()
            .flex_1()
            .min_w_0()
            .child(div().truncate().text_xs().text_color(muted).child(label))
            .child(
                div()
                    .truncate()
                    .text_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .child(track.title.clone()),
            )
            .child(div().truncate().text_xs().text_color(muted).child(track.artist.clone()));
        let el = div()
            .id(id)
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap_3()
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
    let muted = cx.theme().muted_foreground;
    let mut out = Vec::new();
    if let Some(s) = f.now.as_ref().or(f.last.as_ref()) {
        let label = match f.now {
            Some(_) => t("friends.listening_to"),
            None => {
                let last = t("friends.last_played");
                super::since(s.at, &dates(cx)).map_or(last.clone(), |ago| format!("{last} · {ago}"))
            }
        };
        let (play, queue) = (song_of(&s.track), song_of(&s.track));
        let queue = icon_button(
            place.id("queue"),
            "ArrowDownWideNarrowIcon",
            16.,
            t("player.add_to_queue"),
            muted,
            cx,
            move |_, _, cx| nav::enqueue(cx, vec![queue.clone()], false, None, None),
        );
        let queue = queue.size(px(28.)).flex_none().mr(px(-6.)).into_any_element();
        let go = Rc::new(move |cx: &mut App| cards::play_song(play.clone(), cx));
        out.push(about_song(label, &s.track, place.id("song"), Some(queue), go, cx));
    }
    let row = div().flex().gap_2();
    if let Some(s) = &f.now {
        let (play, with) = (song_of(&s.track), f.clone());
        let asking = model(cx).read(cx).view.asked.contains_key(&f.id);
        let label = t(if asking { "friends.asking" } else { "friends.listen_along" });
        let play = small(place.id("play"))
            .map(|b| if first { b.primary() } else { b.outline() })
            .label(t("player.play"))
            .on_click(move |_, _, cx| cards::play_song(play.clone(), cx));
        let join = small(place.id("join"))
            .outline()
            .label(label)
            .when(!asking, |b| b.on_click(move |_, _, cx| listen_with(&with, cx)));
        // Each its word and half of what is left: in some languages one is much the longer.
        out.push(row.child(play.flex_auto()).child(join.flex_auto()).into_any_element());
        out.push(marks(&f.id, &s.track, place, cx));
    } else if plays(cx) {
        let to = f.id.clone();
        let send = small(place.id("send"))
            .outline()
            .label(t("friends.send_playing"))
            .on_click(move |_, _, cx| send::playing_to(vec![to.clone()], cx));
        out.push(row.child(send.flex_1()).into_any_element());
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
                .size(px(36.))
                .rounded_full()
                .bg(fg.opacity(if on { 0.16 } else { 0.08 * h.t }))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .tooltip(move |window, cx| Tooltip::new(mark_name(m)).build(window, cx))
                .on_click(move |_, _, cx| react(friend.clone(), track.clone(), m, cx))
                .child(emoji(m, 22.));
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
    let boxed =
        div().p_3().flex().flex_col().gap_3().rounded(theme::radius_lg()).bg(fg.opacity(0.06));
    let yes = super::action_of(item);
    let Some(track) = item.track.as_ref().filter(|_| item.kind == ItemKind::Song) else {
        let (line, hint) = match item.kind {
            ItemKind::Room => ("friends.invites", "friends.invites_hint"),
            _ => ("friends.knocks", "friends.knocks_hint"),
        };
        let words = div()
            .child(div().text_sm().child(named(line, &from.name, fg)))
            .child(div().mt_1().text_xs().text_color(muted).child(t(hint)));
        let yes = yes.map(|(label, go)| {
            small(at("yes")).primary().label(label).px_4().on_click(move |_, _, cx| go(cx))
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
    let cross = cross.size(px(28.)).flex_none().mr(px(-6.)).into_any_element();
    let (go, i, queued) = (play.clone(), item.clone(), song_of(track));
    // Played or queued: what is left to say is how it was.
    let foot = match done {
        true => marks(&from.id, track, place, cx),
        false => div()
            .flex()
            .gap_2()
            .child(
                small(at("play"))
                    .primary()
                    .label(t("player.play"))
                    .px_4()
                    .on_click(move |_, _, cx| go(cx)),
            )
            .child(small(at("queue")).outline().label(t("player.add_to_queue")).on_click(
                move |_, _, cx| {
                    super::done(&i, cx);
                    nav::enqueue(cx, vec![queued.clone()], false, None, None)
                },
            ))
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
    let glyph = |name, ink| icon(name).size(px(18.)).text_color(ink).into_any_element();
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
