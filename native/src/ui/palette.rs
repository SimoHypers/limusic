//! Ctrl+K: search from any page without leaving it (`CommandPalette.svelte`). It asks for the same
//! suggestions Search's typeahead asks for and draws its rows with the same face.
//!
//! Some row is always lit, the first after every answer, as bits-ui keeps it: Enter takes the best
//! match, never a completion of what was typed. The pointer lights the row it moves over. The rows
//! come back ranked by YouTube and are never filtered again here.
//!
//! It is also the way in by link (`LinkDialog.svelte`, #63): a pasted YouTube Music or room link
//! is one row that opens it, and a link already on the clipboard is offered before anything is
//! typed, so a copied link opens with Ctrl+K and Enter.

use std::cell::RefCell;
use std::time::Duration;

use gpui::{
    div, prelude::*, px, AnyElement, App, Context, Entity, FontWeight, ScrollHandle, Subscription,
    Task, WeakEntity, Window,
};
use gpui_component::dialog::DialogEntrance;
use gpui_component::input::{Enter, Escape, Input, InputEvent, InputState, MoveDown, MoveUp};
use gpui_component::menu::ContextMenuExt as _;
use gpui_component::skeleton::Skeleton;
use gpui_component::{ActiveTheme as _, WindowExt as _};
use innertube::models::browse::SearchSuggestions;
use limusic_core::listentogether::invite;
use limusic_core::spotify;
use limusic_core::ytlink::{self, LinkTarget};

use super::cards;
use super::nav::{self, fetch, Page};
use super::search::suggest_face;
use super::together;
use super::widgets::icon;
use crate::i18n::{t, tf};
use crate::theme;

thread_local! {
    /// Alive while the palette is open: its dialog holds the only strong handle.
    static OPEN: RefCell<Option<WeakEntity<Palette>>> = const { RefCell::new(None) };
}

/// Ctrl+K: open the palette, or shut it when it is open (the key that opened it dismisses it).
pub(super) fn toggle(window: &mut Window, cx: &mut App) {
    if OPEN.with_borrow(|o| o.as_ref().is_some_and(|w| w.upgrade().is_some())) {
        window.close_dialog(cx);
        return;
    }
    let view = cx.new(|cx| Palette::new(window, cx));
    OPEN.with_borrow_mut(|o| *o = Some(view.downgrade()));
    window.open_dialog(cx, move |dialog, window, cx| {
        let theme = cx.theme();
        // Not `widgets::dialog`'s centre: the web's palette sits a third of the way down
        // (`mt-[33vh]`), so its rows grow downwards instead of the field jumping as they land.
        dialog
            .margin_top(window.viewport_size().height * 0.33)
            .entrance(DialogEntrance::FadeSlide)
            .bg(theme.popover)
            .border_color(theme.foreground.opacity(0.05))
            .rounded(theme::radius_4xl())
            .p_1()
            .w(px(576.))
            .close_button(false)
            .child(view.clone())
    });
}

/// A row Enter and the arrows can land on, in the order they are drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Pick {
    /// The link typed, or the one on the clipboard while nothing is.
    Link,
    Item(usize),
    Query(usize),
    All,
}

/// The rows: matching items, then completions, then "All results" once a search can run. A link
/// is the only row: searching YouTube for a URL finds nothing.
fn picks(link: bool, items: usize, queries: usize, searchable: bool) -> Vec<Pick> {
    if link {
        return vec![Pick::Link];
    }
    (0..items)
        .map(Pick::Item)
        .chain((0..queries).map(Pick::Query))
        .chain(searchable.then_some(Pick::All))
        .collect()
}

/// Something a pasted link opens: a YouTube Music page or song, a Listen Together room, or a
/// Spotify link, found on YouTube Music or imported.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Link {
    Yt(LinkTarget),
    Room(String),
    Spotify(String, spotify::LinkKind),
}

pub(super) fn link_of(text: &str) -> Option<Link> {
    if invite::parse_link(text).is_some() {
        return Some(Link::Room(text.trim().to_owned()));
    }
    if let Some((kind, _)) = spotify::parse_link(text) {
        return Some(Link::Spotify(text.trim().to_owned(), kind));
    }
    ytlink::parse(text).map(Link::Yt)
}

