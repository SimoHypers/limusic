//! A song as a row (`TrackRow.svelte`), and the one track menu every list opens, on right-click
//! and on the row's ⋯ (`TrackMenu.svelte`).

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    div, prelude::*, px, relative, AnyElement, AnyView, App, ClickEvent, Context, Div, ElementId,
    FontWeight, Global, Hsla, MouseButton, SharedString, Window,
};
use gpui_component::menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem, StripButton};
use gpui_component::{ActiveTheme as _, Icon, IconNamed, Side};
use innertube::{BrowseItem, Rating, SongItem};

use super::columns::{Col, Set};
use super::hover::{self, Draw, Look};
use super::motion;
use super::nav::{self, Page};
use super::select::{self, Tick};
use super::widgets::*;
use crate::i18n::{t, tf};
use crate::theme;

/// A bundled HugeIcon by name, where gpui-component wants an icon (menus, buttons).
#[derive(Clone, Copy)]
pub struct Hi(pub &'static str);

impl IconNamed for Hi {
    fn path(self) -> SharedString {
        format!("icons/{}.svg", self.0).into()
    }
}

/// Where a row's menu was opened, for the items only that list has.
#[derive(Clone)]
pub enum From {
    List,
    /// A queue row, by its index: the menu can take it out. Ticked while others are, it has them
    /// too, as [`From::Picked`].
    Queue(usize, Option<Many>),
    /// The queue's playing row, which can't leave the queue.
    Playing,
    /// A row of a playlist you can edit: the menu can take it out or move it, through the page.
    Playlist(Yours),
    /// A ticked row while others are ticked with it: Save to playlist, Play next, Add to queue, a drag
    /// and a move take all of them (`TrackRow`'s `rowAdd`). The remove, if any, is still this row's own.
    Picked(Many, Option<Yours>),
    /// The player's ⋮ (`linksOnly`): the queue items are the bar's own.
    Bar,
    /// A row of Library ▸ Songs: the menu takes it out through the page, where it can leave. One
    /// there because its album is saved can't.
    Library(Option<Rc<dyn Fn(&mut App)>>),
}

/// `top` painted over `under`, see-through where both are.
fn over(under: Hsla, top: Hsla) -> Hsla {
    let a = top.a + under.a * (1. - top.a);
    if a <= 0. {
        return under;
    }
    let (u, t) = (gpui::Rgba::from(under), gpui::Rgba::from(top));
    let mix = |u: f32, t: f32| (t * top.a + u * under.a * (1. - top.a)) / a;
    gpui::Rgba { r: mix(u.r, t.r), g: mix(u.g, t.g), b: mix(u.b, t.b), a }.into()
}

/// The ticked songs, read when they are wanted, never each time a row draws.
pub type Many = Rc<dyn Fn(&App) -> Vec<SongItem>>;

/// What the menu of a row in your playlist does, and which of its moves would go somewhere.
#[derive(Clone)]
pub struct Yours {
    pub run: Rc<dyn Fn(Act, &mut App)>,
    pub top: bool,
    pub bottom: bool,
}

#[derive(Clone, Copy)]
pub enum Act {
    Remove,
    Top,
    Bottom,
}

/// What the menu offers for `song`: a strip of quick actions on top (like, dislike,
/// save to playlist, share), then saving to a playlist (the one last used in a click, the rest in a
/// submenu), the queue and radio, where to go, and from the queue or your playlist, taking it out.
pub fn track_menu(
    menu: PopupMenu,
    song: &SongItem,
    from: From,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let local = limusic_core::local::is_local_song(&song.video_id);
    let item = |label: &str, icon: &'static str, f: Rc<dyn Fn(&mut App)>| {
        PopupMenuItem::new(label.to_owned())
            .icon(Icon::new(Hi(icon)))
            .on_click(move |_: &ClickEvent, _: &mut Window, cx: &mut App| f(cx))
    };
    // What Save, the playlist rows and the queue's take: the ticked rows when opened from a selection.
    let songs = match &from {
        From::Picked(many, _) | From::Queue(_, Some(many)) => many(cx),
        _ => vec![song.clone()],
    };
    let mut menu = menu.min_w(px(240.));
    if !local {
        menu = menu.item(strip(song, songs.clone(), cx)).separator();
    }
    menu = playlist_rows(menu, songs.clone(), window, cx);
    // Library ▸ Songs, not Liked Music. Its own rows leave it at the menu's foot, and ticked rows
    // would each be a request.
    let one = !matches!(from, From::Library(_) | From::Picked(..) | From::Queue(_, Some(_)));
    if one && super::rating::savable(song, cx) {
        let saved = super::rating::in_library(song, cx);
        let (label, icon) = match saved {
            true => ("library.remove_from_library", "BookmarkMinus02Icon"),
            false => ("library.save_to_library", "BookmarkAdd02Icon"),
        };
        let s = song.clone();
        let save = Rc::new(move |cx: &mut App| super::rating::set_in_library(&s, !saved, cx));
        menu = menu.item(item(&t(label), icon, save));
    }
    menu = menu.separator();
    // Not red: it only changes what plays next, and red is for what leaves your playlist (D125).
    let unqueue = |ix: usize| {
        item(
            &t("player.remove_from_queue"),
            "Delete02Icon",
            Rc::new(move |cx| {
                nav::run(cx, move |st| Box::pin(async move { st.remove_from_queue(ix).await }))
            }),
        )
    };
    if !matches!(from, From::Bar) {
        let (s, s2) = (songs.clone(), songs);
        menu = menu
            .item(item(
                &t("player.play_next"),
                "ArrowUpNarrowWideIcon",
                Rc::new(move |cx| nav::enqueue(cx, s.clone(), true, None, None)),
            ))
            .item(item(
                &t("player.add_to_queue"),
                "ArrowDownWideNarrowIcon",
                Rc::new(move |cx| nav::enqueue(cx, s2.clone(), false, None, None)),
            ));
        if let From::Queue(ix, None) = &from {
            menu = menu.item(unqueue(*ix));
        }
    }
    if !local {
        let s = song.clone();
        menu = menu.item(item(
            &t("player.start_radio"),
            "Radio02Icon",
            Rc::new(move |cx| {
                nav::start_radio(cx, "song", s.video_id.clone(), Some(s.title.clone()))
            }),
        ));
    }
    let card = super::home::song_card(song.clone());
    menu = super::shortcuts::menu_entry(menu, &card, cx);
    // A selection's menu files only this row: left out there rather than half-done.
    if !matches!(from, From::Picked(..) | From::Queue(_, Some(_))) {
        menu = super::folders::menu_entry(menu, &card, window, cx);
    }
    // The player's own menus (`linksOnly`) reach the effects, the equalizer and the sleep timer too,
    // ticked while on: the bar has no button of its own for them (D72).
    if matches!(from, From::Bar) {
        let on = super::effects::effects_on(cx.global::<nav::Ui>().playback.read(cx));
        // On the right: a row with an icon has no room for a tick on the left, and drew none.
        menu = menu.check_side(Side::Right).item(
            PopupMenuItem::new(t("dialogs.tempo_pitch.title"))
                .icon(Icon::new(Hi("PreferenceVerticalIcon")))
                .checked(on)
                .on_click(|_: &ClickEvent, window: &mut Window, cx: &mut App| {
                    super::effects::open(window, cx)
                }),
        );
        // They shape and pause this computer's sound, so not while the bar is another device's.
        if !super::devices::model(cx).read(cx).remote() {
            menu = menu
                .item(
                    PopupMenuItem::new(t("dialogs.equalizer.title"))
                        .icon(Icon::new(Hi("AudioLinesIcon")))
                        .checked(super::equalizer::on(cx))
                        .on_click(|_: &ClickEvent, window: &mut Window, cx: &mut App| {
                            super::equalizer::open(window, cx)
                        }),
                )
                .item(
                    PopupMenuItem::new(t("player.sleep_timer"))
                        .icon(Icon::new(Hi("Moon02Icon")))
                        .checked(super::sleep::running(cx))
                        .on_click(|_: &ClickEvent, window: &mut Window, cx: &mut App| {
                            super::sleep::open(window, cx)
                        }),
                );
        }
    }
    menu = artist_rows(menu.separator(), song, window, cx);
    if let Some(id) = song.album_id.clone().filter(|_| !local) {
        menu = menu.item(item(
            &t("player.go_to_album"),
            "Vynil02Icon",
            Rc::new(move |cx| nav::go(Page::Album(id.clone()), cx)),
        ));
    }
    if !matches!(from, From::Picked(..) | From::Queue(_, Some(_))) {
        menu = super::friends::send::menu_entry(menu, song, window, cx);
    }
    if !local {
        menu = super::share::copy_entry(menu, super::share::ShareItem::from(song));
    }
    // The line of artists whole, then each one of several.
    let linked = song.artist_runs.iter().filter(|r| r.id.is_some()).map(|r| r.text.clone());
    let names = [song.title.clone(), song.artists.clone()]
        .into_iter()
        .chain(linked)
        .chain(song.album.clone());
    menu = super::share::copy_names(menu, names, window, cx);
    // How this one scrobbles, for good (#404): for who scrobbles, and one song at a time.
    let many = matches!(from, From::Picked(..) | From::Queue(_, Some(_)));
    if !many && limusic_core::lastfm::scrobbling(&nav::state(cx)) {
        let song = song.clone();
        menu = menu.item(
            PopupMenuItem::new(t("player.edit_scrobble"))
                .icon(Icon::new(Hi("PencilEdit02Icon")))
                .on_click(move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                    super::open_scrobble_edit(song.clone(), window, cx)
                }),
        );
    }
    // Where it sits in your playlist, for a list too long to drag across.
    if let From::Playlist(yours) | From::Picked(_, Some(yours)) = &from {
        let moves = [
            (yours.top, "home.move_to_top", "ArrowUpBigIcon", Act::Top),
            (yours.bottom, "home.move_to_bottom", "ArrowDownBigIcon", Act::Bottom),
        ];
        if yours.top || yours.bottom {
            menu = menu.separator();
        }
        for (_, label, icon, act) in moves.into_iter().filter(|m| m.0) {
            let run = yours.run.clone();
            menu = menu.item(item(&t(label), icon, Rc::new(move |cx| run(act, cx))));
        }
    }
    // Block and remove close the menu together, away from the rest.
    menu = menu.separator();
    // Not gated on `artist_id` (`TrackMenu.svelte`): a row whose byline links nothing is exactly
    // the case this exists for, and the name is a key in its own right.
    if !local && !song.artists.trim().is_empty() {
        let first = song.artist_runs.first().map(|r| (r.id.clone(), r.text.clone()));
        let (id, name) = first.unwrap_or_else(|| (song.artist_id.clone(), song.artists.clone()));
        // One the lists missed, while the filter is on (D128).
        if super::ai::on(cx) && !super::ai::song_is(song, cx) {
            let (id, name) = (id.clone(), name.clone());
            menu = menu.item(
                PopupMenuItem::new(t("ai.mark")).icon(Icon::new(Hi("AiAudioIcon"))).on_click(
                    move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                        super::ai::mark(cx, id.clone(), name.clone())
                    },
                ),
            );
        }
        menu = menu.item(
            PopupMenuItem::new(t("player.block_artist"))
                .icon(Icon::new(Hi("UserBlock01Icon")))
                .on_click(move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                    nav::block_artist(cx, id.clone(), name.clone())
                }),
        );
    }
    // Among several ticked, Play next and Add to queue take them all and this only its row: apart.
    if let From::Queue(ix, Some(_)) = &from {
        menu = menu.item(unqueue(*ix));
    }
    // Playing from your playlist: out of that too (#1049). Not among several ticked, where it would
    // read as all of them.
    let row = match from {
        From::Queue(ix, None) => Some(Some(ix)),
        From::Playing | From::Bar => Some(None),
        _ => None,
    };
    if let Some(row) = row.and_then(|ix| super::queue::playlist_row(song, ix, cx)) {
        let video = song.video_id.clone();
        let remove = Rc::new(move |cx: &mut App| {
            super::queue::remove_from_playlist(video.clone(), row.clone(), cx)
        });
        let entry = item(&t("player.remove_from_this_playlist"), "PlayListRemoveIcon", remove);
        menu = menu.item(entry.danger(true));
    }
    match from {
        From::Playlist(yours) | From::Picked(_, Some(yours)) => {
            let remove = Rc::new(move |cx: &mut App| (yours.run)(Act::Remove, cx));
            let entry = item(&t("player.remove_from_playlist"), "PlayListRemoveIcon", remove);
            menu = menu.item(entry.danger(true))
        }
        From::Library(Some(remove)) => {
            let entry = item(&t("library.remove_from_library"), "BookmarkCheck02Icon", remove);
            menu = menu.item(entry.danger(true))
        }
        _ => {}
    }
    menu
}

