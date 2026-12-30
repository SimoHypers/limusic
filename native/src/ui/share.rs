//! Share (`ShareDialog.svelte`): the YouTube Music link for a song, album, playlist or artist with
//! its artwork and title, and one button that copies it. Every ⋯ menu opens this same dialog.

use std::time::Duration;

use gpui::{
    div, prelude::*, px, App, ClickEvent, ClipboardItem, Context, FontWeight, SharedString, Window,
};
use gpui_component::button::ButtonVariants as _;
use gpui_component::menu::{PopupMenu, PopupMenuItem};
use gpui_component::{ActiveTheme as _, Icon, WindowExt as _};
use innertube::{BrowseItem, SongItem};
use limusic_core::state::ON_REPEAT_ID;

use super::tracks::Hi;
use super::widgets::{button, cover, ghost};
use crate::{i18n::t, theme};

/// How long the copy button says Done.
const COPIED_FOR: Duration = Duration::from_millis(1500);

/// What a share is about: enough for the dialog to draw it and for its link.
#[derive(Clone)]
pub struct ShareItem {
    pub kind: &'static str,
    pub id: String,
    pub title: String,
    pub subtitle: Option<String>,
    pub thumbnail: Option<String>,
}

impl From<&BrowseItem> for ShareItem {
    fn from(item: &BrowseItem) -> Self {
        ShareItem {
            kind: item.kind,
            id: item.id.clone(),
            title: item.title.clone(),
            subtitle: item.subtitle.clone().filter(|s| !s.is_empty()),
            thumbnail: item.thumbnail.clone(),
        }
    }
}

impl From<&SongItem> for ShareItem {
    fn from(song: &SongItem) -> Self {
        ShareItem {
            kind: "song",
            id: song.video_id.clone(),
            title: song.title.clone(),
            subtitle: Some(song.artists.clone()).filter(|s| !s.trim().is_empty()),
            thumbnail: song.thumbnail.clone(),
        }
    }
}

impl From<&ShareItem> for SongItem {
    fn from(s: &ShareItem) -> Self {
        SongItem {
            video_id: s.id.clone(),
            title: s.title.clone(),
            artists: s.subtitle.clone().unwrap_or_default(),
            thumbnail: s.thumbnail.clone(),
            ..Default::default()
        }
    }
}

impl ShareItem {
    /// Its YouTube Music link, or none for the things YouTube has no page for.
    pub fn url(&self) -> Option<String> {
        url_for(self.kind, &self.id)
    }
}

/// `shareUrl` in ShareDialog.svelte: a playlist's browseId carries a `VL` that its URL does not
/// take, and an album links its browse page rather than the `OLAK5uy_…` list YouTube's own share
/// hands out. Local music and On Repeat have no page anywhere.
fn url_for(kind: &str, id: &str) -> Option<String> {
    if id.starts_with("LOCAL") || id == ON_REPEAT_ID {
        return None;
    }
    let id = id.strip_prefix("VL").unwrap_or(id);
    Some(match kind {
        "song" => format!("https://music.youtube.com/watch?v={id}"),
        "artist" => format!("https://music.youtube.com/channel/{id}"),
        "album" => format!("https://music.youtube.com/browse/{id}"),
        _ => format!("https://music.youtube.com/playlist?list={id}"),
    })
}

/// A menu's Share row, or the menu untouched for something with no link to give.
pub fn share_entry(menu: PopupMenu, share: ShareItem) -> PopupMenu {
    if share.url().is_none() {
        return menu;
    }
    menu.item(PopupMenuItem::new(t("player.share")).icon(Icon::new(Hi("Share08Icon"))).on_click(
        move |_: &ClickEvent, window: &mut Window, cx: &mut App| open(&share, window, cx),
    ))
}

/// A menu's Copy link row: the link straight onto the clipboard, no dialog.
pub fn copy_entry(menu: PopupMenu, share: ShareItem) -> PopupMenu {
    let Some(url) = share.url() else { return menu };
    menu.item(PopupMenuItem::new(t("player.copy_link")).icon(Icon::new(Hi("Link04Icon"))).on_click(
        move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
            if put(&url, cx) {
                super::toast::success(cx, t("toasts.link_copied"));
            }
        },
    ))
}

/// A menu's Copy name (D154), for the words on a row or a card, where a drag moves the song: each of
/// `names` in a submenu, or the one there is. A name twice (an album called as its artist) is one.
pub fn copy_names(
    menu: PopupMenu,
    names: impl IntoIterator<Item = String>,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let names = distinct(names);
    let icon = Icon::new(Hi("Copy01Icon"));
    match names.len() {
        0 => menu,
        1 => menu.item(copy_text_item(t("player.copy_name"), names[0].clone()).icon(icon)),
        _ => menu.submenu_with_icon(
            Some(icon),
            t("player.copy_name"),
            window,
            cx,
            move |sub, _, _| {
                names.iter().fold(sub.max_w(px(320.)), |sub, name| {
                    sub.item(copy_text_item(super::tracks::clip(name), name.clone()))
                })
            },
        ),
    }
}

/// The names worth an entry: no blank one, none twice.
fn distinct(names: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for name in names {
        let name = name.trim();
        if !name.is_empty() && !out.iter().any(|n| n == name) {
            out.push(name.to_owned());
        }
    }
    out
}

/// A menu entry that copies `text`.
pub fn copy_text_item(label: String, text: String) -> PopupMenuItem {
    PopupMenuItem::new(label)
        .on_click(move |_: &ClickEvent, _: &mut Window, cx: &mut App| copy_text(&text, cx))
}

