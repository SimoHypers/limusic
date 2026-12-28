//! Who is here, in the title bar: their faces, and under each a card with what they play and what
//! can be done about it.

use std::time::Duration;

use gpui::{
    div, prelude::*, px, Anchor, AnyElement, App, ElementId, FontWeight, MouseButton, SharedString,
    Window,
};
use gpui_component::button::ButtonVariants as _;
use gpui_component::hover_card::HoverCard;
use gpui_component::{ActiveTheme as _, Icon};
use limusic_core::friends::{track_of, Friend, MARKS};

use super::super::tracks::Hi;
use super::super::widgets::{button, cover};
use super::super::{cards, motion, nav, stats};
use super::status::{word, worn};
use super::{emoji, listen_with, mark_name, model, react, send, song_of};
use crate::i18n::t;
use crate::theme;

const SIDE: f32 = 22.;
/// A face and the room round it.
const SLOT: f32 = 30.;

/// How many slots there is room for.
fn slots(window: f32) -> usize {
    match window {
        w if w < 900. => 2,
        w if w < 1200. => 3,
        _ => 5,
    }
}

/// Faces shown, and how many more there are, for `n` friends in `slots`.
fn split(n: usize, slots: usize) -> (usize, usize) {
    if n <= slots {
        (n, 0)
    } else {
        (slots - 1, n - (slots - 1))
    }
}

pub(in crate::ui) fn any(cx: &App) -> bool {
    !model(cx).read(cx).here().is_empty()
}

/// How wide [`faces`] comes out.
pub(in crate::ui) fn width(window: &Window, cx: &App) -> f32 {
    let n = model(cx).read(cx).here().len();
    n.min(slots(f32::from(window.viewport_size().width))) as f32 * SLOT + 8.
}

