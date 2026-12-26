//! Picking songs on an album or playlist page, among search results or in the queue, to act on them
//! together (`selection.ts`, `TrackSelectButton.svelte`, `TrackSelectionBar.svelte`): the header's
//! toggle, the rows' boxes, and the bar floating over the list of a page that is [`Picking`].

use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;

use gpui::{
    div, prelude::*, px, AnyElement, App, ClickEvent, Context, Div, Entity, FontWeight, Hsla,
    Subscription, WeakEntity, Window,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{ActiveTheme as _, Disableable as _, Icon};
use innertube::SongItem;
use limusic_core::state::RepeatMode;

use super::tracks::Hi;
use super::widgets::*;
use super::{motion, nav};
use crate::i18n::{t, tf};
use crate::theme;

/// Which of a page's songs are picked, by their place in its songs, and the row a Shift-click
/// ranges from. A song leaving the list or coming back moves the places after it.
#[derive(Default)]
pub(super) struct Selection {
    pub keys: BTreeSet<usize>,
    anchor: Option<usize>,
    /// When each row was last ticked or unticked, until its box and tint have faded.
    flips: BTreeMap<usize, Instant>,
}

/// What a row draws of a selection, each 0..1 as it fades: select mode itself, its own tick, and
/// the ticks of the rows above and below it, which it makes one shape with.
#[derive(Clone, Copy, Default)]
pub struct Tick {
    pub shown: f32,
    pub on: f32,
    pub above: f32,
    pub below: f32,
}

/// What a list adds under its last row for the bar, one row of buttons high, so that row can be
/// ticked too.
pub(super) const BAR_ROOM: f32 = 56.;

/// A row's box, and the row's `gap_3` after it.
const BOX: f32 = 16.;
const BOX_GAP: f32 = 12.;

impl Selection {
    /// Tick or untick `key`, or with `range` add every shown row from the anchor to it. Without an
    /// anchor on screen a range ticks `key` alone and makes it the anchor (`toggleTrack`).
    pub fn toggle(&mut self, key: usize, shown: &[usize], range: bool) {
        let Some(to) = shown.iter().position(|&k| k == key) else { return };
        let from = self.anchor.and_then(|a| shown.iter().position(|&k| k == a));
        if let (true, Some(from)) = (range, from) {
            shown[from.min(to)..=from.max(to)].iter().for_each(|&k| self.set(k, true));
            return;
        }
        self.set(key, range || !self.keys.contains(&key));
        self.anchor = Some(key);
    }

    /// Tick or untick one row, its fade turning back from where it is.
    fn set(&mut self, key: usize, on: bool) {
        if on == self.keys.contains(&key) {
            return;
        }
        let ink = self.linear(key);
        let done = motion::HOVER.mul_f32(if on { ink } else { 1. - ink });
        let now = Instant::now();
        self.flips.insert(key, now.checked_sub(done).unwrap_or(now));
        match on {
            true => self.keys.insert(key),
            false => self.keys.remove(&key),
        };
    }

    /// How ticked row `key` looks, 0..1, before the easing.
    fn linear(&self, key: usize) -> f32 {
        let on = self.keys.contains(&key);
        let p = self
            .flips
            .get(&key)
            .map_or(1., |at| (at.elapsed().as_secs_f32() / motion::HOVER.as_secs_f32()).min(1.));
        if on {
            p
        } else {
            1. - p
        }
    }

    /// What row `key` draws, between the rows `above` and `below` it, with select mode `shown`.
    pub fn tick(&self, key: usize, above: Option<usize>, below: Option<usize>, shown: f32) -> Tick {
        let ink = |key: Option<usize>| match key.map_or(0., |k| self.linear(k)) {
            p if p <= 0. || p >= 1. => p,
            p => motion::hover_curve().sample(p),
        };
        Tick { shown, on: ink(Some(key)), above: ink(above), below: ink(below) }
    }

    /// Whether a row is still fading: the view that draws them asks for another frame.
    pub fn fading(&mut self) -> bool {
        self.flips.retain(|_, at| at.elapsed() < motion::HOVER);
        !self.flips.is_empty()
    }

    /// Every shown row, on top of what is ticked already; the first becomes the anchor.
    pub fn select_all(&mut self, shown: &[usize]) {
        shown.iter().for_each(|&k| self.set(k, true));
        self.anchor = shown.first().copied();
    }

    pub fn clear(&mut self) {
        self.keys.clone().into_iter().for_each(|k| self.set(k, false));
        self.anchor = None;
    }

    /// The list changed: `to` says where each old place is now, or that its song is gone.
    pub fn remap(&mut self, to: impl Fn(usize) -> Option<usize>) {
        self.keys = self.keys.iter().filter_map(|&k| to(k)).collect();
        self.flips = self.flips.iter().filter_map(|(&k, &at)| Some((to(k)?, at))).collect();
        self.anchor = self.anchor.and_then(to);
    }

    /// The song at `at` left the list.
    pub fn removed(&mut self, at: usize) {
        self.remap(|k| (k != at).then(|| if k > at { k - 1 } else { k }));
    }

    /// A song came in at `at`.
    pub fn inserted(&mut self, at: usize) {
        self.remap(|k| Some(if k >= at { k + 1 } else { k }));
    }

    /// The songs changed places: `new` says where each old place went.
    pub fn moved(&mut self, new: &[usize]) {
        self.remap(|k| new.get(k).copied());
    }

    /// How many ticked songs the filter hides.
    pub fn hidden(&self, shown: &[usize]) -> usize {
        self.keys.len() - shown.iter().filter(|k| self.keys.contains(k)).count()
    }
}

/// A page whose songs can be picked: what its toggle, its bar and Escape work on.
pub(super) trait Picking: Sized + 'static {
    /// The bar shows, and Escape leaves select mode (`Shell::stop_selecting`).
    fn bar_up(&self) -> bool;
    fn bar_state(&self, cx: &App) -> Bar;
    /// The ticked songs, in the page's order.
    fn picked_songs(&self) -> Vec<SongItem>;
    /// Into or out of select mode. Leaving drops what was ticked.
    fn set_selecting(&mut self, on: bool, cx: &mut Context<Self>);
    fn select_all(&mut self, cx: &mut Context<Self>);
    fn clear_selection(&mut self, cx: &mut Context<Self>);
    /// What the songs play from, for "Playing from", its picture remembered.
    fn source(&self, _: &mut Context<Self>) -> Option<String> {
        None
    }
    /// Remove's first click and its second, where the page offers it ([`Bar::remove`]).
    fn confirm_remove(&mut self, _: &mut Context<Self>) {}
    fn remove_selected(&mut self, _: &mut Context<Self>) {}

    /// Play next or Add to queue, the ticked songs only: never the rest of the list after them.
    fn queue_selected(&mut self, next: bool, cx: &mut Context<Self>) {
        let from = self.source(cx);
        nav::enqueue(cx, self.picked_songs(), next, from, None);
    }

    fn add_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        super::picker::open_many(self.picked_songs(), false, window, cx);
    }

    /// Only the ticked songs, on repeat (#369): repeat goes on first, or autoplay would append a
    /// radio to the short queue before they play; the hand-queued songs go too, or `play_tracks`
    /// carries them into the loop. Done with the rows then: the player is what matters.
    fn loop_selected(&mut self, cx: &mut Context<Self>) {
        let songs = self.picked_songs();
        if songs.is_empty() {
            return;
        }
        let from = self.source(cx);
        nav::open_player(cx);
        nav::run(cx, move |st| {
            Box::pin(async move {
                st.set_repeat(RepeatMode::All).await;
                st.clear_queued().await;
                st.play_tracks(songs, Some(0), None, from, false, None, None).await;
            })
        });
        self.set_selecting(false, cx);
    }
}

