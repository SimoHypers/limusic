//! The player bar (`PlayerBar.svelte`): what is playing, the transport over the seek row, volume,
//! and the buttons for the lyrics, the queue and the now-playing view. Clicking anywhere on it
//! that is not a control opens or closes that view.

use std::sync::Arc;

use gpui::{
    div, prelude::*, px, relative, size, Anchor, AnyElement, App, ClickEvent, Context, Entity,
    FontWeight, MouseButton, Pixels, ScrollEvent, Transformation, WeakEntity, Window,
};
use gpui_base::Easing;
use gpui_component::button::ButtonVariants as _;
use gpui_component::menu::{ContextMenuExt as _, DropdownMenu as _};
use gpui_component::popover::Popover;
use gpui_component::slider::{SliderEvent, SliderState};
use gpui_component::{ActiveTheme as _, Icon, Sizable as _};
use innertube::SongItem;
use limusic_core::rt;
use limusic_core::state::{AppState, RepeatMode};

use super::nav::{self, Page};
use super::tracks::{self, Hi};
use super::widgets::*;
use super::{engine, motion, BoxFuture, Models, Panels};
use crate::i18n::t;
use crate::model::{Playback, Queue};
use crate::theme;

pub struct PlayerBar {
    state: Arc<AppState>,
    playback: Entity<Playback>,
    queue: Entity<Queue>,
    panels: Entity<Panels>,
    pub(super) seek: Entity<SliderState>,
    pub(super) volume: Entity<SliderState>,
    /// A thumb is held: position ticks leave it alone until it is let go, or they would pull it
    /// back to where the song or the saved volume was, four times a second.
    pub(super) seeking: bool,
    pub(super) volume_held: bool,
    /// Wheel travel over the volume not yet turned into a step.
    wheel: Pixels,
    /// The title and artist lines' scrolls, each keeping its own box width and place in a pass.
    title: Scroll,
    artist: Scroll,
    /// The speed menu open (`SpeedPicker.svelte`'s popover), kept the way the lyrics stepper keeps
    /// its own.
    speed_open: bool,
}

/// Below the web's `lg`, the heart and save to playlist leave the bar for its ⋮ menu, so the
/// title keeps some room.
const WIDE: f32 = 1024.;
/// The speed menu's steps, the ones a podcast app offers (`SpeedPicker.svelte`'s `SPEEDS`).
const SPEEDS: [f64; 7] = [0.5, 0.75, 1., 1.25, 1.5, 1.75, 2.];
/// Volume moved by one notch of the wheel over it (`wheelVolume`).
const WHEEL_STEP: i64 = 5;
/// GPUI's Linux clients report a wheel notch as three lines.
const NOTCH_LINES: f32 = 3.;

/// The wheel as the volume (`wheelVolume`), over the bar's volume and the now-playing cover: `acc`
/// adds up the smooth wheel's pixel steps until they make a notch.
pub(super) fn wheel_volume(
    acc: &mut Pixels,
    ev: &ScrollEvent,
    st: &Arc<AppState>,
    window: &Window,
) {
    let notch = window.line_height() * NOTCH_LINES;
    let notches = notches(acc, ev.delta.pixel_delta(window.line_height()).y, notch);
    if notches != 0 {
        let d = notches * WHEEL_STEP;
        let st = st.clone();
        rt::spawn_blocking(move || st.change_volume(|v| v + d));
    }
}

/// Mute, or back to the level before it (the bar's speaker and Ctrl+M).
pub(super) fn toggle_mute(st: &Arc<AppState>) {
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
}

/// A rate as the bar and its menu write it: "0.75x", "1x", "1.25x" (`SpeedPicker.svelte`'s
/// `label`, which drops a trailing zero).
fn rate(speed: f64) -> String {
    format!("{}x", (speed * 100.).round() / 100.)
}

/// Play at `speed` in the steps the menu offers, keeping the pitch and reverb the engine holds
/// (`setTempoPitch`). The engine refuses a tempo in a listening room; the app has none, so the
/// order only ever comes back with that one error and the rate stays as it was.
fn set_speed(st: &Arc<AppState>, speed: f64) {
    let st = st.clone();
    engine(&st, move |st| {
        Box::pin(async move {
            let (_, semitones, reverb) = st.player.playback_params();
            if let Err(e) = st.set_playback_params(speed, semitones, reverb).await {
                tracing::warn!(%e, "speed: kept as it was");
            }
        })
    });
}

