//! The now-playing view (`NowPlaying.svelte`), both layouts (Settings ▸ Appearance ▸ Classic
//! player layout), tabbed or not (`appearance.tabbedPlayer`). It covers the page, not the sidebar
//! or the player bar. The shell lays out three sibling views (`view`): the room behind (room.rs),
//! the picture (the new layout's stage: the way out, the cover, the lyric line and what is
//! playing; or the classic cover alone), and the queue and lyrics as tabs beside it. Siblings,
//! because a cached view that redraws redraws every cached view under it (D24): a hover on the
//! stage, the heart, a new lyric line or the room's fade would otherwise redraw the queue too.
// shortcut: no mini player (fullscreen video is theater's cinema, theater.rs); the web's switch for
// the lyric line is always on here.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    canvas, div, point, prelude::*, px, relative, size, Anchor, AnyElement, AnyView, App, Bounds,
    BoxShadow, Context, Div, Entity, FocusHandle, FontWeight, MouseButton, Pixels, ScrollEvent,
    ScrollSource, SharedString, Stateful, StyleRefinement, Task, Transformation,
    TransformationMatrix, UnderlineStyle, Window,
};
use gpui_base::Easing;
use gpui_component::button::ButtonVariants as _;
use gpui_component::menu::{ContextMenuExt as _, DropdownMenu as _};
use gpui_component::tab::TabBar;
use gpui_component::tooltip::Tooltip;
use gpui_component::{ActiveTheme as _, Icon, Sizable as _};
use innertube::{Rating, SongItem};
use limusic_core::state::AppState;

use super::nav::{self, Page};
use super::tracks::{self, Hi};
use super::widgets::*;
use super::{
    bar, engine, motion, room, video, CoverLyric, LyricsView, Models, Panels, QueueList, Tab,
};
use super::{bar_h, PANEL_W};
use crate::i18n::t;
use crate::model::{Playback, Queue};
use crate::theme;

/// The kit's titlebar, above the view.
const TITLE_H: f32 = 36.;
/// The two layout switches, in this app's own settings (D5).
pub(super) const CLASSIC_KEY: &str = "native_classic_player";
pub(super) const TABBED_KEY: &str = "native_tabbed_player";
/// The stage's album and year line (`appearance.playerAlbum`), and a click on empty space closing
/// the view (`appearance.emptyClickTogglesPlayer`). The web keeps both in its localStorage, which
/// this app cannot read, so it keeps its own (D5).
pub(super) const ALBUM_KEY: &str = "native_player_album";
pub(super) const EMPTY_CLICK_KEY: &str = "native_empty_click_player";
/// Starting something opens the view (`appearance.openPlayerOnPlay`, #64), and the cover tints it
/// (`appearance.artworkBackground`): both on unless turned off, kept here for the same reason (D5).
pub(super) const OPEN_ON_PLAY_KEY: &str = "native_open_player_on_play";
pub(super) const ARTWORK_BG_KEY: &str = "native_artwork_background";
/// The line being sung under the stage's cover (`appearance.coverLyric`), on unless turned off.
pub(super) const COVER_KEY: &str = "native_cover_lyric";
/// How long the volume level stays on the cover after the wheel stops.
pub(super) const LEVEL_HOLD: Duration = Duration::from_secs(1);

/// The stage shows from `md` up; narrower, the tabs take the whole view.
fn has_stage(window: &Window) -> bool {
    window.viewport_size().width >= px(768.)
}

/// The tabs column: `md:w-[22rem] xl:w-[26rem]`.
fn column_w(window: &Window) -> f32 {
    if window.viewport_size().width >= px(1280.) {
        416.
    } else {
        352.
    }
}

/// The stage's side padding: `px-6 lg:px-10`.
fn stage_pad(window: &Window) -> f32 {
    if window.viewport_size().width >= px(1024.) {
        40.
    } else {
        24.
    }
}

/// The classic layout's padding (`px-4 py-4 sm:px-6 sm:py-6 lg:px-10`) and the gap between its
/// picture and its tabs (`gap-6 xl:gap-10`).
fn classic_spacing(window: &Window) -> (f32, f32, f32) {
    let w = f32::from(window.viewport_size().width);
    let (x, y) = if w >= 1024. {
        (40., 24.)
    } else if w >= 640. {
        (24., 24.)
    } else {
        (16., 16.)
    };
    (x, y, if w >= 1280. { 40. } else { 24. })
}

/// Untabbed, the open side panels take their width off the view from `lg` up (`lg:right-80`);
/// narrower they float over it behind a scrim.
pub(super) fn inset(p: &Panels, window: &Window) -> f32 {
    if !p.untabbed || window.viewport_size().width < px(1024.) {
        return 0.;
    }
    PANEL_W * (p.show_queue() as u8 + p.show_lyrics() as u8) as f32
}