/// Go to artist: a row for one artist, a submenu naming each when the song credits several with
/// a page (a feature, a duet), where the web's menu only reached the first.
fn artist_rows(
    menu: PopupMenu,
    song: &SongItem,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let linked: Vec<(String, String)> = song
        .artist_runs
        .iter()
        .filter_map(|r| r.id.clone().map(|id| (id, r.text.clone())))
        .collect();
    let go = |id: String| {
        move |_: &ClickEvent, _: &mut Window, cx: &mut App| nav::go(Page::Artist(id.clone()), cx)
    };
    if linked.len() > 1 {
        let icon = Some(Icon::new(Hi("UserListIcon")));
        return menu.submenu_with_icon(
            icon,
            t("player.go_to_artist"),
            window,
            cx,
            move |sub, _, _| {
                linked.iter().fold(sub.max_w(px(320.)), |sub, (id, name)| {
                    let (face_id, name) = (id.clone(), clip(name));
                    let row = move |_: &mut Window, cx: &mut App| {
                        let face = SongItem { thumbnail: face(&face_id, cx), ..Default::default() };
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .child(cover(&face, 22., px(11.), 48, cx))
                            .child(name.clone())
                    };
                    sub.item(PopupMenuItem::element(row).on_click(go(id.clone())))
                })
            },
        );
    }
    match song.artist_id.clone().or_else(|| linked.into_iter().next().map(|(id, _)| id)) {
        Some(id) => menu.item(
            PopupMenuItem::new(t("player.go_to_artist"))
                .icon(Icon::new(Hi("UserListIcon")))
                .on_click(go(id)),
        ),
        None => menu,
    }
}

