//! The album, playlist and artist pages (`routes/album`, `routes/playlist`, `routes/artist`): a
//! header with the art and the play buttons, the songs, then the shelves under them. One list, so
//! the header scrolls away with the songs and a 5,000-song playlist only draws what is on screen.

use std::sync::Arc;

use gpui::{
    div, list, prelude::*, px, AnyElement, App, Context, Entity, FontWeight, ListAlignment,
    ListState, ScrollHandle, SharedString, Window,
};
use gpui_component::button::ButtonVariants as _;
use gpui_component::{ActiveTheme as _, Icon};
use innertube::{AlbumPage, ArtistCarousel, ArtistPage, BrowseItem, PlaylistPage, SongItem};
use limusic_core::state::{AppState, ON_REPEAT_ID};

use super::cards;
use super::nav::{self, fetch, Page};
use super::tracks::{self, Hi, RowOpts};
use super::widgets::*;
use crate::i18n::t;
use crate::model::Playback;
use crate::theme;

enum Data {
    Album(AlbumPage),
    Playlist(PlaylistPage),
    Artist(ArtistPage),
}

#[derive(Clone, Copy)]
enum Row {
    Header,
    /// A section title over the songs (the artist's top songs).
    Songs,
    Track(usize),
    Shelf(usize),
    Footer,
}

pub struct DetailPage {
    state: Arc<AppState>,
    page: Page,
    data: Option<Data>,
    error: Option<String>,
    rows: Vec<Row>,
    list: ListState,
    loading_more: bool,
    /// Each shelf's sideways scroll, by its place in the page's shelves.
    shelf_scroll: Vec<ScrollHandle>,
    now: Option<String>,
}

impl DetailPage {
    pub(super) fn new(
        state: Arc<AppState>,
        page: Page,
        playback: &Entity<Playback>,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(playback, |this, pb, cx| {
            let now = pb.read(cx).now.as_ref().map(|s| s.video_id.clone());
            if now != this.now {
                this.now = now;
                cx.notify();
            }
        })
        .detach();
        let list = ListState::new(1, ListAlignment::Top, px(800.));
        let this = cx.entity().downgrade();
        list.set_scroll_handler(move |ev, _, cx| {
            if ev.visible_range.end + 20 >= ev.count {
                let _ = this.update(cx, |this, cx| this.load_more(cx));
            }
        });
        let mut me = DetailPage {
            state,
            page,
            data: None,
            error: None,
            rows: vec![Row::Footer],
            list,
            loading_more: false,
            shelf_scroll: Vec::new(),
            now: playback.read(cx).now.as_ref().map(|s| s.video_id.clone()),
        };
        me.load(cx);
        me
    }

    pub fn page(&self) -> &Page {
        &self.page
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let st = self.state.clone();
        let page = self.page.clone();
        fetch(
            cx,
            async move {
                match page {
                    Page::Album(id) => limusic_core::pages::album(&st, id).await.map(Data::Album),
                    Page::Playlist(id) => {
                        limusic_core::pages::playlist(&st, id, None, None).await.map(Data::Playlist)
                    }
                    Page::Artist(id) => {
                        let client = limusic_core::pages::metadata_client(&st)?;
                        st.it.artist(client, &id).await.map(Data::Artist).map_err(|e| e.to_string())
                    }
                    _ => Err("not a detail page".into()),
                }
            },
            |this, got, cx| {
                match got {
                    Ok(data) => this.data = Some(data),
                    Err(e) => this.error = Some(e),
                }
                this.layout();
                cx.notify();
            },
        );
    }

    /// The rows for what is loaded.
    fn layout(&mut self) {
        let mut rows = vec![Row::Header];
        let (songs, shelves) = match &self.data {
            Some(Data::Album(a)) => (a.items.len(), a.sections.len()),
            Some(Data::Playlist(p)) => (p.items.len(), 0),
            Some(Data::Artist(a)) => {
                if !a.top_songs.is_empty() {
                    rows.push(Row::Songs);
                }
                (a.top_songs.len(), a.sections.len())
            }
            None => (0, 0),
        };
        rows.extend((0..songs).map(Row::Track));
        rows.extend((0..shelves).map(Row::Shelf));
        rows.push(Row::Footer);
        self.list.reset(rows.len());
        self.rows = rows;
    }

