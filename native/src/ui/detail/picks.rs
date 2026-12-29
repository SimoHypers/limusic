//! Suggestions under a playlist you own (`PlaylistSuggestions.svelte`, #395): YouTube Music's own
//! shelf, or the playlist's radio where it has none (past 100 tracks). At the foot of the list once
//! every page is in, so a pick lands in the rows right above it and you watch the playlist grow.
//! A long playlist's foot is a long way down (#457), so the shelf also folds into a dock at the
//! page's corner: a pill with the next picks' covers that opens into a tray of the same rows. It
//! steps aside whenever the shelf itself is on screen, so there is only ever one of them.
//!
//! Past the web (D39): a picked row's place goes to the next suggestion already fetched, so the
//! shelf keeps its height and its ten rows instead of shrinking under the pointer until a refetch;
//! the song lands in the list lit for a moment; a refused pick goes back to its own place.

use std::collections::{HashSet, VecDeque};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    canvas, div, prelude::*, px, AnyElement, App, Context, Div, Entity, FocusHandle, FontWeight,
    Hsla, KeyDownEvent, SharedString, Subscription, WeakEntity, Window,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::menu::ContextMenuExt as _;
use gpui_component::{ActiveTheme as _, Disableable as _, Icon};
use innertube::SongItem;
use limusic_core::state::{is_local_playlist, AppState};
use limusic_core::writes;

use super::{Data, DetailPage, Page, Row};
use crate::i18n::{t, tf};
use crate::theme;
use crate::ui::hover::Look;
use crate::ui::tracks::{self, Hi, OnAdd, RowOpts};
use crate::ui::widgets::*;
use crate::ui::{motion, nav, toast};

/// Rows on the shelf at once. YouTube's own shelf comes in sevens; a radio window is about 50.
const SHOW: usize = 10;
/// How long a picked row shows "Added" before the next suggestion takes its place: long enough to
/// read, short enough that picking down the list never waits on it.
const LINGER: Duration = Duration::from_millis(450);
/// Folds the shelf to its header and takes the dock away, on every playlist until shown again
/// (#508). Nothing is fetched while it is on.
pub(crate) const HIDDEN_KEY: &str = "native_playlist_suggestions_hidden";

/// The shelf's state, kept by the playlist page.
pub(super) struct Picks {
    playlist: String,
    /// On the shelf.
    pub(super) items: Vec<SongItem>,
    /// Fetched and not shown yet: Refresh and every pick deal from it before YouTube is asked again.
    pool: VecDeque<SongItem>,
    /// Everything fetched so far: radio windows overlap, and nothing should come round twice.
    seen: HashSet<String>,
    /// Where the next fetch picks up: the last batch's `refresh`, or the page's token at first.
    cursor: Option<String>,
    pub(super) loading: bool,
    pub(super) failed: bool,
    fetched: bool,
    /// Rows showing "Added" while they linger.
    pub(super) picked: HashSet<String>,
    pub(super) hidden: bool,
    /// The dock's tray is open.
    pub(super) open: bool,
    /// The shelf in the list is on screen, so the dock keeps away.
    pub(super) in_view: bool,
}

impl Picks {
    fn new(playlist: String, token: Option<String>, hidden: bool, in_view: bool) -> Self {
        Picks {
            playlist,
            items: Vec::new(),
            pool: VecDeque::new(),
            seen: HashSet::new(),
            cursor: token,
            loading: false,
            failed: false,
            fetched: false,
            picked: HashSet::new(),
            hidden,
            open: false,
            in_view,
        }
    }

    /// Something to show, or about to be: a radio that came back empty takes the shelf and the
    /// dock away together.
    pub(super) fn live(&self) -> bool {
        !self.fetched || self.loading || self.failed || !self.items.is_empty()
    }

    /// The next batch on the shelf, from what was fetched.
    fn deal(&mut self) {
        let n = SHOW.min(self.pool.len());
        self.items = self.pool.drain(..n).collect();
        self.picked.clear();
    }

    /// The picked song's place goes to the next suggestion fetched, or closes when none is left.
    /// Answers whether the shelf ran out. A pick refused meanwhile is back and stays.
    fn fold(&mut self, video_id: &str) -> bool {
        if !self.picked.remove(video_id) {
            return false;
        }
        let Some(at) = self.items.iter().position(|s| s.video_id == video_id) else { return false };
        match self.pool.pop_front() {
            Some(next) => self.items[at] = next,
            None => {
                self.items.remove(at);
            }
        }
        self.items.is_empty()
    }