/// What a click on a song does: nothing here (it plays), or a tick, `true` for the range from the
/// last one. Ctrl (⌘ on a Mac) or Shift starts select mode, so it need not be on first.
pub(super) fn ticks(ev: &ClickEvent, selecting: bool, cx: &App) -> Option<bool> {
    let m = ev.modifiers();
    (selecting || m.shift || m.secondary(cx)).then_some(m.shift)
}

/// The header's toggle (`TrackSelectButton`): lit while the page is in select mode, off on a page
/// with no songs.
pub(super) fn toggle_button<P: Picking>(
    id: &'static str,
    on: bool,
    off: bool,
    page: WeakEntity<P>,
    cx: &App,
) -> Button {
    let theme = cx.theme();
    let color = if on { theme.primary } else { theme.muted_foreground };
    let label = t(if on { "selection.exit" } else { "selection.enter" });
    icon_button(id, "CursorMagicSelection04Icon", 20., label, color, cx, move |_, _, cx| {
        let _ = page.update(cx, |page, cx| page.set_selecting(!on, cx));
    })
    .disabled(off)
    .when(off, |b| b.cursor_default())
}

/// What the bar shows, read off the page.
#[derive(Clone)]
pub(super) struct Bar {
    pub count: usize,
    pub hidden: usize,
    /// What Select all offers; none when every shown row is ticked already.
    pub all: Option<usize>,
    /// Select all is fetching the rest of the list first.
    pub walking: bool,
    /// An action is under way: the rest wait.
    pub busy: bool,
    /// Remove is there (your playlist, Liked Music), and whether it waits for its second click.
    pub remove: Option<bool>,
}

