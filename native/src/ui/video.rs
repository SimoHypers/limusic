//! The music video (`video.svelte.ts`, the video parts of `NowPlaying.svelte`). mpv renders it off
//! screen on a thread of its own (`player::VideoFrames`, crates/player/src/frames.rs), each frame
//! comes here as a picture, and [`Picture`], a small view the shell draws above the now-playing
//! view (D28, D30), paints it where the stage left a box for it. Never inside the stage: a new
//! frame notifies the view that draws it and every view above it (D23), and the stage redraws in
//! 4.5 ms, thirty times a second.
//!
//! The box is 16:9 (`aspect-video`) whenever the playing track is a video the user wants shown,
//! with the cover inside it until the first frame; the frames fade in over it, and a new song's
//! fade back out over its cover. A video that never comes (`video-failed`) gives the cover its
//! own layout back for that attempt, and the next one (a replay, or the engine's retry after a
//! fresh resolve) asks for the picture again. So there is never a black box (D39), where the web
//! shows one until mpv's first frame.

use std::cell::Cell;
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gpui::{
    canvas, div, prelude::*, px, App, Bounds, Context, Corners, DevicePixels, Div, DynamicTexture,
    Entity, MouseButton, Pixels, Window,
};
use gpui_component::ActiveTheme as _;
use innertube::SongItem;
use limusic_core::state::AppState;
use player::{GlDisplay, VideoFrame, VideoFrames};

use super::nav::Ui;
use super::widgets::*;
use super::{motion, room};
use crate::i18n::t;
use crate::model::{Playback, Queue};
use crate::theme;

/// Frames arriving for this long with none of them painted mean the window is not drawing (minimized,
/// hidden): mpv stops decoding until it paints again.
const UNSEEN: Duration = Duration::from_secs(1);

/// What the player view knows about the video, beside the playback model.
pub struct Videos {
    /// Settings ▸ Video ▸ Music videos, as last set.
    pub music_videos: bool,
    /// The Song/Video switch on a track with no other version: session-sticky, as the web's
    /// (someone who picks Song wants the artwork on the next video too).
    pub want: bool,
    /// The side just picked, held while the other version is fetched (a second or two).
    pub switching: Option<bool>,
    /// The videos the engine gave up on, per id, for the attempt that is standing. A `video-ready`
    /// for one takes its entry away, which is the next attempt (a replay, or the engine's retry
    /// after a fresh resolve), the way the web's own error handler forgets the URL it just failed.
    /// Keyed rather than one slot because the failure is recorded whatever the stage believes is
    /// playing: core resolves the picture before it announces the track.
    failed: HashSet<String>,
    /// Theater's cinema: the picture fills the screen, the strip and the dock over it.
    pub cinema: bool,
    pub frames: VideoFrames,
}

impl Videos {
    /// The stage lays out the video's box for `now`.
    pub fn on_stage(&self, now: Option<&SongItem>) -> bool {
        stage_picture(self.music_videos, self.want, now, &self.failed)
    }

    /// Which side of Song/Video is lit: the user's choice, not what is on screen yet.
    pub fn side(&self, now: Option<&SongItem>) -> bool {
        self.switching.unwrap_or_else(|| now.is_some_and(|s| s.is_video) && self.want)
    }
}

/// Whether the stage lays out the picture's box for `now`: music videos on, the user asking for
/// the picture, and this attempt's video not one the engine gave up on. A refused picture keeps
/// the cover's own layout and hands the offscreen render path no box, which is what asking it for
/// a picture on every paint would cost; only a fresh attempt asks again.
fn stage_picture(
    music_videos: bool,
    want: bool,
    now: Option<&SongItem>,
    failed: &HashSet<String>,
) -> bool {
    music_videos && want && now.is_some_and(|s| s.is_video && !failed.contains(&s.video_id))
}

/// The engine's picture events: `video-failed` refuses that video until the next attempt,
/// `video-ready` (a replay, or the retry after a fresh resolve) starts that next attempt and
/// hands the picture back. `true` when an entry went in or came out, so the window redraws.
///
/// Every failure is recorded, whatever the stage believes is playing. Core resolves the picture
/// before it announces the track (`attach_video` ahead of `emit_now_playing`), and a resolve with
/// every stream client off fails with no round trip, so the failure can arrive first. An entry for
/// a video that is not on stage is inert: `stage_picture` matches the id on stage, so a resolve
/// that outlived its track cannot lift the refusal of the one playing.
fn picture_event(failed: &mut HashSet<String>, name: &str, id: &str) -> bool {
    match name {
        "video-failed" => failed.insert(id.to_owned()),
        "video-ready" => failed.remove(id),
        _ => false,
    }
}

