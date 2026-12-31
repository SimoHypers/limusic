//! Browse results as the web UI draws them: a card (`MediaCard.svelte`), a shelf of cards or of
//! song rows (`Shelf.svelte`), a grid of cards (`.card-grid`), and what a click on one does
//! (`browse.ts`: open it, play it, queue it).

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    canvas, div, img, linear_color_stop, linear_gradient, point, prelude::*, px, AnyElement, App,
    BoxShadow, ClickEvent, Context, Corners, Div, ElementId, Entity, FontWeight, Hsla, MouseButton,
    Pixels, RenderImage, Rgba, ScrollEvent, ScrollHandle, SharedString, Stateful, Window,
};
use gpui_component::button::{ButtonCustomVariant, ButtonVariants as _};
use gpui_component::menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem, StripButton};
use gpui_component::{ActiveTheme as _, Icon, Sizable as _};
use image::imageops::FilterType;
use innertube::{BrowseItem, SongItem};
use limusic_core::state::{AppState, ON_REPEAT_ID};
use limusic_core::writes::LIKED_MUSIC_ID;

use crate::model::{rest, Library};

use super::detail::Source;
use super::hover::{self, Draw, Look};
use super::nav::{self, Page};
use super::tracks::{self, Hi};
use super::widgets::*;
use super::{covers, motion, room};
use crate::i18n::{t, tf};
use crate::theme;

mod spotlight;
pub(super) use spotlight::{layer, picture_of as shot};
pub use spotlight::{lineup, Poster};

/// A card's slot (`w-40`, the web UI's medium card size).
pub const CARD_W: f32 = 160.;
/// A music video's card: its 16:9 picture.
const WIDE_W: f32 = 256.;
const WIDE_H: f32 = WIDE_W * 9. / 16.;
/// Home's Top picks card: its square cover, and the panel under it.
pub const PICK_W: f32 = 192.;
pub const PICK_TEXT: f32 = 72.;
/// A ranked shelf's number (D60): the room it takes before each cover, and its type size.
const RANK_W: f32 = 88.;
const RANK_PX: f32 = 72.;
/// A lead card (D60): as tall as a card with its caption, its square cover beside a panel.
pub const LEAD_H: f32 = 208.;
const LEAD_W: f32 = 440.;
/// A calm shelf's card (Listen again, D60): a bigger cover, fewer to a screen.
const LARGE_W: f32 = 200.;
/// A playlist tile (D60): two card slots wide, its cover inset at the left.
const TILE_W: f32 = 2. * CARD_W + GAP;
const TILE_H: f32 = 112.;
/// A banner: a playlist's cover filling a 16:9 card (D62).
const BANNER_W: f32 = 320.;
/// A mix card (D63): its picture cropped to 16:9 over a panel this tall.
const MIX_W: f32 = 288.;
const MIX_TEXT: f32 = 76.;
/// An editorial card (`Shape::Feature`): an artist's photograph with their newest release on it.
const FEATURE_W: f32 = 440.;
const FEATURE_H: f32 = 260.;
/// How much a Home row too short for the page's width may grow its cards to reach its right edge.
const GROW: f32 = 1.6;
/// A song tile in Quick picks' grid (D61), and how many stand in a column. The play button is the
/// cover's own, so the cover is the button with 8px round it.
const GRID_W: f32 = 300.;
const GRID_H: f32 = 64.;
const GRID_ART: f32 = 48.;
const GRID_ROWS: usize = 4;

/// A song card as the queue takes it (`asSong`): the links, the album and the upload flag ride
/// along, or the player bar's artist and the menu's "Go to album" have nothing to open.
pub fn as_song(i: &BrowseItem) -> SongItem {
    SongItem {
        video_id: i.id.clone(),
        title: i.title.clone(),
        artists: i.subtitle.clone().unwrap_or_default(),
        artist_runs: i.artist_runs.clone(),
        artist_id: i.artist_runs.iter().find_map(|r| r.id.clone()),
        duration: i.duration.clone(),
        album_id: i.album_id.clone(),
        thumbnail: i.thumbnail.clone(),
        explicit: i.explicit,
        is_upload: i.is_upload,
        ..Default::default()
    }
}

/// The primary click: a song plays, everything else opens its page (`openItem`).
pub fn open_item(item: &BrowseItem, cx: &mut App) {
    let id = item.id.clone();
    match item.kind {
        "song" => play_song(as_song(item), cx),
        // Files on disk have no channel behind them: a local artist opens as an album page.
        "artist" if id.starts_with(limusic_core::local::ARTIST_PREFIX) => {
            nav::go(Page::Album(id), cx)
        }
        "artist" => nav::go(Page::Artist(id), cx),
        "album" => nav::go(Page::Album(id), cx),
        _ => nav::go(Page::Playlist(id), cx),
    }
}

pub fn play_song(song: SongItem, cx: &mut App) {
    nav::open_player(cx);
    nav::run(cx, move |st| Box::pin(async move { st.play_song(song).await }));
}

/// Play the whole thing without opening it (`playItem`): an album or playlist is fetched first and
/// becomes the queue, its radio seeding autoplay; the player opens once it is in hand. From a
/// card's play button (`card`), that button shows the loader until the first song has started.
pub fn play_item(item: &BrowseItem, shuffle: bool, card: Option<ElementId>, cx: &mut App) {
    if item.kind == "song" {
        return play_song(as_song(item), cx);
    }
    if let Some(card) = &card {
        hover::hold(cx, card, true);
    }
    let (kind, id, title) = (item.kind, item.id.clone(), item.title.clone());
    let art = item.thumbnail.clone();
    let st = nav::state(cx);
    let source = item.clone();
    let fetch = {
        let st = st.clone();
        limusic_core::rt::spawn(async move {
            let got = if kind == "album" {
                limusic_core::pages::album(&st, id.clone())
                    .await
                    .map(|a| (a.items, a.playlist_id, rest(a.continuation, None)))
            } else {
                // On Repeat is built here: it has no radio to seed autoplay with.
                let source = (id != ON_REPEAT_ID).then(|| id.clone());
                limusic_core::pages::playlist(&st, id.clone(), None, None)
                    .await
                    .map(|p| (p.items, source, rest(p.continuation, p.subtitle.as_deref())))
            };
            got.map_err(|e| {
                tracing::warn!("could not play {id}: {e}");
                t("toasts.could_not_play")
            })
        })
    };
    cx.spawn(async move |cx| {
        let failed = match fetch.await.unwrap_or_else(|e| Err(e.to_string())) {
            Ok((items, from, more)) => {
                // Only a play that started goes to Jump back in.
                super::home::note_recent(&st, &source);
                cx.update(|cx| {
                    if kind == "album" {
                        remember_album(&source.id, from.as_deref());
                    }
                    super::queue::remember_art(&title, art, cx);
                    nav::open_player(cx)
                });
                let _ = limusic_core::rt::spawn(async move {
                    st.play_tracks(items, None, from, Some(title), shuffle, more, None).await
                })
                .await;
                None
            }
            Err(e) => Some(e),
        };
        cx.update(|cx| {
            if let Some(card) = &card {
                hover::hold(cx, card, false);
            }
            if let Some(e) = failed {
                super::toast::error(cx, e);
            }
        });
    })
    .detach();
}

/// Queue the whole thing without opening it (`enqueueItem`): next, or at the end.
fn enqueue_item(item: &BrowseItem, next: bool, cx: &mut App) {
    if item.kind == "song" {
        return nav::enqueue(cx, vec![as_song(item)], next, None, None);
    }
    let (kind, id, title) = (item.kind, item.id.clone(), item.title.clone());
    // Its block in the queue is named as the card is, so its heading and "Playing from" find this.
    super::queue::remember_art(&title, item.thumbnail.clone(), cx);
    nav::try_run(cx, move |st| async move {
        let got = if kind == "album" {
            limusic_core::pages::album(&st, id.clone())
                .await
                .map(|a| (a.items, a.playlist_id, rest(a.continuation, None)))
        } else {
            let source = (id != ON_REPEAT_ID).then(|| id.clone());
            limusic_core::pages::playlist(&st, id.clone(), None, None)
                .await
                .map(|p| (p.items, source, rest(p.continuation, p.subtitle.as_deref())))
        };
        let (items, source, more) = got.map_err(|e| {
            tracing::warn!("could not queue {id}: {e}");
            t("toasts.could_not_queue")
        })?;
        Ok(enqueue(&st, (items, source, title, more), next).await)
    });
}

/// A page's own list in the queue, next or at the end, as a card's is.
pub(super) fn enqueue_list(src: Source, next: bool, cx: &App) {
    if !src.0.is_empty() {
        nav::try_run(cx, move |st| async move { Ok(enqueue(&st, src, next).await) });
    }
}

/// A whole list into the queue as one block. Answers the toast to show, if any.
async fn enqueue(
    st: &Arc<AppState>,
    (items, source, title, more): Source,
    next: bool,
) -> Option<String> {
    // Into an empty queue (after Clear entire queue) it plays as the queue, as Play would:
    // queued, it would have no playlist behind it for autoplay's radio or dynamic shuffle.
    if st.playback_snapshot().await["now"].is_null() && !st.lt.is_guest().await {
        st.play_tracks(items, None, source, Some(title), false, more, None).await;
        return None;
    }
    nav::add(st, items, next, Some(title), more).await
}

/// A card's menu (`ItemMenu.svelte`): a song's is the track menu; an album's or playlist's plays,
/// shuffles, queues it or starts its radio; an artist's starts the artist's radio. Saving it to the
/// library and Share sit in a strip of buttons on top when both are there, Share is last otherwise.
pub fn item_menu(
    menu: PopupMenu,
    item: &BrowseItem,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    item_menu_and(menu, item, |m| m, window, cx)
}

/// [`item_menu`] with `more` (the sidebar's Pin to top) after its own entries.
pub fn item_menu_and(
    menu: PopupMenu,
    item: &BrowseItem,
    more: impl FnOnce(PopupMenu) -> PopupMenu,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let library = library_button(item, cx);
    item_menu_with(menu, item, library, None, more, window, cx)
}

/// What a page's own menu asks for the whole list: Play (true: shuffled), or the queue (true: next).
#[derive(Clone, Copy)]
pub enum Whole {
    Play(bool),
    Queue(bool),
}

/// Runs a [`Whole`] on the page, in the sort on screen, instead of fetching the list anew.
pub type OnPage = Rc<dyn Fn(Whole, &mut App)>;

/// A card's library button (`PlaylistMenu.svelte`): save it or take it back out. Signed in, that
/// is the account's library; signed out, this machine's (`limusic_core::saved`), and a card saved
/// here can always leave it. Your own playlists, uploads and Liked Music are in the library by being
/// what they are, and so is an artist in Library > Artists, which is built from your songs: those
/// offer none.
fn library_button(item: &BrowseItem, cx: &App) -> Option<StripButton> {
    let st = nav::state(cx);
    let onyt = !item.id.starts_with("LOCAL") && item.id != ON_REPEAT_ID;
    if !onyt || !limusic_core::saved::savable(item.kind) {
        return None;
    }
    let library = cx.global::<nav::Ui>().library.clone();
    let lib = library.read(cx);
    let here = lib.saved.iter().any(|s| s.id == item.id);
    let owned = !here
        && st.it.is_logged_in()
        && (item.id == LIKED_MUSIC_ID
            || item.is_upload
            || item.kind == "artist"
            || (item.kind == "playlist" && {
                let me =
                    st.account_snapshot()["name"].as_str().map(str::trim).unwrap_or("").to_owned();
                // The library's own row wins: a card from a home shelf carries a different subtitle.
                let row = lib.playlists.iter().find(|p| p.id == item.id).unwrap_or(item);
                !me.is_empty()
                    && super::playlists::owned_by(row.subtitle.as_deref().unwrap_or(""), &me)
            }));
    let saved = lib.has(item);
    if saved && owned {
        return None;
    }
    let (label, icon) = match saved {
        false => ("library.save_to_library", "BookPlusIcon"),
        true => ("library.remove_from_library", "BookmarkCheck02Icon"),
    };
    let card = item.clone();
    Some(StripButton::new(Hi(icon), t(label), saved, move |_, _, cx| {
        set_in_library(card.clone(), !saved, library.clone(), cx)
    }))
}

