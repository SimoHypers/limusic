//! The player bar.

use std::sync::Arc;

use gpui::{div, prelude::*, px, relative, App, ClickEvent, Context, Entity, EventEmitter, Window};
use gpui_component::slider::{SliderEvent, SliderState};
use gpui_component::ActiveTheme as _;
use limusic_core::rt;
use limusic_core::state::{AppState, RepeatMode};

use super::widgets::*;
use super::{engine, BoxFuture, ToggleQueue};
use crate::i18n::t;
use crate::model::{Playback, Queue};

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
    pub(super) fn new(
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
            .children(now.as_ref().map(|s| cover(s, 48., crate::theme::radius_lg(), 120, cx)))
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
                20.,
                t("player.shuffle"),
                if shuffle { primary } else { muted },
                cx,
                call(|st| Box::pin(async move { st.toggle_shuffle().await })),
            ))
            .child(icon_button(
                "prev",
                "PreviousIcon",
                20.,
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
                20.,
                t("player.next"),
                fg,
                cx,
                call(|st| Box::pin(async move { st.next_in_queue().await })),
            ))
            .child(icon_button(
                "repeat",
                repeat_icon,
                20.,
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
            .child(div().flex_1().child(range("seek", &self.seek, duration <= 0., cx)))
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
                20.,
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
            .child(div().w(px(96.)).child(range("volume", &self.volume, false, cx)))
            .child(icon_button(
                "queue",
                "Queue01Icon",
                20.,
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