/// Copy `text` and say so.
pub fn copy_text(text: &str, cx: &mut App) {
    match landed(text, cx) {
        true => super::toast::success(cx, t("toasts.copied")),
        false => super::toast::error(cx, t("toasts.could_not_copy")),
    }
}

/// Put `url` on the clipboard, or say it could not be.
fn put(url: &str, cx: &mut App) -> bool {
    let landed = landed(url, cx);
    if !landed {
        super::toast::error(cx, t("toasts.could_not_copy_link"));
    }
    landed
}

/// Put `text` on the clipboard. GPUI's write reports nothing, so reading it back is what tells
/// whether it landed.
fn landed(text: &str, cx: &mut App) -> bool {
    cx.write_to_clipboard(ClipboardItem::new_string(text.to_owned()));
    cx.read_from_clipboard().and_then(|i| i.text()).is_none_or(|t| t == text)
}

pub fn open(item: &ShareItem, window: &mut Window, cx: &mut App) {
    let Some(url) = item.url() else { return };
    let content = cx.new(|_| Share { item: item.clone(), url, copied: false, copies: 0 });
    window.open_dialog(cx, move |dialog, window, cx| {
        super::widgets::dialog(dialog, window, cx)
            .title(t("dialogs.share.title"))
            .w(px(448.))
            .child(content.clone())
    });
}

struct Share {
    item: ShareItem,
    url: String,
    copied: bool,
    /// Bumped on every copy: the reset of an earlier one leaves a later one alone.
    copies: u64,
}

impl Share {
    /// Put the link on the clipboard and say so, or say it could not be put there.
    fn copy(&mut self, cx: &mut Context<Self>) {
        if !put(&self.url, cx) {
            return;
        }
        self.copied = true;
        self.copies += 1;
        let copies = self.copies;
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(COPIED_FOR).await;
            let _ = this.update(cx, |this, cx| {
                if this.copies == copies {
                    this.copied = false;
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

impl Render for Share {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, fg) = (theme.muted_foreground, theme.foreground);
        let round = self.item.kind == "artist";
        let radius = if round { px(40.) } else { theme::radius_lg() };
        let art = match self.item.thumbnail.clone() {
            Some(_) => {
                let song =
                    SongItem { thumbnail: self.item.thumbnail.clone(), ..Default::default() };
                cover(&song, 80., radius, 200, cx)
            }
            None => {
                div().size(px(80.)).flex_none().rounded(radius).bg(theme.muted).into_any_element()
            }
        };
        let (icon_name, label) = match self.copied {
            true => ("Tick02Icon", t("common.done")),
            false => ("Copy01Icon", t("dialogs.share.copy_link")),
        };
        let friends = (self.item.kind == "song")
            .then(|| super::friends::send::share_row(&SongItem::from(&self.item), cx))
            .flatten();
        div()
            .flex()
            .flex_col()
            .child(
                div().flex().items_center().gap_4().child(art).child(
                    div()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .truncate()
                                .font_weight(FontWeight::MEDIUM)
                                .child(self.item.title.clone()),
                        )
                        .children(self.item.subtitle.clone().map(|s| {
                            div()
                                .truncate()
                                .text_sm()
                                .text_color(muted)
                                .child(SharedString::from(s))
                        })),
                ),
            )
            .children(friends.map(|f| div().mt_4().child(f)))
            .child(
                div()
                    .mt_4()
                    .flex()
                    .items_center()
                    .gap_2()
                    .rounded(theme::radius_lg())
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.muted.opacity(0.4))
                    .py_1()
                    .pl_3()
                    .pr_1()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .py_1()
                            .truncate()
                            .text_sm()
                            .text_color(muted)
                            .child(SharedString::from(self.url.clone())),
                    )
                    .child(
                        button("share-copy")
                            .custom(ghost(fg, cx))
                            .icon(Icon::new(Hi(icon_name)))
                            .label(label)
                            .flex_none()
                            .h(px(32.))
                            .px(px(10.))
                            .rounded(theme::radius_md())
                            .tooltip(t("dialogs.share.copy_link"))
                            .on_click(cx.listener(|this, _, _, cx| this.copy(cx))),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{distinct, url_for};

    /// A single's title, album and artist can be one word, and a card may name no artist.
    #[test]
    fn copy_name_offers_each_name_once() {
        let names = ["Copper Rain", " Mara Quill ", "", "Copper Rain", "Mara Quill"];
        assert_eq!(distinct(names.map(str::to_owned)), ["Copper Rain", "Mara Quill"]);
    }

    #[test]
    fn a_link_drops_the_playlist_prefix_and_follows_the_kind() {
        assert_eq!(
            url_for("song", "abc123").as_deref(),
            Some("https://music.youtube.com/watch?v=abc123")
        );
        assert_eq!(
            url_for("playlist", "VLPLxyz").as_deref(),
            Some("https://music.youtube.com/playlist?list=PLxyz")
        );
        assert_eq!(
            url_for("album", "MPREb1").as_deref(),
            Some("https://music.youtube.com/browse/MPREb1")
        );
        assert_eq!(
            url_for("artist", "UCabc").as_deref(),
            Some("https://music.youtube.com/channel/UCabc")
        );
    }

    #[test]
    fn music_with_no_page_has_no_link() {
        assert_eq!(url_for("song", "LOCAL:/Music/a.flac"), None);
        assert_eq!(url_for("album", "LOCALALBUM:x"), None);
        assert_eq!(url_for("playlist", "LOCALPLAYLIST:3"), None);
        assert_eq!(url_for("playlist", limusic_core::state::ON_REPEAT_ID), None);
    }
}