/// The playing track's other version, off its queue row (a radio learns it after the track
/// started, so the now-playing event cannot carry it).
fn counterpart(now: Option<&SongItem>, q: &Queue) -> Option<String> {
    let row = q.items.get(q.current)?;
    (now?.video_id == row.video_id).then(|| row.counterpart.clone()).flatten()
}

/// Whether the player view offers Song/Video: a video to show or hide, or a version to switch to.
pub fn can_switch(now: Option<&SongItem>, q: &Queue, v: &Videos) -> bool {
    v.music_videos && (now.is_some_and(|s| s.is_video) || counterpart(now, q).is_some())
}

/// Song/Video. With a twin to switch to (#442) it changes what plays, as YouTube Music's does;
/// without one it shows or hides the video this track already is.
pub fn pick(on: bool, videos: &Entity<Videos>, queue: &Entity<Queue>, cx: &mut App) {
    let now = cx.global::<Ui>().playback.read(cx).now.clone();
    let v = videos.read(cx);
    // One version change at a time: a second click while the first loads would be undone by it.
    if v.switching.is_some() || on == v.side(now.as_ref()) {
        return;
    }
    let twin = counterpart(now.as_ref(), queue.read(cx)).is_some();
    if !twin || Some(on) == now.as_ref().map(|s| s.is_video) {
        videos.update(cx, |v, cx| {
            v.want = on;
            cx.notify();
        });
        return;
    }
    videos.update(cx, |v, cx| {
        v.want |= on;
        v.switching = Some(on);
        cx.notify();
    });
    let st = cx.global::<Ui>().state.clone();
    let job = limusic_core::rt::spawn(async move { st.switch_version().await });
    let videos = videos.downgrade();
    cx.spawn(async move |cx| {
        let _ = job.await;
        let _ = videos.update(cx, |v, cx| {
            v.switching = None;
            cx.notify();
        });
    })
    .detach();
}

/// Fullscreen video on or off: theater's cinema. From the player view it opens theater straight
/// into it, as the web's does; off, theater stays in its normal layout.
pub fn set_cinema(on: bool, videos: &Entity<Videos>, window: &mut Window, cx: &mut App) {
    videos.update(cx, |v, cx| {
        v.cinema = on;
        cx.notify();
    });
    if on {
        super::theater::set_open(true, window, cx);
    }
}

/// The video model, the picture view and the glow's frames, made once for the window (a rebuild
/// of its views keeps them: mpv's frame thread hooks the crossfade deck only once).
pub struct Handle {
    pub videos: Entity<Videos>,
    pub picture: Entity<Picture>,
    pub glow: room::VideoGlow,
}

impl gpui::Global for Handle {}

pub fn videos(cx: &App) -> Entity<Videos> {
    cx.global::<Handle>().videos.clone()
}

/// The video model and the picture view, the frames flowing from mpv's thread into it.
pub fn init(
    state: &Arc<AppState>,
    playback: &Entity<Playback>,
    queue: &Entity<Queue>,
    window: &mut Window,
    cx: &mut App,
) {
    let newest: Arc<Mutex<Option<VideoFrame>>> = Arc::default();
    let glow: room::VideoGlow = Arc::default();
    let wake = Arc::new(tokio::sync::Notify::new());
    let (slot, w) = (newest.clone(), wake.clone());
    let (glow_slot, gw) = (glow.clone(), wake.clone());
    // The window's own display connection, for VA-API (unverified here: this box decodes with
    // NVDEC). GPUI on X11 talks XCB, which mpv cannot use, so only Wayland's goes over.
    let display = {
        use raw_window_handle::{HasDisplayHandle as _, RawDisplayHandle};
        match window.display_handle().map(|h| h.as_raw()) {
            Ok(RawDisplayHandle::Wayland(h)) => Some(GlDisplay::Wayland(h.display.as_ptr())),
            Ok(RawDisplayHandle::Xlib(h)) => {
                h.display.map(|d| GlDisplay::X11(d.as_ptr().cast_const()))
            }
            _ => None,
        }
    };
    let frames = state.player.video_frames(
        display,
        move |f| {
            // The newest only: one the window had no time to take is never uploaded.
            *slot.lock().unwrap() = Some(f);
            w.notify_one();
        },
        move |f| {
            *glow_slot.lock().unwrap() = Some(f);
            gw.notify_one();
        },
    );
    let music_videos = state.db.get_setting("music_videos").as_deref() == Some("true");
    let videos = cx.new(|_| Videos {
        music_videos,
        want: true,
        switching: None,
        failed: HashSet::new(),
        cinema: false,
        frames: frames.clone(),
    });
    let picture = cx.new(|cx| Picture::new(frames, playback, queue.clone(), cx));
    let (p, g) = (picture.downgrade(), glow.clone());
    cx.spawn(async move |cx| loop {
        wake.notified().await;
        let frame = newest.lock().unwrap().take();
        let glowed = g.lock().unwrap().is_some();
        let alive = cx.update(|cx| {
            let Some(p) = p.upgrade() else { return false };
            let room = p.read(cx).room.upgrade();
            if let Some(frame) = frame {
                p.update(cx, |p, cx| p.arrived(frame, cx));
                if let Some(room) = &room {
                    room.update(cx, |r, cx| r.show_landed(cx));
                }
            }
            if let Some(room) = room.filter(|_| glowed) {
                room.update(cx, |r, cx| r.video_frame(cx));
            }
            true
        });
        if !alive {
            return;
        }
    })
    .detach();
    cx.set_global(Handle { videos, picture, glow });
}

