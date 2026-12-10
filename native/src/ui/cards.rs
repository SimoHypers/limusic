//! Browse results as the web UI draws them: a card (`MediaCard.svelte`), a shelf of cards or of
//! song rows (`Shelf.svelte`), a grid of cards (`.card-grid`), and what a click on one does
//! (`browse.ts`: open it, play it, queue it).

use std::cell::RefCell;
use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    canvas, div, img, point, prelude::*, px, size, AnyElement, App, Bounds, ClickEvent, Context,
    Div, ElementId, Entity, FontWeight, Hsla, MouseButton, Pixels, RenderImage, ScrollHandle,
    SharedString, Stateful, Window,
};
use gpui_component::button::{ButtonCustomVariant, ButtonVariants as _};
use gpui_component::menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem, StripButton};
use gpui_component::{ActiveTheme as _, Icon, Sizable as _};
use innertube::{BrowseItem, SongItem};
use limusic_core::state::ON_REPEAT_ID;
use limusic_core::writes::LIKED_MUSIC_ID;

use crate::model::Library;

use super::hover::{self, Draw, Look};
use super::motion;
use super::nav::{self, Page};
use super::tracks::{self, Hi, RowOpts};
use super::widgets::*;
use crate::i18n::{t, tf};
use crate::theme;