/// The column at the window's right that the bar's card keeps clear of while it has room
/// (`bar::card_box`, D80): the view's tabs beside the new layout's stage, and the side panels that
/// take their width off the page or the view from `lg` up. The classic layout's tabs sit in its
/// padded row, enlarged lyrics cover the page, and narrower panels float behind a scrim: the card
/// floats over those.
pub(super) fn beside(p: &Panels, window: &Window) -> f32 {
    let tabs = p.player && !p.classic && parts(p, window) == (true, true);
    let column = if tabs { column_w(window) } else { 0. };
    if window.viewport_size().width < px(1024.) {
        return column;
    }
    column + PANEL_W * (p.show_queue() as u8 + (p.show_lyrics() && !p.big) as u8) as f32
}

/// What the view shows: the picture (the stage or the classic one), and the tabs. Enlarged
/// lyrics, or a window under `md`, leave the tabs alone.
pub(super) fn parts(p: &Panels, window: &Window) -> (bool, bool) {
    let tabbed = !p.untabbed;
    (!tabbed || (!p.big && has_stage(window)), tabbed)
}

/// The cover's side. New layout: whichever is smaller of the stage's width and the height the
/// title block leaves (11rem under the picture), capped so a 720px cover is not stretched across a
/// 4K window. Classic (`--art`): the smaller of its column and the window's height less 11rem, at
/// 75%.
pub(super) fn art_side(window: &Window, p: &Panels) -> f32 {
    let vp = window.viewport_size();
    let (w, h) = (f32::from(vp.width), f32::from(vp.height));
    let view = w - super::sidebar::width_in(w) - inset(p, window);
    let column = if parts(p, window) == (true, true) { column_w(window) } else { 0. };
    if p.classic {
        let (x, _, gap) = classic_spacing(window);
        let row = (view - 2. * x).min(1280.);
        let room = row - column - if column > 0. { gap } else { 0. };
        return (room.min(h - 176.) * 0.75).max(120.);
    }
    let width = view - column - 2. * stage_pad(window);
    // The titlebar, the bar, the stage's `pt-4 pb-6`, and the 40px row with the way out.
    let height = h - TITLE_H - super::bar::docked_h() - bar_h() - 16. - 24. - 40.;
    width.min(height - 176.).min(704.).max(120.)
}

/// A video's width in place of [`art_side`]: the height a square would get, spent at 16:9
/// (`VIDEO_SIDE`, `--vid`), capped wider than a cover since a video this wide never drifts into
/// an empty half.
pub(super) fn video_w(window: &Window, p: &Panels) -> f32 {
    let vp = window.viewport_size();
    let (w, h) = (f32::from(vp.width), f32::from(vp.height));
    let view = w - super::sidebar::width_in(w) - inset(p, window);
    let column = if parts(p, window) == (true, true) { column_w(window) } else { 0. };
    if p.classic {
        let (x, _, gap) = classic_spacing(window);
        let row = (view - 2. * x).min(1600.);
        let room = row - column - if column > 0. { gap } else { 0. };
        return room.min((h - 176.) * 0.85 * 16. / 9.).max(160.);
    }
    let width = view - column - 2. * stage_pad(window);
    let height = h - TITLE_H - super::bar::docked_h() - bar_h() - 16. - 24. - 40.;
    width.min((height - 176.) * 16. / 9.).clamp(160., 1280.)
}

/// The view as the shell lays it out. A click on its empty space closes it, the way a dialog's
/// backdrop does (#302), while `appearance.emptyClickTogglesPlayer` is on; the regions that own
/// their clicks hold their presses (`keep`), at both ends, so a drag that starts or ends on one
/// closes nothing. `under` is how much of its right side runs on under the side panels: only its
/// light goes there.
pub(super) fn view(
    now: &Entity<NowPlaying>,
    column: &Entity<NpColumn>,
    room: &Entity<room::Room>,
    panels: &Entity<Panels>,
    under: f32,
    window: &mut Window,
    cx: &mut App,
) -> Stateful<Div> {
    // A press that closes an open menu only closes the menu, as the web's modal menus do. A menu
    // holds the focus while it is open and hands it back when dismissed, so the focus moved.
    let pressed = window.use_keyed_state("np-press", cx, |_, _| None::<FocusHandle>);
    let p = panels.read(cx);
    let (art, tabbed) = parts(p, window);
    let (classic, empty_click) = (p.classic, p.empty_click);
    let tall = || StyleRefinement::default().h_full().min_w_0();
    let mut kids: Vec<AnyElement> = Vec::new();
    if art {
        let stage = AnyView::from(now.clone());
        kids.push(if classic {
            stage.cached(tall().flex_1()).into_any_element()
        } else {
            // The stage stops above the bar's card; the column beside it runs to the window's
            // foot, under the card (D72).
            div()
                .h_full()
                .min_w_0()
                .flex_1()
                .flex()
                .flex_col()
                .pb(px(bar_h()))
                .child(stage.cached(StyleRefinement::default().flex_1().min_h_0().w_full()))
                .into_any_element()
        });
    }
    if tabbed {
        let style = if art { tall().w(px(column_w(window))).flex_none() } else { tall().flex_1() };
        kids.push(AnyView::from(column.clone()).cached(style).into_any_element());
    }
    let toggles = panels.clone();
    let root = div()
        .id("np-view")
        .relative()
        .size_full()
        .flex()
        .overflow_hidden()
        .bg(cx.theme().background)
        .when(empty_click, |d| {
            d.capture_any_mouse_down({
                let pressed = pressed.clone();
                move |_, window, cx| {
                    let focus = window.focused(cx);
                    pressed.update(cx, |p, _| *p = focus);
                }
            })
            .on_click(move |_, window, cx| {
                if *pressed.read(cx) != window.focused(cx) {
                    return;
                }
                toggles.update(cx, |p, cx| {
                    p.set_player(false);
                    cx.notify();
                })
            })
        })
        .child(
            div()
                .absolute()
                .inset_0()
                .child(AnyView::from(room.clone()).cached(StyleRefinement::default().size_full())),
        );
    if classic {
        // Capped and centred, so a wide window does not park the picture in an empty half; wider
        // for a video, which fills its side.
        let (x, y, gap) = classic_spacing(window);
        let pb = cx.global::<super::nav::Ui>().playback.read(cx);
        let wide = video::videos(cx).read(cx).on_stage(pb.now.as_ref());
        // The player bar's card floats over the view's foot: the room runs under it, the picture
        // and the words stop above it (D72).
        root.justify_center().pl(px(x)).pr(px(x + under)).pt(px(y)).pb(px(y + bar_h())).child(
            div()
                .relative()
                .flex()
                .w_full()
                .max_w(px(if wide { 1600. } else { 1280. }))
                .gap(px(gap))
                .children(kids),
        )
    } else {
        root.pr(px(under)).children(kids)
    }
}