    /// A pick the playlist refused: back at its place, its Add button back.
    fn refused(&mut self, song: SongItem, at: usize) {
        self.picked.remove(&song.video_id);
        if !self.items.iter().any(|s| s.video_id == song.video_id) {
            self.items.insert(at.min(self.items.len()), song);
        }
    }
}

/// Up to three asks for a batch with something new in it: a radio window can be all rows already
/// seen or already in the playlist. Answers the new rows, everything seen, and where to go on.
async fn refill(
    st: Arc<AppState>,
    playlist: String,
    mut cursor: Option<String>,
    mut seen: HashSet<String>,
    have: HashSet<String>,
) -> Result<(Vec<SongItem>, HashSet<String>, Option<String>), String> {
    let client = limusic_core::pages::metadata_client(&st)?;
    let mut fresh = Vec::new();
    for _ in 0..3 {
        let got = st
            .it
            .playlist_suggestions(client, &playlist, cursor.as_deref())
            .await
            .map_err(|e| e.to_string())?;
        fresh = new_rows(&got.items, &seen, &have);
        seen.extend(got.items.iter().map(|s| s.video_id.clone()));
        let stuck = got.refresh.is_none() || got.refresh == cursor;
        if got.refresh.is_some() {
            cursor = got.refresh;
        }
        if stuck || !fresh.is_empty() {
            break;
        }
    }
    Ok((fresh, seen, cursor))
}

/// `items` less what was offered before and what the playlist already holds.
fn new_rows(items: &[SongItem], seen: &HashSet<String>, have: &HashSet<String>) -> Vec<SongItem> {
    items
        .iter()
        .filter(|s| !seen.contains(&s.video_id) && !have.contains(&s.video_id))
        .cloned()
        .collect()
}

/// The card's tint (`bg-muted/40`).
fn tint(cx: &App) -> Hsla {
    cx.theme().muted.opacity(0.4)
}

impl DetailPage {
    /// The shelf for the playlist the page just loaded, when it is one of yours on YouTube.
    pub(super) fn start_picks(&mut self, cx: &mut Context<Self>) {
        let (Some(Data::Playlist(p)), Page::Playlist(id)) = (&self.data, &self.page) else {
            return;
        };
        if is_local_playlist(id) || !crate::ui::playlists::editable(id, p, cx) {
            return;
        }
        let hidden = self.state.db.get_setting(HIDDEN_KEY).as_deref() == Some("true");
        // Taken as on screen until the list has laid out and `watch_picks` says, so the pill never
        // flashes up over a shelf that is there from the start.
        self.picks = Some(Picks::new(id.clone(), p.suggestions.clone(), hidden, true));
        self.load_picks(cx);
    }

    /// The shelf sits at the foot of the list: every page is in and nothing filters it (the
    /// shelf would read as one of the matches).
    pub(super) fn picks_inline(&self) -> bool {
        let Some(p) = &self.picks else { return false };
        let done = matches!(&self.data, Some(Data::Playlist(pl)) if pl.continuation.is_none());
        done && self.query.is_empty() && (p.hidden || p.live())
    }

    /// The next batch: the rest of what was fetched, then YouTube. One request at open, so the dock
    /// has covers to show before anyone scrolls.
    pub(super) fn load_picks(&mut self, cx: &mut Context<Self>) {
        let have: HashSet<String> = self.songs().iter().map(|s| s.video_id.clone()).collect();
        let Some(p) = &mut self.picks else { return };
        if p.loading || p.hidden {
            return;
        }
        if !p.pool.is_empty() {
            p.deal();
            self.relayout();
            return cx.notify();
        }
        p.loading = true;
        p.failed = false;
        let job =
            refill(self.state.clone(), p.playlist.clone(), p.cursor.clone(), p.seen.clone(), have);
        self.relayout();
        cx.notify();
        nav::fetch(cx, job, |this, got, cx| {
            let Some(p) = &mut this.picks else { return };
            p.loading = false;
            p.fetched = true;
            match got {
                Ok((fresh, seen, cursor)) => {
                    p.pool.extend(fresh);
                    (p.seen, p.cursor) = (seen, cursor);
                    p.deal();
                }
                Err(e) => {
                    tracing::warn!("suggestions: {e}");
                    p.failed = true;
                    // With rows on screen the failure has nowhere else to show: they just stay.
                    if !p.items.is_empty() {
                        toast::error(cx, t("library.suggestions_failed"));
                    }
                }
            }
            this.relayout();
            cx.notify();
        });
    }