    /// The next page of a long playlist, as its end comes into view.
    fn load_more(&mut self, cx: &mut Context<Self>) {
        let Some(Data::Playlist(p)) = &self.data else { return };
        let Some(token) = p.continuation.clone() else { return };
        if self.loading_more {
            return;
        }
        self.loading_more = true;
        let st = self.state.clone();
        fetch(
            cx,
            async move {
                let client = limusic_core::pages::metadata_client(&st)?;
                st.it.playlist_continuation(client, &token).await.map_err(|e| e.to_string())
            },
            |this, got, cx| {
                this.loading_more = false;
                let Some(Data::Playlist(p)) = &mut this.data else { return };
                match got {
                    Ok(more) => {
                        let (at, n) = (1 + p.items.len(), more.items.len());
                        p.items.extend(more.items);
                        p.continuation = more.continuation;
                        this.rows.splice(at..at, (at - 1..at - 1 + n).map(Row::Track));
                        this.list.splice(at..at, n);
                    }
                    Err(e) => {
                        tracing::warn!("playlist: next page failed: {e}");
                        p.continuation = None;
                        super::toast::error(cx, t("toasts.could_not_load_more"));
                    }
                }
                cx.notify();
            },
        );
    }

    fn songs(&self) -> &[SongItem] {
        match &self.data {
            Some(Data::Album(a)) => &a.items,
            Some(Data::Playlist(p)) => &p.items,
            Some(Data::Artist(a)) => &a.top_songs,
            None => &[],
        }
    }

    fn shelves(&self) -> &[ArtistCarousel] {
        match &self.data {
            Some(Data::Album(a)) => &a.sections,
            Some(Data::Artist(a)) => &a.sections,
            _ => &[],
        }
    }

    /// What plays the page: its songs, the radio that follows them, its name for "Playing from",
    /// the rest of a long playlist for the engine to walk.
    fn source(&self) -> Source {
        match &self.data {
            Some(Data::Album(a)) => (
                a.items.clone(),
                a.playlist_id.clone(),
                a.title.clone().unwrap_or_default(),
                a.continuation.clone(),
            ),
            Some(Data::Playlist(p)) => {
                let Page::Playlist(id) = &self.page else { unreachable!() };
                let source = (id != ON_REPEAT_ID).then(|| id.clone());
                (
                    p.items.clone(),
                    source,
                    p.title.clone().unwrap_or_default(),
                    p.continuation.clone(),
                )
            }
            Some(Data::Artist(a)) => {
                (a.top_songs.clone(), None, a.name.clone().unwrap_or_default(), None)
            }
            None => Default::default(),
        }
    }

    fn play(&self, start: Option<usize>, shuffle: bool, cx: &mut App) {
        play_source(self.source(), start, shuffle, cx)
    }

    /// The artist's Shuffle: their songs playlist when the page names one, shuffled, else the top
    /// songs shown.
    fn shuffle_artist(&self, cx: &mut App) {
        let Some(Data::Artist(a)) = &self.data else { return };
        let Some(pid) = a.top_songs_id.clone() else { return self.play(None, true, cx) };
        let (fallback, name) = (a.top_songs.clone(), a.name.clone().unwrap_or_default());
        nav::open_player(cx);
        nav::run(cx, move |st| {
            Box::pin(async move {
                let (items, source, more) =
                    match limusic_core::pages::playlist(&st, pid.clone(), None, None).await {
                        Ok(p) if !p.items.is_empty() => (p.items, Some(pid), p.continuation),
                        _ => (fallback, None, None),
                    };
                st.play_tracks(items, None, source, Some(name), true, more, None).await
            })
        });
    }

