//! The list of everyone, under the last button of the title bar's row: what waits for you, who is
//! here and who is not. A click on somebody unfolds their card in place. Before there is a profile
//! it says what this is; before there is a friend, how to get one.

use std::rc::Rc;

use gpui::{div, prelude::*, px, AnyElement, App, Div, FontWeight, Hsla, SharedString, Window};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{ActiveTheme as _, Icon};
use limusic_core::friends::{Friend, Item, ItemKind, Phase, Song, Status, Track};

use super::super::tracks::Hi;
use super::super::widgets::{button, cover, ghost, icon, icon_button};
use super::super::{bell, motion, nav, skeleton, stats, topbar};
use super::card::{card, marks, played, Place};
use super::status::{word, worn};
use super::{add, face, model, profile, show, song_of, Face, Menu};
use crate::i18n::{t, tf};
use crate::theme;

pub(super) const WIDTH: f32 = 344.;
/// From the edge of the panel to a row's wash, and from there to what is in it.
const EDGE: f32 = 8.;

pub(super) fn panel(window: &mut Window, cx: &mut App) -> AnyElement {
    let (phase, signed_out, friends, waiting, unfolded, list) = {
        let m = model(cx);
        let m = m.read(cx);
        let v = &m.view;
        let unfolded = m.unfolded.clone();
        (v.phase, v.signed_out, v.friends.clone(), m.waiting(), unfolded, m.list.clone())
    };
    if phase == Phase::Off {
        return intro(signed_out, cx);
    }
    let here = |f: &Friend| f.status != Status::Off;
    // As in the title bar, who is listening first. Of the others, the latest to stop.
    let on: Vec<Friend> = model(cx).read(cx).faces().into_iter().filter(here).collect();
    let mut off: Vec<Friend> = friends.iter().filter(|f| !here(f)).cloned().collect();
    off.sort_by_key(|f| std::cmp::Reverse(f.last.as_ref().map(|s| s.at)));

    let alone = friends.is_empty();
    if alone && phase != Phase::Connecting {
        return empty(note(phase, cx), cx);
    }
    let head = div()
        .h(px(56.))
        .pl_4()
        .pr_3()
        .flex()
        .items_center()
        .gap_3()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .font_family(theme::heading())
                .font_weight(FontWeight::SEMIBOLD)
                .child(t("friends.title")),
        )
        .when(!alone, |d| {
            d.child(
                button("friends-add")
                    .outline()
                    .icon(Icon::new(Hi("UserAdd01Icon")))
                    .label(t("friends.add"))
                    .flex_none()
                    .h(px(32.))
                    .px_3()
                    .text_xs()
                    .on_click(|_, window, cx| {
                        show(Menu::Shut, window, cx);
                        add::open(window, cx)
                    }),
            )
        });
    let mut rows: Vec<AnyElement> = Vec::new();
    rows.extend(note(phase, cx).map(|n| n.mb_1().into_any_element()));
    if alone {
        rows.extend((0..3).map(|_| skeleton::row(true).into_any_element()));
    }
    let lang = nav::state(cx).db.get_setting("locale");
    let dates = stats::Dates::new(crate::i18n::current(lang.as_deref()));
    let left: Vec<_> = waiting
        .iter()
        .filter_map(|i| {
            let from = model(cx).read(cx).view.friend(&i.from).cloned()?;
            Some(left(i, from, &dates, cx))
        })
        .collect();
    if !left.is_empty() {
        rows.push(title("friends.for_you", None, cx).into_any_element());
        rows.extend(left);
    }
    // shortcut: every friend is a row that is built, on screen or not; a virtual list when somebody
    // with the full 200 finds it slow.
    for (key, all) in [("friends.online", on), ("friends.offline", off)] {
        if all.is_empty() {
            continue;
        }
        rows.push(title(key, Some(all.len()), cx).into_any_element());
        for f in all {
            let open = unfolded.as_ref() == Some(&f.id);
            if open && model(cx).update(cx, |m, _| std::mem::take(&mut m.reveal)) {
                list.scroll_to_item(rows.len());
            }
            rows.push(if open { open_card(&f, cx) } else { row(f, &dates, cx) });
        }
    }
    let tall = (f32::from(window.viewport_size().height) - 200.).min(520.);
    div()
        .flex()
        .flex_col()
        .child(head)
        .child(
            div()
                .id("friends-everyone-list")
                .max_h(px(tall))
                .overflow_y_scroll()
                .track_scroll(&list)
                .px(px(EDGE))
                .pb(px(EDGE))
                .flex()
                .flex_col()
                .children(rows.into_iter().map(|r| div().flex_none().child(r))),
        )
        .into_any_element()
}

