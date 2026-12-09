//! Save to playlist (`AddToPlaylist.svelte`): the playlists a song can go in, filtered as you type,
//! one click to add. A kit dialog over the window.

use std::ops::Range;

use gpui::{
    div, prelude::*, px, uniform_list, AnyElement, App, Context, Entity, FontWeight, Subscription,
    Window,
};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::{ActiveTheme as _, WindowExt as _};
use innertube::{BrowseItem, SongItem};
use limusic_core::state::{is_local_playlist, ON_REPEAT_ID, PLAYLIST_INDEX_READONLY};
use limusic_core::writes::{self, LIKED_MUSIC_ID, NOT_EDITABLE};

use super::widgets::cover;
use super::{cards, motion, nav};
use crate::i18n::{t, tf};
use crate::theme;

// shortcut: one playlist per click, no multi-select and no duplicates step, which the web picker
// has; YouTube refuses a duplicate itself, and the toast says so.
pub fn open(song: &SongItem, window: &mut Window, cx: &mut App) {
    let picker = cx.new(|cx| Picker::new(song.clone(), window, cx));
    window.open_dialog(cx, move |dialog, window, cx| {
        super::widgets::dialog(dialog, window, cx)
            .title(t("player.add_to_playlist"))
            .w(px(420.))
            .child(picker.clone())
    });
}

struct Picker {
    song: SongItem,
    input: Entity<InputState>,
    /// What the filter lets through, as last drawn.
    shown: Vec<BrowseItem>,
    _sub: Subscription,
}

impl Picker {
    fn new(song: SongItem, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input =
            cx.new(|cx| InputState::new(window, cx).placeholder(t("library.search_playlists")));
        let _sub = cx.subscribe(&input, |_, _, _: &InputEvent, cx| cx.notify());
        input.update(cx, |i, cx| i.focus(window, cx));
        Picker { song, input, shown: Vec::new(), _sub }
    }

    /// The library's playlists the song can go in: not On Repeat (built from plays), not Liked
    /// Music (likes, not edits), not a playlist saved from someone else (only its owner adds), and
    /// for a file on this machine, only playlists on this machine.
    fn targets(&self, cx: &App) -> Vec<BrowseItem> {
        let state = nav::state(cx);
        let read_only: Vec<String> = state
            .db
            .get_setting(PLAYLIST_INDEX_READONLY)
            .and_then(|ids| serde_json::from_str(&ids).ok())
            .unwrap_or_default();
        let local_song = limusic_core::local::is_local_song(&self.song.video_id);
        let filter = self.input.read(cx).value().trim().to_lowercase();
        cx.global::<nav::Ui>()
            .library
            .read(cx)
            .playlists
            .iter()
            .filter(|p| {
                p.id != ON_REPEAT_ID && p.id != LIKED_MUSIC_ID && !read_only.contains(&p.id)
            })
            .filter(|p| !local_song || is_local_playlist(&p.id))
            .filter(|p| p.title.to_lowercase().contains(&filter))
            .cloned()
            .collect()
    }
}

impl Picker {
    /// Row `i` of what the filter shows. Its wash fades in place: the picker is a small view of its
    /// own, above the page.
    fn row(&self, i: usize, p: BrowseItem) -> AnyElement {
        let song = self.song.clone();
        motion::hovered(("pick", i), move |h, _, cx| {
            let theme = cx.theme();
            let (muted, wash) = (theme.muted_foreground, theme.accent);
            let sub = p.subtitle.clone().unwrap_or_default();
            let row = div()
                .id(("pick", i))
                .w_full()
                .h(px(ROW))
                .p_2()
                .flex()
                .items_center()
                .gap_3()
                .rounded(theme::radius_lg())
                .cursor_pointer()
                .when(h.t > 0., |d| d.bg(wash.opacity(h.t)))
                .child(cover(&cards::as_song(&p), 40., theme::radius_md(), 96, cx))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::MEDIUM)
                                .truncate()
                                .child(p.title.clone()),
                        )
                        .child(div().text_xs().text_color(muted).truncate().child(sub)),
                )
                .on_click(move |_, window, cx| {
                    window.close_dialog(cx);
                    add(song.clone(), p.clone(), cx);
                });
            h.track(row).into_any_element()
        })
        .into_any_element()
    }
}

impl Picker {
    /// "New playlist" over the list (`createNew`): this dialog gives way to that one, which adds
    /// the song once the playlist exists.
    fn new_row(&self) -> AnyElement {
        let song = self.song.clone();
        motion::hovered("pick-new", move |h, _, cx| {
            let theme = cx.theme();
            let primary = theme.primary;
            let song = song.clone();
            let row = div()
                .id("pick-new")
                .w_full()
                .p_2()
                .flex()
                .items_center()
                .gap_3()
                .rounded(theme::radius_lg())
                .cursor_pointer()
                .when(h.t > 0., |d| d.bg(theme.accent.opacity(h.t)))
                .child(
                    div()
                        .size_10()
                        .flex_none()
                        .rounded(theme::radius_md())
                        .bg(primary.opacity(0.1))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(super::widgets::icon("Add01Icon").size_5().text_color(primary)),
                )
                .child(div().text_sm().font_weight(FontWeight::MEDIUM).child(t("nav.new_playlist")))
                .on_click(move |_, window, cx| {
                    window.close_dialog(cx);
                    super::playlists::open_new(Some(song.clone()), window, cx);
                });
            h.track(row).into_any_element()
        })
        .into_any_element()
    }
}

/// A row's height; the list shows up to six and a half before it scrolls.
const ROW: f32 = 56.;

impl Render for Picker {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        self.shown = self.targets(cx);
        let n = self.shown.len();
        let loading = cx.global::<nav::Ui>().library.read(cx).loading;
        div().flex().flex_col().gap_3().child(self.new_row()).child(Input::new(&self.input)).child(
            if n == 0 {
                let note = t(if loading { "common.loading" } else { "common.no_matches" });
                div().py_6().text_sm().text_color(muted).child(note).into_any_element()
            } else {
                // Only the rows on screen are built: a library of hundreds of playlists hovers as
                // cheaply as one of ten.
                uniform_list(
                    "picks",
                    n,
                    cx.processor(|this, range: Range<usize>, _, _| {
                        range.map(|i| this.row(i, this.shown[i].clone())).collect::<Vec<_>>()
                    }),
                )
                .h(px((n as f32 * ROW).min(360.)))
                .into_any_element()
            },
        )
    }
}

/// Add it and say what happened (`addToOne`): added, already there, or refused.
pub(super) fn add(song: SongItem, target: BrowseItem, cx: &mut App) {
    let name = target.title.clone();
    nav::try_run(cx, move |st| async move {
        let added = if is_local_playlist(&target.id) {
            writes::add_to_local_playlist(&st, &target.id, vec![song])?.first() == Some(&true)
        } else {
            writes::add_to_playlist(&st, &target.id, &song.video_id, false).await.map_err(|e| {
                if e == NOT_EDITABLE {
                    tf("toasts.playlist_not_editable", &[("playlist", &name)])
                } else {
                    e
                }
            })?
        };
        let key = if added { "toasts.added_one" } else { "toasts.already_in" };
        Ok(Some(tf(key, &[("playlist", &name)])))
    });
}
