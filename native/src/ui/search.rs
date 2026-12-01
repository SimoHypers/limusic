//! The search page.

use std::ops::Range;
use std::sync::Arc;

use gpui::{
    div, prelude::*, px, uniform_list, AnyElement, Context, Entity, SharedString,
    UniformListScrollHandle, Window,
};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::ActiveTheme as _;
use innertube::SongItem;
use limusic_core::rt;
use limusic_core::state::AppState;

use super::engine;
use super::widgets::*;
use crate::i18n::{t, tf};

enum Status {
    Idle,
    Searching,
    Done,
    Failed(String),
}

pub struct SearchPage {
    state: Arc<AppState>,
    input: Entity<InputState>,
    query: String,
    results: Vec<SongItem>,
    status: Status,
    scroll: UniformListScrollHandle,
}

impl SearchPage {
    pub(super) fn new(state: Arc<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input =
            cx.new(|cx| InputState::new(window, cx).placeholder(t("common.search_placeholder")));
        cx.subscribe_in(&input, window, |this, _, ev: &InputEvent, _, cx| {
            if let InputEvent::PressEnter { .. } = ev {
                this.search(cx);
            }
        })
        .detach();
        SearchPage {
            state,
            input,
            query: String::new(),
            results: Vec::new(),
            status: Status::Idle,
            scroll: UniformListScrollHandle::new(),
        }
    }

    fn search(&mut self, cx: &mut Context<Self>) {
        let query = self.input.read(cx).value().trim().to_owned();
        if query.is_empty() {
            return;
        }
        self.query = query.clone();
        self.status = Status::Searching;
        cx.notify();
        let st = self.state.clone();
        let job = rt::spawn(async move {
            let client =
                st.clients.get(innertube::METADATA_CLIENT).ok_or("metadata client missing")?;
            // A submitted query goes to the account's search history, as in the web UI (#203).
            st.it
                .search_songs(client, &query, true)
                .await
                .map(|r| r.items)
                .map_err(|e| e.to_string())
        });
        cx.spawn(async move |this, cx| {
            let result = job.await.unwrap_or_else(|e| Err(e.to_string()));
            let _ = this.update(cx, |this, cx| {
                // A newer search replaced this one while it ran.
                if !matches!(this.status, Status::Searching) {
                    return;
                }
                match result {
                    Ok(items) => {
                        this.results = items;
                        this.status = Status::Done;
                        this.scroll.scroll_to_item(0, gpui::ScrollStrategy::Top);
                    }
                    Err(e) => this.status = Status::Failed(e),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn row(&self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let song = &self.results[ix];
        let (muted, hover) = (theme.muted_foreground, theme.muted);
        let subtitle = match &song.album {
            Some(album) if !album.is_empty() => format!("{} • {album}", song.artists),
            _ => song.artists.clone(),
        };
        let (play, next, add) = (song.clone(), song.clone(), song.clone());
        let group = SharedString::from(format!("result-{ix}"));
        div()
            .id(("result", ix))
            .group(group.clone())
            .h(px(56.))
            .px_3()
            .flex()
            .items_center()
            .gap_3()
            .rounded_md()
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
            .on_click(cx.listener(move |this, _, _, _| {
                let item = play.clone();
                engine(&this.state, move |st| Box::pin(async move { st.play_song(item).await }));
            }))
            .child(cover(song, 40., crate::theme::radius_md(), 96, cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(div().text_sm().truncate().child(song.title.clone()))
                    .child(div().text_xs().text_color(muted).truncate().child(subtitle)),
            )
            .child(
                div()
                    .flex()
                    .gap_1()
                    .invisible()
                    .group_hover(group, |s| s.visible())
                    .child(icon_button(
                        ("next", ix),
                        "ArrowUpNarrowWideIcon",
                        20.,
                        t("player.play_next"),
                        muted,
                        cx,
                        {
                            let st = self.state.clone();
                            move |_, _, cx| {
                                cx.stop_propagation();
                                let item = next.clone();
                                engine(&st, move |st| {
                                    Box::pin(async move { st.play_next(vec![item], None).await })
                                });
                            }
                        },
                    ))
                    .child(icon_button(
                        ("add", ix),
                        "ArrowDownWideNarrowIcon",
                        20.,
                        t("player.add_to_queue"),
                        muted,
                        cx,
                        {
                            let st = self.state.clone();
                            move |_, _, cx| {
                                cx.stop_propagation();
                                let item = add.clone();
                                engine(&st, move |st| {
                                    Box::pin(async move {
                                        st.add_to_queue(vec![item], None, None).await
                                    })
                                });
                            }
                        },
                    )),
            )
            .child(
                div()
                    .w(px(48.))
                    .flex_none()
                    .text_xs()
                    .text_color(muted)
                    .text_right()
                    .child(song.duration.clone().unwrap_or_default()),
            )
            .into_any_element()
    }
}

impl Render for SearchPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let note = |text: String| {
            div().px_3().py_8().text_sm().text_color(muted).child(text).into_any_element()
        };
        let body = match &self.status {
            Status::Idle => note(t("common.search_prompt")),
            Status::Searching => note(t("common.searching")),
            Status::Failed(e) => note(e.clone()),
            Status::Done if self.results.is_empty() => {
                note(tf("common.no_results", &[("query", &self.query)]))
            }
            Status::Done => uniform_list(
                "results",
                self.results.len(),
                cx.processor(|this, range: Range<usize>, _, cx| {
                    range.map(|ix| this.row(ix, cx)).collect::<Vec<_>>()
                }),
            )
            .track_scroll(&self.scroll)
            .flex_1()
            .into_any_element(),
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .px_6()
            .pt_6()
            .gap_4()
            .child(div().max_w(px(640.)).child(Input::new(&self.input)))
            .child(div().flex_1().min_h_0().flex().flex_col().child(body))
    }
}