/// What arguments handed in from outside amount to (`LinkDialog`'s `fromArgs`): a link to open,
/// arguments that carry no link, or nothing to do.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Launch {
    Open(Link),
    Invalid,
    Nothing,
}

/// A launch from outside (#348): `limusic-native <link>`, a second launch, or a `limusic://` open
/// on macOS. Flags ride along in argv (`--autostart`, macOS's `-psn_0_…`), a leading word like
/// `open` is skipped since it is no link, and a room link outranks a Spotify one, which outranks a
/// YouTube one: the web's order, not simply the first argument.
pub(super) fn launch(args: &[String]) -> Launch {
    let given: Vec<&String> = args.iter().filter(|a| !a.starts_with('-')).collect();
    if given.is_empty() {
        return Launch::Nothing;
    }
    let rank = |link: &Link| match link {
        Link::Room(_) => 0,
        Link::Spotify(..) => 1,
        Link::Yt(_) => 2,
    };
    match given.iter().filter_map(|a| link_of(a)).min_by_key(rank) {
        Some(link) => Launch::Open(link),
        None => Launch::Invalid,
    }
}

/// Open what a link points at (`LinkDialog`'s `open`): a song plays with its radio behind it, from
/// the link's start; a page opens; a room link fills in Listen Together's Join form and leaves the
/// click on Join to the user, since joining hands the host the player.
pub(super) fn open_link(link: Link, window: &mut Window, cx: &mut App) {
    let target = match link {
        Link::Room(text) => return together::open_invite(text, window, cx),
        Link::Spotify(text, _) => return super::import::open_link(text, window, cx),
        Link::Yt(target) => target,
    };
    match target.kind {
        "song" => {
            super::toast::info(cx, t("toasts.starting_radio"));
            nav::open_player(cx);
            let (id, start) = (target.id, target.start);
            nav::try_run(cx, move |st| async move {
                st.start_radio("song", &id, None, start).await.map(|_| None)
            });
        }
        "album" => nav::go(Page::Album(target.id), cx),
        "artist" => nav::go(Page::Artist(target.id), cx),
        // shortcut: a collaboration invite (`jct`) opens the playlist without the join prompt,
        // until the Collaboration invite dialog is ported (PARITY).
        _ => nav::go(Page::Playlist(target.id), cx),
    }
}

/// The kind a link opens, as its row names it.
pub(super) fn link_kind(link: &Link) -> String {
    match link {
        Link::Room(_) => t("dialogs.link.room"),
        Link::Spotify(_, kind) => t(match kind {
            spotify::LinkKind::Track => "common.song_singular",
            spotify::LinkKind::Album => "common.album_singular",
            spotify::LinkKind::Artist => "common.artist_singular",
            spotify::LinkKind::Playlist => "common.playlist_singular",
        }),
        Link::Yt(target) => t(match target.kind {
            "song" => "common.song_singular",
            "album" => "common.album_singular",
            "artist" => "common.artist_singular",
            _ => "common.playlist_singular",
        }),
    }
}

/// The arrows wrap at both ends (`loop`).
fn step(active: usize, n: usize, down: bool) -> usize {
    if down {
        (active + 1) % n
    } else {
        (active + n - 1) % n
    }
}

struct Palette {
    input: Entity<InputState>,
    /// What the field holds, trimmed: the query `found` answers or is being asked for.
    query: String,
    loading: bool,
    found: SearchSuggestions,
    /// What the field holds, when it is a link.
    link: Option<Link>,
    /// A link on the clipboard when the palette opened, offered while the field is empty.
    copied: Option<(String, Link)>,
    /// The lit row, an index into `picks`.
    active: usize,
    /// The arrows moved `active`: the list scrolls it into view on the next draw.
    reveal: bool,
    scroll: ScrollHandle,
    _debounce: Option<Task<()>>,
    _sub: Subscription,
}

