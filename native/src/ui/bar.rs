//! The player bar (`PlayerBar.svelte`, refined past it, D72): what is playing, the transport over
//! the seek row, volume, and the buttons for the lyrics, the queue and the now-playing view, all
//! on the playing cover, blurred across the whole bar. Clicking anywhere on it that is not a
//! control opens or closes that view.

use std::cell::RefCell;
use std::sync::Arc;

use gpui::{
    canvas, div, prelude::*, px, relative, size, Anchor, ClickEvent, Context, Entity, FontWeight,
    Hsla, MouseButton, Pixels, RenderImage, Rgba, ScrollEvent, Transformation, Window,
};
use gpui_base::Easing;
use gpui_component::button::ButtonVariants as _;
use gpui_component::menu::{ContextMenuExt as _, DropdownMenu as _};
use gpui_component::slider::{SliderEvent, SliderState};
use gpui_component::{ActiveTheme as _, Icon, Sizable as _};
use image::imageops::FilterType;
use innertube::SongItem;
use limusic_core::rt;
use limusic_core::state::{AppState, RepeatMode};

use super::nav::{self, Page};
use super::tracks::{self, Hi};
use super::widgets::*;
use super::{engine, motion, room, BoxFuture, Models, Panels};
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
}

/// Below the web's `lg`, the heart and save to playlist leave the bar for its ⋮ menu, and the
/// volume keeps only its speaker (the wheel and the level still work over it), so the title keeps
/// some room.
const WIDE: f32 = 1024.;
/// The cover's side. The bar is this with 12 px above and below (`BAR_H`).
const COVER: f32 = 64.;

thread_local! {
    /// The bar's backdrop per decoded cover and theme: the song playing and the one fading out.
    static WASHES: RefCell<Vec<(Arc<RenderImage>, u64, Arc<RenderImage>)>> = RefCell::default();
    /// Backdrops pushed out of `WASHES`, freed from the atlas at the bar's next draw.
    static SPENT: RefCell<Vec<Arc<RenderImage>>> = RefCell::default();
}

/// The bar's backdrop for `art` (D72), baked once per cover and theme and kept while it may still
/// be drawn.
fn wash_of(art: &Arc<RenderImage>, card: Rgba, dark: bool) -> Option<Arc<RenderImage>> {
    let look = motion::hash((dark, card.r.to_bits(), card.g.to_bits(), card.b.to_bits()));
    let hit = WASHES.with_borrow(|v| {
        v.iter().find(|(a, k, _)| Arc::ptr_eq(a, art) && *k == look).map(|e| e.2.clone())
    });
    if hit.is_some() {
        return hit;
    }
    let made = wash(art, card, dark)?;
    WASHES.with_borrow_mut(|v| {
        // Two at most: a crossfade draws the old backdrop under the new one.
        if v.len() >= 2 {
            let (_, _, old) = v.remove(0);
            SPENT.with_borrow_mut(|s| s.push(old));
        }
        v.push((art.clone(), look, made.clone()));
    });
    Some(made)
}

/// The whole cover, blurred until only its fields of colour are left and laid across the whole
/// bar (squeezed to its height: a crop of a square this wide would show one strip of it). Dark
/// themes dim it by brightness until the words over it read (never HSL lightness, D69); light ones
/// lift it toward white, a pastel the dark words read on. A little of the card stays over it, so a
/// loud cover does not shout.
fn wash(art: &RenderImage, card: Rgba, dark: bool) -> Option<Arc<RenderImage>> {
    const N: usize = 32;
    const W: u32 = 160;
    const H: u32 = 8;
    let small =
        image::imageops::resize(&room::rgba(art)?, N as u32, N as u32, FilterType::Triangle);
    let mut px = room::floats(&small);
    // A sixth of the cover's side: shapes go, its colours and where they sit stay.
    room::blur(&mut px, N, 5);
    let back = [card.r, card.g, card.b];
    Some(room::render(W, H, |i| {
        let u = ((i as u32 % W) as f32 + 0.5) / W as f32;
        let v = ((i as u32 / W) as f32 + 0.5) / H as f32;
        let c = room::sample(&px, N, u * N as f32 - 0.5, v * N as f32 - 0.5).map(|c| c / 255.);
        let mut out = back;
        room::over(&mut out, wash_tone(c, dark), 0.85);
        [out[0] * 255., out[1] * 255., out[2] * 255., 255.]
    }))
}