fn title(key: &str, count: Option<usize>, cx: &App) -> Div {
    div()
        .px(px(EDGE))
        .pt_2()
        .pb_1()
        .flex()
        .gap_1p5()
        .text_xs()
        .font_weight(FontWeight::MEDIUM)
        .text_color(cx.theme().muted_foreground)
        .child(div().min_w_0().truncate().child(t(key)))
        .children(count.map(|n| div().flex_none().opacity(0.6).child(n.to_string())))
}

/// Why the list may be behind.
fn note(phase: Phase, cx: &App) -> Option<Div> {
    let (glyph, text, again) = match phase {
        Phase::Offline => ("WifiDisconnected01Icon", t("friends.offline_note"), true),
        Phase::Full => ("InformationCircleIcon", t("friends.full_note"), true),
        Phase::Update => ("InformationCircleIcon", t("friends.update_note"), false),
        _ if topbar::private(cx) => ("IncognitoIcon", t("friends.private_on"), false),
        _ => return None,
    };
    let theme = cx.theme();
    Some(
        div()
            .px_3()
            .py_2()
            .flex()
            .items_center()
            .gap_3()
            .rounded(theme::radius_lg())
            .bg(theme.foreground.opacity(0.06))
            .text_xs()
            .child(icon(glyph).size(px(16.)).flex_none().text_color(theme.muted_foreground))
            .child(div().flex_1().min_w_0().child(text))
            .when(again, |d| {
                d.child(
                    button("friends-retry")
                        .outline()
                        .flex_none()
                        .label(t("common.retry"))
                        .h(px(28.))
                        .px_3()
                        .text_xs()
                        .on_click(|_, _, cx| nav::state(cx).friends.retry()),
                )
            }),
    )
}

/// One line of the list, the same for everything in it: `lead` in a 36 px box (it gets the colour
/// it stands on and how far the pointer is in), two lines of words, and what stands at the end.
fn entry(
    id: SharedString,
    lead: impl FnOnce(Hsla, f32, &App) -> AnyElement + 'static,
    (name, line): (String, String),
    faded: bool,
    end: Vec<AnyElement>,
    go: Option<Rc<dyn Fn(&mut App)>>,
) -> AnyElement {
    motion::hovered(id.clone(), move |h, _, cx| {
        let theme = cx.theme();
        let base = theme.popover.blend(theme.accent.opacity(if go.is_some() { h.t } else { 0. }));
        let muted = theme.muted_foreground;
        let ink = if faded { muted } else { theme.foreground };
        let el = div()
            .id(id)
            .h(px(52.))
            .px(px(EDGE))
            .flex()
            .items_center()
            .gap_3()
            .rounded(theme::radius_lg())
            .bg(base)
            .when_some(go, |d, go| d.cursor_pointer().on_click(move |_, _, cx| go(cx)))
            .child(lead(base, h.t, cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .truncate()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(ink)
                            .child(name),
                    )
                    .child(div().truncate().text_xs().text_color(muted).child(line)),
            )
            .children(end);
        h.track(el).into_any_element()
    })
    .into_any_element()
}