/// Save a card to the library or take it out (`addToLibrary`, `removeFromLibrary`): the library's
/// lists change at once. Signed out it is this machine's library, and done. Signed in it is the
/// account's, a row saved on this machine going with it, and all of it goes back if YouTube says
/// no.
pub(super) fn set_in_library(card: BrowseItem, save: bool, library: Entity<Library>, cx: &mut App) {
    let st = nav::state(cx);
    let account = st.it.is_logged_in();
    let here = library.read(cx).saved.iter().any(|s| s.id == card.id);
    let local = !account || (here && !save);
    if local {
        limusic_core::saved::set(&st.db, &card, save);
    }
    // What changed, to undo: the card added, or the library's own row taken out and where it was
    // (a home card can carry another subtitle).
    let (added, removed) = library.update(cx, |l, cx| {
        if local {
            l.saved = limusic_core::saved::list(&st.db);
        }
        let at = l.list_mut(card.kind).iter().position(|i| i.id == card.id);
        let added = save && at.is_none();
        if added && local {
            l.merge_saved();
        } else if added {
            l.list_mut(card.kind).push(card.clone());
        }
        let removed = at.filter(|_| !save).map(|at| (at, l.list_mut(card.kind).remove(at)));
        cx.notify();
        (added, removed)
    });
    let done =
        |save| t(if save { "library.saved_to_library" } else { "toasts.removed_from_library" });
    if !account {
        super::toast::success(cx, done(save));
        return;
    }
    let (kind, id) = (card.kind, card.id.clone());
    let job = limusic_core::rt::spawn(async move {
        limusic_core::writes::set_in_library(&st, kind, &id, save).await
    });
    cx.spawn(async move |cx| {
        let answer = job.await.unwrap_or_else(|e| Err(e.to_string()));
        let _ = cx.update(|cx| match answer {
            Ok(_) if !save => super::toast::success(cx, done(false)),
            Ok(true) => super::toast::success(cx, done(true)),
            Ok(false) => super::toast::success(cx, t("toasts.already_in_library")),
            Err(e) => {
                let db = nav::state(cx).db.clone();
                if local {
                    limusic_core::saved::set(&db, &card, true);
                }
                library.update(cx, |l, cx| {
                    if local {
                        l.saved = limusic_core::saved::list(&db);
                    }
                    let list = l.list_mut(card.kind);
                    if added {
                        list.retain(|i| i.id != card.id);
                    }
                    // Not over a save made since, which already put it back.
                    if let Some((at, row)) =
                        removed.filter(|_| !list.iter().any(|i| i.id == card.id))
                    {
                        list.insert(at.min(list.len()), row);
                    }
                    cx.notify();
                });
                super::toast::error(cx, e);
            }
        });
    })
    .detach();
}

/// A page's ⋮: the item's own entries, played and queued by the page itself, then what only the page can act on (`page`): "Save to
/// playlist" for a whole album or list, the library row for a playlist.
pub fn item_menu_then(
    menu: PopupMenu,
    item: &BrowseItem,
    on_page: OnPage,
    page: impl FnOnce(PopupMenu) -> PopupMenu,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    item_menu_with(menu, item, None, Some(on_page), page, window, cx)
}

/// The menu of `item`, with `library` beside Share in the strip.
fn item_menu_with(
    menu: PopupMenu,
    item: &BrowseItem,
    library: Option<StripButton>,
    on_page: Option<OnPage>,
    page: impl FnOnce(PopupMenu) -> PopupMenu,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    if item.kind == "song" {
        return tracks::track_menu(menu, &as_song(item), tracks::From::List, window, cx);
    }
    let share = super::share::ShareItem::from(item);
    let strip = library.map(|library| {
        let share = share.clone();
        PopupMenuItem::Strip(vec![
            library,
            StripButton::new(Hi("Share08Icon"), t("player.share"), false, move |_, window, cx| {
                super::share::open(&share, window, cx)
            }),
        ])
    });
    let entry = |label: String, icon: &'static str, f: Rc<dyn Fn(&mut App)>| {
        PopupMenuItem::new(label)
            .icon(Icon::new(Hi(icon)))
            .on_click(move |_: &ClickEvent, _: &mut Window, cx: &mut App| f(cx))
    };
    let has_strip = strip.is_some();
    let mut menu = menu.min_w(px(240.));
    if let Some(strip) = strip {
        menu = menu.item(strip).separator();
    }
    let local = item.id.starts_with("LOCAL");
    if item.kind != "artist" {
        let name = tracks::clip(&item.title);
        let named = |key: &str| tf(key, &[("name", &name)]);
        for (label, icon, shuffle) in [
            (named("player.play_named"), "PlayIcon", false),
            (named("player.shuffle_named"), "ShuffleIcon", true),
        ] {
            let (it, page) = (item.clone(), on_page.clone());
            let play = Rc::new(move |cx: &mut App| match &page {
                Some(page) => page(Whole::Play(shuffle), cx),
                None => play_item(&it, shuffle, None, cx),
            });
            menu = menu.item(entry(label, icon, play));
        }
        menu = menu.separator();
        for (label, icon, next) in [
            (t("player.play_next"), "ArrowUpNarrowWideIcon", true),
            (t("player.add_to_queue"), "ArrowDownWideNarrowIcon", false),
        ] {
            let (it, page) = (item.clone(), on_page.clone());
            let add = Rc::new(move |cx: &mut App| match &page {
                Some(page) => page(Whole::Queue(next), cx),
                None => enqueue_item(&it, next, cx),
            });
            menu = menu.item(entry(label, icon, add));
        }
    }
    if !local && item.id != ON_REPEAT_ID {
        let (kind, id, name) = (item.kind, item.id.clone(), item.title.clone());
        menu = menu.item(entry(
            t("player.start_radio"),
            "Radio02Icon",
            Rc::new(move |cx| nav::start_radio(cx, kind, id.clone(), Some(name.clone()))),
        ));
    }
    // Artist cards only (the web's `kind === 'artist'`): an album or playlist card's artist line
    // is a composed subtitle, and there is no reliable identity in it to block by.
    if !local && item.kind == "artist" {
        let (id, name) = (Some(item.id.clone()), item.title.clone());
        // One the lists missed, while the filter is on (D128).
        if super::ai::on(cx) && !super::ai::card_is(item, cx) {
            let (id, name) = (id.clone(), name.clone());
            menu = menu.item(entry(
                t("ai.mark"),
                "AiAudioIcon",
                Rc::new(move |cx| super::ai::mark(cx, id.clone(), name.clone())),
            ));
        }
        menu = menu.item(entry(
            t("player.block_artist"),
            "UserBlock01Icon",
            Rc::new(move |cx| nav::block_artist(cx, id.clone(), name.clone())),
        ));
    }
    menu = super::shortcuts::menu_entry(menu, item, cx);
    menu = super::folders::menu_entry(menu, item, window, cx);
    // An album's artist, where a card or a page names one with a page of its own.
    menu = menu.separator();
    let artist = item.artist_runs.iter().find_map(|r| r.id.clone());
    if let Some(id) = artist.filter(|_| item.kind == "album") {
        let go = Rc::new(move |cx: &mut App| nav::go(Page::Artist(id.clone()), cx));
        menu = menu.item(entry(t("player.go_to_artist"), "UserListIcon", go));
    }
    menu = super::share::copy_entry(menu, share.clone());
    let artists = item.artist_runs.iter().filter(|r| r.id.is_some()).map(|r| r.text.clone());
    menu = super::share::copy_names(
        menu,
        std::iter::once(item.title.clone()).chain(artists),
        window,
        cx,
    );
    let menu = page(menu);
    if has_strip {
        return menu;
    }
    super::share::share_entry(menu, share)
}

/// A card (D57): the cover filling the card's width (round for an artist) under a
/// hairline, the title and the subtitle under it. A click opens it; a right-click or the ⋯ opens
/// its menu. A playlist is a card like any other: the stack of sheets behind it is gone.
///
/// The page draws it at rest and never redraws it for the pointer: the hover is drawn over it by
/// the hover layer (`hover.rs`): the picture dims a little and the play button (bottom left) and
/// the ⋯ (bottom right) fade in over it. Nothing zooms, lifts or moves. Where the buttons are
/// drawn, the page's card keeps two bare, unseen hit areas: no kit button and no hover style, since
/// either makes GPUI redraw the whole page when the pointer crosses it (D24).
///
/// Its picture is `w` by `h`: a music video's is 16:9, as wide as the frame it came in.
fn sized(item: &BrowseItem, id: ElementId, w: f32, h: f32, tag: Tag, cx: &App) -> AnyElement {
    surface(item, id, cx, move |item, id, look, live, on, cx| {
        face(item, id, look, live, on, w, h, tag, cx)
    })
}

/// A word on a card's picture, at its bottom right as YouTube's LIVE (D63).
#[derive(Clone, Copy, PartialEq)]
enum Tag {
    None,
    /// `item.play_count`, as "50 plays" (Heavy rotation).
    Plays,
    /// STATION, in the danger red: a live stream (Stations).
    Station,
    /// `item.duration`, where a video's picture has it.
    Length,
}

/// `tag` on a picture whose ⋯ fades in over the same corner: it fades out as the ⋯ comes, `fade` of
/// the way in.
fn tag_on(tag: Tag, item: &BrowseItem, fade: f32, cx: &App) -> Option<Div> {
    let theme = cx.theme();
    let (word, fill, ink) = match tag {
        Tag::None => return None,
        // White on black over the cover's own colour, as Top picks' words are.
        Tag::Plays => (
            tf("library.play_count", &[("count", item.play_count.as_deref()?)]),
            gpui::black().opacity(0.6),
            gpui::white(),
        ),
        Tag::Station => (t("home.station").to_uppercase(), theme.danger, theme.danger_foreground),
        Tag::Length => (item.duration.clone()?, gpui::black().opacity(0.6), gpui::white()),
    };
    Some(
        div()
            .absolute()
            .bottom_2()
            .right_2()
            .px_1p5()
            .py_0p5()
            .rounded(theme::radius_sm())
            .bg(fill)
            .text_size(px(10.5))
            .font_weight(FontWeight::BOLD)
            .text_color(ink)
            .opacity(1. - fade)
            .child(word),
    )
}

/// A card surface whose face, at rest and as the hover layer's lit copy, is one function:
/// `face(item, id, look, live, on, cx)` (D24). `on` is read here, while the page builds its row,
/// so the lit copy marks what its card marked.
fn surface<F>(item: &BrowseItem, id: ElementId, cx: &App, face: F) -> AnyElement
where
    F: Fn(&BrowseItem, &ElementId, Look, bool, bool, &App) -> Stateful<Div> + 'static,
{
    let face = Rc::new(face);
    let (copy, key, on, f) = (item.clone(), id.clone(), playing(item), face.clone());
    let draw: Draw =
        Rc::new(move |look, _, cx| f(&copy, &key, look, false, on, cx).into_any_element());
    let menu = item.clone();
    hover::report_card(face(item, &id, Look::REST, true, on, cx), id, draw)
        .context_menu(move |m, window, cx| item_menu(m, &menu, window, cx))
        .into_any_element()
}

/// A tile (D62, D68): a small lead card, in its own cover's light. Wider and lower than a card; no
/// sheets stacked behind it (D57).
fn tile(
    item: &BrowseItem,
    tint: Hsla,
    lit: Option<Lit>,
    w: f32,
    id: ElementId,
    cx: &App,
) -> AnyElement {
    surface(item, id, cx, move |item, id, look, live, on, cx| {
        lead_face(item, tint, lit.clone(), id, look, live, on, w, TILE_H, cx)
    })
}

/// A banner (D62): the cover filling a 16:9 card, its own colour running down from the top where
/// the title sits in the heading face; play and the ⋯ over the picture's foot.
fn banner(item: &BrowseItem, tint: Hsla, w: f32, id: ElementId, cx: &App) -> AnyElement {
    surface(item, id, cx, move |item, id, look, live, on, cx| {
        banner_face(item, tint, w, id, look, live, on, cx)
    })
}

#[allow(clippy::too_many_arguments)]
fn banner_face(
    item: &BrowseItem,
    tint: Hsla,
    w: f32,
    id: &ElementId,
    look: Look,
    live: bool,
    on: bool,
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    let (bg, fg, primary) = (theme.background, theme.foreground, theme.primary);
    let (radius, white) = (theme::radius_xl(), gpui::white());
    let h = (w * 9. / 16.).round();
    let wash = linear_gradient(
        180.,
        linear_color_stop(tint.opacity(0.95), 0.),
        linear_color_stop(tint.opacity(0.), 0.7),
    );
    let sub = item.subtitle.clone().filter(|s| !s.is_empty());
    let open = item.clone();
    div()
        .id(id.clone())
        .relative()
        .w(px(w))
        .h(px(h))
        .flex_none()
        .rounded(radius)
        // Opaque, so the hover layer's copy covers the card under it.
        .bg(tint)
        .when(live, |d| d.cursor_pointer().on_click(move |_, _, cx| open_item(&open, cx)))
        .child(div().absolute().inset_0().child(photo(item, w, h, radius, "MusicNote01Icon", cx)))
        .child(div().absolute().inset_0().rounded(radius).bg(wash))
        .when(!live, |d| d.child(dim(radius, look.t)))
        .child(
            div()
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .px_4()
                .pt_3()
                .flex()
                .flex_col()
                .gap_0p5()
                .child(
                    div()
                        .font_family(theme::heading())
                        .text_lg()
                        .font_weight(FontWeight::BOLD)
                        .line_clamp(2)
                        .text_color(if on { primary } else { white })
                        .child(item.title.clone()),
                )
                .children(sub_line(item, sub, white.opacity(0.75), cx).map(|d| d.text_xs())),
        )
        .child(play_spot(item, id, live, look, cx))
        .child(more_spot(id, live, look.t, 8., h - 40., bg.opacity(0.9), fg))
        .child(if on { ring(radius, primary) } else { hairline(radius, white) })
}

/// A song in Quick picks' grid (D61): a small cover beside the title and artist, a hairline under
/// it unless it ends its column. The cover dims and takes the play button as a card's does, and the
/// ⋯ fades in at the right.
fn song_tile(item: &BrowseItem, last: bool, id: ElementId, cx: &App) -> AnyElement {
    surface(item, id, cx, move |item, id, look, live, on, cx| {
        song_tile_face(item, id, look, live, on, last, cx)
    })
}