/// The engine's video events.
pub fn on_event(videos: &Entity<Videos>, name: &str, id: Option<&str>, cx: &mut App) {
    let Some(id) = id else { return };
    videos.update(cx, |v, cx| {
        if picture_event(&mut v.failed, name, id) {
            cx.notify();
        }
    });
}

/// A frame came: whether frames have come for [`UNSEEN`] with none painted. Counted from the first of
/// them, not from the last paint: a paused picture is not painted either.
fn overdue(unseen: &Cell<Option<Instant>>) -> bool {
    let since = unseen.get().unwrap_or_else(Instant::now);
    unseen.set(Some(since));
    since.elapsed() > UNSEEN
}

/// The GPU texture a song's frames go into, one after the other, and their size.
type Texture = (DynamicTexture, (u32, u32));

/// `frame` into `texture`, or into a new one when there is none, when the size changed or when the
/// old one went with a lost GPU device.
fn upload(frame: &VideoFrame, texture: &mut Option<Texture>, window: &mut Window) {
    let at = (frame.width, frame.height);
    let size = gpui::size(DevicePixels(at.0 as i32), DevicePixels(at.1 as i32));
    let row = frame.width * 4;
    if let Some((t, _)) = texture.filter(|(_, was)| *was == at) {
        let all = Bounds { origin: Default::default(), size };
        if window.update_dynamic_texture(t, all, &frame.bgra, row).is_ok() {
            return;
        }
    }
    if let Some((old, _)) = texture.take() {
        old.remove();
    }
    match window.create_dynamic_texture(size, &frame.bgra, row) {
        Ok(t) => *texture = Some((t, at)),
        Err(e) => tracing::warn!(error = %e, "video: no texture for the picture"),
    }
}

/// The picture, drawn by the shell above the now-playing view at the box the stage (or
/// fullscreen) left for it.
pub struct Picture {
    frames: VideoFrames,
    /// The newest frame, until it is drawn.
    waiting: Option<VideoFrame>,
    /// What shows, and when frames for the playing song started (the fade in).
    texture: Option<Texture>,
    came: Instant,
    /// The last song's last frame, fading out over the new song's cover, and since when.
    leaving: Option<(Texture, Instant)>,
    showing: Option<String>,
    /// Where the stage's box is, and where fullscreen puts the picture (window coordinates), as
    /// last laid out; `None` while there is no box.
    pub stage_at: At,
    pub full_at: At,
    /// When the first of the frames nothing has painted came.
    unseen: Rc<Cell<Option<Instant>>>,
    /// The room, which bakes its light from the frames while a video plays.
    pub room: gpui::WeakEntity<room::Room>,
    queue: Entity<Queue>,
    /// The wheel over the box is turning the volume (the stage's level plate, drawn here over
    /// the frame, which covers the stage), until this ends. Held here, not by the stage: a
    /// rebuild of the views replaces the stage and keeps this.
    level: Option<gpui::Task<()>>,
}

