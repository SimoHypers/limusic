//! Sending a song: from a song's menu, from its Share window, from a friend's card, or to several
//! friends at once.

use gpui::{
    div, prelude::*, px, AnyElement, App, Context, FontWeight, ScrollHandle, SharedString, Window,
};
use gpui_component::menu::{PopupMenu, PopupMenuItem};
use gpui_component::scroll::Scrollbar;
use gpui_component::{ActiveTheme as _, Icon, WindowExt as _};
use innertube::SongItem;
use limusic_core::friends::{track_of, Friend, Track, SEND_MAX};

use super::super::nav;
use super::super::tracks::Hi;
use super::super::widgets::{cover, dialog_footer_icon, icon};
use super::profile::dialog;
use super::{act, face, model, song_of, toast};
use crate::i18n::{t, tf};
use crate::theme;

/// Friends a menu lists before it leaves the rest to the window.
const LISTED: usize = 8;

/// Everyone a song can go to, whoever was here last first. Empty without a profile.
fn people(cx: &App) -> Vec<Friend> {
    let m = model(cx);
    let f = m.read(cx);
    if !f.on() {
        return Vec::new();
    }
    let mut all = f.view.friends.clone();
    all.sort_by_key(|f| {
        std::cmp::Reverse((f.now.is_some(), f.now.as_ref().or(f.last.as_ref()).map(|s| s.at)))
    });
    all
}

/// Send `track` to friends, and offer to take it back.
pub(in crate::ui) fn to(ids: Vec<String>, track: Track, cx: &mut App) {
    let said = match ids.as_slice() {
        [one] => {
            let name = model(cx).read(cx).view.friend(one).map(|f| f.name.clone());
            tf("friends.sent_to", &[("name", &name.unwrap_or_default())])
        }
        many => tf("friends.sent_to_many", &[("count", &many.len().to_string())]),
    };
    act(
        cx,
        move |s| async move { s.send_song(ids, track).await },
        move |sent, cx| {
            toast::success_with(cx, said, t("friends.undo"), move |cx| {
                let sent = sent.clone();
                act(
                    cx,
                    move |s| async move { s.unsend(sent).await },
                    |(), cx| toast::info(cx, t("friends.taken_back")),
                )
            })
        },
    );
}

/// Send what plays here.
pub(in crate::ui) fn playing_to(ids: Vec<String>, cx: &mut App) {
    let now = cx.global::<nav::Ui>().playback.read(cx).now.clone();
    match now.as_ref().and_then(track_of) {
        Some(track) => to(ids, track, cx),
        None => toast::info(cx, t("friends.send_playing_none")),
    }
}

/// A song menu's "Send to a friend": one click on a name sends it.
pub(in crate::ui) fn menu_entry(
    menu: PopupMenu,
    song: &SongItem,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let Some(track) = track_of(song) else { return menu };
    let people = people(cx);
    if people.is_empty() {
        return menu;
    }
    let mark = Icon::new(Hi("SendIcon"));
    menu.submenu_with_icon(Some(mark), t("friends.send_to_friend"), window, cx, move |sub, _, _| {
        let mut sub = sub.min_w(px(200.)).max_w(px(280.));
        for f in people.iter().take(LISTED) {
            let (id, track, f) = (f.id.clone(), track.clone(), f.clone());
            sub = sub.item(
                PopupMenuItem::element(move |_, cx| {
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .min_w_0()
                        .child(face(&f.face, &f.name, 22., cx))
                        .child(div().min_w_0().truncate().child(f.name.clone()))
                })
                .on_click(move |_, _, cx| to(vec![id.clone()], track.clone(), cx)),
            );
        }
        if people.len() > 1 {
            let track = track.clone();
            sub = sub.separator().item(
                PopupMenuItem::new(t("friends.several"))
                    .on_click(move |_, window, cx| open(track.clone(), window, cx)),
            );
        }
        sub
    })
}

/// The faces over a song's Share window, or nothing without friends to send it to.
pub(in crate::ui) fn share_row(song: &SongItem, cx: &App) -> Option<AnyElement> {
    let track = track_of(song)?;
    let people = people(cx);
    if people.is_empty() {
        return None;
    }
    let muted = cx.theme().muted_foreground;
    let many = people.len() > 6;
    let all = track.clone();
    let faces = people.into_iter().take(if many { 5 } else { 6 }).map(|f| {
        let (id, track) = (f.id.clone(), track.clone());
        person(
            &format!("share-to-{id}"),
            face(&f.face, &f.name, 44., cx),
            f.name.clone(),
            cx,
            move |window, cx| {
                window.close_dialog(cx);
                to(vec![id.clone()], track.clone(), cx)
            },
        )
    });
    let faces: Vec<_> = faces.collect();
    let more = many.then(|| {
        let dots = div()
            .size(px(44.))
            .rounded_full()
            .bg(cx.theme().muted)
            .flex()
            .items_center()
            .justify_center()
            .child(icon("MoreHorizontalIcon").size(px(20.)).text_color(muted));
        person("share-to-more", dots.into_any_element(), t("friends.several"), cx, {
            move |window, cx| {
                window.close_dialog(cx);
                open(all.clone(), window, cx)
            }
        })
    });
    Some(
        div()
            .child(div().text_sm().text_color(muted).child(t("friends.send_to")))
            .child(div().mt_2().flex().gap_1().children(faces).children(more))
            .into_any_element(),
    )
}