/// A card's slot (`w-40`, the web UI's medium card size).
pub const CARD_W: f32 = 160.;
/// An artist's poster frame (`aspect-[3/4]`).
const PORTRAIT_H: f32 = CARD_W * 4. / 3.;
/// A playlist's card: a rem wider than a plain card, for the stack showing behind it.
pub const STACK_W: f32 = CARD_W + 16.;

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
    let st = nav::state(cx);
    let fetch = {
        let st = st.clone();
        limusic_core::rt::spawn(async move {
            let got = if kind == "album" {
                limusic_core::pages::album(&st, id.clone())
                    .await
                    .map(|a| (a.items, a.playlist_id, a.continuation))
            } else {
                // On Repeat is built here: it has no radio to seed autoplay with.
                let source = (id != ON_REPEAT_ID).then(|| id.clone());
                limusic_core::pages::playlist(&st, id.clone(), None, None)
                    .await
                    .map(|p| (p.items, source, p.continuation))
            };
            got.map_err(|e| {
                tracing::warn!("could not play {id}: {e}");
                t("toasts.could_not_play")
            })
        })
    };
    cx.spawn(async move |cx| {
        let failed = match fetch.await.unwrap_or_else(|e| Err(e.to_string())) {
            Ok((items, source, more)) => {
                cx.update(nav::open_player);
                let _ = limusic_core::rt::spawn(async move {
                    st.play_tracks(items, None, source, Some(title), shuffle, more, None).await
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
    nav::try_run(cx, move |st| async move {
        let got = if kind == "album" {
            limusic_core::pages::album(&st, id.clone())
                .await
                .map(|a| (a.items, a.title, a.continuation))
        } else {
            limusic_core::pages::playlist(&st, id.clone(), None, None)
                .await
                .map(|p| (p.items, p.title, p.continuation))
        };
        let (items, name, more) = got.map_err(|e| {
            tracing::warn!("could not queue {id}: {e}");
            t("toasts.could_not_queue")
        })?;
        let (n, from) = (items.len(), Some(name.unwrap_or(title)));
        if next {
            st.play_next(items, from).await;
        } else {
            st.add_to_queue(items, from, more).await;
        }
        Ok((!st.lt.is_guest().await).then(|| nav::queued_toast(n, next)))
    });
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
    let library = library_button(item, cx);
    item_menu_with(menu, item, library, |m| m, window, cx)
}

/// A card's library button (`PlaylistMenu.svelte`): save it to the account or take it back out.
/// Signed in only: this app keeps no library of its own while signed out. Your own playlists,
/// uploads and Liked Music are in the library by being what they are, and so is an artist in
/// Library > Artists, which is built from your songs: those offer none.
fn library_button(item: &BrowseItem, cx: &App) -> Option<StripButton> {
    let st = nav::state(cx);
    let onyt = !item.id.starts_with("LOCAL") && item.id != ON_REPEAT_ID;
    if !st.it.is_logged_in() || !onyt || !matches!(item.kind, "album" | "artist" | "playlist") {
        return None;
    }
    let library = cx.global::<nav::Ui>().library.clone();
    let lib = library.read(cx);
    let owned = item.id == LIKED_MUSIC_ID
        || item.is_upload
        || item.kind == "artist"
        || (item.kind == "playlist" && {
            let me = st.account_snapshot()["name"].as_str().map(str::trim).unwrap_or("").to_owned();
            // The library's own row wins: a card from a home shelf carries a different subtitle.
            let row = lib.playlists.iter().find(|p| p.id == item.id).unwrap_or(item);
            !me.is_empty() && super::playlists::owned_by(row.subtitle.as_deref().unwrap_or(""), &me)
        });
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

/// Save a card to the account's library or take it out (`addToLibrary`, `removeFromLibrary`):
/// the library's lists change at once and go back if YouTube says no.
fn set_in_library(card: BrowseItem, save: bool, library: Entity<Library>, cx: &mut App) {
    // What changed, to undo: the card added, or the library's own row taken out and where it was
    // (a home card can carry another subtitle).
    let (added, removed) = library.update(cx, |l, cx| {
        let list = l.list_mut(card.kind);
        let at = list.iter().position(|i| i.id == card.id);
        let added = save && at.is_none();
        if added {
            list.push(card.clone());
        }
        let removed = at.filter(|_| !save).map(|at| (at, list.remove(at)));
        cx.notify();
        (added, removed)
    });
    let st = nav::state(cx);
    let (kind, id) = (card.kind, card.id.clone());
    let job = limusic_core::rt::spawn(async move {
        limusic_core::writes::set_in_library(&st, kind, &id, save).await
    });
    cx.spawn(async move |cx| {
        let answer = job.await.unwrap_or_else(|e| Err(e.to_string()));
        let _ = cx.update(|cx| match answer {
            Ok(sent) => {
                let key = match (save, sent) {
                    (true, true) => "library.saved_to_library",
                    (true, false) => "toasts.already_in_library",
                    (false, _) => "toasts.removed_from_library",
                };
                super::toast::success(cx, t(key));
            }
            Err(e) => {
                library.update(cx, |l, cx| {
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

/// A page's ⋮: the item's own entries, then what only the page can act on (`page`): "Save to
/// playlist" for a whole album or list, the library row for a playlist.
pub fn item_menu_then(
    menu: PopupMenu,
    item: &BrowseItem,
    page: impl FnOnce(PopupMenu) -> PopupMenu,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    item_menu_with(menu, item, None, page, window, cx)
}

/// The menu of `item`, with `library` beside Share in the strip.
fn item_menu_with(
    menu: PopupMenu,
    item: &BrowseItem,
    library: Option<StripButton>,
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
            let it = item.clone();
            let play = Rc::new(move |cx: &mut App| play_item(&it, shuffle, None, cx));
            menu = menu.item(entry(label, icon, play));
        }
        menu = menu.separator();
        for (label, icon, next) in [
            (t("player.play_next"), "ArrowUpNarrowWideIcon", true),
            (t("player.add_to_queue"), "ArrowDownWideNarrowIcon", false),
        ] {
            let it = item.clone();
            menu = menu.item(entry(label, icon, Rc::new(move |cx| enqueue_item(&it, next, cx))));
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
        menu = menu.item(entry(
            t("player.block_artist"),
            "UserBlock01Icon",
            Rc::new(move |cx| nav::block_artist(cx, id.clone(), name.clone())),
        ));
    }
    // An album's artist, where a card or a page names one with a page of its own.
    menu = menu.separator();
    let artist = item.artist_runs.iter().find_map(|r| r.id.clone());
    if let Some(id) = artist.filter(|_| item.kind == "album") {
        let go = Rc::new(move |cx: &mut App| nav::go(Page::Artist(id.clone()), cx));
        menu = menu.item(entry(t("player.go_to_artist"), "UserListIcon", go));
    }
    menu = super::share::copy_entry(menu, share.clone());
    let menu = page(menu);
    if has_strip {
        return menu;
    }
    super::share::share_entry(menu, share)
}

/// A card: the cover (round for an artist) with a play button over it on hover, the title and the
/// subtitle under it. A click opens it; a right-click or the ⋯ opens its menu.
///
/// The page draws it at rest and never redraws it for the pointer: the hover (MediaCard.svelte,
/// with the zoom #341 took out of it there) is drawn over it by the hover layer (`hover.rs`): the
/// wash fades in over 150 ms, the picture zooms to 105% inside its frame as the frame's shadow
/// fades in over 300 ms, the play button and the ⋯ fade in. Nothing moves as an element: GPUI
/// draws elements on whole pixels, so a few pixels of travel is a few visible jumps (D25). Where
/// the buttons are drawn, the page's card keeps two bare, unseen hit areas: no kit button and no
/// hover style, since either makes GPUI redraw the whole page when the pointer crosses it (D24).
pub fn card(item: &BrowseItem, id: impl Into<ElementId>, cx: &App) -> AnyElement {
    let id: ElementId = id.into();
    let (copy, key) = (item.clone(), id.clone());
    let draw: Draw = Rc::new(move |look, window, cx| {
        let song = SongItem { thumbnail: copy.thumbnail.clone(), ..Default::default() };
        let art = motion::resolve(&cover_src(&song, 400), window, cx).flatten();
        face(&copy, &key, look, false, art, cx).into_any_element()
    });
    let menu = item.clone();
    hover::report(face(item, &id, Look::REST, true, None, cx), id, draw)
        .context_menu(move |m, window, cx| item_menu(m, &menu, window, cx))
        .into_any_element()
}

/// A card drawn at `look`. `live` is the page's card: it takes the clicks and holds the real
/// buttons, see-through. Otherwise it is the hover layer's copy: opaque, so it covers the card under
/// it exactly, and inert, its buttons only drawn; `art` is its decoded cover, which it zooms.
pub fn face(
    item: &BrowseItem,
    id: &ElementId,
    look: Look,
    live: bool,
    art: Option<Arc<RenderImage>>,
    cx: &App,
) -> Stateful<Div> {
    let still = motion::still(cx);
    let theme = cx.theme();
    let (wash, bg, fg) = (theme.accent, theme.background, theme.foreground);
    let primary = theme.primary;
    let round = item.kind == "artist";
    let side = CARD_W - 16.;
    let radius = if round { px(side / 2.) } else { theme::radius_lg() };
    let zoom = if still { 1. } else { 1. + 0.05 * look.zoom };
    let art = if item.id == ON_REPEAT_ID {
        div()
            .size(px(side))
            .rounded(radius)
            .bg(bg.blend(primary.opacity(0.1)))
            .flex()
            .items_center()
            .justify_center()
            .child(icon("ListRestartIcon").size(px(40.)).text_color(primary))
            .into_any_element()
    } else if let Some(art) = art.filter(|_| zoom > 1.) {
        zoomed_cover(art, side, radius, zoom)
    } else {
        let song = SongItem { thumbnail: item.thumbnail.clone(), ..Default::default() };
        cover(&song, side, radius, 400, cx)
    };
    let play = (!round).then(|| play_spot(item, id, live, look, cx));
    let more = more_spot(id, live, look.t, 12., 12., bg.opacity(0.9), fg);
    let text = caption(item, round, true, cx);
    let cover_box = div()
        .relative()
        .size(px(side))
        .flex_none()
        // The lift's shadow, faded rather than grown (the web's reasoning holds: one blur, kept).
        .when(look.zoom > 0., |d| {
            d.child(div().absolute().inset_0().rounded(radius).shadow_xl().opacity(look.zoom))
        })
        .child(div().absolute().inset_0().child(art))
        .children(play);
    let open = item.clone();
    div()
        .id(id.clone())
        .relative()
        .w(px(CARD_W))
        .flex_none()
        .p_2()
        .flex()
        .flex_col()
        .gap_2()
        .rounded(theme::radius_xl())
        // Over Home's header canvas the layer paints the base (D24).
        .when(!live, |d| {
            d.bg(if hover::under() { wash.opacity(look.t) } else { bg.blend(wash.opacity(look.t)) })
        })
        .when(live, |d| d.cursor_pointer().on_click(move |_, _, cx| open_item(&open, cx)))
        .child(cover_box)
        .child(text)
        .child(more)
}

/// An artist's card in a shelf (`PortraitCard.svelte`): the photograph in a tall frame with the
/// name set on it. A name under a circle crops the one picture worth seeing down to a face; the
/// poster keeps it, and puts the words where the eye already is.
pub fn portrait(item: &BrowseItem, id: impl Into<ElementId>, cx: &App) -> AnyElement {
    let id: ElementId = id.into();
    let (copy, key) = (item.clone(), id.clone());
    let draw: Draw =
        Rc::new(move |look, _, cx| portrait_face(&copy, &key, look, false, cx).into_any_element());
    let menu = item.clone();
    hover::report(portrait_face(item, &id, Look::REST, true, cx), id, draw)
        .context_menu(move |m, window, cx| item_menu(m, &menu, window, cx))
        .into_any_element()
}

fn portrait_face(
    item: &BrowseItem,
    id: &ElementId,
    look: Look,
    live: bool,
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    let bg = theme.background;
    let radius = theme::radius_2xl();
    let (w, h) = (CARD_W, PORTRAIT_H);
    let art = photo(item, w, h, radius, "UserCircleIcon", cx);
    // Two stops, weighted to the bottom: enough to hold the name without graying out the face.
    let scrim = super::detail::fade(
        true,
        [gpui::black().opacity(0.85), gpui::black().opacity(0.2), gpui::black()],
    );
    let name = div()
        .absolute()
        .left_0()
        .right_0()
        .bottom_0()
        .p_3()
        .min_w_0()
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
                    .text_color(gpui::white().opacity(0.65))
                    .child(sub),
            )
        });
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
                .children(scrim)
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

/// A playlist's card in a shelf (`StackCard.svelte`): the cover with two sheet edges showing above
/// it, the one glance that tells a playlist from an album, whose square art looks the same.
pub fn stack(item: &BrowseItem, id: impl Into<ElementId>, cx: &App) -> AnyElement {
    let id: ElementId = id.into();
    let (copy, key) = (item.clone(), id.clone());
    let draw: Draw =
        Rc::new(move |look, _, cx| stack_face(&copy, &key, look, false, cx).into_any_element());
    let menu = item.clone();
    hover::report(stack_face(item, &id, Look::REST, true, cx), id, draw)
        .context_menu(move |m, window, cx| item_menu(m, &menu, window, cx))
        .into_any_element()
}

fn stack_face(
    item: &BrowseItem,
    id: &ElementId,
    look: Look,
    live: bool,
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    let (bg, wash, primary, fg) = (theme.background, theme.accent, theme.primary, theme.foreground);
    let muted = theme.muted_foreground;
    let side = STACK_W;
    let radius = theme::radius_xl();
    let art = if item.id == ON_REPEAT_ID {
        div()
            .size(px(side))
            .rounded(radius)
            .bg(bg.blend(primary.opacity(0.1)))
            .flex()
            .items_center()
            .justify_center()
            .child(icon("ListRestartIcon").size(px(40.)).text_color(primary))
            .into_any_element()
    } else {
        let song = SongItem { thumbnail: item.thumbnail.clone(), ..Default::default() };
        cover(&song, side, radius, 400, cx)
    };
    // The sheets: full-size siblings behind an opaque cover, narrowed and lifted, so only their
    // top strips show. They stay put under the pointer (a transform per card the hover eases).
    let sheet = |inset: f32, up: f32, c: Hsla| {
        div()
            .absolute()
            .left(px(side * inset))
            .right(px(side * inset))
            .top(px(-up))
            .bottom_0()
            .rounded(radius)
            .bg(c)
    };
    let open = item.clone();
    div()
        .id(id.clone())
        .relative()
        .w(px(side))
        .flex_none()
        // Headroom for the lifted sheets: the row clips them, so they live inside the card's box.
        .pt_2()
        .flex()
        .flex_col()
        .gap_2()
        .rounded(theme::radius_xl())
        .when(!live, |d| {
            d.bg(if hover::under() { wash.opacity(look.t) } else { bg.blend(wash.opacity(look.t)) })
        })
        .when(live, |d| d.cursor_pointer().on_click(move |_, _, cx| open_item(&open, cx)))
        .child(
            div()
                .relative()
                .w(px(side))
                .h(px(side))
                .flex_none()
                .child(sheet(0.08, 7., muted.opacity(0.15)))
                .child(sheet(0.04, 3., muted.opacity(0.25)))
                .child(div().absolute().inset_0().child(art))
                .child(play_spot(item, id, live, look, cx))
                .child(more_spot(id, live, look.t, 8., 24., bg.opacity(0.9), fg)),
        )
        .child(caption(item, false, false, cx))
}

/// A card's title and subtitle under its picture. `mark` puts YouTube's explicit mark in front of
/// the subtitle (MediaCard.svelte's; PortraitCard and StackCard have none), and the line shows for
/// the mark alone.
fn caption(item: &BrowseItem, round: bool, mark: bool, cx: &App) -> Div {
    let muted = cx.theme().muted_foreground;
    let sub = item.subtitle.clone().filter(|s| !s.is_empty());
    div()
        .min_w_0()
        .when(round, |d| d.text_center())
        .child(div().text_sm().font_weight(FontWeight::MEDIUM).truncate().child(item.title.clone()))
        .when((mark && item.explicit) || sub.is_some(), |d| {
            d.child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .text_xs()
                    .text_color(muted)
                    .when(mark && item.explicit, |d| d.child(explicit_mark(12., muted)))
                    .when_some(sub, |d, sub| d.child(div().min_w_0().truncate().child(sub))),
            )
        })
}

/// A card's ⋯ (`right`, `top` px in): the page's card keeps a bare hit area, the layer's copy the
/// button itself, faded in by `t`.
#[allow(clippy::too_many_arguments)]
fn more_spot(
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

/// A card's play button over its picture's bottom-right corner: the page's card keeps a bare hit
/// area, the layer's copy the button, the loader while the playlist is starting.
fn play_spot(item: &BrowseItem, id: &ElementId, live: bool, look: Look, cx: &App) -> AnyElement {
    if live {
        let (it, card) = (item.clone(), id.clone());
        return div()
            .id(SharedString::from(format!("{id}-play")))
            .absolute()
            .bottom_2()
            .right_2()
            .size_9()
            .rounded_full()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                // Already starting (the web disables the button meanwhile).
                if !hover::held(cx, &card) {
                    play_item(&it, false, Some(card.clone()), cx)
                }
            })
            .into_any_element();
    }
    let (primary, on_primary) = (cx.theme().primary, cx.theme().primary_foreground);
    motion::reveal(
        div()
            .absolute()
            .bottom_2()
            .right_2()
            .size_9()
            .rounded_full()
            .bg(primary)
            .shadow_lg()
            .flex()
            .items_center()
            .justify_center()
            .child(match look.busy {
                Some(since) => {
                    motion::loader(since, 24., on_primary, motion::still(cx)).into_any_element()
                }
                None => icon("PlayIcon").size(px(16.)).text_color(on_primary).into_any_element(),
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
    let Some(src) = cover_src(&song, 400) else { return none() };
    img(src)
        .w(px(w))
        .h(px(h))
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

/// A section title (`SectionHeading.svelte`) after its icon, in the primary at 70%; what sits at
/// its right end is the caller's. With `more` the title is a second way to its See all.
pub fn heading(title: String, mark: Option<&'static str>, more: Option<&More>, cx: &App) -> Div {
    let primary = cx.theme().primary;
    let name = div()
        .id(SharedString::from(format!("heading-{title}")))
        .min_w_0()
        .truncate()
        .font_family(theme::heading())
        .text_xl()
        .font_weight(FontWeight::BOLD)
        .child(title)
        .when_some(more.cloned(), |d, more| {
            d.cursor_pointer().hover(|s| s.underline()).on_click(move |_, w, cx| more(w, cx))
        });
    div()
        .mb_4()
        .flex()
        .items_center()
        .gap_2p5()
        .children(mark.map(|m| icon(m).size_5().flex_none().text_color(primary.opacity(0.7))))
        .child(name)
}

/// A heading's "See all" with its arrow, muted until the pointer is on it. Its own hover: a heading
/// is crossed once, not swept (D24).
pub fn see_all(key: &str, more: More, cx: &App) -> impl IntoElement {
    let (muted, fg) = (cx.theme().muted_foreground, cx.theme().foreground);
    let group = SharedString::from(format!("see-all-{key}"));
    div()
        .id(group.clone())
        .group(group.clone())
        .flex_none()
        .flex()
        .items_center()
        .gap_0p5()
        .cursor_pointer()
        .text_xs()
        .font_weight(FontWeight::MEDIUM)
        .text_color(muted)
        .hover(move |s| s.text_color(fg))
        .child(t("common.see_all"))
        .child(
            icon("ArrowRight01Icon")
                .size_3p5()
                .text_color(muted)
                .group_hover(group, move |s| s.text_color(fg)),
        )
        .on_click(move |_, w, cx| more(w, cx))
}

/// What a shelf is drawn as: the kind three quarters of its items share (`mode` in Shelf.svelte),
/// none for a mixed one.
fn mode(items: &[BrowseItem]) -> Option<&'static str> {
    let mut best = ("", 0);
    for kind in ["song", "album", "artist", "playlist"] {
        let n = items.iter().filter(|i| i.kind == kind).count();
        if n > best.1 {
            best = (kind, n);
        }
    }
    (!items.is_empty() && best.1 * 4 >= items.len() * 3).then_some(best.0)
}

/// One shelf: its heading, then a row of cards that scrolls sideways, or, for a shelf of songs,
/// columns of four song rows with the shelf's other items in cards before them. The page keeps
/// scrolling up and down over it. Only what `scroll` shows is built (a spacer keeps the room of
/// the rest), so a redraw of the page, which every scroll step is, costs a screenful of cards
/// however long the shelf.
/// What it holds picks the card: an artist's a poster with its name on the photo, a playlist's the
/// cover with a stack behind it, everything else a square cover with a caption (`Shelf.svelte`).
/// Its heading carries the icon of what it holds (or `mark`), a shelf of songs a Play all, and a
/// row that runs past its width the arrows that page it (where YouTube Music puts them: always
/// there, so nothing in the page appears on hover, D24), each only on the side it can page to.
/// The row fades out at an end it can scroll past.
#[allow(clippy::too_many_arguments)]
pub fn shelf(
    key: &str,
    title: &str,
    mark: Option<&'static str>,
    items: &[BrowseItem],
    now: Option<&str>,
    more: Option<More>,
    scroll: &ScrollHandle,
    window: &mut Window,
    cx: &App,
) -> Div {
    let mode = mode(items);
    glide(key, scroll, window, cx);
    // What the row may show: never more than the window's width. Its own width is last frame's,
    // which after the window grew left cards out until something redrew the page.
    let view = f32::from(window.viewport_size().width);
    let row = div()
        .id(SharedString::from(format!("shelf-{key}")))
        .flex()
        .overflow_x_scroll()
        // No bar under a row: GPUI reserves a strip for it, which drew as a grey rule across
        // the page under every shelf (2026-12-05).
        .scrollbar_width(px(0.))
        .restrict_scroll_to_axis()
        .track_scroll(scroll)
        .pb_2();
    let songs: Vec<SongItem> = match mode {
        Some("song") => items.iter().filter(|i| i.kind == "song").map(as_song).collect(),
        _ => Vec::new(),
    };
    let mut head = heading(
        title.to_owned(),
        mark.or(match mode {
            Some("song") => Some("MusicNote01Icon"),
            Some("album") => Some("CdIcon"),
            Some("artist") => Some("UserMultiple02Icon"),
            Some("playlist") => Some("PlayListIcon"),
            _ => None,
        }),
        more.as_ref(),
        cx,
    );
    if !songs.is_empty() {
        let (all, name) = (songs.clone(), title.to_owned());
        let primary = cx.theme().primary;
        // The kit draws a custom colour at a fifth of itself: the resting fill is set on the button.
        let pill = ButtonCustomVariant::new(cx)
            .color(cx.theme().transparent)
            .foreground(primary)
            .hover(primary.opacity(0.2))
            .active(primary.opacity(0.2));
        head = head.child(div().flex_1().min_w_6()).child(
            button(SharedString::from(format!("{key}-all")))
                .custom(pill)
                .bg(primary.opacity(0.1))
                .icon(Icon::new(Hi("PlayIcon")))
                .label(t("common.play_all"))
                .xsmall()
                .rounded_full()
                .px(px(10.))
                .font_weight(FontWeight::MEDIUM)
                .on_click(move |_, _, cx| {
                    // The whole shelf, where a row click on Home plays that one song (#236).
                    let (songs, name) = (all.clone(), name.clone());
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
    // A shelf's card slot: a playlist's card is a rem wider for the stack showing behind it.
    let card_slot = if mode == Some("playlist") { STACK_SLOT } else { CARD_SLOT };
    // A mostly-songs shelf still has the items that are not songs, and they are what was searched
    // for as often as not ("Top results" is an artist and three of their songs): they lead the
    // shelf as plain cards, and the columns follow them.
    let others: Vec<&BrowseItem> = if songs.is_empty() {
        Vec::new()
    } else {
        items.iter().filter(|i| i.kind != "song").collect()
    };
    let lead = others.len() as f32 * CARD_SLOT;
    let cols = songs.len().div_ceil(4);
    // Where the row is and how far it runs; before it is laid out, as wide as the page would be.
    let content = if songs.is_empty() {
        items.len() as f32 * card_slot
    } else {
        lead + cols as f32 * SONG_COL
    };
    let laid = f32::from(scroll.bounds().size.width);
    let (left, end) = if laid > 0. {
        (-f32::from(scroll.offset().x), f32::from(scroll.max_offset().x))
    } else {
        (0., (content - (view - PAGE_SIDES)).max(0.))
    };
    let (can_left, can_right) = (left > 4., left < end - 4.);
    // A shelf that fits its width has nothing to page through: no arrows at all (the web hides
    // them, `Shelf.svelte`), and no dimmed pair that only looks broken.
    if end > 0. {
        let (fg, line) = (cx.theme().foreground, cx.theme().border);
        let page = window.current_view();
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
        };
        // The side it cannot page to is hidden, as the web hides it (`invisible`), rather than
        // drawn dead: a shelf at either end shows one arrow.
        head = head.when(songs.is_empty(), |d| d.child(div().flex_1().min_w_6())).child(
            div()
                .flex_none()
                .flex()
                .gap_2()
                .children(can_left.then(|| arrow(-1.)))
                .children(can_right.then(|| arrow(1.))),
        );
    }
    if let Some(more) = more {
        // After the arrows, as the web's: a spacer only if neither Play all nor they left one.
        let spaced = !songs.is_empty() || end > 0.;
        head =
            head.when(!spaced, |d| d.child(div().flex_1().min_w_6())).child(see_all(key, more, cx));
    }
    let row = if !songs.is_empty() {
        let cols: Vec<&[SongItem]> = songs.chunks(4).collect();
        let shown = on_screen(scroll, cols.len(), SONG_COL, view, lead);
        let shown_lead = on_screen(scroll, others.len(), CARD_SLOT, view, 0.);
        row.child(div().flex_none().w(px(shown_lead.start as f32 * CARD_SLOT)))
            .children(others[shown_lead.clone()].iter().zip(shown_lead.clone()).map(|(item, i)| {
                div().w(px(CARD_SLOT)).flex_none().child(card(
                    item,
                    SharedString::from(format!("{key}-lead-{i}")),
                    cx,
                ))
            }))
            .child(div().flex_none().w(px((others.len() - shown_lead.end) as f32 * CARD_SLOT)))
            .child(div().flex_none().w(px(shown.start as f32 * SONG_COL)))
            .children(cols[shown.clone()].iter().enumerate().map(|(k, col)| {
                let c = shown.start + k;
                div().w(px(SONG_COL)).flex_none().pr_6().flex().flex_col().children(
                    col.iter().enumerate().map(|(r, song)| {
                        let s = song.clone();
                        tracks::track_row(
                            SharedString::from(format!("{key}-{c}-{r}")),
                            song,
                            RowOpts {
                                active: now == Some(song.video_id.as_str()),
                                compact: true,
                                ..Default::default()
                            },
                            tracks::From::List,
                            cx,
                            // A home shelf is a pile of suggestions: one plays, autoplay takes over.
                            move |_, cx| play_song(s.clone(), cx),
                        )
                    }),
                )
            }))
            .child(div().flex_none().w(px((cols.len() - shown.end) as f32 * SONG_COL)))
    } else {
        let shown = on_screen(scroll, items.len(), card_slot, view, 0.);
        // The flex gap sits after a spacer too, so each is a gap short of its cards' room.
        let spacer = |n: usize| div().flex_none().w(px(n as f32 * card_slot - GAP));
        row.gap(px(GAP))
            .when(shown.start > 0, |d| d.child(spacer(shown.start)))
            .children(items[shown.clone()].iter().zip(shown.clone()).map(|(item, i)| {
                let id = SharedString::from(format!("{key}-{i}"));
                // A shelf keeps its form even where one item does not fit it: a stray song in an
                // artist shelf gets the plain card, not a poster it is not.
                match (mode, item.kind) {
                    (Some("artist"), "artist") => portrait(item, id, cx),
                    (Some("playlist"), "playlist") => stack(item, id, cx),
                    _ => card(item, id, cx),
                }
            }))
            .when(shown.end < items.len(), |d| d.child(spacer(items.len() - shown.end)))
    };
    // Fades, not only an edge: a card cut by it reads as "the row goes on". Painted in what is
    // under them, and over a lit copy too (`hover::paint_fade`).
    let bg = cx.theme().background;
    let zone = |b: Bounds<Pixels>, to_left: bool| {
        let x = if to_left { b.left() } else { b.right() - px(FADE) };
        Bounds::new(point(x, b.top()), size(px(FADE), b.size.height))
    };
    let fades: Vec<bool> =
        [(can_left, true), (can_right, false)].into_iter().filter(|f| f.0).map(|f| f.1).collect();
    let marks = fades.clone();
    let row = div().relative().child(row).child(
        canvas(
            move |b, _, _| {
                hover::FADES.with_borrow_mut(|f| f.extend(marks.iter().map(|&l| (zone(b, l), l))))
            },
            move |b, _, window, _| {
                for &l in &fades {
                    hover::paint_fade(window, zone(b, l), l, bg);
                }
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full(),
    );
    div().flex().flex_col().child(head).child(row)
}

/// A fade's width (`w-16`).
const FADE: f32 = 64.;
/// The sidebar and the page's padding, which a shelf's row leaves out of the window's width.
const PAGE_SIDES: f32 = 240. + 48.;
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

/// A card's room in a row: its slot and the gap after it.
const GAP: f32 = 8.;
const CARD_SLOT: f32 = CARD_W + GAP;
/// A playlist's card and its gap: its stack is a rem of the card's own width.
const STACK_SLOT: f32 = STACK_W + GAP;
/// `.card-grid`'s gap, both ways: twice a shelf's.
const GRID_GAP: f32 = 16.;
/// A shelf's column of four song rows.
const SONG_COL: f32 = 360.;

/// Which of `n` slots `slot` px wide a sideways scroller shows, one more each side so a scroll step
/// never uncovers an empty slot. `at` is where their run starts in the row: a shelf of songs leads
/// with its other items as cards, and its columns follow them.
/// The row is taken as wide as the window (`width`): a little more than it is, never less.
fn on_screen(scroll: &ScrollHandle, n: usize, slot: f32, width: f32, at: f32) -> Range<usize> {
    let left = -f32::from(scroll.offset().x) - at;
    let first = ((left / slot).floor().max(0.) as usize).saturating_sub(1).min(n);
    let last = (((left + width) / slot).ceil() as usize + 1).clamp(first, n);
    first..last
}

/// How many cards fit across `width`, as `.card-grid`'s fixed 10rem columns wrap.
pub fn columns(width: f32) -> usize {
    (((width + GRID_GAP) / (CARD_W + GRID_GAP)).floor() as usize).max(1)
}

/// Row `r` of a grid `cols` cards wide (`.card-grid`), drawn as its own list item so a page only
/// builds the rows on screen.
pub fn grid_row(key: &str, items: &[BrowseItem], r: usize, cols: usize, cx: &App) -> Div {
    let start = (r * cols).min(items.len());
    let end = (start + cols).min(items.len());
    div().w_full().flex().gap(px(GRID_GAP)).when(r > 0, |d| d.pt(px(GRID_GAP))).children(
        items[start..end]
            .iter()
            .zip(start..)
            .map(|(item, i)| card(item, SharedString::from(format!("{key}-{i}")), cx)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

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
        }
    }

    #[test]
    fn a_shelf_builds_what_shows_and_a_grid_fills_the_width() {
        assert_eq!((columns(0.), columns(335.), columns(336.)), (1, 1, 2));
        let scroll = ScrollHandle::new();
        // Not laid out: a big window's worth, one spare.
        assert_eq!(
            (
                on_screen(&scroll, 5, CARD_SLOT, 2560., 0.),
                on_screen(&scroll, 40, CARD_SLOT, 2560., 0.)
            ),
            (0..5, 0..17)
        );
        scroll.set_offset(gpui::point(px(-1000.), px(0.)));
        assert_eq!(on_screen(&scroll, 40, CARD_SLOT, 2560., 0.), 4..23);
        assert_eq!(on_screen(&scroll, 3, CARD_SLOT, 2560., 0.), 3..3);
        // A shelf of songs leads with a card, and its columns are counted from after it.
        assert_eq!(on_screen(&scroll, 9, SONG_COL, 2560., CARD_SLOT), 1..9);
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
}
