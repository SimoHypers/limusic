//! Save to playlist (`AddToPlaylist.svelte`): the playlists a song can go in, filtered as you type,
//! one click to add. A kit dialog over the window.

use std::ops::Range;

use gpui::{
    div, prelude::*, px, uniform_list, AnyElement, App, Context, Entity, FocusHandle, FontWeight,
    Subscription, Window,
};
use gpui_base::actions::Confirm;
use gpui_component::input::{Enter, Input, InputEvent, InputState};
use gpui_component::{ActiveTheme as _, WindowExt as _};
use innertube::{BrowseItem, SongItem};
use limusic_core::state::{is_local_playlist, ON_REPEAT_ID, PLAYLIST_INDEX_READONLY};
use limusic_core::writes::{self, LIKED_MUSIC_ID, NOT_EDITABLE};

use super::widgets::cover;
use super::{cards, motion, nav};
use crate::i18n::{t, tf};
use crate::theme;

// shortcut: one playlist per click, no multi-select, no duplicates step and no "New playlist" row,
// which the web picker has; YouTube refuses a duplicate itself, and the toast says so.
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
    /// The picker's own focus, for when the field is not there to hold it.
    focus: FocusHandle,
    /// What the filter lets through, as last drawn.
    shown: Vec<BrowseItem>,
    _sub: Subscription,
}

impl Picker {
    fn new(song: SongItem, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input =
            cx.new(|cx| InputState::new(window, cx).placeholder(t("library.search_playlists")));
        let _sub = cx.subscribe(&input, |_, _, _: &InputEvent, cx| cx.notify());
        let focus = cx.focus_handle();
        let picker = Picker { song, input, focus, shown: Vec::new(), _sub };
        // The field is only drawn with more than one playlist to choose between, and the dialog
        // takes the window's focus as it opens: focus the field, or with no field the picker's own
        // root, once it has, so typing lands in the field and Enter in the picker.
        cx.defer_in(window, |this, window, cx| {
            if this.targets(cx).len() > 1 {
                this.input.update(cx, |i, cx| i.focus(window, cx));
            } else {
                this.focus.focus(window, cx);
            }
        });
        picker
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
        cx.global::<nav::Ui>()
            .library
            .read(cx)
            .playlists
            .iter()
            .filter(|p| {
                p.id != ON_REPEAT_ID && p.id != LIKED_MUSIC_ID && !read_only.contains(&p.id)
            })
            .filter(|p| !local_song || is_local_playlist(&p.id))
            .cloned()
            .collect()
    }

    /// Enter takes the first playlist the filter lets through, or does nothing when it lets none.
    fn take_first(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(first) = self.shown.first().cloned() else { return };
        window.close_dialog(cx);
        add(self.song.clone(), first, cx);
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

/// A row's height; the list shows up to six and a half before it scrolls.
const ROW: f32 = 56.;

impl Render for Picker {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let mut targets = self.targets(cx);
        // A filter field only where there is more than one playlist to filter (`AddToPlaylist`).
        let filterable = targets.len() > 1;
        let filter = self.input.read(cx).value().trim().to_lowercase();
        targets.retain(|p| p.title.to_lowercase().contains(&filter));
        self.shown = targets;
        let n = self.shown.len();
        let loading = cx.global::<nav::Ui>().library.read(cx).loading;
        div()
            .flex()
            .flex_col()
            .gap_3()
            .track_focus(&self.focus)
            // Ahead of the field's own bindings: Enter takes the first playlist the filter lets
            // through, as the web picker's `onkeydown` does (`AddToPlaylist.svelte`). With no
            // field the picker holds the focus, and Enter is the dialog's `Confirm`: taken here
            // too, so it neither closes the dialog nor loses the pick.
            .capture_action(cx.listener(|this, _: &Enter, window, cx| {
                cx.stop_propagation();
                this.take_first(window, cx);
            }))
            .capture_action(cx.listener(|this, _: &Confirm, window, cx| {
                cx.stop_propagation();
                this.take_first(window, cx);
            }))
            .when(filterable, |d| d.child(Input::new(&self.input)))
            .child(if n == 0 {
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
            })
    }
}

/// Add it and say what happened (`addToOne`): added, already there, or refused. A song that went
/// in moves the playlist's count where the sidebar and the cards read it.
pub(super) fn add(song: SongItem, target: BrowseItem, cx: &mut App) {
    let name = target.title.clone();
    let id = target.id.clone();
    nav::try_run_then(
        cx,
        move |st| async move {
            let added = if is_local_playlist(&target.id) {
                writes::add_to_local_playlist(&st, &target.id, vec![song])?.first() == Some(&true)
            } else {
                writes::add_to_playlist(&st, &target.id, &song.video_id, false).await.map_err(
                    |e| {
                        if e == NOT_EDITABLE {
                            tf("toasts.playlist_not_editable", &[("playlist", &name)])
                        } else {
                            e
                        }
                    },
                )?
            };
            let key = if added { "toasts.added_one" } else { "toasts.already_in" };
            Ok((Some(tf(key, &[("playlist", &name)])), added))
        },
        move |cx, added: bool| {
            if !added {
                return;
            }
            let st = nav::state(cx);
            let library = cx.global::<nav::Ui>().library.clone();
            library.update(cx, |l, cx| {
                if l.bump_track_count(&st, &id) {
                    cx.notify();
                }
            });
        },
    );
}