    /// Puts a suggestion in the playlist (`addSuggestion`): its row lands at once above the shelf,
    /// lit for a moment; the shelf's row shows Added, then the next suggestion takes its place.
    pub(super) fn add_pick(&mut self, song: SongItem, cx: &mut Context<Self>) {
        let Some(p) = &mut self.picks else { return };
        if !p.picked.insert(song.video_id.clone()) {
            return;
        }
        let at = p.items.iter().position(|s| s.video_id == song.video_id).unwrap_or(0);
        let playlist = p.playlist.clone();
        // Picked from the dock with pages still to come, the foot of the list is not loaded: the
        // row arrives with the last page instead of sitting mid-list.
        if let Some(Data::Playlist(pl)) = &mut self.data {
            if pl.continuation.is_none() {
                pl.items.push(SongItem { set_video_id: None, ..song.clone() });
                let at = pl.items.len() - 1;
                self.light(at..at + 1);
            }
        }
        self.relayout();
        cx.notify();
        let vid = song.video_id.clone();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(LINGER).await;
            let _ = this.update(cx, |this, cx| this.fold_pick(&vid, cx));
        })
        .detach();
        let (st, vid) = (self.state.clone(), song.video_id.clone());
        let id = playlist.clone();
        let job = async move { writes::add_to_playlist(&st, &id, &vid, false).await };
        nav::fetch(cx, job, move |this, got, cx| {
            match got {
                Ok(true) => {
                    crate::ui::rating::reindex(cx);
                    let (st, library) = (nav::state(cx), cx.global::<nav::Ui>().library.clone());
                    library.update(cx, |l, cx| {
                        if l.bump_track_count(&st, &playlist, 1) {
                            cx.notify();
                        }
                    });
                }
                // Added elsewhere since the page loaded: the landed row would be a second copy,
                // and the suggestion is spent either way.
                Ok(false) => {
                    this.unland(&song.video_id);
                    let name = this.name().unwrap_or_default();
                    toast::info(cx, tf("toasts.already_in", &[("playlist", &name)]));
                }
                Err(e) => {
                    this.unland(&song.video_id);
                    if let Some(p) = &mut this.picks {
                        p.refused(song, at);
                    }
                    let name = this.name().unwrap_or_default();
                    toast::error(cx, crate::ui::picker::why(e, &name));
                }
            }
            this.relayout();
            cx.notify();
        });
    }

    /// The row a pick landed in the list, taken out again.
    fn unland(&mut self, video_id: &str) {
        let Some(Data::Playlist(pl)) = &self.data else { return };
        let mine = |s: &SongItem| s.video_id == video_id && s.set_video_id.is_none();
        if let Some(at) = pl.items.iter().rposition(mine) {
            self.take(at);
            if self.landed.contains(&at) {
                self.landed = 0..0;
            }
        }
    }

    fn fold_pick(&mut self, video_id: &str, cx: &mut Context<Self>) {
        let Some(p) = &mut self.picks else { return };
        let ran_out = p.fold(video_id);
        self.relayout();
        cx.notify();
        // Picked the lot: the next batch follows on its own rather than leaving an empty shelf.
        if ran_out {
            self.load_picks(cx);
        }
    }

    /// The dock is up. Not while selecting, when the selection bar takes the page's foot, nor under a
    /// row being dragged.
    pub(super) fn docked(&self) -> bool {
        let up = |p: &Picks| p.live() && !p.hidden && !p.in_view;
        self.picks.as_ref().is_some_and(up) && !self.selecting && self.held.is_none()
    }

    pub(super) fn set_picks_hidden(&mut self, on: bool, docked: bool, cx: &mut Context<Self>) {
        self.state.db.set_setting(HIDDEN_KEY, if on { "true" } else { "false" });
        let inline = self.picks_inline();
        let Some(p) = &mut self.picks else { return };
        p.hidden = on;
        p.open = false;
        // Shown again from the foot of the list, the shelf opens on screen: the pill would flash up
        // for the frame before the list says so.
        p.in_view = inline;
        let fetch = !on && !p.fetched;
        // From the dock the whole thing vanishes, so say where it went.
        if on && docked {
            toast::info(cx, t("library.suggestions_hidden"));
        }
        self.relayout();
        cx.notify();
        if fetch {
            self.load_picks(cx);
        }
    }

    /// The batch plays as a queue of its own, so you can listen down the shelf and pick as you go.
    fn play_pick(&mut self, k: usize, cx: &mut Context<Self>) {
        let Some(p) = &self.picks else { return };
        let src = (p.items.clone(), None, t("library.suggestions"), None);
        super::play_source(src, Some(k), false, None, cx);
    }

    fn set_tray(&mut self, open: bool, cx: &mut Context<Self>) {
        if let Some(p) = &mut self.picks {
            p.open = open;
            cx.notify();
        }
    }

    /// Whether the shelf is on screen, which sends the dock away (the web's `IntersectionObserver`,
    /// which answers on mount as well as on scroll).
    fn saw_picks(&mut self, seen: bool, cx: &mut Context<Self>) {
        let Some(p) = &mut self.picks else { return };
        if seen != p.in_view {
            p.in_view = seen;
            p.open &= !seen;
            cx.notify();
        }
    }

    /// Drawn over the page after its list: once the list has laid out (the page opening, a scroll,
    /// rows changing), whether the shelf's header is on screen above the player bar's card. A row
    /// never measured is off screen.
    pub(super) fn watch_picks(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.picks.as_ref()?;
        let head = self.rows.iter().position(|r| matches!(r, Row::PicksHead));
        let (list, page) = (self.list.clone(), cx.entity().downgrade());
        let watch = canvas(
            move |b, _, cx| {
                let bottom = b.bottom() - px(crate::ui::foot(cx));
                let seen = head
                    .and_then(|h| list.bounds_for_item(h))
                    .is_some_and(|r| r.top() < bottom && r.bottom() > b.top());
                // Prepaint draws nothing new (gpui-fast ignores a notify while drawing): after it.
                cx.defer(move |cx| {
                    let _ = page.update(cx, |p, cx| p.saw_picks(seen, cx));
                });
            },
            |_, _, _, _| {},
        );
        Some(watch.absolute().top_0().left_0().size_full().into_any_element())
    }

    /// The shelf's rows in the list: its header, a suggestion, its foot.
    pub(super) fn picks_row(
        &mut self,
        row: Row,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(p) = &self.picks else { return div().into_any_element() };
        let (tint, r) = (tint(cx), theme::radius_2xl());
        let page = cx.entity().downgrade();
        match row {
            Row::PicksHead => {
                let labels = super::page_width(window, cx) >= 600.;
                div()
                    .px_4()
                    .pt_8()
                    .child(
                        div()
                            .rounded_tl(r)
                            .rounded_tr(r)
                            .when(p.hidden, |d| d.rounded_bl(r).rounded_br(r).py_3())
                            .when(!p.hidden, |d| d.pt_4().pb_2())
                            .bg(tint)
                            .px_2()
                            .child(head(p.hidden, p.loading, false, labels, page, cx)),
                    )
                    .into_any_element()
            }
            Row::Pick(k) => {
                let Some(song) = p.items.get(k).cloned() else { return div().into_any_element() };
                // A new song in this place (the next pick, a fresh batch) fades in.
                let id = SharedString::from(format!("pick-{}-{k}", cx.entity_id()));
                let o = motion::arrive(
                    id,
                    &song.video_id,
                    motion::normal(cx),
                    &motion::enter(cx),
                    window,
                    cx,
                );
                let opts = RowOpts {
                    active: self.now.as_deref() == Some(song.video_id.as_str()),
                    add: Some(p.picked.contains(&song.video_id)),
                    card: true,
                    ..Default::default()
                };
                let loading = p.loading;
                let add = on_add(&page, &song);
                div()
                    .px_4()
                    .child(div().bg(tint).px_2().child(
                        // The old batch stays, dimmed, until the new one is here to replace it.
                        div().opacity(o * if loading { 0.5 } else { 1. }).child(tracks::pick_row(
                            SharedString::from(format!("pick-{k}")),
                            &song,
                            opts,
                            tracks::From::List,
                            Some(add),
                            cx,
                            move |_, cx| {
                                let _ = page.update(cx, |p, cx| p.play_pick(k, cx));
                            },
                        )),
                    ))
                    .into_any_element()
            }
            _ => div()
                .px_4()
                .pb_6()
                .child(
                    div()
                        .rounded_bl(r)
                        .rounded_br(r)
                        .bg(tint)
                        .px_2()
                        .pb_2()
                        .child(body(p, &page, cx)),
                )
                .into_any_element(),
        }
    }
}

