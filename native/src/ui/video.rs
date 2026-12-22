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
//! own layout back. So there is never a black box (D39), where the web shows one until mpv's
//! first frame.

use std::cell::Cell;
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use gpui::{
    canvas, div, point, prelude::*, px, size, App, Bounds, Context, Corners, DevicePixels, Div,
    DynamicTexture, Entity, MouseButton, Pixels, RenderImage, Window,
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

/// Frames arriving while nothing has painted the picture for this long mean the window is not
/// drawing (minimized, hidden): mpv stops decoding until it paints again.
const UNSEEN: Duration = Duration::from_secs(3);

/// What the player view knows about the video, beside the playback model.
pub struct Videos {
    /// Settings ▸ Video ▸ Music videos, as last set.
    pub music_videos: bool,
    /// The Song/Video switch on a track with no other version: session-sticky, as the web's
    /// (someone who picks Song wants the artwork on the next video too).
    pub want: bool,
    /// The side just picked, held while the other version is fetched (a second or two).
    pub switching: Option<bool>,
    /// Videos the engine gave up on: their track is drawn as a song.
    failed: HashSet<String>,
    /// Theater's cinema: the picture fills the screen, the strip and the dock over it.
    pub cinema: bool,
    pub frames: VideoFrames,
}

impl Videos {
    /// The stage lays out the video's box for `now`.
    pub fn on_stage(&self, now: Option<&SongItem>) -> bool {
        self.music_videos
            && self.want
            && now.is_some_and(|s| s.is_video && !self.failed.contains(&s.video_id))
    }

    /// Which side of Song/Video is lit: the user's choice, not what is on screen yet.
    pub fn side(&self, now: Option<&SongItem>) -> bool {
        self.switching.unwrap_or_else(|| now.is_some_and(|s| s.is_video) && self.want)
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
    let recycle: Arc<OnceLock<VideoFrames>> = Arc::new(OnceLock::new());
    let (slot, w, rec) = (newest.clone(), wake.clone(), recycle.clone());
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
            let dropped = slot.lock().unwrap().replace(f);
            if let (Some(old), Some(vf)) = (dropped, rec.get()) {
                vf.recycle(old.bgra);
            }
            w.notify_one();
        },
        move |f| {
            *glow_slot.lock().unwrap() = Some(f);
            gw.notify_one();
        },
    );
    let _ = recycle.set(frames.clone());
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
    if name == "video-failed" {
        if let Some(id) = id {
            videos.update(cx, |v, cx| {
                v.failed.insert(id.to_owned());
                cx.notify();
            });
        }
    }
}

/// A frame as GPUI's picture (fallback when the platform has no dynamic texture backend).
fn picture(f: VideoFrame) -> Option<Arc<RenderImage>> {
    let img = image::RgbaImage::from_raw(f.width, f.height, f.bgra)?;
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(img)])))
}

#[derive(Clone)]
enum FrameTex {
    Dynamic(DynamicTexture, (u32, u32)),
    Atlas(Arc<RenderImage>),
}

/// The picture, drawn by the shell above the now-playing view at the box the stage (or
/// fullscreen) left for it.
pub struct Picture {
    frames: VideoFrames,
    /// The newest raw frame waiting to upload into the GPU texture on render.
    pending: Option<VideoFrame>,
    /// The active GPU texture, and when frames for the playing song started (the fade in).
    tex: Option<FrameTex>,
    came: Instant,
    /// The last song's last frame, fading out over the new song's cover, and since when.
    leaving: Option<(FrameTex, Instant)>,
    /// Atlas pictures (fallback path only) dropped on the next render.
    spent: Vec<Arc<RenderImage>>,
    /// False if the platform does not support dynamic textures.
    dynamic_ok: bool,
    showing: Option<String>,
    /// Where the stage's box is, and where fullscreen puts the picture (window coordinates), as
    /// last laid out; `None` while there is no box.
    pub stage_at: At,
    pub full_at: At,
    painted: Rc<Cell<Instant>>,
    /// The room, which bakes its light from the frames while a video plays.
    pub room: gpui::WeakEntity<room::Room>,
    queue: Entity<Queue>,
    /// The wheel over the box is turning the volume (the stage's level plate, drawn here over
    /// the frame, which covers the stage), until this ends. Held here, not by the stage: a
    /// rebuild of the views replaces the stage and keeps this.
    level: Option<gpui::Task<()>>,
}

