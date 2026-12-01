//! The window: sidebar, the page, the queue panel and the player bar.
//!
//! Every stable region is its own entity drawn through `AnyView::cached`, notified only when its
//! own state changes: GPUI re-renders whatever is not cached on every frame anything asks for, and
//! the player bar asks four times a second while playing. A cached view is laid out as its own
//! root, so its root element is `size_full()`.

use std::ops::Range;
use std::sync::Arc;

use gpui::{
    div, img, prelude::*, px, relative, size, svg, uniform_list, AnyElement, AnyView, App, Bounds,
    ClickEvent, Context, Entity, EventEmitter, Hsla, SharedString, SharedUri, StyleRefinement,
    TitlebarOptions, UniformListScrollHandle, Window, WindowBounds, WindowOptions,
};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::slider::{Slider, SliderEvent, SliderState};
use gpui_component::{ActiveTheme as _, Root};
use innertube::SongItem;
use limusic_core::rt;
use limusic_core::state::{AppState, RepeatMode};
use serde_json::Value;
use tokio::sync::mpsc::UnboundedReceiver;

use crate::front::Msg;
use crate::i18n::{t, tf};
use crate::model::{Playback, Queue};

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
fn engine(state: &Arc<AppState>, f: impl FnOnce(Arc<AppState>) -> BoxFuture + Send + 'static) {
    let st = state.clone();
    rt::spawn(async move { f(st).await });
}

type BoxFuture = std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>;

fn icon(name: &str) -> gpui::Svg {
    svg().path(SharedString::from(format!("icons/{name}.svg"))).flex_none()
}

/// Google's art at `px`, as the web UI's `thumb()` asks for it: `=w<n>-h<n>` or `=s<n>`.
fn thumb(url: &str, px: u32) -> String {
    let digits = |s: &str| s.bytes().take_while(u8::is_ascii_digit).count();
    if let Some(at) = url.find("=w") {
        let rest = &url[at + 2..];
        let w = digits(rest);
        if w > 0 && rest[w..].starts_with("-h") {
            let h = digits(&rest[w + 2..]);
            if h > 0 {
                return format!("{}=w{px}-h{px}{}", &url[..at], &rest[w + 2 + h..]);
            }
        }
    }
    if let Some(at) = url.find("=s") {
        let rest = &url[at + 2..];
        let n = digits(rest);
        if n > 0 {
            return format!("{}=s{px}{}", &url[..at], &rest[n..]);
        }
    }
    url.to_owned()
}