/// What a row's Add pill runs.
fn on_add(page: &WeakEntity<DetailPage>, song: &SongItem) -> OnAdd {
    let (page, song) = (page.clone(), song.clone());
    Rc::new(move |cx: &mut App| {
        let _ = page.update(cx, |page, cx| page.add_pick(song.clone(), cx));
    })
}

/// The shelf with no rows: loading, or what failed with its retry.
fn body(p: &Picks, page: &WeakEntity<DetailPage>, cx: &App) -> Div {
    if !p.items.is_empty() {
        return div();
    }
    if p.loading || !p.fetched {
        return div().children((0..5).map(|_| crate::ui::skeleton::row(true)));
    }
    let page = page.clone();
    div()
        .px_2()
        .pb_2()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_3()
        .child(
            div()
                .min_w_0()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(t("library.suggestions_failed")),
        )
        .child(
            button("picks-retry")
                .outline()
                .px_3()
                .flex_none()
                .label(t("common.try_again"))
                .on_click(move |_, _, cx| {
                    let _ = page.update(cx, |p, cx| p.load_picks(cx));
                }),
        )
}

/// The shelf's header: its mark, title and hint, then Refresh and Hide (Show while hidden), and in
/// the tray the way down. `labels` off, the buttons are icons with the word as their tooltip.
fn head(
    hidden: bool,
    loading: bool,
    docked: bool,
    labels: bool,
    page: WeakEntity<DetailPage>,
    cx: &App,
) -> Div {
    let theme = cx.theme();
    let (muted, primary) = (theme.muted_foreground, theme.primary);
    let act = |id: &'static str, name: &'static str, label: String| -> Button {
        let b = if labels {
            button(id).custom(ghost(muted, cx)).icon(Icon::new(Hi(name))).label(label).px_3()
        } else {
            icon_button(id, name, 16., label, muted, cx, |_, _, _| {})
        };
        b.flex_none()
    };
    let go = |f: fn(&mut DetailPage, &mut Context<DetailPage>)| {
        let page = page.clone();
        move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| {
            let _ = page.update(cx, |p, cx| f(p, cx));
        }
    };
    let mut buttons: Vec<AnyElement> = Vec::new();
    if hidden {
        let on = act("picks-show", "ViewIcon", t("library.suggestions_show"));
        let page = page.clone();
        buttons.push(
            on.on_click(move |_, _, cx| {
                let _ = page.update(cx, |p, cx| p.set_picks_hidden(false, docked, cx));
            })
            .into_any_element(),
        );
    } else {
        let refresh = act("picks-refresh", "Refresh01Icon", t("common.refresh"));
        buttons.push(
            refresh.disabled(loading).on_click(go(DetailPage::load_picks)).into_any_element(),
        );
        let page = page.clone();
        buttons.push(
            act("picks-hide", "ViewOffSlashIcon", t("library.suggestions_hide"))
                .on_click(move |_, _, cx| {
                    let _ = page.update(cx, |p, cx| p.set_picks_hidden(true, docked, cx));
                })
                .into_any_element(),
        );
    }
    if docked {
        buttons.push(
            icon_button("picks-close", "ArrowDown01Icon", 16., t("a11y.close"), muted, cx, {
                let page = page.clone();
                move |_, _, cx| {
                    let _ = page.update(cx, |p, cx| p.set_tray(false, cx));
                }
            })
            .flex_none()
            .into_any_element(),
        );
    }
    let mark = div()
        .flex_none()
        .size_9()
        .rounded_full()
        .bg(primary.opacity(0.15))
        .flex()
        .items_center()
        .justify_center()
        .child(icon("LayerAddIcon").size(px(16.)).text_color(primary));
    let words = div()
        .flex_1()
        .min_w_0()
        .child(
            div()
                .truncate()
                .font_family(theme::heading())
                .text_xl()
                .font_weight(FontWeight::BOLD)
                .child(t("library.suggestions")),
        )
        .child(div().truncate().text_xs().text_color(muted).child(t("library.suggestions_hint")));
    div()
        .px_2()
        .when(!hidden, |d| d.mb_2())
        .flex()
        .items_center()
        .gap_4()
        .child(div().flex_1().min_w_0().flex().items_center().gap_3().child(mark).child(words))
        .child(div().flex_none().flex().items_center().gap_1().children(buttons))
}

