//! Picking songs on an album or playlist page to act on them together (`selection.ts`,
//! `TrackSelectButton.svelte`, `TrackSelectionBar.svelte`): the header's toggle, the rows' boxes,
//! and the bar floating over the list.

use std::collections::BTreeSet;

use gpui::{
    div, prelude::*, px, AnyElement, App, Context, Div, Entity, FontWeight, Hsla, Subscription,
    WeakEntity, Window,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{ActiveTheme as _, Disableable as _};

use super::detail::DetailPage;
use super::motion;
use super::widgets::*;
use crate::i18n::{t, tf};
use crate::theme;

/// Which of a page's songs are picked, by their place in its songs, and the row a Shift-click
/// ranges from. A song leaving the list or coming back moves the places after it.
#[derive(Default)]
pub(super) struct Selection {
    pub keys: BTreeSet<usize>,
    anchor: Option<usize>,
}

impl Selection {
    /// Tick or untick `key`, or with `range` add every shown row from the anchor to it. Without an
    /// anchor on screen a range ticks `key` alone and makes it the anchor (`toggleTrack`).
    pub fn toggle(&mut self, key: usize, shown: &[usize], range: bool) {
        let Some(to) = shown.iter().position(|&k| k == key) else { return };
        let from = self.anchor.and_then(|a| shown.iter().position(|&k| k == a));
        if let (true, Some(from)) = (range, from) {
            self.keys.extend(&shown[from.min(to)..=from.max(to)]);
            return;
        }
        if range || !self.keys.remove(&key) {
            self.keys.insert(key);
        }
        self.anchor = Some(key);
    }

    /// Every shown row, on top of what is ticked already; the first becomes the anchor.
    pub fn select_all(&mut self, shown: &[usize]) {
        self.keys.extend(shown);
        self.anchor = shown.first().copied();
    }

    pub fn clear(&mut self) {
        *self = Selection::default();
    }

    /// The song at `at` left the list.
    pub fn removed(&mut self, at: usize) {
        let shift = |k: usize| (k != at).then(|| if k > at { k - 1 } else { k });
        self.keys = self.keys.iter().filter_map(|&k| shift(k)).collect();
        self.anchor = self.anchor.and_then(shift);
    }

    /// A song came in at `at`.
    pub fn inserted(&mut self, at: usize) {
        let shift = |k: usize| if k >= at { k + 1 } else { k };
        self.keys = self.keys.iter().map(|&k| shift(k)).collect();
        self.anchor = self.anchor.map(shift);
    }

    /// The songs changed places: `new` says where each old place went.
    pub fn moved(&mut self, new: &[usize]) {
        let to = |k: usize| new.get(k).copied();
        self.keys = self.keys.iter().filter_map(|&k| to(k)).collect();
        self.anchor = self.anchor.and_then(to);
    }

    /// How many ticked songs the filter hides.
    pub fn hidden(&self, shown: &[usize]) -> usize {
        self.keys.len() - shown.iter().filter(|k| self.keys.contains(k)).count()
    }
}

/// The header's toggle (`TrackSelectButton`): lit while the page is in select mode, off on a page
/// with no songs.
pub(super) fn toggle_button(
    id: &'static str,
    on: bool,
    off: bool,
    page: WeakEntity<DetailPage>,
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

/// The bar floating over the list (`TrackSelectionBar`), `shown` 0..1 as it rises in: the count,
/// the actions on the ticked songs, Select all, Clear and leave.
pub(super) fn bar(bar: Bar, shown: f32, page: WeakEntity<DetailPage>, cx: &App) -> Div {
    let theme = cx.theme();
    let (fg, muted, border) = (theme.foreground, theme.muted_foreground, theme.border);
    // Solid, whatever the theme: rows scroll under it (D47).
    let fill = Hsla { a: 1., ..theme::extra(cx).card };
    let guest = super::together::model(cx).read(cx).is_guest();
    let blocked = bar.busy || bar.walking;
    let rule = || div().mx_1().h_5().w(px(1.)).flex_none().bg(border);
    let act = |id: &'static str,
               name: &'static str,
               label: &str,
               f: fn(&mut DetailPage, &mut Window, &mut gpui::Context<DetailPage>)| {
        let page = page.clone();
        icon_button(id, name, 16., label.to_owned(), fg, cx, move |_, window, cx| {
            let _ = page.update(cx, |page, cx| f(page, window, cx));
        })
        .size(px(36.))
        .disabled(blocked)
        .when(blocked, |b| b.cursor_default())
    };
    let text =
        |id: &'static str, label: String| button(id).custom(ghost(fg, cx)).label(label).px_3();
    let status = div().px_2().text_sm().whitespace_nowrap().map(|d| match bar.count {
        0 => d.text_color(muted).child(t("selection.hint")),
        n => d
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .child(tf("selection.count", &[("count", &n.to_string())])),
            )
            .when(bar.hidden > 0, |d| {
                let hidden = tf("selection.hidden", &[("count", &bar.hidden.to_string())]);
                d.child(div().text_color(muted).child(format!("\u{a0}\u{b7} {hidden}")))
            }),
    });
    let mut row = div().flex().flex_wrap().items_center().justify_center().gap_1().child(status);
    if bar.count > 0 {
        row = row
            .child(rule())
            .child(act(
                "select-next",
                "ArrowUpNarrowWideIcon",
                &t("player.play_next"),
                |p, _, cx| p.queue_selected(true, cx),
            ))
            .child(act(
                "select-queue",
                "ArrowDownWideNarrowIcon",
                &t("player.add_to_queue"),
                |p, _, cx| p.queue_selected(false, cx),
            ))
            .child(act(
                "select-add",
                "PlayListAddIcon",
                &t("player.add_to_playlist"),
                |p, window, cx| p.add_selected(window, cx),
            ));
        match bar.remove {
            // Second click confirms: a bulk removal cannot be undone, and it sits by Clear.
            Some(true) => {
                let page = page.clone();
                row = row.child(
                    button("select-remove")
                        .danger()
                        .px_3()
                        .label(tf("selection.remove_confirm", &[("count", &bar.count.to_string())]))
                        .disabled(blocked)
                        .on_click(move |_, _, cx| {
                            let _ = page.update(cx, |p, cx| p.remove_selected(cx));
                        }),
                );
            }
            Some(false) => {
                let remove = act(
                    "select-remove",
                    "PlayListRemoveIcon",
                    &t("selection.remove"),
                    |p, _, cx| p.confirm_remove(cx),
                );
                row = row.child(remove.custom(super::widgets::danger_icon(fg, cx)))
            }
            None => {}
        }
        // A guest cannot replace the room's queue, only add to it.
        if !guest {
            row = row.child(act(
                "select-repeat",
                "RepeatIcon",
                &t("selection.play_on_repeat"),
                |p, _, cx| p.loop_selected(cx),
            ));
        }
    }
    row = row.child(rule());
    if let Some(n) = bar.all {
        let page = page.clone();
        let label = match bar.walking {
            true => t("common.loading"),
            false => tf("selection.select_all", &[("count", &n.to_string())]),
        };
        let off = n == 0 || bar.walking;
        row = row.child(
            text("select-all", label).disabled(off).when(off, |b| b.cursor_default()).on_click(
                move |_, _, cx| {
                    let _ = page.update(cx, |p, cx| p.select_all(cx));
                },
            ),
        );
    }
    if bar.count > 0 {
        let page = page.clone();
        row = row.child(text("select-clear", t("selection.clear")).on_click(move |_, _, cx| {
            let _ = page.update(cx, |p, cx| p.clear_selection(cx));
        }));
    }
    row = row.child(
        icon_button("select-exit", "Cancel01Icon", 16., t("selection.exit"), fg, cx, {
            let page = page.clone();
            move |_, _, cx| {
                let _ = page.update(cx, |p, cx| p.set_selecting(false, cx));
            }
        })
        .size(px(36.)),
    );
    // Centred by a flex row, not a half-width shift: a half pixel blurs the text (#75). It rises
    // 16px as it fades in, the web's `fly`.
    div()
        .absolute()
        .left_0()
        .right_0()
        // Above the player bar's card when it is up (D72).
        .bottom(px(16. + super::foot(cx) - 16. * (1. - shown)))
        .px_4()
        .flex()
        .justify_center()
        .opacity(shown)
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

/// The row's box in select mode (shadcn's `Checkbox`): the primary with a tick when on.
pub(super) fn check(on: bool, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let off = if theme.is_dark() { theme.input.opacity(0.3) } else { theme.transparent };
    div()
        .flex_none()
        .size_4()
        .rounded(theme::radius_md())
        .border_1()
        .border_color(if on { theme.primary } else { theme.input })
        .bg(if on { theme.primary } else { off })
        .flex()
        .items_center()
        .justify_center()
        .when(on, |d| {
            d.child(icon("Tick02Icon").size(px(14.)).text_color(theme.primary_foreground))
        })
        .into_any_element()
}

/// The page's bar as its own view, drawn by the shell above the hover layer: in the page, the lit
/// copy of a row under it covered it. It follows the page, which it reads in `render`.
pub struct SelectBar {
    page: WeakEntity<DetailPage>,
    _sub: Subscription,
}

impl SelectBar {
    pub(super) fn new(page: &Entity<DetailPage>, cx: &mut Context<Self>) -> Self {
        let _sub = cx.observe(page, |_, _, cx| cx.notify());
        SelectBar { page: page.downgrade(), _sub }
    }
}

impl Render for SelectBar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(page) = self.page.upgrade() else { return div() };
        let on = page.read(cx).bar_up();
        // Rising in or sinking away, the web's `fly` (220 ms). One per page: a page opened after
        // one in select mode has no bar to fade out.
        let id = gpui::SharedString::from(format!("select-bar-{}", cx.entity_id()));
        let shown = motion::follow(id, on, motion::normal(cx), motion::enter(cx), true, window, cx);
        if shown <= 0. {
            return div();
        }
        let state = page.read(cx).bar_state(cx);
        bar(state, shown, self.page.clone(), cx)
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
