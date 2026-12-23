//! The search typeahead (`SearchSuggest.svelte`), under the Search page's field and Home's: what
//! YouTube suggests as you type, walked with the arrow keys.

use std::time::Duration;

use gpui::{
    anchored, deferred, div, prelude::*, px, Anchor, AnyElement, Context, Div, FontWeight,
    MouseButton, Stateful, Task, Window,
};
use gpui_component::input::{Enter, Escape, MoveDown, MoveUp};
use gpui_component::menu::ContextMenuExt as _;
use gpui_component::skeleton::Skeleton;
use gpui_component::ActiveTheme as _;
use innertube::models::browse::SearchSuggestions;
use innertube::BrowseItem;

use super::nav::{self, fetch};
use super::search::suggest_face;
use super::widgets::icon;
use super::{cards, motion};
use crate::i18n::{t, tf};
use crate::theme;

/// What YouTube suggests for `query`, the row the arrow keys are on.
#[derive(Default)]
pub(super) struct Suggest {
    query: String,
    loading: bool,
    found: SearchSuggestions,
    active: Option<usize>,
}

impl Suggest {
    fn len(&self) -> usize {
        self.found.items.len() + self.found.queries.len()
    }
}

/// The panel, open while `open` is `Some`, and the wait before it asks.
#[derive(Default)]
pub(super) struct Typeahead {
    pub(super) open: Option<Suggest>,
    debounce: Option<Task<()>>,
}

impl Typeahead {
    pub(super) fn close(&mut self) {
        self.open = None;
        self.debounce = None;
    }
}

/// A page with a search field and the typeahead under it.
pub(super) trait Host: Sized + 'static {
    fn typeahead(&mut self) -> &mut Typeahead;
    /// A suggested item: a song plays, anything else opens its page.
    fn take_item(&mut self, item: &BrowseItem, cx: &mut Context<Self>);
    /// A completion runs as if it had been typed.
    fn take_query(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>);
    /// "All results": the field's own search.
    fn submit(&mut self, cx: &mut Context<Self>);
}

/// The field's text changed by hand: the typeahead opens from two characters, and asks once
/// typing has paused for 300 ms. Its rows clear as soon as the text moves on, or the old ones
/// read as the answer for the whole wait.
pub(super) fn typed<T: Host>(this: &mut T, query: String, cx: &mut Context<T>) {
    let ta = this.typeahead();
    if query.chars().count() < 2 {
        ta.close();
        return;
    }
    let s = ta.open.get_or_insert_with(Suggest::default);
    if s.query == query {
        return;
    }
    *s = Suggest { query: query.clone(), loading: true, ..Suggest::default() };
    let st = cx.global::<nav::Ui>().state.clone();
    ta.debounce = Some(cx.spawn(async move |this, cx| {
        cx.background_executor().timer(Duration::from_millis(300)).await;
        let want = query.clone();
        let job = async move {
            let client = st.clients.get(innertube::METADATA_CLIENT)?;
            st.it.search_suggestions(client, &query).await.ok()
        };
        let _ = this.update(cx, |_, cx| {
            fetch(cx, job, move |this: &mut T, got, cx| {
                let Some(s) = this.typeahead().open.as_mut().filter(|s| s.query == want) else {
                    return;
                };
                s.loading = false;
                s.found = got.unwrap_or_default();
                cx.notify();
            })
        });
    }));
}

/// The arrow keys walk the panel's rows, items first and then the completions, and wrap.
fn step<T: Host>(this: &mut T, down: bool, cx: &mut Context<T>) -> bool {
    let Some(s) = this.typeahead().open.as_mut().filter(|s| s.len() > 0) else { return false };
    let n = s.len();
    s.active = Some(match (s.active, down) {
        (None, true) => 0,
        (None, false) => n - 1,
        (Some(i), true) => (i + 1) % n,
        (Some(i), false) => (i + n - 1) % n,
    });
    cx.notify();
    true
}

/// The highlighted row, as Enter takes it. False with none, and Enter is the field's search.
fn take_active<T: Host>(this: &mut T, window: &mut Window, cx: &mut Context<T>) -> bool {
    let Some(s) = &this.typeahead().open else { return false };
    let Some(i) = s.active else { return false };
    let items = s.found.items.len();
    if let Some(item) = s.found.items.get(i).cloned() {
        this.take_item(&item, cx);
    } else if let Some(q) = s.found.queries.get(i - items) {
        let text = q.text.clone();
        this.take_query(text, window, cx);
    }
    true
}

/// The field's box, ahead of the field's own bindings while the panel is open: the arrows walk
/// its rows, Enter takes the highlighted one, Escape closes it.
pub(super) fn keys<T: Host>(field: Stateful<Div>, cx: &mut Context<T>) -> Stateful<Div> {
    field
        .capture_action(cx.listener(|this: &mut T, _: &MoveDown, _, cx| {
            if step(this, true, cx) {
                cx.stop_propagation();
            }
        }))
        .capture_action(cx.listener(|this: &mut T, _: &MoveUp, _, cx| {
            if step(this, false, cx) {
                cx.stop_propagation();
            }
        }))
        .capture_action(cx.listener(|this: &mut T, _: &Enter, window, cx| {
            if take_active(this, window, cx) {
                cx.stop_propagation();
            }
        }))
        .capture_action(cx.listener(|this: &mut T, _: &Escape, _, cx| {
            if this.typeahead().open.is_some() {
                this.typeahead().close();
                cx.notify();
                cx.stop_propagation();
            }
        }))
}