fn song_tile_face(
    item: &BrowseItem,
    id: &ElementId,
    look: Look,
    live: bool,
    on: bool,
    last: bool,
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    let (bg, fg, primary) = (theme.background, theme.foreground, theme.primary);
    let radius = theme::radius_md();
    let song = SongItem { thumbnail: item.thumbnail.clone(), ..Default::default() };
    let open = item.clone();
    div()
        .id(id.clone())
        .relative()
        .w(px(GRID_W))
        .h(px(GRID_H))
        .flex_none()
        .flex()
        .items_center()
        .gap_3()
        .when(!last, |d| d.border_b_1().border_color(fg.opacity(0.06)))
        // Opaque over the tile it covers; over Home's header canvas the layer paints the base.
        .when(!live && !hover::under(), |d| d.bg(bg))
        .when(live, |d| d.cursor_pointer().on_click(move |_, _, cx| open_item(&open, cx)))
        .child(
            div()
                .relative()
                .size(px(GRID_ART))
                .flex_none()
                .child(div().absolute().inset_0().child(cover(&song, GRID_ART, radius, 120, cx)))
                // A bare play mark on the dimmed cover, no disc (the maintainer's call): the
                // whole tile plays, so the mark needs no hit area of its own.
                .when(!live, |d| {
                    d.child(
                        div()
                            .absolute()
                            .inset_0()
                            .rounded(radius)
                            .bg(gpui::black().opacity(0.45 * look.t)),
                    )
                    .child(motion::reveal(
                        div()
                            .absolute()
                            .inset_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon("PlayIcon").size(px(20.)).text_color(gpui::white())),
                        look.play,
                    ))
                })
                .child(if on { ring(radius, primary) } else { hairline(radius, fg) }),
        )
        // Room at the right for the ⋯, so it never lands on the words.
        .child(div().flex_1().min_w_0().pr_10().child(caption(item, false, true, on, cx)))
        .child(more_spot(id, live, look.t, 0., (GRID_H - 32.) / 2., bg.opacity(0.9), fg))
}

/// The Library's list view: an album, artist or playlist as a row. The cover (round for an artist)
/// plays it, the rest of the row opens it, and `note` (when it was last played, how often) sits
/// before the ⋯. A row's hover, not a card's: a pointer crosses many on its way down (D24).
pub fn list_row(
    item: &BrowseItem,
    id: impl Into<ElementId>,
    note: Option<String>,
    cx: &App,
) -> AnyElement {
    let id = id.into();
    let (copy, key, on, said) = (item.clone(), id.clone(), playing(item), note.clone());
    let draw: Draw = Rc::new(move |look, _, cx| {
        list_face(&copy, &key, look, false, on, said.as_deref(), cx).into_any_element()
    });
    let menu = item.clone();
    hover::report(list_face(item, &id, Look::REST, true, on, note.as_deref(), cx), id, draw)
        .context_menu(move |m, window, cx| item_menu(m, &menu, window, cx))
        .into_any_element()
}

/// How tall a [`list_row`] is, and its cover's side.
pub const LIST_H: f32 = 64.;
const LIST_ART: f32 = 48.;

fn list_face(
    item: &BrowseItem,
    id: &ElementId,
    look: Look,
    live: bool,
    on: bool,
    note: Option<&str>,
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    let (bg, fg, muted, primary) =
        (theme.background, theme.foreground, theme.muted_foreground, theme.primary);
    let round = item.kind == "artist";
    let radius = if round { px(LIST_ART / 2.) } else { theme::radius_md() };
    let art = if item.id == ON_REPEAT_ID {
        div()
            .size(px(LIST_ART))
            .rounded(radius)
            .bg(bg.blend(primary.opacity(0.1)))
            .flex()
            .items_center()
            .justify_center()
            .child(icon("ListRestartIcon").size(px(20.)).text_color(primary))
            .into_any_element()
    } else {
        let song = SongItem { thumbnail: item.thumbnail.clone(), ..Default::default() };
        cover(&song, LIST_ART, radius, 120, cx)
    };
    let (it, card) = (item.clone(), id.clone());
    let cover_box = div()
        .relative()
        .size(px(LIST_ART))
        .flex_none()
        .child(div().absolute().inset_0().child(art))
        .child(if on { ring(radius, primary) } else { hairline(radius, fg) })
        // The page's row: the cover is the play button, a bare hit area (an artist opens, as its
        // card does). The copy: a bare white mark on the dimmed cover, as Quick picks' tiles.
        .when(live && !round, |d| {
            d.child(
                div()
                    .id(SharedString::from(format!("{id}-play")))
                    .absolute()
                    .inset_0()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        if !hover::held(cx, &card) {
                            toggle_or_play(&it, Some(card.clone()), cx)
                        }
                    }),
            )
        })
        .when(!live && !round, |d| {
            let mark = match look.busy {
                Some(since) => {
                    motion::loader(since, 20., gpui::white(), motion::still(cx)).into_any_element()
                }
                None => {
                    icon(play_icon(item)).size(px(18.)).text_color(gpui::white()).into_any_element()
                }
            };
            d.child(
                div().absolute().inset_0().rounded(radius).bg(gpui::black().opacity(0.45 * look.t)),
            )
            .child(motion::reveal(
                div().absolute().inset_0().flex().items_center().justify_center().child(mark),
                look.play.max(look.busy.map_or(0., |_| 1.)),
            ))
        });
    let open = item.clone();
    div()
        .id(id.clone())
        .relative()
        .w_full()
        .h(px(LIST_H))
        .px_2()
        .flex()
        .items_center()
        .gap_3()
        .rounded(theme::radius_lg())
        // Opaque over the row it covers, the accent's wash over it as the pointer comes (D24).
        .when(!live, |d| d.bg(bg.blend(theme.accent.opacity(look.t))))
        .when(live, |d| d.cursor_pointer().on_click(move |_, _, cx| open_item(&open, cx)))
        .child(cover_box)
        .child(div().flex_1().min_w_0().child(caption(item, false, true, on, cx)))
        // Clear of the ⋯, which fades in over the row's end.
        .children(
            note.map(|n| div().flex_none().pr_10().text_xs().text_color(muted).child(n.to_owned())),
        )
        .when(note.is_none(), |d| d.child(div().flex_none().w_10()))
        .child(more_spot(id, live, look.t, 8., (LIST_H - 32.) / 2., bg.opacity(0.9), fg))
}

/// A ranked shelf's card (Trending, D60): its place as big type before the cover, the type
/// carrying the data, then the card. `rank` counts from 1.
fn ranked(item: &BrowseItem, rank: usize, id: ElementId, cx: &App) -> AnyElement {
    // Two digits at full size are wider than the slot and wrapped: smaller, on the same foot.
    let size = match rank {
        ..10 => RANK_PX,
        ..100 => RANK_PX * 0.72,
        _ => RANK_PX * 0.5,
    };
    surface(item, id, cx, move |item, id, look, live, on, cx| {
        let theme = cx.theme();
        let ink = if on { theme.primary } else { theme.muted_foreground.opacity(0.6) };
        div()
            .id(id.clone())
            .relative()
            .flex_none()
            .pl(px(RANK_W))
            // Opaque like the card's copy, or the page's number shows through the lit one.
            .when(!live && !hover::under(), |d| d.bg(theme.background))
            .child(
                div()
                    .absolute()
                    // The digits' foot on the cover's: a line box puts the baseline about three
                    // quarters down.
                    .top(px(CARD_W - size * 0.78))
                    .left_0()
                    .w(px(RANK_W))
                    .pr_2()
                    .text_right()
                    .whitespace_nowrap()
                    .font_family(theme::heading())
                    .text_size(px(size))
                    .line_height(px(size))
                    .font_weight(FontWeight::BOLD)
                    .text_color(ink)
                    .child(rank.to_string()),
            )
            .child(face(item, id, look, live, on, CARD_W, CARD_W, Tag::None, cx))
    })
}

/// A card drawn at `look`, its picture `w` by `h`. `live` is the page's card: it takes the clicks
/// and holds the real buttons, see-through. Otherwise it is the hover layer's copy: opaque, so it
/// covers the card under it exactly, and inert, its buttons only drawn. `on`: what it holds is
/// playing (`playing`).
#[allow(clippy::too_many_arguments)]
fn face(
    item: &BrowseItem,
    id: &ElementId,
    look: Look,
    live: bool,
    on: bool,
    w: f32,
    h: f32,
    tag: Tag,
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    let (bg, fg) = (theme.background, theme.foreground);
    let primary = theme.primary;
    let round = item.kind == "artist" && w == h;
    let radius = if round { px(w / 2.) } else { theme::radius_lg() };
    let art = if item.id == ON_REPEAT_ID {
        div()
            .size(px(w))
            .rounded(radius)
            .bg(bg.blend(primary.opacity(0.1)))
            .flex()
            .items_center()
            .justify_center()
            .child(icon("ListRestartIcon").size(px(40.)).text_color(primary))
            .into_any_element()
    } else if w == h {
        let song = SongItem { thumbnail: item.thumbnail.clone(), ..Default::default() };
        cover(&song, w, radius, 400, cx)
    } else {
        photo(item, w, h, radius, "Video01Icon", cx)
    };
    let play = (!round).then(|| play_spot(item, id, live, look, cx));
    let cover_box = div()
        .relative()
        .w(px(w))
        .h(px(h))
        .flex_none()
        .child(div().absolute().inset_0().child(art))
        .when(!live, |d| d.child(dim(radius, look.t)))
        .child(if on { ring(radius, primary) } else { hairline(radius, fg) })
        .when(on, |d| d.child(now_badge(cx)))
        .children(tag_on(tag, item, look.t, cx))
        .children(play)
        .child(more_spot(id, live, look.t, 8., h - 40., bg.opacity(0.9), fg));
    let open = item.clone();
    div()
        .id(id.clone())
        .relative()
        .w(px(w))
        .flex_none()
        .flex()
        .flex_col()
        .gap_2()
        // Opaque over the card it covers; over Home's header canvas the layer paints the base (D24).
        .when(!live && !hover::under(), |d| d.bg(bg))
        .when(live, |d| d.cursor_pointer().on_click(move |_, _, cx| open_item(&open, cx)))
        .child(cover_box)
        .child(match tag {
            Tag::Length => caption(&watched(item), round, true, on, cx),
            _ => caption(item, round, true, on, cx),
        })
}

/// `item` with its views after its channel, as a search's videos have them: for a caption only,
/// since a card that plays is named by its subtitle.
fn watched(item: &BrowseItem) -> BrowseItem {
    let line = [item.subtitle.as_deref(), item.play_count.as_deref()];
    let line = line.into_iter().flatten().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" • ");
    BrowseItem { subtitle: Some(line).filter(|l| !l.is_empty()), ..item.clone() }
}

/// A video as its own picture, `w` by `h`, the name and the channel set on the foot of it: what a
/// mosaic of them is built from (Search's All). The whole tile plays it.
pub(super) fn video_tile(item: &BrowseItem, w: f32, h: f32, id: ElementId, cx: &App) -> AnyElement {
    surface(item, id, cx, move |item, id, look, live, on, cx| {
        video_face(item, w, h, id, look, live, on, cx)
    })
}

#[allow(clippy::too_many_arguments)]
fn video_face(
    item: &BrowseItem,
    w: f32,
    h: f32,
    id: &ElementId,
    look: Look,
    live: bool,
    on: bool,
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    let (radius, white, black) = (theme::radius_xl(), gpui::white(), gpui::black());
    let big = w >= 400.;
    // YouTube sends a list's still 400 px wide; the big one asks for the whole of it.
    let still = item.thumbnail.as_deref().filter(|u| big && u.contains("i.ytimg.com"));
    let still = still.and_then(|u| u.split('?').next()).map(str::to_owned);
    let art = BrowseItem { thumbnail: still.or(item.thumbnail.clone()), ..item.clone() };
    let scrim = linear_gradient(
        180.,
        linear_color_stop(black.opacity(0.), if big { 0.4 } else { 0.2 }),
        linear_color_stop(black.opacity(0.88), 1.),
    );
    let line = watched(item).subtitle;
    let open = item.clone();
    div()
        .id(id.clone())
        .relative()
        .w(px(w))
        .h(px(h))
        .flex_none()
        .rounded(radius)
        // Opaque, so the hover layer's copy covers the tile under it.
        .bg(theme.muted)
        .when(live, |d| d.cursor_pointer().on_click(move |_, _, cx| open_item(&open, cx)))
        .child(div().absolute().inset_0().child(photo(&art, w, h, radius, "Video01Icon", cx)))
        .child(div().absolute().inset_0().rounded(radius).bg(scrim))
        .when(!live, |d| {
            d.child(dim(radius, look.t)).child(motion::reveal(
                div().absolute().inset_0().flex().items_center().justify_center().child(
                    icon("PlayIcon").size(px(if big { 40. } else { 28. })).text_color(white),
                ),
                look.t,
            ))
        })
        .child(
            div()
                .absolute()
                .left(px(if big { 18. } else { 12. }))
                .bottom(px(if big { 16. } else { 10. }))
                .right(px(60.))
                .min_w_0()
                .text_color(white)
                .child(
                    div()
                        .map(|d| match big {
                            true => d.font_family(theme::heading()).text_xl().line_clamp(2),
                            false => d.text_sm().truncate(),
                        })
                        .font_weight(if big { FontWeight::BOLD } else { FontWeight::SEMIBOLD })
                        .when(on, |d| d.text_color(theme.primary))
                        .child(item.title.clone()),
                )
                .children(
                    line.map(|l| {
                        div().text_xs().truncate().text_color(white.opacity(0.75)).child(l)
                    }),
                ),
        )
        .children(tag_on(Tag::Length, item, look.t, cx))
        .child(more_spot(id, live, look.t, 8., h - 40., black.opacity(0.5), white))
        .child(if on { ring(radius, theme.primary) } else { hairline(radius, white) })
}