/// The dock at the page's corner, drawn by the shell above the page and its hovers (rule 12): the
/// pill while the shelf is off screen, the tray once it is opened.
pub(in crate::ui) struct Dock {
    page: WeakEntity<DetailPage>,
    focus: FocusHandle,
    _sub: Subscription,
}

impl Dock {
    pub(super) fn new(page: &Entity<DetailPage>, cx: &mut Context<Self>) -> Self {
        let _sub = cx.observe(page, |_, _, cx| cx.notify());
        Dock { page: page.downgrade(), focus: cx.focus_handle(), _sub }
    }
}

impl Render for Dock {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(page) = self.page.upgrade() else { return div() };
        let pg = page.read(cx);
        let Some(p) = &pg.picks else { return div() };
        let dockable = pg.docked();
        let (open, items, picked, loading) = (p.open, p.items.clone(), p.picked.clone(), p.loading);
        let now = pg.now.clone();
        let eid = cx.entity_id();
        let pill = motion::follow(
            SharedString::from(format!("picks-pill-{eid}")),
            dockable && !open,
            motion::fast(cx),
            motion::enter(cx),
            false,
            window,
            cx,
        );
        let tray = motion::follow(
            SharedString::from(format!("picks-tray-{eid}")),
            dockable && open,
            motion::fast(cx),
            motion::enter(cx),
            false,
            window,
            cx,
        );
        if pill <= 0. && tray <= 0. {
            return div();
        }
        let theme = cx.theme();
        let (fg, muted, border, accent, primary) =
            (theme.foreground, theme.muted_foreground, theme.border, theme.accent, theme.primary);
        // Solid, whatever the theme: rows scroll under it (D47).
        let fill = Hsla { a: 1., ..theme::extra(cx).card };
        let room =
            f32::from(crate::ui::page_size(window).width) - crate::ui::sidebar::width(window);
        let at = div().absolute().right(px(24.)).bottom(px(24. + crate::ui::foot(cx)));
        if tray > 0. {
            let w = (room - 48.).clamp(240., 480.);
            let max_h = (f32::from(crate::ui::page_size(window).height) - 192.).clamp(200., 576.);
            let rows = items.iter().enumerate().map(|(k, song)| {
                let opts = RowOpts {
                    compact: true,
                    active: now.as_deref() == Some(song.video_id.as_str()),
                    add: Some(picked.contains(&song.video_id)),
                    in_place: true,
                    ..Default::default()
                };
                tray_row(k, song.clone(), opts, &self.page)
            });
            let page = self.page.clone();
            return at.child(
                div()
                    .id("picks-tray")
                    .occlude()
                    .track_focus(&self.focus)
                    .on_key_down(move |ev: &KeyDownEvent, _, cx| {
                        if ev.keystroke.key == "escape" {
                            cx.stop_propagation();
                            let _ = page.update(cx, |p, cx| p.set_tray(false, cx));
                        }
                    })
                    .opacity(tray)
                    .w(px(w))
                    .max_h(px(max_h))
                    .flex()
                    .flex_col()
                    .rounded(theme::radius_2xl())
                    .border_1()
                    .border_color(border)
                    .bg(fill)
                    .shadow_xl()
                    .p_2()
                    .pt_3()
                    .text_color(fg)
                    .child(head(false, loading, true, w >= 420., self.page.clone(), cx))
                    .child(
                        div()
                            .id("picks-tray-rows")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .when(loading, |d| d.opacity(0.5))
                            .children(rows),
                    ),
            );
        }
        // The shelf's own mark until the batch is in, then the next picks' covers: the same shelf,
        // pocketed. A cover that changes (a pick brought the next one up) fades in.
        let covers: Vec<AnyElement> = items
            .iter()
            .take(3)
            .enumerate()
            .map(|(i, song)| {
                let id = SharedString::from(format!("picks-pill-cover-{eid}-{i}"));
                let o = motion::arrive(
                    id,
                    &song.video_id,
                    motion::normal(cx),
                    &motion::enter(cx),
                    window,
                    cx,
                );
                div()
                    .flex_none()
                    .rounded_full()
                    .border_2()
                    .border_color(fill)
                    .when(i > 0, |d| d.ml(px(-14.)))
                    .opacity(o)
                    .child(cover(song, 32., px(16.), 96, cx))
                    .into_any_element()
            })
            .collect();
        let lead = if covers.is_empty() {
            div()
                .flex_none()
                .size_8()
                .rounded_full()
                .bg(primary.opacity(0.15))
                .flex()
                .items_center()
                .justify_center()
                .child(icon("LayerAddIcon").size(px(16.)).text_color(primary))
        } else {
            div().flex_none().flex().children(covers)
        };
        let (page, focus) = (self.page.clone(), self.focus.clone());
        at.child(div().opacity(pill).child(motion::hovered("picks-pill", move |h, _, _| {
            h.track(
                div()
                    .id("picks-pill")
                    .occlude()
                    .cursor_pointer()
                    .h(px(44.))
                    .pl_1p5()
                    .pr_4()
                    .flex()
                    .items_center()
                    .gap_2p5()
                    .rounded(theme::radius_4xl())
                    .border_1()
                    .border_color(border)
                    .bg(fill.blend(accent.opacity(h.t)))
                    .shadow_lg()
                    .text_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(fg)
                    .child(lead)
                    .child(div().whitespace_nowrap().child(t("library.suggestions")))
                    .child(icon("ArrowUp01Icon").size(px(16.)).text_color(muted)),
            )
            .on_click(move |_, window, cx| {
                // The tray takes the keys, so Escape closes it.
                window.focus(&focus, cx);
                let _ = page.update(cx, |p, cx| p.set_tray(true, cx));
            })
            .into_any_element()
        })))
    }
}