/// The picture survives a trip to the tray or mini player, the window's observers don't.
pub(super) fn watch_window(window: &mut Window, cx: &mut App) {
    cx.global::<Handle>().picture.clone().update(cx, |_, cx| {
        cx.observe_window_visibility(window, |this, visibility, window, cx| {
            if visibility.is_visible() {
                this.resume(window, cx);
            } else {
                this.frames.show(None);
            }
        })
        .detach();
        // Some Wayland compositors stop frame callbacks without reporting Hidden.
        // Losing focus alone must leave a visible video playing.
        cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() && this.unseen.get().is_some() {
                this.resume(window, cx);
            }
        })
        .detach();
    });
}

impl Picture {
    fn new(
        frames: VideoFrames,
        playback: &Entity<Playback>,
        queue: Entity<Queue>,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(playback, |this, pb, cx| {
            let id = pb.read(cx).now.as_ref().map(|s| s.video_id.clone());
            if id != this.showing {
                this.showing = id;
                this.leave();
                cx.notify();
            }
        })
        .detach();
        let showing = playback.read(cx).now.as_ref().map(|s| s.video_id.clone());
        Picture {
            frames,
            waiting: None,
            texture: None,
            came: Instant::now(),
            leaving: None,
            showing,
            stage_at: Rc::default(),
            full_at: Rc::default(),
            unseen: Rc::default(),
            room: gpui::WeakEntity::new_invalid(),
            queue,
            level: None,
        }
    }