/// The presets behind the bar's rate (`SpeedPicker.svelte`'s `Popover.Content`): its heading, then
/// every step, "Normal" for 1x as the web names it, the one playing ticked. A step sets the rate
/// and closes the menu.
fn speed_menu(speed: f64, st: &Arc<AppState>, bar: WeakEntity<PlayerBar>, cx: &App) -> AnyElement {
    let th = cx.theme();
    let (fg, muted, primary, accent) = (th.foreground, th.muted_foreground, th.primary, th.accent);
    let mut steps = Vec::with_capacity(SPEEDS.len());
    for step in SPEEDS {
        let now = (step - speed).abs() < 0.005;
        let text = if step == 1. { t("dialogs.tempo_pitch.normal") } else { rate(step) };
        let (st, bar) = (st.clone(), bar.clone());
        steps.push(
            div()
                .id(("speed-step", (step * 100.) as u32))
                .flex()
                .items_center()
                .gap_2()
                .px(px(10.))
                .py(px(6.))
                .rounded(theme::radius_lg())
                .text_sm()
                .text_color(if now { primary } else { fg })
                .when(now, |d| d.font_weight(FontWeight::SEMIBOLD))
                .cursor_pointer()
                .hover(move |d| d.bg(accent))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    set_speed(&st, step);
                    bar.update(cx, |this, cx| {
                        this.speed_open = false;
                        cx.notify();
                    })
                    .ok();
                })
                .child(text)
                // Whichever step plays is marked, and a tick left of nothing still keeps every row
                // the same height: the icon is the row's own, its colour following the step.
                .children(
                    now.then(|| icon("Tick02Icon").size(px(16.)).ml_auto().text_color(primary)),
                ),
        );
    }
    div()
        .flex()
        .flex_col()
        .child(
            div()
                .px(px(10.))
                .pt(px(4.))
                .pb(px(6.))
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(muted)
                .child(t("player.speed")),
        )
        .children(steps)
        .into_any_element()
}

/// The artist line as it is drawn: the runs' own text, or `song.artists` when nothing links. The
/// scroll measures this, so the copy it carries behind lines up with the first.
fn artist_text(song: &SongItem) -> String {
    let runs = &song.artist_runs;
    if runs.iter().any(|r| r.id.is_some()) {
        runs.iter().map(|r| r.text.as_str()).collect()
    } else {
        song.artists.clone()
    }
}

/// Whole notches in `acc` once `delta` is added, taken out of it. Rounded, not cut: the smooth
/// wheel hands a notch over as small steps whose sum can land a hair under it, and cutting left
/// almost a notch behind, so every turn back the other way was eaten by it. Rounded, a notch counts
/// halfway through its glide and leaves nothing behind.
fn notches(acc: &mut Pixels, delta: Pixels, notch: Pixels) -> i64 {
    *acc += delta;
    let n = (*acc / notch).round();
    *acc -= notch * n;
    n as i64
}