impl Palette {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input =
            cx.new(|cx| InputState::new(window, cx).placeholder(t("common.search_placeholder")));
        let _sub = cx.subscribe_in(&input, window, |this, input, ev: &InputEvent, _, cx| {
            if let InputEvent::Change = ev {
                let q = input.read(cx).value().trim().to_owned();
                this.typed(q, cx);
            }
        });
        // Deferred: the dialog takes the focus as it opens, after this constructor runs.
        cx.defer_in(window, |this: &mut Self, window, cx| {
            this.input.update(cx, |i, cx| i.focus(window, cx))
        });
        // Read once, as it opens: the clipboard is the user's, and only a link is ever offered.
        let copied = cx
            .read_from_clipboard()
            .and_then(|c| c.text())
            .and_then(|text| link_of(&text).map(|l| (text.trim().to_owned(), l)));
        Palette {
            input,
            query: String::new(),
            loading: false,
            found: SearchSuggestions::default(),
            link: None,
            copied,
            active: 0,
            reveal: false,
            scroll: ScrollHandle::new(),
            _debounce: None,
            _sub,
        }
    }

    fn searchable(&self) -> bool {
        self.link.is_none() && self.query.chars().count() >= 2
    }

    /// The link the Link row opens, and the text it shows.
    fn shown_link(&self) -> Option<(&str, &Link)> {
        match (&self.link, &self.copied) {
            (Some(l), _) => Some((self.query.as_str(), l)),
            (None, Some((text, l))) if self.query.is_empty() => Some((text.as_str(), l)),
            _ => None,
        }
    }

    fn picks(&self) -> Vec<Pick> {
        let link = self.shown_link().is_some();
        picks(link, self.found.items.len(), self.found.queries.len(), self.searchable())
    }

    /// Nothing is asked until typing pauses for 300 ms (opening is itself a keystroke). The old
    /// rows go at once, or they read as the answer for the whole wait.
    fn typed(&mut self, query: String, cx: &mut Context<Self>) {
        if query == self.query {
            return;
        }
        self.query = query.clone();
        self.link = link_of(&query);
        self.found = SearchSuggestions::default();
        self.active = 0;
        self.loading = self.searchable();
        self._debounce = None;
        cx.notify();
        if !self.loading {
            return;
        }
        let st = nav::state(cx);
        self._debounce = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(300)).await;
            let want = query.clone();
            let job = async move {
                let client = st.clients.get(innertube::METADATA_CLIENT)?;
                st.it.search_suggestions(client, &query).await.ok()
            };
            let _ = this.update(cx, |_, cx| {
                fetch(cx, job, move |this: &mut Self, got, cx| {
                    // A reply for a query the field has moved on from never lands.
                    if this.query != want {
                        return;
                    }
                    this.loading = false;
                    this.found = got.unwrap_or_default();
                    this.active = 0;
                    cx.notify();
                })
            });
        }));
    }

    fn arrow(&mut self, down: bool, cx: &mut Context<Self>) {
        let n = self.picks().len();
        if n > 0 {
            self.active = step(self.active, n, down);
            self.reveal = true;
            cx.notify();
        }
    }

    fn light(&mut self, k: usize, cx: &mut Context<Self>) {
        if self.active != k {
            self.active = k;
            cx.notify();
        }
    }

    /// A song plays and anything else opens its page; a completion or "All results" runs on the
    /// search page. The palette shuts first either way.
    fn take(&mut self, k: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pick) = self.picks().get(k).copied() else { return };
        let text = match pick {
            Pick::Link => {
                let Some((_, link)) = self.shown_link() else { return };
                let link = link.clone();
                window.close_dialog(cx);
                open_link(link, window, cx);
                return;
            }
            Pick::Item(i) => {
                let item = self.found.items[i].clone();
                window.close_dialog(cx);
                cards::open_item(&item, cx);
                return;
            }
            Pick::Query(j) => self.found.queries[j].text.clone(),
            Pick::All => self.query.clone(),
        };
        window.close_dialog(cx);
        let Some(shell) = cx.global::<nav::Ui>().shell.as_ref().and_then(|s| s.upgrade()) else {
            return;
        };
        let search = shell.read(cx).search.clone();
        search.update(cx, |s, cx| s.run(text, window, cx));
        nav::go(Page::Search, cx);
    }

    /// A row's box: lit when it is the active one, lit by the pointer moving over it.
    fn row(
        &self,
        id: (&'static str, usize),
        k: usize,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let on = self.active == k;
        let lit = cx.theme().foreground.opacity(0.1);
        div()
            .id(id)
            .flex()
            .items_center()
            .px_2()
            .rounded(theme::radius_lg())
            .text_sm()
            .when(on, |d| d.bg(lit))
            .on_mouse_move(cx.listener(move |this, _, _, cx| this.light(k, cx)))
            .on_click(cx.listener(move |this, _, window, cx| this.take(k, window, cx)))
    }

    fn skeleton() -> impl Iterator<Item = AnyElement> {
        let line = |w: f32, h: f32| Skeleton::new().h(px(h)).w(px(w)).rounded(theme::radius_md());
        (0..4).map(move |_| {
            div()
                .flex()
                .items_center()
                .gap_3()
                .px_3()
                .py_2()
                .child(Skeleton::new().size_10().flex_none().rounded(theme::radius_md()))
                .child(div().flex().flex_col().gap_2().child(line(160., 12.)).child(line(96., 10.)))
                .into_any_element()
        })
    }
}

