//! Settings ▸ Playback ▸ Lyrics sources (`LyricsSourcesSettings.svelte`, #23, #326): the providers
//! in the order they are asked, each on its own switch, saved as it changes. A row is dragged by
//! mouse anywhere on it, by pen or finger from its grip (the rest of the list still scrolls the
//! pane under a finger), or moved from its right-click menu. The rows glide to their new places,
//! where the web's jump. The order is core's (`lyrics::providers`); a change drops the cached
//! lyrics it would have changed, sparing songs whose source was picked by hand.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Instant;

use gpui::{
    div, prelude::*, px, AnyElement, App, Bounds, Context, CursorStyle, Div, DragMoveEvent,
    FontWeight, MouseButton, Pixels, SharedString, WeakEntity, Window,
};
use gpui_base::ElementExt as _;
use gpui_component::button::ButtonVariants as _;
use gpui_component::menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem};
use gpui_component::{ActiveTheme as _, Disableable as _, Icon, Sizable as _};
use limusic_core::lyrics::{provider_name, provider_order};

use super::super::tracks::Hi;
use super::super::{motion, widgets};
use super::rows::{self, Row};
use super::Settings;
use crate::i18n::t;
use crate::theme;

const KEY: &str = "lyrics_providers";
/// The grip's column, from the row's left edge: where a pen or finger picks a row up.
const GRIP_W: f32 = 36.;

/// The best a provider can give, its badge (`SOURCE_KIND` in lyricsSources.ts).
fn word_synced(id: &str) -> bool {
    matches!(id, "limusic" | "unison" | "lyricsplus" | "lrcred")
}