/// Friends to call into a room, `asked` ones ticked; `go` calls one.
pub(in crate::ui) fn invite_row(
    asked: &[String],
    cx: &App,
    go: impl Fn(String, &mut App) + 'static,
) -> Option<AnyElement> {
    let people = people(cx);
    if people.is_empty() {
        return None;
    }
    let go = std::rc::Rc::new(go);
    let (primary, on_primary) = (cx.theme().primary, cx.theme().primary_foreground);
    let faces = people.into_iter().map(|f| {
        let done = asked.contains(&f.id);
        let tick = done.then(|| {
            div()
                .absolute()
                .right(px(-3.))
                .bottom(px(-3.))
                .size(px(18.))
                .rounded_full()
                .bg(primary)
                .flex()
                .items_center()
                .justify_center()
                .child(icon("Tick02Icon").size(px(12.)).text_color(on_primary))
        });
        let art = div().relative().child(face(&f.face, &f.name, 44., cx)).children(tick);
        let name = if done { t("friends.invited") } else { f.name.clone() };
        let (go, id) = (go.clone(), f.id.clone());
        person(&format!("room-to-{id}"), art.into_any_element(), name, cx, move |_, cx| {
            if !done {
                go(id.clone(), cx)
            }
        })
    });
    let faces: Vec<_> = faces.collect();
    Some(
        div()
            .id("room-friends")
            .mt_1()
            .flex()
            .gap_1()
            .overflow_x_scroll()
            .children(faces)
            .into_any_element(),
    )
}

/// A face with its name under it, to click.
fn person(
    id: &str,
    face: AnyElement,
    name: String,
    cx: &App,
    go: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    let theme = cx.theme();
    let (muted, wash) = (theme.muted_foreground, theme.accent);
    div()
        .id(SharedString::from(id.to_owned()))
        .w(px(66.))
        .flex_none()
        .py_1p5()
        .flex()
        .flex_col()
        .items_center()
        .gap_1p5()
        .rounded(theme::radius_lg())
        .cursor_pointer()
        .hover(move |s| s.bg(wash))
        .child(face)
        .child(div().max_w_full().px_1().truncate().text_xs().text_color(muted).child(name))
        .on_click(move |_, window, cx| go(window, cx))
        .into_any_element()
}

/// The window for more than one friend.
fn open(track: Track, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| Several {
        track,
        people: people(cx),
        picked: Vec::new(),
        list: ScrollHandle::new(),
    });
    let body = move || view.clone().into_any_element();
    dialog(t("friends.send_title"), 448., body, window, cx)
}

struct Several {
    track: Track,
    people: Vec<Friend>,
    picked: Vec<String>,
    list: ScrollHandle,
}

impl Several {
    fn toggle(&mut self, id: &str, cx: &mut Context<Self>) {
        match self.picked.iter().position(|p| p == id) {
            Some(at) => {
                self.picked.remove(at);
            }
            None if self.picked.len() < SEND_MAX => self.picked.push(id.to_owned()),
            None => {}
        }
        cx.notify();
    }
}

impl Render for Several {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, primary, on_primary, border, wash) = (
            theme.muted_foreground,
            theme.primary,
            theme.primary_foreground,
            theme.border,
            theme.accent,
        );
        let rows = self.people.iter().map(|f| {
            let on = self.picked.contains(&f.id);
            let id = f.id.clone();
            div()
                .id(SharedString::from(format!("send-{id}")))
                .h(px(52.))
                .flex_none()
                .px_2()
                .flex()
                .items_center()
                .gap_3()
                .rounded(theme::radius_lg())
                .cursor_pointer()
                .hover(move |s| s.bg(wash))
                .child(face(&f.face, &f.name, 36., cx))
                .child(div().flex_1().min_w_0().truncate().child(f.name.clone()))
                .child(
                    div()
                        .size(px(22.))
                        .flex_none()
                        .rounded_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .map(|d| match on {
                            true => d
                                .bg(primary)
                                .child(icon("Tick02Icon").size(px(14.)).text_color(on_primary)),
                            false => d.border_2().border_color(border),
                        }),
                )
                .on_click(cx.listener(move |this, _, _, cx| this.toggle(&id, cx)))
        });
        let rows: Vec<_> = rows.collect();
        let song = song_of(&self.track);
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(cover(&song, 56., theme::radius_md(), 120, cx))
                    .child(
                        div()
                            .min_w_0()
                            .child(
                                div()
                                    .truncate()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(self.track.title.clone()),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_sm()
                                    .text_color(muted)
                                    .child(self.track.artist.clone()),
                            ),
                    ),
            )
            .child(
                // The wash runs past the faces, which stand under the title.
                div()
                    .relative()
                    .mx(px(-8.))
                    .child(
                        div()
                            .id("send-people")
                            // Seven and a half: the half says that there is more.
                            .max_h((crate::ui::page_size(window).height - px(330.)).min(px(390.)))
                            .overflow_y_scroll()
                            .track_scroll(&self.list)
                            .flex()
                            .flex_col()
                            .children(rows),
                    )
                    .child(Scrollbar::vertical(&self.list)),
            )
            .child(dialog_footer_icon(
                t("friends.send"),
                Some("SendIcon"),
                self.picked.is_empty(),
                cx.listener(|this, _, window, cx| {
                    window.close_dialog(cx);
                    to(this.picked.clone(), this.track.clone(), cx)
                }),
            ))
    }
}