impl PlayerBar {
    pub(super) fn new(
        state: Arc<AppState>,
        models: &Models,
        panels: Entity<Panels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (playback, queue) = (models.playback.clone(), models.queue.clone());
        let pb = playback.read(cx);
        let frac = if pb.duration > 0. { (pb.position / pb.duration) as f32 } else { 0. };
        let vol = pb.volume as f32;
        let seek = cx.new(|_| SliderState::new().min(0.).max(1.).step(0.001).default_value(frac));
        let volume = cx.new(|_| SliderState::new().min(0.).max(100.).step(1.).default_value(vol));

        cx.observe_in(&playback, window, |this, pb, window, cx| {
            let pb = pb.read(cx);
            let frac = if pb.duration > 0. {
                (pb.position / pb.duration).clamp(0., 1.) as f32
            } else {
                0.
            };
            let vol = pb.volume as f32;
            if !this.seeking {
                this.seek.update(cx, |s, cx| s.set_value(frac, window, cx));
            }
            if !this.volume_held {
                this.volume.update(cx, |s, cx| {
                    if s.value().start() != vol {
                        s.set_value(vol, window, cx)
                    }
                });
            }
            cx.notify();
        })
        .detach();
        cx.observe(&queue, |_, _, cx| cx.notify()).detach();
        cx.observe(&panels, |_, _, cx| cx.notify()).detach();
        cx.subscribe(&seek, |this, _, ev: &SliderEvent, cx| match ev {
            SliderEvent::Change(_) => this.seeking = true,
            SliderEvent::Release(v) => {
                this.seeking = false;
                let to = v.start() as f64 * this.playback.read(cx).duration;
                // Where it was let go, until mpv's next tick confirms it.
                this.playback.update(cx, |p, _| {
                    p.position = to;
                    p.position_at = std::time::Instant::now();
                });
                engine(&this.state, move |st| {
                    Box::pin(async move {
                        let _ = st.user_seek(to).await;
                    })
                });
            }
        })
        .detach();
        cx.subscribe(&volume, |this, _, ev: &SliderEvent, cx| match ev {
            // Heard while dragging, saved and announced on release (`change_volume`).
            SliderEvent::Change(v) => {
                this.volume_held = true;
                let _ = this.state.player.set_volume(v.start() as i64);
            }
            SliderEvent::Release(v) => {
                this.volume_held = false;
                let v = v.start() as i64;
                // The level let go at, until the `volume` event confirms it.
                this.playback.update(cx, |p, _| p.volume = v);
                let st = this.state.clone();
                rt::spawn_blocking(move || st.change_volume(|_| v));
            }
        })
        .detach();
        PlayerBar {
            state,
            playback,
            queue,
            panels,
            seek,
            volume,
            seeking: false,
            volume_held: false,
            wheel: px(0.),
            title: Scroll::default(),
            artist: Scroll::default(),
            speed_open: false,
        }
    }

    /// A notch of the wheel over the volume moves it by five; the window's smooth wheel hands a
    /// notch over as pixel steps, so they are added up to a notch's worth first.
    fn on_wheel(&mut self, ev: &ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        wheel_volume(&mut self.wheel, ev, &self.state, window);
    }

    /// Change the panels from a button.
    fn panels(&self, f: fn(&mut Panels)) -> impl Fn(&ClickEvent, &mut Window, &mut gpui::App) {
        let panels = self.panels.clone();
        move |_, _, cx| {
            panels.update(cx, |p, cx| {
                f(p);
                cx.notify();
            })
        }
    }
}

