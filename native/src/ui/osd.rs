//! The card a global hotkey shows while no Limusic window has focus (D104): what changed, said once,
//! where the eye already is. The Tauri app answered a press with nothing, except a desktop
//! notification for the playlist toggle; volume, skips and likes landed blind.
//!
//! A small window of its own at the bottom of the screen that never takes the keyboard: a layer
//! surface on Wayland (over every window, fullscreen ones too, with no focus), a popup that does
//! not activate elsewhere. Another press while it is up changes it in place and keeps it up; it
//! fades out a moment after the last one. It reads the live models, so the next song's cover
//! lands on it as soon as the engine has it.

use std::time::{Duration, Instant};

use gpui::{
    div, point, prelude::*, px, size, App, Bounds, Context, Entity, FontWeight, Global,
    SharedString, Window, WindowBackgroundAppearance, WindowBounds, WindowDecorations,
    WindowHandle, WindowKind, WindowOptions,
};
use gpui_component::ActiveTheme as _;
use innertube::Rating;

use super::hotkeys::{entity, Action, Fired};
use super::{bar, nav, rating, widgets};
use crate::i18n::t;
use crate::theme;

const W: f32 = 340.;
const H: f32 = 72.;
/// From the screen's bottom edge, clear of a panel or dock.
const MARGIN: f32 = 96.;
/// How long it stays after the last press, then how long it takes to go.
const HOLD: Duration = Duration::from_millis(1600);
const FADE_IN: Duration = Duration::from_millis(150);
const FADE_OUT: Duration = Duration::from_millis(220);

#[derive(Default)]
struct Osd {
    open: Option<(WindowHandle<Card>, Entity<Card>)>,
}
impl Global for Osd {}

pub(super) fn show(fired: Fired, cx: &mut App) {
    let open = cx.default_global::<Osd>().open.clone();
    if let Some((handle, card)) = open {
        // Untyped: a typed handle's update holds the card, which `again` updates (a second press
        // while it was up panicked with "already being updated").
        let alive = gpui::AnyWindowHandle::from(handle).update(cx, |_, _, _| ()).is_ok();
        if alive {
            card.update(cx, |c, cx| c.again(fired, cx));
            return;
        }
    }
    let card = std::rc::Rc::new(std::cell::RefCell::new(None));
    let made = card.clone();
    let opened = cx.open_window(options(cx), move |_, cx| {
        let e = cx.new(|cx| Card::new(fired, cx));
        *made.borrow_mut() = Some(e.clone());
        e
    });
    let made = card.borrow_mut().take();
    match (opened, made) {
        (Ok(handle), Some(card)) => {
            cx.global_mut::<Osd>().open = Some((handle, card.clone()));
            card.update(cx, |c, cx| c.close_later(cx));
        }
        (Err(e), _) => tracing::warn!("hotkey card: no window: {e:#}"),
        _ => {}
    }
}

fn options(cx: &App) -> WindowOptions {
    let sz = size(px(W), px(H));
    let display = cx.primary_display();
    let origin = display.as_ref().map_or(point(px(0.), px(0.)), |d| {
        let area = d.visible_bounds();
        point(
            area.origin.x + (area.size.width - sz.width) / 2.,
            area.origin.y + area.size.height - sz.height - px(MARGIN),
        )
    });
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds { origin, size: sz })),
        titlebar: None,
        focus: false,
        show: true,
        kind: kind(),
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        display_id: display.map(|d| d.id()),
        window_background: WindowBackgroundAppearance::Transparent,
        window_decorations: Some(WindowDecorations::Client),
        app_id: Some("limusic-native".into()),
        // Never the focused window: no 30 fps cap on its fades (D101).
        inactive_frame_interval: None,
        ..Default::default()
    }
}

/// Wayland places no window but a layer surface, and only it stays over a fullscreen window and
/// out of a tiling layout.
#[cfg(target_os = "linux")]
fn kind() -> WindowKind {
    use gpui::layer_shell::{Anchor, KeyboardInteractivity, Layer, LayerShellOptions};
    if std::env::var_os("WAYLAND_DISPLAY").is_none() {
        return WindowKind::PopUp;
    }
    WindowKind::LayerShell(LayerShellOptions {
        namespace: "limusic-osd".into(),
        layer: Layer::Overlay,
        anchor: Anchor::BOTTOM,
        margin: Some((px(0.), px(0.), px(MARGIN), px(0.))),
        keyboard_interactivity: KeyboardInteractivity::None,
        ..Default::default()
    })
}