/// How far each part of the bar has come, 0..1: the bar itself, the actions a first tick brings,
/// Remove turning into its question, Select all, and the count's own fade.
struct Flow {
    shown: f32,
    acts: f32,
    armed: f32,
    all: f32,
    status: f32,
    /// The last count above none: what Remove asks about while it folds away.
    asked: usize,
}

/// Buttons in a row, each with its width, opening from nothing (`t` 0..1) while the row makes room.
/// Each comes up as the room reaches it, so none is seen cut in half. `end`: from the right.
pub(super) fn unfold(items: Vec<(f32, AnyElement)>, gap: f32, end: bool, t: f32) -> Option<Div> {
    if t <= 0. {
        return None;
    }
    let row = div().flex().items_center().gap(px(gap));
    if t >= 1. {
        return Some(row.min_w_0().children(items.into_iter().map(|(_, el)| el)));
    }
    let full = items.iter().map(|(w, _)| w + gap).sum::<f32>() - gap;
    let mut x = 0.;
    let items = items.into_iter().map(|(w, el)| {
        let open = if end { x + w - full * (1. - t) } else { full * t - x };
        x += w + gap;
        let seen = (open / w).clamp(0., 1.);
        div().flex_none().opacity(seen * seen).child(el)
    });
    let row = row.children(items.collect::<Vec<_>>());
    Some(row.when(end, |d| d.justify_end()).flex_none().w(px(full * t)).overflow_hidden())
}

/// Remove on a selection: an icon beside the others, then, `armed`, the question in red, grown out
/// of it: the fill comes up, the icon leads and the words open after it. A second click confirms,
/// since a bulk removal cannot be undone. `side`: the icon's own box.
#[allow(clippy::too_many_arguments)]
pub(super) fn remove_button(
    id: &'static str,
    side: f32,
    armed: f32,
    count: usize,
    label: String,
    off: bool,
    window: &Window,
    cx: &App,
    on_click: impl Fn(&mut App) + 'static,
) -> Div {
    let theme = cx.theme();
    let ask = tf("selection.remove_confirm", &[("count", &count.to_string())]);
    let (pad, gap, icon_px) = (12., 6., 16.);
    let words = text_width(&ask, 14., FontWeight::MEDIUM, window, cx).ceil() + 1.;
    let full = pad + icon_px + gap + words + pad + 2.;
    let ink = motion::mix(theme.foreground, theme.danger, armed);
    let face = div()
        .size_full()
        .flex()
        .items_center()
        .gap(px(gap))
        .pl(px(motion::lerp((side - icon_px) / 2., pad, armed)))
        .pr(px(pad * armed))
        .child(Icon::new(Hi("PlayListRemoveIcon")).size(px(icon_px)).flex_none())
        .when(armed > 0., |d| {
            // Cut by the pill while it opens; with its dots only in a column too narrow for it.
            let words =
                div().min_w_0().overflow_hidden().whitespace_nowrap().opacity(armed).child(ask);
            d.child(
                words.text_sm().font_weight(FontWeight::MEDIUM).when(armed >= 1., |d| d.truncate()),
            )
        });
    div()
        .flex_shrink(1.)
        .w(px(motion::lerp(side, full, armed)))
        .min_w(px(side))
        .h(px(side))
        .rounded(theme::radius_4xl())
        // The kit's `.danger()` fill, under the button so it can come up.
        .bg(theme.danger.opacity(0.2 * armed))
        .child(
            button(id)
                .custom(danger_icon(ink, cx))
                .size_full()
                .p_0()
                .when(armed <= 0.5, |b| b.tooltip(label))
                .disabled(off)
                .when(off, |b| b.cursor_default())
                .child(face)
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    on_click(cx)
                }),
        )
}