pub(in crate::ui) fn faces(anchor: Anchor, window: &mut Window, cx: &mut App) -> AnyElement {
    let m = model(cx);
    let (all, card) = (m.read(cx).here(), m.read(cx).card.clone());
    let (n, more) = split(all.len(), slots(f32::from(window.viewport_size().width)));
    let mut out = Vec::new();
    for f in all.into_iter().take(n) {
        let id: ElementId = SharedString::from(format!("title-friend-{}", f.id)).into();
        let open = card.as_ref() == Some(&f.id);
        let (normal, enter) = (motion::normal(cx), motion::enter(cx));
        let come = motion::arrive(motion::key(id.clone(), "in"), open, normal, &enter, window, cx);
        let (who, whose) = (f.id.clone(), f.id.clone());
        out.push(
            HoverCard::new(motion::key(id.clone(), "card"))
                .anchor(anchor)
                .open_delay(Duration::from_millis(250))
                .close_delay(Duration::from_millis(180))
                .w(px(288.))
                .p_4()
                .rounded(theme::radius_xl())
                .on_open_change(move |open, _, cx| {
                    model(cx).update(cx, |m, cx| {
                        if *open {
                            m.card = Some(whose.clone());
                        } else if m.card.as_ref() == Some(&whose) {
                            m.card = None;
                        }
                        cx.notify();
                    })
                })
                .trigger(one(id, f, open))
                .content(move |_, _, cx| {
                    let f = model(cx).read(cx).view.friend(&who).cloned();
                    // A fade and a few pixels down, once it is there.
                    let body = f.map(|f| about(&f, cx));
                    div().opacity(come).mt(px(-6. * (1. - come))).children(body)
                })
                .into_any_element(),
        );
    }
    let theme = cx.theme();
    let rest = (more > 0).then(|| {
        div()
            .id("title-friends-more")
            .w(px(SLOT))
            .h_full()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .text_size(px(11.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(theme.muted_foreground)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(|_, _, cx| nav::go(nav::Page::Friends, cx))
            .child(format!("+{more}"))
    });
    div().h_full().px_1().flex().items_center().children(out).children(rest).into_any_element()
}

/// One face. A ring in the primary round who is listening, full under the pointer.
fn one(id: ElementId, f: Friend, open: bool) -> impl IntoElement {
    motion::hovered(id.clone(), move |h, _, cx| {
        let theme = cx.theme();
        let lit = if open { 1. } else { h.t };
        let ring = match f.now.is_some() {
            true => theme.primary.opacity(0.55 + 0.45 * lit),
            false => theme.foreground.opacity(0.35 * lit),
        };
        let el = div()
            .id(id)
            .w(px(SLOT))
            .h(px(35.))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(|_, _, cx| nav::go(nav::Page::Friends, cx))
            .child(
                div()
                    .relative()
                    .child(worn(&f.face, &f.name, f.status, SIDE, theme.title_bar, cx))
                    .child(
                        div()
                            .absolute()
                            .inset(px(-2.))
                            .rounded_full()
                            .border_1()
                            .border_color(ring),
                    ),
            );
        h.track(el).into_any_element()
    })
}

/// The card: who, how they are, their song, and the buttons for it.
fn about(f: &Friend, cx: &mut App) -> AnyElement {
    let playing = cx.global::<nav::Ui>().playback.read(cx).now.clone();
    let can_send = playing.as_ref().is_some_and(|s| track_of(s).is_some());
    let m = model(cx);
    let view = &m.read(cx).view;
    let asking = view.asked.contains_key(&f.id);
    let theme = cx.theme();
    let (fg, muted) = (theme.foreground, theme.muted_foreground);
    let base = theme.popover;
    let line = if f.note.is_empty() { word(f.status) } else { f.note.clone() };
    let head = div()
        .flex()
        .items_center()
        .gap_3()
        .child(worn(&f.face, &f.name, f.status, 40., base, cx))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(div().truncate().font_weight(FontWeight::SEMIBOLD).child(f.name.clone()))
                .child(div().line_clamp(2).text_ellipsis().text_xs().text_color(muted).child(line)),
        );
    let heard = f.now.as_ref().or(f.last.as_ref()).map(|s| {
        let song = song_of(&s.track);
        let label = match f.now {
            Some(_) => t("friends.listening_to"),
            None => {
                let lang = nav::state(cx).db.get_setting("locale");
                let dates = stats::Dates::new(crate::i18n::current(lang.as_deref()));
                let last = t("friends.last_played");
                match super::since(s.at, &dates) {
                    Some(when) => format!("{last} · {when}"),
                    None => last,
                }
            }
        };
        let play = song.clone();
        div()
            .id("title-friend-song")
            .flex()
            .items_center()
            .gap_3()
            .cursor_pointer()
            .on_click(move |_, _, cx| cards::play_song(play.clone(), cx))
            .child(cover(&song, 56., theme::radius_md(), 226, cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(div().truncate().text_xs().text_color(muted).child(label))
                    .child(
                        div()
                            .truncate()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .child(song.title.clone()),
                    )
                    .child(
                        div().truncate().text_xs().text_color(muted).child(song.artists.clone()),
                    ),
            )
    });
    let wide = |b: gpui_component::button::Button| b.flex_1().min_w_0().h(px(32.)).text_xs();
    let buttons = match &f.now {
        Some(s) => {
            let (song, with) = (song_of(&s.track), f.clone());
            let label = t(if asking { "friends.asking" } else { "friends.listen_along" });
            Some(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        wide(button("title-friend-play").primary())
                            .label(t("player.play"))
                            .on_click(move |_, _, cx| cards::play_song(song.clone(), cx)),
                    )
                    .child(
                        wide(button("title-friend-join").outline())
                            .label(label)
                            .when(!asking, |b| b.on_click(move |_, _, cx| listen_with(&with, cx))),
                    ),
            )
        }
        None if can_send => {
            let to = f.id.clone();
            Some(
                div().flex().child(
                    wide(button("title-friend-send").outline())
                        .icon(Icon::new(Hi("SendIcon")))
                        .label(t("friends.send_playing"))
                        .on_click(move |_, _, cx| send::playing_to(vec![to.clone()], cx)),
                ),
            )
        }
        None => None,
    };
    let marks = f.now.as_ref().map(|s| {
        let chosen = view.mark(&f.id, &s.track.id).map(str::to_owned);
        div().flex().justify_between().children(MARKS.map(|m| {
            let (id, track) = (f.id.clone(), s.track.clone());
            let on = chosen.as_deref() == Some(m);
            motion::hovered(SharedString::from(format!("title-friend-{m}")), move |h, _, _| {
                let el = div()
                    .id(SharedString::from(format!("title-friend-{m}")))
                    .size(px(36.))
                    .rounded_full()
                    .bg(fg.opacity(if on { 0.16 } else { 0.08 * h.t }))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .tooltip(move |window, cx| {
                        gpui_component::tooltip::Tooltip::new(mark_name(m)).build(window, cx)
                    })
                    .on_click(move |_, _, cx| react(id.clone(), track.clone(), m, cx))
                    .child(emoji(m, 22.));
                h.track(el).into_any_element()
            })
        }))
    });
    div()
        .flex()
        .flex_col()
        .gap_3()
        .child(head)
        .children(heard)
        .children(buttons)
        .children(marks)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::split;

    #[test]
    fn the_last_slot_counts_the_rest() {
        assert_eq!(split(0, 3), (0, 0));
        assert_eq!(split(3, 3), (3, 0));
        assert_eq!(split(4, 3), (2, 2));
        assert_eq!(split(200, 5), (4, 196));
    }
}
