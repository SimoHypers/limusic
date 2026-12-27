//! The shapes every Settings tab is built from, as `SettingsDialog.svelte` keeps them in `GROUP`,
//! `LABEL`, `CARD` and its `row` snippet: an uppercase label over a bordered card of rows, each row
//! a title and hint on the left, its control on the right, an optional block under both.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    div, point, prelude::*, px, AnyElement, App, Bounds, Div, ElementId, FontWeight, Hsla, Pixels,
    ScrollHandle, SharedString, Window,
};
use gpui_base::ElementExt as _;
use gpui_component::switch::Switch;
use gpui_component::tab::{Tab, TabBar};
use gpui_component::{ActiveTheme as _, Sizable as _};

use super::super::widgets;
use crate::theme;

/// One row. `key` is the title's translation key: search finds the row by it and lights it.
pub(super) struct Row {
    pub key: SharedString,
    title: String,
    desc: Option<String>,
    badge: Option<String>,
    dot: Option<Hsla>,
    extra: Option<AnyElement>,
    control: Option<AnyElement>,
    below: Option<AnyElement>,
    tall: bool,
    /// The web's Appearance and Discord rows: the hint runs under title and control both.
    wide_desc: bool,
    /// No title line: the block alone, in the row's padding (the theme chips).
    untitled: bool,
    /// A control too wide to share a narrow row drops under the text (rule 18).
    wraps: bool,
}

impl Row {
    pub fn new(key: impl Into<SharedString>) -> Self {
        let key = key.into();
        Row {
            title: crate::i18n::t(&key),
            key,
            desc: None,
            badge: None,
            dot: None,
            extra: None,
            control: None,
            below: None,
            tall: false,
            wide_desc: false,
            untitled: false,
            wraps: false,
        }
    }
    pub fn desc(mut self, desc: impl Into<String>) -> Self {
        self.desc = Some(desc.into());
        self
    }
    /// The hint at `key`.
    pub fn hint(self, key: &str) -> Self {
        self.desc(crate::i18n::t(key))
    }
    pub fn badge(mut self, badge: String) -> Self {
        self.badge = Some(badge);
        self
    }
    pub fn dot(mut self, color: Hsla) -> Self {
        self.dot = Some(color);
        self
    }
    pub fn extra(mut self, el: impl IntoElement) -> Self {
        self.extra = Some(el.into_any_element());
        self
    }
    pub fn control(mut self, el: impl IntoElement) -> Self {
        self.control = Some(el.into_any_element());
        self
    }
    pub fn below(mut self, el: impl IntoElement) -> Self {
        self.below = Some(el.into_any_element());
        self
    }
    /// Control at the top of the text, for a hint long enough to wrap.
    pub fn tall(mut self) -> Self {
        self.tall = true;
        self
    }
    pub fn wide_desc(mut self) -> Self {
        self.wide_desc = true;
        self
    }
    pub fn untitled(mut self) -> Self {
        self.untitled = true;
        self
    }
    /// For a wide control (the hotkey rows' keys and buttons): under the text, kept to the right,
    /// once the text would get less than its basis beside it.
    pub fn wraps(mut self) -> Self {
        self.wraps = true;
        self
    }