/// Somebody in one line: their song, else their own line, else how they are.
fn row(f: Friend, dates: &stats::Dates, cx: &App) -> AnyElement {
    let id = SharedString::from(format!("friends-row-{}", f.id));
    let last = f.last.as_ref().map(|s| match super::since(s.at, dates) {
        Some(ago) => format!("{} · {ago}", s.track.title),
        None => s.track.title.clone(),
    });
    let line = match &f.now {
        Some(s) => format!("{} · {}", s.track.title, s.track.artist),
        None if !f.note.is_empty() => f.note.clone(),
        None if f.status == Status::Off => last.unwrap_or_else(|| word(Status::Off)),
        None => word(f.status),
    };
    let art = f.now.as_ref().map(|s| {
        let art = cover(&song_of(&s.track), 36., theme::radius_md(), 120, cx);
        div().flex_none().child(art).into_any_element()
    });
    let (who, words) = (f.id.clone(), (f.name.clone(), line));
    let off = f.status == Status::Off;
    let lead = move |base, _, cx: &App| worn(&f, 36., base, cx).into_any_element();
    let go = Rc::new(move |cx: &mut App| unfold(Some(who.clone()), cx));
    entry(id, lead, words, off, art.into_iter().collect(), Some(go))
}

/// Something a friend left, in one line: a song, which a click plays, or a question with its yes.
fn left(item: &Item, from: Friend, dates: &stats::Dates, cx: &mut App) -> AnyElement {
    let muted = cx.theme().muted_foreground;
    let at = |what: &str| SharedString::from(format!("friends-left-{what}-{}", item.id));
    let small = |b: Button| b.size(px(28.)).flex_none();
    let gone = item.id.clone();
    let cross = small(icon_button(
        at("away"),
        "Cancel01Icon",
        14.,
        t("common.remove"),
        muted,
        cx,
        move |_, _, cx| super::put_away(&gone, cx),
    ));
    let Some(track) = item.track.clone().filter(|_| item.kind == ItemKind::Song) else {
        let line = t(match item.kind {
            ItemKind::Room => "friends.asks_along",
            _ => "friends.asks_with",
        });
        let yes = super::action_of(item).map(|(label, go)| {
            let b =
                button(at("yes")).primary().label(label).flex_none().h(px(28.)).px_3().text_xs();
            b.on_click(move |_, _, cx| go(cx)).into_any_element()
        });
        let words = (from.name.clone(), line);
        let lead = move |_, _, cx: &App| face(&from.face, &from.name, 36., cx);
        let end = yes.into_iter().chain([cross.ml(px(-8.)).into_any_element()]).collect();
        return entry(at("ask"), lead, words, false, end, None);
    };
    let (i, song) = (item.clone(), song_of(&track));
    let queue = small(icon_button(
        at("queue"),
        "ArrowDownWideNarrowIcon",
        16.,
        t("player.add_to_queue"),
        muted,
        cx,
        move |_, _, cx| {
            super::done(&i, cx);
            nav::enqueue(cx, vec![song.clone()], false, None, None)
        },
    ));
    let ago = bell::ago(item.at, chrono::Utc::now().timestamp(), dates);
    let said = format!("{} · {ago}", tf("friends.sent_this", &[("name", &from.name)]));
    let words = (track.title.clone(), said);
    let art = track.clone();
    let lead = move |_, lit, cx: &App| played(&art, 36., lit, cx);
    let go = super::action_of(item).map(|(_, go)| go);
    let end = vec![queue.into_any_element(), cross.ml(px(-8.)).into_any_element()];
    let line = entry(at("song"), lead, words, false, end, go);
    if !model(cx).read(cx).is_done(&item.id) {
        return line;
    }
    // Played or queued: what is left to say is how it was. Under the words, not the cover.
    let marks = marks(&from.id, &track, Place::Everyone, cx);
    div()
        .child(line)
        .child(div().pl(px(EDGE + 48. - 7.)).pr(px(EDGE)).pb_2().child(marks))
        .into_any_element()
}