/// The bar floating over the list (`TrackSelectionBar`): the count, the actions on the ticked
/// songs, Select all, Clear and leave. Each opens and folds in place as the ticks call for it.
fn bar<P: Picking>(bar: Bar, flow: Flow, page: WeakEntity<P>, window: &Window, cx: &App) -> Div {
    let theme = cx.theme();
    let (fg, muted, border) = (theme.foreground, theme.muted_foreground, theme.border);
    // Solid, whatever the theme: rows scroll under it (D47).
    let fill = Hsla { a: 1., ..theme::extra(cx).card };
    let guest = super::together::model(cx).read(cx).is_guest();
    let blocked = bar.busy || bar.walking;
    let rule = || div().mx_1().h_5().w(px(1.)).flex_none().bg(border);
    const SIDE: f32 = 36.;
    let act = |id: &'static str,
               name: &'static str,
               label: &str,
               f: fn(&mut P, &mut Window, &mut Context<P>)| {
        let page = page.clone();
        icon_button(id, name, 16., label.to_owned(), fg, cx, move |_, window, cx| {
            let _ = page.update(cx, |page, cx| f(page, window, cx));
        })
        .size(px(SIDE))
        .disabled(blocked)
        .when(blocked, |b| b.cursor_default())
    };
    let text =
        |id: &'static str, label: String| button(id).custom(ghost(fg, cx)).label(label).px_3();
    let wide = |label: &str| text_width(label, 14., FontWeight::MEDIUM, window, cx).ceil();
    let (hint, count) = (
        t("selection.hint"),
        // The last one while it folds back into the hint.
        tf("selection.count", &[("count", &flow.asked.to_string())]),
    );
    let hidden = (bar.hidden > 0).then(|| {
        let hidden = tf("selection.hidden", &[("count", &bar.hidden.to_string())]);
        format!("\u{a0}\u{b7} {hidden}")
    });
    // The hint is wider than a count: the bar goes from one to the other, never at once.
    let counted = wide(&count) + hidden.as_deref().map_or(0., wide);
    let room = motion::lerp(wide(&hint), counted, flow.acts) + 17.;
    let status = div().flex().px_2().text_sm().whitespace_nowrap().opacity(flow.status);
    let status = match bar.count {
        0 => status.text_color(muted).child(hint),
        _ => status
            .child(div().font_weight(FontWeight::MEDIUM).child(count))
            .children(hidden.map(|h| div().text_color(muted).child(h))),
    };
    let moving = flow.acts > 0. && flow.acts < 1.;
    let status = status.when(moving, |d| d.flex_none().w(px(room)).overflow_hidden());
    let remove = bar.remove.map(|armed| {
        let page = page.clone();
        remove_button(
            "select-remove",
            SIDE,
            flow.armed,
            flow.asked,
            t("selection.remove"),
            blocked,
            window,
            cx,
            move |cx| {
                let _ = page.update(cx, |p, cx| match armed {
                    true => p.remove_selected(cx),
                    false => p.confirm_remove(cx),
                });
            },
        )
    });
    let mut acts = vec![
        (9., rule().into_any_element()),
        (
            SIDE,
            act("select-next", "ArrowUpNarrowWideIcon", &t("player.play_next"), |p, _, cx| {
                p.queue_selected(true, cx)
            })
            .into_any_element(),
        ),
        (
            SIDE,
            act(
                "select-queue",
                "ArrowDownWideNarrowIcon",
                &t("player.add_to_queue"),
                |p, _, cx| p.queue_selected(false, cx),
            )
            .into_any_element(),
        ),
        (
            SIDE,
            act("select-add", "PlayListAddIcon", &t("player.add_to_playlist"), |p, window, cx| {
                p.add_selected(window, cx)
            })
            .into_any_element(),
        ),
    ];
    acts.extend(remove.map(|remove| (SIDE, remove.into_any_element())));
    // A guest cannot replace the room's queue, only add to it.
    if !guest {
        let repeat =
            act("select-repeat", "RepeatIcon", &t("selection.play_on_repeat"), |p, _, cx| {
                p.loop_selected(cx)
            });
        acts.push((SIDE, repeat.into_any_element()));
    }
    let all = {
        let (page, n) = (page.clone(), bar.all.unwrap_or_default());
        let label = match bar.walking {
            true => t("common.loading"),
            false => tf("selection.select_all", &[("count", &n.to_string())]),
        };
        let (w, off) = (wide(&label) + 24., n == 0 || bar.walking);
        let all = text("select-all", label).disabled(off).when(off, |b| b.cursor_default());
        let all = all.on_click(move |_, _, cx| {
            let _ = page.update(cx, |p, cx| p.select_all(cx));
        });
        unfold(vec![(w, all.into_any_element())], 0., false, flow.all)
    };
    let clear = {
        let (page, label) = (page.clone(), t("selection.clear"));
        let w = wide(&label) + 24.;
        let clear = text("select-clear", label).on_click(move |_, _, cx| {
            let _ = page.update(cx, |p, cx| p.clear_selection(cx));
        });
        unfold(vec![(w, clear.into_any_element())], 0., false, flow.acts)
    };
    let row = div()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_center()
        .gap_1()
        .child(status)
        .children(unfold(acts, 4., false, flow.acts).map(|d| {
            // Narrow, they wrap among themselves.
            d.when(flow.acts >= 1., |d| d.max_w_full().flex_wrap().justify_center())
        }))
        .child(rule())
        .children(all)
        .children(clear)
        .child(
            icon_button("select-exit", "Cancel01Icon", 16., t("selection.exit"), fg, cx, {
                let page = page.clone();
                move |_, _, cx| {
                    let _ = page.update(cx, |p, cx| p.set_selecting(false, cx));
                }
            })
            .size(px(SIDE)),
        );
    // Centred by a flex row, not a half-width shift: a half pixel blurs the text (#75). It rises
    // 16px as it fades in, the web's `fly`.
    div()
        .absolute()
        .left_0()
        .right_0()
        // Above the player bar's card when it is up (D72).
        .bottom(px(16. + super::foot(cx) - 16. * (1. - flow.shown)))
        .px_4()
        .flex()
        .justify_center()
        .opacity(flow.shown)
        .child(
            div()
                .id("select-bar")
                // Clicks and the wheel stay with the bar, never the row under it.
                .occlude()
                .max_w(px(704.))
                .rounded(theme::radius_2xl())
                .border_1()
                .border_color(border)
                .bg(fill)
                .shadow_lg()
                .p_2()
                .text_color(fg)
                .child(row),
        )
}

