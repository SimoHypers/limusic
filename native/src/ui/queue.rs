//! The queue (`QueueList.svelte`), shown in the queue side panel and in the now-playing view's
//! Queue tab: where it plays from and what is left, then the rows, autoplay's under a divider.

use std::ops::Range;
use std::sync::Arc;

use gpui::{
    div, point, prelude::*, px, uniform_list, AnyElement, Context, Entity, FontWeight,
    ScrollStrategy, SharedString, UniformListScrollHandle, Window,
};
use gpui_component::ActiveTheme as _;
use limusic_core::state::AppState;

use super::engine;
use super::widgets::*;
use crate::i18n::{t, tf};
use crate::model::Queue;
use crate::theme;

/// Every row is this tall (`p-2` around a 40px cover), the divider too, so the list can window.
const ROW: f32 = 56.;

/// What a list row is: a queue row by its index in the queue, or the autoplay divider.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Row {
    Song(usize),
    Autoplay,
}

/// The list's rows: the queue in order, with the divider before autoplay's first track.
fn rows(len: usize, autoplay_from: Option<usize>) -> (usize, impl Fn(usize) -> Row) {
    let count = len + autoplay_from.is_some() as usize;
    (count, move |ix| match autoplay_from {
        Some(a) if ix == a => Row::Autoplay,
        Some(a) if ix > a => Row::Song(ix - 1),
        _ => Row::Song(ix),
    })
}

/// Where queue row `i` sits in the list.
fn list_index(i: usize, autoplay_from: Option<usize>) -> usize {
    i + autoplay_from.is_some_and(|a| i >= a) as usize
}

pub struct QueueList {
    state: Arc<AppState>,
    queue: Entity<Queue>,
    scroll: UniformListScrollHandle,
    /// The playing row, as last drawn, so a track change can keep it where the eye is.
    current: usize,
    /// The list has been put on the playing row once.
    placed: bool,
}

impl QueueList {
    pub(super) fn new(state: Arc<AppState>, queue: Entity<Queue>, cx: &mut Context<Self>) -> Self {
        cx.observe(&queue, |this, q, cx| {
            let q = q.read(cx);
            if q.current != this.current {
                this.follow(this.current, q.current, q.autoplay_from());
                this.current = q.current;
            }
            cx.notify();
        })
        .detach();
        let current = queue.read(cx).current;
        QueueList { state, queue, scroll: UniformListScrollHandle::new(), current, placed: false }
    }

    /// The playing row keeps its place on screen when the track changes: the list scrolls by the
    /// rows the pointer moved. Only while that row was in view, so someone reading the far end of
    /// a long playlist is not dragged back every three minutes (`followPlaying`).
    fn follow(&self, from: usize, to: usize, autoplay_from: Option<usize>) {
        let handle = &self.scroll.0.borrow().base_handle;
        let (offset, view) = (handle.offset(), handle.bounds().size.height);
        let top = px(list_index(from, autoplay_from) as f32 * ROW);
        let shown = top + px(ROW) > -offset.y && top < -offset.y + view;
        if !shown || view <= px(0.) {
            return;
        }
        let moved = px((list_index(to, autoplay_from) as f32
            - list_index(from, autoplay_from) as f32)
            * ROW);
        let y = (offset.y - moved).clamp(-handle.max_offset().y, px(0.));
        handle.set_offset(point(offset.x, y));
    }

