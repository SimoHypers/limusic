//! Browse results as the web UI draws them: a card (`MediaCard.svelte`), a shelf of cards or of
//! song rows (`Shelf.svelte`), a grid of cards (`.card-grid`), and what a click on one does
//! (`browse.ts`: open it, play it, queue it).

use std::rc::Rc;

use gpui::{
    div, prelude::*, px, AnyElement, App, ClickEvent, Div, ElementId, FontWeight, SharedString,
    Window,
};
use gpui_component::button::ButtonVariants as _;
use gpui_component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_component::{ActiveTheme as _, Icon};
use innertube::{BrowseItem, SongItem};
use limusic_core::state::ON_REPEAT_ID;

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
    nav::run(cx, move |st| {
        Box::pin(async move {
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
            match got {
                Ok((items, source, more)) => {
                    st.play_tracks(items, None, source, Some(title), shuffle, more, None).await
                }
                Err(e) => tracing::warn!("could not play {id}: {e}"),
            }
        })
    });
}

/// Queue the whole thing without opening it (`enqueueItem`): next, or at the end.
fn enqueue_item(item: &BrowseItem, next: bool, cx: &mut App) {
    if item.kind == "song" {
        let song = as_song(item);
        return nav::run(cx, move |st| {
            Box::pin(async move {
                if next {
                    st.play_next(vec![song], None).await
                } else {
                    st.add_to_queue(vec![song], None, None).await
                }
            })
        });
    }
    let (kind, id, title) = (item.kind, item.id.clone(), item.title.clone());
    nav::run(cx, move |st| {
        Box::pin(async move {
            let got = if kind == "album" {
                limusic_core::pages::album(&st, id.clone())
                    .await
                    .map(|a| (a.items, a.title, a.continuation))
            } else {
                limusic_core::pages::playlist(&st, id.clone(), None, None)
                    .await
                    .map(|p| (p.items, p.title, p.continuation))
            };
            match got {
                Ok((items, name, more)) => {
                    let from = Some(name.unwrap_or(title));
                    if next {
                        st.play_next(items, from).await
                    } else {
                        st.add_to_queue(items, from, more).await
                    }
                }
                Err(e) => tracing::warn!("could not queue {id}: {e}"),
            }
        })
    });
}

/// A card's menu (`ItemMenu.svelte`): a song's is the track menu; an album's or playlist's plays,
/// shuffles, queues it or starts its radio; an artist's starts the artist's radio.
pub fn item_menu(menu: PopupMenu, item: &BrowseItem) -> PopupMenu {
    if item.kind == "song" {
        return tracks::track_menu(menu, &as_song(item), tracks::From::List);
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
            Rc::new(move |cx| {
                let (id, name) = (id.clone(), name.clone());
                nav::open_player(cx);
                nav::run(cx, move |st| {
                    Box::pin(async move {
                        if let Err(e) = st.start_radio(kind, &id, Some(name), None).await {
                            tracing::warn!("radio did not start: {e}");
                        }
                    })
                });
            }),
        ));
    }
    menu
}

/// A card: the cover (round for an artist) with a play button over it on hover, the title and the
/// subtitle under it. A click opens it; a right-click or the ⋯ opens its menu.
pub fn card(item: &BrowseItem, id: impl Into<ElementId>, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let (muted, hover) = (theme.muted_foreground, theme.accent);
    let (primary, on_primary, bg) = (theme.primary, theme.primary_foreground, theme.background);
    let id: ElementId = id.into();
    let group = SharedString::from(format!("card-{id}"));
    let round = item.kind == "artist";
    let side = CARD_W - 16.;
    let radius = if round { px(side / 2.) } else { theme::radius_lg() };
    let art = if item.id == ON_REPEAT_ID {
        div()
            .size(px(side))
            .rounded(radius)
            .bg(primary.opacity(0.1))
            .flex()
            .items_center()
            .justify_center()
            .child(icon("ListRestartIcon").size(px(40.)).text_color(primary))
            .into_any_element()
    } else {
        let song = SongItem { thumbnail: item.thumbnail.clone(), ..Default::default() };
        cover(&song, side, radius, 400, cx)
    };
    let play = (!round).then(|| {
        let it = item.clone();
        div()
            .id(SharedString::from(format!("{id}-play")))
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
            .cursor_pointer()
            .invisible()
            .group_hover(group.clone(), |s| s.visible())
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                play_item(&it, false, cx)
            })
            .child(icon("PlayIcon").size(px(16.)).text_color(on_primary))
    });
    let more = {
        let it = item.clone();
        div()
            .absolute()
            .top_3()
            .right_3()
            .rounded_full()
            .bg(bg.opacity(0.9))
            .shadow_md()
            .invisible()
            .group_hover(group.clone(), |s| s.visible())
            .child(
                gpui_component::button::Button::new(SharedString::from(format!("{id}-more")))
                    .ghost()
                    .rounded(gpui_component::button::ButtonRounded::Size(px(16.)))
                    .icon(Icon::new(Hi("MoreHorizontalIcon")))
                    .tooltip(t("a11y.track_options"))
                    .dropdown_menu(move |menu, _, _| item_menu(menu, &it)),
            )
    };
    let open = item.clone();
    let menu = item.clone();
    let text = div()
        .min_w_0()
        .when(round, |d| d.text_center())
        .child(div().text_sm().font_weight(FontWeight::MEDIUM).truncate().child(item.title.clone()))
        .when_some(item.subtitle.clone().filter(|s| !s.is_empty()), |d, sub| {
            d.child(div().text_xs().text_color(muted).truncate().child(sub))
        });
    div()
        .id(id)
        .group(group)
        .relative()
        .w(px(CARD_W))
        .flex_none()
        .p_2()
        .flex()
        .flex_col()
        .gap_2()
        .rounded(theme::radius_xl())
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .on_click(move |_, _, cx| open_item(&open, cx))
        .child(div().relative().child(art).children(play))
        .child(text)
        .child(more)
        .context_menu(move |m, _, _| item_menu(m, &menu))
        .into_any_element()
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
