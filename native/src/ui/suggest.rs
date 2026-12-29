//! The search typeahead (`SearchSuggest.svelte`), under every search field (the Search page's, Home's
//! and the titlebar's): what YouTube suggests as you type, walked with the arrow keys. A pasted link
//! turns the panel into one row that opens it, or a row for each thing to do with it (D153).

use std::time::Duration;

use gpui::{
    anchored, deferred, div, prelude::*, px, Anchor, AnyElement, Context, DismissEvent, Div,
    Entity, Focusable as _, FontWeight, MouseButton, Stateful, Subscription, Task, Window,
};
use gpui_component::input::{Enter, Escape, InputState, MoveDown, MoveUp};
use gpui_component::menu::{ContextMenuExt as _, PopupMenu};
use gpui_component::skeleton::Skeleton;
use gpui_component::ActiveTheme as _;
use innertube::models::browse::SearchSuggestions;
use innertube::BrowseItem;

use super::nav::{self, fetch};
use super::palette::{self, how_face, open_link, How, Offer};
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

/// The panel, open while there are suggestions or a link to show, and the wait before it asks.
#[derive(Default)]
pub(super) struct Typeahead {
    open: Option<Suggest>,
    debounce: Option<Task<()>>,
    item_menu_dismissal: Option<Subscription>,
    /// The link the panel offers in place of suggestions: the field's text, or the clipboard's.
    link: Option<Offer>,
    /// Which of the link's rows Enter takes.
    link_at: usize,
}

impl Typeahead {
    pub(super) fn close(&mut self) {
        *self = Self::default();
    }

    pub(super) fn menu_is_open(&self) -> bool {
        self.item_menu_dismissal.is_some()
    }

    pub(super) fn dismiss_on_blur(&mut self) -> bool {
        if self.is_open() && !self.menu_is_open() {
            self.close();
            true
        } else {
            false
        }
    }

    /// What `query` completes to, where the panel already holds the answer.
    pub(super) fn completions(&self, query: &str) -> Option<Vec<String>> {
        let s = self.open.as_ref().filter(|s| !s.loading && s.query == query)?;
        Some(s.found.queries.iter().map(|q| q.text.clone()).collect())
    }

    pub(super) fn is_open(&self) -> bool {
        self.open.is_some() || self.link.is_some()
    }
}

/// A page with a search field and the typeahead under it.
pub(super) trait Host: Sized + 'static {
    fn typeahead(&mut self) -> &mut Typeahead;
    fn field(&self) -> &Entity<InputState>;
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
    let link = Offer::typed(&query, cx);
    let ta = this.typeahead();
    if link.is_some() {
        *ta = Typeahead { link, ..Typeahead::default() };
        return;
    }
    ta.link = None;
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

/// The user came to the field: the clipboard is read only now, it is theirs, and only a link on it
/// is ever shown. A link left in the field is offered afresh: a queue may have started since.
pub(super) fn focused<T: Host>(this: &mut T, cx: &mut Context<T>) {
    let text = this.field().read(cx).value();
    let text = text.trim();
    let link = if text.is_empty() { Offer::copied(cx) } else { Offer::typed(text, cx) };
    if link.is_some() {
        *this.typeahead() = Typeahead { link, ..Typeahead::default() };
        cx.notify();
    }
}

/// Do what row `k` says with the offered link and empty the field.
fn open<T: Host>(this: &mut T, k: usize, window: &mut Window, cx: &mut Context<T>) {
    let Some(Offer { link, hows, .. }) = this.typeahead().link.take() else { return };
    this.field().clone().update(cx, |i, cx| i.set_value("", window, cx));
    cx.notify();
    open_link(link, hows[k], window, cx);
}

/// The arrow keys walk the panel's rows, items first and then the completions, and wrap.
fn step<T: Host>(this: &mut T, down: bool, cx: &mut Context<T>) -> bool {
    let ta = this.typeahead();
    if let Some(link) = &ta.link {
        ta.link_at = palette::step(ta.link_at, link.hows.len(), down);
        cx.notify();
        return true;
    }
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
    if !this.field().read(cx).focus_handle(cx).is_focused(window) {
        return false;
    }
    let (link, at) = (this.typeahead().link.is_some(), this.typeahead().link_at);
    if link {
        open(this, at, window, cx);
        return true;
    }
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
            if this.typeahead().is_open() {
                this.typeahead().close();
                cx.notify();
                cx.stop_propagation();
            }
        }))
}