impl Render for Palette {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (fg, muted, field) = (theme.foreground, theme.muted_foreground, theme.input);
        let picks = self.picks();
        let mut rows: Vec<AnyElement> = Vec::new();
        // The scroller's child the lit row is, for `reveal`.
        let mut lit_child = None;

        if self.loading {
            rows.extend(Self::skeleton());
        } else if picks.iter().all(|p| *p == Pick::All) {
            let msg =
                if self.searchable() { "common.nothing_quick" } else { "common.type_to_search" };
            rows.push(
                div()
                    .px_4()
                    .py_6()
                    .text_center()
                    .text_sm()
                    .text_color(muted)
                    .child(t(msg))
                    .into_any_element(),
            );
        }
        if !self.found.items.is_empty() {
            rows.push(
                div()
                    .px_3()
                    .py_2()
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(muted)
                    .child(t("common.results"))
                    .into_any_element(),
            );
        }
        for (k, pick) in picks.iter().enumerate() {
            let gap = match pick {
                Pick::Link => false,
                Pick::Query(0) | Pick::All => !rows.is_empty(),
                _ => false,
            };
            if k == self.active {
                lit_child = Some(rows.len());
            }
            let on = k == self.active;
            let row = match *pick {
                Pick::Link => {
                    let (text, link) = self.shown_link().expect("a Link row has its link");
                    let title = if self.link.is_some() {
                        "dialogs.link.title"
                    } else {
                        "dialogs.link.open_copied"
                    };
                    let line = format!("{} · {}", link_kind(link), text);
                    self.row(("palette-link", 0), k, cx)
                        .gap_3()
                        .py_1p5()
                        .child(
                            div()
                                .size_10()
                                .flex_none()
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(theme::radius_md())
                                .bg(cx.theme().primary.opacity(0.12))
                                .child(icon("Link04Icon").size_5().text_color(cx.theme().primary)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(div().font_weight(FontWeight::MEDIUM).child(t(title)))
                                .child(div().text_xs().text_color(muted).truncate().child(line)),
                        )
                        .into_any_element()
                }
                Pick::Item(i) => {
                    let item = &self.found.items[i];
                    let menu_item = item.clone();
                    let (pic, text) = suggest_face(item, cx);
                    self.row(("palette-item", i), k, cx)
                        .gap_3()
                        .py_1p5()
                        .child(pic)
                        .child(text)
                        // The row is too small for a ⋯: a right-click opens the item's menu.
                        .context_menu(move |m, window, cx| {
                            cards::item_menu(m, &menu_item, window, cx)
                        })
                        .into_any_element()
                }
                Pick::Query(j) => {
                    let q = &self.found.queries[j];
                    let mark = if q.history { "HistoryIcon" } else { "Search01Icon" };
                    self.row(("palette-query", j), k, cx)
                        .gap_3()
                        .py_2()
                        .child(icon(mark).size_4().flex_none().text_color(if on {
                            fg
                        } else {
                            muted
                        }))
                        .child(div().min_w_0().truncate().child(q.text.clone()))
                        .into_any_element()
                }
                Pick::All => {
                    let colour = if on { fg } else { muted };
                    self.row(("palette-all", 0), k, cx)
                        .gap_2()
                        .py_1p5()
                        .text_color(colour)
                        .child(icon("Search01Icon").size_3p5().flex_none().text_color(colour))
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .child(tf("common.all_results_for", &[("query", &self.query)])),
                        )
                        .into_any_element()
                }
            };
            // The web's groups each pad by 4px: 8px between them.
            rows.push(if gap { div().mt_2().child(row).into_any_element() } else { row });
        }
        if std::mem::take(&mut self.reveal) {
            if let Some(ix) = lit_child {
                self.scroll.scroll_to_item(ix);
            }
        }

