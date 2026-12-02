//! Library (`routes/library/+page.svelte`): the account's playlists, albums and artists, with this
//! machine's playlists and On Repeat among the playlists, as card grids under tabs.

use std::sync::Arc;

use gpui::{div, prelude::*, px, Context, Entity, FontWeight, SharedString, Window};
use gpui_component::ActiveTheme as _;
use innertube::BrowseItem;
use limusic_core::state::AppState;

use super::cards;
use super::widgets::icon;
use crate::i18n::t;
use crate::model::Library;
use crate::theme;

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    All,
    Playlists,
    Albums,
    Artists,
}

// shortcut: no Songs, Uploads or Local tabs yet (each is its own list view in the web UI), and no
// new-playlist or import buttons.
const TABS: [(Tab, &str, &str); 4] = [
    (Tab::All, "common.all", "SquareStackIcon"),
    (Tab::Playlists, "library.playlists_tab", "Playlist02Icon"),
    (Tab::Albums, "library.albums_tab", "MusicNoteSquare02Icon"),
    (Tab::Artists, "library.artists_tab", "UserSharingIcon"),
];

pub struct LibraryPage {
    state: Arc<AppState>,
    library: Entity<Library>,
    tab: Tab,
}

impl LibraryPage {
    pub(super) fn new(
        state: Arc<AppState>,
        library: Entity<Library>,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&library, |_, _, cx| cx.notify()).detach();
        LibraryPage { state, library, tab: Tab::All }
    }

    /// Opening the page asks again, as the web UI does: a playlist made or saved elsewhere shows.
    pub fn refresh(&self, cx: &mut Context<Self>) {
        let st = self.state.clone();
        self.library.update(cx, |l, cx| l.load(&st, cx));
    }
}

impl Render for LibraryPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, fg, bg_on, border) =
            (theme.muted_foreground, theme.foreground, theme.background, theme.border);
        let tab_bg = theme.muted;
        let lib = self.library.read(cx);
        let signed_out = !self.state.it.is_logged_in();
        let (items, empty): (Vec<BrowseItem>, &str) = match self.tab {
            Tab::All => (
                lib.playlists.iter().chain(&lib.albums).chain(&lib.artists).cloned().collect(),
                if signed_out { "library.empty_signed_out" } else { "library.empty" },
            ),
            Tab::Playlists => (lib.playlists.clone(), "library.no_saved_playlists"),
            Tab::Albums => (lib.albums.clone(), "library.no_saved_albums"),
            Tab::Artists => (lib.artists.clone(), "library.no_saved_artists"),
        };
        let note = |text: String| div().py_8().text_sm().text_color(muted).child(text);
        let body = if lib.loading && !lib.loaded {
            note(t("common.loading")).into_any_element()
        } else if let (Some(e), false) = (&lib.error, lib.loaded) {
            note(e.clone()).into_any_element()
        } else if items.is_empty() {
            note(t(empty)).into_any_element()
        } else {
            cards::grid("lib", &items, cx).into_any_element()
        };
        let tabs = div()
            .mb_4()
            .p_1()
            .flex()
            .gap_1()
            .self_start()
            .rounded(theme::radius_lg())
            .bg(tab_bg)
            .children(TABS.iter().map(|&(tab, key, icon_name)| {
                let on = tab == self.tab;
                div()
                    .id(SharedString::from(key))
                    .px_3()
                    .py_1()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .rounded(theme::radius_md())
                    .text_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .cursor_pointer()
                    .text_color(if on { fg } else { muted })
                    .when(on, |d| d.bg(bg_on).border_1().border_color(border).shadow_sm())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.tab = tab;
                        cx.notify();
                    }))
                    .child(icon(icon_name).size(px(16.)).text_color(if on { fg } else { muted }))
                    .child(t(key))
            }));
        div().size_full().child(
            div()
                .id("library")
                .size_full()
                .overflow_y_scroll()
                .p_6()
                .flex()
                .flex_col()
                .child(
                    div()
                        .mb_6()
                        .font_family(theme::heading())
                        .text_3xl()
                        .font_weight(FontWeight::BOLD)
                        .child(t("library.title")),
                )
                .child(tabs)
                .child(body),
        )
    }
}