/// Holds a left press and its release, so the view behind does not take them as a click on its
/// empty space (`data-np-keep`).
fn keep<E: InteractiveElement>(el: E) -> E {
    el.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
}

pub struct NowPlaying {
    state: Arc<AppState>,
    playback: Entity<Playback>,
    queue: Entity<Queue>,
    panels: Entity<Panels>,
    cover_lyric: Entity<CoverLyric>,
    lyrics: Entity<crate::model::NowLyrics>,
    flash: Entity<Flash>,
    /// Where the cover is, for the flash. Held here: reading the flash's entity while rendering
    /// would redraw this view on every frame of it.
    flash_at: Rc<Cell<Option<Bounds<Pixels>>>>,
    glow: room::Glow,
    videos: Entity<video::Videos>,
    /// The video's picture, drawn above this view: where the box is, and the wheel's level.
    pic: Entity<video::Picture>,
    video_at: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// The song drawn and its rating, so a position tick does not re-render the stage.
    showing: Option<(String, Option<String>, Option<Rating>)>,
    /// The artists and the album under the cover: a long one scrolls under the pointer.
    names: [Scroll; 2],
    /// The wheel over the cover is the volume: travel not yet a step, and the level while it shows.
    wheel: Pixels,
    level: Option<(i64, Task<()>)>,
}

impl NowPlaying {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn new(
        state: Arc<AppState>,
        models: &Models,
        panels: Entity<Panels>,
        cover_lyric: Entity<CoverLyric>,
        flash: Entity<Flash>,
        glow: room::Glow,
        videos: Entity<video::Videos>,
        pic: Entity<video::Picture>,
        cx: &mut Context<Self>,
    ) -> Self {
        let video_at = pic.read(cx).stage_at.clone();
        let flash_at = flash.read(cx).at.clone();
        cx.observe(&videos, |_, _, cx| cx.notify()).detach();
        cx.observe(&models.playback, |this, pb, cx| {
            let pb = pb.read(cx);
            let now = pb.now.as_ref().map(|s| (s.video_id.clone(), s.thumbnail.clone(), s.rating));
            let level = this.level.as_ref().is_some_and(|(v, _)| *v != pb.volume);
            if now != this.showing || level {
                this.showing = now;
                cx.notify();
            }
        })
        .detach();
        // The album, its year and the artist links come from the queue row, which can learn
        // them after the track starts.
        cx.observe(&models.queue, |_, _, cx| cx.notify()).detach();
        cx.observe(&panels, |_, _, cx| cx.notify()).detach();
        NowPlaying {
            state,
            playback: models.playback.clone(),
            queue: models.queue.clone(),
            panels,
            cover_lyric,
            lyrics: models.lyrics.clone(),
            flash,
            flash_at,
            glow,
            videos,
            pic,
            video_at,
            showing: None,
            names: Default::default(),
            wheel: px(0.),
            level: None,
        }
    }