    fn render(self, lit: Option<(u64, f32)>, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let (muted, primary) = (theme.muted_foreground, theme.primary);
        let desc_el = |d: String| {
            div().mt_1().max_w(px(560.)).text_xs().line_height(px(19.5)).text_color(muted).child(d)
        };
        let (under, beside) = match self.desc {
            Some(d) if self.wide_desc => (Some(desc_el(d)), None),
            Some(d) => (None, Some(desc_el(d))),
            None => (None, None),
        };
        let head = div()
            .flex()
            .items_center()
            .gap_2()
            .min_w_0()
            .when_some(self.dot, |d, c| d.child(div().size_2().flex_none().rounded_full().bg(c)))
            // `min_w_0`: a long title wraps before the control instead of running under it.
            .child(div().min_w_0().text_sm().font_weight(FontWeight::MEDIUM).child(self.title))
            .when_some(self.badge, |d, b| d.child(badge(b, cx)))
            .children(self.extra);
        let (wide, tall, wraps) = (self.wide_desc, self.tall, self.wraps);
        // `flex_basis`: where a wrapping row breaks; a plain row's text shrinks to anything.
        let text = div()
            .min_w_0()
            .flex_1()
            .when(wraps, |d| d.flex_basis(px(180.)))
            .child(head)
            .children(beside);
        let top = div()
            .flex()
            .when(tall && !wide, |d| d.items_start())
            .when(!tall || wide, |d| d.items_center())
            .when(wide, |d| d.min_h_8())
            .justify_between()
            .gap_6()
            .when(wraps, |d| d.flex_wrap().gap_y_3())
            .child(text)
            .children(
                self.control.map(|c| div().flex_none().when(wraps, |d| d.ml_auto()).child(c)),
            );
        let row = div().id(ElementId::Name(self.key.clone())).relative();
        let row = if self.untitled {
            row.p_4().children(self.below)
        } else {
            row.px_4()
                .py(px(14.))
                .child(top)
                .children(under)
                .children(self.below.map(|b| div().mt_3().child(b)))
        };
        // A search hit: lit in the primary, fading out over 1.8 s (`openResult`).
        match lit {
            Some((_, t)) if t < 1. => {
                // Held at full for the first half, as the web's keyframe at 0.55 holds it.
                let a = if t < 0.55 { 1. } else { 1. - (t - 0.55) / 0.45 };
                row.bg(primary.opacity(0.16 * a))
                    .child(
                        div()
                            .absolute()
                            .top_0()
                            .left_0()
                            .size_full()
                            .border_1()
                            .border_color(primary.opacity(a)),
                    )
                    .into_any_element()
            }
            _ => row.into_any_element(),
        }
    }
}