/// The list as saved: ids top to bottom, `-id` for one switched off.
fn encode(rows: &[(&'static str, bool)]) -> String {
    let tok = |(id, on): &(&str, bool)| if *on { (*id).to_owned() } else { format!("-{id}") };
    rows.iter().map(tok).collect::<Vec<_>>().join(",")
}

/// Each row's place among the ones that are on: the order they are actually asked in.
fn ranks(rows: &[(&'static str, bool)]) -> Vec<Option<usize>> {
    let mut n = 0;
    rows.iter()
        .map(|(_, on)| {
            on.then(|| {
                n += 1;
                n
            })
        })
        .collect()
}

/// `rows` with the one at `from` moved to `to`.
fn moved(rows: &[(&'static str, bool)], from: usize, to: usize) -> Vec<(&'static str, bool)> {
    let mut next = rows.to_vec();
    let row = next.remove(from);
    next.insert(to.min(next.len()), row);
    next
}

/// Where the held row goes with the pointer at `y`, over rows whose spans (top, bottom) are
/// `spans`, `held` being where it is now. It moves into a neighbour's place once the pointer is
/// past that neighbour's middle, so it never flips back and forth under a still pointer.
fn slot(spans: &[(f32, f32)], held: usize, y: f32) -> usize {
    let Some(i) = spans.iter().position(|(_, bottom)| y < *bottom).or(spans.len().checked_sub(1))
    else {
        return held;
    };
    let (top, bottom) = spans[i];
    let past = y > (top + bottom) / 2.;
    if (i > held && past) || (i < held && !past) {
        i
    } else {
        held
    }
}

/// A row held: the order on screen while it moves, and whether a pen or finger holds it.
struct Drag {
    id: &'static str,
    rows: Vec<(&'static str, bool)>,
    touch: bool,
}

/// The list's state across draws: the tab is built again on every one.
#[derive(Default)]
pub(super) struct Sources {
    drag: Option<Drag>,
    /// Where each row was laid out last, by id, from its outer box, which never glides.
    drawn: Rc<RefCell<HashMap<&'static str, Bounds<Pixels>>>>,
    /// Each row's distance from its new place when the order last changed, and when.
    glide: HashMap<&'static str, f32>,
    since: Option<Instant>,
}

/// What a dragged row draws under the pointer: its face, at the row's width.
#[derive(Clone)]
struct Held {
    face: Face,
}

/// What a row shows.
#[derive(Clone)]
struct Face {
    id: &'static str,
    on: bool,
    rank: Option<usize>,
}

impl Settings {
    /// The sources row: its title and Reset over the list, which runs to the card's edges.
    pub(super) fn sources_row(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Row {
        let saved = self.state.db.get_setting(KEY);
        let customized = saved.as_deref().is_some_and(|s| !s.is_empty());
        let view = cx.entity().downgrade();
        let reset = {
            let view = view.clone();
            widgets::button("lyrics-sources-reset")
                .custom(widgets::ghost(cx.theme().muted_foreground, cx))
                .icon(Icon::new(Hi("ArrowTurnBackwardIcon")))
                .label(t("settings.playback.lyrics_sources_reset"))
                .px_3()
                .disabled(!customized)
                .on_click(move |_, _, cx| {
                    let _ = view.update(cx, |s, cx| s.set_sources(None, cx));
                })
        };
        Row::new("settings.playback.lyrics_sources")
            .hint("settings.playback.lyrics_sources_hint")
            .tall()
            .wraps()
            .control(reset)
            .below(self.sources_list(saved.as_deref(), window, cx))
    }

    fn sources_list(
        &mut self,
        saved: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let rows = match &self.sources.drag {
            Some(d) => d.rows.clone(),
            None => provider_order(saved),
        };
        let theme = cx.theme();
        let (rule, danger) = (theme.border.opacity(0.6), theme.danger);
        let held = self.sources.drag.as_ref().map(|d| d.id);
        let p = match self.sources.since {
            Some(at) if !motion::still(cx) => {
                (at.elapsed().as_secs_f32() / motion::normal(cx).as_secs_f32()).min(1.)
            }
            _ => 1.,
        };
        if p < 1. {
            window.request_animation_frame();
        } else {
            self.sources.since = None;
            self.sources.glide.clear();
        }
        let left = 1. - motion::moving(cx).sample(p);
        let view = cx.entity().downgrade();
        let n = rows.len();
        let none_on = rows.iter().all(|(_, on)| !on);
        let mut list = div().flex().flex_col();
        for (i, (face, held_here)) in ranks(&rows)
            .into_iter()
            .zip(&rows)
            .map(|(rank, (id, on))| (Face { id, on: *on, rank }, held == Some(id)))
            .enumerate()
        {
            let shift = self.sources.glide.get(face.id).copied().unwrap_or(0.) * left;
            let drawn = self.sources.drawn.clone();
            list = list.child(
                div()
                    .when(i > 0, |d| d.border_t_1().border_color(rule))
                    .on_prepaint({
                        let id = face.id;
                        move |b, _, _| {
                            drawn.borrow_mut().insert(id, b);
                        }
                    })
                    .child(live_row(face, i, n, shift, held_here, !none_on, view.clone())),
            );
        }
        let (over, dropped, out) = (view.clone(), view.clone(), view.clone());
        div()
            .id("lyrics-sources")
            .relative()
            // The block runs to the card's edges, under a hairline, as the web's list does.
            .mx(px(-16.))
            .mb(px(-14.))
            .border_t_1()
            .border_color(rule)
            .on_drag_move(move |ev: &DragMoveEvent<Held>, _, cx| {
                let y = f32::from(ev.event.position.y);
                let _ = over.update(cx, |s, cx| s.hold_at(y, cx));
            })
            .on_drop(move |_: &Held, _, cx| {
                let _ = dropped.update(cx, |s, cx| s.let_go(cx));
            })
            // Let go anywhere else: the order it showed is kept, as the web's `dragend`.
            .on_mouse_up_out(MouseButton::Left, move |_, _, cx| {
                let _ = out.update(cx, |s, cx| s.let_go(cx));
            })
            .child(list)
            .child(touch_layer(view))
            .when(none_on, |d| {
                d.child(
                    div()
                        .border_t_1()
                        .border_color(rule)
                        .bg(danger.opacity(0.08))
                        .px_4()
                        .py(px(10.))
                        .text_xs()
                        .text_color(danger)
                        .child(t("settings.playback.lyrics_sources_none")),
                )
            })
            .into_any_element()
    }

    /// Save `rows` (or the default order, `None`), gliding every row from where it was drawn.
    fn set_sources(&mut self, rows: Option<Vec<(&'static str, bool)>>, cx: &mut Context<Self>) {
        let old = provider_order(self.state.db.get_setting(KEY).as_deref());
        let value = rows.as_deref().map(encode).unwrap_or_default();
        self.state.db.set_setting(KEY, &value);
        // Cached lyrics outlive the order that produced them.
        self.state.db.clear_lyrics_cache();
        let new = provider_order(Some(&value));
        self.glide_from(&old, &new, cx);
        cx.notify();
    }

    /// The rows are about to show in `new` order after `old`: each sets off from its old place.
    fn glide_from(&mut self, old: &[(&'static str, bool)], new: &[(&'static str, bool)], cx: &App) {
        let drawn = self.sources.drawn.borrow();
        let tops = |order: &[(&'static str, bool)]| {
            let first =
                order.iter().filter_map(|(id, _)| drawn.get(id)).map(|b| f32::from(b.top()));
            let mut y = first.fold(f32::INFINITY, f32::min);
            order
                .iter()
                .map(|(id, _)| {
                    let at = y;
                    y += drawn.get(id).map_or(0., |b| f32::from(b.size.height));
                    (*id, at)
                })
                .collect::<HashMap<_, _>>()
        };
        let (from, to) = (tops(old), tops(new));
        // Running glides add up, so a second move mid-glide carries on from where it is.
        let dur = motion::normal(cx).as_secs_f32();
        let p = self.sources.since.map_or(1., |at| at.elapsed().as_secs_f32() / dur).min(1.);
        let left = 1. - motion::moving(cx).sample(p);
        let mut glide = HashMap::new();
        for (id, _) in new {
            let (Some(a), Some(b)) = (from.get(id), to.get(id)) else { continue };
            let still = self.sources.glide.get(id).copied().unwrap_or(0.) * left;
            if a.is_finite() && (a - b + still).abs() > 0.5 {
                glide.insert(*id, a - b + still);
            }
        }
        drop(drawn);
        self.sources.glide = glide;
        self.sources.since = (!self.sources.glide.is_empty()).then(Instant::now);
    }

    fn set_source_on(&mut self, id: &'static str, on: bool, cx: &mut Context<Self>) {
        let mut rows = provider_order(self.state.db.get_setting(KEY).as_deref());
        if let Some(r) = rows.iter_mut().find(|r| r.0 == id) {
            r.1 = on;
        }
        self.set_sources(Some(rows), cx);
    }

    fn move_source(&mut self, from: usize, to: usize, cx: &mut Context<Self>) {
        let rows = provider_order(self.state.db.get_setting(KEY).as_deref());
        if from != to && from < rows.len() {
            self.set_sources(Some(moved(&rows, from, to)), cx);
        }
    }

    fn grab_source(&mut self, id: &'static str, touch: bool, cx: &mut Context<Self>) {
        let rows = provider_order(self.state.db.get_setting(KEY).as_deref());
        self.sources.drag = Some(Drag { id, rows, touch });
        cx.notify();
    }

    fn touching_source(&self) -> bool {
        self.sources.drag.as_ref().is_some_and(|d| d.touch)
    }

    /// The held row follows the pointer, at `y` in the window.
    fn hold_at(&mut self, y: f32, cx: &mut Context<Self>) {
        let Some(drag) = self.sources.drag.as_ref() else { return };
        let Some(held) = drag.rows.iter().position(|r| r.0 == drag.id) else { return };
        let spans: Vec<(f32, f32)> = {
            let drawn = self.sources.drawn.borrow();
            let span = |id| drawn.get(id).map(|b| (f32::from(b.top()), f32::from(b.bottom())));
            match drag.rows.iter().map(|(id, _)| span(id)).collect::<Option<Vec<_>>>() {
                Some(s) => s,
                None => return,
            }
        };
        let to = slot(&spans, held, y);
        if to == held {
            return;
        }
        let old = drag.rows.clone();
        let new = moved(&old, held, to);
        self.glide_from(&old, &new, cx);
        if let Some(d) = self.sources.drag.as_mut() {
            d.rows = new;
        }
        cx.notify();
    }

    /// The held row is let go: the order on screen is saved.
    fn let_go(&mut self, cx: &mut Context<Self>) {
        let Some(drag) = self.sources.drag.take() else { return };
        let saved = provider_order(self.state.db.get_setting(KEY).as_deref());
        if drag.rows != saved {
            self.state.db.set_setting(KEY, &encode(&drag.rows));
            self.state.db.clear_lyrics_cache();
        }
        cx.notify();
    }

    /// A pen or finger drag the system took back: the rows return to the saved order.
    fn cancel_source(&mut self, cx: &mut Context<Self>) {
        let Some(drag) = self.sources.drag.take() else { return };
        let saved = provider_order(self.state.db.get_setting(KEY).as_deref());
        self.glide_from(&drag.rows, &saved, cx);
        cx.notify();
    }

    /// The id of the row under `y` whose grip holds `x`, for a pen or finger.
    fn source_at(&self, x: f32, y: f32) -> Option<&'static str> {
        let drawn = self.sources.drawn.borrow();
        drawn
            .iter()
            .find(|(_, b)| {
                y >= f32::from(b.top())
                    && y < f32::from(b.bottom())
                    && x >= f32::from(b.left())
                    && x < f32::from(b.left()) + GRIP_W
            })
            .map(|(id, _)| *id)
    }
}

/// A row on the list: its face, dragged by mouse, moved from its right-click menu, its switch.
fn live_row(
    face: Face,
    at: usize,
    n: usize,
    shift: f32,
    held: bool,
    // The card's foot: its wash keeps to the card's rounded corners.
    foot: bool,
    view: WeakEntity<Settings>,
) -> AnyElement {
    let key = SharedString::from(format!("lyrics-source-{}", face.id));
    motion::hovered(key.clone(), move |h, _, cx| {
        let theme = cx.theme();
        let wash = if held { theme.muted } else { theme.muted.opacity(0.4 * h.t) };
        let (id, on) = (face.id, face.on);
        let switch = {
            let view = view.clone();
            rows::switch(SharedString::from(format!("{key}-on")), on, move |on, _, cx| {
                let _ = view.update(cx, |s, cx| s.set_source_on(id, on, cx));
            })
            .small()
        };
        let grabbed = view.clone();
        let menu_view = view;
        let el = face_el(&face, cx)
            .id(key)
            .relative()
            .top(px(shift))
            .bg(wash)
            .when(foot && at + 1 == n, |d| {
                d.rounded_bl(theme::radius_xl()).rounded_br(theme::radius_xl())
            })
            .when(held, |d| d.opacity(0.6))
            .cursor(CursorStyle::OpenHand)
            .child(div().flex_none().child(switch));
        h.track(el)
            .on_drag(Held { face: face.clone() }, move |held, _, _, cx| {
                let id = held.face.id;
                let _ = grabbed.update(cx, |s, cx| s.grab_source(id, false, cx));
                let w = grabbed
                    .upgrade()
                    .and_then(|v| v.read(cx).sources.drawn.borrow().get(id).map(|b| b.size.width));
                cx.new(|_| Ghost { face: held.face.clone(), w: w.unwrap_or(px(480.)) })
            })
            .context_menu(move |menu: PopupMenu, _, _| {
                let go = |label: &str, mark: &'static str, to: usize, ok: bool| {
                    let view = menu_view.clone();
                    PopupMenuItem::new(t(label)).icon(Icon::new(Hi(mark))).disabled(!ok).on_click(
                        move |_, _, cx| {
                            let _ = view.update(cx, |s, cx| s.move_source(at, to, cx));
                        },
                    )
                };
                let last = n.saturating_sub(1);
                menu.item(go("home.move_to_top", "ArrowUpDoubleIcon", 0, at > 0))
                    .item(go("home.move_up", "ArrowUp01Icon", at.saturating_sub(1), at > 0))
                    .item(go("home.move_down", "ArrowDown01Icon", at + 1, at < last))
                    .item(go("home.move_to_bottom", "ArrowDownDoubleIcon", last, at < last))
            })
            .into_any_element()
    })
    .into_any_element()
}

/// A row's look: the grip, its place among the sources that are on, its name and kind, what it
/// is good at. Switched off, all of it dims but the grip.
fn face_el(face: &Face, cx: &App) -> Div {
    let theme = cx.theme();
    let (fg, muted, primary) = (theme.foreground, theme.muted_foreground, theme.primary);
    let on = face.on;
    let (kind_bg, kind_fg, kind) = match (on, word_synced(face.id)) {
        (false, words) => (
            theme.muted,
            muted.opacity(0.6),
            if words { "lyrics.kind_words" } else { "lyrics.kind_synced" },
        ),
        (true, true) => (primary.opacity(0.12), primary, "lyrics.kind_words"),
        (true, false) => (fg.opacity(0.08), fg.opacity(0.8), "lyrics.kind_synced"),
    };
    let rank = face.rank.map_or("–".to_owned(), |n| n.to_string());
    div()
        .w_full()
        .flex()
        .items_center()
        .gap_2()
        .py(px(10.))
        .pl(px(6.))
        .pr_4()
        .child(
            div().w_6().h_8().flex_none().flex().items_center().justify_center().child(
                widgets::icon("DragDropVerticalIcon").size_4().text_color(muted.opacity(0.5)),
            ),
        )
        .child(
            div()
                .size_6()
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .bg(if on { primary.opacity(0.12) } else { theme.muted })
                .text_size(px(11.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(if on { primary } else { muted.opacity(0.5) })
                .child(rank),
        )
        .child(
            div()
                .min_w_0()
                .flex_1()
                .pl_1()
                .child(
                    div()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_sm()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(if on { fg } else { muted })
                                .child(provider_name(face.id)),
                        )
                        .child(
                            div()
                                .flex_none()
                                .rounded(theme::radius_4xl())
                                .bg(kind_bg)
                                .px(px(6.))
                                .py(px(2.))
                                .text_size(px(10.))
                                .line_height(px(12.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(kind_fg)
                                .child(t(kind).to_uppercase()),
                        ),
                )
                .child(
                    div()
                        .mt(px(2.))
                        .text_xs()
                        .line_height(px(16.5))
                        .text_color(muted.opacity(if on { 1. } else { 0.6 }))
                        .child(t(&format!("lyrics.about.{}", face.id))),
                ),
        )
}

/// The row under the pointer while it is dragged: the same face, lifted. GPUI draws it where the
/// row was taken, so at the row's width it starts right over the row.
struct Ghost {
    face: Face,
    w: Pixels,
}

impl Render for Ghost {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        face_el(&self.face, cx)
            .w(self.w)
            .rounded(theme::radius_lg())
            .border_1()
            .border_color(theme.primary.opacity(0.5))
            .bg(theme::extra(cx).card)
            .shadow_lg()
            .cursor(CursorStyle::ClosedHand)
    }
}

/// Takes a pen's or a finger's drag that starts on a row's grip (D107, SCREENS rule 20): GPUI
/// sends those to `TouchDragEvent` or to the pane's scroll, never to `on_drag`. Anywhere else on
/// the list the drag still scrolls Settings.
fn touch_layer(view: WeakEntity<Settings>) -> impl IntoElement {
    gpui::canvas(
        |bounds, window, _| window.insert_hitbox(bounds, gpui::HitboxBehavior::Normal),
        move |_, hitbox, window, _| {
            let view = view.clone();
            window.on_mouse_event(move |ev: &gpui::TouchDragEvent, phase, window, cx| {
                if !phase.bubble() {
                    return;
                }
                let y = f32::from(ev.position.y);
                let ours = view.upgrade().is_some_and(|v| v.read(cx).touching_source());
                match ev.phase {
                    gpui::TouchPhase::Started => {
                        if window.default_prevented() || !hitbox.is_hovered(window) {
                            return;
                        }
                        let (sx, sy) =
                            (f32::from(ev.start_position.x), f32::from(ev.start_position.y));
                        let Some(id) = view.upgrade().and_then(|v| v.read(cx).source_at(sx, sy))
                        else {
                            return;
                        };
                        window.prevent_default();
                        cx.stop_propagation();
                        let _ = view.update(cx, |s, cx| {
                            s.grab_source(id, true, cx);
                            s.hold_at(y, cx);
                        });
                    }
                    _ if !ours => {}
                    gpui::TouchPhase::Moved => {
                        cx.stop_propagation();
                        let _ = view.update(cx, |s, cx| s.hold_at(y, cx));
                    }
                    gpui::TouchPhase::Ended => {
                        cx.stop_propagation();
                        let _ = view.update(cx, |s, cx| s.let_go(cx));
                    }
                    gpui::TouchPhase::Cancelled => {
                        cx.stop_propagation();
                        let _ = view.update(cx, |s, cx| s.cancel_source(cx));
                    }
                }
            });
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_order_saves_as_the_setting_core_reads() {
        let rows = vec![("lrclib", true), ("limusic", false), ("qq", true)];
        assert_eq!(encode(&rows), "lrclib,-limusic,qq");
        assert_eq!(&provider_order(Some(&encode(&rows)))[..3], &rows[..]);
        assert_eq!(ranks(&rows), vec![Some(1), None, Some(2)]);
        assert_eq!(moved(&rows, 0, 2), vec![("limusic", false), ("qq", true), ("lrclib", true)]);
        assert_eq!(moved(&rows, 2, 0)[0], ("qq", true));
    }

    #[test]
    fn a_held_row_takes_a_neighbours_place_past_its_middle_only() {
        // Three rows, 50 px each, the middle one held.
        let spans = [(0., 50.), (50., 100.), (100., 150.)];
        assert_eq!(slot(&spans, 1, 120.), 1, "over the next row's top half: stays");
        assert_eq!(slot(&spans, 1, 130.), 2, "past its middle: moves down");
        assert_eq!(slot(&spans, 1, 30.), 1, "over the row above's bottom half: stays");
        assert_eq!(slot(&spans, 1, 20.), 0, "past its middle: moves up");
        assert_eq!(slot(&spans, 0, 400.), 2, "below the list: the last place");
        assert_eq!(slot(&spans, 2, -40.), 0, "above it: the first");
    }
}