/// The room a page's rows and its column header open in front for the box, `shown` 0..1. It takes
/// the row's gap back, so at 0 nothing has moved.
pub(super) fn box_slot(shown: f32) -> Div {
    let w = px((BOX + BOX_GAP) * shown);
    div().flex_none().w(w).mr(px(-BOX_GAP)).overflow_hidden().opacity(shown)
}

/// The row's box in select mode (shadcn's `Checkbox`), `on` 0..1: the primary comes up in it and
/// the tick is drawn across, left to right.
pub(super) fn check(on: f32, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let rest = if theme.is_dark() { theme.input.opacity(0.3) } else { theme.transparent };
    let square = || div().absolute().inset_0().rounded(theme::radius_md());
    div()
        .relative()
        .flex_none()
        .size(px(BOX))
        // Two layers, one giving way to the other: a colour mixed between them turns through the
        // hues in between.
        .when(on < 1., |d| {
            let empty = square().border_1().border_color(theme.input).bg(rest);
            d.child(empty.opacity(1. - on))
        })
        .when(on > 0., |d| {
            let mark = icon("Tick02Icon").size(px(14.)).text_color(theme.primary_foreground);
            let mark = div().absolute().top(px(1.)).left(px(1.)).h(px(14.)).child(mark);
            d.child(square().bg(theme.primary).opacity(on))
                .child(mark.w(px(14. * on)).overflow_hidden())
        })
        .into_any_element()
}