/// The web's Experimental pill: `bg-primary/12`, primary text, 10px uppercase.
pub(in crate::ui) fn badge(text: String, cx: &App) -> Div {
    let primary = cx.theme().primary;
    div()
        .flex_none()
        .rounded(theme::radius_4xl())
        .bg(primary.opacity(0.12))
        .px(px(6.))
        .py(px(2.))
        .text_size(px(10.))
        .line_height(px(12.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(primary)
        .child(text.to_uppercase())
}

/// The uppercase label over a card (`LABEL`).
pub(super) fn label(text: String, cx: &App) -> Div {
    div()
        .mb_2()
        .px_1()
        .text_size(px(11.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(cx.theme().muted_foreground)
        .child(text.to_uppercase())
}

/// A bordered card of `children` with a hairline between each (`CARD`).
pub(in crate::ui) fn card(children: Vec<AnyElement>, cx: &App) -> Div {
    let theme = cx.theme();
    // Material You's (`[data-settings-card]`, D130): 22px round, no border, fainter rules.
    let material = theme::extra(cx).material;
    let rule = theme.border.opacity(if material { 0.4 } else { 0.6 });
    let n = children.len();
    div()
        .flex()
        .flex_col()
        .overflow_hidden()
        .rounded(if material { px(22.) } else { theme::radius_xl() })
        .border_1()
        .border_color(if material { theme.transparent } else { theme.border })
        .bg(theme::extra(cx).card)
        .children(children.into_iter().enumerate().map(move |(i, c)| {
            div().when(i + 1 < n, |d| d.border_b_1().border_color(rule)).child(c)
        }))
}

/// What a tab is made of: sections, each an optional label over a card.
pub(super) struct Section {
    label: Option<String>,
    /// A line between the label and the card (the web's Discord links and buttons).
    note: Option<String>,
    rows: Vec<Row>,
    /// Drawn in place of the card (the About hero, a bare chip).
    bare: Option<AnyElement>,
    /// Drawn over the card, `mb-2.5` above it (the Scrobbling accounts).
    above: Option<AnyElement>,
}

impl Section {
    pub fn new(label_key: &str, rows: Vec<Row>) -> Self {
        Section {
            label: Some(crate::i18n::t(label_key)),
            note: None,
            rows,
            bare: None,
            above: None,
        }
    }
    /// A card with no label over it.
    pub fn plain(rows: Vec<Row>) -> Self {
        Section { label: None, note: None, rows, bare: None, above: None }
    }
    pub fn bare(el: impl IntoElement) -> Self {
        Section {
            label: None,
            note: None,
            rows: Vec::new(),
            bare: Some(el.into_any_element()),
            above: None,
        }
    }
    pub fn note(mut self, key: &str) -> Self {
        self.note = Some(crate::i18n::t(key));
        self
    }
    pub fn above(mut self, el: impl IntoElement) -> Self {
        self.above = Some(el.into_any_element());
        self
    }
}

/// The search hit being lit: the row's key, and how far its fade has run.
pub(super) type Lit<'a> = Option<(&'a str, u64, f32)>;

/// Where each row was drawn last, by its title key, from the top of the pane's content.
pub(super) type Places = Rc<RefCell<HashMap<SharedString, Bounds<Pixels>>>>;

/// Sections in a column, `mb-7` apart. Each row reports where it landed, for search to scroll to.
pub(super) fn sections(
    list: Vec<Section>,
    lit: Lit,
    places: &Places,
    scroll: &ScrollHandle,
    cx: &App,
) -> Div {
    div().flex().flex_col().gap_7().children(list.into_iter().map(|s| {
        let body = match s.bare {
            Some(el) => el,
            None => card(
                s.rows
                    .into_iter()
                    .map(|r| {
                        let on = lit.filter(|(k, ..)| *k == r.key.as_ref()).map(|(_, n, t)| (n, t));
                        let key = r.key.clone();
                        place(key, r.render(on, cx), places, scroll).into_any_element()
                    })
                    .collect(),
                cx,
            )
            .into_any_element(),
        };
        let muted = cx.theme().muted_foreground;
        div()
            .children(s.label.map(|l| label(l, cx)))
            .children(s.note.map(|n| {
                div()
                    .mb_2()
                    .px_1()
                    .max_w(px(560.))
                    .text_xs()
                    .line_height(px(19.5))
                    .text_color(muted)
                    .child(n)
            }))
            .children(s.above.map(|a| div().mb(px(10.)).child(a)))
            .child(body)
    }))
}

/// `el`, reporting where it landed under `key` for search to scroll to. Rows do it themselves; a
/// block drawn in place of a card (the Scrobbling accounts, rules and edits) goes through this.
pub(super) fn place(
    key: SharedString,
    el: impl IntoElement,
    places: &Places,
    scroll: &ScrollHandle,
) -> Div {
    let (places, scroll) = (places.clone(), scroll.clone());
    div().relative().child(el).on_prepaint(move |b, _, _| {
        let view = scroll.bounds();
        let y = b.origin.y - view.origin.y - scroll.offset().y;
        places.borrow_mut().insert(key, Bounds::new(point(b.origin.x, y), b.size));
    })
}

/// A kit switch saying `on`, calling `set` with the new value.
pub(super) fn switch(
    id: impl Into<ElementId>,
    on: bool,
    set: impl Fn(bool, &mut Window, &mut App) + 'static,
) -> Switch {
    Switch::new(id).checked(on).on_change(move |v, window, cx| set(*v, window, cx))
}

/// A few choices, one lit (the web's segmented pickers: audio quality, light or dark).
pub(super) fn picker(
    id: &'static str,
    items: Vec<(&'static str, String, Option<&'static str>)>,
    current: &str,
    pick: impl Fn(&'static str, &mut Window, &mut App) + 'static,
) -> TabBar {
    let selected = items.iter().position(|(v, ..)| *v == current).unwrap_or(0);
    let values: Vec<&'static str> = items.iter().map(|(v, ..)| *v).collect();
    // `small`: the web's segmented picker (SettingsDialog's qualityPicker), not its tabs.
    TabBar::new(id)
        .segmented()
        .small()
        .selected_index(selected)
        .on_click(move |ix, window, cx| pick(values[*ix], window, cx))
        .children(items.into_iter().map(|(_, label, icon)| match icon {
            // `gap-1.5`, the icon at 14px (`modePicker`).
            Some(name) => widgets::icon_tab(name, label, 6.),
            None => Tab::new().cursor_pointer().label(label),
        }))
}

/// A small outlined button (`variant="outline" size="sm"`).
pub(super) fn outline(
    id: impl Into<ElementId>,
    label: String,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> gpui_component::button::Button {
    widgets::button(id).outline().label(label).px_3().on_click(on_click)
}

/// A muted inset line inside a row's block (`rounded-lg bg-muted/60`): a blocked artist, a client.
pub(super) fn inset(cx: &App) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap_2()
        .rounded(theme::radius_lg())
        .bg(cx.theme().muted.opacity(0.6))
        .py(px(6.))
        .pl_3()
        .pr(px(6.))
}

/// How long a search hit stays lit.
pub(super) const FLASH: Duration = Duration::from_millis(1800);