impl Drop for Picture {
    fn drop(&mut self) {
        if let Some(f) = self.pending.take() {
            self.frames.recycle(f.bgra);
        }
        if let Some(FrameTex::Dynamic(t, _)) = self.tex.take() {
            t.remove();
        }
        if let Some((FrameTex::Dynamic(t, _), _)) = self.leaving.take() {
            t.remove();
        }
    }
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
            pending: None,
            tex: None,
            came: Instant::now(),
            leaving: None,
            spent: Vec::new(),
            dynamic_ok: true,
            showing,
            stage_at: Rc::default(),
            full_at: Rc::default(),
            painted: Rc::new(Cell::new(Instant::now())),
            room: gpui::WeakEntity::new_invalid(),
            queue,
            level: None,
        }
    }

    fn release_tex(&mut self, tex: FrameTex, window: Option<&mut Window>) {
        match tex {
            FrameTex::Dynamic(t, _) => t.remove(),
            FrameTex::Atlas(art) => {
                if let Some(w) = window {
                    let _ = w.drop_image(art);
                } else {
                    self.spent.push(art);
                }
            }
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
        if let Some(f) = self.pending.take() {
            self.frames.recycle(f.bgra);
        }
        if let Some(old) = self.tex.take() {
            if let Some((older, _)) = self.leaving.replace((old, Instant::now())) {
                self.release_tex(older, None);
            }
        }
    }

    fn arrived(&mut self, frame: VideoFrame, cx: &mut Context<Self>) {
        // Nothing has painted the picture for a while: the window is not drawing.
        if self.painted.get().elapsed() > UNSEEN {
            self.frames.show(None);
        }
        if let Some(old) = self.pending.replace(frame) {
            self.frames.recycle(old.bgra);
        }
        cx.notify();
    }

    fn upload_pending(&mut self, window: &mut Window) {
        let Some(frame) = self.pending.take() else { return };
        let first = self.tex.is_none();
        let (w, h) = (frame.width, frame.height);
        let stride = w * 4;
        if self.dynamic_ok {
            let dev_size = size(DevicePixels(w as i32), DevicePixels(h as i32));
            if let Some(FrameTex::Dynamic(tex, cur)) = self.tex {
                if cur == (w, h) {
                    let bounds =
                        Bounds { origin: point(DevicePixels(0), DevicePixels(0)), size: dev_size };
                    match window.update_dynamic_texture(tex, bounds, &frame.bgra, stride) {
                        Ok(()) => {
                            self.frames.recycle(frame.bgra);
                            return;
                        }
                        Err(e) => {
                            tracing::warn!(error = %e, "video: dynamic texture update failed");
                            if let Some(old) = self.tex.take() {
                                self.release_tex(old, Some(window));
                            }
                        }
                    }
                } else if let Some(old) = self.tex.take() {
                    self.release_tex(old, Some(window));
                }
            } else if let Some(old) = self.tex.take() {
                self.release_tex(old, Some(window));
            }
            match window.create_dynamic_texture(dev_size, &frame.bgra, stride) {
                Ok(tex) => {
                    self.tex = Some(FrameTex::Dynamic(tex, (w, h)));
                    if first {
                        self.came = Instant::now();
                    }
                    self.frames.recycle(frame.bgra);
                    return;
                }
                Err(e) => {
                    tracing::warn!(error = %e, "video: dynamic textures unavailable, using atlas");
                    self.dynamic_ok = false;
                }
            }
        }
        if let Some(art) = picture(frame) {
            if let Some(old) = self.tex.replace(FrameTex::Atlas(art)) {
                self.release_tex(old, Some(window));
            }
            if first {
                self.came = Instant::now();
            }
        }
    }

    /// Nobody can see the picture: mpv stops decoding and GPU textures are freed immediately.
    pub fn hide(&mut self) {
        self.frames.show(None);
        if let Some(f) = self.pending.take() {
            self.frames.recycle(f.bgra);
        }
        if let Some(old) = self.tex.take() {
            self.release_tex(old, None);
        }
        if let Some((old, _)) = self.leaving.take() {
            self.release_tex(old, None);
        }
    }
}

impl Render for Picture {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        for old in self.spent.drain(..) {
            let _ = window.drop_image(old);
        }
        self.upload_pending(window);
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
        let shown = self.tex.as_ref().map(|f| (f.clone(), part(self.came)));
        let leaving = self.leaving.as_ref().map(|(f, at)| (f.clone(), 1. - part(*at)));
        if leaving.as_ref().is_some_and(|(_, a)| *a <= 0.) {
            if let Some((old, _)) = self.leaving.take() {
                self.release_tex(old, Some(window));
            }
        }
        if shown.as_ref().is_some_and(|(_, a)| *a < 1.) || self.leaving.is_some() {
            window.request_animation_frame();
        }
        let (stage, full) = (self.stage_at.clone(), self.full_at.clone());
        let (frames, painted) = (self.frames.clone(), self.painted.clone());
        let layer = |art: Option<(FrameTex, f32)>| {
            let (stage, full) = (stage.clone(), full.clone());
            art.filter(|(_, a)| *a > 0.).map(move |(art, a)| {
                div().absolute().size_0().opacity(a).child(
                    canvas(
                        |_, _, _| {},
                        move |_, _, window, _| {
                            if let Some((b, corners)) = place(&stage, &full) {
                                match &art {
                                    FrameTex::Dynamic(tex, _) => {
                                        if let Err(e) =
                                            window.paint_dynamic_texture_rounded(b, corners, *tex)
                                        {
                                            tracing::warn!(error = %e, "video: paint failed");
                                        }
                                    }
                                    FrameTex::Atlas(img) => {
                                        room::stretch_round(window, b, b, img.clone(), corners);
                                    }
                                }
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
                        painted.set(Instant::now());
                        let sf = window.scale_factor();
                        frames.show(place(&stage, &full).map(|(b, _)| {
                            let s = b.size.scale(sf);
                            (s.width.0.round() as u32, s.height.0.round() as u32)
                        }));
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
