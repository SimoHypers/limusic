//! Browse results as the web UI draws them: a card (`MediaCard.svelte`), a shelf of cards or of
//! song rows (`Shelf.svelte`), a grid of cards (`.card-grid`), and what a click on one does
//! (`browse.ts`: open it, play it, queue it).

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    canvas, div, prelude::*, px, AnyElement, App, Bounds, ClickEvent, Div, ElementId, FontWeight,
    Pixels, SharedString, Stateful, Window,
};
use gpui_component::button::ButtonVariants as _;
use gpui_component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_component::{ActiveTheme as _, Icon};
use innertube::{BrowseItem, SongItem};
use limusic_core::state::ON_REPEAT_ID;

use super::motion;
use super::nav::{self, Page};
use super::tracks::{self, Hi, RowOpts};
use super::widgets::*;
use crate::i18n::t;
use crate::theme;

/// A card's slot (`w-40`, the web UI's medium card size).
pub const CARD_W: f32 = 160.;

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
/// becomes the queue, its radio seeding autoplay.
pub fn play_item(item: &BrowseItem, shuffle: bool, cx: &mut App) {
    if item.kind == "song" {
        return play_song(as_song(item), cx);
    }
    nav::open_player(cx);
    let (kind, id, title) = (item.kind, item.id.clone(), item.title.clone());
    nav::try_run(cx, move |st| async move {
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
        let (items, source, more) = got.map_err(|e| {
            tracing::warn!("could not play {id}: {e}");
            t("toasts.could_not_play")
        })?;
        st.play_tracks(items, None, source, Some(title), shuffle, more, None).await;
        Ok(None)
    });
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
        Ok(Some(nav::queued_toast(n, next)))
    });
}

/// A card's menu (`ItemMenu.svelte`): a song's is the track menu; an album's or playlist's plays,
/// shuffles, queues it or starts its radio; an artist's starts the artist's radio.
pub fn item_menu(menu: PopupMenu, item: &BrowseItem, cx: &App) -> PopupMenu {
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
            menu = menu.item(entry(label, icon, Rc::new(move |cx| play_item(&it, shuffle, cx))));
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
    menu
}

/// A card: the cover (round for an artist) with a play button over it on hover, the title and the
/// subtitle under it. A click opens it; a right-click or the ⋯ opens its menu.
///
/// The page draws it at rest and never redraws it for the pointer: the hover (MediaCard.svelte,
/// with what #341 took out of it there) is drawn over it by the hover layer (`hover.rs`): the
/// wash fades in over 150 ms, the cover leans in to 104% with its shadow over 300 ms, the play
/// button and the ⋯ fade in, the play button rising 4px into place. The buttons themselves stay
/// here, see-through, so clicks and the ⋯ menu belong to the page.
pub fn card(item: &BrowseItem, id: impl Into<ElementId>, cx: &App) -> AnyElement {
    let id: ElementId = id.into();
    let frame: Rc<Cell<Option<(Bounds<Pixels>, Bounds<Pixels>)>>> = Rc::default();
    let seen = frame.clone();
    let (key, moved_key, lit) = (id.clone(), id.clone(), item.clone());
    let menu = item.clone();
    face(item, &id, Look::REST, true, cx)
        .child(
            canvas(
                move |bounds, window, cx| {
                    let clip = window.content_mask().bounds;
                    seen.set(Some((bounds, clip)));
                    super::hover::moved(cx, &moved_key, bounds, clip);
                },
                |_, _, _, _| {},
            )
            .absolute()
            .size_full(),
        )
        .on_hover(move |on, _, cx| {
            if let Some((bounds, clip)) = frame.get() {
                super::hover::card(cx, key.clone(), &lit, bounds, clip, *on);
            }
        })
        .context_menu(move |m, _, cx| item_menu(m, &menu, cx))
        .into_any_element()
}