/// The panel under the field: a few matching songs, artists and albums, then completions, then
/// "All results". Drawn above the page, `width` wide, from the field's left edge or hanging off
/// its right one (`right`). Rows act on press, before the field's blur could close the panel
/// under them.
pub(super) fn panel<T: Host>(
    s: &Suggest,
    width: f32,
    right: bool,
    cx: &mut Context<T>,
) -> AnyElement {
    let theme = cx.theme();
    let (muted, border, pop, fg) =
        (theme.muted_foreground, theme.border, theme.popover, theme.foreground);
    let (accent, muted_bg) = (theme.accent, theme.muted);
    // `accent` is the accent at a tenth: the web's `bg-accent/60` for the arrow keys' row and
    // `bg-accent/40` under the pointer.
    let active = s.active;
    let lit = move |i: usize, t: f32| accent.opacity(if active == Some(i) { 6. } else { 4. * t });
    let this = cx.entity().downgrade();
    let mut rows: Vec<AnyElement> = Vec::new();
    let items = &s.found.items;
    if s.loading && s.len() == 0 {
        let line = |w: f32, h: f32| Skeleton::new().h(px(h)).w(px(w)).rounded(theme::radius_md());
        rows.extend((0..4).map(|_| {
            div()
                .flex()
                .items_center()
                .gap_3()
                .px_3()
                .py_2()
                .child(Skeleton::new().size_10().rounded(theme::radius_md()))
                .child(div().flex().flex_col().gap_2().child(line(160., 12.)).child(line(96., 10.)))
                .into_any_element()
        }));
    } else if s.len() == 0 {
        rows.push(
            div()
                .px_4()
                .py_3()
                .text_sm()
                .text_color(muted)
                .child(t("common.nothing_quick"))
                .into_any_element(),
        );
    }
    for (i, item) in items.iter().enumerate() {
        let (take, menu_item, this) = (item.clone(), item.clone(), this.clone());
        let (pic, text) = suggest_face(item, cx);
        rows.push(
            motion::hovered(("suggest-item", i), move |h, _, _| {
                let row = div()
                    .id(("suggest-item", i))
                    .flex()
                    .items_center()
                    .gap_3()
                    .px_3()
                    .py_1p5()
                    .cursor_pointer()
                    .bg(lit(i, h.t))
                    .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                        cx.stop_propagation();
                        let _ = this.update(cx, |this, cx| this.take_item(&take, cx));
                    })
                    .child(pic)
                    .child(text);
                // A right-click opens the same menu the cards and rows do (SearchSuggest's
                // hidden `ItemMenu`): the row is too small for its own ⋯.
                h.track(row)
                    .context_menu(move |m, window, cx| cards::item_menu(m, &menu_item, window, cx))
                    .into_any_element()
            })
            .into_any_element(),
        );
    }
    for (j, q) in s.found.queries.iter().enumerate() {
        let i = items.len() + j;
        let (text, this) = (q.text.clone(), this.clone());
        let mark = if q.history { "HistoryIcon" } else { "Search01Icon" };
        let first = j == 0 && !items.is_empty();
        rows.push(
            motion::hovered(("suggest-query", j), move |h, _, _| {
                let label = text.clone();
                let row = div()
                    .id(("suggest-query", j))
                    .flex()
                    .items_center()
                    .gap_3()
                    .px_3()
                    .py_2()
                    .text_sm()
                    .cursor_pointer()
                    .bg(lit(i, h.t))
                    .when(first, |d| d.border_t_1().border_color(border))
                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                        cx.stop_propagation();
                        let text = text.clone();
                        let _ = this.update(cx, |this, cx| this.take_query(text, window, cx));
                    })
                    .child(icon(mark).size_4().text_color(muted))
                    .child(div().min_w_0().truncate().child(label));
                h.track(row).into_any_element()
            })
            .into_any_element(),
        );
    }
    let all = tf("common.all_results_for", &[("query", &s.query)]);
    let footer = motion::hovered("suggest-all", move |h, _, _| {
        let colour = motion::mix(muted, fg, h.t);
        let row = div()
            .id("suggest-all")
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .py_2()
            .border_t_1()
            .border_color(border)
            .bg(muted_bg.opacity(0.3))
            .cursor_pointer()
            .text_xs()
            .font_weight(FontWeight::MEDIUM)
            .text_color(colour)
            .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                cx.stop_propagation();
                let _ = this.update(cx, |this, cx| this.submit(cx));
            })
            .child(icon("Search01Icon").size_3p5().text_color(colour))
            .child(all.clone());
        h.track(row).into_any_element()
    });
    let at = if right { anchored().anchor(Anchor::TopRight) } else { anchored() };
    div()
        .absolute()
        .top_full()
        .when(right, |d| d.right_0())
        .when(!right, |d| d.left_0())
        .child(deferred(
            at.child(
                div()
                    .id("search-suggest")
                    .occlude()
                    .mt_2()
                    .w(px(width))
                    .overflow_hidden()
                    .rounded(theme::radius_xl())
                    .border_1()
                    .border_color(border)
                    .bg(pop)
                    .shadow_xl()
                    // The pointer takes over from the arrow keys, and never arms Enter: a row
                    // left lit on the way back to the field played instead of searching (#334).
                    .on_mouse_move(cx.listener(|this: &mut T, _, _, cx| {
                        if let Some(s) =
                            this.typeahead().open.as_mut().filter(|s| s.active.is_some())
                        {
                            s.active = None;
                            cx.notify();
                        }
                    }))
                    .children(rows)
                    .child(footer),
            ),
        ))
        .into_any_element()
}