    /// A notch of the wheel over the cover: the volume moves, and its level shows for a second
    /// after the last notch.
    fn on_wheel(&mut self, ev: &ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
        // A pen or finger pan scrolls, as the web's touch never sends a wheel; only the wheel is
        // the volume.
        if ev.source == ScrollSource::Touch {
            return;
        }
        cx.stop_propagation();
        bar::wheel_volume(&mut self.wheel, ev, &self.state, window);
        let hide = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(LEVEL_HOLD).await;
            let _ = this.update(cx, |this, cx| {
                this.level = None;
                cx.notify();
            });
        });
        let volume = self.playback.read(cx).volume;
        self.level = Some((volume, hide));
        self.pic.update(cx, |p, cx| p.wheel(cx));
        cx.notify();
    }

    /// The cover, which plays or pauses on a click and flashes which, and turns the volume under
    /// the wheel. New layout: lit from behind, settling in on a new song, a hairline at its edge.
    /// Classic: a deep shadow under it. A video (`video`: its box's width) gets a 16:9 box instead,
    /// the cover in its middle until the picture drawn above this view has fades in over it.
    fn picture(
        &mut self,
        now: Option<&SongItem>,
        side: f32,
        video: Option<f32>,
        classic: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let (w, h) = video.map_or((side, side), |w| (w, w * 9. / 16.));
        let side = h;
        let theme = cx.theme();
        let (fg, dark) = (theme.foreground, theme.is_dark());
        let radius = theme::radius_2xl();
        let still = motion::still(cx);
        // A new song's cover fades in over the last one once it has loaded; in the new layout it
        // settles from 104% to its size inside its frame as it does (the web's `in:scale` from
        // 96%, turned inside out: GPUI draws a picture's edges on whole pixels, so a picture
        // smaller than its frame would step; zoomed inside it, it moves by a fraction of a pixel).
        // The 120 the bar already has stands in until the 720 lands, or if Google has no 720.
        let picture = match now {
            Some(s) => motion::crossfade(
                "np-cover",
                &s.video_id,
                &[cover_src(s, 720), cover_src(s, 120)],
                motion::SETTLE,
                &motion::enter(cx),
                window,
                cx,
                move |art, arrived, cx| match art {
                    Some(a) => {
                        let settle = !still && !classic;
                        let zoom = if settle { 1. + 0.04 * (1. - arrived) } else { 1. };
                        zoomed_cover(a, side, radius, zoom)
                    }
                    None => placeholder(px(side), radius, cx).into_any_element(),
                },
            )
            .size_full()
            .into_any_element(),
            None => placeholder(px(side), radius, cx).size_full().into_any_element(),
        };
        let level = self.level.as_ref().map(|_| self.playback.read(cx).volume);
        let shown = motion::follow(
            "np-level",
            level.is_some(),
            Duration::from_millis(120),
            Easing::Linear,
            false,
            window,
            cx,
        );
        let glow = if classic || video.is_some() { None } else { self.glow.borrow().clone() };
        let at = self.flash_at.clone();
        let video_at = self.video_at.clone();
        if video.is_none() {
            video_at.set(None);
        }
        // Over a video these are drawn by the picture, which covers this view.
        let corner = (classic && video.is_none())
            .then(|| video::corner(now, false, &self.videos, &self.queue, cx))
            .flatten();
        let st = self.state.clone();
        let (flash, pb) = (self.flash.clone(), self.playback.clone());
        let picture = if video.is_some() {
            div().size_full().flex().justify_center().child(div().size(px(side)).child(picture))
        } else {
            div().size_full().child(picture)
        };
        div()
            .id("np-art")
            .relative()
            .flex_none()
            .w(px(w))
            .h(px(h))
            .cursor_pointer()
            .on_click(move |_, _, cx| {
                // Read before the toggle: its event is a round trip away.
                let play = !pb.read(cx).playing;
                flash.update(cx, |f, cx| {
                    f.start(play);
                    cx.notify();
                });
                engine(&st, |st| Box::pin(async move { st.resume_or_toggle().await }))
            })
            .on_scroll(cx.listener(Self::on_wheel))
            .children(glow.map(|g| room::glow(side, g, dark)))
            .child(canvas(move |b, _, _| at.set(Some(b)), |_, _, _, _| {}).absolute().inset_0())
            .when(video.is_some(), |d| {
                d.child(
                    canvas(move |b, _, _| video_at.set(Some(b)), |_, _, _, _| {})
                        .absolute()
                        .inset_0(),
                )
            })
            .child(if classic {
                div()
                    .size_full()
                    .rounded(radius)
                    .shadow(vec![BoxShadow {
                        color: gpui::black().opacity(0.25),
                        offset: point(px(0.), px(25.)),
                        blur_radius: px(50.),
                        spread_radius: px(-12.),
                        inset: false,
                    }])
                    .child(picture)
                    .into_any_element()
            } else {
                picture.into_any_element()
            })
            // A hairline inside the picture's edge, so a cover the colour of the room keeps its
            // shape.
            .when(!classic && video.is_none(), |d| {
                d.child(
                    div()
                        .absolute()
                        .inset_0()
                        .rounded(radius)
                        .border_1()
                        .border_color(fg.opacity(0.1)),
                )
            })
            .when(shown > 0. && video.is_none(), |d| {
                d.child(level_plate(level.unwrap_or(0), shown, cx))
            })
            .children(corner)
    }

    /// What is playing, under the stage's cover: the title (a link to its album), the artists,
    /// the album and its year; the heart and the ⋮ menu beside them.
    fn info(
        &self,
        now: &SongItem,
        song: &SongItem,
        side: f32,
        video: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> Div {
        let theme = cx.theme();
        let (muted, primary) = (theme.muted_foreground, theme.primary);
        let local = limusic_core::local::is_local_song(&now.video_id);
        // There is no page per song, so the title goes to its album. Files on this machine have
        // none to go to.
        let album_id = song.album_id.clone().filter(|_| !local);
        // `appearance.playerAlbum`: off, the line under the title is the artists alone.
        let album = now
            .album
            .clone()
            .or_else(|| song.album.clone())
            .filter(|a| !a.is_empty() && self.panels.read(cx).album);
        let year = song.year.clone();
        let underline = |mut s: StyleRefinement| {
            s.text_style().underline =
                Some(UnderlineStyle { thickness: px(2.), ..Default::default() });
            s
        };
        let title_px = (side * 0.06).clamp(20., 32.);
        let title = SharedString::from(now.title.clone());
        let title = div()
            .id("np-title")
            .font_family(theme::heading())
            .font_weight(FontWeight::BOLD)
            .text_size(px(title_px))
            .line_height(relative(1.15))
            .line_clamp(2)
            .text_ellipsis()
            .tooltip({
                let title = title.clone();
                move |window, cx| Tooltip::new(title.clone()).build(window, cx)
            })
            .when_some(album_id.clone(), |d, id| {
                d.cursor_pointer().hover(underline).on_click(move |ev, _, cx| {
                    if !dragged(ev) {
                        nav::go(Page::Album(id.clone()), cx)
                    }
                })
            })
            .child(selectable("words", title).when(album_id.is_some(), |d| d.cursor_pointer()));
        let dot = || div().flex_none().text_color(muted.opacity(0.6)).child("•");
        let [artists, albums] = &self.names;
        let size_px = f32::from(window.rem_size());
        let artists = artists.artists("np-artist", song, size_px, window, cx);
        let album = album.map(|a| albums.album("np-album", &a, album_id, size_px, window, cx));
        // Under the buttons too, the cover's whole width: the names get all the room there is.
        let meta = div()
            .mt_0p5()
            .min_w_0()
            .flex()
            .items_baseline()
            .gap_2()
            .text_base()
            .text_color(muted)
            .when(super::ai::song_is(song, cx), |d| d.child(super::ai::badge(cx)))
            .child(artists)
            .when_some(album, |d, album| {
                d.child(dot()).child(album).when_some(year, |d, y| {
                    d.child(dot()).child(selectable("np-year", y).flex_none())
                })
            });

        // A like pops the heart, as the bar's does (D28).
        let pops = cx.global::<super::rating::Ratings>().pops;
        let p = motion::arrive("np-heart-pop", pops, motion::POP, &Easing::Linear, window, cx);
        let pop = if motion::still(cx) { 1. } else { motion::pop(p) };
        let liked = super::rating::rating_of(song, cx) == Rating::Like;
        let heart = if liked { "FavouriteIconFill" } else { "FavouriteIcon" };
        let (like, menu) = (song.clone(), song.clone());
        let material = theme::extra(cx).material;
        let tonal = |active: bool| {
            let theme = cx.theme();
            let (bg, fg, hover) = if active {
                let (bg, fg) = (theme.secondary, theme.secondary_foreground);
                (bg, fg, crate::m3::state_layer(bg, fg, crate::m3::STATE_HOVER))
            } else {
                // Over the blurred artwork backdrop, a foreground wash stays legible on any cover tone.
                let fg = theme.foreground;
                (fg.opacity(0.12), fg, fg.opacity(0.20))
            };
            gpui_component::button::ButtonCustomVariant::new(cx)
                .color(bg)
                .foreground(fg)
                .hover(hover)
                .active(hover)
        };
        let (pill, inner) = (px(20.), px(8.));
        let (has_like, has_fs) = (!local, video);
        let more_l = if has_like || has_fs { inner } else { pill };
        let more = button("np-more")
            .map(|b| {
                if material {
                    b.custom(tonal(false)).squeeze_corners((more_l, pill, pill, more_l), inner)
                } else {
                    b.custom(ghost(muted, cx))
                }
            })
            .icon(Icon::new(Hi("MoreVerticalIcon")))
            .with_size(px(20. / 0.75))
            .size(px(40.))
            .tooltip(t("a11y.track_options"))
            .on_click(|_, _, cx| cx.stop_propagation())
            .dropdown_menu_with_anchor(Anchor::BottomRight, move |m, window, cx| {
                tracks::track_menu(m, &menu, tracks::From::Bar, window, cx)
            });
        // Centred on the title's first line, and no taller than it, so the names stay close under it.
        let buttons = div()
            .flex_none()
            .h(px((title_px * 1.15).max(32.)))
            .flex()
            .items_center()
            .gap_0p5()
            .when(has_like, |d| {
                let like_r = if liked { pill } else { inner };
                d.child(
                    icon_button(
                        "np-like",
                        heart,
                        20.,
                        t("common.like"),
                        if liked { primary } else { muted },
                        cx,
                        move |_, _, cx| super::rating::toggle_like(&like, cx),
                    )
                    .map(|b| {
                        if material {
                            b.custom(tonal(liked))
                                .squeeze_corners((pill, like_r, like_r, pill), inner)
                        } else {
                            b
                        }
                    })
                    .size(px(40.))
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
            .when(has_fs, |d| {
                let videos = self.videos.clone();
                let fs_l = if has_like { inner } else { pill };
                d.child(
                    icon_button(
                        "np-fullscreen",
                        "FullScreenIcon",
                        20.,
                        format!("{} (F)", t("player.fullscreen_video")),
                        muted,
                        cx,
                        move |_, window, cx| video::set_cinema(true, &videos, window, cx),
                    )
                    .map(|b| {
                        if material {
                            b.custom(tonal(false))
                                .squeeze_corners((fs_l, inner, inner, fs_l), inner)
                        } else {
                            b
                        }
                    })
                    .size(px(40.)),
                )
            })
            .child(more);
        div()
            .mt_3()
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap_3()
                    .child(div().min_w_0().flex_1().child(title))
                    .child(buttons),
            )
            .child(meta)
    }
}

impl Render for NowPlaying {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let p = self.panels.read(cx);
        let classic = p.classic;
        let side = art_side(window, p);
        let now = self.playback.read(cx).now.clone();
        let q = self.queue.read(cx);
        let vid = self.videos.read(cx).on_stage(now.as_ref()).then(|| video_w(window, p));
        let switch = video::can_switch(now.as_ref(), q, self.videos.read(cx));
        // The queue's row for what is playing carries the album link, the year and the artist
        // links the now-playing event does not. Matched on the id, so a moment where the two
        // disagree (mid gapless advance) cannot show the last song's.
        let song = now.as_ref().map(|s| {
            q.items
                .get(q.current)
                .filter(|r| r.video_id == s.video_id)
                .cloned()
                .unwrap_or_else(|| s.clone())
        });
        // The next song's big cover, fetched while the view is open.
        if let Some(next) = q.items.get(q.current + 1).cloned() {
            motion::prefetch(&cover_src(&next, 720), window, cx);
        }
        let width = vid.unwrap_or(side);
        let picture = self.picture(now.as_ref(), side, vid, classic, window, cx);
        // The cover and what is playing hold their clicks, and right-clicking them opens the ⋮
        // menu (`data-ctx`).
        let group = |el: Stateful<Div>| match song.clone() {
            Some(s) => keep(el)
                .context_menu(move |m, window, cx| {
                    tracks::track_menu(m, &s, tracks::From::Bar, window, cx)
                })
                .into_any_element(),
            None => keep(el).into_any_element(),
        };

        if classic {
            return div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .child(group(div().id("np-keep").flex_none().child(picture)));
        }

        let panels = self.panels.clone();
        let way_out = icon_button(
            "np-minimize",
            "ArrowDown01Icon",
            20.,
            t("player.minimize_player"),
            muted,
            cx,
            move |_, _, cx| {
                panels.update(cx, |p, cx| {
                    p.set_player(false);
                    cx.notify();
                })
            },
        )
        .size(px(36.));
        let info = match (&now, &song) {
            (Some(n), Some(s)) => Some(self.info(n, s, width, vid.is_some(), window, cx)),
            _ => None,
        };
        let stage = div()
            .id("np-keep")
            .w(px(width))
            .flex()
            .flex_col()
            .child(picture)
            .map(|d| {
                let p = self.panels.read(cx);
                if !p.cover {
                    // Off, the title sits where it did before the line existed (`mt-6`).
                    return d.child(div().h_6().flex_none());
                }
                let open = super::lyrics::synced(self.lyrics.read(cx), self.playback.read(cx));
                let (_, h) = super::lyrics::cover_lyric_size(window, p, open.is_some());
                d.child(
                    AnyView::from(self.cover_lyric.clone())
                        .cached(StyleRefinement::default().w_full().flex_none().h(h)),
                )
            })
            .children(info);
        div()
            .size_full()
            .flex()
            .flex_col()
            .px(px(stage_pad(window)))
            .pt_4()
            .pb_6()
            // The way out on the left, the Song/Video switch in the middle.
            .child(
                div()
                    .h_10()
                    .flex_none()
                    .flex()
                    .items_center()
                    .child(div().flex_1().child(way_out))
                    .when(switch, |d| {
                        d.child(keep(div().child(video::switch(&self.videos, &self.queue, cx))))
                    })
                    .child(div().flex_1()),
            )
            .child(
                div().flex_1().min_h_0().flex().items_center().justify_center().child(group(stage)),
            )
    }
}

/// The volume while the wheel turns it, middle left of the cover, on a plate of its own so it
/// reads over any picture.
pub(super) fn level_plate(volume: i64, shown: f32, cx: &App) -> Div {
    let theme = cx.theme();
    let fill = 96. * volume.clamp(0, 100) as f32 / 100.;
    div().absolute().top_0().bottom_0().left_3().flex().items_center().opacity(shown).child(
        div()
            .flex()
            .flex_col()
            .items_center()
            .gap_2()
            .px_2()
            .py_3()
            .rounded(theme::radius_4xl())
            .border_1()
            .border_color(theme.border)
            .bg(theme.popover.opacity(0.9))
            .text_color(theme.popover_foreground)
            .child(
                icon(if volume == 0 { "VolumeMute02Icon" } else { "VolumeHighIcon" })
                    .size_4()
                    .text_color(theme.popover_foreground),
            )
            .child(
                div()
                    .relative()
                    .h(px(96.))
                    .w_1()
                    .rounded_full()
                    .overflow_hidden()
                    .bg(theme.muted)
                    .child(
                        div()
                            .absolute()
                            .left_0()
                            .right_0()
                            .bottom_0()
                            .h(px(fill))
                            .rounded_full()
                            .bg(theme.primary),
                    ),
            )
            // Three digits wide at every level, or the plate grows at 100 (#336).
            .child(
                div()
                    .w(px(18.))
                    .flex()
                    .justify_center()
                    .text_size(px(10.))
                    .child(volume.to_string()),
            ),
    )
}

/// The queue and the lyrics as tabs beside the picture: new layout, a full-height side of the
/// view, a tint of the background so the room still shows; classic, the kit's segmented tabs.
pub struct NpColumn {
    panels: Entity<Panels>,
    playback: Entity<Playback>,
    queue_list: Entity<QueueList>,
    lyrics_view: Entity<LyricsView>,
    comments_view: Entity<super::comments::CommentsView>,
}

impl NpColumn {
    pub(super) fn new(
        panels: Entity<Panels>,
        playback: Entity<Playback>,
        queue_list: Entity<QueueList>,
        lyrics_view: Entity<LyricsView>,
        comments_view: Entity<super::comments::CommentsView>,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&panels, |_, _, cx| cx.notify()).detach();
        // Only whether the track is a local file (no Comments tab), never the position ticks.
        let mut local = None;
        cx.observe(&playback, move |_, pb, cx| {
            let now =
                pb.read(cx).now.as_ref().map(|s| limusic_core::local::is_local_song(&s.video_id));
            if now != local {
                local = now;
                cx.notify();
            }
        })
        .detach();
        NpColumn { panels, playback, queue_list, lyrics_view, comments_view }
    }
}