/// Where a card is between rest (0) and lit (1): its wash and ⋯, its cover's lean, its play
/// button's rise.
#[derive(Clone, Copy)]
pub struct Look {
    pub t: f32,
    pub lean: f32,
    pub rise: f32,
}

impl Look {
    const REST: Look = Look { t: 0., lean: 0., rise: 0. };
}

/// A card drawn at `look`. `live` is the page's card: it takes the clicks and holds the real
/// buttons, see-through. Otherwise it is the hover layer's copy: opaque, so it covers the card under
/// it exactly, and inert, its buttons only drawn.
pub fn face(item: &BrowseItem, id: &ElementId, look: Look, live: bool, cx: &App) -> Stateful<Div> {
    let still = motion::still(cx);
    let theme = cx.theme();
    let (muted, wash) = (theme.muted_foreground, theme.accent);
    let (primary, on_primary, bg, fg) =
        (theme.primary, theme.primary_foreground, theme.background, theme.foreground);
    let round = item.kind == "artist";
    let side = CARD_W - 16.;
    // The cover grows about its centre into the card's padding; the layout keeps its place.
    let grown = side * if still { 1. } else { 1. + 0.04 * look.lean };
    let inset = (grown - side) / 2.;
    let radius = if round { px(grown / 2.) } else { theme::radius_lg() };
    let art = if item.id == ON_REPEAT_ID {
        div()
            .size(px(grown))
            .rounded(radius)
            .bg(bg.blend(primary.opacity(0.1)))
            .flex()
            .items_center()
            .justify_center()
            .child(icon("ListRestartIcon").size(px(40.)).text_color(primary))
            .into_any_element()
    } else {
        let song = SongItem { thumbnail: item.thumbnail.clone(), ..Default::default() };
        cover(&song, grown, radius, 400, cx)
    };
    let play_bottom = px(8. - if still { 0. } else { 4. * (1. - look.rise) });
    let play = (!round).then(|| {
        if live {
            let it = item.clone();
            icon_button(
                SharedString::from(format!("{id}-play")),
                "PlayIcon",
                16.,
                t("player.play"),
                on_primary,
                cx,
                move |_, _, cx| play_item(&it, false, cx),
            )
            .primary()
            .size_9()
            .absolute()
            .bottom_2()
            .right_2()
            .opacity(0.)
            .into_any_element()
        } else {
            motion::reveal(
                div()
                    .absolute()
                    .bottom(play_bottom)
                    .right_2()
                    .size_9()
                    .rounded_full()
                    .bg(primary)
                    .shadow_lg()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon("PlayIcon").size(px(16.)).text_color(on_primary)),
                look.rise,
            )
            .into_any_element()
        }
    });
    let more = if live {
        let it = item.clone();
        div()
            .absolute()
            .top_3()
            .right_3()
            .opacity(0.)
            .child(
                gpui_component::button::Button::new(SharedString::from(format!("{id}-more")))
                    .custom(ghost(fg, cx))
                    .rounded(gpui_component::button::ButtonRounded::Size(px(16.)))
                    .icon(Icon::new(Hi("MoreHorizontalIcon")))
                    .tooltip(t("a11y.track_options"))
                    .dropdown_menu(move |menu, _, cx| item_menu(menu, &it, cx)),
            )
            .into_any_element()
    } else {
        motion::reveal(
            div()
                .absolute()
                .top_3()
                .right_3()
                .size_8()
                .rounded_full()
                .bg(bg.opacity(0.9))
                .shadow_md()
                .flex()
                .items_center()
                .justify_center()
                .child(icon("MoreHorizontalIcon").size(px(16.)).text_color(fg)),
            look.t,
        )
        .into_any_element()
    };
    let text = div()
        .min_w_0()
        .when(round, |d| d.text_center())
        .child(div().text_sm().font_weight(FontWeight::MEDIUM).truncate().child(item.title.clone()))
        .when_some(item.subtitle.clone().filter(|s| !s.is_empty()), |d, sub| {
            d.child(div().text_xs().text_color(muted).truncate().child(sub))
        });
    let cover_box = div()
        .relative()
        .size(px(side))
        .flex_none()
        // The lean's shadow, faded rather than grown (the web's reasoning holds: one blur, kept).
        .when(look.lean > 0., |d| {
            d.child(
                div()
                    .absolute()
                    .top(px(-inset))
                    .left(px(-inset))
                    .size(px(grown))
                    .rounded(radius)
                    .shadow_xl()
                    .opacity(look.lean),
            )
        })
        .child(div().absolute().top(px(-inset)).left(px(-inset)).child(art))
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
        .when(!live, |d| d.bg(bg.blend(wash.opacity(look.t))))
        .when(live, |d| d.cursor_pointer().on_click(move |_, _, cx| open_item(&open, cx)))
        .child(cover_box)
        .child(text)
        .child(more)
}