/// Artists' pictures for the artists submenu, by channel id. `None` is asked and not (yet) found.
#[derive(Default)]
struct Faces(HashMap<String, Option<String>>);

impl Global for Faces {}

/// An artist's picture: the library's when they are in it, else their page's, fetched the first
/// time the submenu shows them and kept for the session (one request per artist, never on the
/// parent menu's open). A failed fetch leaves the placeholder.
fn face(id: &str, cx: &mut App) -> Option<String> {
    if let Some(url) = cx.default_global::<Faces>().0.get(id) {
        return url.clone();
    }
    let library = cx.global::<nav::Ui>().library.read(cx);
    let known = library.artists.iter().find(|a| a.id == id).and_then(|a| a.thumbnail.clone());
    cx.global_mut::<Faces>().0.insert(id.to_owned(), known.clone());
    if known.is_some() {
        return known;
    }
    let (st, key) = (nav::state(cx), id.to_owned());
    let job = limusic_core::rt::spawn(async move {
        let client = limusic_core::pages::metadata_client(&st)?;
        let page = st.it.artist(client, &key).await.map_err(|e| e.to_string())?;
        Ok::<_, String>(page.avatar.or(page.thumbnail))
    });
    let id = id.to_owned();
    cx.spawn(async move |cx| {
        if let Ok(Ok(Some(url))) = job.await {
            let _ = cx.update(|cx| {
                cx.global_mut::<Faces>().0.insert(id, Some(square(&url)));
                cx.refresh_windows();
            });
        }
    })
    .detach();
    None
}

/// An artist page's picture is a wide banner: ask Google's CDN for a square crop of it, which
/// `thumb` then sizes.
pub(super) fn square(url: &str) -> String {
    match url.split_once('=') {
        Some((base, _)) if url.contains("googleusercontent.com") => {
            format!("{base}=w48-h48-p-l90-rj")
        }
        _ => url.to_owned(),
    }
}

/// The menu's quick actions: like and dislike (lit when given), save to playlist (the picker, for
/// every playlist at once) and share. Like and dislike rate the song the menu is for.
fn strip(song: &SongItem, songs: Vec<SongItem>, cx: &App) -> PopupMenuItem {
    let rating = super::rating::rating_of(song, cx);
    let (liked, disliked) = (rating == Rating::Like, rating == Rating::Dislike);
    let (s, s2) = (song.clone(), song.clone());
    let share = super::share::ShareItem::from(song);
    PopupMenuItem::Strip(vec![
        StripButton::new(
            Hi(if liked { "ThumbsUpIconFill" } else { "ThumbsUpIcon" }),
            t(if liked { "player.remove_from_liked" } else { "common.like" }),
            liked,
            move |_, _, cx| super::rating::toggle_like(&s, cx),
        ),
        StripButton::new(
            Hi(if disliked { "ThumbsDownIconFill" } else { "ThumbsDownIcon" }),
            t(if disliked { "player.remove_dislike" } else { "common.dislike" }),
            disliked,
            move |_, _, cx| super::rating::toggle_dislike(&s2, cx),
        ),
        StripButton::new(Hi("PlayListAddIcon"), t("player.save_to_playlist"), false, {
            move |_, window, cx| super::picker::open_many(songs.clone(), false, window, cx)
        }),
        StripButton::new(Hi("Share08Icon"), t("player.share"), false, move |_, window, cx| {
            super::share::open(&share, window, cx)
        }),
    ])
}

/// "Add to <the playlist last used>" in one click, then every playlist `songs` can go in as a
/// submenu, ending in New playlist. A song a playlist already holds is left out, as the picker's
/// Skip does.
fn playlist_rows(
    menu: PopupMenu,
    songs: Vec<SongItem>,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    use super::picker::{self, Mode};
    let targets = picker::targets(&songs, cx);
    let last = nav::state(cx).db.get_setting(picker::LAST_PLAYLIST);
    let mut menu = menu;
    if let Some(p) = last.and_then(|id| targets.iter().find(|p| p.id == id)).cloned() {
        let songs = songs.clone();
        menu = menu.item(
            PopupMenuItem::new(tf("player.add_to_named", &[("name", &clip(&p.title))]))
                .icon(Icon::new(Hi("PlayListAddIcon")))
                .on_click(move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                    picker::add(songs.clone(), vec![p.clone()], Mode::Skip, false, cx)
                }),
        );
    }
    let icon = Some(Icon::new(Hi("PlayListIcon")));
    menu.submenu_with_icon(icon, t("player.add_to_playlist"), window, cx, move |sub, _, _| {
        let mut sub = sub.scrollable(true).min_w(px(200.)).max_w(px(320.));
        for p in &targets {
            let (songs, p) = (songs.clone(), p.clone());
            sub = sub.item(PopupMenuItem::new(clip(&p.title)).on_click(
                move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                    picker::add(songs.clone(), vec![p.clone()], Mode::Skip, false, cx)
                },
            ));
        }
        let songs = songs.clone();
        sub.separator().item(
            PopupMenuItem::new(t("nav.new_playlist")).icon(Icon::new(Hi("Add01Icon"))).on_click(
                move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                    super::playlists::open_new(songs.clone(), false, window, cx)
                },
            ),
        )
    })
}

/// A name short enough for a menu row: a playlist or album title can run to a sentence.
pub(super) fn clip(name: &str) -> String {
    const MAX: usize = 32;
    match name.char_indices().nth(MAX) {
        Some((at, _)) => format!("{}\u{2026}", name[..at].trim_end()),
        None => name.to_owned(),
    }
}

