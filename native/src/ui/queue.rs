//! The queue panel.

use std::ops::Range;
use std::sync::Arc;

use gpui::{
    div, prelude::*, px, uniform_list, AnyElement, Context, Entity, SharedString,
    UniformListScrollHandle, Window,
};
use gpui_component::ActiveTheme as _;
use limusic_core::state::AppState;

use super::engine;
use super::widgets::*;
use crate::i18n::t;
use crate::model::Queue;

pub struct QueuePanel {
    state: Arc<AppState>,
    queue: Entity<Queue>,
    scroll: UniformListScrollHandle,
}

impl QueuePanel {
    pub(super) fn new(state: Arc<AppState>, queue: Entity<Queue>, cx: &mut Context<Self>) -> Self {
        cx.observe(&queue, |_, _, cx| cx.notify()).detach();
        QueuePanel { state, queue, scroll: UniformListScrollHandle::new() }
    }

    fn row(&self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let q = self.queue.read(cx);
        let song = &q.items[ix];
        let current = ix == q.current;
        let (muted, hover, primary) = (theme.muted_foreground, theme.muted, theme.primary);
        let group = SharedString::from(format!("queue-{ix}"));
        div()
            .id(("queue", ix))
            .group(group.clone())
            .h(px(56.))
            .px_3()
            .flex()
            .items_center()
            .gap_3()
            .rounded_md()
            .cursor_pointer()
            .when(current, |d| d.bg(hover))
            .hover(move |s| s.bg(hover))
            .on_click(cx.listener(move |this, _, _, _| {
                engine(&this.state, move |st| {
                    Box::pin(async move { st.play_index_at(ix, None).await })
                });
            }))
            .child(cover(song, 40., crate::theme::radius_md(), 96, cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .text_sm()
                            .truncate()
                            .when(current, |d| d.text_color(primary))
                            .child(song.title.clone()),
                    )
                    .child(
                        div().text_xs().text_color(muted).truncate().child(song.artists.clone()),
                    ),
            )
            .when(!current, |d| {
                d.child(div().invisible().group_hover(group, |s| s.visible()).child(icon_button(
                    ("remove", ix),
                    "Cancel01Icon",
                    20.,
                    t("player.remove_from_queue"),
                    muted,
                    cx,
                    {
                        let st = self.state.clone();
                        move |_, _, cx| {
                            cx.stop_propagation();
                            engine(&st, move |st| {
                                Box::pin(async move { st.remove_from_queue(ix).await })
                            });
                        }
                    },
                )))
            })
            .into_any_element()
    }
}

impl Render for QueuePanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let len = self.queue.read(cx).items.len();
        let header = div()
            .px_4()
            .pt_4()
            .pb_2()
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .child(t("queue.title"));
        let body = if len == 0 {
            div()
                .px_4()
                .py_8()
                .text_sm()
                .text_color(theme.muted_foreground)
                .child(t("player.empty_queue"))
                .into_any_element()
        } else {
            uniform_list(
                "queue",
                len,
                cx.processor(|this, range: Range<usize>, _, cx| {
                    range.map(|ix| this.row(ix, cx)).collect::<Vec<_>>()
                }),
            )
            .track_scroll(&self.scroll)
            .flex_1()
            .px_1()
            .into_any_element()
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(header)
            .child(div().flex_1().min_h_0().flex().flex_col().child(body))
    }
}