#[cfg(not(target_os = "linux"))]
fn kind() -> WindowKind {
    WindowKind::PopUp
}

struct Card {
    fired: Fired,
    /// When it came up, and when the last press asked it to stay.
    opened: Instant,
    last: Instant,
    closing: Option<Instant>,
    _subs: Vec<gpui::Subscription>,
}

impl Card {
    fn new(fired: Fired, cx: &mut Context<Self>) -> Self {
        let ui = cx.global::<nav::Ui>();
        let (pb, hk) = (ui.playback.clone(), entity(cx));
        let subs =
            vec![cx.observe(&pb, |_, _, cx| cx.notify()), cx.observe(&hk, |_, _, cx| cx.notify())];
        let now = Instant::now();
        Card { fired, opened: now, last: now, closing: None, _subs: subs }
    }

    fn again(&mut self, fired: Fired, cx: &mut Context<Self>) {
        self.fired = fired;
        self.last = Instant::now();
        // A press while it fades brings it back at once.
        self.closing = None;
        cx.notify();
        self.close_later(cx);
    }

    /// Fade out once [`HOLD`] has passed since the last press, then take the window down.
    fn close_later(&mut self, cx: &mut Context<Self>) {
        let last = self.last;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(HOLD).await;
            let fading = this
                .update(cx, |c, cx| {
                    if c.last != last {
                        return false;
                    }
                    c.closing = Some(Instant::now());
                    cx.notify();
                    true
                })
                .unwrap_or(false);
            if !fading {
                return;
            }
            cx.background_executor().timer(FADE_OUT).await;
            let _ = cx.update(|cx| {
                let still = this.upgrade().is_some_and(|c| c.read(cx).last == last);
                if still {
                    if let Some((handle, _)) = cx.global_mut::<Osd>().open.take() {
                        let _ = handle.update(cx, |_, window, _| window.remove_window());
                    }
                }
            });
        })
        .detach();
    }

    fn opacity(&self, window: &mut Window) -> f32 {
        let now = Instant::now();
        let inn = (now.duration_since(self.opened).as_secs_f32() / FADE_IN.as_secs_f32()).min(1.);
        let out = self.closing.map_or(1., |c| {
            1. - (now.duration_since(c).as_secs_f32() / FADE_OUT.as_secs_f32()).min(1.)
        });
        if inn < 1. || (self.closing.is_some() && out > 0.) {
            window.request_animation_frame();
        }
        inn.min(out)
    }
}

/// What the card says for a press: an icon or the cover, a line, an optional second line, and an
/// optional level (volume, position) as 0..1.
struct Said {
    icon: &'static str,
    cover: bool,
    title: SharedString,
    sub: Option<SharedString>,
    level: Option<f32>,
    /// The line is an error (the playlist toggle failed).
    bad: bool,
}