/// Options for [`track_row`].
#[derive(Clone, Copy, Default)]
pub struct RowOpts {
    /// The number column, counting from here; none hides it.
    pub index: Option<usize>,
    /// No cover: an album's rows all share one.
    pub hide_thumb: bool,
    /// The playing song: drawn in the primary color, a speaker for its number.
    pub active: bool,
    /// A shelf's row (`TrackRow`'s `compact`): the length after the artists. Otherwise it has a
    /// column of its own at the row's end.
    pub compact: bool,
    /// Its plays (`TrackRow`'s `showPlayCount`), on a row that is not `compact` and has a count.
    pub plays: bool,
    /// The window is `lg` (1024px or more): the plays take a centred column as wide as the title's.
    pub wide: bool,
    /// A queue row: a track dynamic shuffle lined up wears its mark before the artist.
    pub queue: bool,
    /// Select mode: a box leads the row (in the queue it takes the number's place), a ticked row is
    /// tinted, in one shape with the ticked ones beside it, and the number stays put under the
    /// pointer (a click ticks it, it does not play).
    pub select: Option<Tick>,
    /// Under a column header (album and playlist pages): the row lays out as the header does
    /// (`columns`), one cell per column, and decides the plays and the length by them.
    pub columns: Option<Cells>,
    /// An artist's own page: a song by them alone names its album under the title, where their
    /// name would only repeat the page's.
    pub album: bool,
    /// A suggestion's Add pill after the ⋯ (`PlaylistSuggestions`), and whether the song just went
    /// in. Its click is the row's `on_add`.
    pub add: Option<bool>,
    /// Drawn in place by a panel of its own (`motion::hovered`), not through the hover layer: the
    /// pill lights from its own hover.
    pub in_place: bool,
    /// On the suggestions' card (`bg-muted/40`): its lit copy is painted on the card's tint, not
    /// the page's.
    pub card: bool,
    /// The keyboard is on this row (`rows.rs`): the kit's focus line, just inside its edge.
    pub ring: bool,
}

/// What a suggestion's Add pill runs.
pub type OnAdd = Rc<dyn Fn(&mut App)>;

/// What a row under a column header shows beyond the song itself.
#[derive(Clone, Copy)]
pub struct Cells {
    pub set: Set,
    /// Its plays on this device (Your plays); blank, not 0, when never played.
    pub mine: Option<i64>,
    pub dates: super::stats::Dates,
}

/// The fixed slot that ends every row and the header over it: the length (`min-w-[5ch]`) and the
/// ⋯, so no column can move with what a row holds. The web's is wider: its rows carry rating
/// thumbs and a saved mark there; ours sit after the title.
pub(super) const END_W: f32 = 74.;

/// The title's share of the room the fixed cells leave (`flex-[4_1_0%]`); the album takes 3.
pub(super) fn share<E: Styled>(e: E, parts: f32) -> E {
    e.flex_grow(parts).flex_shrink_1().flex_basis(relative(0.)).min_w_0()
}

/// A song row: number, cover, title over artists and length, the ⋯ menu. A click goes to `on_play`
/// (which plays it, or in select mode ticks it, Shift ranging); a right-click opens the same menu
/// as the ⋯.
///
/// The page draws it at rest; under the pointer the hover layer draws its lit copy over it (D24):
/// the wash fades in over 150 ms with the ⋯, and the number gives way to a play button. Rows were
/// the surface #311 took every transition off in the web UI.
pub fn track_row(
    id: impl Into<ElementId>,
    song: &SongItem,
    opts: RowOpts,
    from: From,
    cx: &App,
    on_play: impl Fn(&ClickEvent, &mut App) + 'static,
) -> AnyElement {
    pick_row(id, song, opts, from, None, cx, on_play)
}

/// [`track_row`] with a suggestion's Add pill (`opts.add`) running `on_add`.
pub fn pick_row(
    id: impl Into<ElementId>,
    song: &SongItem,
    opts: RowOpts,
    from: From,
    on_add: Option<OnAdd>,
    cx: &App,
    on_play: impl Fn(&ClickEvent, &mut App) + 'static,
) -> AnyElement {
    let id: ElementId = id.into();
    let (copy, key) = (song.clone(), id.clone());
    let draw: Draw = Rc::new(move |look, _, cx| {
        // Over Home's header canvas the layer paints the base (D24).
        let base = (!hover::under()).then(|| cx.theme().background);
        row_face(&key, &copy, opts, look, false, base, cx).into_any_element()
    });
    let menu_song = song.clone();
    let row = row_face_with(&id, song, opts, Look::REST, true, None, on_add, cx)
        .on_click(move |ev, _, cx| on_play(ev, cx));
    hover::report(carried(row, song, &from), id, draw)
        .context_menu(move |menu, window, cx| {
            track_menu(menu, &menu_song, from.clone(), window, cx)
        })
        .into_any_element()
}

/// `el` drags `song`: dropped on a playlist in the sidebar, it goes in (D73), with every song ticked
/// beside it.
pub(super) fn carried(
    el: gpui::Stateful<gpui::Div>,
    song: &SongItem,
    from: &From,
) -> gpui::Stateful<gpui::Div> {
    let picked = match from {
        From::Picked(many, _) => Some(many.clone()),
        _ => None,
    };
    el.on_drag(super::sidebar::Dragged::new(song.clone()), move |d, grab, _, cx| {
        if let Some(many) = &picked {
            d.take(many(cx));
        }
        let mut song = d.song.clone();
        if d.songs().len() > 1 {
            song.title = tf("selection.count", &[("count", &d.songs().len().to_string())]);
        }
        cx.new(|_| super::queue::Ghost { song, grab })
    })
}

/// The most a queue row gives the name of who added the song: the artist keeps the rest.
const ADDER_W: f32 = 84.;

/// A row drawn at `look`. `live` takes clicks and has a bare ⋯ spot (the page's row, or a queue row
/// fading in place); otherwise it is the layer's inert copy. `base` is what an opaque copy is
/// painted on; without one the wash is see-through.
pub(super) fn row_face(
    id: &ElementId,
    song: &SongItem,
    opts: RowOpts,
    look: Look,
    live: bool,
    base: Option<Hsla>,
    cx: &App,
) -> gpui::Stateful<gpui::Div> {
    row_face_with(id, song, opts, look, live, base, None, cx)
}