/// The page's bar as its own view, drawn by the shell above the hover layer: in the page, the lit
/// copy of a row under it covered it. It follows the page, which it reads in `render`.
pub(super) struct SelectBar<P> {
    page: WeakEntity<P>,
    /// What it last said while it was up, and the last count and offer worth reading: what folds
    /// away keeps its words until it is gone.
    last: Option<Bar>,
    count: usize,
    offer: usize,
    _sub: Subscription,
}

impl<P: Picking> SelectBar<P> {
    pub fn new(page: &Entity<P>, cx: &mut Context<Self>) -> Self {
        let _sub = cx.observe(page, |_, _, cx| cx.notify());
        SelectBar { page: page.downgrade(), last: None, count: 0, offer: 0, _sub }
    }
}

impl<P: Picking> Render for SelectBar<P> {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(page) = self.page.upgrade() else { return div() };
        let up = page.read(cx).bar_up();
        // One set per page: a page opened after one in select mode has no bar to fade out.
        let (me, dur, ease) = (cx.entity_id(), motion::normal(cx), motion::enter(cx));
        let id = |part: &str| gpui::SharedString::from(format!("select-bar-{part}-{me}"));
        // Rising in or sinking away, the web's `fly` (220 ms).
        let shown = motion::follow(id("up"), up, dur, ease.clone(), true, window, cx);
        if shown <= 0. {
            return div();
        }
        if up || self.last.is_none() {
            self.last = Some(page.read(cx).bar_state(cx));
        }
        let Some(mut state) = self.last.clone() else { return div() };
        let (some, armed, more) =
            (state.count > 0, state.remove == Some(true), state.all.is_some());
        let mut part = |name, on| motion::follow(id(name), on, dur, ease.clone(), true, window, cx);
        let (acts, armed, all) = (part("acts", some), part("armed", armed), part("all", more));
        let status = motion::arrive(id("status"), some, dur, &ease, window, cx);
        if some {
            self.count = state.count;
        }
        let flow = Flow { shown, acts, armed, all, status, asked: self.count };
        self.offer = state.all.unwrap_or(self.offer);
        state.all = Some(self.offer);
        bar(state, flow, self.page.clone(), window, cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(s: &Selection) -> Vec<usize> {
        s.keys.iter().copied().collect()
    }

    #[test]
    fn a_click_toggles_and_shift_ranges_over_the_shown_rows() {
        let shown = [0, 2, 3, 5, 8];
        let mut s = Selection::default();
        s.toggle(2, &shown, false);
        s.toggle(8, &shown, true);
        // 4 and 6 are filtered out, so the range skips them.
        assert_eq!(keys(&s), [2, 3, 5, 8]);
        s.toggle(3, &shown, false);
        assert_eq!(keys(&s), [2, 5, 8]);
        // A hidden row cannot be toggled.
        s.toggle(4, &shown, false);
        assert_eq!(keys(&s), [2, 5, 8]);
    }

    #[test]
    fn a_range_without_an_anchor_on_screen_ticks_one_row() {
        let mut s = Selection::default();
        s.toggle(1, &[1, 2, 3], false);
        s.toggle(3, &[2, 3], true);
        assert_eq!(keys(&s), [1, 3]);
        // The range from 3 reaches back to 2, keeping 1.
        s.toggle(2, &[2, 3], true);
        assert_eq!(keys(&s), [1, 2, 3]);
    }

    #[test]
    fn removing_and_restoring_a_row_moves_the_keys_after_it() {
        let mut s = Selection::default();
        for k in [1, 3, 5] {
            s.toggle(k, &[0, 1, 2, 3, 4, 5], false);
        }
        s.removed(3);
        assert_eq!(keys(&s), [1, 4]);
        s.inserted(3);
        assert_eq!(keys(&s), [1, 5]);
        assert_eq!(s.hidden(&[0, 1]), 1);
        // The song at 5 goes to the top: every place above it is one further down.
        s.moved(&[1, 2, 3, 4, 5, 0]);
        assert_eq!(keys(&s), [0, 2]);
    }
}
