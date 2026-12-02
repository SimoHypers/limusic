//! Home (`routes/+page.svelte`): the greeting, the mood chips, and YouTube Music's shelves, more
//! of them loaded as the page nears its end.

use std::sync::Arc;

use chrono::Timelike as _;
use gpui::{
    div, list, prelude::*, px, AnyElement, Context, Entity, FontWeight, ListAlignment, ListState,
    ScrollHandle, SharedString, Window,
};
use gpui_component::button::ButtonVariants as _;
use gpui_component::ActiveTheme as _;
use innertube::models::browse::{HomeChip, Section};
use limusic_core::state::AppState;

use super::cards;
use super::nav::fetch;
use super::widgets::button;
use crate::i18n::t;
use crate::model::Playback;
use crate::theme;

enum Status {
    Loading,
    Ready,
    Failed(String),
}

pub struct HomePage {
    state: Arc<AppState>,
    greeting: String,
    chips: Vec<HomeChip>,
    /// The chip the feed is for; none is "All".
    selected: Option<String>,
    /// Bumped by every load, so a reply to an earlier one (chip A, B, then A again) is dropped.
    gen: u64,
    sections: Vec<Section>,
    continuation: Option<String>,
    status: Status,
    loading_more: bool,
    more_failed: bool,
    list: ListState,
    /// Each shelf's sideways scroll, by its place in `sections`.
    shelf_scroll: Vec<ScrollHandle>,
    /// The playing song, so a song shelf lights its row.
    now: Option<String>,
}

/// Rows before the shelves: the greeting, the chips.
const HEAD: usize = 2;

impl HomePage {
    pub(super) fn new(
        state: Arc<AppState>,
        playback: Entity<Playback>,
        cx: &mut Context<Self>,
    ) -> Self {
        // Fixed when the page is made: a greeting that flips mid-session is uncanny.
        let hour = chrono::Local::now().hour();
        let key = match hour {
            0..5 => "home.good_night",
            5..12 => "home.good_morning",
            12..18 => "home.good_afternoon",
            _ => "home.good_evening",
        };
        let account = state.account_snapshot();
        let first =
            account["name"].as_str().and_then(|n| n.split(' ').next()).filter(|n| !n.is_empty());
        let greeting = match first {
            Some(name) => format!("{}, {name}", t(key)),
            None => t(key),
        };
        cx.observe(&playback, |this, pb, cx| {
            let now = pb.read(cx).now.as_ref().map(|s| s.video_id.clone());
            if now != this.now {
                this.now = now;
                cx.notify();
            }
        })
        .detach();
        let now = playback.read(cx).now.as_ref().map(|s| s.video_id.clone());
        let list = ListState::new(HEAD + 1, ListAlignment::Top, px(600.));
        let this = cx.entity().downgrade();
        list.set_scroll_handler(move |ev, _, cx| {
            // Near the end: the next page of shelves, as the web UI's sentinel asks for it.
            if ev.visible_range.end + 2 >= ev.count {
                let _ = this.update(cx, |this, cx| this.load_more(cx));
            }
        });
        let mut page = HomePage {
            state,
            greeting,
            chips: Vec::new(),
            selected: None,
            gen: 0,
            sections: Vec::new(),
            continuation: None,
            status: Status::Loading,
            loading_more: false,
            more_failed: false,
            list,
            shelf_scroll: Vec::new(),
            now,
        };
        page.load(None, cx);
        page
    }

    fn rows(&self) -> usize {
        HEAD + self.sections.len() + 1
    }

    fn load(&mut self, params: Option<String>, cx: &mut Context<Self>) {
        self.selected = params.clone();
        self.status = Status::Loading;
        self.loading_more = false;
        self.more_failed = false;
        self.gen += 1;
        let gen = self.gen;
        cx.notify();
        let st = self.state.clone();
        let want = params.clone();
        fetch(
            cx,
            async move {
                let client = limusic_core::pages::metadata_client(&st)?;
                st.it.home(client, params.as_deref()).await.map_err(|e| e.to_string())
            },
            move |this, got, cx| {
                // A newer load started while this one ran.
                if this.gen != gen {
                    return;
                }
                match got {
                    Ok(home) => {
                        // The chips come with the plain feed; a chip's own feed repeats or drops them.
                        if want.is_none() || this.chips.is_empty() {
                            this.chips = home.chips;
                        }
                        this.sections = home.sections;
                        this.shelf_scroll.clear();
                        this.continuation = home.continuation;
                        this.status = Status::Ready;
                    }
                    Err(e) => this.status = Status::Failed(e),
                }
                this.list.reset(this.rows());
                cx.notify();
            },
        );
    }