/// [`row_face`] with the Add pill's click.
#[allow(clippy::too_many_arguments)]
pub(super) fn row_face_with(
    id: &ElementId,
    song: &SongItem,
    opts: RowOpts,
    look: Look,
    live: bool,
    base: Option<Hsla>,
    on_add: Option<OnAdd>,
    cx: &App,
) -> gpui::Stateful<gpui::Div> {
    let theme = cx.theme();
    let base = base.map(|b| if opts.card { b.blend(theme.muted.opacity(0.4)) } else { b });
    let (muted, primary, wash, fg) =
        (theme.muted_foreground, theme.primary, theme.accent, theme.foreground);
    let t = look.t;
    // Under a column header (album and playlist pages): links, marks and a ⋯ that always shows.
    let table = opts.columns.is_some();
    // In select mode the row keeps its number under the pointer: a click ticks, it does not play.
    let play_t = if opts.select.is_some() { 0. } else { t };
    let pick = opts.select.unwrap_or_default();
    // The queue's column has no room for a box beside the number, so one gives way to the other.
    let boxed = if opts.queue { pick.shown } else { 0. };
    let rest = (1. - play_t) * (1. - boxed);
    let centred = || div().absolute().inset_0().flex().items_center().justify_center();
    let number = opts.index.map(|ix| {
        let lit = opts.active;
        div()
            .relative()
            .w_5()
            .flex_none()
            .flex()
            .justify_center()
            .text_xs()
            .text_color(if lit { primary } else { muted })
            // Kept in the flow, invisible on the playing row: it sizes the column.
            .child(div().when(lit, |d| d.invisible()).opacity(rest).child((ix + 1).to_string()))
            .when(lit, |d| {
                d.child(
                    centred()
                        .opacity(rest)
                        .child(icon("VolumeHighIcon").size(px(14.)).text_color(primary)),
                )
            })
            .when(play_t > 0., |d| {
                d.child(centred().opacity(play_t).child(
                    icon("PlayIcon").size(px(14.)).text_color(if lit { primary } else { muted }),
                ))
            })
            .when(boxed > 0., |d| {
                d.child(centred().opacity(boxed).child(select::check(pick.on, cx)))
            })
    });
    let duration = song.duration.clone().unwrap_or_default();
    let by = match song.album.as_deref().map(str::trim) {
        Some(album) if opts.album && song.artist_runs.len() <= 1 && !album.is_empty() => album,
        _ => song.artists.trim(),
    };
    let second = match (by, duration.as_str()) {
        ("", d) if opts.compact => d.to_owned(),
        (a, "") => a.to_owned(),
        (a, _) if !opts.compact => a.to_owned(),
        (a, d) => format!("{a} · {d}"),
    };
    // A fixed slot, `min-w-[5ch]`, so the ⋯ stays in its column whatever the digits (#463).
    let length = (!opts.compact && !duration.is_empty()).then(|| {
        div()
            .flex_none()
            .min_w(px(34.))
            .map(|d| if table { d.text_center() } else { d.text_right() })
            .text_xs()
            .text_color(muted)
            .child(duration)
    });
    // Next to the length, or, on a wide row that is mostly empty between them, a column of its own.
    let plays = song.play_count.as_deref().filter(|_| opts.plays && !opts.compact);
    let plays = plays.filter(|_| opts.columns.is_none()).map(|n| {
        div()
            .map(|d| if opts.wide { d.flex_1().flex_shrink_0() } else { d.flex_none() })
            .flex()
            .items_center()
            .justify_center()
            .text_xs()
            .text_color(muted)
            .child(div().truncate().child(tf("library.play_count", &[("count", n)])))
    });
    let dots = div().flex_none().size_8().flex().items_center().justify_center().child(if table {
        icon("MoreHorizontalIcon").size(px(16.)).text_color(muted.blend(fg.opacity(t)))
    } else {
        motion::reveal(icon("MoreHorizontalIcon").size(px(16.)).text_color(fg), t)
    });
    let more = if live {
        hover::menu_spot(SharedString::from(format!("{id}-more")))
            .flex_none()
            .rounded(theme::radius_md())
            .child(dots)
            .into_any_element()
    } else {
        dots.into_any_element()
    };
    let local = limusic_core::local::is_local_song(&song.video_id);
    // Rated from the row itself while the pointer is on it (D137).
    let rates = table && !local && opts.select.is_none();
    let thumbs = match (live, base) {
        _ if !rates => None,
        (true, _) => Some(thumb_spots(id, song)),
        (false, Some(b)) if t > 0. => {
            Some(thumbs_face(id, song, b.blend(wash.opacity(t)), cx).opacity(t))
        }
        _ => None,
    };
    // In a Listen Together room, who added it: their face on the cover, their name before the artist.
    let adder = if opts.queue { super::together::adder(song, cx) } else { None };
    let liked = table && !local && super::rating::rating_of(song, cx) == Rating::Like;
    let saved = if table && !local { super::rating::saved_in(song, cx) } else { Vec::new() };
    let title_lines = div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .child(
            div()
                .min_w_0()
                .flex()
                .items_center()
                .gap_1p5()
                .child(
                    div()
                        .min_w_0()
                        .text_sm()
                        .font_weight(if table { FontWeight::BOLD } else { FontWeight::MEDIUM })
                        .truncate()
                        .when(opts.active, |d| d.text_color(primary))
                        .child(song.title.clone()),
                )
                .when(!saved.is_empty(), |d| d.child(saved_mark(id, saved, live, primary)))
                .when(liked, |d| {
                    d.child(icon("ThumbsUpIconFill").size(px(14.)).flex_none().text_color(primary))
                }),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap_1()
                .min_w_0()
                .text_xs()
                .text_color(muted)
                // In front of the artist, where the explicit mark goes: it says where the
                // track came from, and the title keeps its whole width to truncate in.
                // The narrow queue panel drops it (`hideRating`): the queue is not where you
                // decide what to listen to.
                .when(song.explicit && !opts.queue, |d| d.child(explicit(id, live, muted)))
                .when(opts.queue && song.suggested, |d| d.child(suggested_mark(id, cx)))
                .when(super::ai::song_is(song, cx), |d| d.child(super::ai::badge(cx)))
                .when_some(adder.as_ref(), |d, by| {
                    let said = by.said();
                    let name = div()
                        .id(SharedString::from(format!("{id}-adder")))
                        .flex_none()
                        .max_w(px(ADDER_W))
                        .truncate()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(fg)
                        .child(by.shown())
                        .tooltip(move |window, cx| {
                            gpui_component::tooltip::Tooltip::new(said.clone()).build(window, cx)
                        });
                    d.child(name).when(!second.is_empty(), |d| d.child("·"))
                })
                .map(|d| match table {
                    true => d.child(artist_links(id, song, live, fg)),
                    false => d.child(div().min_w_0().truncate().child(second)),
                }),
        );
    let radius = if theme::extra(cx).material { 14. } else { f32::from(theme::radius_lg()) };
    // Ticked rows side by side are one shape: no corners where they meet.
    let corner = |beside: f32| px(radius * (1. - pick.on * beside));
    let (top, bottom) = (corner(pick.above), corner(pick.below));
    // A ticked row is tinted (`bg-primary/15`) over the hover wash, so a tick shows at once on the
    // row under the pointer.
    let lit = wash.opacity(t);
    let fill = over(base.map_or(lit, |b| b.blend(lit)), primary.opacity(0.15 * pick.on));
    div()
        .id(id.clone())
        // A uniform_list lays a row out as its own root: without this it is as wide as its text,
        // so a long title runs past the list and takes the ⋯ with it.
        .w_full()
        .h(px(56.))
        .p_2()
        .flex()
        .items_center()
        .gap_3()
        .rounded_tl(top)
        .rounded_tr(top)
        .rounded_bl(bottom)
        .rounded_br(bottom)
        .when(live, |d| d.cursor_pointer())
        .when(fill.a > 0., |d| d.bg(fill))
        .children(
            opts.select
                .filter(|_| !opts.queue)
                .map(|pick| select::box_slot(pick.shown).child(select::check(pick.on, cx))),
        )
        .child(
            div()
                .relative()
                .flex()
                .items_center()
                .gap_3()
                .map(|d| if opts.columns.is_some() { share(d, 4.) } else { d.flex_1().min_w_0() })
                .children(number)
                .when(!opts.hide_thumb, |d| {
                    let art = cover(song, 40., theme::radius_md(), 96, cx);
                    d.child(match &adder {
                        Some(by) => div()
                            .relative()
                            .flex_none()
                            .child(art)
                            .child(
                                div()
                                    .absolute()
                                    .bottom(px(-5.))
                                    .right(px(-5.))
                                    .rounded_full()
                                    .border_2()
                                    .border_color(theme::extra(cx).card)
                                    .child(by.face(18.)),
                            )
                            .into_any_element(),
                        None => art.into_any_element(),
                    })
                })
                .child(title_lines)
                .children(thumbs),
        )
        .children(plays)
        .map(|d| match opts.columns {
            Some(c) => d.children(cells(id, song, c, live, cx)).child(
                div()
                    .flex_none()
                    .w(px(END_W))
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap_2()
                    .children(length)
                    .child(more),
            ),
            None => d.children(length).child(more),
        })
        .children(opts.add.map(|added| add_pill(id, added, live, opts.in_place, on_add, cx)))
        // Drawn by the lit copy too, which would cover it.
        .when(opts.ring, |d| {
            let line = div().absolute().inset_0().border_1().border_color(theme.ring);
            d.child(line.rounded_t(top).rounded_b(bottom))
        })
}