impl Render for PlayerBar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The next song's cover, fetched while this one plays, so the change shows it at once.
        let next = self.queue.read(cx).items.get(self.queue.read(cx).current + 1).cloned();
        if let Some(next) = next {
            motion::prefetch(&cover_src(&next, 120), window, cx);
        }
        let art = self.playback.read(cx).now.clone().map(|s| {
            // The old cover stays until the new one has loaded, then fades over it.
            let easing = motion::hover_curve();
            motion::crossfade(
                "bar-cover",
                &s.video_id,
                &[cover_src(&s, 120)],
                motion::CROSSFADE,
                &easing,
                window,
                cx,
                |art, _, cx| match art {
                    Some(a) => {
                        motion::art(a).size(px(48.)).rounded(theme::radius_lg()).into_any_element()
                    }
                    None => placeholder(px(48.), theme::radius_lg(), cx).into_any_element(),
                },
            )
            .flex_none()
        });
        // A like pops the heart: up to 140% and back over 300 ms, scaled on the GPU, so it grows by
        // fractions of a pixel where a resized icon would step (D25).
        let pops = cx.global::<super::rating::Ratings>().pops;
        let p = motion::arrive("heart-pop", pops, motion::POP, &Easing::Linear, window, cx);
        let pop = if motion::still(cx) { 1. } else { motion::pop(p) };
        let theme = cx.theme();
        let (fg, muted, primary, border, danger) =
            (theme.foreground, theme.muted_foreground, theme.primary, theme.border, theme.danger);
        let card = theme::extra(cx).card;
        let pb = self.playback.read(cx);
        let q = self.queue.read(cx);
        let p = self.panels.read(cx);
        let (player_open, queue_lit, lyrics_lit) = (p.player, p.queue_lit(), p.lyrics_lit());
        // `appearance.emptyClickTogglesPlayer`: a click on the bar's empty space opens or closes
        // the player view.
        let empty_click = p.empty_click;
        let (playing, volume, speed) = (pb.playing, pb.volume, pb.speed.max(0.01));
        // Shown at the chosen tempo; mpv still seeks in track seconds.
        let (position, duration) = (pb.position / speed, pb.duration / speed);
        let can_seek = pb.duration > 0. && !pb.live;
        let now = pb.now.clone();
        let error = pb.error.clone();
        let (shuffle, repeat) = (q.shuffle, q.repeat.clone());
        let dynamic = shuffle && q.dynamic;
        // The ∞ by the title: autoplay added this track. Matched on the id, so a moment where the
        // queue and now-playing disagree (mid gapless advance) cannot mark the wrong song.
        let row = q
            .items
            .get(q.current)
            .filter(|r| Some(&r.video_id) == now.as_ref().map(|n| &n.video_id));
        let autoplayed = row.is_some_and(|r| r.autoplay);
        // Or dynamic shuffle's star: it lined this track up between the playlist's own.
        let suggested = !autoplayed && row.is_some_and(|r| r.suggested);
        let st = self.state.clone();
        let call = move |f: fn(Arc<AppState>) -> BoxFuture| {
            let st = st.clone();
            move |_: &ClickEvent, _: &mut Window, _: &mut gpui::App| engine(&st, f)
        };

        let wide = window.viewport_size().width >= px(WIDE);
        // The queue's row when it is there: it carries the album and the artist links that a
        // playlist on this machine keeps, and the now-playing event does not.
        let song = now.as_ref().map(|s| {
            q.items
                .get(q.current)
                .filter(|r| r.video_id == s.video_id)
                .cloned()
                .unwrap_or_else(|| s.clone())
        });
        let album = song
            .as_ref()
            .filter(|s| !limusic_core::local::is_local_song(&s.video_id))
            .and_then(|s| s.album_id.clone());
        let menu_song = song.clone();
        // A title too wide for its box scrolls itself (`Marquee.svelte`); the same for the artist
        // line below, each with its own box.
        let title =
            now.as_ref().map(|s| s.title.clone()).unwrap_or_else(|| t("player.not_playing"));
        // The track the lines belong to: a new one starts their scroll over, even when it reads
        // the same as the last (`Marquee.svelte` remounts on the text).
        let track_key = motion::hash(now.as_ref().map(|s| s.video_id.as_str()));
        let (fit_title, copy_title) = (title.clone(), title.clone());
        // The title links to the song's album: there is no song page. The link is the whole strip,
        // both copies of the scroll: mid-pass the half on screen is the trailing copy, so a link
        // around the text alone stops answering. The underline goes on the strip, which the text
        // inherits, so it follows the glyphs wherever the pass has them.
        let title_line = self
            .title
            .line(
                &title,
                track_key,
                14.,
                FontWeight::MEDIUM,
                window,
                cx,
                move || div().min_w_0().truncate().child(fit_title).into_any_element(),
                move |_live| div().whitespace_nowrap().child(copy_title.clone()).into_any_element(),
            )
            .id("bar-title")
            .when_some(album, |d, id| {
                d.cursor_pointer()
                    .hover(|s| s.underline())
                    .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        nav::go(Page::Album(id.clone()), cx)
                    })
            });
        let track = div()
            .id("bar-track")
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap_3()
            .child(match art {
                Some(art) => art.into_any_element(),
                None => placeholder(px(48.), theme::radius_lg(), cx).into_any_element(),
            })
            .child(
                div()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .child(
                                div()
                                    .min_w_0()
                                    .text_size(px(14.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(title_line),
                            )
                            .when(autoplayed, |d| {
                                d.child(icon("InfinityIcon").size(px(14.)).text_color(muted))
                            })
                            .when(suggested, |d| {
                                d.child(tracks::suggested_mark(&gpui::ElementId::from("bar"), cx))
                            }),
                    )
                    .child(match &error {
                        Some(e) => div().text_xs().text_color(danger).truncate().child(e.clone()),
                        None => match &song {
                            Some(s) => self
                                .artist
                                .line(
                                    &artist_text(s),
                                    track_key,
                                    12.,
                                    FontWeight::NORMAL,
                                    window,
                                    cx,
                                    || artist_line("bar-artist", s, cx).into_any_element(),
                                    |live| {
                                        artist_copy("bar-artist", s, live, cx).into_any_element()
                                    },
                                )
                                .text_xs()
                                .text_color(muted),
                            None => div(),
                        },
                    }),
            )
            // The heart and the dislike (`toggleLike`, not for a file on this machine), save to
            // playlist and the ⋮ menu, one cluster. Under the web's `lg` width the first three
            // drop and the menu carries them.
            .when_some(song, |d, song| {
                let local = limusic_core::local::is_local_song(&song.video_id);
                let rated = super::rating::rating_of(&song, cx);
                let liked = rated == innertube::Rating::Like;
                // A dislike fills plain in the foreground, since the accent reads as approval.
                let disliked = rated == innertube::Rating::Dislike;
                let thumb = if disliked { "ThumbsDownIconFill" } else { "ThumbsDownIcon" };
                let (save, menu, hate) = (song.clone(), song.clone(), song.clone());
                let heart = if liked { "FavouriteIconFill" } else { "FavouriteIcon" };
                let more = button("more")
                    .custom(ghost(muted, cx))
                    .icon(Icon::new(Hi("MoreVerticalIcon")))
                    .with_size(px(16. / 0.75))
                    .size(px(32.))
                    .rounded_full()
                    .tooltip(t("a11y.track_options"))
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .dropdown_menu_with_anchor(Anchor::BottomLeft, move |m, _, cx| {
                        tracks::track_menu(m, &menu, tracks::From::Bar { narrow: !wide }, cx)
                    });
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .when(wide, |d| {
                            d.when(!local, |d| {
                                d.child(
                                    icon_button(
                                        "like",
                                        heart,
                                        16.,
                                        t("common.like"),
                                        if liked { primary } else { muted },
                                        cx,
                                        move |_, _, cx| super::rating::toggle_like(&song, cx),
                                    )
                                    .icon(if pop == 1. {
                                        Icon::new(Hi(heart))
                                    } else {
                                        // Edges soft enough to move by fractions of a pixel (front.rs `soften`).
                                        Icon::default()
                                            .path(format!("soft/icons/{heart}.svg"))
                                            .transform(Transformation::scale(size(pop, pop)))
                                    }),
                                )
                                .child(icon_button(
                                    "dislike",
                                    thumb,
                                    16.,
                                    t(if disliked {
                                        "player.remove_dislike"
                                    } else {
                                        "common.dislike"
                                    }),
                                    if disliked { fg } else { muted },
                                    cx,
                                    move |_, _, cx| super::rating::toggle_dislike(&hate, cx),
                                ))
                            })
                            .child(icon_button(
                                "save",
                                "Add01Icon",
                                16.,
                                t("player.save_to_playlist"),
                                muted,
                                cx,
                                move |_, window, cx| super::picker::open(&save, window, cx),
                            ))
                        })
                        .child(more),
                )
            });

        // Right-clicking the cover or the title opens the ⋮ menu (the web's `data-ctx`).
        let track = match menu_song {
            Some(s) => track
                .context_menu(move |m, _, cx| {
                    tracks::track_menu(m, &s, tracks::From::Bar { narrow: !wide }, cx)
                })
                .into_any_element(),
            None => track.into_any_element(),
        };

        let (repeat_icon, next_mode) = match repeat.as_str() {
            "all" => ("RepeatIcon", RepeatMode::One),
            "one" => ("RepeatOne01Icon", RepeatMode::Off),
            _ => ("RepeatIcon", RepeatMode::All),
        };
        let repeat_label = match repeat.as_str() {
            "all" => t("player.repeat_all"),
            "one" => t("player.repeat_one"),
            _ => t("player.repeat_off"),
        };
        let st = self.state.clone();
        // The rate and the menu of presets behind it (`SpeedPicker.svelte`). The web trades shuffle
        // for it while an episode plays; the bar has no episode transport yet, so it stands at the
        // head of the transport for every track and the shuffle stays beside it.
        let (chip, chip_bar, chip_rate) =
            (self.state.clone(), cx.entity().downgrade(), self.playback.clone());
        let off = (pb.speed - 1.).abs() > 0.005;
        let speed_chip = Popover::new("speed-menu")
            .anchor(Anchor::BottomLeft)
            .offset(px(8.))
            .open(self.speed_open)
            .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                this.speed_open = *open;
                cx.notify();
            }))
            .trigger(
                button("speed")
                    .custom(ghost(if off { primary } else { muted }, cx))
                    .label(rate(pb.speed))
                    .h(px(32.))
                    .min_w(px(32.))
                    .px(px(2.))
                    .rounded_full()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .flex_none()
                    .tooltip(t("player.speed")),
            )
            .w(px(144.))
            .p(px(6.))
            .rounded(theme::radius_lg())
            .content(move |_, _, cx| {
                let speed = chip_rate.read(cx).speed;
                speed_menu(speed, &chip, chip_bar.clone(), cx)
            });
        // A switch that is on gets the accent behind it as well as in its ink: at 16 px the tint
        // alone reads as the same grey next to the white transport (owner, 2026-12-05).
        let lit = |on: bool, accent: gpui::Hsla, b: gpui_component::button::Button| {
            let b = b.into_any_element();
            match on {
                true => div().rounded_full().bg(accent.opacity(0.16)).child(b).into_any_element(),
                false => b,
            }
        };
        let transport = div()
            .flex()
            .items_center()
            .gap_1()
            .child(speed_chip)
            .child(lit(
                shuffle,
                primary,
                icon_button(
                    "shuffle",
                    if dynamic { "DynamicShuffleIcon" } else { "ShuffleIcon" },
                    16.,
                    t(if dynamic { "player.dynamic_shuffle" } else { "player.shuffle" }),
                    if shuffle { primary } else { muted },
                    cx,
                    call(|st| Box::pin(async move { st.toggle_shuffle().await })),
                ),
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
                icon_button(
                    "toggle",
                    if playing { "PauseIcon" } else { "PlayIcon" },
                    20.,
                    t(if playing { "player.pause" } else { "player.play" }),
                    fg,
                    cx,
                    call(|st| Box::pin(async move { st.resume_or_toggle().await })),
                )
                .primary()
                .size(px(36.)),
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
            .child(lit(
                !(repeat == "off" || repeat.is_empty()),
                primary,
                icon_button(
                    "repeat",
                    repeat_icon,
                    16.,
                    repeat_label,
                    if repeat == "off" || repeat.is_empty() { muted } else { primary },
                    cx,
                    move |_, _, _| {
                        engine(&st, move |st| {
                            Box::pin(async move { st.set_repeat(next_mode).await })
                        })
                    },
                ),
            ));

        // Fixed slots for the times, or the bar twitches as the position ticks. A broadcast has no
        // length to show and no seek: the row is the LIVE pill, in the same 16 px (`PlayerBar.svelte`).
        let seek_row = if pb.live {
            div()
                .w_full()
                .max_w(px(448.))
                .h(px(16.))
                .flex()
                .items_center()
                .justify_center()
                .child(live_badge(cx, false))
        } else {
            div()
                .w_full()
                .max_w(px(448.))
                .flex()
                .items_center()
                .gap_2()
                .text_xs()
                .text_color(muted)
                .child(div().min_w(px(40.)).text_right().child(clock(position)))
                .child(range("seek", &self.seek, !can_seek, self.seeking, cx))
                .child(div().min_w(px(40.)).child(clock(duration)))
        };

        let st = self.state.clone();
        let volume_group = div()
            .id("volume")
            .group("vol")
            .relative()
            .flex()
            .items_center()
            .gap_1()
            .on_scroll(cx.listener(Self::on_wheel))
            // The level while the slider is in use (#609), out of the flow left of the speaker.
            // shortcut: Latin digits, while the web formats them in the locale's; upgrade when a
            // number formatter lands in i18n.rs.
            .child(
                div()
                    // An id, or GPUI keeps no hover state for it and never redraws on the group's.
                    .id("volume-level")
                    .absolute()
                    .right(relative(1.))
                    .mr_1()
                    .h_full()
                    .flex()
                    .items_center()
                    .whitespace_nowrap()
                    .text_xs()
                    .text_color(theme.transparent)
                    .group_hover("vol", move |s| s.text_color(muted))
                    .child(format!("{volume}\u{a0}%")),
            )
            .child(icon_button(
                "mute",
                if volume == 0 { "VolumeMute02Icon" } else { "VolumeHighIcon" },
                16.,
                t(if volume == 0 { "player.unmute" } else { "player.mute" }),
                muted,
                cx,
                move |_, _, _| toggle_mute(&st),
            ))
            .child(div().w(px(96.)).flex().child(range(
                "volume",
                &self.volume,
                false,
                self.volume_held,
                cx,
            )));
        let buttons = div()
            .flex()
            .items_center()
            .gap_0p5()
            .child(
                icon_button(
                    "lyrics",
                    "Mic01Icon",
                    20.,
                    t("player.lyrics"),
                    fg,
                    cx,
                    self.panels(Panels::toggle_lyrics),
                )
                // Pressed (its panel or tab is open): the web UI's `secondary` variant.
                .when(lyrics_lit, |b| b.secondary()),
            )
            .child(
                icon_button(
                    "queue",
                    "Queue01Icon",
                    20.,
                    t("player.queue"),
                    fg,
                    cx,
                    self.panels(Panels::toggle_queue),
                )
                // Pressed (its panel or tab is open): the web UI's `secondary` variant.
                .when(queue_lit, |b| b.secondary()),
            )
            .child(icon_button(
                "player",
                if player_open { "ArrowDown01Icon" } else { "ArrowUp01Icon" },
                20.,
                t(if player_open { "player.minimize_player" } else { "player.open_player" }),
                fg,
                cx,
                self.panels(|p| p.set_player(!p.player)),
            ));
        let right = div()
            .flex_1()
            .flex()
            .items_center()
            .justify_end()
            .gap_2()
            .child(volume_group)
            .child(buttons);

        let mut center = div()
            .min_w_0()
            .flex()
            .flex_col()
            .items_center()
            .gap_1()
            .child(transport)
            .child(seek_row);
        // `flex-[1.5]`: the transport takes half again what each side does.
        center.style().flex_grow = Some(1.5);
        center.style().flex_shrink = Some(1.);
        center.style().flex_basis = Some(px(0.).into());

        div()
            .id("player-bar")
            .size_full()
            .flex()
            .items_center()
            .gap_4()
            .px_4()
            .border_t_1()
            .border_color(border)
            .bg(card)
            .when(empty_click, |d| d.on_click(self.panels(|p| p.set_player(!p.player))))
            .child(track)
            .child(center)
            .child(right)
    }
}

