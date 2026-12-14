//! A browse grid (`routes/list/+page.svelte`): a title over the cards a browse id answers with,
//! such as one Moods & Genres tile's playlists.

use std::sync::Arc;

use gpui::{
    div, list, prelude::*, px, AnyElement, Context, FontWeight, ListAlignment, ListState, Window,
};
use gpui_component::ActiveTheme as _;
use innertube::BrowseItem;
use limusic_core::state::AppState;

use super::nav::{fetch, Page};
use super::widgets::error_state;
use super::{cards, skeleton};
use crate::i18n::t;
use crate::theme;

#[derive(Clone, Copy, PartialEq)]
enum Row {
    Title,
    /// The skeleton, an error, or a note in place of cards.
    Body,
    Grid(usize),
    End,
}

pub struct GridPage {
    state: Arc<AppState>,
    page: Page,
    items: Option<Vec<BrowseItem>>,
    error: Option<String>,
    rows: Vec<Row>,
    cols: usize,
    /// The cards' width across the page, as last laid out.
    width: f32,
    list: ListState,
}

impl GridPage {
    pub(super) fn new(state: Arc<AppState>, page: Page, cx: &mut Context<Self>) -> Self {
        let mut me = GridPage {
            state,
            page,
            items: None,
            error: None,
            rows: Vec::new(),
            cols: 1,
            width: 0.,
            list: ListState::new(0, ListAlignment::Top, px(800.)),
        };
        me.load(cx);
        me
    }

    pub fn page(&self) -> &Page {
        &self.page
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let Page::Grid { id, params, .. } = self.page.clone() else { return };
        self.items = None;
        self.error = None;
        self.layout();
        let st = self.state.clone();
        let job = async move {
            let client =
                st.clients.get(innertube::METADATA_CLIENT).ok_or("metadata client missing")?;
            st.it.browse_grid(client, &id, params.as_deref()).await.map_err(|e| e.to_string())
        };
        fetch(cx, job, |this, got, cx| {
            match got {
                Ok(items) => this.items = Some(items),
                Err(e) => this.error = Some(e),
            }
            this.layout();
            cx.notify();
        });
    }

    fn layout(&mut self) {
        let mut rows = vec![Row::Title];
        match &self.items {
            Some(items) if !items.is_empty() => {
                rows.extend((0..items.len().div_ceil(self.cols)).map(Row::Grid))
            }
            _ => rows.push(Row::Body),
        }
        rows.push(Row::End);
        if rows != self.rows {
            self.rows = rows;
            self.list.reset(self.rows.len());
        }
    }

    fn row(&mut self, ix: usize, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let row = self.rows.get(ix).copied().unwrap_or(Row::End);
        let pad = |d: gpui::Div| d.w_full().px_6().into_any_element();
        match row {
            Row::Title => {
                let Page::Grid { title, .. } = &self.page else { return div().into_any_element() };
                pad(div()
                    .pt_6()
                    .pb_6()
                    .font_family(theme::heading())
                    .text_2xl()
                    .font_weight(FontWeight::BOLD)
                    .child(title.clone()))
            }
            Row::Body => {
                let this = cx.entity().downgrade();
                let body = match (&self.items, &self.error) {
                    (_, Some(e)) => error_state("grid-error", e, cx, move |_, cx| {
                        let _ = this.update(cx, |this, cx| {
                            this.load(cx);
                            cx.notify();
                        });
                    })
                    .into_any_element(),
                    (None, None) => skeleton::grid(12, self.width).into_any_element(),
                    (Some(_), None) => div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(t("common.nothing_here"))
                        .into_any_element(),
                };
                pad(div().child(body))
            }
            Row::Grid(r) => {
                let items = self.items.as_deref().unwrap_or_default();
                pad(div().child(cards::grid_row("grid-card", items, r, self.cols, self.width, cx)))
            }
            Row::End => div().h_6().into_any_element(),
        }
    }
}

impl Render for GridPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Hover copies follow their rows as the list scrolls (D85).
        super::hover::follow_list(&self.list);
        let width = super::detail::page_width(window, cx) - 48.;
        // The list forgets its rows' heights when its width changes, so a wider card re-measures.
        self.width = width;
        let cols = cards::columns(width);
        if cols != self.cols {
            self.cols = cols;
            self.layout();
        }
        // Room under the last row for the player bar's card, which floats over the page (D72).
        list(self.list.clone(), cx.processor(|this, ix, window, cx| this.row(ix, window, cx)))
            .size_full()
            .pb(px(super::BAR_H))
    }
}