/// The line round a cover: the ink at a tenth over the picture's edge, so it takes the
/// cover's own colour and sets it off the page. Drawn over the picture: GPUI paints a box's own
/// border under its children.
pub(super) fn hairline(radius: Pixels, ink: Hsla) -> Div {
    div().absolute().inset_0().rounded(radius).border_1().border_color(ink.opacity(0.1))
}

/// The line round the cover of what is playing: the primary, as a playing track row's title.
fn ring(radius: Pixels, primary: Hsla) -> Div {
    div().absolute().inset_0().rounded(radius).border_2().border_color(primary)
}

/// The speaker a playing track row has for its number, on the cover's top left corner.
fn now_badge(cx: &App) -> Div {
    let (primary, on_primary) = (cx.theme().primary, cx.theme().primary_foreground);
    div()
        .absolute()
        .top_2()
        .left_2()
        .size_7()
        .rounded_full()
        .bg(primary)
        .shadow_md()
        .flex()
        .items_center()
        .justify_center()
        .child(icon("VolumeHighIcon").size(px(14.)).text_color(on_primary))
}

thread_local! {
    /// What plays, as the shell last saw it (`set_now`): every card on every page reads it for
    /// its mark.
    static NOW: RefCell<Now> = RefCell::new(Now::default());
    /// Album audio playlist ids (`OLAK5uy_...`) mapped to their album browse ids (`MPRE...`).
    static ALBUM_SOURCES: RefCell<HashMap<String, String>> = RefCell::new(HashMap::new());
    /// Set by Home around its rows: a row that falls short of the page's right edge grows its cards
    /// until it reaches it (D68). Read where the row is built: a lit copy keeps the size it was
    /// given.
    pub static FILL: Cell<bool> = const { Cell::new(false) };
}

fn bare_id(id: &str) -> &str {
    id.strip_prefix("VL").unwrap_or(id)
}

/// Record which album browse id owns the audio playlist id that the queue stores as `source_id`.
pub(super) fn remember_album(browse_id: &str, playlist_id: Option<&str>) {
    let Some(playlist_id) = playlist_id.filter(|id| !id.is_empty()) else { return };
    ALBUM_SOURCES.with_borrow_mut(|map| {
        map.insert(bare_id(playlist_id).to_owned(), browse_id.to_owned());
    });
}

/// Resolve the active album browse id only when the queue itself plays from an album source.
pub(super) fn album_for_source(source_id: &str, track_album_id: Option<&str>) -> Option<String> {
    let bare = bare_id(source_id);
    if let Some(mapped) = ALBUM_SOURCES.with_borrow(|map| map.get(bare).cloned()) {
        return Some(mapped);
    }
    bare.starts_with("OLAK5uy_").then(|| track_album_id.map(str::to_owned)).flatten()
}

/// What plays: the song, the album it is from, and the playlist the queue plays from until
/// autoplay has moved past its end (`sidebar::playing_from`).
#[derive(Clone, Default, PartialEq)]
pub struct Now {
    pub song: Option<String>,
    pub album: Option<String>,
    pub from: Option<String>,
    pub playing: bool,
}

/// Keeps what plays for the cards, and redraws every window when it changed: a song change, or a
/// play started from another playlist (rare enough that one full redraw costs nothing).
pub(super) fn set_now(now: Now, cx: &mut App) {
    if NOW.with_borrow(|n| *n != now) {
        NOW.set(now);
        cx.refresh_windows();
    }
}

/// Whether `item` is what plays: the song, the album it is from, or the playlist the queue
/// plays from (a playlist card's id may carry YouTube's `VL` where the queue's does not).
pub(super) fn playing(item: &BrowseItem) -> bool {
    NOW.with_borrow(|now| match item.kind {
        "song" => now.song.as_deref() == Some(item.id.as_str()),
        "album" => now.album.as_deref() == Some(item.id.as_str()),
        "playlist" => now.from.as_deref().is_some_and(|f| bare_id(f) == bare_id(&item.id)),
        _ => false,
    })
}

/// Whether a playlist or album is actively playing (not paused).
pub(super) fn is_playing(item: &BrowseItem) -> bool {
    matches!(item.kind, "playlist" | "album") && playing(item) && NOW.with_borrow(|now| now.playing)
}

/// Toggle playback when a card's active playlist or album is clicked; otherwise play it.
pub(super) fn toggle_or_play(item: &BrowseItem, card: Option<ElementId>, cx: &mut App) {
    if matches!(item.kind, "playlist" | "album") && playing(item) {
        nav::run(cx, |st| Box::pin(async move { st.resume_or_toggle().await }));
        return;
    }
    play_item(item, false, card, cx);
}

/// The play or pause glyph for a playlist or album button.
pub(super) fn play_icon(item: &BrowseItem) -> &'static str {
    if is_playing(item) {
        "PauseIcon"
    } else {
        "PlayIcon"
    }
}

/// The shade a lit card's picture takes, `t` of the way in.
pub(super) fn dim(radius: Pixels, t: f32) -> Div {
    div().absolute().inset_0().rounded(radius).bg(gpui::black().opacity(0.25 * t))
}

/// An artist's card in a shelf (`PortraitCard.svelte`): the photograph in a tall frame with the
/// name set on it. A name under a circle crops the one picture worth seeing down to a face; the
/// poster keeps it, and puts the words where the eye already is.
pub fn portrait(item: &BrowseItem, w: f32, id: impl Into<ElementId>, cx: &App) -> AnyElement {
    surface(item, id.into(), cx, move |item, id, look, live, _, cx| {
        portrait_face(item, w, id, look, live, cx)
    })
}

fn portrait_face(
    item: &BrowseItem,
    w: f32,
    id: &ElementId,
    look: Look,
    live: bool,
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    let bg = theme.background;
    let radius = theme::radius_2xl();
    let h = (w * 4. / 3.).round();
    let art = photo(item, w, h, radius, "UserCircleIcon", cx);
    // The photograph stays clear at rest; the web's scrim (black/85 via black/20 to clear) comes
    // in with the hover, and the name holds on a soft shadow of its own meanwhile.
    let t = look.t;
    let scrim = super::detail::fade(
        true,
        [
            gpui::black().opacity(0.85 * t),
            gpui::black().opacity(0.2 * t),
            gpui::black().opacity(0.),
        ],
    );
    // GPUI has no text shadow; a box's shadow fills under the box too, so a soft one on the
    // block the words take is one.
    let words = div()
        .min_w_0()
        .rounded(theme::radius_md())
        .shadow(vec![BoxShadow {
            color: gpui::black().opacity(0.55),
            offset: point(px(0.), px(2.)),
            blur_radius: px(14.),
            spread_radius: px(0.),
            inset: false,
        }])
        .child(
            div()
                .font_family(theme::heading())
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .line_clamp(2)
                .text_color(gpui::white())
                .child(item.title.clone()),
        )
        .when_some(item.subtitle.clone().filter(|s| !s.is_empty()), |d, sub| {
            d.child(
                div()
                    .mt_0p5()
                    .text_xs()
                    .truncate()
                    .text_color(gpui::white().opacity(0.8))
                    .child(sub),
            )
        });
    // `items_start`: the shadow takes the words' width, not the card's.
    let name = div()
        .absolute()
        .left_0()
        .right_0()
        .bottom_0()
        .p_3()
        .flex()
        .flex_col()
        .items_start()
        .child(words);
    let open = item.clone();
    div()
        .id(id.clone())
        .relative()
        .w(px(w))
        .flex_none()
        .flex()
        .flex_col()
        .rounded(radius)
        .when(!live, |d| d.bg(bg))
        .when(live, |d| d.cursor_pointer().on_click(move |_, _, cx| open_item(&open, cx)))
        .child(
            div()
                .relative()
                .w(px(w))
                .h(px(h))
                .flex_none()
                .rounded(radius)
                .overflow_hidden()
                .bg(theme.muted)
                .child(art)
                .when(t > 0., |d| d.children(scrim))
                .when(!live, |d| d.child(dim(radius, t)))
                .child(hairline(radius, gpui::white()))
                .child(name)
                .child(more_spot(
                    id,
                    live,
                    look.t,
                    8.,
                    8.,
                    gpui::black().opacity(0.5),
                    gpui::white(),
                )),
        )
}

/// Home's Top picks card (D57): the cover over a panel in its own colour, holding the shelf it came
/// from, the title and the subtitle. The panel is the colour of the cover's foot, darkened until
/// white reads on it, and the cover fades into it. `tint` is that colour (`tint_of`).
pub fn pick(
    item: &BrowseItem,
    label: &str,
    tint: Hsla,
    side: f32,
    id: impl Into<ElementId>,
    cx: &App,
) -> AnyElement {
    let label = SharedString::from(label.to_owned());
    surface(item, id.into(), cx, move |item, id, look, live, on, cx| {
        pick_face(item, &label, tint, side, id, look, live, on, cx)
    })
}

#[allow(clippy::too_many_arguments)]
fn pick_face(
    item: &BrowseItem,
    label: &SharedString,
    tint: Hsla,
    side: f32,
    id: &ElementId,
    look: Look,
    live: bool,
    on: bool,
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    let (bg, fg) = (theme.background, theme.foreground);
    let radius = theme::radius_xl();
    let white = gpui::white();
    let song = SongItem { thumbnail: item.thumbnail.clone(), ..Default::default() };
    let foot =
        linear_gradient(180., linear_color_stop(tint.opacity(0.), 0.), linear_color_stop(tint, 1.));
    // The cover's shade thins out where it runs into the panel, or a line shows between them.
    let shade = gpui::black().opacity(0.25 * look.t);
    let dim = linear_gradient(
        180.,
        linear_color_stop(shade, 0.6),
        linear_color_stop(shade.opacity(0.), 1.),
    );
    let sub = item.subtitle.clone().filter(|s| !s.is_empty());
    let open = item.clone();
    div()
        .id(id.clone())
        .relative()
        .w(px(side))
        .flex_none()
        .flex()
        .flex_col()
        .rounded(radius)
        // Opaque, so the hover layer's copy covers the card under it.
        .bg(tint)
        .when(live, |d| d.cursor_pointer().on_click(move |_, _, cx| open_item(&open, cx)))
        .child(
            div()
                .relative()
                .size(px(side))
                .flex_none()
                .child(div().absolute().inset_0().child(cover(&song, side, radius, 400, cx)))
                .child(div().absolute().left_0().right_0().bottom_0().h(px(side * 0.35)).bg(foot))
                .when(!live, |d| {
                    d.child(
                        div().absolute().inset_0().rounded_tl(radius).rounded_tr(radius).bg(dim),
                    )
                })
                .when(on, |d| d.child(now_badge(cx)))
                .child(play_spot(item, id, live, look, cx))
                .child(more_spot(id, live, look.t, 8., side - 40., bg.opacity(0.9), fg)),
        )
        .child(
            div()
                .h(px(PICK_TEXT))
                .min_w_0()
                .px_3()
                .pb_3()
                .flex()
                .flex_col()
                .justify_end()
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .truncate()
                        .text_color(white.opacity(0.7))
                        .child(label.clone()),
                )
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .truncate()
                        .text_color(white)
                        .child(item.title.clone()),
                )
                .children(sub_line(item, sub, white.opacity(0.65), cx).map(|d| d.text_xs())),
        )
        .child(if on { ring(radius, cx.theme().primary) } else { hairline(radius, white) })
}

/// A lead card (D60, D63, D68): a wide card in its cover's own light, the release kind over the
/// title, or the item's own kind when YouTube names none.
fn lead(
    item: &BrowseItem,
    tint: Hsla,
    lit: Option<Lit>,
    w: f32,
    id: ElementId,
    cx: &App,
) -> AnyElement {
    surface(item, id, cx, move |item, id, look, live, on, cx| {
        lead_face(item, tint, lit.clone(), id, look, live, on, w, LEAD_H, cx)
    })
}

/// One lead card on its own (an artist's latest release), its tint and light read in the render
/// that draws it, as a shelf reads them (D51).
pub fn lead_card(
    item: &BrowseItem,
    w: f32,
    id: impl Into<ElementId>,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let tint = tint_of(item, window, cx);
    let lit = lit_of(item.thumbnail.as_deref(), w, LEAD_H, window, cx);
    lead(item, tint, lit, w, id.into(), cx)
}

/// A cover decoded and its aura (`aura`): what an aura card draws once its cover has loaded.
pub(super) type Lit = (Arc<RenderImage>, Arc<RenderImage>);