/// A section title (`SectionHeading.svelte`), with what sits at its right end.
pub fn heading(title: String) -> Div {
    div().mb_4().flex().items_center().gap_2p5().child(
        div()
            .min_w_0()
            .truncate()
            .font_family(theme::heading())
            .text_xl()
            .font_weight(FontWeight::BOLD)
            .child(title),
    )
}

/// What a shelf is drawn as: the kind three quarters of its items share (`mode` in Shelf.svelte).
fn mostly_songs(items: &[BrowseItem]) -> bool {
    let songs = items.iter().filter(|i| i.kind == "song").count();
    !items.is_empty() && songs * 4 >= items.len() * 3
}

/// One shelf: its heading, then a row of cards that scrolls sideways, or, for a shelf of songs,
/// columns of four song rows. The page keeps scrolling up and down over it.
// shortcut: no fades or arrow buttons at the row's ends yet; a wheel tilt, a touchpad or the
// scrollbar pages it.
pub fn shelf(key: &str, title: &str, items: &[BrowseItem], now: Option<&str>, cx: &App) -> Div {
    let row = div()
        .id(SharedString::from(format!("shelf-{key}")))
        .flex()
        .overflow_x_scroll()
        .restrict_scroll_to_axis()
        .pb_2();
    let row = if mostly_songs(items) {
        let songs: Vec<SongItem> = items.iter().filter(|i| i.kind == "song").map(as_song).collect();
        row.children(songs.chunks(4).enumerate().map(|(c, col)| {
            div().w(px(360.)).flex_none().pr_6().flex().flex_col().children(
                col.iter().enumerate().map(|(r, song)| {
                    let s = song.clone();
                    tracks::track_row(
                        SharedString::from(format!("{key}-{c}-{r}")),
                        song,
                        RowOpts {
                            active: now == Some(song.video_id.as_str()),
                            ..Default::default()
                        },
                        tracks::From::List,
                        cx,
                        // A home shelf is a pile of suggestions: one plays, autoplay takes over.
                        move |cx| play_song(s.clone(), cx),
                    )
                }),
            )
        }))
    } else {
        row.gap_2().children(
            items
                .iter()
                .enumerate()
                .map(|(i, item)| card(item, SharedString::from(format!("{key}-{i}")), cx)),
        )
    };
    div().flex().flex_col().child(heading(title.to_owned())).child(row)
}

/// Cards in rows that wrap at the page's width (`.card-grid`: fixed 10rem columns).
pub fn grid(key: &str, items: &[BrowseItem], cx: &App) -> Div {
    div().flex().flex_wrap().gap_2().children(
        items
            .iter()
            .enumerate()
            .map(|(i, item)| card(item, SharedString::from(format!("{key}-{i}")), cx)),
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
    fn a_shelf_is_songs_when_three_quarters_are() {
        let mix = |songs: usize, albums: usize| {
            let mut v = vec![item("song"); songs];
            v.extend(vec![item("album"); albums]);
            mostly_songs(&v)
        };
        assert!(mix(3, 1) && !mix(2, 2) && !mix(0, 0));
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