    /// Play, Shuffle or Radio under a header (`rounded-full` in the web UI): the kit's primary
    /// button, or its outline one.
    fn pill(
        &self,
        id: &'static str,
        icon_name: &'static str,
        label: String,
        primary: bool,
        cx: &mut Context<Self>,
        on_click: impl Fn(&mut Self, &mut App) + 'static,
    ) -> impl IntoElement {
        button(id)
            .map(|b| if primary { b.primary() } else { b.outline() })
            .icon(Icon::new(Hi(icon_name)))
            .label(label)
            .rounded_full()
            .h(px(40.))
            .px(px(if primary { 24. } else { 20. }))
            .font_weight(FontWeight::SEMIBOLD)
            .on_click(cx.listener(move |this, _, _, cx| on_click(this, cx)))
    }

    fn header(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, primary) = (theme.muted_foreground, theme.primary);
        let side = 112.;
        let art = |thumb: Option<&String>, round: bool, cx: &App| {
            let radius = if round { px(side / 2.) } else { theme::radius_xl() };
            let song = SongItem { thumbnail: thumb.cloned(), ..Default::default() };
            cover(&song, side, radius, 400, cx)
        };
        let (kicker, title, line, art, artist) = match &self.data {
            Some(Data::Album(a)) => (
                a.subtitle.clone().unwrap_or_else(|| t("common.album_singular")),
                a.title.clone().unwrap_or_default(),
                a.second_subtitle.clone(),
                art(a.thumbnail.as_ref(), false, cx),
                a.artist.clone().map(|name| (name, a.artist_id.clone())),
            ),
            Some(Data::Playlist(p)) => {
                let on_repeat = matches!(&self.page, Page::Playlist(id) if id == ON_REPEAT_ID);
                let art = if on_repeat {
                    div()
                        .size(px(side))
                        .flex_none()
                        .rounded(theme::radius_xl())
                        .bg(primary.opacity(0.1))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon("ListRestartIcon").size(px(48.)).text_color(primary))
                        .into_any_element()
                } else {
                    art(p.cover.as_ref().or(p.thumbnail.as_ref()), false, cx)
                };
                (
                    t("common.playlist_singular"),
                    p.title.clone().unwrap_or_default(),
                    p.subtitle.clone(),
                    art,
                    None,
                )
            }
            Some(Data::Artist(a)) => (
                t("common.artist_singular"),
                a.name.clone().unwrap_or_default(),
                a.monthly_listeners.clone().or(a.subscribers.clone()),
                art(a.avatar.as_ref().or(a.thumbnail.as_ref()), true, cx),
                None,
            ),
            None => return div().h(px(1.)).into_any_element(),
        };
        let artist = artist.map(|(name, id)| {
            div()
                .id("artist-link")
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.foreground)
                .when_some(id, |d, id| {
                    d.cursor_pointer()
                        .hover(|s| s.underline())
                        .on_click(move |_, _, cx| nav::go(Page::Artist(id.clone()), cx))
                })
                .child(name)
        });
        let is_artist = matches!(self.data, Some(Data::Artist(_)));
        let buttons = div().flex().items_center().gap_3().map(|d| {
            if is_artist {
                d.child(self.pill(
                    "shuffle",
                    "ShuffleIcon",
                    t("common.shuffle"),
                    true,
                    cx,
                    |this, cx| this.shuffle_artist(cx),
                ))
                .child(self.pill(
                    "radio",
                    "Radio02Icon",
                    t("common.radio"),
                    false,
                    cx,
                    |this, cx| {
                        let Page::Artist(id) = this.page.clone() else { return };
                        let name = match &this.data {
                            Some(Data::Artist(a)) => a.name.clone(),
                            _ => None,
                        };
                        nav::start_radio(cx, "artist", id, name);
                    },
                ))
            } else {
                d.child(self.pill("play", "PlayIcon", t("player.play"), true, cx, |this, cx| {
                    this.play(None, false, cx)
                }))
                .child(self.pill(
                    "shuffle",
                    "ShuffleIcon",
                    t("common.shuffle"),
                    false,
                    cx,
                    |this, cx| this.play(None, true, cx),
                ))
            }
        });
        div()
            .px_6()
            .pt_10()
            .pb_5()
            .flex()
            .flex_col()
            .gap_5()
            .child(
                div().flex().items_end().gap_5().child(art).child(
                    div()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(muted)
                                .truncate()
                                .child(kicker.to_uppercase()),
                        )
                        .child(
                            div()
                                .mt_1()
                                .font_family(theme::heading())
                                .text_3xl()
                                .font_weight(FontWeight::BOLD)
                                .child(title),
                        )
                        .child(
                            div()
                                .mt_2()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap_x_2()
                                .text_sm()
                                .text_color(muted)
                                .children(artist)
                                .when_some(line.filter(|l| !l.is_empty()), |d, l| d.child(l)),
                        ),
                ),
            )
            .child(buttons)
            .into_any_element()
    }

    fn row(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        match self.rows.get(ix).copied().unwrap_or(Row::Footer) {
            Row::Header => self.header(cx),
            Row::Songs => div()
                .px_6()
                .pt_4()
                .child(cards::heading(t("artist.top_songs"), None, cx))
                .into_any_element(),
            Row::Track(i) => {
                let Some(song) = self.songs().get(i) else { return div().into_any_element() };
                let hide_thumb = matches!(self.data, Some(Data::Album(_)));
                let this = cx.entity().downgrade();
                div()
                    .px_4()
                    .child(tracks::track_row(
                        SharedString::from(format!("track-{i}")),
                        song,
                        RowOpts {
                            index: Some(i),
                            hide_thumb,
                            active: self.now.as_deref() == Some(song.video_id.as_str()),
                            ..Default::default()
                        },
                        tracks::From::List,
                        cx,
                        move |cx| {
                            if let Some(this) = this.upgrade() {
                                let src = this.read(cx).source();
                                play_source(src, Some(i), false, cx);
                            }
                        },
                    ))
                    .into_any_element()
            }
            Row::Shelf(i) => {
                let scroll = cards::shelf_scroll(&mut self.shelf_scroll, i);
                let Some(s) = self.shelves().get(i) else { return div().into_any_element() };
                let items: &[BrowseItem] = &s.items;
                div()
                    .px_6()
                    .pt_8()
                    .child(cards::shelf(
                        &format!("detail-{i}"),
                        &s.title,
                        None,
                        items,
                        self.now.as_deref(),
                        &scroll,
                        window,
                        cx,
                    ))
                    .into_any_element()
            }
            Row::Footer => match (&self.data, &self.error) {
                (None, Some(e)) => div()
                    .px_6()
                    .py_10()
                    .text_sm()
                    .text_color(muted)
                    .child(e.clone())
                    .into_any_element(),
                (None, None) => super::skeleton::detail(
                    matches!(self.page, Page::Artist(_)),
                    !matches!(self.page, Page::Album(_)),
                    8,
                )
                .into_any_element(),
                _ if self.loading_more => div()
                    .px_4()
                    .children((0..3).map(|_| super::skeleton::row(true)))
                    .into_any_element(),
                _ => div().py_10().into_any_element(),
            },
        }
    }
}

/// Songs, the playlist behind them, the name "Playing from" shows, the rest of the list to walk.
pub(super) type Source = (Vec<SongItem>, Option<String>, String, Option<String>);

/// Play a page's songs from `start` (none: the top, or a random one when shuffled).
pub(super) fn play_source(src: Source, start: Option<usize>, shuffle: bool, cx: &mut App) {
    let (items, source, name, more) = src;
    if items.is_empty() {
        return;
    }
    nav::open_player(cx);
    nav::run(cx, move |st| {
        Box::pin(async move {
            st.play_tracks(items, start, source, Some(name), shuffle, more, None).await
        })
    });
}

impl Render for DetailPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The shelves drawn below say where their fades are.
        super::hover::FADES.take();
        div().size_full().child(
            list(self.list.clone(), cx.processor(|this, ix, window, cx| this.row(ix, window, cx)))
                .size_full(),
        )
    }
}