/// An aura card `w` by `h` (D68, D69); a tile is one at a smaller size, its words smaller. The
/// card is its cover's own light ([`aura`]), deeper toward the words; the cover floats on it, inset
/// by the same margin on three sides, and under the pointer the cover and its light drift closer
/// together. No panel and no seam: the cover used to run its right third into a flat panel
/// of one colour, which read as a grey box with a smear down its edge. Until the cover has loaded,
/// the card is its tint.
#[allow(clippy::too_many_arguments)]
fn lead_face(
    item: &BrowseItem,
    tint: Hsla,
    lit: Option<Lit>,
    id: &ElementId,
    look: Look,
    live: bool,
    on: bool,
    w: f32,
    h: f32,
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    let (bg, fg) = (theme.background, theme.foreground);
    let (radius, white, big) = (theme::radius_xl(), gpui::white(), h >= LEAD_H);
    let inner = if big { theme::radius_lg() } else { theme::radius_md() };
    let side = lead_side(h);
    let pad = (h - side) / 2.;
    let song = SongItem { thumbnail: item.thumbnail.clone(), ..Default::default() };
    let (art, aura) = lit.map_or((None, None), |(art, aura)| (Some(art), Some(aura)));
    // The same canvas at rest and lit, so the picture never jumps as the hover comes (D25).
    let picture = match art {
        // On Repeat has no cover: its mark, as every other list draws it.
        _ if item.id == ON_REPEAT_ID => div()
            .size(px(side))
            .rounded(inner)
            .bg(bg.blend(theme.primary.opacity(0.1)))
            .flex()
            .items_center()
            .justify_center()
            .child(icon("ListRestartIcon").size(px(side * 0.4)).text_color(theme.primary))
            .into_any_element(),
        Some(art) => zoomed_cover(art, side, inner, 1. + 0.06 * look.zoom),
        None => cover(&song, side, inner, 400, cx),
    };
    let (kind, sub) = release(item);
    // Every tile carries its kind: a playlist names none in its subtitle (D63).
    let kind = kind.or_else(|| match item.kind {
        "album" => Some(t("common.album_singular")),
        "playlist" => Some(t("common.playlist_singular")),
        "song" if item.is_video => Some(t("player.video")),
        "song" => Some(t("common.song_singular")),
        _ => None,
    });
    let label = kind.map(|k| {
        // A chip sized to its word, not stretched across the column.
        div().flex().child(
            div()
                .px_2()
                .py_0p5()
                .rounded(theme::radius_4xl())
                .bg(white.opacity(0.16))
                .text_size(px(10.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(white)
                .child(k.to_uppercase()),
        )
    });
    let open = item.clone();
    div()
        .id(id.clone())
        .relative()
        .w(px(w))
        .h(px(h))
        .flex_none()
        .flex()
        .items_center()
        .rounded(radius)
        // Opaque, so the hover layer's copy covers the card under it.
        .bg(tint)
        .when(live, |d| d.cursor_pointer().on_click(move |_, _, cx| open_item(&open, cx)))
        // The light drifts closer with the cover under the pointer.
        .children(aura.map(|aura| {
            let grow = 1. + 0.06 * look.zoom;
            canvas(
                |_, _, _| {},
                move |b, _, window, _| {
                    let at = gpui::Bounds::centered_at(b.center(), b.size.map(|d| d * grow));
                    room::stretch_round(window, b, at, aura.clone(), Corners::all(radius))
                },
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full()
        }))
        .child(
            div()
                .relative()
                .ml(px(pad))
                .size(px(side))
                .flex_none()
                .rounded(inner)
                .shadow_lg()
                .child(div().absolute().inset_0().child(picture))
                .when(!live, |d| d.child(dim(inner, look.t)))
                .child(hairline(inner, white))
                .when(on, |d| d.child(now_badge(cx)))
                .child(play_spot(item, id, live, look, cx)),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .pl(px(pad + 4.))
                .flex()
                .flex_col()
                .gap_1()
                // Clear of the ⋯: a tile's words sit level with it.
                .when(big, |d| d.pr_6())
                .when(!big, |d| d.pr_10())
                .children(label)
                .child(
                    div()
                        .mt_1()
                        .font_family(theme::heading())
                        .when(big, |d| d.text_xl())
                        .when(!big, |d| d.text_base())
                        .font_weight(FontWeight::BOLD)
                        .line_clamp(2)
                        .text_color(white)
                        .child(item.title.clone()),
                )
                .children(sub_line(item, sub, white.opacity(0.7), cx).map(|d| {
                    if big {
                        d.text_sm()
                    } else {
                        d.text_xs()
                    }
                })),
        )
        .child(more_spot(id, live, look.t, 8., 8., bg.opacity(0.9), fg))
        .child(if on { ring(radius, theme.primary) } else { hairline(radius, white) })
}

/// A mix (D63): the picture's middle, 16:9, over a panel in its own colour with the mix's name in
/// big type and the artists under it. YouTube draws a mix's name into the foot of its square art;
/// the crop leaves that out, so the name is set once, by us, where it reads.
fn mix(item: &BrowseItem, tint: Hsla, w: f32, id: ElementId, cx: &App) -> AnyElement {
    surface(item, id, cx, move |item, id, look, live, on, cx| {
        mix_face(item, tint, w, id, look, live, on, cx)
    })
}

#[allow(clippy::too_many_arguments)]
fn mix_face(
    item: &BrowseItem,
    tint: Hsla,
    w: f32,
    id: &ElementId,
    look: Look,
    live: bool,
    on: bool,
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    let (bg, fg) = (theme.background, theme.foreground);
    let (radius, white) = (theme::radius_xl(), gpui::white());
    let h = (w * 9. / 16.).round();
    let foot =
        linear_gradient(180., linear_color_stop(tint.opacity(0.), 0.), linear_color_stop(tint, 1.));
    let shade = gpui::black().opacity(0.25 * look.t);
    let dim = linear_gradient(
        180.,
        linear_color_stop(shade, 0.6),
        linear_color_stop(shade.opacity(0.), 1.),
    );
    let sub = item.subtitle.clone().filter(|s| !s.is_empty());
    let open = item.clone();
    div()
        .id(id.clone())
        .relative()
        .w(px(w))
        .flex_none()
        .flex()
        .flex_col()
        .rounded(radius)
        // Opaque, so the hover layer's copy covers the card under it.
        .bg(tint)
        .when(live, |d| d.cursor_pointer().on_click(move |_, _, cx| open_item(&open, cx)))
        .child(
            div()
                .relative()
                .w(px(w))
                .h(px(h))
                .flex_none()
                .child(div().absolute().inset_0().child(photo(
                    item,
                    w,
                    h,
                    radius,
                    "MusicNote01Icon",
                    cx,
                )))
                .child(div().absolute().left_0().right_0().bottom_0().h(px(h * 0.4)).bg(foot))
                .when(!live, |d| {
                    d.child(
                        div().absolute().inset_0().rounded_tl(radius).rounded_tr(radius).bg(dim),
                    )
                })
                .when(on, |d| d.child(now_badge(cx)))
                .child(play_spot(item, id, live, look, cx))
                .child(more_spot(id, live, look.t, 8., h - 40., bg.opacity(0.9), fg)),
        )
        .child(
            div()
                .h(px(MIX_TEXT))
                .min_w_0()
                .px_4()
                .flex()
                .flex_col()
                .gap_0p5()
                .child(
                    div()
                        .font_family(theme::heading())
                        .text_xl()
                        .font_weight(FontWeight::BOLD)
                        .truncate()
                        .text_color(if on { theme.primary } else { white })
                        .child(item.title.clone()),
                )
                .when_some(sub, |d, sub| {
                    d.child(div().text_xs().line_clamp(2).text_color(white.opacity(0.7)).child(sub))
                }),
        )
        .child(if on { ring(radius, theme.primary) } else { hairline(radius, white) })
}

/// A subtitle over a cover's colour, after YouTube's explicit mark when the item has one, as a
/// card's caption shows it; the line shows for the mark alone.
fn sub_line(item: &BrowseItem, sub: Option<String>, ink: Hsla, cx: &App) -> Option<Div> {
    let ai = super::ai::card_is(item, cx);
    (item.explicit || ai || sub.is_some()).then(|| {
        div()
            .flex()
            .items_center()
            .gap_1()
            .text_color(ink)
            .when(item.explicit, |d| d.child(explicit_mark(12., ink)))
            .when(ai, |d| d.child(super::ai::badge(cx)))
            .children(owner(item, cx))
            .when_some(sub, |d, sub| d.child(div().min_w_0().truncate().child(sub)))
    })
}

/// The face of who made the card (`BrowseItem::avatar`, a community playlist's owner), a small
/// circle before the byline that names them first (D69). YouTube Music sets it on the cover's
/// corner, where it hides the art and reads as a badge, not a person.
fn owner(item: &BrowseItem, cx: &App) -> Option<AnyElement> {
    let song = SongItem { thumbnail: item.avatar.clone(), ..Default::default() };
    item.avatar.is_some().then(|| cover(&song, 16., px(8.), 64, cx))
}

/// A release's kind and the rest of its subtitle: "Single • Foo" is ("Single", "Foo"). YouTube
/// leads a release's subtitle with its kind and links its artists after it, so the first part is
/// the kind only when the item links an artist and that part is none of them. An artist's own
/// shelves link nobody and follow the kind with the year alone ("Single • 2026").
fn release(item: &BrowseItem) -> (Option<String>, Option<String>) {
    let sub = item.subtitle.clone().filter(|s| !s.is_empty());
    let named = |part: &str| item.artist_runs.iter().any(|r| r.text == part);
    let year = |part: &str| part.len() == 4 && part.bytes().all(|b| b.is_ascii_digit());
    match sub.as_deref().and_then(|s| s.split_once(" • ")) {
        Some((kind, rest))
            if (!item.artist_runs.is_empty() && !named(kind))
                || (item.artist_runs.is_empty() && year(rest)) =>
        {
            (Some(kind.to_owned()), Some(rest.to_owned()))
        }
        _ => (None, sub),
    }
}

thread_local! {
    /// Top picks' panel colours by cover, worked out once: a cover's colour never changes.
    static TINTS: RefCell<HashMap<String, Hsla>> = RefCell::default();
}

/// The colour of the panel under `item`'s cover in Top picks; the muted ink, darkened as a cover's
/// would be, until the cover has loaded or when it has none.
pub(super) fn tint_of(item: &BrowseItem, window: &mut Window, cx: &mut App) -> Hsla {
    let none = shade(cx.theme().muted_foreground);
    let Some(url) = item.thumbnail.clone() else { return none };
    if let Some(c) = TINTS.with_borrow(|t| t.get(&url).copied()) {
        return c;
    }
    let song = SongItem { thumbnail: Some(url.clone()), ..Default::default() };
    let Some(Some(art)) = motion::resolve(&cover_for(&song, 400, 64., 64.), window, cx) else {
        return none;
    };
    let c = tint(&art).unwrap_or(none);
    TINTS.with_borrow_mut(|t| {
        // shortcut: starts over past a few thousand covers, not least-recently-used; a long
        // session browses that many only rarely, and a tint costs one bottom-quarter mean again.
        if t.len() >= 4096 {
            t.clear();
        }
        t.insert(url, c)
    });
    c
}

/// The mean colour of a decoded cover's bottom quarter (GPUI keeps it BGRA), shaded.
fn tint(art: &RenderImage) -> Option<Hsla> {
    let size = art.size(0);
    let (w, h) = (size.width.0.max(0) as usize, size.height.0.max(0) as usize);
    let bytes = art.as_bytes(0)?;
    let mut sum = [0u64; 3];
    for p in bytes.get(w * (h * 3 / 4) * 4..w * h * 4)?.chunks_exact(4) {
        for (s, b) in sum.iter_mut().zip([p[2], p[1], p[0]]) {
            *s += b as u64;
        }
    }
    let n = (w * (h - h * 3 / 4)).max(1) as f32 * 255.;
    let [r, g, b] = sum.map(|s| s as f32 / n);
    Some(shade(Rgba { r, g, b, a: 1. }.into()))
}

/// `c`, dark and calm enough for white text over it: its hue kept, its lightness and saturation
/// capped.
pub(super) fn shade(c: Hsla) -> Hsla {
    Hsla { s: c.s.min(0.6), l: c.l.min(0.28), a: 1., ..c }
}

/// The side of the cover on an aura card `h` tall.
fn lead_side(h: f32) -> f32 {
    h - 2. * (h * 0.08).round()
}

/// The cover at `url` decoded for a card `w` by `h`, and its aura, once it has loaded (read in the
/// render that draws it, D51). Twice the pixels it is drawn at: it zooms on hover (`zoomed_cover`).
pub(super) fn lit_of(
    url: Option<&str>,
    w: f32,
    h: f32,
    window: &mut Window,
    cx: &mut App,
) -> Option<Lit> {
    let url = url?;
    let song = SongItem { thumbnail: Some(url.to_owned()), ..Default::default() };
    let side = 2. * lead_side(h);
    let art = motion::resolve(&cover_for(&song, 400, side, side), window, cx)??;
    // Shapes a quarter apart share a light: the stretch between them does not show.
    let shape = (w / h * 4.).round().max(1.) as u32;
    let key = covers::Key::Baked(url.to_owned().into(), shape);
    let aura = covers::bake(&key, window, cx, || aura(&art, shape as f32 / 4.))?;
    Some((art, aura))
}

/// A cover's light for a card `aspect` times as wide as tall (D69): the cover laid across the card
/// as `object-fit: cover` lays it, blurred until only its fields of colour are left, made richer,
/// since a blur this heavy averages colour away, and dimmed by brightness, never by lightness:
/// lowering a yellow's HSL lightness turns it olive, which is what made the first aura read as
/// mud. Deeper toward the words' side, so white reads there on any cover. Baked at the card's own
/// shape, so nothing in it is stretched one way more than the other.
fn aura(art: &RenderImage, aspect: f32) -> Option<Arc<RenderImage>> {
    const N: usize = 64;
    const W: u32 = 160;
    let rows = ((W as f32 / aspect).round() as u32).clamp(8, W);
    let small =
        image::imageops::resize(&room::rgba(art)?, N as u32, N as u32, FilterType::Triangle);
    let mut px = room::floats(&small);
    // About a tenth of the cover's side: on a card 500 px wide, a 60 px blur.
    room::blur(&mut px, N, 7);
    let band = rows as f32 / W as f32;
    Some(room::render(W, rows, |i| {
        let u = ((i as u32 % W) as f32 + 0.5) / W as f32;
        let v = ((i as u32 / W) as f32 + 0.5) / rows as f32;
        let (x, y) = (u * N as f32 - 0.5, (0.5 + (v - 0.5) * band) * N as f32 - 0.5);
        let c = room::sample(&px, N, x, y).map(|c| c / 255.);
        let [r, g, b] = aura_pixel(c, u);
        [r * 255., g * 255., b * 255., 255.]
    }))
}

/// One pixel of [`aura`]: `c` (0 to 1) half again as saturated about its own luma, brought down
/// to a luma of at most 0.4, then shaded toward the card's right edge (`u` 1).
fn aura_pixel(c: [f32; 3], u: f32) -> [f32; 3] {
    let luma = |c: [f32; 3]| 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
    let y = luma(c);
    let rich = c.map(|v| (y + (v - y) * 1.5).clamp(0., 1.));
    let dim = 0.8f32.min(0.4 / luma(rich).max(0.01));
    let x = ((u - 0.35) / 0.65).clamp(0., 1.);
    let shade = 1. - 0.45 * x * x * (3. - 2. * x);
    rich.map(|v| v * dim * shade)
}

/// A card's title and subtitle under its picture. `mark` puts YouTube's explicit mark in front of
/// the subtitle (MediaCard.svelte's; PortraitCard and StackCard have none), and the line shows for
/// the mark alone.
fn caption(item: &BrowseItem, round: bool, mark: bool, on: bool, cx: &App) -> Div {
    let (muted, primary) = (cx.theme().muted_foreground, cx.theme().primary);
    let sub = item.subtitle.clone().filter(|s| !s.is_empty());
    let ai = super::ai::card_is(item, cx);
    div()
        .min_w_0()
        .when(round, |d| d.text_center())
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::MEDIUM)
                .truncate()
                .when(on, |d| d.text_color(primary))
                .child(item.title.clone()),
        )
        .when((mark && item.explicit) || ai || sub.is_some(), |d| {
            d.child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .text_xs()
                    .text_color(muted)
                    .when(mark && item.explicit, |d| d.child(explicit_mark(12., muted)))
                    .when(ai, |d| d.child(super::ai::badge(cx)))
                    .children(owner(item, cx))
                    .when_some(sub, |d, sub| d.child(div().min_w_0().truncate().child(sub))),
            )
        })
}