impl Render for NpColumn {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (bg, fg, muted) = (theme.background, theme.foreground, theme.muted_foreground);
        let (mut tab, big, classic, before) = {
            let p = self.panels.read(cx);
            (p.tab, p.big, p.classic, p.before_comments)
        };
        // A file on this machine has no YouTube comments: no tab, and the view goes back to the
        // one open before it (`tabBeforeComments`).
        let local = self
            .playback
            .read(cx)
            .now
            .as_ref()
            .is_some_and(|s| limusic_core::local::is_local_song(&s.video_id));
        if local && tab == Tab::Comments {
            tab = before;
            let panels = self.panels.clone();
            cx.defer(move |cx| {
                panels.update(cx, |p, cx| {
                    p.tab = p.before_comments;
                    cx.notify();
                })
            });
        }
        let p = self.panels.read(cx);
        // Beside the stage it runs to the window's foot; where the bar's card is over it, what it
        // holds stops above the card (D72). Classic keeps it in its padded row.
        let right = f32::from(window.viewport_size().width) - inset(p, window);
        let left = if parts(p, window).0 {
            right - column_w(window)
        } else {
            super::sidebar::width(window)
        };
        let foot = if classic { 0. } else { super::bar::under_card(left, right, window, cx) };
        let fill = || StyleRefinement::default().flex_1().min_h_0().flex().flex_col();
        let panels = self.panels.clone();
        let enlarge = (tab == Tab::Lyrics).then(|| {
            let button = icon_button(
                "np-enlarge",
                if big { "Minimize01Icon" } else { "Maximize01Icon" },
                16.,
                t(if big { "player.shrink_lyrics" } else { "player.enlarge_lyrics" }),
                muted,
                cx,
                move |_, _, cx| {
                    panels.update(cx, |p, cx| {
                        p.big = !p.big;
                        cx.notify();
                    })
                },
            );
            if classic {
                button.size(px(28.)).rounded(theme::radius_md())
            } else {
                button
            }
        });
        let panels = self.panels.clone();
        let all = [
            (Tab::Queue, "Queue01Icon", "player.queue"),
            (Tab::Lyrics, "Mic01Icon", "player.lyrics"),
            (Tab::Comments, "Comment01Icon", "player.comments"),
        ];
        let tabs: Vec<_> =
            all.into_iter().filter(|(x, ..)| !local || *x != Tab::Comments).collect();
        let picked = tabs.clone();
        let bar = TabBar::new("np-tabs")
            .flex_1()
            .selected_index(tabs.iter().position(|(x, ..)| *x == tab).unwrap_or(0))
            .on_click(move |ix, _, cx| {
                let to = picked[*ix].0;
                panels.update(cx, |p, cx| {
                    p.set_tab(to);
                    cx.notify();
                })
            })
            // The web's default tabs share the row in classic (`flex-1` triggers); beside the
            // stage they are its line tabs, `gap-5` apart, `px-0.5`.
            .children(tabs.iter().map(|&(_, icon_name, key)| {
                let tab = icon_tab(icon_name, t(key), if classic { 10. } else { 8. });
                if classic {
                    tab.flex_1()
                } else {
                    tab.inner_px(px(3.))
                }
            }));
        let bar = if classic { bar.segmented() } else { bar.underline().tab_gap(px(20.)) };
        let head = div()
            .flex_none()
            .flex()
            .items_center()
            .gap_2()
            .when(!classic, |d| d.px_4().pt_3())
            .when(big, |d| d.justify_end())
            .when(!big, |d| d.child(bar))
            .children(enlarge);
        let body = match tab {
            Tab::Queue => AnyView::from(self.queue_list.clone()),
            Tab::Lyrics => AnyView::from(self.lyrics_view.clone()),
            Tab::Comments => AnyView::from(self.comments_view.clone()),
        };
        keep(div())
            .size_full()
            .flex()
            .flex_col()
            .when(classic, |d| d.gap_2())
            .when(!classic && !big, |d| {
                d.border_l_1().border_color(fg.opacity(0.1)).bg(bg.opacity(0.55))
            })
            .pb(px(foot))
            .child(head)
            // The lyrics go uncached: their sung line is a view of its own that redraws every frame,
            // and gpui-fast draws a cached view around a dirty one from last frame only when that
            // one is cached too. A line's height comes from its text, so it cannot be.
            .map(|d| match tab {
                Tab::Lyrics => d.child(div().flex_1().min_h_0().flex().flex_col().child(body)),
                _ => d.child(body.cached(fill())),
            })
    }
}