    fn load_more(&mut self, cx: &mut Context<Self>) {
        let Some(token) = self.continuation.clone() else { return };
        if self.loading_more || self.more_failed || !matches!(self.status, Status::Ready) {
            return;
        }
        self.loading_more = true;
        let st = self.state.clone();
        let gen = self.gen;
        fetch(
            cx,
            async move {
                let client = limusic_core::pages::metadata_client(&st)?;
                st.it.home_continuation(client, &token).await.map_err(|e| e.to_string())
            },
            move |this, got, cx| {
                if this.gen != gen {
                    return;
                }
                this.loading_more = false;
                match got {
                    Ok(more) => {
                        let at = HEAD + this.sections.len();
                        let n = more.sections.len();
                        this.sections.extend(more.sections);
                        this.continuation = more.continuation;
                        this.list.splice(at..at, n);
                    }
                    Err(e) => {
                        tracing::warn!("home: more shelves failed: {e}");
                        this.more_failed = true;
                        super::toast::error(cx, t("toasts.could_not_load_more"));
                    }
                }
                cx.notify();
            },
        );
    }

    fn chips(&self, cx: &mut Context<Self>) -> AnyElement {
        let chip = |key: SharedString, label: String, on: bool, params: Option<String>| {
            button(key)
                .map(|b| if on { b.primary() } else { b.secondary() })
                .label(label)
                .rounded_full()
                .px_3()
                .font_weight(FontWeight::MEDIUM)
                .on_click(cx.listener(move |this, _, _, cx| {
                    if this.selected != params {
                        this.load(params.clone(), cx);
                    }
                }))
        };
        div()
            .id("chips")
            .px_6()
            .pb_6()
            .flex()
            .gap_2()
            .overflow_x_scroll()
            .restrict_scroll_to_axis()
            .when(!self.chips.is_empty(), |d| {
                d.child(chip("chip-all".into(), t("common.all"), self.selected.is_none(), None))
            })
            .children(self.chips.iter().enumerate().map(|(i, c)| {
                chip(
                    SharedString::from(format!("chip-{i}")),
                    c.title.clone(),
                    self.selected.as_deref() == Some(c.params.as_str()),
                    Some(c.params.clone()),
                )
            }))
            .into_any_element()
    }

    fn row(&mut self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let note = |text: String| {
            div().px_6().py_10().text_sm().text_color(muted).child(text).into_any_element()
        };
        match ix {
            0 => div()
                .px_6()
                .pt_10()
                .pb_4()
                .child(
                    div()
                        .truncate()
                        .font_family(theme::heading())
                        .text_3xl()
                        .font_weight(FontWeight::BOLD)
                        .child(self.greeting.clone()),
                )
                .into_any_element(),
            1 => self.chips(cx),
            ix if ix < HEAD + self.sections.len() => {
                let scroll = cards::shelf_scroll(&mut self.shelf_scroll, ix - HEAD);
                let s = &self.sections[ix - HEAD];
                div()
                    .px_6()
                    .pb_8()
                    .child(cards::shelf(
                        &format!("home-{ix}"),
                        &s.title,
                        &s.items,
                        self.now.as_deref(),
                        &scroll,
                        cx,
                    ))
                    .into_any_element()
            }
            _ => match &self.status {
                Status::Loading => {
                    div().px_6().child(super::skeleton::shelves(3)).into_any_element()
                }
                Status::Failed(e) => note(e.clone()),
                Status::Ready if self.sections.is_empty() => {
                    note(t(if self.state.it.is_logged_in() {
                        "home.feed_empty"
                    } else {
                        "home.signed_out_hint"
                    }))
                }
                Status::Ready if self.loading_more => {
                    div().px_6().child(super::skeleton::shelves(1)).into_any_element()
                }
                Status::Ready => div().h(px(24.)).into_any_element(),
            },
        }
    }
}

impl Render for HomePage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(
            list(self.list.clone(), cx.processor(|this, ix, _, cx| this.row(ix, cx))).size_full(),
        )
    }
}