/// A card's ⋯ (`right`, `top` px in): the page's card keeps a bare hit area, the layer's copy the
/// button itself, faded in by `t`.
#[allow(clippy::too_many_arguments)]
pub(super) fn more_spot(
    id: &ElementId,
    live: bool,
    t: f32,
    right: f32,
    top: f32,
    fill: Hsla,
    ink: Hsla,
) -> AnyElement {
    if live {
        return hover::menu_spot(SharedString::from(format!("{id}-more")))
            .absolute()
            .top(px(top))
            .right(px(right))
            .size_8()
            .rounded_full()
            .into_any_element();
    }
    motion::reveal(
        div()
            .absolute()
            .top(px(top))
            .right(px(right))
            .size_8()
            .rounded_full()
            .bg(fill)
            .shadow_md()
            .flex()
            .items_center()
            .justify_center()
            .child(icon("MoreHorizontalIcon").size(px(16.)).text_color(ink)),
        t,
    )
    .into_any_element()
}

/// A card's play button over its picture's bottom-left corner, the ⋯ taking the other one: the
/// page's card keeps a bare hit area, the layer's copy the button, the loader while the playlist
/// is starting.
fn play_spot(item: &BrowseItem, id: &ElementId, live: bool, look: Look, cx: &App) -> AnyElement {
    if live {
        let (it, card) = (item.clone(), id.clone());
        return div()
            .id(SharedString::from(format!("{id}-play")))
            .absolute()
            .bottom_2()
            .left_2()
            .size_8()
            .rounded_full()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                // Already starting (the web disables the button meanwhile).
                if !hover::held(cx, &card) {
                    toggle_or_play(&it, Some(card.clone()), cx)
                }
            })
            .into_any_element();
    }
    let material = theme::extra(cx).material;
    let (primary, on_primary) = if material {
        // `[data-card-play]`: a secondary squircle (D130).
        (cx.theme().secondary, cx.theme().secondary_foreground)
    } else {
        (cx.theme().primary, cx.theme().primary_foreground)
    };
    motion::reveal(
        div()
            .absolute()
            .bottom_2()
            .left_2()
            .size_8()
            .map(|d| if material { d.rounded(px(14.)) } else { d.rounded_full() })
            .bg(primary)
            .shadow_lg()
            .flex()
            .items_center()
            .justify_center()
            .child(match look.busy {
                Some(since) => {
                    motion::loader(since, 24., on_primary, motion::still(cx)).into_any_element()
                }
                None => {
                    icon(play_icon(item)).size(px(16.)).text_color(on_primary).into_any_element()
                }
            }),
        look.play,
    )
    .into_any_element()
}

/// A card's picture filling a `w` by `h` box, or `mark` on a muted one when it has none.
fn photo(
    item: &BrowseItem,
    w: f32,
    h: f32,
    radius: Pixels,
    mark: &'static str,
    cx: &App,
) -> AnyElement {
    let (bg, fg) = (cx.theme().muted, cx.theme().muted_foreground);
    let none = move || {
        div()
            .w(px(w))
            .h(px(h))
            .flex_none()
            .rounded(radius)
            .bg(bg)
            .flex()
            .items_center()
            .justify_center()
            .child(icon(mark).size(px(40.)).text_color(fg.opacity(0.4)))
            .into_any_element()
    };
    let song = SongItem { thumbnail: item.thumbnail.clone(), ..Default::default() };
    let Some(src) = cover_for(&song, 400, w, h) else { return none() };
    img(src)
        .w(px(w))
        .h(px(h))
        .aspect_ratio(w / h)
        .flex_none()
        .rounded(radius)
        .object_fit(gpui::ObjectFit::Cover)
        .with_fallback(none)
        .into_any_element()
}

/// Where a heading's "See all" goes (`onMore`).
pub type More = Rc<dyn Fn(&mut Window, &mut App)>;

/// A shelf's See all when the engine named a browse id for it (`moreBrowseId`, `showMore` in the
/// Svelte routes): the grid that id answers with, titled as the shelf is.
pub fn see_more(id: Option<String>, params: Option<String>, title: &str) -> Option<More> {
    let id = id?;
    let title = title.to_owned();
    Some(Rc::new(move |_, cx: &mut App| {
        let page = Page::Grid { id: id.clone(), params: params.clone(), title: title.clone() };
        nav::go(page, cx)
    }))
}

/// What a shelf grew from, as YouTube heads it: the small line over the title ("SIMILAR TO") and
/// the seed's picture, round for a person (`Section::strapline`, `seed`, `seed_round`).
pub struct Seed<'a> {
    pub strapline: Option<&'a str>,
    pub picture: Option<&'a str>,
    pub round: bool,
}

/// A section title (`SectionHeading.svelte`), after its icon in the primary at 70% when it has one;
/// what sits at its right end is the caller's. With `more` the title and a chevron after it are
/// the way to its See all (D57). With a `seed`, the seed's picture leads and its line sits over the
/// title ("More like [cover] X"). Its own hover: a heading is crossed once, not swept (D24).
pub fn heading(title: String, mark: Option<&'static str>, more: Option<&More>, cx: &App) -> Div {
    seeded_heading(title, mark, more, None, cx)
}

fn seeded_heading(
    title: String,
    mark: Option<&'static str>,
    more: Option<&More>,
    seed: Option<&Seed>,
    cx: &App,
) -> Div {
    let (primary, muted, fg) =
        (cx.theme().primary, cx.theme().muted_foreground, cx.theme().foreground);
    let group = SharedString::from(format!("heading-{title}"));
    let name = div()
        .id(group.clone())
        .group(group.clone())
        .min_w_0()
        .flex()
        .items_center()
        .gap_1()
        .font_family(theme::heading())
        .text_lg()
        .font_weight(FontWeight::SEMIBOLD)
        .child(div().min_w_0().truncate().child(title))
        .when_some(more.cloned(), |d, more| {
            d.cursor_pointer()
                .child(
                    icon("ArrowRight01Icon")
                        .size(px(18.))
                        .flex_none()
                        .text_color(muted)
                        .group_hover(group, move |s| s.text_color(fg)),
                )
                .on_click(move |_, w, cx| more(w, cx))
        });
    let line = seed.and_then(|s| s.strapline).map(|l| {
        div()
            .text_xs()
            .font_weight(FontWeight::MEDIUM)
            .truncate()
            .text_color(muted)
            .child(l.to_owned())
    });
    let picture = seed.and_then(|s| Some((s.picture?, s.round))).map(|(url, round)| {
        const SIDE: f32 = 40.;
        let song = SongItem { thumbnail: Some(url.to_owned()), ..Default::default() };
        let radius = if round { px(SIDE / 2.) } else { theme::radius_md() };
        div().flex_none().child(cover(&song, SIDE, radius, 120, cx))
    });
    div()
        .mb_3()
        .flex()
        .items_center()
        .gap_2p5()
        .children(mark.map(|m| icon(m).size_5().flex_none().text_color(primary.opacity(0.7))))
        .children(picture)
        .child(div().min_w_0().flex().flex_col().children(line).child(name))
}

/// What a shelf is drawn as: the kind three quarters of its items share (`mode` in Shelf.svelte),
/// none for a mixed one.
pub(super) fn mode(items: &[BrowseItem]) -> Option<&'static str> {
    let most = |n: usize| !items.is_empty() && n * 4 >= items.len() * 3;
    // Music videos are songs to YouTube; it is their 16:9 picture that sets them apart.
    if most(items.iter().filter(|i| i.is_video).count()) {
        return Some("video");
    }
    let mut best = ("", 0);
    for kind in ["song", "album", "artist", "playlist"] {
        let n = items.iter().filter(|i| i.kind == kind).count();
        if n > best.1 {
            best = (kind, n);
        }
    }
    most(best.1).then_some(best.0)
}