fn unfold(who: Option<String>, cx: &mut App) {
    model(cx).update(cx, |m, cx| {
        (m.reveal, m.unfolded, m.more) = (who.is_some(), who, None);
        cx.notify();
    })
}

/// Somebody unfolded: their card, which a click on its head folds again.
fn open_card(f: &Friend, cx: &mut App) -> AnyElement {
    div()
        .relative()
        .my_1()
        .p_3()
        .rounded(theme::radius_xl())
        .bg(Place::Everyone.base(cx))
        .child(
            div()
                .id("friends-fold")
                .absolute()
                .top_0()
                .left_0()
                .w_full()
                .h(px(60.))
                .cursor_pointer()
                .on_click(|_, _, cx| unfold(None, cx)),
        )
        .child(card(f, Place::Everyone, cx))
        .into_any_element()
}

/// The words and buttons in the middle of the panel while there is nobody in it.
fn plain(name: &str, text: &str, cx: &App) -> Div {
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap_1()
        .text_center()
        .child(
            div()
                .w_full()
                .font_family(theme::heading())
                .text_lg()
                .font_weight(FontWeight::SEMIBOLD)
                .child(t(name)),
        )
        .child(div().w_full().text_sm().text_color(cx.theme().muted_foreground).child(t(text)))
}

fn empty(note: Option<Div>, cx: &App) -> AnyElement {
    div()
        .p_6()
        .flex()
        .flex_col()
        .gap_4()
        .children(note)
        .child(plain("friends.invite_title", "friends.empty_text", cx))
        .child(
            button("friends-add-first")
                .primary()
                .label(t("friends.add"))
                .w_full()
                .h(px(36.))
                .on_click(|_, window, cx| {
                    show(Menu::Shut, window, cx);
                    add::open(window, cx)
                }),
        )
        .into_any_element()
}

/// Before there is a profile: three faces as they will stand there, what this is, and the way in.
fn intro(signed_out: bool, cx: &App) -> AnyElement {
    // Not people of anybody's: nothing to translate, and nothing to load.
    let song = Song {
        track: Track {
            id: String::new(),
            title: String::new(),
            artist: String::new(),
            thumbnail: None,
            duration_ms: 0,
            queued_by: None,
        },
        at: 0,
    };
    let who =
        [("M", 1, Status::On, true), ("L", 4, Status::On, true), ("N", 6, Status::Away, false)];
    let base = cx.theme().popover;
    let faces = who.map(|(name, tint, status, on)| {
        let f = Friend {
            name: name.into(),
            face: Face { tint, ..Face::default() },
            status,
            now: on.then(|| song.clone()),
            ..Friend::default()
        };
        worn(&f, 44., base, cx)
    });
    let muted = cx.theme().muted_foreground;
    let said = if signed_out { "friends.signed_out_note" } else { "friends.intro_text" };
    div()
        .p_6()
        .flex()
        .flex_col()
        .items_center()
        .gap_4()
        .child(div().flex().gap_3().children(faces))
        .child(plain("friends.intro_title", said, cx))
        .child(
            div()
                .mt_1()
                .w_full()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    button("friends-start")
                        .primary()
                        .label(t("friends.start"))
                        .w_full()
                        .h(px(36.))
                        .on_click(|_, window, cx| {
                            show(Menu::Shut, window, cx);
                            profile::open_setup(None, window, cx)
                        }),
                )
                .child(
                    button("friends-have")
                        .custom(ghost(muted, cx))
                        .label(t("friends.have_profile"))
                        .w_full()
                        .h(px(36.))
                        .on_click(|_, window, cx| {
                            show(Menu::Shut, window, cx);
                            profile::open_restore(window, cx)
                        }),
                ),
        )
        .child(
            div()
                .w_full()
                .text_center()
                .text_xs()
                .text_color(muted)
                .child(t("friends.intro_private")),
        )
        .into_any_element()
}
