//! Browse results as the web UI draws them: a card (`MediaCard.svelte`), a shelf of cards or of
//! song rows (`Shelf.svelte`), a grid of cards (`.card-grid`), and what a click on one does
//! (`browse.ts`: open it, play it, queue it).

use std::cell::RefCell;
use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    div, img, linear_color_stop, linear_gradient, point, prelude::*, px, AnyElement, App,
    ClickEvent, Div, ElementId, Entity, FontWeight, Hsla, MouseButton, Pixels, RenderImage, Rgba,
    ScrollHandle, SharedString, Stateful, Window,
};
use gpui_component::button::{ButtonCustomVariant, ButtonVariants as _};
use gpui_component::menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem};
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
use crate::i18n::t;
use crate::theme;

/// A card's slot (`w-40`, the web UI's medium card size).
pub const CARD_W: f32 = 160.;
/// An artist's poster frame (`aspect-[3/4]`).
const PORTRAIT_H: f32 = CARD_W * 4. / 3.;
/// A playlist's card: a rem wider than a plain card, for the stack showing behind it.
pub const STACK_W: f32 = CARD_W + 16.;
/// Home's Top picks card: its square cover, and the panel under it.
pub const PICK_W: f32 = 192.;
pub const PICK_TEXT: f32 = 72.;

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
/// shuffles, queues it or starts its radio; an artist's starts the artist's radio. Share is last.
pub fn item_menu(menu: PopupMenu, item: &BrowseItem, cx: &App) -> PopupMenu {
    item_menu_then(menu, item, |m| library_row(m, item, cx), cx)
}

/// A card's library row (`PlaylistMenu.svelte`): save it to the account, take it back out, or say
/// it is there. Signed in only: this app keeps no library of its own while signed out. Your own
/// playlists, uploads and Liked Music are in the library by being what they are, and so is an
/// artist in Library > Artists, which is built from your songs: those rows only say so.
fn library_row(menu: PopupMenu, item: &BrowseItem, cx: &App) -> PopupMenu {
    let st = nav::state(cx);
    let onyt = !item.id.starts_with("LOCAL") && item.id != ON_REPEAT_ID;
    if !st.it.is_logged_in() || !onyt || !matches!(item.kind, "album" | "artist" | "playlist") {
        return menu;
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
        let row = PopupMenuItem::new(t("library.in_library"))
            .icon(Icon::new(Hi("BookmarkCheck02Icon")))
            .disabled(true);
        return menu.item(row);
    }
    let (label, icon) = match saved {
        false => ("library.save_to_library", "BookPlusIcon"),
        true => ("library.remove_from_library", "BookmarkMinus02Icon"),
    };
    let card = item.clone();
    menu.item(PopupMenuItem::new(t(label)).icon(Icon::new(Hi(icon))).on_click(
        move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
            set_in_library(card.clone(), !saved, library.clone(), cx)
        },
    ))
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
    cx: &App,
) -> PopupMenu {
    if item.kind == "song" {
        return tracks::track_menu(menu, &as_song(item), tracks::From::List, cx);
    }
    let entry = |label: String, icon: &'static str, f: Rc<dyn Fn(&mut App)>| {
        PopupMenuItem::new(label)
            .icon(Icon::new(Hi(icon)))
            .on_click(move |_: &ClickEvent, _: &mut Window, cx: &mut App| f(cx))
    };
    let mut menu = menu;
    let local = item.id.starts_with("LOCAL");
    if item.kind != "artist" {
        for (label, icon, shuffle) in
            [(t("player.play"), "PlayIcon", false), (t("player.shuffle"), "ShuffleIcon", true)]
        {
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
    let menu = page(menu);
    super::share::share_entry(menu, super::share::ShareItem::from(item))
}

/// A card: the cover (round for an artist) with a play button over it on hover, the title and the
/// subtitle under it. A click opens it; a right-click or the ⋯ opens its menu.
///
/// The page draws it at rest and never redraws it for the pointer: the hover is drawn over it by
/// the hover layer (`hover.rs`): the picture dims a little and the play button (bottom left) and
/// the ⋯ (bottom right) fade in over it. Nothing zooms, lifts or moves (the home redesign, D57).
/// Where the buttons are drawn, the page's card keeps two bare, unseen hit areas: no kit button
/// and no hover style, since either makes GPUI redraw the whole page when the pointer crosses it
/// (D24).
pub fn card(item: &BrowseItem, id: impl Into<ElementId>, cx: &App) -> AnyElement {
    let id: ElementId = id.into();
    let (copy, key) = (item.clone(), id.clone());
    let draw: Draw =
        Rc::new(move |look, _, cx| face(&copy, &key, look, false, cx).into_any_element());
    let menu = item.clone();
    hover::report(face(item, &id, Look::REST, true, cx), id, draw)
        .context_menu(move |m, _, cx| item_menu(m, &menu, cx))
        .into_any_element()
}

/// A card drawn at `look`. `live` is the page's card: it takes the clicks and holds the real
/// buttons, see-through. Otherwise it is the hover layer's copy: opaque, so it covers the card under
/// it exactly, and inert, its buttons only drawn.
pub fn face(item: &BrowseItem, id: &ElementId, look: Look, live: bool, cx: &App) -> Stateful<Div> {
    let theme = cx.theme();
    let (bg, fg) = (theme.background, theme.foreground);
    let primary = theme.primary;
    let round = item.kind == "artist";
    let side = CARD_W - 16.;
    let radius = if round { px(side / 2.) } else { theme::radius_lg() };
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
    let play = (!round).then(|| play_spot(item, id, live, look, cx));
    let text = caption(item, round, true, cx);
    let cover_box = div()
        .relative()
        .size(px(side))
        .flex_none()
        .child(div().absolute().inset_0().child(art))
        .when(!live, |d| d.child(dim(radius, look.t)))
        .children(play)
        .child(more_spot(id, live, look.t, 8., side - 40., bg.opacity(0.9), fg));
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
        // Opaque over the card it covers; over Home's header canvas the layer paints the base (D24).
        .when(!live && !hover::under(), |d| d.bg(bg))
        .when(live, |d| d.cursor_pointer().on_click(move |_, _, cx| open_item(&open, cx)))
        .child(cover_box)
        .child(text)
}

/// The shade a lit card's picture takes, `t` of the way in.
fn dim(radius: Pixels, t: f32) -> Div {
    div().absolute().inset_0().rounded(radius).bg(gpui::black().opacity(0.25 * t))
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
        .context_menu(move |m, _, cx| item_menu(m, &menu, cx))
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
                .when(!live, |d| d.child(dim(radius, look.t)))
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
        .context_menu(move |m, _, cx| item_menu(m, &menu, cx))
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
    let (bg, primary, fg) = (theme.background, theme.primary, theme.foreground);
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
        .when(!live && !hover::under(), |d| d.bg(bg))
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
                .when(!live, |d| d.child(dim(radius, look.t)))
                .child(play_spot(item, id, live, look, cx))
                .child(more_spot(id, live, look.t, 8., side - 40., bg.opacity(0.9), fg)),
        )
        .child(caption(item, false, false, cx))
}