/// A suggestion in the tray: a row like the shelf's, fading in place (this is a view of its own,
/// above the hover layer).
fn tray_row(k: usize, song: SongItem, opts: RowOpts, page: &WeakEntity<DetailPage>) -> AnyElement {
    let id = gpui::ElementId::from(SharedString::from(format!("tray-pick-{k}")));
    let (page, add) = (page.clone(), on_add(page, &song));
    motion::hovered(id.clone(), move |h, _, cx| {
        let look = Look { t: h.t, ..Look::REST };
        let menu_song = song.clone();
        let row = tracks::row_face_with(&id, &song, opts, look, true, None, Some(add), cx)
            .on_click(move |_, _, cx| {
                let _ = page.update(cx, |p, cx| p.play_pick(k, cx));
            });
        h.track(row)
            .context_menu(move |m, window, cx| {
                tracks::track_menu(m, &menu_song, tracks::From::List, window, cx)
            })
            .into_any_element()
    })
    .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(id: &str) -> SongItem {
        SongItem { video_id: id.into(), ..Default::default() }
    }

    fn ids(items: &[SongItem]) -> Vec<&str> {
        items.iter().map(|s| s.video_id.as_str()).collect()
    }

    #[test]
    fn a_pick_hands_its_place_to_the_next_suggestion() {
        let mut p = Picks::new("PL".into(), None, false, true);
        p.pool = ["a", "b", "c"].map(song).into_iter().collect();
        p.fetched = true;
        p.deal();
        p.pool.push_back(song("d"));
        p.picked.insert("b".into());
        assert!(!p.fold("b"));
        assert_eq!(ids(&p.items), ["a", "d", "c"]);
        // Nothing left to deal: the place closes, and the last one empties the shelf.
        p.picked.insert("a".into());
        assert!(!p.fold("a"));
        assert_eq!(ids(&p.items), ["d", "c"]);
        p.picked.extend(["d".into(), "c".into()]);
        assert!(!p.fold("d"));
        assert!(p.fold("c"));
        assert!(!p.live());
    }

    #[test]
    fn a_refused_pick_goes_back_to_its_place_and_stays() {
        let mut p = Picks::new("PL".into(), None, false, true);
        p.items = ["a", "b"].map(song).into();
        p.picked.insert("x".into());
        p.refused(song("x"), 1);
        assert_eq!(ids(&p.items), ["a", "x", "b"]);
        // Its linger ends after the refusal: nothing moves.
        assert!(!p.fold("x"));
        assert_eq!(ids(&p.items), ["a", "x", "b"]);
    }

    #[test]
    fn a_batch_skips_what_was_offered_or_is_already_in() {
        let seen: HashSet<String> = ["a".into()].into();
        let have: HashSet<String> = ["b".into()].into();
        assert_eq!(ids(&new_rows(&["a", "b", "c"].map(song), &seen, &have)), ["c"]);
    }
}