fn said(f: &Fired, cx: &App) -> Said {
    let ui = cx.global::<nav::Ui>();
    let p = ui.playback.read(cx);
    let song = f.song.clone().or_else(|| p.now.clone());
    let title_of = || song.as_ref().map_or_else(|| t("player.not_playing"), |s| s.title.clone());
    let artists = || song.as_ref().map(|s| SharedString::from(s.artists.clone()));
    let mut s = Said {
        icon: f.action.icon(),
        cover: false,
        title: f.action.title().into(),
        sub: None,
        level: None,
        bad: false,
    };
    match f.action {
        Action::PlayPause | Action::Next | Action::Prev => {
            s.cover = song.is_some();
            s.title = title_of().into();
            s.sub = if f.action == Action::PlayPause {
                Some(t(if p.playing { "player.play" } else { "player.pause" }).into())
            } else {
                artists()
            };
            if f.action == Action::PlayPause {
                s.icon = if p.playing { "PlayIcon" } else { "PauseIcon" };
            }
        }
        Action::VolumeUp | Action::VolumeDown | Action::Mute => {
            let v = p.volume.clamp(0, 100);
            s.title = t("player.volume").into();
            s.sub = Some(if v == 0 { t("player.mute") } else { format!("{v}%") }.into());
            s.icon = match v {
                0 => "VolumeMute02Icon",
                1..=49 => "VolumeLowIcon",
                _ => "VolumeHighIcon",
            };
            s.level = Some(v as f32 / 100.);
        }
        Action::SeekForward | Action::SeekBackward => {
            s.cover = song.is_some();
            s.title = title_of().into();
            let at = p.song_secs();
            s.sub = Some(format!("{} / {}", clock(at), clock(p.duration)).into());
            if p.duration > 0. {
                s.level = Some((at / p.duration).clamp(0., 1.) as f32);
            }
        }
        Action::Shuffle => {
            let q = cx.global::<super::Main>().models.queue.read(cx);
            s.title =
                t(if q.shuffle && q.dynamic { "player.dynamic_shuffle" } else { "player.shuffle" })
                    .into();
            s.sub = Some(
                t(if q.shuffle { "settings.hotkeys.on" } else { "settings.hotkeys.off" }).into(),
            );
        }
        Action::Repeat => {
            let q = cx.global::<super::Main>().models.queue.read(cx);
            // The label the bar would show for the mode now on.
            let (icon, _, label) = bar::repeat_step(&q.repeat);
            s.icon = icon;
            s.title = label.into();
        }
        Action::Like => {
            s.cover = song.is_some();
            s.title = title_of().into();
            let liked = song.as_ref().is_some_and(|x| rating::rating_of(x, cx) == Rating::Like);
            s.icon = if liked { "FavouriteIconFill" } else { "FavouriteIcon" };
            s.sub = Some(
                t(if liked { "player.save_to_liked" } else { "player.remove_from_liked" }).into(),
            );
            if let Some(Err(e)) = &f.outcome {
                s.sub = Some(e.clone().into());
                s.bad = true;
            }
        }
        Action::TogglePlaylist => match &f.outcome {
            Some(Ok(msg)) => {
                s.cover = song.is_some();
                s.title = title_of().into();
                s.sub = Some(msg.clone().into());
            }
            Some(Err(e)) => {
                s.sub = Some(e.clone().into());
                s.bad = true;
            }
            None => {}
        },
        Action::ShowApp => {}
    }
    s
}

fn clock(secs: f64) -> String {
    let s = secs.max(0.) as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

impl Render for Card {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        window.set_rem_size(cx.theme().font_size);
        let alpha = self.opacity(window);
        let s = said(&self.fired, cx);
        let song = (self.fired.song.clone())
            .or_else(|| cx.global::<nav::Ui>().playback.read(cx).now.clone());
        let theme = cx.theme();
        let (fg, muted, primary, border, danger) =
            (theme.foreground, theme.muted_foreground, theme.primary, theme.border, theme.danger);
        let fill = gpui::Hsla { a: 1., ..theme.popover };
        let font = theme.font_family.clone();
        let picture = match (&song, s.cover) {
            (Some(song), true) => widgets::cover(song, 44., theme::radius_md(), 96, cx),
            _ => div()
                .size(px(44.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(theme::radius_md())
                .bg(primary.opacity(0.14))
                .child(widgets::icon(s.icon).size(px(22.)).text_color(primary))
                .into_any_element(),
        };
        let level = s.level.map(|l| {
            div()
                .mt_1p5()
                .h(px(4.))
                .w_full()
                .rounded_full()
                .bg(muted.opacity(0.25))
                .child(div().h_full().w(gpui::relative(l)).rounded_full().bg(primary))
        });
        div().size_full().opacity(alpha).font_family(font).child(
            div()
                .size_full()
                .flex()
                .items_center()
                .gap_3()
                .px_3()
                .rounded(theme::radius_2xl())
                .bg(fill)
                .border_1()
                .border_color(border)
                .child(picture)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .min_w_0()
                                .when(s.cover, |d| {
                                    d.child(widgets::icon(s.icon).size(px(14.)).text_color(primary))
                                })
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_sm()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(fg)
                                        .child(s.title),
                                ),
                        )
                        .when_some(s.sub, |d, sub| {
                            d.child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_xs()
                                    .text_color(if s.bad { danger } else { muted })
                                    .child(sub),
                            )
                        })
                        .children(level),
                ),
        )
    }
}