        div()
            .id("palette")
            .flex()
            .flex_col()
            // Ahead of the field's own bindings: the arrows walk the rows, Enter takes the lit
            // one, Escape shuts the palette rather than leaving the field.
            .capture_action(cx.listener(|this, _: &MoveDown, _, cx| {
                this.arrow(true, cx);
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(|this, _: &MoveUp, _, cx| {
                this.arrow(false, cx);
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(|this, _: &Enter, window, cx| {
                this.take(this.active, window, cx);
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(|_, _: &Escape, window, cx| {
                window.close_dialog(cx);
                cx.stop_propagation();
            }))
            .child(
                div().p_1().pb_0().child(
                    Input::new(&self.input)
                        .rounded(theme::radius_4xl())
                        // Not `h`: the kit's Input takes that as a multi-line box's height.
                        .min_h(px(36.))
                        .border_color(field)
                        .bg(field.opacity(0.3))
                        .text_sm()
                        .prefix(icon("Search01Icon").size_4().mr_1().text_color(fg.opacity(0.5))),
                ),
            )
            .child(
                div()
                    .id("palette-rows")
                    .max_h(px(352.))
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .p_1()
                    .children(rows),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::Pick::*;
    use super::*;

    #[test]
    fn items_lead_and_all_results_needs_a_query() {
        assert_eq!(picks(false, 2, 1, true), vec![Item(0), Item(1), Query(0), All]);
        assert_eq!(picks(false, 0, 0, false), vec![]);
        assert_eq!(picks(false, 0, 0, true), vec![All]);
        assert_eq!(picks(true, 2, 1, true), vec![Link]);
    }

    #[test]
    fn a_room_link_is_told_from_a_youtube_one() {
        assert!(matches!(
            link_of("https://limusic.app/listen/#ABC123"),
            Some(super::Link::Room(_))
        ));
        assert!(matches!(link_of("youtu.be/dQw4w9WgXcQ"), Some(super::Link::Yt(_))));
        assert!(matches!(
            link_of("https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M?si=x"),
            Some(super::Link::Spotify(_, limusic_core::spotify::LinkKind::Playlist))
        ));
        assert_eq!(link_of("daft punk"), None);
    }

    #[test]
    fn a_launch_opens_the_link_it_carries() {
        let argv = |args: &[&str]| args.iter().map(|a| (*a).to_owned()).collect::<Vec<_>>();
        let song = |id: &str, start: Option<f64>| {
            Launch::Open(super::Link::Yt(LinkTarget {
                kind: "song",
                id: id.to_owned(),
                start,
                collab_token: None,
            }))
        };
        assert_eq!(
            launch(&argv(&["https://youtu.be/dQw4w9WgXcQ?si=Ab3_x"])),
            song("dQw4w9WgXcQ", None)
        );
        assert_eq!(
            launch(&argv(&["https://music.youtube.com/watch?v=dQw4w9WgXcQ&list=RDAMx&t=1m30s"])),
            song("dQw4w9WgXcQ", Some(90.))
        );
        assert_eq!(
            launch(&argv(&["open", "music.youtube.com/playlist?list=PLabc"])),
            Launch::Open(super::Link::Yt(LinkTarget {
                kind: "playlist",
                id: "VLPLabc".to_owned(),
                start: None,
                collab_token: None,
            }))
        );
        assert!(matches!(
            launch(&argv(&["https://limusic.app/listen/#ABC123"])),
            Launch::Open(super::Link::Room(_))
        ));
        assert_eq!(launch(&argv(&["--autostart", "-psn_0_12345"])), Launch::Nothing);
        assert_eq!(launch(&argv(&[])), Launch::Nothing);
        assert_eq!(launch(&argv(&["daft punk"])), Launch::Invalid);
    }

    #[test]
    fn arrows_wrap() {
        assert_eq!(step(0, 3, false), 2);
        assert_eq!(step(2, 3, true), 0);
        assert_eq!(step(1, 3, true), 2);
    }
}
