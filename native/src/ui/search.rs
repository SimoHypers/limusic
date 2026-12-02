//! The search page.

use std::ops::Range;
use std::sync::Arc;

use gpui::{
    div, prelude::*, px, uniform_list, AnyElement, Context, Entity, UniformListScrollHandle, Window,
};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::ActiveTheme as _;
use innertube::SongItem;
use limusic_core::rt;
use limusic_core::state::AppState;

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

    /// Search for `query` as if it had been typed here (Home's search box).
    pub(super) fn run(&mut self, query: String, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |s, cx| s.set_value(query, window, cx));
        self.search(cx);
    }

    fn search(&mut self, cx: &mut Context<Self>) {
        let query = self.input.read(cx).value().trim().to_owned();
        if query.is_empty() {
            return;
        }
        self.query = query.clone();
        let want = query.clone();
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
                if this.query != want || !matches!(this.status, Status::Searching) {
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
        let song = &self.results[ix];
        let play = song.clone();
        super::tracks::track_row(
            ("result", ix),
            song,
            super::tracks::RowOpts::default(),
            super::tracks::From::List,
            cx,
            move |cx| super::cards::play_song(play.clone(), cx),
        )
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
            Status::Searching => {
                div().children((0..8).map(|_| super::skeleton::row(true))).into_any_element()
            }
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