/// The two thumbs a table row shows under the pointer, at the end of its title: each one's rating
/// and the key its light goes by.
fn thumbs(id: &ElementId) -> [(Rating, SharedString); 2] {
    [
        (Rating::Like, SharedString::from(format!("{id}-like"))),
        (Rating::Dislike, SharedString::from(format!("{id}-dislike"))),
    ]
}

/// A thumb's square, and the fade the title runs out in before them.
const THUMB: f32 = 28.;
const FADE: f32 = 32.;

/// The thumbs' bare hit spots on the page's row. They act only once the row has been lit long enough
/// for them to show ([`hover::settled`]): a tap, or a click on the way past, plays the row.
fn thumb_spots(id: &ElementId, song: &SongItem) -> Div {
    let spot = |(rating, key): (Rating, SharedString)| {
        let (row, down, song) = (id.clone(), id.clone(), song.clone());
        div()
            .id(key.clone())
            .flex_none()
            .size(px(THUMB))
            .on_hover(link_hover(key))
            .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                if hover::settled(cx, &down) {
                    cx.stop_propagation()
                }
            })
            .on_click(move |_, _, cx| {
                if !hover::settled(cx, &row) {
                    return;
                }
                cx.stop_propagation();
                match rating {
                    Rating::Like => super::rating::toggle_like(&song, cx),
                    _ => super::rating::toggle_dislike(&song, cx),
                }
            })
    };
    div().absolute().top_0().right_0().h_full().flex().items_center().children(thumbs(id).map(spot))
}

/// The thumbs as the lit copy draws them, over the end of a long title, which fades into `row`, the
/// row's own colour.
fn thumbs_face(id: &ElementId, song: &SongItem, row: Hsla, cx: &App) -> Div {
    let theme = cx.theme();
    let (fg, muted, primary, wash) =
        (theme.foreground, theme.muted_foreground, theme.primary, theme.accent);
    let now = super::rating::rating_of(song, cx);
    let thumb = |(rating, key): (Rating, SharedString)| {
        let (on, lit) = (now == rating, LINK.with_borrow(|l| l.as_ref() == Some(&key)));
        let name = match (rating, on) {
            (Rating::Like, true) => "ThumbsUpIconFill",
            (Rating::Like, false) => "ThumbsUpIcon",
            (_, true) => "ThumbsDownIconFill",
            (_, false) => "ThumbsDownIcon",
        };
        let ink = match (on, lit) {
            (true, _) => primary,
            (_, true) => fg,
            _ => muted,
        };
        div()
            .flex_none()
            .size(px(THUMB))
            .flex()
            .items_center()
            .justify_center()
            .rounded(theme::radius_md())
            .when(lit, |d| d.bg(wash))
            .child(icon(name).size(px(15.)).text_color(ink))
    };
    let solid = FADE / (FADE + 2. * THUMB);
    let fade = gpui::linear_gradient(
        90.,
        gpui::linear_color_stop(row.opacity(0.), 0.),
        gpui::linear_color_stop(row, solid),
    );
    let ends = div().absolute().top_0().right_0().h_full().pl(px(FADE)).bg(fade);
    ends.flex().items_center().children(thumbs(id).map(thumb))
}

/// The explicit mark before the artist, saying what it is on hover (the page's row; its copy and
/// the web's draw it bare).
fn explicit(id: &ElementId, live: bool, colour: Hsla) -> AnyElement {
    let mark = explicit_mark(14., colour);
    if !live {
        return mark.into_any_element();
    }
    div()
        .id(SharedString::from(format!("{id}-explicit")))
        .flex_none()
        .flex()
        .child(mark)
        .tooltip(|window, cx| {
            gpui_component::tooltip::Tooltip::new(t("a11y.explicit")).build(window, cx)
        })
        .into_any_element()
}

/// A suggestion's Add pill (`PlaylistSuggestions`' trailing button): always shown, as adding is
/// what the shelf is for; filled once the song is in. On a page the row's lit copy draws it lit
/// when the pointer is on it (as a link, D24); in a panel of its own it fades in place.
fn add_pill(
    id: &ElementId,
    added: bool,
    live: bool,
    in_place: bool,
    on_add: Option<OnAdd>,
    cx: &App,
) -> AnyElement {
    let key = SharedString::from(format!("{id}-add"));
    let theme = cx.theme();
    let (fg, border, primary, on_primary) =
        (theme.foreground, theme.border, theme.primary, theme.primary_foreground);
    let look = move |lit: f32| {
        let lit = if added { 1. } else { lit };
        let ink = fg.blend(on_primary.opacity(lit));
        div()
            .flex_none()
            .ml_1()
            .h_8()
            .px_3()
            .flex()
            .items_center()
            .gap_1p5()
            .rounded(theme::radius_4xl())
            .border_1()
            .border_color(border.blend(primary.opacity(lit)))
            .bg(primary.opacity(lit))
            .text_xs()
            .font_weight(FontWeight::MEDIUM)
            .text_color(ink)
            .child(
                icon(if added { "Tick02Icon" } else { "PlusSignIcon" })
                    .size(px(14.))
                    .text_color(ink),
            )
            .child(if added { t("library.suggestion_added") } else { t("common.add") })
    };
    if !live {
        let lit = LINK.with_borrow(|l| l.as_ref() == Some(&key));
        return look(if lit { 1. } else { 0. }).into_any_element();
    }
    let click = move |cx: &mut App| {
        // The page may go on before the pointer leaves: nothing stays lit for its row.
        LINK.set(None);
        if let Some(add) = on_add.as_ref().filter(|_| !added) {
            add(cx)
        }
    };
    let quiet = |el: gpui::Stateful<Div>| {
        el.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
    };
    if in_place {
        let el = key.clone();
        return motion::hovered(key, move |h, _, _| {
            h.track(quiet(look(h.t).id(el)))
                .cursor_pointer()
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    click(cx)
                })
                .into_any_element()
        })
        .into_any_element();
    }
    quiet(look(0.).id(key.clone()))
        .cursor_pointer()
        .on_hover(link_hover(key))
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            click(cx)
        })
        .into_any_element()
}