/// One colour of the backdrop (0 to 1): a little richer, then dimmed to a luma of at most 0.26 in a
/// dark theme, or lifted halfway toward white in a light one.
fn wash_tone(c: [f32; 3], dark: bool) -> [f32; 3] {
    let luma = |c: [f32; 3]| 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
    let y = luma(c);
    let rich = c.map(|v| (y + (v - y) * 1.3).clamp(0., 1.));
    if dark {
        let dim = 0.9f32.min(0.26 / luma(rich).max(0.01));
        rich.map(|v| v * dim)
    } else {
        rich.map(|v| v + (1. - v) * 0.5)
    }
}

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

/// The repeat button for the mode `repeat` names: its icon, the mode a click moves to (off, all,
/// one, off), and what it says on hover. The bar, theater and the queue draw the same one.
pub(super) fn repeat_step(repeat: &str) -> (&'static str, RepeatMode, String) {
    match repeat {
        "all" => ("RepeatIcon", RepeatMode::One, t("player.repeat_all")),
        "one" => ("RepeatOne01Icon", RepeatMode::Off, t("player.repeat_one")),
        _ => ("RepeatIcon", RepeatMode::All, t("player.repeat_off")),
    }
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

/// A control that stays on (shuffle, repeat, the effects, a panel): `rest` while off, the primary
/// colour and a dot under the icon while on, both fading in (D72). One way of saying "on" across
/// the bar, where the web mixes a lit colour, a filled button and nothing.
#[allow(clippy::too_many_arguments)]
fn lit(
    id: &'static str,
    name: &'static str,
    icon_px: f32,
    label: String,
    on: bool,
    rest: Hsla,
    window: &mut Window,
    cx: &mut gpui::App,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> gpui::Div {
    let t = motion::follow(
        motion::key(id, "on"),
        on,
        motion::fast(cx),
        motion::hover_curve(),
        false,
        window,
        cx,
    );
    let primary = cx.theme().primary;
    div()
        .relative()
        .flex_none()
        .child(icon_button(id, name, icon_px, label, motion::mix(rest, primary, t), cx, on_click))
        .when(t > 0., |d| {
            d.child(
                div()
                    .absolute()
                    .bottom(px(1.))
                    .left(px(14.))
                    .size(px(4.))
                    .rounded_full()
                    .bg(primary)
                    .opacity(t),
            )
        })
}

impl Render for PlayerBar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Backdrops the last crossfade let go of, out of the atlas.
        for old in SPENT.with_borrow_mut(std::mem::take) {
            let _ = window.drop_image(old);
        }
        // The next song's cover, fetched while this one plays, so the change shows it at once.
        let next = self.queue.read(cx).items.get(self.queue.read(cx).current + 1).cloned();
        if let Some(next) = next {
            motion::prefetch(&cover_src(&next, 120), window, cx);
        }
        let theme = cx.theme();
        let (fg, muted, border, danger) =
            (theme.foreground, theme.muted_foreground, theme.border, theme.danger);
        let (primary, on_primary, dark) =
            (theme.primary, theme.primary_foreground, theme.is_dark());
        let card = theme::extra(cx).card;
        let card_rgb = card.to_rgb();
        let pb = self.playback.read(cx);
        let q = self.queue.read(cx);
        let p = self.panels.read(cx);
        let (player_open, queue_lit, lyrics_lit) = (p.player, p.queue_lit(), p.lyrics_lit());
        // `appearance.emptyClickTogglesPlayer`: a click on the bar's empty space opens or closes
        // the player view.
        let empty_click = p.empty_click;
        let (playing, volume, speed) = (pb.playing, pb.volume, pb.speed.max(0.01));
        // Lit like shuffle while any effect is on.
        let effects_on = super::effects::effects_on(pb);
        // Shown at the chosen tempo; mpv still seeks in track seconds.
        let (position, duration) = (pb.position / speed, pb.duration / speed);
        let (live, can_seek) = (pb.live, pb.duration > 0. && !pb.live);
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
        // The queue's row when it is there: it carries the album and the artist links that a
        // playlist on this machine keeps, and the now-playing event does not.
        let song = now.as_ref().map(|s| {
            q.items
                .get(q.current)
                .filter(|r| r.video_id == s.video_id)
                .cloned()
                .unwrap_or_else(|| s.clone())
        });
        let wide = window.viewport_size().width >= px(WIDE);
        // Tracks over the cover's colours: the theme's `muted` would read as a dark stripe on them.
        let rest = fg.opacity(0.2);

        let easing = motion::hover_curve();
        // The cover, blurred across the whole bar, fading from one song's to the next with it.
        let backdrop = now.as_ref().map(|s| {
            motion::crossfade(
                "bar-backdrop",
                &s.video_id,
                &[cover_src(s, 120)],
                motion::CROSSFADE,
                &easing,
                window,
                cx,
                move |art, _, _| match art.and_then(|a| wash_of(&a, card_rgb, dark)) {
                    Some(w) => {
                        canvas(|_, _, _| {}, move |b, _, window, _| room::stretch(window, b, b, w))
                            .size_full()
                            .into_any_element()
                    }
                    None => div().into_any_element(),
                },
            )
            .absolute()
            .inset_0()
        });
        // The old cover stays until the new one has loaded, then fades over it.
        let r = theme::radius_lg();
        let art = match &now {
            Some(s) => motion::crossfade(
                "bar-cover",
                &s.video_id,
                &[cover_src(s, 160)],
                motion::CROSSFADE,
                &easing,
                window,
                cx,
                move |art, _, cx| match art {
                    Some(a) => motion::art(a).size(px(COVER)).rounded(r).into_any_element(),
                    None => placeholder(px(COVER), r, cx).into_any_element(),
                },
            )
            .into_any_element(),
            None => placeholder(px(COVER), r, cx).into_any_element(),
        };
        // A soft shadow lifts it off the backdrop, and a hairline holds its edge on a cover of the
        // same colour.
        let art = div()
            .relative()
            .flex_none()
            .size(px(COVER))
            .rounded(r)
            .shadow(vec![gpui::BoxShadow {
                color: gpui::black().opacity(0.3),
                offset: gpui::point(px(0.), px(2.)),
                blur_radius: px(10.),
                spread_radius: px(0.),
                inset: false,
            }])
            .child(art)
            .child(div().absolute().inset_0().rounded(r).border_1().border_color(fg.opacity(0.1)));
        // A like pops the heart: up to 140% and back over 300 ms, scaled on the GPU, so it grows by
        // fractions of a pixel where a resized icon would step (D25).
        let pops = cx.global::<super::rating::Ratings>().pops;
        let pop_p = motion::arrive("heart-pop", pops, motion::POP, &Easing::Linear, window, cx);
        let pop = if motion::still(cx) { 1. } else { motion::pop(pop_p) };
        // The track the lines belong to: a new one starts their scroll over, even when it reads
        // the same as the last (`Marquee.svelte` remounts on the text), and fades its words in.
        let track_key = motion::hash(now.as_ref().map(|s| s.video_id.as_str()));
        let words_in = motion::arrive(
            "bar-words",
            track_key,
            motion::normal(cx),
            &motion::enter(cx),
            window,
            cx,
        );
        let playing_t = motion::follow(
            "bar-playing",
            playing,
            motion::fast(cx),
            motion::hover_curve(),
            false,
            window,
            cx,
        );

        let album = song
            .as_ref()
            .filter(|s| !limusic_core::local::is_local_song(&s.video_id))
            .and_then(|s| s.album_id.clone());
        let menu_song = song.clone();
        // A title too wide for its box scrolls itself (`Marquee.svelte`); the same for the artist
        // line below, each with its own box.
        let title =
            now.as_ref().map(|s| s.title.clone()).unwrap_or_else(|| t("player.not_playing"));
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
                15.,
                FontWeight::SEMIBOLD,
                window,
                cx,
                move || div().min_w_0().truncate().child(fit_title).into_any_element(),
                move |_live| div().whitespace_nowrap().child(copy_title.clone()).into_any_element(),
            )
            .id("bar-title")
            .when_some(album, |d, id| {
                d.cursor_pointer()
                    .hover(|s| s.underline())
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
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
            .gap(px(14.))
            .child(art)
            .child(
                div()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .opacity(words_in)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .child(
                                div()
                                    .min_w_0()
                                    .text_size(px(15.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(fg)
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
                        Some(e) => {
                            div().text_size(px(13.)).text_color(danger).truncate().child(e.clone())
                        }
                        None => match &song {
                            Some(s) => self
                                .artist
                                .line(
                                    &artist_text(s),
                                    track_key,
                                    13.,
                                    FontWeight::NORMAL,
                                    window,
                                    cx,
                                    || artist_line("bar-artist", s, cx).into_any_element(),
                                    |live| {
                                        artist_copy("bar-artist", s, live, cx).into_any_element()
                                    },
                                )
                                .text_size(px(13.))
                                .text_color(muted),
                            None => div(),
                        },
                    }),
            )
            // The heart (`toggleLike`, not for a file on this machine), save to playlist and the
            // ⋮ menu, one cluster. Under the web's `lg` width the first two drop and the menu
            // carries them.
            .when_some(song, |d, song| {
                let local = limusic_core::local::is_local_song(&song.video_id);
                let liked = super::rating::rating_of(&song, cx) == innertube::Rating::Like;
                let (save, menu) = (song.clone(), song.clone());
                let heart = if liked { "FavouriteIconFill" } else { "FavouriteIcon" };
                let more = button("more")
                    .custom(ghost(muted, cx))
                    .icon(Icon::new(Hi("MoreVerticalIcon")))
                    .with_size(px(16. / 0.75))
                    .size(px(32.))
                    .rounded_full()
                    .tooltip(t("a11y.track_options"))
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .dropdown_menu_with_anchor(Anchor::BottomLeft, move |m, window, cx| {
                        tracks::track_menu(m, &menu, tracks::From::Bar, window, cx)
                    });
                d.child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .ml_1()
                        .when(wide, |d| {
                            d.when(!local, |d| {
                                d.child(
                                    icon_button(
                                        "like",
                                        heart,
                                        18.,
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
                            })
                            .child(icon_button(
                                "save",
                                "Add01Icon",
                                18.,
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
                .context_menu(move |m, window, cx| {
                    tracks::track_menu(m, &s, tracks::From::Bar, window, cx)
                })
                .into_any_element(),
            None => track.into_any_element(),
        };

        let st = self.state.clone();
        let call = move |f: fn(Arc<AppState>) -> BoxFuture| {
            let st = st.clone();
            move |_: &ClickEvent, _: &mut Window, _: &mut gpui::App| engine(&st, f)
        };
        let (repeat_icon, next_mode, repeat_label) = repeat_step(&repeat);
        let st = self.state.clone();
        let play = call(|st| Box::pin(async move { st.resume_or_toggle().await }));
        // Play and pause cross over each other rather than swap.
        let glyph = |name: &'static str, o: f32| {
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .opacity(o)
                .child(icon(name).size(px(20.)).text_color(on_primary))
        };
        let transport = div()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .child(lit(
                "shuffle",
                if dynamic { "DynamicShuffleIcon" } else { "ShuffleIcon" },
                18.,
                t(if dynamic { "player.dynamic_shuffle" } else { "player.shuffle" }),
                shuffle,
                muted,
                window,
                cx,
                call(|st| Box::pin(async move { st.toggle_shuffle().await })),
            ))
            .child(icon_button(
                "prev",
                "PreviousIcon",
                22.,
                t("player.previous"),
                fg,
                cx,
                call(|st| Box::pin(async move { st.prev_in_queue().await })),
            ))
            .child(
                button("toggle")
                    .primary()
                    .size(px(36.))
                    .rounded_full()
                    .tooltip(t(if playing { "player.pause" } else { "player.play" }))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(move |ev, window, cx| {
                        cx.stop_propagation();
                        play(ev, window, cx)
                    })
                    .child(
                        div()
                            .relative()
                            .size(px(20.))
                            .when(playing_t < 1., |d| d.child(glyph("PlayIcon", 1. - playing_t)))
                            .when(playing_t > 0., |d| d.child(glyph("PauseIcon", playing_t))),
                    ),
            )
            .child(icon_button(
                "next",
                "NextIcon",
                22.,
                t("player.next"),
                fg,
                cx,
                call(|st| Box::pin(async move { st.next_in_queue().await })),
            ))
            .child(lit(
                "repeat",
                repeat_icon,
                18.,
                repeat_label,
                !(repeat == "off" || repeat.is_empty()),
                muted,
                window,
                cx,
                move |_, _, _| {
                    engine(&st, move |st| Box::pin(async move { st.set_repeat(next_mode).await }))
                },
            ));

        // Fixed slots for the times, or the bar twitches as the position ticks; while the thumb is
        // held, the left one reads where it would land. A broadcast has no length to show and no
        // seek: the row is the LIVE pill, in the same 16 px (`PlayerBar.svelte`).
        let shown = if self.seeking {
            self.seek.read(cx).value().start() as f64 * duration
        } else {
            position
        };
        let seek_row = if live {
            div()
                .w_full()
                .max_w(px(600.))
                .h(px(16.))
                .flex()
                .items_center()
                .justify_center()
                .child(live_badge(cx, false))
        } else {
            div()
                .w_full()
                .max_w(px(600.))
                .flex()
                .items_center()
                .gap_2()
                .text_xs()
                .text_color(muted)
                .child(div().flex_none().min_w(px(40.)).text_right().child(clock(shown)))
                .child(range_in("seek", &self.seek, !can_seek, self.seeking, primary, rest, cx))
                .child(div().flex_none().min_w(px(40.)).child(clock(duration)))
        };

        let st = self.state.clone();
        let speaker = match volume {
            0 => "VolumeMute02Icon",
            1..50 => "VolumeLowIcon",
            _ => "VolumeHighIcon",
        };
        let volume_group = div()
            .id("volume")
            .group("vol")
            .relative()
            .flex()
            .flex_none()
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
                    .text_color(cx.theme().transparent)
                    .group_hover("vol", move |s| s.text_color(muted))
                    .child(format!("{volume}\u{a0}%")),
            )
            .child(icon_button(
                "mute",
                speaker,
                18.,
                t(if volume == 0 { "player.unmute" } else { "player.mute" }),
                fg,
                cx,
                move |_, _, _| toggle_mute(&st),
            ))
            .when(wide, |d| {
                d.child(div().w(px(112.)).flex().child(range_in(
                    "volume",
                    &self.volume,
                    false,
                    self.volume_held,
                    primary,
                    rest,
                    cx,
                )))
            });
        let buttons = div()
            .flex()
            .flex_none()
            .items_center()
            .gap_1()
            .child(lit(
                "effects",
                "PreferenceVerticalIcon",
                20.,
                t("dialogs.tempo_pitch.title"),
                effects_on,
                fg,
                window,
                cx,
                |_, window, cx| super::effects::open(window, cx),
            ))
            .child(lit(
                "lyrics",
                "Mic01Icon",
                20.,
                t("player.lyrics"),
                lyrics_lit,
                fg,
                window,
                cx,
                self.panels(Panels::toggle_lyrics),
            ))
            .child(lit(
                "queue",
                "Queue01Icon",
                20.,
                t("player.queue"),
                queue_lit,
                fg,
                window,
                cx,
                self.panels(Panels::toggle_queue),
            ))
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
            .gap_4()
            .child(volume_group)
            .child(buttons);

        let mut center = div()
            .min_w_0()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(6.))
            .child(transport)
            .child(seek_row);
        // `flex-[1.5]`: the transport takes half again what each side does.
        center.style().flex_grow = Some(1.5);
        center.style().flex_shrink = Some(1.);
        center.style().flex_basis = Some(px(0.).into());

        div()
            .id("player-bar")
            .size_full()
            .relative()
            .bg(card)
            .when(empty_click, |d| d.on_click(self.panels(|p| p.set_player(!p.player))))
            .children(backdrop)
            .child(
                div()
                    .size_full()
                    .relative()
                    .flex()
                    .items_center()
                    .gap_6()
                    .px_5()
                    .child(track)
                    .child(center)
                    .child(right),
            )
            // The card's top edge, drawn last: a border on the root would sit under the backdrop.
            .child(div().absolute().top_0().left_0().right_0().h(px(1.)).bg(border))
    }
}

#[cfg(test)]
mod tests {
    use gpui::px;

    #[test]
    fn the_backdrop_keeps_words_readable() {
        let luma = |c: [f32; 3]| 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
        // A bright yellow dims under light words, and whitens under dark ones.
        assert!(luma(super::wash_tone([1., 0.9, 0.1], true)) <= 0.261);
        assert!(super::wash_tone([1., 0.9, 0.1], false).iter().all(|v| *v >= 0.5));
        // A near-black cover stays near black, not lifted.
        assert!(luma(super::wash_tone([0.05, 0.05, 0.05], true)) < 0.06);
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