/// How a shelf draws what it holds. Home picks one by what YouTube calls the shelf, else by what it
/// holds (D60, D61); every other page draws `Cards`.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Shape<'a> {
    /// Each item as what it is: a card, an artist's poster, a music video's wide card (`mode`).
    Cards,
    /// Home's Top picks: a tall card each, under the title of the shelf it came from (`pick`).
    Picks(&'a [String]),
    /// A chart: each card after its place as big type (`ranked`).
    Ranked,
    /// New things: wide cards in their covers' colours, the kind over the title (`lead`, D63).
    Lead,
    /// Cards with their play count on the cover's corner (`Tag::Plays`; Heavy rotation, D63).
    Counts,
    /// YouTube's stations, live streams: cards tagged STATION, no Play all (D63).
    Stations,
    /// The account's mixes: the picture's middle over a panel in its colour, the name in big type
    /// and the artists under it (`mix`, D63).
    Mixes,
    /// Wide, low tiles, each in its cover's colour, the cover beside the words (`tile`, D62).
    Tiles,
    /// Covers filling 16:9 cards, the title on their colour at the top (`banner`, D62).
    Banner,
    /// Bigger cards, fewer to a screen: a calmer row (Listen again).
    Large,
    /// Songs as small tiles, `GRID_ROWS` to a column, the columns paged sideways (`song_tile`;
    /// Quick picks, D61).
    Grid,
    /// Editorial cards: an artist's photograph with the cover of the release on its corner, each
    /// item's photograph and line over the title by place (`spotlight::feature`, D68).
    Feature(&'a [Story]),
}

/// What an editorial card (`Shape::Feature`) shows beside its release: the artist's photograph and
/// the line over the title ("New release · 2025").
#[derive(Clone, Debug, PartialEq)]
pub struct Story {
    pub photo: Option<String>,
    pub kicker: String,
}

/// One shelf: its heading, then a row of cards that scrolls sideways. The page keeps scrolling up
/// and down over it. Only what `scroll` shows is built (a spacer keeps the room of the rest), so a
/// redraw of the page, which every scroll step is, costs a screenful of cards however long the
/// shelf.
/// What it holds picks the card: an artist's a poster with its name on the photo, a music video's
/// a wide 16:9 card, everything else a square cover with a caption, songs included (they were
/// columns of rows, D57); `shape` can draw it otherwise (Home's Top picks, its charts).
/// Its heading carries a shelf of songs' Play all, and a row that runs past its width the arrows
/// that page it with a line between them saying where the row is (always there, so nothing in the
/// page appears on hover, D24), each only on the side it can page to.
/// The row runs to the page's right edge, where the card it cuts says the row goes on; the heading
/// and the first card keep the page's margin (D57). The caller gives it no side padding.
#[allow(clippy::too_many_arguments)]
pub fn shelf(
    key: &str,
    title: &str,
    items: &[BrowseItem],
    shape: Shape,
    more: Option<More>,
    scroll: &ScrollHandle,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    seeded_shelf(key, title, None, items, shape, more, scroll, window, cx)
}

/// `shelf` under a heading that names what it grew from (Home's "similar to" shelves).
#[allow(clippy::too_many_arguments)]
pub fn seeded_shelf(
    key: &str,
    title: &str,
    seed: Option<&Seed>,
    items: &[BrowseItem],
    shape: Shape,
    more: Option<More>,
    scroll: &ScrollHandle,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    let mode = if matches!(shape, Shape::Picks(_)) { None } else { mode(items) };
    glide(key, scroll, window, cx);
    let page = window.current_view();
    // What the row may show: never more than the window's width. Its own width is last frame's,
    // which after the window grew left cards out until something redrew the page.
    let view = f32::from(super::page_size(window).width);
    let mut head = seeded_heading(title.to_owned(), None, more.as_ref(), seed, cx).px_6();
    // Stations are live streams, one at a time: nothing to play all of.
    let songs: Vec<SongItem> = match (shape, mode) {
        (Shape::Stations, _) => Vec::new(),
        (_, Some("song" | "video")) => {
            items.iter().filter(|i| i.kind == "song").map(as_song).collect()
        }
        _ => Vec::new(),
    };
    if !songs.is_empty() {
        let name = title.to_owned();
        let primary = cx.theme().primary;
        // The kit draws a custom colour at a fifth of itself: the resting fill is set on the button.
        let pill = ButtonCustomVariant::new(cx)
            .color(cx.theme().transparent)
            .foreground(primary)
            .hover(primary.opacity(0.2))
            .active(primary.opacity(0.2));
        head = head.child(
            button(SharedString::from(format!("{key}-all")))
                .custom(pill)
                .bg(primary.opacity(0.1))
                .icon(Icon::new(Hi("PlayIcon")))
                .label(t("common.play_all"))
                .xsmall()
                .px(px(10.))
                .font_weight(FontWeight::MEDIUM)
                .on_click(move |_, _, cx| {
                    // The whole shelf, where a card's click plays that one song (#236).
                    let (songs, name) = (songs.clone(), name.clone());
                    nav::open_player(cx);
                    nav::run(cx, move |st| {
                        Box::pin(async move {
                            st.play_tracks(songs, Some(0), None, Some(name), false, None, None)
                                .await
                        })
                    });
                }),
        );
    }
    let slot = GAP
        + match (shape, mode) {
            (Shape::Picks(_), _) => PICK_W,
            (Shape::Ranked, _) => RANK_W + CARD_W,
            (Shape::Lead, _) => LEAD_W,
            (Shape::Mixes, _) => MIX_W,
            (Shape::Tiles, _) => TILE_W,
            (Shape::Banner, _) => BANNER_W,
            (Shape::Large, _) => LARGE_W,
            (Shape::Grid, _) => GRID_W,
            (Shape::Feature(_), _) => FEATURE_W,
            (_, Some("video")) => WIDE_W,
            _ => CARD_W,
        };
    // What the row runs in steps of: an item, or a grid's column of them.
    let units = match shape {
        Shape::Grid => items.len().div_ceil(GRID_ROWS),
        _ => items.len(),
    };
    // Home's rows reach the page's right edge (D68): one too short for it grows its cards, all
    // alike, until the last ends on the margin, up to `GROW`; it has nothing left to page then.
    let grows = FILL.get()
        && match shape {
            Shape::Ranked | Shape::Grid => false,
            Shape::Cards | Shape::Counts | Shape::Stations => {
                !matches!(mode, Some("video" | "artist"))
            }
            _ => true,
        };
    let card = slot - GAP;
    let w = match units {
        0 => card,
        n if grows => {
            let room = super::detail::page_width(window, cx) - 2. * PAD;
            ((room + GAP) / n as f32 - GAP).clamp(card, card * GROW).floor()
        }
        _ => card,
    };
    let slot = w + GAP;
    // Where the row is and how far it runs; before it is laid out, as wide as the page would be.
    let content = PAD + PAD + units as f32 * slot;
    let laid = f32::from(scroll.bounds().size.width);
    let (left, end) = if laid > 0. {
        (-f32::from(scroll.offset().x), f32::from(scroll.max_offset().x))
    } else {
        (0., (content - (view - super::sidebar::width_in(view))).max(0.))
    };
    let (can_left, can_right) = (left > 4., left < end - 4.);
    // A shelf that fits its width has nothing to page through: no arrows at all (the web hides
    // them, `Shelf.svelte`), and no dimmed pair that only looks broken.
    if end > 0. {
        let theme = cx.theme();
        let (fg, line, muted) = (theme.foreground, theme.border, theme.muted_foreground);
        let arrow = |dir: f32| {
            let (scroll, key) = (scroll.clone(), key.to_owned());
            let (id, name, label) = if dir < 0. {
                ("left", "ArrowLeft01Icon", "a11y.scroll_left")
            } else {
                ("right", "ArrowRight01Icon", "a11y.scroll_right")
            };
            icon_button(format!("{key}-{id}"), name, 16., t(label), fg, cx, move |_, _, cx| {
                // About a screen of it, as the web's `page` (90% of the row).
                let from = -f32::from(scroll.offset().x);
                let by = f32::from(scroll.bounds().size.width) * 0.9;
                let to = (from + dir * by).clamp(0., f32::from(scroll.max_offset().x));
                GLIDES.with_borrow_mut(|g| g.insert(key.clone(), (from, to, Instant::now())));
                cx.notify(page);
            })
            .border_1()
            .border_color(line)
            .into_any_element()
        };
        // The side it cannot page to is hidden, as the web hides it (`invisible`): its room stays,
        // so the line between them never shifts.
        let gap = || div().size(px(32.)).flex_none().into_any_element();
        // The thumb is as long as the share of the row on screen, and runs its track as the row
        // runs its length.
        let shown = if laid > 0. { laid } else { view - super::sidebar::width_in(view) };
        let thumb = (TRACK * shown / (shown + end)).max(6.);
        let at = (TRACK - thumb) * (left / end).clamp(0., 1.);
        let place = div()
            .relative()
            .w(px(TRACK))
            .h(px(3.))
            .flex_none()
            .rounded_full()
            .bg(muted.opacity(0.25))
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left(px(at))
                    .w(px(thumb))
                    .h_full()
                    .rounded_full()
                    .bg(muted),
            );
        head = head.child(div().flex_1().min_w_6()).child(
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap_2()
                .child(if can_left { arrow(-1.) } else { gap() })
                .child(place)
                .child(if can_right { arrow(1.) } else { gap() }),
        );
    }
    let shown = on_screen(scroll, units, slot, view);
    // Top picks' panels, in their covers' colours, read in the render that draws them (D51).
    let tints: Vec<Hsla> = match shape {
        Shape::Picks(_) | Shape::Lead | Shape::Mixes | Shape::Tiles | Shape::Banner => {
            items[shown.clone()].iter().map(|i| tint_of(i, window, cx)).collect()
        }
        _ => Vec::new(),
    };
    // Aura cards' covers and lights, and editorial cards' photographs, read in the same render.
    let lits: Vec<Option<Lit>> = match shape {
        Shape::Lead | Shape::Tiles => {
            let h = if matches!(shape, Shape::Lead) { LEAD_H } else { TILE_H };
            items[shown.clone()]
                .iter()
                .map(|i| lit_of(i.thumbnail.as_deref(), w, h, window, cx))
                .collect()
        }
        _ => Vec::new(),
    };
    let photos: Vec<spotlight::Shot> = match shape {
        Shape::Feature(stories) => {
            shown.clone().map(|i| spotlight::shot(&items[i], stories.get(i), window, cx)).collect()
        }
        _ => Vec::new(),
    };
    let tag = match shape {
        Shape::Counts => Tag::Plays,
        Shape::Stations => Tag::Station,
        _ => Tag::None,
    };
    // The flex gap sits after a spacer too, so each is a gap short of its room.
    let spacer = |w: f32| div().flex_none().w(px(w - GAP));
    let cells: Vec<AnyElement> = match shape {
        // A grid's run is in columns: each holds the next `GRID_ROWS` songs.
        Shape::Grid => shown
            .clone()
            .map(|c| {
                let rows = c * GRID_ROWS..((c + 1) * GRID_ROWS).min(items.len());
                let last = rows.end - 1;
                div()
                    .w(px(GRID_W))
                    .flex_none()
                    .flex()
                    .flex_col()
                    .children(items[rows.clone()].iter().zip(rows).map(|(item, i)| {
                        let id = SharedString::from(format!("{key}-{i}"));
                        song_tile(item, i == last, id.into(), cx)
                    }))
                    .into_any_element()
            })
            .collect(),
        _ => items[shown.clone()]
            .iter()
            .zip(shown.clone())
            .map(|(item, i)| {
                let id = SharedString::from(format!("{key}-{i}"));
                // A shelf keeps its form even where one item does not fit it: a stray song in an
                // artist shelf gets the plain card, not a poster it is not.
                match (shape, mode, item.kind) {
                    (Shape::Picks(labels), _, _) => {
                        let label = labels.get(i).map_or("", String::as_str);
                        pick(item, label, tints[i - shown.start], w, id, cx)
                    }
                    (Shape::Ranked, _, _) => ranked(item, i + 1, id.into(), cx),
                    (Shape::Lead, _, _) => {
                        let lit = lits[i - shown.start].clone();
                        lead(item, tints[i - shown.start], lit, w, id.into(), cx)
                    }
                    (Shape::Mixes, _, _) => mix(item, tints[i - shown.start], w, id.into(), cx),
                    (Shape::Tiles, _, _) => {
                        let lit = lits[i - shown.start].clone();
                        tile(item, tints[i - shown.start], lit, w, id.into(), cx)
                    }
                    (Shape::Banner, _, _) => banner(item, tints[i - shown.start], w, id.into(), cx),
                    (Shape::Feature(stories), _, _) => {
                        let kicker = stories.get(i).map(|s| s.kicker.clone()).unwrap_or_default();
                        let shot = photos[i - shown.start].clone();
                        spotlight::feature(item, kicker, shot, w, id.into(), cx)
                    }
                    (Shape::Large, _, _) => sized(item, id.into(), w, w, tag, cx),
                    (_, Some("artist"), "artist") => portrait(item, CARD_W, id, cx),
                    (_, Some("video"), _) => {
                        sized(item, id.into(), WIDE_W, WIDE_H, Tag::Length, cx)
                    }
                    _ => sized(item, id.into(), w, w, tag, cx),
                }
            })
            .collect(),
    };
    let row = div()
        .id(SharedString::from(format!("shelf-{key}")))
        .flex()
        .gap(px(GAP))
        // Clipped, not a scroll container: gpui-fast turns a row scrolled a few frames running
        // into a scroll layer, which clipped hover copies to a strip five rows wide (a lit card
        // over the sidebar) and moved its last frame over slots this row never built (blank
        // gaps). The tracked handle still holds the offset, bounds and end.
        .overflow_x_hidden()
        .track_scroll(scroll)
        .on_scroll({
            let (scroll, key) = (scroll.clone(), key.to_owned());
            move |ev: &ScrollEvent, window, cx| {
                // Sideways only, as `restrict_scroll_to_axis` was: the page takes the rest.
                let d = ev.delta.pixel_delta(window.line_height());
                if d.x.abs() <= d.y.abs() {
                    return;
                }
                // The wheel takes over from an arrow's glide.
                GLIDES.with_borrow_mut(|g| g.remove(&key));
                let at = scroll.offset();
                let x = (at.x + d.x).clamp(-scroll.max_offset().x, px(0.));
                if x != at.x {
                    scroll.set_offset(point(x, at.y));
                    cx.notify(page);
                }
            }
        })
        .pb_2()
        .child(spacer(PAD))
        .when(shown.start > 0, |d| d.child(spacer(shown.start as f32 * slot)))
        .children(cells)
        .when(shown.end < units, |d| d.child(spacer((units - shown.end) as f32 * slot)))
        .child(spacer(PAD));
    div().flex().flex_col().child(head).child(row)
}

/// The page's side margin, which a shelf's heading and its first card keep.
const PAD: f32 = 24.;
/// The line between a shelf's arrows.
const TRACK: f32 = 24.;
/// How long an arrow's page of a shelf takes (the web's `scrollBy({ behavior: 'smooth' })`).
const GLIDE: Duration = Duration::from_millis(450);