/// Home's Top picks card (D57): the cover over a panel in its own colour, holding the shelf it came
/// from, the title and the subtitle. The panel is the colour of the cover's foot, darkened until
/// white reads on it, and the cover fades into it. `tint` is that colour (`tint_of`).
pub fn pick(
    item: &BrowseItem,
    label: &str,
    tint: Hsla,
    id: impl Into<ElementId>,
    cx: &App,
) -> AnyElement {
    let id: ElementId = id.into();
    let label = SharedString::from(label.to_owned());
    let (copy, key, l) = (item.clone(), id.clone(), label.clone());
    let draw: Draw = Rc::new(move |look, _, cx| {
        pick_face(&copy, &l, tint, &key, look, false, cx).into_any_element()
    });
    let menu = item.clone();
    hover::report(pick_face(item, &label, tint, &id, Look::REST, true, cx), id, draw)
        .context_menu(move |m, _, cx| item_menu(m, &menu, cx))
        .into_any_element()
}

fn pick_face(
    item: &BrowseItem,
    label: &SharedString,
    tint: Hsla,
    id: &ElementId,
    look: Look,
    live: bool,
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    let (bg, fg) = (theme.background, theme.foreground);
    let radius = theme::radius_xl();
    let side = PICK_W;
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
                .when_some(sub, |d, sub| {
                    d.child(div().text_xs().truncate().text_color(white.opacity(0.65)).child(sub))
                }),
        )
}

thread_local! {
    /// Top picks' panel colours by cover, worked out once: a cover's colour never changes.
    static TINTS: RefCell<HashMap<String, Hsla>> = RefCell::default();
}