/// The play or pause that flashes over the cover when it is clicked (`toggle` in
/// NowPlaying.svelte): in from 70% over 150 ms, out to 130% over 320 ms once 220 ms have passed
/// since the last click, both cubicOut and fading. Its own small view, drawn by the shell over the
/// now-playing view, which never redraws for it (D24): the picture writes where it is and this
/// paints there. The plate and the icon are SVGs scaled on the GPU, so they grow by fractions of a
/// pixel where a resized element would step (D25).
pub struct Flash {
    /// When it came in, the last click, and whether that click played.
    shown: Option<(Instant, Instant, bool)>,
    /// The cover's bounds as last laid out, in window coordinates.
    pub(super) at: Rc<Cell<Option<Bounds<Pixels>>>>,
}

const FLASH_IN: Duration = Duration::from_millis(150);
const FLASH_HOLD: Duration = Duration::from_millis(220);
const FLASH_OUT: Duration = Duration::from_millis(320);
/// The plate (`rounded-full bg-black/55 p-3.5` round a 28px icon), its edge a pixel-wide ramp so
/// it grows smoothly when scaled (front.rs `soften` says why).
const PLATE: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 56 56"><radialGradient id="g" cx="28" cy="28" r="28" gradientUnits="userSpaceOnUse"><stop offset="0.964"/><stop offset="1" stop-opacity="0"/></radialGradient><circle cx="28" cy="28" r="28" fill="url(#g)"/></svg>"#;

impl Flash {
    pub fn new() -> Self {
        Flash { shown: None, at: Rc::default() }
    }

    /// A click while it shows keeps it up with the new icon; once it is leaving, it comes back in.
    pub(super) fn start(&mut self, play: bool) {
        let now = Instant::now();
        let came = self.shown.filter(|s| now - s.1 < FLASH_HOLD).map_or(now, |s| s.0);
        self.shown = Some((came, now, play));
    }
}

impl Render for Flash {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some((came, last, play)) = self.shown else { return div() };
        let now = Instant::now();
        let out = now.saturating_duration_since(last + FLASH_HOLD).as_secs_f32()
            / FLASH_OUT.as_secs_f32();
        if out >= 1. {
            self.shown = None;
            return div();
        }
        window.request_animation_frame();
        let ease = motion::enter(cx);
        let (grow, alpha) = if out > 0. {
            let e = ease.sample(out);
            (1. + 0.3 * e, 1. - e)
        } else {
            let e = ease.sample(((now - came).as_secs_f32() / FLASH_IN.as_secs_f32()).min(1.));
            (0.7 + 0.3 * e, e)
        };
        let grow = if motion::still(cx) { 1. } else { grow };
        let at = self.at.get();
        let icon = if play { "soft/icons/PlayIcon.svg" } else { "soft/icons/PauseIcon.svg" };
        let icon = SharedString::from(icon);
        div().child(
            canvas(
                |_, _, _| {},
                move |_, _, window, cx| {
                    let Some(b) = at else { return };
                    let (c, sf) = (b.center(), window.scale_factor());
                    // About the cover's centre, as `Svg::with_transformation` does.
                    let m = TransformationMatrix::unit()
                        .translate(c.scale(sf))
                        .scale(size(grow, grow))
                        .translate(c.scale(-sf));
                    let plate = Bounds::centered_at(c, size(px(56.), px(56.)));
                    let shade = gpui::black().opacity(0.55 * alpha);
                    let _ =
                        window.paint_svg(plate, "flash-plate".into(), Some(PLATE), m, shade, cx);
                    let glyph = Bounds::centered_at(c, size(px(28.), px(28.)));
                    let white = gpui::white().opacity(alpha);
                    let _ = window.paint_svg(glyph, icon.clone(), None, m, white, cx);
                },
            )
            .absolute()
            .size_0(),
        )
    }
}