    fn row(&self, row: Row, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, primary, border) = (theme.muted_foreground, theme.primary, theme.border);
        let hover = theme.accent.opacity(0.1);
        let ix = match row {
            Row::Song(i) => i,
            Row::Autoplay => {
                return div()
                    .h(px(ROW))
                    .flex()
                    .flex_col()
                    .justify_end()
                    .pt_2()
                    .child(
                        div()
                            .flex_1()
                            .mx_2()
                            .px_2()
                            .pb_1p5()
                            .flex()
                            .items_end()
                            .gap_2()
                            .border_t_1()
                            .border_color(border)
                            .text_color(muted)
                            .child(icon("InfinityIcon").size(px(14.)).text_color(muted))
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(t("player.autoplay")),
                            ),
                    )
                    .into_any_element();
            }
        };
        let q = self.queue.read(cx);
        let song = &q.items[ix];
        let current = ix == q.current;
        let group = SharedString::from(format!("queue-{ix}"));
        let number = div()
            .relative()
            .w_5()
            .flex_none()
            .flex()
            .justify_center()
            .text_xs()
            .text_color(if current { primary } else { muted })
            // Kept in the flow, invisible, on the playing row: it is what sizes the column.
            .child(
                div()
                    .when(current, |d| d.invisible())
                    .group_hover(group.clone(), |s| s.invisible())
                    .child((ix + 1).to_string()),
            )
            .when(current, |d| {
                d.child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .group_hover(group.clone(), |s| s.invisible())
                        .child(icon("VolumeHighIcon").size(px(14.)).text_color(primary)),
                )
            })
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .invisible()
                    .group_hover(group.clone(), |s| s.visible())
                    .child(icon("PlayIcon").size(px(14.)).text_color(if current {
                        primary
                    } else {
                        muted
                    })),
            );
        div()
            .id(("queue", ix))
            .group(group.clone())
            .h(px(ROW))
            .p_2()
            .flex()
            .items_center()
            .gap_3()
            .rounded(theme::radius_lg())
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
            .on_click(cx.listener(move |this, _, _, _| {
                engine(&this.state, move |st| {
                    Box::pin(async move { st.play_index_at(ix, None).await })
                });
            }))
            .child(number)
            .child(cover(song, 40., theme::radius_md(), 96, cx))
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
                            .when(current, |d| d.text_color(primary))
                            .child(song.title.clone()),
                    )
                    .child(
                        div().text_xs().text_color(muted).truncate().child(song.artists.clone()),
                    ),
            )
            // shortcut: remove only; the ⋮ track menu (play next, playlist, radio, go to) comes
            // with M3, one menu for every list.
            .when(!current, |d| {
                d.child(
                    div().invisible().group_hover(group, |s| s.visible()).child(
                        icon_button(
                            ("remove", ix),
                            "Cancel01Icon",
                            16.,
                            t("player.remove_from_queue"),
                            muted,
                            cx,
                            {
                                let st = self.state.clone();
                                move |_, _, _| {
                                    engine(&st, move |st| {
                                        Box::pin(async move { st.remove_from_queue(ix).await })
                                    });
                                }
                            },
                        )
                        .size(px(28.))
                        .rounded(theme::radius_md()),
                    ),
                )
            })
            .into_any_element()
    }
}

impl Render for QueueList {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let q = self.queue.read(cx);
        if q.items.is_empty() {
            return div()
                .size_full()
                .p_4()
                .text_sm()
                .text_color(muted)
                .child(t("player.empty_queue"))
                .into_any_element();
        }
        let autoplay_from = q.autoplay_from();
        let (count, row_at) = rows(q.items.len(), autoplay_from);
        if !self.placed {
            // Opened: the playing row at the top, with what plays next under it.
            self.placed = true;
            self.scroll.scroll_to_item(list_index(q.current, autoplay_from), ScrollStrategy::Top);
        }
        let (left, _secs) = q.left();
        // shortcut: the count only; the web UI adds "· 48 min" through Intl's unit format, which
        // needs a per-locale formatter here.
        let left = match left {
            0 => String::new(),
            1 => t("player.songs_left_one"),
            n => tf("player.songs_left", &[("count", &n.to_string())]),
        };
        let header = div()
            .flex_none()
            .px_4()
            .pt_3()
            .pb_2()
            .flex()
            .flex_col()
            .when_some(q.source_name.clone(), |d, name| {
                d.child(div().text_xs().text_color(muted).child(t("player.playing_from")))
                    .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).truncate().child(name))
            })
            .when(!left.is_empty(), |d| {
                d.child(div().text_xs().text_color(muted).truncate().child(left))
            });
        let list = uniform_list(
            "queue",
            count,
            cx.processor(move |this, range: Range<usize>, _, cx| {
                range.map(|ix| this.row(row_at(ix), cx)).collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.scroll)
        .flex_1()
        .px_2()
        .pt_1();
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(header)
            .child(div().flex_1().min_h_0().flex().flex_col().child(list))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn divider_sits_before_autoplay() {
        let (count, at) = rows(5, Some(3));
        assert_eq!(count, 6);
        let all: Vec<Row> = (0..count).map(at).collect();
        assert_eq!(
            all,
            [Row::Song(0), Row::Song(1), Row::Song(2), Row::Autoplay, Row::Song(3), Row::Song(4)]
        );
        assert_eq!(list_index(4, Some(3)), 5);
        assert_eq!(list_index(2, Some(3)), 2);
        assert_eq!(rows(2, None).0, 2);
    }
}