/// m:ss, or h:mm:ss from an hour.
fn clock(secs: f64) -> String {
    let s = secs.max(0.) as u64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

/// The cover of a song, or a note where it has none.
fn cover(song: &SongItem, side: f32, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let frame = div()
        .size(px(side))
        .flex_none()
        .rounded_md()
        .overflow_hidden()
        .bg(theme.muted)
        .flex()
        .items_center()
        .justify_center();
    match song.thumbnail.as_deref().filter(|u| u.starts_with("http")) {
        Some(url) => {
            frame.child(img(SharedUri::from(thumb(url, 120))).size_full()).into_any_element()
        }
        None => frame
            .child(icon("MusicNote01Icon").size(px(side * 0.4)).text_color(theme.muted_foreground))
            .into_any_element(),
    }
}

/// An icon button: round hover wash, a tooltip with what it does.
fn icon_button(
    id: impl Into<gpui::ElementId>,
    name: &str,
    label: String,
    color: Hsla,
    cx: &App,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let hover = cx.theme().muted;
    div()
        .id(id)
        .size(px(32.))
        .flex_none()
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .tooltip(move |window, cx| {
            gpui_component::tooltip::Tooltip::new(label.clone()).build(window, cx)
        })
        .on_click(on_click)
        .child(icon(name).size(px(20.)).text_color(color))
}

#[derive(Clone, Copy, PartialEq)]
enum Page {
    Search,
}

struct ToggleQueue;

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

// --- search ---------------------------------------------------------------------------------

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
    fn new(state: Arc<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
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
            .child(cover(song, 40., cx))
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

// --- queue ----------------------------------------------------------------------------------

pub struct QueuePanel {
    state: Arc<AppState>,
    queue: Entity<Queue>,
    scroll: UniformListScrollHandle,
}

impl QueuePanel {
    fn new(state: Arc<AppState>, queue: Entity<Queue>, cx: &mut Context<Self>) -> Self {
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
            .child(cover(song, 40., cx))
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

// --- player bar -----------------------------------------------------------------------------

pub struct PlayerBar {
    state: Arc<AppState>,
    playback: Entity<Playback>,
    queue: Entity<Queue>,
    seek: Entity<SliderState>,
    volume: Entity<SliderState>,
    /// The seek thumb is held: position ticks leave it alone until it is let go.
    seeking: bool,
}

impl EventEmitter<ToggleQueue> for PlayerBar {}

impl PlayerBar {
    fn new(
        state: Arc<AppState>,
        playback: Entity<Playback>,
        queue: Entity<Queue>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let pb = playback.read(cx);
        let frac = if pb.duration > 0. { (pb.position / pb.duration) as f32 } else { 0. };
        let vol = pb.volume as f32;
        let seek = cx.new(|_| SliderState::new().min(0.).max(1.).step(0.001).default_value(frac));
        let volume = cx.new(|_| SliderState::new().min(0.).max(100.).step(1.).default_value(vol));

        cx.observe_in(&playback, window, |this, pb, window, cx| {
            let pb = pb.read(cx);
            let (frac, vol) = (
                if pb.duration > 0. {
                    (pb.position / pb.duration).clamp(0., 1.) as f32
                } else {
                    0.
                },
                pb.volume as f32,
            );
            if !this.seeking {
                this.seek.update(cx, |s, cx| s.set_value(frac, window, cx));
            }
            this.volume.update(cx, |s, cx| {
                if s.value().start() != vol {
                    s.set_value(vol, window, cx)
                }
            });
            cx.notify();
        })
        .detach();
        cx.observe(&queue, |_, _, cx| cx.notify()).detach();
        cx.subscribe(&seek, |this, _, ev: &SliderEvent, cx| match ev {
            SliderEvent::Change(_) => this.seeking = true,
            SliderEvent::Release(v) => {
                this.seeking = false;
                let to = v.start() as f64 * this.playback.read(cx).duration;
                engine(&this.state, move |st| {
                    Box::pin(async move {
                        let _ = st.user_seek(to).await;
                    })
                });
            }
        })
        .detach();
        cx.subscribe(&volume, |this, _, ev: &SliderEvent, _| match ev {
            // Heard while dragging, saved and announced on release (`change_volume`).
            SliderEvent::Change(v) => {
                let _ = this.state.player.set_volume(v.start() as i64);
            }
            SliderEvent::Release(v) => {
                let v = v.start() as i64;
                let st = this.state.clone();
                rt::spawn_blocking(move || st.change_volume(|_| v));
            }
        })
        .detach();
        PlayerBar { state, playback, queue, seek, volume, seeking: false }
    }
}

impl Render for PlayerBar {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (fg, muted, primary, border, bg) = (
            theme.foreground,
            theme.muted_foreground,
            theme.primary,
            theme.border,
            theme.background,
        );
        let pb = self.playback.read(cx);
        let q = self.queue.read(cx);
        let (playing, position, duration, volume) =
            (pb.playing, pb.position, pb.duration, pb.volume);
        let now = pb.now.clone();
        let error = pb.error.clone();
        let (shuffle, repeat) = (q.shuffle, q.repeat.clone());
        let st = self.state.clone();
        let call = move |f: fn(Arc<AppState>) -> BoxFuture| {
            let st = st.clone();
            move |_: &ClickEvent, _: &mut Window, _: &mut App| engine(&st, f)
        };

        let track = div()
            .w(relative(0.3))
            .min_w_0()
            .flex()
            .items_center()
            .gap_3()
            .children(now.as_ref().map(|s| cover(s, 56., cx)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div().text_sm().truncate().child(
                            now.as_ref()
                                .map(|s| s.title.clone())
                                .unwrap_or_else(|| t("player.not_playing")),
                        ),
                    )
                    .child(match &error {
                        Some(e) => {
                            div().text_xs().text_color(theme.danger).truncate().child(e.clone())
                        }
                        None => div()
                            .text_xs()
                            .text_color(muted)
                            .truncate()
                            .child(now.as_ref().map(|s| s.artists.clone()).unwrap_or_default()),
                    }),
            );

        let (repeat_icon, repeat_label, next_mode) = match repeat.as_str() {
            "all" => ("RepeatIcon", t("player.repeat_all"), RepeatMode::One),
            "one" => ("RepeatOne01Icon", t("player.repeat_one"), RepeatMode::Off),
            _ => ("RepeatIcon", t("player.repeat_off"), RepeatMode::All),
        };
        let st = self.state.clone();
        let transport = div()
            .flex()
            .items_center()
            .gap_2()
            .child(icon_button(
                "shuffle",
                "ShuffleIcon",
                t("player.shuffle"),
                if shuffle { primary } else { muted },
                cx,
                call(|st| Box::pin(async move { st.toggle_shuffle().await })),
            ))
            .child(icon_button(
                "prev",
                "PreviousIcon",
                t("player.previous"),
                fg,
                cx,
                call(|st| Box::pin(async move { st.prev_in_queue().await })),
            ))
            .child(
                div()
                    .id("toggle")
                    .size(px(40.))
                    .rounded_full()
                    .bg(fg)
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .tooltip({
                        let label = t(if playing { "player.pause" } else { "player.play" });
                        move |window, cx| {
                            gpui_component::tooltip::Tooltip::new(label.clone()).build(window, cx)
                        }
                    })
                    .on_click(call(|st| Box::pin(async move { st.resume_or_toggle().await })))
                    .child(
                        icon(if playing { "PauseIcon" } else { "PlayIcon" })
                            .size(px(20.))
                            .text_color(bg),
                    ),
            )
            .child(icon_button(
                "next",
                "NextIcon",
                t("player.next"),
                fg,
                cx,
                call(|st| Box::pin(async move { st.next_in_queue().await })),
            ))
            .child(icon_button(
                "repeat",
                repeat_icon,
                repeat_label,
                if repeat == "off" || repeat.is_empty() { muted } else { primary },
                cx,
                move |_, _, _| {
                    engine(&st, move |st| Box::pin(async move { st.set_repeat(next_mode).await }))
                },
            ));

        let seek_row = div()
            .w_full()
            .max_w(px(560.))
            .flex()
            .items_center()
            .gap_2()
            .text_xs()
            .text_color(muted)
            .child(div().w(px(44.)).text_right().child(clock(position)))
            .child(div().flex_1().child(Slider::new(&self.seek).disabled(duration <= 0.)))
            .child(div().w(px(44.)).child(clock(duration)));

        let st = self.state.clone();
        let right = div()
            .w(relative(0.3))
            .flex()
            .items_center()
            .justify_end()
            .gap_2()
            .child(icon_button(
                "mute",
                if volume == 0 { "VolumeMute02Icon" } else { "VolumeHighIcon" },
                t(if volume == 0 { "player.unmute" } else { "player.mute" }),
                muted,
                cx,
                move |_, _, _| {
                    let st = st.clone();
                    rt::spawn_blocking(move || {
                        st.change_volume(|v| {
                            if v > 0 {
                                0
                            } else {
                                limusic_core::state::LAST_NONZERO_VOLUME
                                    .load(std::sync::atomic::Ordering::Relaxed)
                                    .max(1)
                            }
                        })
                    });
                },
            ))
            .child(div().w(px(96.)).child(Slider::new(&self.volume)))
            .child(icon_button(
                "queue",
                "Queue01Icon",
                t("player.queue"),
                muted,
                cx,
                cx.listener(|_, _, _, cx| cx.emit(ToggleQueue)),
            ));

        div()
            .h(px(88.))
            .flex_none()
            .px_4()
            .flex()
            .items_center()
            .gap_4()
            .border_t_1()
            .border_color(border)
            .bg(bg)
            .child(track)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_1()
                    .child(transport)
                    .child(seek_row),
            )
            .child(right)
    }
}

#[cfg(test)]
mod tests {
    use super::{clock, thumb};

    #[test]
    fn thumb_resizes_google_art_only() {
        assert_eq!(
            thumb("https://lh3.x/a=w60-h60-l90-rj", 120),
            "https://lh3.x/a=w120-h120-l90-rj"
        );
        assert_eq!(thumb("https://yt3.x/a=s88-c-k", 120), "https://yt3.x/a=s120-c-k");
        assert_eq!(
            thumb("https://i.ytimg.com/vi/x/hq.jpg", 120),
            "https://i.ytimg.com/vi/x/hq.jpg"
        );
        assert_eq!(clock(125.9), "2:05");
        assert_eq!(clock(3725.), "1:02:05");
    }
}