    /// A notch of the wheel: the level shows until a second after the last.
    pub fn wheel(&mut self, cx: &mut Context<Self>) {
        self.level = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(super::now::LEVEL_HOLD).await;
            let _ = this.update(cx, |p, cx| {
                p.level = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// The song changed: what shows fades out, the next frames fade in.
    fn leave(&mut self) {
        self.waiting = None;
        if let Some(old) = self.texture.take() {
            if let Some(((older, _), _)) = self.leaving.replace((old, Instant::now())) {
                older.remove();
            }
        }
    }

    /// Wake decoding even if the window has no new frame to trigger a paint.
    fn resume(&self, window: &Window, cx: &mut Context<Self>) {
        if let Some(size) = picture_size(&self.stage_at, &self.full_at, window) {
            self.unseen.set(None);
            self.frames.show(Some(size));
            cx.notify();
        }
    }

    fn arrived(&mut self, frame: VideoFrame, cx: &mut Context<Self>) {
        if overdue(&self.unseen) {
            self.frames.show(None);
        }
        self.waiting = Some(frame);
        cx.notify();
    }

    /// Nobody can see the picture: mpv stops decoding it, its GPU memory goes, and it fades in again
    /// when it is back.
    pub fn hide(&mut self) {
        self.frames.show(None);
        self.waiting = None;
        for (t, _) in self.texture.take().into_iter().chain(self.leaving.take().map(|(t, _)| t)) {
            t.remove();
        }
    }
}

impl Render for Picture {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(frame) = self.waiting.take() {
            if self.texture.is_none() {
                self.came = Instant::now();
            }
            upload(&frame, &mut self.texture, window);
        }
        let ease = motion::enter(cx);
        let still = motion::still(cx);
        let part = |since: Instant| {
            let p = since.elapsed().as_secs_f32() / motion::SETTLE.as_secs_f32();
            if still || p >= 1. {
                1.
            } else {
                ease.sample(p)
            }
        };
        let shown = self.texture.map(|(t, _)| (t, part(self.came)));
        let leaving = self.leaving.map(|((t, _), at)| (t, 1. - part(at)));
        if let Some((old, _)) = leaving.filter(|(_, a)| *a <= 0.) {
            self.leaving = None;
            old.remove();
        }
        if shown.as_ref().is_some_and(|(_, a)| *a < 1.) || self.leaving.is_some() {
            window.request_animation_frame();
        }
        let (stage, full) = (self.stage_at.clone(), self.full_at.clone());
        let (frames, unseen) = (self.frames.clone(), self.unseen.clone());
        let layer = |picture: Option<(DynamicTexture, f32)>| {
            let (stage, full) = (stage.clone(), full.clone());
            picture.filter(|(_, a)| *a > 0.).map(move |(texture, a)| {
                div().absolute().size_0().opacity(a).child(
                    canvas(
                        |_, _, _| {},
                        move |_, _, window, _| {
                            if let Some((b, corners)) = place(&stage, &full) {
                                let _ = window.paint_dynamic_texture_rounded(b, corners, texture);
                            }
                        },
                    )
                    .absolute()
                    .size_0(),
                )
            })
        };
        // The last song's frame fading out under the new one's.
        let layers = [layer(leaving), layer(shown)];
        // What sits on the picture in the stage: the wheel's level, the classic corner's buttons.
        // At the box as last laid out (anchored to the window), so a frame late while it moves.
        let over = self.stage_at.get().filter(|_| self.full_at.get().is_none()).map(|b| {
            let ui = cx.global::<Ui>();
            let p = ui.panels.read(cx);
            let (classic, playback) = (p.classic && !p.theater, ui.playback.clone());
            let pb = playback.read(cx);
            let (now, volume) = (pb.now.clone(), pb.volume);
            let videos = videos(cx);
            let corner = classic.then(|| corner(now.as_ref(), true, &videos, &self.queue, cx));
            let shown = motion::follow(
                "np-video-level",
                self.level.is_some(),
                Duration::from_millis(120),
                gpui_base::Easing::Linear,
                false,
                window,
                cx,
            );
            gpui::anchored().position(b.origin).child(
                div()
                    .w(b.size.width)
                    .h(b.size.height)
                    .relative()
                    .when(shown > 0., |d| d.child(super::now::level_plate(volume, shown, cx)))
                    .children(corner.flatten()),
            )
        });
        div()
            // Under the layers: says where the box is, starting the decoding there, or stopping
            // it when there is none.
            .child(
                canvas(
                    |_, _, _| {},
                    move |_, _, window, _| {
                        unseen.set(None);
                        frames.show(picture_size(&stage, &full, window));
                    },
                )
                .absolute()
                .size_0(),
            )
            .children(layers.into_iter().flatten())
            .children(over)
    }
}

type At = Rc<Cell<Option<Bounds<Pixels>>>>;

fn picture_size(stage: &At, full: &At, window: &Window) -> Option<(u32, u32)> {
    if !window.is_visible() {
        return None;
    }
    let (bounds, _) = place(stage, full)?;
    let s = bounds.size.scale(window.scale_factor());
    Some((s.width.0.round() as u32, s.height.0.round() as u32))
}

/// Where the picture goes, read at paint so it follows its box on the very frame the box moves:
/// fullscreen's box, else the stage's, rounded.
fn place(stage: &At, full: &At) -> Option<(Bounds<Pixels>, Corners<Pixels>)> {
    let round = |b| (b, Corners::all(theme::radius_2xl()));
    full.get().map(|b| (b, Corners::default())).or_else(|| stage.get().map(round))
}

/// The new layout's Song/Video pill (`mode` in NowPlaying.svelte): the user's choice is lit, even
/// while the other version loads.
pub fn switch(videos: &Entity<Videos>, queue: &Entity<Queue>, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    let (fg, muted, bg) = (theme.foreground, theme.muted_foreground, theme.background);
    let now = cx.global::<Ui>().playback.read(cx).now.clone();
    let side = videos.read(cx).side(now.as_ref());
    let mode = |on: bool, key: &str| {
        let (videos, queue) = (videos.clone(), queue.clone());
        let lit = side == on;
        div()
            .id(if on { "np-mode-video" } else { "np-mode-song" })
            .cursor_pointer()
            .rounded(theme::radius_4xl())
            .px_4()
            .py_1()
            .text_sm()
            .font_weight(gpui::FontWeight::MEDIUM)
            .when(lit, |d| d.bg(bg).text_color(fg).shadow_sm())
            .when(!lit, |d| d.text_color(muted).hover(move |s| s.text_color(fg)))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                pick(on, &videos, &queue, cx)
            })
            .child(t(key))
    };
    div()
        .flex()
        .rounded(theme::radius_4xl())
        .bg(fg.opacity(0.07))
        .p_1()
        .child(mode(false, "player.song"))
        .child(mode(true, "player.video"))
}