/// A row's cells under the column header, one per column whether it has a value or not, so none
/// pulls its neighbours out from under their labels.
fn cells(id: &ElementId, song: &SongItem, c: Cells, live: bool, cx: &App) -> Vec<AnyElement> {
    let (muted, fg, bg) =
        (cx.theme().muted_foreground, cx.theme().foreground, cx.theme().background);
    let text = |col: Col, s: String| {
        div()
            .flex_none()
            .w(px(col.width()))
            .truncate()
            .text_xs()
            .text_color(muted)
            .when(matches!(col, Col::Plays | Col::Mine), |d| d.text_center())
            .child(s)
    };
    c.set
        .iter()
        .map(|col| match col {
            Col::Album => {
                let cell = share(div(), 3.).flex().text_xs();
                let name = div().min_w_0().truncate().text_color(muted);
                let name = name.child(song.album.clone().unwrap_or_default());
                cell.child(match song.album_id.clone() {
                    Some(album) => link(format!("{id}-album").into(), name, live, fg, move |cx| {
                        nav::go(Page::Album(album.clone()), cx)
                    }),
                    None => name.into_any_element(),
                })
                .into_any_element()
            }
            // The day it went in, in words while it is recent; the full date and time on hover.
            Col::Added => {
                use chrono::TimeZone as _;
                let at = song.added_at.and_then(|at| chrono::Local.timestamp_opt(at, 0).single());
                let Some(at) = at else { return text(col, String::new()).into_any_element() };
                let day = at.date_naive();
                let cell = text(col, added_label(day, chrono::Local::now().date_naive(), &c.dates));
                if !live {
                    return cell.into_any_element();
                }
                let full = tf(
                    "columns.added_at",
                    &[("date", &c.dates.full(day)), ("time", &c.dates.clock(at.timestamp()))],
                );
                cell.id(SharedString::from(format!("{id}-added")))
                    .tooltip(move |window, cx| {
                        gpui_component::tooltip::Tooltip::new(full.clone()).build(window, cx)
                    })
                    .into_any_element()
            }
            // Several members' avatars overlap on a Taste Match row, three at most; who on hover.
            Col::By => div()
                .id(SharedString::from(format!("{id}-by")))
                .when_some(song.added_by.clone().filter(|_| live), |d, who| {
                    let who = tf("library.added_by", &[("user", &who)]);
                    d.tooltip(move |window, cx| {
                        gpui_component::tooltip::Tooltip::new(who.clone()).build(window, cx)
                    })
                })
                .flex_none()
                .w(px(col.width()))
                .flex()
                .children(song.added_by_avatars.iter().take(3).enumerate().map(|(i, url)| {
                    gpui::img(super::covers::net(thumb(url, 60)))
                        .size_5()
                        .flex_none()
                        .rounded_full()
                        .border_2()
                        .border_color(bg)
                        .when(i > 0, |d| d.ml(px(-6.)))
                }))
                .into_any_element(),
            Col::Plays => text(col, song.play_count.clone().unwrap_or_default()).into_any_element(),
            Col::Mine => {
                text(col, c.mine.filter(|&n| n > 0).map(|n| n.to_string()).unwrap_or_default())
                    .into_any_element()
            }
        })
        .collect()
}

/// Date added as a row shows it: "Today", "Yesterday", the weekday for the rest of the week, then
/// the date ("Aug 17, 2025"). A day ahead of this clock reads as a date.
fn added_label(
    day: chrono::NaiveDate,
    today: chrono::NaiveDate,
    dates: &super::stats::Dates,
) -> String {
    match (today - day).num_days() {
        0 => t("columns.added_today"),
        1 => t("columns.added_yesterday"),
        2..=6 => dates.weekday_of(day),
        _ => dates.medium(day),
    }
}

thread_local! {
    /// The link in a row the pointer is on (an artist, the album), by key: the row's lit copy draws
    /// it underlined in the foreground. The page's row carries no hover style (D24), and the copy
    /// over it would hide one anyway.
    static LINK: RefCell<Option<SharedString>> = const { RefCell::new(None) };
}

/// A link inside a row: `el` going to `go` on a click instead of playing the row (`ArtistLine`'s
/// buttons, the album cell). Live, it tells the hover layer when the pointer is on it; the copy
/// then draws it lit and underlined.
fn link(
    key: SharedString,
    el: Div,
    live: bool,
    fg: Hsla,
    go: impl Fn(&mut App) + 'static,
) -> AnyElement {
    if !live {
        let lit = LINK.with_borrow(|l| l.as_ref() == Some(&key));
        return el.when(lit, |d| d.text_color(fg).underline()).into_any_element();
    }
    el.id(key.clone())
        .on_hover(link_hover(key))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            // The page goes before the pointer leaves the link: it would stay lit for its row.
            LINK.set(None);
            go(cx)
        })
        .into_any_element()
}

/// Tells the hover layer the pointer came onto or left the link `key`, so the row's copy draws it
/// lit.
fn link_hover(key: SharedString) -> impl Fn(&bool, &mut Window, &mut App) + 'static {
    move |on, _, cx| {
        let changed = LINK.with_borrow_mut(|l| match on {
            true => l.replace(key.clone()).as_ref() != Some(&key),
            // Only its own: the next link may have taken it in the same move.
            false => l.take_if(|k| *k == key).is_some(),
        });
        if changed {
            let layer = cx.global::<nav::Ui>().hover.entity_id();
            cx.notify(layer);
        }
    }
}

/// The artist line under a table row's title (`ArtistLine.svelte`): each artist with a channel
/// links to its page, the rest is plain text, the last part cut at the end.
fn artist_links(id: &ElementId, song: &SongItem, live: bool, fg: Hsla) -> Div {
    let line = div().min_w_0().flex().overflow_hidden().whitespace_nowrap();
    let runs = &song.artist_runs;
    if !runs.iter().any(|r| r.id.is_some()) {
        return line.child(div().min_w_0().truncate().child(song.artists.clone()));
    }
    line.children(runs.iter().enumerate().map(|(i, r)| {
        let part = div().child(r.text.clone());
        let part = if i + 1 == runs.len() { part.min_w_0().truncate() } else { part.flex_none() };
        match r.id.clone() {
            Some(artist) => link(format!("{id}-artist-{i}").into(), part, live, fg, move |cx| {
                nav::go(Page::Artist(artist.clone()), cx)
            }),
            None => part.into_any_element(),
        }
    }))
}