#[cfg(test)]
mod tests {
    use gpui::px;

    #[test]
    fn a_rate_reads_as_the_menu_writes_it() {
        // `SpeedPicker.svelte`'s `label`: two decimals at most, no trailing zero.
        for (speed, text) in [
            (0.5, "0.5x"),
            (0.75, "0.75x"),
            (1., "1x"),
            (1.25, "1.25x"),
            (1.5, "1.5x"),
            (1.75, "1.75x"),
            (2., "2x"),
            (1.15, "1.15x"),
        ] {
            assert_eq!(super::rate(speed), text);
        }
        // Every step says itself, and 1x is the one the menu names "Normal".
        assert_eq!(
            super::SPEEDS.map(super::rate),
            ["0.5x", "0.75x", "1x", "1.25x", "1.5x", "1.75x", "2x"]
        );
    }

    #[test]
    fn every_notch_counts_both_ways() {
        // One notch of 57 px as the smooth wheel hands it over: steps that sum a hair short.
        let (notch, mut acc) = (px(57.), px(0.));
        let mut turn = |sign: f32| {
            (0..13)
                .map(|_| super::notches(&mut acc, px(sign * 57. / 13. - sign * 1e-4), notch))
                .sum::<i64>()
        };
        for _ in 0..4 {
            assert_eq!(turn(1.), 1);
            assert_eq!(turn(-1.), -1);
        }
        assert_eq!(turn(1.) + turn(1.), 2);
    }
}