/// The classic layout's buttons in the picture's corner, on plates since they sit over
/// whatever frame shows: Song/Video as one toggle, and fullscreen while a video is the picture.
pub fn corner(
    now: Option<&SongItem>,
    video: bool,
    videos: &Entity<Videos>,
    queue: &Entity<Queue>,
    cx: &App,
) -> Option<Div> {
    let v = videos.read(cx);
    let switch = can_switch(now, queue.read(cx), v);
    if !switch && !video {
        return None;
    }
    let (videos2, queue) = (videos.clone(), queue.clone());
    let side = v.side(now);
    let toggle = switch.then(|| {
        let (name, label) = if video {
            ("VideoOffIcon", t("a11y.show_artwork"))
        } else {
            ("Video01Icon", t("a11y.show_video"))
        };
        plate_button("np-video-toggle", name, 16., label, move |_, cx| {
            pick(!side, &videos2, &queue, cx)
        })
    });
    let videos = videos.clone();
    let full = video.then(|| {
        let label = format!("{} (F)", t("player.fullscreen_video"));
        plate_button("np-fullscreen", "FullScreenIcon", 16., label, move |window, cx| {
            set_cinema(true, &videos, window, cx)
        })
    });
    Some(div().absolute().top_3().right_3().flex().gap(px(6.)).children(toggle).children(full))
}

/// A button on a plate over the picture (the classic layout's corner, fullscreen's way out):
/// `rounded-md bg-black/40 p-1.5 text-white/70`, white on hover, whatever the frame shows.
pub fn plate_button(
    id: &'static str,
    name: &'static str,
    size: f32,
    label: String,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .group(id)
        .cursor_pointer()
        .rounded(theme::radius_md())
        .bg(gpui::black().opacity(0.4))
        .p(px(6.))
        .tooltip(move |window, cx| {
            gpui_component::tooltip::Tooltip::new(label.clone()).build(window, cx)
        })
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            on_click(window, cx)
        })
        .child(
            icon(name)
                .size(px(size))
                .text_color(gpui::white().opacity(0.7))
                .group_hover(id, |s| s.text_color(gpui::white())),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(id: &str) -> SongItem {
        SongItem { video_id: id.into(), is_video: true, ..Default::default() }
    }

    #[test]
    fn a_failed_picture_is_refused_for_that_attempt_and_tried_again_on_the_next() {
        let now = track("abc");
        let mut failed = HashSet::new();
        // Nothing has given up yet: the stage leaves the picture its box.
        assert!(stage_picture(true, true, Some(&now), &failed));
        assert!(picture_event(&mut failed, "video-failed", "abc"));
        // Refused for as long as this attempt stands, however often the stage asks: the box is
        // what would ask the offscreen render path for a picture that is not coming, every frame.
        assert!(!stage_picture(true, true, Some(&now), &failed));
        assert!(!stage_picture(true, true, Some(&now), &failed));
        // A replay, or the engine's retry after a fresh resolve, hands mpv a URL for the same
        // video: that is the next attempt, and it gets the picture back.
        assert!(picture_event(&mut failed, "video-ready", "abc"));
        assert!(stage_picture(true, true, Some(&now), &failed));
    }

    #[test]
    fn a_failure_that_beats_the_now_playing_still_refuses_the_picture() {
        let now = track("abc");
        let mut failed = HashSet::new();
        // Core resolves the picture before it announces the track (`attach_video` runs ahead of
        // `emit_now_playing` in `start_current`), and a resolve with every stream client off
        // fails with no round trip at all. So the failure can reach the UI before anything names
        // the track it belongs to, and it still has to land.
        picture_event(&mut failed, "video-failed", "abc");
        assert!(!stage_picture(true, true, Some(&now), &failed));
    }

    #[test]
    fn a_failure_for_another_track_leaves_the_one_on_stage_alone() {
        let now = track("abc");
        let mut failed = HashSet::new();
        assert!(picture_event(&mut failed, "video-failed", "abc"));
        assert!(!stage_picture(true, true, Some(&now), &failed));
        // A resolve that outlived its track fails after the skip: it must not lift the refusal of
        // the one that is playing.
        assert!(picture_event(&mut failed, "video-failed", "xyz"));
        assert!(!stage_picture(true, true, Some(&now), &failed));
        // Another video's ready never clears this one's failure; its own does.
        assert!(!picture_event(&mut failed, "video-ready", "def"));
        assert!(failed.contains("abc"));
        assert!(picture_event(&mut failed, "video-ready", "abc"));
        assert!(stage_picture(true, true, Some(&now), &failed));
    }

    #[test]
    fn only_frames_nobody_painted_count_as_unseen() {
        let unseen = Cell::new(None);
        // The first frame after a pause of any length, then one painted soon enough.
        assert!(!overdue(&unseen));
        assert!(!overdue(&unseen));
        // Frames for a while, none painted: the window is not drawing.
        unseen.set(Instant::now().checked_sub(UNSEEN * 2));
        assert!(overdue(&unseen));
        // Painted again.
        unseen.set(None);
        assert!(!overdue(&unseen));
    }
}