thread_local! {
    /// Shelves gliding after an arrow click, by key: from, to, since.
    static GLIDES: RefCell<HashMap<String, (f32, f32, Instant)>> = RefCell::default();
}

/// Moves shelf `key`'s row along its glide, if it has one, and keeps frames coming until it lands.
fn glide(key: &str, scroll: &ScrollHandle, window: &mut Window, cx: &App) {
    let Some((from, to, since)) = GLIDES.with_borrow(|g| g.get(key).copied()) else { return };
    let p =
        if motion::still(cx) { 1. } else { since.elapsed().as_secs_f32() / GLIDE.as_secs_f32() };
    let p = p.min(1.);
    scroll.set_offset(point(px(-(from + (to - from) * motion::moving(cx).sample(p))), px(0.)));
    if p < 1. {
        window.request_animation_frame();
    } else {
        GLIDES.with_borrow_mut(|g| g.remove(key));
    }
}

/// Shelf `i`'s scroll handle, made the first time the shelf is drawn.
pub fn shelf_scroll(handles: &mut Vec<ScrollHandle>, i: usize) -> ScrollHandle {
    if handles.len() <= i {
        handles.resize_with(i + 1, ScrollHandle::new);
    }
    handles[i].clone()
}

/// The room between a row's cards.
const GAP: f32 = 16.;
/// `.card-grid`'s gap, both ways.
pub(super) const GRID_GAP: f32 = 16.;

/// Which of `n` slots `slot` px wide a sideways scroller shows, one more each side so a scroll step
/// never uncovers an empty slot. `at` is where their run starts in the row: a shelf of songs leads
/// with its other items as cards, and its columns follow them.
/// The row is taken as wide as the window (`width`): a little more than it is, never less.
fn on_screen(scroll: &ScrollHandle, n: usize, slot: f32, width: f32) -> Range<usize> {
    let left = -f32::from(scroll.offset().x) - PAD;
    let first = ((left / slot).floor().max(0.) as usize).saturating_sub(1).min(n);
    let last = (((left + width) / slot).ceil() as usize + 1).clamp(first, n);
    first..last
}

/// How many cards fit across `width`, as `.card-grid`'s fixed 10rem columns wrap.
pub fn columns(width: f32) -> usize {
    (((width + GRID_GAP) / (CARD_W + GRID_GAP)).floor() as usize).max(1)
}

/// How wide each of `cols` cards across `width` is: the room left after the gaps spread
/// alike over the cards, as search's mood tiles are cut (`tile_grid`). Past the last whole
/// `CARD_W` the leftover goes to the cards instead of sitting dead at the row's right.
pub fn fill(width: f32, cols: usize) -> f32 {
    let cols = cols.max(1) as f32;
    (width - GRID_GAP * (cols - 1.)) / cols
}

/// One card of a grid, `w` wide, as [`grid_row`] draws it: for a page that wraps its cards (a
/// folder's, which drag).
pub fn grid_card(item: &BrowseItem, id: ElementId, w: f32, cx: &App) -> AnyElement {
    sized(item, id, w, w, Tag::None, cx)
}

/// Row `r` of a grid `cols` cards wide (`.card-grid`) across `width`, drawn as its own list
/// item so a page only builds the rows on screen. Every row is cut to `fill`, the last
/// included, so its cards keep the columns above them.
pub fn grid_row(
    key: &str,
    items: &[BrowseItem],
    r: usize,
    cols: usize,
    width: f32,
    cx: &App,
) -> Div {
    grid_of(key, items, r, cols, width, |item, id, w| sized(item, id, w, w, Tag::None, cx))
}

/// [`grid_row`] of artists' posters, as a shelf of them.
pub fn poster_row(
    key: &str,
    items: &[BrowseItem],
    r: usize,
    cols: usize,
    width: f32,
    cx: &App,
) -> Div {
    grid_of(key, items, r, cols, width, |item, id, w| portrait(item, w, id, cx))
}

/// [`grid_row`] of music videos' 16:9 cards, `cols` from [`wide_columns`]. `over` gets each card with
/// its picture's width and height, to lay something on it.
pub fn video_row(
    key: &str,
    items: &[BrowseItem],
    r: usize,
    cols: usize,
    width: f32,
    cx: &App,
    over: impl Fn(&BrowseItem, AnyElement, f32, f32) -> AnyElement,
) -> Div {
    grid_of(key, items, r, cols, width, |item, id, w| {
        let h = (w * 9. / 16.).round();
        over(item, sized(item, id, w, h, Tag::Length, cx), w, h)
    })
}

/// [`grid_row`] of banners (D62), a playlist's four covers edge to edge under its name: `cols`
/// from [`banner_columns`].
pub(super) fn banner_row(
    key: &str,
    items: &[BrowseItem],
    r: usize,
    cols: usize,
    width: f32,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    let start = (r * cols).min(items.len());
    let row = &items[start..(start + cols).min(items.len())];
    let tints: Vec<Hsla> = row.iter().map(|i| tint_of(i, window, cx)).collect();
    let tint = |id: &str| row.iter().position(|i| i.id == id).map_or(tints[0], |i| tints[i]);
    grid_of(key, items, r, cols, width, |item, id, w| banner(item, tint(&item.id), w, id, cx))
}

/// How many banners fit across `width`.
pub(super) fn banner_columns(width: f32) -> usize {
    (((width + GRID_GAP) / (280. + GRID_GAP)).floor() as usize).max(1)
}

/// How many 16:9 cards fit across `width`.
pub fn wide_columns(width: f32) -> usize {
    (((width + GRID_GAP) / (WIDE_W + GRID_GAP)).floor() as usize).max(1)
}

fn grid_of(
    key: &str,
    items: &[BrowseItem],
    r: usize,
    cols: usize,
    width: f32,
    card: impl Fn(&BrowseItem, ElementId, f32) -> AnyElement,
) -> Div {
    let start = (r * cols).min(items.len());
    let end = (start + cols).min(items.len());
    let w = fill(width, cols);
    div().w_full().flex().gap(px(GRID_GAP)).when(r > 0, |d| d.pt(px(GRID_GAP))).children(
        items[start..end]
            .iter()
            .zip(start..)
            .map(|(item, i)| card(item, SharedString::from(format!("{key}-{i}")).into(), w)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_aura_dims_a_colour_without_turning_it_and_deepens_toward_the_words() {
        let luma = |c: [f32; 3]| 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
        let yellow = aura_pixel([0.95, 0.85, 0.2], 0.);
        // Still yellow: red and green stay together, well over blue (an olive would sink green).
        assert!(yellow[1] / yellow[0] > 0.8 && yellow[2] < 0.5 * yellow[1], "{yellow:?}");
        assert!(luma(yellow) <= 0.41, "{yellow:?}");
        let (left, right) = (aura_pixel([0.3, 0.4, 0.8], 0.), aura_pixel([0.3, 0.4, 0.8], 1.));
        assert!(luma(right) < 0.6 * luma(left), "{left:?} {right:?}");
        // A dark cover stays dark.
        assert!(luma(aura_pixel([0.05, 0.05, 0.06], 0.)) < 0.05);
    }

    fn item(kind: &'static str) -> BrowseItem {
        BrowseItem {
            kind,
            id: "x".into(),
            title: "t".into(),
            subtitle: None,
            thumbnail: None,
            duration: None,
            album_id: None,
            artist_runs: Vec::new(),
            play_count: None,
            is_video: false,
            is_upload: false,
            explicit: false,
            avatar: None,
        }
    }

    #[test]
    fn a_shelf_builds_what_shows_and_a_grid_fills_the_width() {
        assert_eq!((columns(0.), columns(335.), columns(336.)), (1, 1, 2));
        // The leftover past the last whole card spreads over the row, never under `CARD_W`.
        for width in [336., 500., 900., 1200.] {
            let (cols, w) = (columns(width), fill(width, columns(width)));
            assert!(w >= CARD_W - 0.01, "{width}: {w}");
            assert!((w * cols as f32 + GRID_GAP * (cols - 1) as f32 - width).abs() < 0.01);
        }
        assert_eq!(fill(500., 2), 242.);
        let slot = CARD_W + GAP;
        let scroll = ScrollHandle::new();
        // Not laid out: a big window's worth, one spare.
        assert_eq!(
            (on_screen(&scroll, 5, slot, 2560.), on_screen(&scroll, 40, slot, 2560.)),
            (0..5, 0..16)
        );
        scroll.set_offset(gpui::point(px(-1000.), px(0.)));
        assert_eq!(on_screen(&scroll, 40, slot, 2560.), 4..22);
        assert_eq!(on_screen(&scroll, 3, slot, 2560.), 3..3);
    }

    #[test]
    fn a_lead_names_the_release_kind_only_before_a_linked_artist() {
        let run = |text: &str| innertube::models::metadata::ArtistRun {
            text: text.into(),
            id: Some("UC".into()),
        };
        let mut single = item("album");
        single.subtitle = Some("Single • Foo".into());
        single.artist_runs = vec![run("Foo")];
        assert_eq!(release(&single), (Some("Single".into()), Some("Foo".into())));
        // The artist first, or nobody linked: no kind to name.
        single.subtitle = Some("Foo • 2024".into());
        assert_eq!(release(&single), (None, Some("Foo • 2024".into())));
        single.artist_runs.clear();
        single.subtitle = Some("Album • Bar".into());
        assert_eq!(release(&single), (None, Some("Album • Bar".into())));
        // An artist's own shelf: the kind, then the year.
        single.subtitle = Some("Single • 2026".into());
        assert_eq!(release(&single), (Some("Single".into()), Some("2026".into())));
    }

    #[test]
    fn a_pick_panel_takes_the_cover_foot_dark_enough_for_white() {
        // White above, red in the bottom quarter: the panel is the red, darkened.
        let art = super::super::room::render(8, 8, |i| {
            if i >= 48 {
                [230., 20., 20., 255.]
            } else {
                [255., 255., 255., 255.]
            }
        });
        let c = tint(&art).unwrap();
        assert!(c.h < 0.02 || c.h > 0.98, "{c:?}");
        assert!(c.l <= 0.28 && c.s > 0.5 && c.a == 1., "{c:?}");
    }

    #[test]
    fn a_shelf_is_songs_when_three_quarters_are() {
        let mix = |songs: usize, albums: usize| {
            let mut v = vec![item("song"); songs];
            v.extend(vec![item("album"); albums]);
            mode(&v)
        };
        assert_eq!(
            (mix(3, 1), mix(2, 2), mix(0, 0), mix(1, 3)),
            (Some("song"), None, None, Some("album"))
        );
        let videos = [BrowseItem { is_video: true, ..item("song") }, item("song")];
        assert_eq!((mode(&videos), mode(&videos[..1])), (Some("song"), Some("video")));
        let s = as_song(&BrowseItem {
            artist_runs: vec![innertube::models::metadata::ArtistRun {
                text: "a".into(),
                id: Some("UCa".into()),
            }],
            album_id: Some("MPRE".into()),
            ..item("song")
        });
        assert_eq!((s.artist_id.as_deref(), s.album_id.as_deref()), (Some("UCa"), Some("MPRE")));
    }

    #[test]
    fn play_icon_switches_to_pause_only_for_playing_playlist_or_album() {
        let playlist = BrowseItem { id: "VLPL123".into(), ..item("playlist") };
        let other_playlist = BrowseItem { id: "PL999".into(), ..item("playlist") };
        let album = BrowseItem { id: "MPRE1".into(), ..item("album") };
        let song = BrowseItem { id: "vid1".into(), ..item("song") };

        NOW.set(Now {
            song: Some("vid1".into()),
            album: Some("MPRE1".into()),
            from: Some("PL123".into()),
            playing: true,
        });
        assert_eq!(play_icon(&playlist), "PauseIcon");
        assert_eq!(play_icon(&album), "PauseIcon");
        assert_eq!(play_icon(&other_playlist), "PlayIcon");
        assert_eq!(play_icon(&song), "PlayIcon");

        NOW.set(Now {
            song: Some("vid1".into()),
            album: Some("MPRE1".into()),
            from: Some("PL123".into()),
            playing: false,
        });
        assert_eq!(play_icon(&playlist), "PlayIcon");
        assert_eq!(play_icon(&album), "PlayIcon");
        assert!(playing(&playlist) && playing(&album));

        NOW.set(Now::default());
        assert_eq!(play_icon(&playlist), "PlayIcon");
    }

    #[test]
    fn album_for_source_maps_album_playlist_and_ignores_other_playlists() {
        ALBUM_SOURCES.with_borrow_mut(HashMap::clear);
        remember_album("MPREb_123", Some("VLOLAK5uy_abc"));

        assert_eq!(
            album_for_source("OLAK5uy_abc", Some("MPREb_other")).as_deref(),
            Some("MPREb_123")
        );
        assert_eq!(
            album_for_source("OLAK5uy_restored", Some("MPREb_restored")).as_deref(),
            Some("MPREb_restored")
        );
        assert_eq!(album_for_source("PL999", Some("MPREb_123")), None);
        assert_eq!(album_for_source("RDCLAK5uy_mix", Some("MPREb_123")), None);
        ALBUM_SOURCES.with_borrow_mut(HashMap::clear);
    }
}