/// The panel under the field, while there is something to show: a link's rows, or a few matching
/// songs, artists and albums, then completions, then "All results". Drawn above the page, `width`
/// wide, from the field's left edge or hanging off its right one (`right`). Rows act on press,
/// before the field's blur could close the panel under them.
pub(super) fn panel<T: Host>(
    ta: &Typeahead,
    width: f32,
    right: bool,
    cx: &mut Context<T>,
) -> Option<AnyElement> {
    let rows = match (&ta.link, &ta.open) {
        (Some(offer), _) => link_rows(offer, ta.link_at, cx),
        (None, Some(s)) => suggested(s, cx),
        (None, None) => return None,
    };
    let theme = cx.theme();
    let (border, pop) = (theme.border, theme.popover);
    let at = if right { anchored().anchor(Anchor::TopRight) } else { anchored() };
    Some(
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
                        .children(rows),
                ),
            ))
            .into_any_element(),
    )
}

/// A link's rows: the one that opens it, or what it is over a row for each thing to do with it. The
/// first is lit from the start, as Enter takes it, and the pointer lights the one it moves over.
fn link_rows<T: Host>(offer: &Offer, at: usize, cx: &mut Context<T>) -> Vec<AnyElement> {
    let theme = cx.theme();
    let (fg, muted, border, accent) =
        (theme.foreground, theme.muted_foreground, theme.border, theme.accent);
    let row = || div().flex().items_center().gap_3().px_3().py_2();
    let heading = (offer.hows.len() > 1).then(|| {
        row().border_b_1().border_color(border).children(offer.face(36., cx)).into_any_element()
    });
    let rows = offer.hows.iter().enumerate().map(|(k, &how)| {
        let on = k == at;
        let face = match how {
            How::Open => offer.face(36., cx).into(),
            _ => how_face(how, 36., if on { fg } else { muted }, cx),
        };
        row()
            .id(("suggest-link", k))
            .text_sm()
            .cursor_pointer()
            .when(on, |d| d.bg(accent.opacity(6.)))
            .on_mouse_move(cx.listener(move |this: &mut T, _, _, cx| {
                if this.typeahead().link_at != k {
                    this.typeahead().link_at = k;
                    cx.notify();
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this: &mut T, _, window, cx| {
                    cx.stop_propagation();
                    open(this, k, window, cx);
                }),
            )
            .children(face)
            .into_any_element()
    });
    heading.into_iter().chain(rows).collect()
}

/// Keep the suggestion row mounted while its menu has focus.
fn watch_item_menu<T: Host>(
    host: &mut T,
    menu: &Entity<PopupMenu>,
    window: &Window,
    cx: &mut Context<T>,
) {
    let dismissal = cx.subscribe_in(menu, window, |host, _, _: &DismissEvent, window, cx| {
        let field_focused = host.field().read(cx).focus_handle(cx).is_focused(window);
        let typeahead = host.typeahead();
        typeahead.item_menu_dismissal = None;

        if !field_focused {
            typeahead.dismiss_on_blur();
        }

        cx.notify();
    });

    host.typeahead().item_menu_dismissal = Some(dismissal);
    cx.notify();
}

/// What YouTube suggests, as the panel's rows.
fn suggested<T: Host>(s: &Suggest, cx: &mut Context<T>) -> Vec<AnyElement> {
    let theme = cx.theme();
    let (muted, border, fg) = (theme.muted_foreground, theme.border, theme.foreground);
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
        let take = item.clone();
        let menu_item = item.clone();
        let this = this.clone();
        let menu_host = this.clone();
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
                    .context_menu(move |menu, window, cx| {
                        let menu_entity = cx.entity();
                        let _ = menu_host.update(cx, |host, cx| {
                            watch_item_menu(host, &menu_entity, window, cx);
                        });

                        cards::item_menu(menu, &menu_item, window, cx)
                    })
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
    rows.push(footer.into_any_element());
    rows
}