/// The colour of the panel under `item`'s cover in Top picks; the muted ink, darkened as a cover's
/// would be, until the cover has loaded or when it has none.
fn tint_of(item: &BrowseItem, window: &mut Window, cx: &mut App) -> Hsla {
    let none = shade(cx.theme().muted_foreground);
    let Some(url) = item.thumbnail.clone() else { return none };
    if let Some(c) = TINTS.with_borrow(|t| t.get(&url).copied()) {
        return c;
    }
    let song = SongItem { thumbnail: Some(url.clone()), ..Default::default() };
    let Some(Some(art)) = motion::resolve(&cover_src(&song, 400), window, cx) else { return none };
    let c = tint(&art).unwrap_or(none);
    TINTS.with_borrow_mut(|t| t.insert(url, c));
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
fn shade(c: Hsla) -> Hsla {
    Hsla { s: c.s.min(0.6), l: c.l.min(0.28), a: 1., ..c }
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
            .left_2()
            .size_8()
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

/// A section title (`SectionHeading.svelte`), after its icon in the primary at 70% when it has one;
/// what sits at its right end is the caller's. With `more` the title and a chevron after it are
/// the way to its See all (D57). Its own hover: a heading is crossed once, not swept (D24).
pub fn heading(title: String, mark: Option<&'static str>, more: Option<&More>, cx: &App) -> Div {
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
    div()
        .mb_3()
        .flex()
        .items_center()
        .gap_2p5()
        .children(mark.map(|m| icon(m).size_5().flex_none().text_color(primary.opacity(0.7))))
        .child(name)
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
/// cover with a stack behind it, everything else a square cover with a caption (`Shelf.svelte`);
/// with `labels`, Home's Top picks, a tall card each under its label (`pick`).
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
    labels: Option<&[String]>,
    now: Option<&str>,
    more: Option<More>,
    scroll: &ScrollHandle,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    let mode = if labels.is_some() { None } else { mode(items) };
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
    let mut head = heading(title.to_owned(), None, more.as_ref(), cx).px_6();
    if !songs.is_empty() {
        let (all, name) = (songs.clone(), title.to_owned());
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
    let card_slot = match (labels, mode) {
        (Some(_), _) => PICK_SLOT,
        (_, Some("playlist")) => STACK_SLOT,
        _ => CARD_SLOT,
    };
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
    let content = 2. * PAD
        + if songs.is_empty() {
            items.len() as f32 * card_slot
        } else {
            lead + cols as f32 * SONG_COL
        };
    let laid = f32::from(scroll.bounds().size.width);
    let (left, end) = if laid > 0. {
        (-f32::from(scroll.offset().x), f32::from(scroll.max_offset().x))
    } else {
        (0., (content - (view - SIDEBAR)).max(0.))
    };
    let (can_left, can_right) = (left > 4., left < end - 4.);
    // A shelf that fits its width has nothing to page through: no arrows at all (the web hides
    // them, `Shelf.svelte`), and no dimmed pair that only looks broken.
    if end > 0. {
        let theme = cx.theme();
        let (fg, line, muted) = (theme.foreground, theme.border, theme.muted_foreground);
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
            .into_any_element()
        };
        // The side it cannot page to is hidden, as the web hides it (`invisible`): its room stays,
        // so the line between them never shifts.
        let gap = || div().size(px(32.)).flex_none().into_any_element();
        // The thumb is as long as the share of the row on screen, and runs its track as the row
        // runs its length.
        let shown = if laid > 0. { laid } else { view - SIDEBAR };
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
    let row = if !songs.is_empty() {
        let cols: Vec<&[SongItem]> = songs.chunks(4).collect();
        let shown = on_screen(scroll, cols.len(), SONG_COL, view, PAD + lead);
        let shown_lead = on_screen(scroll, others.len(), CARD_SLOT, view, PAD);
        row.child(div().flex_none().w(px(PAD)))
            .child(div().flex_none().w(px(shown_lead.start as f32 * CARD_SLOT)))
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
            .child(div().flex_none().w(px(PAD)))
    } else {
        let shown = on_screen(scroll, items.len(), card_slot, view, PAD);
        // Top picks' panels, in their covers' colours, read in the render that draws them (D51).
        let tints: Vec<Hsla> = match labels {
            Some(_) => items[shown.clone()].iter().map(|i| tint_of(i, window, cx)).collect(),
            None => Vec::new(),
        };
        // The flex gap sits after a spacer too, so each is a gap short of its room.
        let spacer = |w: f32| div().flex_none().w(px(w - GAP));
        row.gap(px(GAP))
            .child(spacer(PAD))
            .when(shown.start > 0, |d| d.child(spacer(shown.start as f32 * card_slot)))
            .children(items[shown.clone()].iter().zip(shown.clone()).map(|(item, i)| {
                let id = SharedString::from(format!("{key}-{i}"));
                // A shelf keeps its form even where one item does not fit it: a stray song in an
                // artist shelf gets the plain card, not a poster it is not.
                match (labels, mode, item.kind) {
                    (Some(labels), _, _) => {
                        let label = labels.get(i).map_or("", String::as_str);
                        pick(item, label, tints[i - shown.start], id, cx)
                    }
                    (_, Some("artist"), "artist") => portrait(item, id, cx),
                    (_, Some("playlist"), "playlist") => stack(item, id, cx),
                    _ => card(item, id, cx),
                }
            }))
            .when(shown.end < items.len(), |d| {
                d.child(spacer((items.len() - shown.end) as f32 * card_slot))
            })
            .child(spacer(PAD))
    };
    div().flex().flex_col().child(head).child(row)
}

/// The page's side margin, which a shelf's heading and its first card keep.
const PAD: f32 = 24.;
/// The line between a shelf's arrows.
const TRACK: f32 = 24.;
/// The sidebar, which a shelf's row leaves out of the window's width.
const SIDEBAR: f32 = 240.;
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
/// A Top picks card and its gap.
const PICK_SLOT: f32 = PICK_W + GAP;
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