/// The saved mark after a table row's title (`SavedInPlaylists.svelte`): your playlists holding
/// the song. Pointing at it opens a card naming them, each a link; the copy draws the mark alone.
pub(super) fn saved_mark(
    id: &ElementId,
    lists: Vec<BrowseItem>,
    live: bool,
    primary: Hsla,
) -> AnyElement {
    let mark = icon("CheckmarkCircle03Icon").size(px(14.)).text_color(primary);
    if !live {
        return div().flex_none().child(mark).into_any_element();
    }
    let lists = Rc::new(lists);
    div()
        .id(SharedString::from(format!("{id}-saved")))
        .flex_none()
        .child(mark)
        // A click stays out of the row's way: the card is what it is for.
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(|_, _, cx| cx.stop_propagation())
        .tooltip_show_delay(Duration::from_millis(150))
        .hoverable_tooltip(move |_, cx| {
            let lists = lists.clone();
            AnyView::from(cx.new(|_| SavedCard { lists }))
        })
        .into_any_element()
}

/// The card the saved mark opens: the covers and how many, then each playlist (three at most,
/// "and N more"); one playlist is the whole card, and the link. The web fans the covers out like
/// a hand of sleeves; GPUI cannot turn a picture, so they overlap flat.
struct SavedCard {
    lists: Rc<Vec<BrowseItem>>,
}

impl Render for SavedCard {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        const SHOWN: usize = 3;
        let theme = cx.theme();
        let (muted, primary, accent, border, pop, pop_fg) = (
            theme.muted_foreground,
            theme.primary,
            theme.accent,
            theme.border,
            theme.popover,
            theme.popover_foreground,
        );
        let lists = self.lists.clone();
        let single = lists.len() == 1;
        let go = |p: &BrowseItem| {
            let p = p.clone();
            move |_: &ClickEvent, _: &mut Window, cx: &mut App| super::cards::open_item(&p, cx)
        };
        let side = if single { 56. } else { 40. };
        let covers = div().flex_none().flex().children(lists.iter().take(SHOWN).enumerate().map(
            |(i, p)| {
                let art = SongItem { thumbnail: p.thumbnail.clone(), ..Default::default() };
                div()
                    .flex_none()
                    .rounded(theme::radius_md())
                    .border_2()
                    .border_color(pop)
                    .when(i > 0, |d| d.ml(px(-20.)))
                    .child(cover(&art, side, theme::radius_md(), 96, cx))
            },
        ));
        let count = lists.len().to_string();
        let names = div()
            .min_w_0()
            .flex_1()
            .child(
                div()
                    .text_size(px(10.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(primary)
                    .child(t("library.saved_in").to_uppercase()),
            )
            .child(div().truncate().text_sm().font_weight(FontWeight::SEMIBOLD).child(if single {
                lists[0].title.clone()
            } else {
                tf("library.saved_in_count", &[("count", &count)])
            }))
            .when_some(lists[0].subtitle.clone().filter(|_| single), |d, s| {
                d.child(div().truncate().text_xs().text_color(muted).child(s))
            });
        let head = div().flex().items_center().gap_3().p_3().child(covers).child(names);
        let extra = (lists.len().saturating_sub(SHOWN)).to_string();
        div()
            .w(px(256.))
            .overflow_hidden()
            .rounded(theme::radius_xl())
            .border_1()
            .border_color(border)
            .bg(pop)
            .text_color(pop_fg)
            .shadow_lg()
            .map(|d| match single {
                true => d.child(
                    head.id("saved-card-one")
                        .cursor_pointer()
                        .hover(move |s| s.bg(accent))
                        .on_click(go(&lists[0])),
                ),
                false => d.child(head).child(
                    div()
                        .px_1p5()
                        .pb_1p5()
                        .children(lists.iter().take(SHOWN).enumerate().map(|(i, p)| {
                            div()
                                .id(("saved-card", i))
                                .rounded(theme::radius_lg())
                                .px_2()
                                .py_1p5()
                                .cursor_pointer()
                                .hover(move |s| s.bg(accent))
                                .on_click(go(p))
                                .child(div().truncate().text_sm().child(p.title.clone()))
                                .when_some(p.subtitle.clone(), |d, s| {
                                    d.child(div().truncate().text_xs().text_color(muted).child(s))
                                })
                        }))
                        .when(lists.len() > SHOWN, |d| {
                            d.child(
                                div()
                                    .px_2()
                                    .pt_1()
                                    .text_xs()
                                    .text_color(muted)
                                    .child(tf("library.saved_in_more", &[("count", &extra)])),
                            )
                        }),
                ),
            })
    }
}

/// Dynamic shuffle's star (`SuggestedIcon`), in the primary colour, saying so on hover.
pub(super) fn suggested_mark(id: &ElementId, cx: &App) -> impl IntoElement {
    div()
        .id(ElementId::from(SharedString::from(format!("{id}-suggested"))))
        .flex_none()
        .child(icon("SuggestedIcon").size(px(12.)).text_color(cx.theme().primary))
        .tooltip(|window, cx| {
            gpui_component::tooltip::Tooltip::new(t("player.suggested")).build(window, cx)
        })
}

#[cfg(test)]
mod tests {
    use super::{added_label, clip, square};

    #[test]
    fn a_banner_is_asked_for_square() {
        let banner = "https://lh3.googleusercontent.com/abc=w1440-h600-p-l90-rj";
        assert_eq!(square(banner), "https://lh3.googleusercontent.com/abc=w48-h48-p-l90-rj");
        assert_eq!(square("/home/me/art.jpg"), "/home/me/art.jpg");
    }

    #[test]
    fn date_added_reads_in_words_for_a_week() {
        let dates = crate::ui::stats::Dates::new("en");
        let day = |d| chrono::NaiveDate::from_ymd_opt(2026, 12, d).unwrap();
        let today = day(18);
        assert_eq!(added_label(day(18), today, &dates), crate::i18n::t("columns.added_today"));
        assert_eq!(added_label(day(17), today, &dates), crate::i18n::t("columns.added_yesterday"));
        assert_eq!(added_label(day(15), today, &dates), "Tuesday");
        assert_eq!(added_label(day(11), today, &dates), "Dec 11, 2026");
        assert_eq!(added_label(day(19), today, &dates), "Dec 19, 2026");
    }

    #[test]
    fn a_long_name_is_clipped_on_a_character() {
        assert_eq!(clip("Daughter from Hell"), "Daughter from Hell");
        assert_eq!(clip(&"é".repeat(40)), format!("{}\u{2026}", "é".repeat(32)));
        // The space before the cut goes too.
        assert_eq!(
            clip(&format!("{} tail", "a".repeat(31))),
            format!("{}\u{2026}", "a".repeat(31))
        );
    }
}
