//! The window: sidebar, the page, the queue panel and the player bar.
//!
//! Every stable region is its own entity drawn through `AnyView::cached`, notified only when its
//! own state changes: GPUI re-renders whatever is not cached on every frame anything asks for, and
//! the player bar asks four times a second while playing. A cached view is laid out as its own
//! root, so its root element is `size_full()`.

mod bar;
mod queue;
mod search;
mod widgets;

use std::sync::Arc;

use gpui::{
    div, prelude::*, px, size, AnyView, App, Bounds, Context, Entity, SharedString,
    StyleRefinement, TitlebarOptions, Window, WindowBounds, WindowOptions,
};
use gpui_component::{ActiveTheme as _, Root};
use limusic_core::rt;
use limusic_core::state::AppState;
use serde_json::Value;
use tokio::sync::mpsc::UnboundedReceiver;

use crate::front::Msg;
use crate::i18n::t;
use crate::model::{Playback, Queue};
pub use bar::PlayerBar;
pub use queue::QueuePanel;
pub use search::SearchPage;
use widgets::*;

pub fn open(state: Arc<AppState>, mut rx: UnboundedReceiver<Msg>, cx: &mut App) {
    // What happened before the window listened, then only what changes after: drop the events
    // already queued, since the snapshot is at least as new as each of them.
    while rx.try_recv().is_ok() {}
    let (pb, q) =
        rt::block_on(async { (state.playback_snapshot().await, state.queue_snapshot().await) });
    let playback = cx.new(|_| Playback::from_snapshot(&pb));
    let queue = cx.new(|_| Queue::from_snapshot(&q));

    let bounds = Bounds::centered(None, size(px(1200.), px(800.)), cx);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions { title: Some("Limusic".into()), ..Default::default() }),
        app_id: Some("limusic-native".into()),
        // The app's hard floor (#703).
        window_min_size: Some(size(px(640.), px(620.))),
        ..Default::default()
    };
    let (pb2, q2) = (playback.clone(), queue.clone());
    let window = cx
        .open_window(options, |window, cx| {
            let shell = cx.new(|cx| Shell::new(state.clone(), pb2, q2, window, cx));
            cx.new(|cx| Root::new(shell, window, cx))
        })
        .expect("could not open the window");

    // No tray yet, so closing the window quits, and quitting saves where the song was.
    cx.on_window_closed(|cx, _| cx.quit()).detach();
    let st = state.clone();
    cx.on_app_quit(move |_| {
        st.flush_position();
        async {}
    })
    .detach();

    cx.spawn(async move |cx| {
        while let Some(msg) = rx.recv().await {
            cx.update(|cx| match msg {
                Msg::Raise => {
                    let _ = window.update(cx, |_, window, _| window.activate_window());
                }
                Msg::Event(name, json) => {
                    let v: Value = serde_json::from_str(&json).unwrap_or(Value::Null);
                    playback.update(cx, |p, cx| {
                        if p.apply(&name, &v) {
                            cx.notify()
                        }
                    });
                    queue.update(cx, |q, cx| {
                        if q.apply(&name, &v) {
                            cx.notify()
                        }
                    });
                }
            });
        }
    })
    .detach();
}

/// Run an engine call on its runtime; the result comes back as an event.
pub(super) fn engine(
    state: &Arc<AppState>,
    f: impl FnOnce(Arc<AppState>) -> BoxFuture + Send + 'static,
) {
    let st = state.clone();
    rt::spawn(async move { f(st).await });
}

pub(super) type BoxFuture = std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>;

#[derive(Clone, Copy, PartialEq)]
enum Page {
    Search,
}

pub(super) struct ToggleQueue;

pub struct Shell {
    page: Page,
    search: Entity<SearchPage>,
    queue_panel: Entity<QueuePanel>,
    bar: Entity<PlayerBar>,
    show_queue: bool,
}

impl Shell {
    fn new(
        state: Arc<AppState>,
        playback: Entity<Playback>,
        queue: Entity<Queue>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = cx.new(|cx| SearchPage::new(state.clone(), window, cx));
        let queue_panel = cx.new(|cx| QueuePanel::new(state.clone(), queue.clone(), cx));
        let bar = cx.new(|cx| PlayerBar::new(state, playback, queue, window, cx));
        cx.subscribe(&bar, |this, _, _: &ToggleQueue, cx| {
            this.show_queue = !this.show_queue;
            cx.notify();
        })
        .detach();
        Shell { page: Page::Search, search, queue_panel, bar, show_queue: true }
    }

    fn nav_item(
        &self,
        page: Page,
        icon_name: &str,
        label: String,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.theme();
        let active = self.page == page;
        div()
            .id(SharedString::from(icon_name.to_owned()))
            .h(px(36.))
            .px_3()
            .flex()
            .items_center()
            .gap_3()
            .rounded_md()
            .text_sm()
            .cursor_pointer()
            .text_color(if active {
                theme.sidebar_accent_foreground
            } else {
                theme.muted_foreground
            })
            .when(active, |d| d.bg(theme.sidebar_accent))
            .hover(|s| s.bg(theme.sidebar_accent))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.page = page;
                cx.notify();
            }))
            .child(icon(icon_name).size(px(20.)).text_color(if active {
                theme.sidebar_accent_foreground
            } else {
                theme.muted_foreground
            }))
            .child(label)
    }
}

impl Render for Shell {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (bg, fg, sidebar, border) =
            (theme.background, theme.foreground, theme.sidebar, theme.sidebar_border);
        let page = match self.page {
            Page::Search => AnyView::from(self.search.clone()),
        };
        let fill = || StyleRefinement::default().flex_1().min_w_0().min_h_0().flex().flex_col();
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(bg)
            .text_color(fg)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(
                        div()
                            .w(px(240.))
                            .flex_none()
                            .p_3()
                            .gap_1()
                            .flex()
                            .flex_col()
                            .bg(sidebar)
                            .border_r_1()
                            .border_color(border)
                            .child(self.nav_item(
                                Page::Search,
                                "Search01Icon",
                                t("nav.search"),
                                cx,
                            )),
                    )
                    .child(page.cached(fill()))
                    .when(self.show_queue, |d| {
                        d.child(
                            div()
                                .w(px(360.))
                                .flex_none()
                                .flex()
                                .flex_col()
                                .border_l_1()
                                .border_color(border)
                                .child(AnyView::from(self.queue_panel.clone()).cached(fill())),
                        )
                    }),
            )
            .child(self.bar.clone())
    }
}
