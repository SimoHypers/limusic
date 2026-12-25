//! Browse-surface parsing: home feed, library playlists, playlist/album pages. context/08.
//!
//! Same tolerant walk-the-tree approach as `metadata.rs` (reuses its helpers): we locate the few
//! renderer node types we care about anywhere in the response and pull only the fields the UI
//! needs — robust to YouTube reshuffling the surrounding container tree.
//! - `musicCarouselShelfRenderer` → a home section (a titled row of cards).
//! - `musicTwoRowItemRenderer`     → a card (playlist / album / artist / song).
//! - `musicResponsiveListItemRenderer` → a track row (shared with search; via `parse_list_item`).

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::metadata::{
    album_id, artist_runs, artists_from_runs, duration_from_runs, find_all, find_all_shallow,
    find_first_str, first_artist_id, flex_column_text, flex_runs, is_explicit, is_upload_endpoint,
    is_upload_row, is_video_endpoint, is_video_row, is_video_type, is_year, last_thumbnail,
    list_item_video_id, parse_episode_item, parse_list_item, play_count, runs_text, runs_text_opt,
    ArtistRun, SongItem,
};

/// One clickable card in a home carousel or library grid. Flat + `kind`-tagged so the UI can
/// switch cheaply: `song` plays `id` (a videoId); `playlist`/`album`/`artist` navigate to the
/// browse page for `id` (a browseId).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BrowseItem {
    /// `song` | `playlist` | `album` | `artist`.
    #[serde(deserialize_with = "static_kind")]
    pub kind: Kind,
    /// videoId (song) or browseId (playlist/album/artist).
    pub id: String,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thumbnail: Option<String>,
    /// "3:47" — only on song rows from a list-style carousel (a card shelf carries none). Kept out
    /// of `subtitle` so the queue and the scrobbler still get a clean artist string.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration: Option<String>,
    /// Song cards only: the track's album (`MPRE…`), carried into the SongItem a played card
    /// becomes. Without it the ⋯ menu and the player bar offer no "Go to album" (issue #253).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub album_id: Option<String>,
    /// The `subtitle` artist line run by run, each tagged with its channel id when it links one.
    /// On a song card it is carried so a card that gets played (search rows, home shelves) reaches
    /// the player bar with the same navigable artists a track row has; on an album or playlist card
    /// it is the only structured artist identity there is, which is what the blocked-artist filter
    /// matches. Empty when nothing in the line links a channel.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub artist_runs: Vec<ArtistRun>,
    /// Song rows only: the play count as YouTube abbreviates it ("2.5B"), from a search row's
    /// plays column. Absent on rows that carry no such column (home cards, carousels).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub play_count: Option<String>,
    /// Song cards only: this card links a music video, not the audio track. Drives the
    /// "hide music videos" setting.
    #[serde(default)]
    pub is_video: bool,
    /// Song cards only: one of the user's own uploads, which only an authenticated client can
    /// stream. Carried so a card played from a shelf reaches the orchestrator with the flag set.
    #[serde(default)]
    pub is_upload: bool,
    /// YouTube marks this card explicit ([`is_explicit`]) — a track, or an album whose tracks are.
    #[serde(default)]
    pub explicit: bool,
    /// The round picture YouTube Music sets on the card's corner (`thumbnailCornerOverlay`): a
    /// community playlist's owner, the first run of its subtitle.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar: Option<String>,
}

/// A titled row of cards on the home feed.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Section {
    pub title: String,
    /// Which of home's known sections this is, whatever language the title is in (#476). `None`
    /// for anything else, which home leaves out; a mood chip's feed shows it all.
    #[serde(default, deserialize_with = "static_shelf", skip_serializing_if = "Option::is_none")]
    pub kind: Option<Kind>,
    pub items: Vec<BrowseItem>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub more_browse_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub more_params: Option<String>,
    /// The small line YouTube sets over some titles ("SIMILAR TO" over an artist's name, "MORE
    /// FROM" over an album's, the account's name over Listen again).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub strapline: Option<String>,
    /// The picture beside such a title: the artist, album or account the shelf grew from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seed: Option<String>,
    /// That picture is round (an artist or an account), not square (an album or a playlist).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub seed_round: bool,
}

/// A mood/genre filter chip above the home feed (`chipCloudChipRenderer`): its label plus the
/// `params` token to re-browse `FEmusic_home` with, which returns a home feed filtered to it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HomeChip {
    pub title: String,
    pub params: String,
}

/// A home feed's page. It reads back from JSON too, so a front-end can keep the last one and draw
/// it at launch while the next is on its way.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HomePage {
    /// Empty when YouTube sends no chip cloud (it does for the unfiltered and filtered feeds alike).
    #[serde(default)]
    pub chips: Vec<HomeChip>,
    pub sections: Vec<Section>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub continuation: Option<String>,
}

/// `&'static str` behind a name: serde's derive borrows a field it sees spelled `&str` (bare or in an
/// `Option`) from the input, which a `'static` one never can, even with `deserialize_with`.
type Kind = &'static str;

/// A card's `kind` read back as the parser's own static name. One this build does not know (saved
/// by a newer one) is kept as it is: leaked, a few bytes once per read of a saved page.
fn static_kind<'de, D: serde::Deserializer<'de>>(d: D) -> Result<&'static str, D::Error> {
    const KINDS: [&str; 4] = ["song", "album", "playlist", "artist"];
    let k = String::deserialize(d)?;
    Ok(KINDS.into_iter().find(|s| *s == k).unwrap_or_else(|| Box::leak(k.into_boxed_str())))
}

/// A home shelf's `kind` read back; one this build does not know is no kind, as the parser would
/// have made it.
fn static_shelf<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<&'static str>, D::Error> {
    Ok(Option::<String>::deserialize(d)?.and_then(|k| super::home_shelves::known(&k)))
}

/// The orders YouTube can put a playlist in. context/08.
///
/// YouTube stores this choice itself, which is why Limusic asks for a sorted page instead of
/// sorting one in the UI: the list then reads the same way here, in YouTube Music, and in every
/// other client on the account.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PlaylistSort {
    /// The playlist's own order — what dragging rows around in YouTube Music produces.
    Default,
    Newest,
    Oldest,
    Title,
    Artist,
    Album,
    /// YouTube's "Top voted". Limusic's own menu does not offer it, but a list can already be in
    /// it, so it still has to round-trip.
    Top,
}

impl PlaylistSort {
    const ALL: [Self; 7] = [
        Self::Default,
        Self::Newest,
        Self::Oldest,
        Self::Title,
        Self::Artist,
        Self::Album,
        Self::Top,
    ];

    /// The `browse` `params` that returns the list in this order. Every list that has a sort menu
    /// honours these, in both directions, and asking for one writes nothing to the account (Liked
    /// Music is the exception: YouTube remembers whatever it was last asked for).
    ///
    /// The values are a protobuf literal — field 139 wrapping `{1: order, 2: kind}`, order 1
    /// ascending / 2 descending, kind 3 date / 4 top-voted / 5 title / 6 artist / 7 album, and an
    /// empty submessage for the stored order. Copied from YouTube's own menu rather than encoded,
    /// because these eleven are all of them.
    pub fn params(self, desc: bool) -> &'static str {
        match (self, desc) {
            (Self::Default, _) => "2ggA", // da 08 00 — empty, i.e. leave the order alone
            // "Newest" is already a descending sort on date, so reversing it *is* "Oldest".
            (Self::Newest, false) | (Self::Oldest, true) => "2ggECAIQAw==",
            (Self::Oldest, false) | (Self::Newest, true) => "2ggECAEQAw==",
            (Self::Top, false) => "2ggECAIQBA==",
            (Self::Top, true) => "2ggECAEQBA==",
            (Self::Title, false) => "2ggECAEQBQ==",
            (Self::Title, true) => "2ggECAIQBQ==",
            (Self::Artist, false) => "2ggECAEQBg==",
            (Self::Artist, true) => "2ggECAIQBg==",
            (Self::Album, false) => "2ggECAEQBw==",
            (Self::Album, true) => "2ggECAIQBw==",
        }
    }

    /// The `browse/edit_playlist` action that stores this order on a playlist you own.
    ///
    /// There is deliberately no descending Title/Artist/Album here: YouTube's
    /// `playlistDynamicSortPreference` accepts 1..3 and nothing else. Values outside that answer
    /// HTTP 500 *and* leave the playlist serving an order its own menu then reports as manual, so
    /// never widen this match to express a reversed sort.
    pub fn edit_action(self) -> Value {
        let (field, n) = match self {
            Self::Default => ("playlistVideoOrder", 0),
            Self::Newest => ("playlistVideoOrder", 1),
            Self::Oldest => ("playlistVideoOrder", 2),
            Self::Top => ("playlistVideoOrder", 6),
            Self::Title => ("playlistDynamicSortPreference", 1),
            Self::Artist => ("playlistDynamicSortPreference", 2),
            Self::Album => ("playlistDynamicSortPreference", 3),
        };
        let action = match field {
            "playlistVideoOrder" => "ACTION_SET_PLAYLIST_VIDEO_ORDER",
            _ => "ACTION_SET_PLAYLIST_DYNAMIC_SORT_PREFERENCE",
        };
        serde_json::json!({ "action": action, field: n })
    }

    fn from_params(params: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.params(false) == params || s.params(true) == params)
    }

    fn from_edit_action(action: &Value) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.edit_action() == *action)
    }
}

/// The sort menu in a playlist header, when YouTube offers one. context/08.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SortMenu {
    /// The order the list is in right now, when it is one we have a name for.
    pub selected: Option<PlaylistSort>,
    /// The options are `playlistEditEndpoint`s, so the choice can be written back and every other
    /// client will follow it. Playlists you own only. Everywhere else the menu is a view-only
    /// `browseEndpoint`: Liked Music remembers the choice anyway, someone else's playlist does not.
    pub editable: bool,
}

/// A playlist or album detail page: header + tracks + a paging token.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaylistPage {
    pub title: Option<String>,
    pub subtitle: Option<String>,
    pub thumbnail: Option<String>,
    /// The playlist's own blurb, as the edit dialog needs it back to leave it alone.
    pub description: Option<String>,
    /// `PUBLIC` / `PRIVATE` / `UNLISTED`. Only owned playlists carry the edit header it comes from.
    pub privacy: Option<String>,
    /// Custom artwork the user picked on this machine, filled in by the app (YouTube has no
    /// playlist-thumbnail API). `thumbnail` stays YouTube's, so dropping the custom one is free.
    pub cover: Option<String>,
    pub items: Vec<SongItem>,
    pub continuation: Option<String>,
    /// True only when the signed-in user owns this playlist (rename/delete allowed). YouTube wraps
    /// the header in `musicEditablePlaylistDetailHeaderRenderer` exactly for owned playlists.
    pub owned: bool,
    /// Collaboration is on: other people can add to this playlist, and each of you may remove only
    /// what you added (which is per row, see `SongItem::set_video_id`). YouTube says so by turning
    /// the header's facepile into the "Collaborate" panel's button.
    pub collaborative: bool,
    /// The signed-in user may add to this collaborative playlist: they were invited, not merely
    /// saved it. YouTube says so with a "You have permission to add songs and videos" banner
    /// (`alertWithActionsRenderer`, icon `PEOPLE`) heading the track list, which a non-member's
    /// page lacks although its facepile still opens the Collaborate panel (#546); failing that, the
    /// up/down votes members get on each track. Can be true on one the user owns as well (its rows
    /// carry the votes too); `owned` is what says it is theirs.
    pub contributor: bool,
    /// Absent on lists YouTube will not reorder at all: albums and its own radio mixes.
    pub sort_menu: Option<SortMenu>,
    /// Token for the "Suggestions" shelf YouTube Music puts under a playlist you own (#395), read
    /// with `InnerTube::playlist_suggestions`. Withheld on anyone else's playlist, where the same
    /// token pages to related playlists instead.
    pub suggestions: Option<String>,
    /// Who made it: the header's facepile (an older header's strapline), with the channel it
    /// links when it links one, and their picture.
    pub owner: Option<ArtistRun>,
    pub owner_thumbnail: Option<String>,
}

/// A page of extra tracks fetched via a continuation token.
#[derive(Debug, Clone, Serialize)]
pub struct PlaylistContinuation {
    pub items: Vec<SongItem>,
    pub continuation: Option<String>,
}

/// One batch of the suggestions shelf, and the token that swaps it for a fresh batch (the shelf's
/// Refresh button in YouTube Music).
#[derive(Debug, Clone, Default, Serialize)]
pub struct PlaylistSuggestions {
    pub items: Vec<SongItem>,
    pub refresh: Option<String>,
}

/// An artist detail page (`browse` on a `UC…` channel id). context/08.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtistPage {
    pub name: Option<String>,
    /// The wide hero/banner image from the page header.
    pub thumbnail: Option<String>,
    /// The round channel avatar. Only `musicVisualHeaderRenderer` (a channel YouTube Music
    /// doesn't treat as an artist) carries one; `musicImmersiveHeaderRenderer` has the banner
    /// alone.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub avatar: Option<String>,
    pub description: Option<String>,
    /// e.g. "32.7M subscribers" (the long form; the short one is a bare "32.7M").
    pub subscribers: Option<String>,
    /// The header's other count line, e.g. "137M monthly audience". Absent on artists YouTube
    /// publishes no listener figure for.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub monthly_listeners: Option<String>,
    /// The channel's total views, e.g. "5,725,360,113 views": the subheading of the page's closing
    /// About shelf (`musicDescriptionShelfRenderer`), localized by the context's hl.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub views: Option<String>,
    /// Subscribe target — the channelId (falls back to the browseId, which is the same `UC…`).
    pub channel_id: String,
    pub subscribed: bool,
    /// This artist's radio (`RDEM…` / `RDAO…`), from the header's "start radio" button. Server-
    /// supplied: unlike a song or a playlist, an artist radio id can't be built client-side.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub radio_playlist_id: Option<String>,
    /// Top songs shelf (usually 5).
    pub top_songs: Vec<SongItem>,
    /// The shelf's "Show all" target: a `VL…` playlist of the artist's songs, pageable like any
    /// other playlist. Absent on artists whose shelf has no show-all link.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub top_songs_id: Option<String>,
    /// Card carousels (Albums / Singles / Videos / …), each with an optional "More" browse target.
    pub sections: Vec<ArtistCarousel>,
}

/// One titled card row on an artist page, plus where its "More" button navigates.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtistCarousel {
    pub title: String,
    pub items: Vec<BrowseItem>,
    pub more_browse_id: Option<String>,
    pub more_params: Option<String>,
}

/// An album detail page (`browse` on an `MPRE…` id). Like a playlist but with album-specific
/// header fields (artist link, type/year, description). context/08.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AlbumPage {
    pub title: Option<String>,
    pub artist: Option<String>,
    /// The album artist's channel browseId (`UC…`) — links to the artist page.
    pub artist_id: Option<String>,
    /// The artist line run by run, so a collaborative album links each artist separately.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub artist_runs: Vec<ArtistRun>,
    pub artist_thumbnail: Option<String>,
    /// e.g. "Album • 2026".
    pub subtitle: Option<String>,
    /// e.g. "18 songs • 1 hour, 8 minutes".
    pub second_subtitle: Option<String>,
    pub description: Option<String>,
    /// The album cover.
    pub thumbnail: Option<String>,
    pub items: Vec<SongItem>,
    pub continuation: Option<String>,
    /// The album itself is flagged explicit (its header wears the badge, not just some tracks).
    pub explicit: bool,
    /// The album's audio playlist id (`OLAK5uy_…`) — the radio seed for autoplay continuation and
    /// the target of the library save (an album in your library is a "like" on this playlist).
    pub playlist_id: Option<String>,
    /// Whether the album is already saved to the signed-in user's library.
    pub in_library: bool,
    /// The card shelves YouTube ships under the track list: other versions of this release, more
    /// from the artist, related albums. Same response as the tracks, so they cost no extra fetch.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sections: Vec<ArtistCarousel>,
    /// Set when the album asked for is gone from YouTube and this page is the release that replaced
    /// it (#797): its browseId, which the UI moves its address to. Never set by the parser.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub moved_to: Option<String>,
}

/// Parse a `FEmusic_home` response into filter chips + titled carousel sections. context/08.
/// A chip's `params` fed back into `browse(FEmusic_home)` yields that mood's feed (same shape,
/// hence the same parser — "Mixed for you" and friends are just more carousel shelves).
pub fn parse_home(root: &Value) -> HomePage {
    let chips: Vec<HomeChip> = find_all(root, "chipCloudChipRenderer")
        .into_iter()
        .filter_map(|c| {
            let title = runs_text(c.get("text"))?;
            let params = c
                .get("navigationEndpoint")?
                .get("browseEndpoint")?
                .get("params")?
                .as_str()?
                .to_owned();
            Some(HomeChip { title, params })
        })
        .collect();
    let mut sections = Vec::new();
    for shelf in find_all(root, "musicCarouselShelfRenderer") {
        let header = find_all(shelf, "musicCarouselShelfBasicHeaderRenderer").into_iter().next();
        let title = header.and_then(|h| runs_text(h.get("title"))).unwrap_or_default();
        let items: Vec<BrowseItem> = shelf
            .get("contents")
            .and_then(Value::as_array)
            .map(|c| c.iter().filter_map(parse_carousel_item).collect())
            .unwrap_or_default();
        if !items.is_empty() {
            let more = header
                .and_then(|h| h.get("moreContentButton"))
                .and_then(|b| find_all(b, "browseEndpoint").into_iter().next());
            let more_browse_id =
                more.and_then(|e| e.get("browseId")).and_then(Value::as_str).map(str::to_owned);
            let more_params =
                more.and_then(|e| e.get("params")).and_then(Value::as_str).map(str::to_owned);
            let kind = super::home_shelves::kind(&title, more_browse_id.as_deref());
            let strapline = header.and_then(|h| runs_text(h.get("strapline")));
            let thumb = header.and_then(|h| h.get("thumbnail"));
            let seed = thumb.and_then(last_thumbnail);
            // Round when YouTube crops it so, or when it is a person: an artist or a channel.
            let seed_round = thumb.is_some_and(|t| {
                find_first_str(t, "thumbnailCrop").as_deref() == Some("MUSIC_THUMBNAIL_CROP_CIRCLE")
                    || find_first_str(t, "pageType").is_some_and(|p| {
                        p == "MUSIC_PAGE_TYPE_ARTIST" || p == "MUSIC_PAGE_TYPE_USER_CHANNEL"
                    })
            });
            sections.push(Section {
                title,
                kind,
                items,
                more_browse_id,
                more_params,
                strapline,
                seed,
                seed_round,
            });
        }
    }
    HomePage { chips, sections, continuation: continuation_token(root) }
}

/// One tile of Moods & Genres (`musicNavigationButtonRenderer`): a label, the `params` that browse
/// `FEmusic_moods_and_genres_category` into that mood's playlists, and YouTube's own colour for it.
#[derive(Debug, Clone, Serialize)]
pub struct Mood {
    pub title: String,
    pub params: String,
    /// `#rrggbb`, from the tile's `leftStripeColor` (ARGB, alpha always opaque).
    pub color: String,
}

/// A titled grid of mood tiles ("Moods & moments", "Genres"), in YouTube's order and language.
#[derive(Debug, Clone, Serialize)]
pub struct MoodSection {
    pub title: String,
    pub items: Vec<Mood>,
}

/// Parse a `FEmusic_moods_and_genres` response: one `gridRenderer` per section. context/08.
pub fn parse_moods(root: &Value) -> Vec<MoodSection> {
    find_all(root, "gridRenderer")
        .into_iter()
        .filter_map(|grid| {
            let title = find_all(grid.get("header")?, "gridHeaderRenderer")
                .into_iter()
                .find_map(|h| runs_text(h.get("title")))?;
            let items: Vec<Mood> = find_all(grid.get("items")?, "musicNavigationButtonRenderer")
                .into_iter()
                .filter_map(|b| {
                    let params = find_all(b.get("clickCommand")?, "browseEndpoint")
                        .into_iter()
                        .find_map(|e| e.get("params")?.as_str())?
                        .to_owned();
                    let argb = b.get("solid")?.get("leftStripeColor")?.as_u64()?;
                    Some(Mood {
                        title: runs_text(b.get("buttonText"))?,
                        params,
                        color: format!("#{:06x}", argb & 0xff_ffff),
                    })
                })
                .collect();
            (!items.is_empty()).then_some(MoodSection { title, items })
        })
        .collect()
}

/// One date bucket of the play history ("Today", "Yesterday", "This week"). context/08.
#[derive(Debug, Clone, Serialize)]
pub struct HistoryGroup {
    pub title: String,
    pub items: Vec<SongItem>,
}

/// Parse a `FEmusic_history` response: one `musicShelfRenderer` per date bucket, each holding that
/// day's track rows in most-recent-first order. context/08.
pub fn parse_history(root: &Value) -> Vec<HistoryGroup> {
    find_all(root, "musicShelfRenderer")
        .into_iter()
        .filter_map(|shelf| {
            let title = runs_text(shelf.get("title"))?;
            let items: Vec<SongItem> =
                find_all_shallow(shelf.get("contents")?, "musicResponsiveListItemRenderer")
                    .into_iter()
                    .filter_map(parse_list_item)
                    .collect();
            (!items.is_empty()).then_some(HistoryGroup { title, items })
        })
        .collect()
}

/// Parse a `FEmusic_liked_*` response into a flat grid of cards. context/08. Playlists and albums
/// come back as a grid of two-row cards; library artists come back as a shelf of list rows
/// instead, so fall back to those when the grid is empty.
pub fn parse_library(root: &Value) -> Vec<BrowseItem> {
    let cards: Vec<BrowseItem> = find_all(root, "musicTwoRowItemRenderer")
        .into_iter()
        .filter_map(parse_two_row_item)
        .collect();
    if !cards.is_empty() {
        return cards;
    }
    find_all(root, "musicResponsiveListItemRenderer")
        .into_iter()
        .filter_map(list_item_to_browse_item)
        .collect()
}

/// Parse a playlist/album (`VL…` / `MPRE…`) browse response. context/08.
pub fn parse_playlist(root: &Value) -> PlaylistPage {
    let header = playlist_header(root);
    let title = header.and_then(|h| runs_text(h.get("title")));
    // `secondSubtitle` usually carries "N songs • Xh Ym"; fall back to `subtitle`.
    let subtitle = header
        .and_then(|h| runs_text(h.get("secondSubtitle")).or_else(|| runs_text(h.get("subtitle"))));
    let thumbnail = header.and_then(last_thumbnail);
    // An uploaded album can still land on this route (a card saved before #910 sent its
    // `FEmusic_library_privately_owned_release_detail…` id here as a playlist). Its rows carry no per-track art (the
    // cover is shown once in the header), and a track played off the page reached the queue, the
    // player bar and the OS widget with nothing to draw. Fill the gap from the cover, exactly as
    // `parse_album` does. Scoped to the header's own thumbnail subtree for the same reason it is
    // there, and with no fallback to the unscoped `thumbnail` above: that walk returns whatever
    // thumbnails array it reaches first, so a header with only a `straplineThumbnail` would hand
    // every row the artist avatar. Issue #160.
    let cover = header.and_then(|h| h.get("thumbnail")).and_then(last_thumbnail);
    let items = playlist_rows(root, title.as_deref())
        .map(|mut it| {
            if it.thumbnail.is_none() {
                it.thumbnail = cover.clone();
            }
            it
        })
        .collect();
    // Present only for playlists the signed-in user owns — the sole reliable ownership signal.
    let owned = !find_all(root, "musicEditablePlaylistDetailHeaderRenderer").is_empty();
    // The facepile is on every playlist header (the owner's avatar); only a collaborative one taps
    // through to the Collaborate panel, and it also carries an avatar per contributor. A
    // collaborative playlist you own keeps its editable header (checked 2026-12-02), so `owned`
    // holds on it; one you were invited to has none.
    let collaborative = find_all(root, "facepile")
        .iter()
        .any(|f| find_all(f, "tag").iter().any(|t| t.as_str() == Some("PAplaylist_collaborate")));
    // The banner heads the track list's column; matched by its icon, since its text is localized.
    // Members also get up/down votes on every track, which a non-member's rows lack: the fallback
    // if the banner changes (an empty playlist has no rows to say it).
    let banner = root
        .pointer(
            "/contents/twoColumnBrowseResultsRenderer/secondaryContents/sectionListRenderer\
             /header/alertWithActionsRenderer/icon/iconType",
        )
        .and_then(|i| i.as_str())
        == Some("PEOPLE");
    let contributor = collaborative && (banner || !find_all(root, "votingViewModel").is_empty());
    let (owner, owner_thumbnail) = header.map(playlist_owner).unwrap_or_default();
    PlaylistPage {
        title,
        subtitle,
        thumbnail,
        description: header_description(root, header),
        privacy: playlist_privacy(root),
        cover: None, // the app fills this in from its own store
        items,
        continuation: shelf_continuation(root),
        owned,
        collaborative,
        contributor,
        sort_menu: sort_menu(root),
        suggestions: owned.then(|| suggestions_token(root)).flatten(),
        owner,
        owner_thumbnail,
    }
}

/// The track shelf's sort menu. Scoped to that shelf for the same reason `shelf_continuation` is:
/// an owned playlist's page carries a suggestions section of its own, and the library grids this
/// parser never sees have a sort menu with an unrelated vocabulary.
fn sort_menu(root: &Value) -> Option<SortMenu> {
    let items = find_all(track_shelf(root)?, "sortFilterSubMenuRenderer")
        .into_iter()
        .next()?
        .get("subMenuItems")?
        .as_array()?;
    Some(SortMenu {
        selected: items
            .iter()
            .find(|i| i.get("selected").and_then(Value::as_bool).unwrap_or(false))
            .and_then(selected_sort),
        editable: items
            .iter()
            .any(|i| i.pointer("/serviceEndpoint/playlistEditEndpoint").is_some()),
    })
}

/// Read a sort out of a menu entry, from whichever endpoint flavour the list uses. Both are keyed
/// on the payload rather than the label, which YouTube localises.
fn selected_sort(item: &Value) -> Option<PlaylistSort> {
    let endpoint = item.get("serviceEndpoint")?;
    if let Some(action) = endpoint.pointer("/playlistEditEndpoint/actions/0") {
        return PlaylistSort::from_edit_action(action);
    }
    // The browse flavour hands its params back percent-encoded ("2ggECAEQBQ%3D%3D").
    let params = endpoint.pointer("/browseEndpoint/params")?.as_str()?;
    PlaylistSort::from_params(&urlencoding::decode(params).ok()?)
}

/// A playlist page's rows: tracks, or podcast episodes on a show page / Saved Episodes (#286).
/// Shallow find: on an owned/editable playlist each track row embeds a nested copy of its own
/// renderer (an add-suggestion edit command), so a deep find_all would return every track twice.
/// An episode row names no show, so it takes `show` (the page title) as its artist.
fn playlist_rows<'a>(
    root: &'a Value,
    show: Option<&'a str>,
) -> impl Iterator<Item = SongItem> + 'a {
    let tracks = find_all_shallow(root, "musicResponsiveListItemRenderer");
    let episodes = find_all_shallow(root, "musicMultiRowListItemRenderer");
    tracks.into_iter().filter_map(parse_list_item).chain(
        episodes.into_iter().filter_map(parse_episode_item).map(move |mut it| {
            if it.artists.is_empty() {
                it.artists = show.unwrap_or_default().to_owned();
            }
            it
        }),
    )
}

/// Parse a browse continuation response (more playlist tracks). context/08.
pub fn parse_playlist_continuation(root: &Value) -> PlaylistContinuation {
    // ponytail: no header here, so episodes past the first page go without a show name.
    let items = playlist_rows(root, None).collect();
    // A continuation response is mostly shelf already; the sweep stays as the fallback for the
    // `…ShelfContinuation` shapes that carry no `…ShelfRenderer` node to scope to.
    PlaylistContinuation {
        items,
        continuation: shelf_continuation(root).or_else(|| continuation_token(root)),
    }
}

/// The suggestions shelf's token: the paging token of the section list the track shelf sits in.
/// Read off that list's own `continuations`, since a sweep of the whole section would reach the
/// track shelf's token first.
fn suggestions_token(root: &Value) -> Option<String> {
    find_all(root, "sectionListRenderer")
        .into_iter()
        .find_map(|s| continuation_token(s.get("continuations")?))
}

/// Parse the suggestions shelf: the first batch (a `sectionListContinuation` holding a
/// `musicShelfRenderer`) or a refresh (a bare `musicShelfContinuation`). Rows and token are read
/// off the shelf alone, so nothing else in the section can leak into either.
pub fn parse_playlist_suggestions(root: &Value) -> PlaylistSuggestions {
    let Some(shelf) = ["musicShelfRenderer", "musicShelfContinuation"]
        .into_iter()
        .find_map(|key| find_all(root, key).into_iter().next())
    else {
        return PlaylistSuggestions::default();
    };
    PlaylistSuggestions {
        items: playlist_rows(shelf, None).collect(),
        refresh: find_all(shelf, "reloadContinuationData")
            .into_iter()
            .find_map(|c| c.get("continuation")?.as_str())
            .map(str::to_owned),
    }
}

/// Categorized results for an unfiltered search: a mix of a "top result" set plus the per-type
/// shelves YouTube returns (songs / albums / artists / playlists). context/08.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchResults {
    pub top: Vec<BrowseItem>,
    pub songs: Vec<BrowseItem>,
    pub albums: Vec<BrowseItem>,
    pub artists: Vec<BrowseItem>,
    pub playlists: Vec<BrowseItem>,
}

/// Parse an unfiltered `search` response. The metadata client (WEB_REMIX) returns a **flat** list
/// (one `musicCardShelfRenderer` "top result" + many `itemSectionRenderer` rows), NOT titled
/// per-type shelves — so we classify each row by its own navigation target. context/08.
pub fn parse_search_all(root: &Value) -> SearchResults {
    let mut r = SearchResults::default();
    let Some(contents) = find_all(root, "sectionListRenderer")
        .into_iter()
        .find_map(|s| s.get("contents").and_then(Value::as_array))
    else {
        return r;
    };
    for node in contents {
        if let Some(card) = node.get("musicCardShelfRenderer") {
            // Top result: the primary match + its related rows.
            if let Some(main) = card_shelf_main(card) {
                r.top.push(main);
            }
            for c in card.get("contents").and_then(Value::as_array).into_iter().flatten() {
                if let Some(li) = c.get("musicResponsiveListItemRenderer") {
                    r.top.extend(list_item_to_browse_item(li));
                }
            }
        } else {
            // A flat result row (usually wrapped in an itemSectionRenderer) → bucket by its kind.
            for li in find_all(node, "musicResponsiveListItemRenderer") {
                bucket_item(li, &mut r);
            }
        }
    }
    r
}

/// The typeahead under a search field: query completions, then a few matching songs, artists and
/// albums. context/08.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchSuggestions {
    pub queries: Vec<QuerySuggestion>,
    pub items: Vec<BrowseItem>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QuerySuggestion {
    pub text: String,
    /// One of the account's own past searches (only a signed-in request gets these).
    pub history: bool,
}

/// Parse a `music/get_search_suggestions` response: `searchSuggestionsSectionRenderer`s holding
/// `searchSuggestionRenderer` / `historySuggestionRenderer` completions and
/// `musicResponsiveListItemRenderer` rows, walked in order so YouTube's ranking survives.
pub fn parse_search_suggestions(root: &Value) -> SearchSuggestions {
    let mut r = SearchSuggestions::default();
    for section in find_all(root, "searchSuggestionsSectionRenderer") {
        for c in section.get("contents").and_then(Value::as_array).into_iter().flatten() {
            if let Some(li) = c.get("musicResponsiveListItemRenderer") {
                r.items.extend(list_item_to_browse_item(li));
                continue;
            }
            let (s, history) = match c.get("historySuggestionRenderer") {
                Some(s) => (s, true),
                None => match c.get("searchSuggestionRenderer") {
                    Some(s) => (s, false),
                    None => continue,
                },
            };
            // The endpoint's query is the completion to run; the runs are the same text split
            // for bolding, kept only as a fallback.
            let text = find_first_str(s, "query").or_else(|| runs_text(s.get("suggestion")));
            if let Some(text) = text {
                r.queries.push(QuerySuggestion { text, history });
            }
        }
    }
    r
}

/// Route a search row into its category bucket by the kind its navigation implies.
fn bucket_item(li: &Value, r: &mut SearchResults) {
    let Some(bi) = list_item_to_browse_item(li) else { return };
    match bi.kind {
        "album" => r.albums.push(bi),
        "artist" => r.artists.push(bi),
        "playlist" => r.playlists.push(bi),
        _ => r.songs.push(bi),
    }
}

/// A page of a filtered (album/artist/playlist) search.
#[derive(Debug, Clone, Default)]
pub struct SearchCards {
    pub items: Vec<BrowseItem>,
    pub continuation: Option<String>,
}

/// Parse a filtered (album/artist/playlist) search, its first page or a later one.
pub fn parse_search_cards(root: &Value) -> SearchCards {
    let items = find_all(root, "musicResponsiveListItemRenderer")
        .into_iter()
        .filter_map(list_item_to_browse_item)
        .collect();
    SearchCards { items, continuation: continuation_token(root) }
}

/// A search-result list row → a card. Album/artist/playlist rows navigate (item-level
/// `browseEndpoint`); a plain song row plays (`videoId`).
fn list_item_to_browse_item(node: &Value) -> Option<BrowseItem> {
    let title = flex_column_text(node, 0)?;
    let subtitle = flex_column_text(node, 1);
    let thumbnail = last_thumbnail(node);
    // Item-level browse target (not a subtitle artist link) classifies album/artist/playlist.
    if let Some(bid) = node
        .get("navigationEndpoint")
        .and_then(|n| n.get("browseEndpoint"))
        .and_then(|b| b.get("browseId"))
        .and_then(Value::as_str)
    {
        let (kind, id) = browse_target(bid);
        return Some(BrowseItem {
            kind,
            id,
            title,
            subtitle,
            thumbnail,
            duration: None,
            album_id: None,
            artist_runs: Vec::new(),
            play_count: None,
            is_video: false,
            is_upload: false,
            explicit: is_explicit(node),
            avatar: None,
        });
    }
    let vid = list_item_video_id(node)?;
    // A song card's subtitle doubles as its artist string once it's played (and scrobbled), so it
    // carries the artist alone, never the "Song • … • 3:02" descriptor YouTube puts on the row.
    let runs = flex_runs(node, 1);
    let subtitle = artists_from_runs(runs);
    Some(BrowseItem {
        kind: "song",
        id: vid,
        title,
        subtitle,
        thumbnail,
        duration: duration_from_runs(runs),
        album_id: album_id(node),
        artist_runs: runs.map(|r| artist_runs(r)).unwrap_or_default(),
        play_count: play_count(node),
        is_video: is_video_row(node),
        is_upload: is_upload_row(node),
        explicit: is_explicit(node),
        avatar: None,
    })
}

/// The primary match of a top-result card shelf.
fn card_shelf_main(card: &Value) -> Option<BrowseItem> {
    let title = runs_text(card.get("title"))?;
    let subtitle = runs_text(card.get("subtitle"));
    let thumbnail = card.get("thumbnail").and_then(last_thumbnail);
    let nav = card
        .get("title")
        .and_then(|t| t.get("runs"))
        .and_then(Value::as_array)
        .and_then(|r| r.first())
        .and_then(|r0| r0.get("navigationEndpoint"))
        .or_else(|| card.get("onTap"))
        .or_else(|| card.get("navigationEndpoint"));
    if let Some(vid) = nav
        .and_then(|n| n.get("watchEndpoint"))
        .and_then(|w| w.get("videoId"))
        .and_then(Value::as_str)
    {
        // Same as a song row: the top-result card's subtitle becomes the artist when it plays.
        let runs = card.get("subtitle").and_then(|s| s.get("runs")).and_then(Value::as_array);
        let subtitle = artists_from_runs(runs);
        return Some(BrowseItem {
            kind: "song",
            id: vid.to_owned(),
            title,
            subtitle,
            thumbnail,
            duration: duration_from_runs(runs),
            // The card's own menu only: the card also holds its related rows, and a search of
            // the whole node would hand back one of their albums.
            album_id: card.get("menu").and_then(album_id),
            artist_runs: runs.map(|r| artist_runs(r)).unwrap_or_default(),
            play_count: None,
            is_video: nav.is_some_and(is_video_endpoint),
            is_upload: nav.is_some_and(is_upload_endpoint),
            explicit: is_explicit(card),
            avatar: None,
        });
    }
    let bid = nav
        .and_then(|n| n.get("browseEndpoint"))
        .and_then(|b| b.get("browseId"))
        .and_then(Value::as_str)?;
    let (kind, id) = browse_target(bid);
    let runs = card.get("subtitle").and_then(|s| s.get("runs")).and_then(Value::as_array);
    Some(BrowseItem {
        kind,
        id,
        title,
        subtitle,
        thumbnail,
        duration: None,
        album_id: None,
        // Whose album it is: the search page shows it on their photograph.
        artist_runs: runs.map(|r| artist_runs(r)).unwrap_or_default(),
        play_count: None,
        is_video: false,
        is_upload: false,
        explicit: is_explicit(card),
        avatar: None,
    })
}

/// Parse an album (`MPRE…`) browse response. context/08.
pub fn parse_album(root: &Value) -> AlbumPage {
    let header = playlist_header(root);
    let title = header.and_then(|h| runs_text(h.get("title")));
    let subtitle = header.and_then(|h| runs_text(h.get("subtitle")));
    let second_subtitle = header.and_then(|h| runs_text(h.get("secondSubtitle")));
    // "Album • 2026": the header's last segment, stamped on every row so the player can show it.
    let year = subtitle
        .as_deref()
        .and_then(|s| s.rsplit('•').next())
        .map(str::trim)
        .filter(|y| is_year(y))
        .map(str::to_owned);

    // The artist link + avatar live in the header's "strapline".
    let strapline = header.and_then(|h| h.get("straplineTextOne"));
    let artist = strapline.and_then(runs_text_opt);
    let strapline_runs = strapline.and_then(|s| s.get("runs")).and_then(Value::as_array);
    let artist_id = strapline_runs.and_then(|r| first_artist_id(r));
    let runs = strapline_runs.map(|r| artist_runs(r)).unwrap_or_default();
    let artist_thumbnail =
        header.and_then(|h| h.get("straplineThumbnail")).and_then(last_thumbnail);

    // Target the header's own thumbnail subtree so we get the cover, not the artist avatar.
    let thumbnail = header.and_then(|h| h.get("thumbnail")).and_then(last_thumbnail);
    let description = header_description(root, header);

    // Album track rows carry no per-track thumbnail (every track shares the cover shown once in
    // the header), so parse_list_item leaves them None. Fill missing ones with the album cover so
    // the player bar + queue show it when a track plays.
    //
    // Same for the artist and the album name: on a single-artist album YouTube ships the artist
    // column empty (`"text": {}`) because the header already says it, so every track would arrive
    // with no artist at all, which is what the player bar shows and what Last.fm refuses to
    // scrobble. A compilation fills the column per row; keep those, they differ per track.
    let items = find_all(root, "musicResponsiveListItemRenderer")
        .into_iter()
        .filter_map(parse_list_item)
        .map(|mut it| {
            if it.thumbnail.is_none() {
                it.thumbnail = thumbnail.clone();
            }
            if it.artists.is_empty() {
                it.artists = artist.clone().unwrap_or_default();
                it.artist_id = it.artist_id.take().or_else(|| artist_id.clone());
                it.artist_runs = runs.clone();
            }
            // Every row here belongs to this album, so the page title is the album.
            // It fixes #451, where a play count written word-first was read as the album.
            it.album = title.clone().or(it.album.take());
            it.year = year.clone().or(it.year.take());
            it
        })
        .collect();

    AlbumPage {
        title,
        artist,
        artist_id,
        artist_runs: runs,
        artist_thumbnail,
        subtitle,
        second_subtitle,
        description,
        thumbnail,
        items,
        continuation: shelf_continuation(root),
        explicit: header.is_some_and(is_explicit),
        // Track rows carry the OLAK id; an album with no playable rows still has it on the
        // header's save-to-library button.
        playlist_id: album_playlist_id(root).or_else(|| library_toggle_playlist_id(header)),
        // Whole-tree, not the section list: an album page splits into two columns and the shelves
        // sit in the one the tracks don't.
        sections: find_all(root, "musicCarouselShelfRenderer")
            .into_iter()
            .filter_map(parse_artist_carousel)
            .collect(),
        in_library: library_toggle(header)
            .is_some_and(|t| t.get("isToggled").and_then(Value::as_bool).unwrap_or(false)),
        moved_to: None,
    }
}

/// The header's save-to-library `toggleButtonRenderer` — the one whose action is a `likeEndpoint`
/// on the album's playlist (the header's other buttons are play/menu). Saving an album to the
/// library IS a like on its `OLAK5uy_` playlist; `isToggled` is the current state. Live-verified
/// 2026-07.
fn library_toggle(header: Option<&Value>) -> Option<&Value> {
    find_all(header?, "toggleButtonRenderer")
        .into_iter()
        .find(|t| !find_all(t, "likeEndpoint").is_empty())
}

fn library_toggle_playlist_id(header: Option<&Value>) -> Option<String> {
    find_first_str(library_toggle(header)?, "playlistId")
}

/// Per-track "this row links the music video, not the album audio" flags, aligned with
/// `parse_album().items` (same rows, same parse filter). A row is a video when its watch
/// endpoint's `musicVideoType` is present and is neither audio kind (a generated album track or
/// one of the user's own uploads) — absent means we can't tell, so we assume audio and leave it
/// alone.
pub fn album_video_flags(root: &Value) -> Vec<bool> {
    find_all(root, "musicResponsiveListItemRenderer")
        .into_iter()
        .filter(|row| parse_list_item(row).is_some())
        .map(|row| find_first_str(row, "musicVideoType").is_some_and(|t| is_video_type(&t)))
        .collect()
}

/// The album's own audio playlist id (`OLAK5uy_…`), read from the track rows' watch endpoints.
/// Scoped to `musicResponsiveListItemRenderer` on purpose: the response also carries OTHER albums'
/// `OLAK5uy_` ids (the "more from artist" carousel play buttons, in `musicTwoRowItemRenderer`s),
/// so a whole-tree "first OLAK id" would be wrong. Live-verified 2026-07: no
/// `musicPlaylistShelfRenderer` exists anymore; every track row carries the id.
fn album_playlist_id(root: &Value) -> Option<String> {
    find_all(root, "musicResponsiveListItemRenderer").into_iter().find_map(|row| {
        find_all(row, "playlistId")
            .into_iter()
            .filter_map(Value::as_str)
            .find(|id| id.starts_with("OLAK5uy_"))
            .map(str::to_owned)
    })
}

/// The visibility of an owned playlist, off the header that wraps the edit form. Absent everywhere
/// else: someone else's playlist never says whether it is public.
fn playlist_privacy(root: &Value) -> Option<String> {
    find_all(root, "musicPlaylistEditHeaderRenderer")
        .into_iter()
        .find_map(|h| h.get("privacy").and_then(Value::as_str))
        .map(str::to_owned)
}

/// The blurb under an album's or playlist's title, wherever this response happens to keep it.
fn header_description(root: &Value, header: Option<&Value>) -> Option<String> {
    if let Some(d) = header.and_then(|h| runs_text(h.get("description"))) {
        return Some(d);
    }
    find_all(root, "musicDescriptionShelfRenderer")
        .into_iter()
        .find_map(|s| runs_text(s.get("description")))
}

/// Parse an artist (`UC…`) browse response. `browse_id` is used as the subscribe channelId
/// fallback (the artist browseId is itself the channelId). context/08.
pub fn parse_artist(root: &Value, browse_id: &str) -> ArtistPage {
    let header = find_all(root, "musicImmersiveHeaderRenderer")
        .into_iter()
        .next()
        .or_else(|| find_all(root, "musicHeaderRenderer").into_iter().next())
        // A channel YouTube Music doesn't treat as an artist answers with this one instead.
        .or_else(|| find_all(root, "musicVisualHeaderRenderer").into_iter().next());

    let name = header.and_then(|h| runs_text(h.get("title")));
    let mut description = header.and_then(|h| runs_text(h.get("description")));
    // Target the header's own thumbnail subtree (avoids the subscribe-button avatar etc).
    let thumbnail = header
        .and_then(|h| h.get("thumbnail"))
        .and_then(last_thumbnail)
        .or_else(|| header.and_then(last_thumbnail));
    let avatar = header.and_then(|h| h.get("foregroundThumbnail")).and_then(last_thumbnail);

    let sub = header.and_then(|h| find_all(h, "subscribeButtonRenderer").into_iter().next());
    let channel_id = sub
        .and_then(|s| s.get("channelId"))
        .and_then(Value::as_str)
        .map(str::to_owned)
        .unwrap_or_else(|| browse_id.to_owned());
    let subscribed =
        sub.and_then(|s| s.get("subscribed")).and_then(Value::as_bool).unwrap_or(false);
    // Long form first: `subscriberCountText` is a bare "2.96M", `longSubscriberCountText` the
    // labelled "2.96M subscribers" (localized by the context's hl, so don't relabel it here).
    let subscribers = sub.and_then(|s| {
        text_or_runs(s.get("longSubscriberCountText"))
            .or_else(|| text_or_runs(s.get("subscriberCountText")))
    });
    let monthly_listeners = header.and_then(|h| text_or_runs(h.get("monthlyListenerCount")));

    // Walk the section list: the first list shelf = top songs; every carousel = a card row.
    let mut top_songs = Vec::new();
    let mut top_songs_id = None;
    let mut sections = Vec::new();
    let mut views = None;
    if let Some(contents) = find_all(root, "sectionListRenderer")
        .into_iter()
        .find_map(|s| s.get("contents").and_then(Value::as_array))
    {
        for node in contents {
            if let Some(shelf) = node.get("musicShelfRenderer") {
                if top_songs.is_empty() {
                    top_songs = find_all(shelf, "musicResponsiveListItemRenderer")
                        .into_iter()
                        .filter_map(parse_list_item)
                        .collect();
                    // "Show all" (and the shelf title, same endpoint) points at a `VL…` playlist
                    // holding every top song. Prefix-checked: other shelves link a channel instead.
                    top_songs_id =
                        find_all(shelf.get("bottomEndpoint").unwrap_or(shelf), "browseId")
                            .into_iter()
                            .filter_map(Value::as_str)
                            .find(|id| id.starts_with("VL"))
                            .map(str::to_owned);
                }
            } else if let Some(carousel) = node.get("musicCarouselShelfRenderer") {
                if let Some(sec) = parse_artist_carousel(carousel) {
                    sections.push(sec);
                }
            } else if let Some(about) = node.get("musicDescriptionShelfRenderer") {
                views = text_or_runs(about.get("subheader"));
                description = description.or_else(|| runs_text(about.get("description")));
            }
        }
    }

    let radio_playlist_id = header.and_then(radio_playlist_id);

    ArtistPage {
        name,
        thumbnail,
        avatar,
        description,
        subscribers,
        monthly_listeners,
        views,
        channel_id,
        subscribed,
        radio_playlist_id,
        top_songs,
        top_songs_id,
        sections,
    }
}

/// The radio playlist behind a header or menu: the first watch endpoint pointing at an `RD…`
/// playlist. Metrolist reads two different spots for this (the immersive header's
/// `startRadioButton`, or a menu item whose icon is `MIX`); both are just a `watchEndpoint`
/// carrying a playlist id no other endpoint uses, so one prefix check covers them.
pub(crate) fn radio_playlist_id(node: &Value) -> Option<String> {
    find_all(node, "playlistId")
        .into_iter()
        .filter_map(Value::as_str)
        .find(|id| id.starts_with("RD"))
        .map(str::to_owned)
}

/// The "Appears on" shelf (#456): other artists' releases `artist_id` is featured on. YouTube Music
/// has no such shelf, but the artist's top-songs playlist (`top_songs_id`) credits every track they
/// are on, so a row led by somebody else is a feature on that artist's release. One card per
/// release, in the playlist's order (most played first), subtitled with the lead artist.
pub fn appears_on(songs: &[SongItem], artist_id: &str) -> Vec<BrowseItem> {
    let mut seen = std::collections::HashSet::new();
    songs
        .iter()
        .filter(|s| s.artist_id.as_deref().is_some_and(|a| a != artist_id))
        .filter_map(|s| {
            let id = s.album_id.clone()?;
            let lead = s.artist_runs.first();
            Some(BrowseItem {
                kind: "album",
                title: s.album.clone()?,
                subtitle: Some(lead.map_or_else(|| s.artists.clone(), |r| r.text.clone())),
                thumbnail: s.thumbnail.clone(),
                duration: None,
                album_id: None,
                // The lead only: it stands for the release's artist, which is what the
                // blocked-artist filter should match, not every guest on this one track.
                artist_runs: lead.cloned().into_iter().collect(),
                play_count: None,
                is_video: false,
                is_upload: false,
                explicit: false,
                id,
                avatar: None,
            })
        })
        .filter(|c| seen.insert(c.id.clone()))
        .collect()
}

fn parse_artist_carousel(node: &Value) -> Option<ArtistCarousel> {
    let header = find_all(node, "musicCarouselShelfBasicHeaderRenderer").into_iter().next();
    let title = header.and_then(|h| runs_text(h.get("title"))).unwrap_or_default();
    let items: Vec<BrowseItem> = node
        .get("contents")
        .and_then(Value::as_array)
        .map(|c| c.iter().filter_map(parse_carousel_item).collect())
        .unwrap_or_default();
    if items.is_empty() {
        return None;
    }
    let more = header
        .and_then(|h| h.get("moreContentButton"))
        .and_then(|b| find_all(b, "browseEndpoint").into_iter().next());
    let more_browse_id =
        more.and_then(|e| e.get("browseId")).and_then(Value::as_str).map(str::to_owned);
    let more_params = more.and_then(|e| e.get("params")).and_then(Value::as_str).map(str::to_owned);
    Some(ArtistCarousel { title, items, more_browse_id, more_params })
}

/// Read a text field that may be `{ simpleText }` or `{ runs: [...] }`.
fn text_or_runs(v: Option<&Value>) -> Option<String> {
    let v = v?;
    v.get("simpleText").and_then(Value::as_str).map(str::to_owned).or_else(|| runs_text_opt(v))
}

/// True if a browse response is YouTube's logged-out "Sign in" empty state — which is what the
/// server returns when the cookie has gone stale (its `__Secure-*SIDTS` cookies rotate ~hourly).
/// The endpoints turn this into a clear "session expired" error instead of a silently-empty page.
pub(crate) fn is_signed_out(root: &Value) -> bool {
    !find_all(root, "signInEndpoint").is_empty()
}

// --- node parsers -------------------------------------------------------------------------

/// A carousel content node is a two-row card, a track row, or a podcast episode (the home
/// Podcasts feed, #286).
fn parse_carousel_item(node: &Value) -> Option<BrowseItem> {
    if let Some(tr) = node.get("musicTwoRowItemRenderer") {
        return parse_two_row_item(tr);
    }
    let song = node
        .get("musicResponsiveListItemRenderer")
        .and_then(parse_list_item)
        .or_else(|| node.get("musicMultiRowListItemRenderer").and_then(parse_episode_item))?;
    Some(BrowseItem {
        kind: "song",
        id: song.video_id,
        title: song.title,
        subtitle: Some(song.artists).filter(|s| !s.is_empty()),
        thumbnail: song.thumbnail,
        duration: song.duration,
        album_id: song.album_id,
        artist_runs: song.artist_runs,
        play_count: song.play_count,
        is_video: song.is_video,
        is_upload: song.is_upload,
        explicit: song.explicit,
        avatar: None,
    })
}

/// A `musicTwoRowItemRenderer` → one card. Kind inferred from its navigation endpoint.
fn parse_two_row_item(node: &Value) -> Option<BrowseItem> {
    let title = runs_text(node.get("title"))?;
    let subtitle = runs_text(node.get("subtitle"));
    // The cover, not the first picture found: a community card also carries its owner's on its
    // corner, and the map need not keep the cover first.
    let thumbnail =
        node.get("thumbnailRenderer").and_then(last_thumbnail).or_else(|| last_thumbnail(node));
    let nav = node.get("navigationEndpoint");

    // Song → watchEndpoint.videoId.
    if let Some(vid) = nav
        .and_then(|n| n.get("watchEndpoint"))
        .and_then(|w| w.get("videoId"))
        .and_then(Value::as_str)
    {
        // Same rule as a search row: a song card's subtitle becomes its artist once it plays (and
        // scrobbles), so keep the artist field alone, never the whole "Aqua • 1.7B views" or
        // "Miley Cyrus • Plastic Hearts • 2020" descriptor the card displays. Cards that navigate
        // keep the full subtitle below: there it is only ever text on screen.
        let runs = node.get("subtitle").and_then(|s| s.get("runs")).and_then(Value::as_array);
        let subtitle = artists_from_runs(runs);
        return Some(BrowseItem {
            kind: "song",
            id: vid.to_owned(),
            title,
            subtitle,
            thumbnail,
            duration: duration_from_runs(runs),
            album_id: album_id(node),
            artist_runs: runs.map(|r| artist_runs(r)).unwrap_or_default(),
            play_count: None,
            is_video: is_video_row(node),
            is_upload: is_upload_row(node),
            explicit: is_explicit(node),
            avatar: None,
        });
    }
    // Playlist via watchPlaylistEndpoint (some carousels expose the raw playlistId).
    if let Some(pid) = nav
        .and_then(|n| n.get("watchPlaylistEndpoint"))
        .and_then(|w| w.get("playlistId"))
        .and_then(Value::as_str)
    {
        return Some(BrowseItem {
            kind: "playlist",
            id: format!("VL{pid}"),
            title,
            subtitle,
            thumbnail,
            duration: None,
            album_id: None,
            artist_runs: Vec::new(),
            play_count: None,
            is_video: false,
            is_upload: false,
            explicit: is_explicit(node),
            avatar: None,
        });
    }
    // Otherwise a browseEndpoint → playlist/album/artist by browseId prefix.
    let browse_id = nav
        .and_then(|n| n.get("browseEndpoint"))
        .and_then(|b| b.get("browseId"))
        .and_then(Value::as_str)?;
    let (kind, id) = browse_target(browse_id);
    // The subtitle's artist field, links only: `artist_runs` cuts at the "•" separators and drops
    // the type label, so "Album • Foo • 2024" yields the linked "Foo" and a card that links nobody
    // yields nothing. It is the only structured identity an album card carries, and without it a
    // blocked artist's albums keep turning up in generated carousels (plan 046).
    let runs = node.get("subtitle").and_then(|s| s.get("runs")).and_then(Value::as_array);
    Some(BrowseItem {
        kind,
        id,
        title,
        subtitle,
        thumbnail,
        duration: None,
        album_id: None,
        artist_runs: runs.map(|r| artist_runs(r)).unwrap_or_default(),
        play_count: None,
        is_video: false,
        is_upload: false,
        explicit: is_explicit(node),
        avatar: node.get("thumbnailCornerOverlay").and_then(last_thumbnail),
    })
}

/// Classify a browseId: albums are `MPRE…`, artist/user channels are `UC…`, everything else
/// (`VL…`, `PL…`, `RD…`) is treated as a playlist. context/08.
fn browse_kind_from_id(id: &str) -> &'static str {
    // An album the user uploaded has a browseId of its own, not an `MPRE…` (#910).
    if id.starts_with("MPRE")
        || id.starts_with("VLMPRE")
        || id.starts_with("FEmusic_library_privately_owned_release_detail")
    {
        "album"
    } else if id.starts_with("UC") {
        "artist"
    } else {
        "playlist"
    }
}

/// A browseId as the UI should store it: kind plus the id to navigate with. Library-artist rows
/// link `MPLA` + the channelId (the "artist, filtered to your library" page); strip the prefix so
/// they open the normal artist page like every other artist card. context/08.
fn browse_target(id: &str) -> (&'static str, String) {
    let id = id.strip_prefix("MPLA").unwrap_or(id);
    (browse_kind_from_id(id), id.to_owned())
}

/// A podcast opened by its playlist id (`VLPL…`, e.g. from a pasted `playlist?list=` link) lists
/// its episodes with no header at all: no title, no artwork. The show page (`MPSP` + the same id)
/// carries both, so this names it for a second fetch (#294).
pub(crate) fn podcast_show_id(browse_id: &str, root: &Value) -> Option<String> {
    let id = browse_id.strip_prefix("VL")?;
    let episodes = find_all(root, "musicVideoType")
        .iter()
        .any(|t| t.as_str() == Some("MUSIC_VIDEO_TYPE_PODCAST_EPISODE"));
    (episodes && playlist_header(root).is_none()).then(|| format!("MPSP{id}"))
}

/// A playlist header's maker and their picture: the facepile's name and the channel it opens, or
/// an older header's strapline. A collaborative facepile opens the Collaborate panel instead, so
/// its name links nowhere.
fn playlist_owner(header: &Value) -> (Option<ArtistRun>, Option<String>) {
    const CHANNEL: &str =
        "/rendererContext/commandContext/onTap/innertubeCommand/browseEndpoint/browseId";
    let text = |v: Option<&Value>| v.and_then(Value::as_str).map(str::to_owned);
    let face = header.pointer("/facepile/avatarStackViewModel");
    let named = text(face.and_then(|f| f.pointer("/text/content")));
    let owner = match named.filter(|n| !n.trim().is_empty()) {
        Some(name) => {
            Some(ArtistRun { text: name, id: text(face.and_then(|f| f.pointer(CHANNEL))) })
        }
        None => header.pointer("/straplineTextOne/runs/0").and_then(|r| {
            Some(ArtistRun {
                text: text(r.get("text"))?,
                id: text(r.pointer("/navigationEndpoint/browseEndpoint/browseId")),
            })
        }),
    };
    let picture = face
        .and_then(|f| f.pointer("/avatars/0/avatarViewModel/image/sources"))
        .and_then(Value::as_array)
        .and_then(|s| text(s.last().and_then(|s| s.get("url"))))
        .or_else(|| header.get("straplineThumbnail").and_then(last_thumbnail));
    (owner, picture)
}

/// The playlist/album header node: recursion finds the detail renderer even when it's wrapped in
/// an editable-playlist header.
fn playlist_header(root: &Value) -> Option<&Value> {
    ["musicResponsiveHeaderRenderer", "musicDetailHeaderRenderer"]
        .into_iter()
        .find_map(|key| find_all(root, key).into_iter().next())
}

/// The shelf holding the playlist's/album's own tracks — the first one in the response, since the
/// suggestions section always comes after it.
fn track_shelf(root: &Value) -> Option<&Value> {
    find_all(root, "musicPlaylistShelfRenderer")
        .into_iter()
        .next()
        .or_else(|| find_all(root, "musicShelfRenderer").into_iter().next())
}

/// The track shelf's own paging token. Scoped on purpose: an owned playlist's page also carries a
/// "suggestions" section with a continuation of its own, and paging *that* appends recommended
/// songs the playlist doesn't contain (a 6-track playlist grew to 13). Falls back to nothing rather
/// than to a whole-tree sweep — a token from the wrong shelf is worse than no paging.
fn shelf_continuation(root: &Value) -> Option<String> {
    continuation_token(track_shelf(root)?)
}

/// Paging token, modern (`continuationCommand.token`) or legacy (`nextContinuationData`). context/08.
pub(crate) fn continuation_token(root: &Value) -> Option<String> {
    if let Some(t) = find_all(root, "continuationCommand")
        .into_iter()
        .find_map(|c| c.get("token").and_then(Value::as_str))
    {
        return Some(t.to_owned());
    }
    find_all(root, "nextContinuationData")
        .into_iter()
        .find_map(|c| c.get("continuation").and_then(Value::as_str))
        .map(str::to_owned)
}

/// A broadcast on air, from YouTube's own search with its Live filter (the WEB client's
/// `videoRenderer`; YouTube Music's search marks nothing as live). Home's Live section is built
/// from these (#424).
#[derive(Debug, Clone)]
pub struct LiveVideo {
    /// A song card: playing it resolves the broadcast like any other video. `subtitle` is the
    /// channel alone, because a played card's subtitle becomes the track's artist line.
    pub item: BrowseItem,
    /// "1,822 watching", as a number for ranking. 0 when the count won't parse (a locale with
    /// other digits), which only costs the row its place in the order.
    pub watching: u64,
    /// The channel carries YouTube's official-artist badge, the one signal that separates a
    /// label or artist stream from the re-upload channels that fill the rest of the results.
    pub official: bool,
}

/// The on-air rows of a Live-filtered WEB search. A row without the LIVE_NOW badge (an upcoming
/// premiere, a recording slipped in) is left out.
pub fn parse_live_search(root: &Value) -> Vec<LiveVideo> {
    let badge = |v: &Value, key: &str, style: &str| {
        v.get(key).and_then(Value::as_array).is_some_and(|b| {
            b.iter().any(|b| {
                b.pointer("/metadataBadgeRenderer/style").and_then(Value::as_str) == Some(style)
            })
        })
    };
    find_all(root, "videoRenderer")
        .into_iter()
        .filter(|v| badge(v, "badges", "BADGE_STYLE_TYPE_LIVE_NOW"))
        .filter_map(|v| {
            let id = v.get("videoId")?.as_str()?.to_owned();
            let title = runs_text(v.get("title"))?;
            let owner = v.pointer("/ownerText/runs/0");
            let channel = owner.and_then(|o| o.get("text")).and_then(Value::as_str);
            let channel_id = owner
                .and_then(|o| o.pointer("/navigationEndpoint/browseEndpoint/browseId"))
                .and_then(Value::as_str);
            let count = v.get("viewCountText").and_then(|t| {
                t.get("simpleText")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
                    .or_else(|| runs_text(Some(t)))
            });
            let watching = count
                .map(|c| c.chars().filter(char::is_ascii_digit).collect::<String>())
                .and_then(|d| d.parse().ok())
                .unwrap_or(0);
            let official = badge(v, "ownerBadges", "BADGE_STYLE_TYPE_VERIFIED_ARTIST");
            let item = BrowseItem {
                kind: "song",
                id,
                title,
                subtitle: channel.map(str::to_owned),
                thumbnail: v.get("thumbnail").and_then(last_thumbnail),
                duration: None,
                album_id: None,
                artist_runs: channel
                    .map(|c| ArtistRun { text: c.to_owned(), id: channel_id.map(str::to_owned) })
                    .into_iter()
                    .collect(),
                play_count: None,
                is_video: false,
                is_upload: false,
                explicit: false,
                avatar: None,
            };
            Some(LiveVideo { item, watching, official })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn uploaded_album_is_an_album() {
        let id = "FEmusic_library_privately_owned_release_detailb_abc";
        assert_eq!(browse_target(id), ("album", id.to_owned()));
        assert_eq!(browse_kind_from_id("VLPLabc"), "playlist");
    }

    // underscores' top songs, trimmed to six rows: two of their own, then features on Oklou's
    // "choke enough", Danny Brown's "Stardust" (twice) and Yaeji's "booboo2". Captured 2026-10-12.
    #[test]
    fn appears_on_keeps_releases_someone_else_leads_once_each() {
        let root: Value = serde_json::from_str(include_str!(
            "../../tests/fixtures/artist_top_songs_features.json"
        ))
        .unwrap();
        let cards = appears_on(&parse_playlist(&root).items, "UCUdMQSZu3e12dk_DREEz80w");
        let got: Vec<_> =
            cards.iter().map(|c| (c.title.as_str(), c.subtitle.as_deref().unwrap())).collect();
        assert_eq!(
            got,
            [("choke enough", "Oklou"), ("Stardust", "Danny Brown"), ("booboo2", "Yaeji")]
        );
        assert!(cards.iter().all(|c| c.kind == "album" && c.id.starts_with("MPRE")));
    }

    // The same capture's rows carry YouTube's plays column, which song rows show.
    #[test]
    fn real_top_song_rows_keep_their_plays() {
        let root: Value = serde_json::from_str(include_str!(
            "../../tests/fixtures/artist_top_songs_features.json"
        ))
        .unwrap();
        let items = parse_playlist(&root).items;
        let plays: Vec<_> = items.iter().take(3).map(|s| s.play_count.as_deref()).collect();
        assert_eq!(plays, [Some("2.8M"), Some("1.6M"), Some("1.3M")]);
    }

    // An artist radio id can't be built client-side (no `RD…` prefix trick) — it only exists in
    // the header's start-radio button, next to a pile of other playlist ids that aren't radios.
    #[test]
    fn parses_the_artist_radio_off_the_header() {
        let root = json!({
            "header": { "musicImmersiveHeaderRenderer": {
                "title": { "runs": [{ "text": "An Artist" }] },
                "playButton": { "buttonRenderer": {
                    "navigationEndpoint": { "watchEndpoint": { "playlistId": "OLAK5uy_notaradio" } }
                } },
                "startRadioButton": { "buttonRenderer": {
                    "navigationEndpoint": { "watchEndpoint": { "playlistId": "RDEMabc123" } }
                } }
            } }
        });
        assert_eq!(parse_artist(&root, "UCx").radio_playlist_id.as_deref(), Some("RDEMabc123"));
        // No radio button (some channels have none) → the caller falls back to a top-song radio.
        let bare = json!({ "header": { "musicImmersiveHeaderRenderer": {
            "title": { "runs": [{ "text": "An Artist" }] }
        } } });
        assert_eq!(parse_artist(&bare, "UCx").radio_playlist_id, None);
    }

    // A channel YouTube Music doesn't treat as an artist comes back with a visual header, not an
    // immersive one. Its banner and its round avatar are two different images.
    #[test]
    fn parses_a_channel_with_a_visual_header() {
        let root = json!({ "header": { "musicVisualHeaderRenderer": {
            "title": { "runs": [{ "text": "A Channel" }] },
            "subscriptionButton": { "subscribeButtonRenderer": {
                "subscribed": false,
                "channelId": "UCchannel",
                "subscriberCountText": { "runs": [{ "text": "1.2K" }] },
                "longSubscriberCountText": { "runs": [{ "text": "1.2K subscribers" }] }
            } },
            "thumbnail": { "musicThumbnailRenderer": { "thumbnail": { "thumbnails": [
                { "url": "https://banner/540" }, { "url": "https://banner/1440" }
            ] } } },
            "foregroundThumbnail": { "musicThumbnailRenderer": { "thumbnail": { "thumbnails": [
                { "url": "https://avatar/60" }, { "url": "https://avatar/544" }
            ] } } }
        } } });
        let a = parse_artist(&root, "UCx");
        assert_eq!(a.name.as_deref(), Some("A Channel"));
        assert_eq!(a.thumbnail.as_deref(), Some("https://banner/1440"));
        assert_eq!(a.avatar.as_deref(), Some("https://avatar/544"));
        assert_eq!(a.subscribers.as_deref(), Some("1.2K subscribers"));
        assert_eq!(a.channel_id, "UCchannel");
        assert!(!a.subscribed);
    }

    // History comes back as one `musicShelfRenderer` per day, not one shelf of rows: the day title
    // is the grouping, and a shelf with nothing playable in it must not become a bare heading.
    #[test]
    fn parses_history_day_buckets() {
        let row = |id: &str, title: &str| {
            json!({ "musicResponsiveListItemRenderer": {
                "playlistItemData": { "videoId": id },
                "flexColumns": [
                    { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{
                        "text": title
                    }] } } },
                    { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [
                        { "text": "An Artist" }, { "text": " \u{2022} " }, { "text": "3:12" }
                    ] } } }
                ]
            } })
        };
        let root = json!({ "contents": { "sectionListRenderer": { "contents": [
            { "musicShelfRenderer": {
                "title": { "runs": [{ "text": "Today" }] },
                "contents": [row("aaaaaaaaaaa", "First"), row("bbbbbbbbbbb", "Second")]
            } },
            { "musicShelfRenderer": {
                "title": { "runs": [{ "text": "Yesterday" }] },
                "contents": [row("ccccccccccc", "Third")]
            } },
            // Nothing playable in it (no videoId anywhere) — dropped rather than shown empty.
            { "musicShelfRenderer": {
                "title": { "runs": [{ "text": "Last week" }] },
                "contents": [json!({ "musicResponsiveListItemRenderer": {} })]
            } }
        ] } } });
        let groups = parse_history(&root);
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].title, "Today");
        assert_eq!(groups[0].items.len(), 2);
        assert_eq!(groups[0].items[0].video_id, "aaaaaaaaaaa");
        assert_eq!(groups[0].items[1].title, "Second");
        assert_eq!(groups[1].title, "Yesterday");
        assert_eq!(groups[1].items.len(), 1);
    }

    #[test]
    fn parses_home_carousel() {
        let root = json!({
            "header": { "chipCloudRenderer": { "chips": [
                { "chipCloudChipRenderer": {
                    "text": { "runs": [{ "text": "Workout" }] },
                    "navigationEndpoint": { "browseEndpoint": { "browseId": "FEmusic_home", "params": "ggNC0" } }
                } },
                // No browseEndpoint (e.g. the "clear filter" chip) → skipped.
                { "chipCloudChipRenderer": { "text": { "runs": [{ "text": "Nowhere" }] } } }
            ] } },
            "contents": { "sectionListRenderer": {
                "continuations": [{ "nextContinuationData": { "continuation": "HOME_MORE" } }],
                "contents": [
                { "musicCarouselShelfRenderer": {
                    "header": { "musicCarouselShelfBasicHeaderRenderer": {
                        "title": { "runs": [{ "text": "Mixed for you" }] },
                        "moreContentButton": { "buttonRenderer": { "navigationEndpoint": {
                            "browseEndpoint": { "browseId": "FEmusic_moods_and_genres_category", "params": "MOREPARAMS" }
                        } } }
                    } },
                    "contents": [
                        { "musicTwoRowItemRenderer": {
                            "title": { "runs": [{ "text": "My Mix", "navigationEndpoint": {} }] },
                            "subtitle": { "runs": [{ "text": "Playlist" }] },
                            "navigationEndpoint": { "browseEndpoint": { "browseId": "VLPL123" } },
                            "thumbnailRenderer": { "musicThumbnailRenderer": { "thumbnail": { "thumbnails": [
                                { "url": "a.jpg" }, { "url": "b.jpg" }
                            ] } } }
                        } },
                        { "musicTwoRowItemRenderer": {
                            "title": { "runs": [{ "text": "Some Album" }] },
                            "subtitle": { "runs": [
                                { "text": "Album" }, { "text": " • " },
                                { "text": "Artist", "navigationEndpoint": { "browseEndpoint": { "browseId": "UCartist" } } },
                                { "text": " • " }, { "text": "2024" }
                            ] },
                            "navigationEndpoint": { "browseEndpoint": { "browseId": "MPREb_abc" } }
                        } }
                    ]
                } },
                { "musicCarouselShelfRenderer": {
                    "header": { "musicCarouselShelfBasicHeaderRenderer": {
                        "title": { "runs": [{ "text": "Recommended albums" }] }
                    } },
                    "contents": [
                        { "musicTwoRowItemRenderer": {
                            "title": { "runs": [{ "text": "Another Album" }] },
                            "navigationEndpoint": { "browseEndpoint": { "browseId": "MPREc_xyz" } }
                        } }
                    ]
                } },
                // A list-style shelf ("Forgotten favourites", "Quick picks"): song rows, not cards.
                { "musicCarouselShelfRenderer": {
                    "header": { "musicCarouselShelfBasicHeaderRenderer": {
                        "title": { "runs": [{ "text": "Forgotten favourites" }] }
                    } },
                    "contents": [
                        { "musicResponsiveListItemRenderer": {
                            "playlistItemData": { "videoId": "vid123" },
                            "flexColumns": [
                                { "musicResponsiveListItemFlexColumnRenderer": {
                                    "text": { "runs": [{ "text": "Old Song" }] } } },
                                { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [
                                    { "text": "The Artist" }, { "text": " • " },
                                    { "text": "The Album", "navigationEndpoint": {
                                        "browseEndpoint": { "browseId": "MPREb_old" } } },
                                    { "text": " • " }, { "text": "3:47" }
                                ] } } }
                            ]
                        } }
                    ]
                } }
            ] } }
        });
        let home = parse_home(&root);
        assert_eq!(home.chips.len(), 1);
        assert_eq!(home.chips[0].title, "Workout");
        assert_eq!(home.chips[0].params, "ggNC0");
        assert_eq!(home.sections.len(), 3);
        let s = &home.sections[0];
        assert_eq!(s.title, "Mixed for you");
        assert_eq!(s.kind, Some("mixed_for_you"));
        assert_eq!(home.sections[1].kind, None, "not one of home's sections");
        assert_eq!(s.items.len(), 2);
        assert_eq!(s.items[0].kind, "playlist");
        assert_eq!(s.items[0].id, "VLPL123");
        assert_eq!(s.items[0].title, "My Mix");
        assert_eq!(s.items[0].thumbnail.as_deref(), Some("b.jpg"));
        assert_eq!(s.items[1].kind, "album");
        assert_eq!(s.items[1].id, "MPREb_abc");
        // An album card's only structured artist identity: the linked run, with the type label and
        // the year dropped. What the blocked-artist filter matches (plan 046).
        assert_eq!(
            s.items[1]
                .artist_runs
                .iter()
                .map(|x| (x.text.as_str(), x.id.as_deref()))
                .collect::<Vec<_>>(),
            [("Artist", Some("UCartist"))]
        );
        // The card an unlinked subtitle describes still carries none.
        assert!(home.sections[1].items[0].artist_runs.is_empty());
        assert_eq!(s.more_browse_id.as_deref(), Some("FEmusic_moods_and_genres_category"));
        assert_eq!(s.more_params.as_deref(), Some("MOREPARAMS"));
        let s2 = &home.sections[1];
        assert_eq!(s2.title, "Recommended albums");
        assert_eq!(s2.more_browse_id, None);
        assert_eq!(s2.more_params, None);
        // A song row keeps artist and duration apart: the row shows both, the queue gets the artist.
        let song = &home.sections[2].items[0];
        assert_eq!(song.kind, "song");
        assert_eq!(song.id, "vid123");
        assert_eq!(song.subtitle.as_deref(), Some("The Artist"));
        assert_eq!(song.duration.as_deref(), Some("3:47"));
        // Dropping it here left Quick picks without "Go to album" (issue #253).
        assert_eq!(song.album_id.as_deref(), Some("MPREb_old"));
        assert_eq!(home.continuation.as_deref(), Some("HOME_MORE"));

        // Saved and read back (a front-end's cache of the last feed), it is the same feed: kinds
        // come back as the parser's names, and one this build does not know is no shelf kind.
        let json = serde_json::to_value(&home).unwrap();
        let back: HomePage = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(serde_json::to_value(&back).unwrap(), json);
        assert_eq!(back.sections[0].kind, Some("mixed_for_you"));
        assert_eq!(back.sections[2].items[0].kind, "song");
        let mut odd = json;
        odd["sections"][0]["kind"] = "some_new_shelf".into();
        let back: HomePage = serde_json::from_value(odd).unwrap();
        assert_eq!(back.sections[0].kind, None);
    }

    /// A shelf YouTube grew from one artist or album says so over its title, with that seed's
    /// picture beside it ("SIMILAR TO" over an artist's name); the round crop marks a person.
    #[test]
    fn a_seeded_shelf_keeps_its_strapline_and_picture() {
        let card = json!({ "musicTwoRowItemRenderer": {
            "title": { "runs": [{ "text": "An album" }] },
            "navigationEndpoint": { "browseEndpoint": { "browseId": "MPREb_x" } }
        } });
        let shelf = |header: Value| {
            json!({ "musicCarouselShelfRenderer": {
            "header": { "musicCarouselShelfBasicHeaderRenderer": header },
            "contents": [card.clone()]
        } })
        };
        let root = json!({ "contents": [
            shelf(json!({
                "strapline": { "runs": [{ "text": "SIMILAR TO" }] },
                "title": { "runs": [{ "text": "Some Artist" }] },
                "thumbnail": { "musicThumbnailRenderer": {
                    "thumbnail": { "thumbnails": [{ "url": "small.jpg" }, { "url": "big.jpg" }] },
                    "thumbnailCrop": "MUSIC_THUMBNAIL_CROP_CIRCLE"
                } }
            })),
            shelf(json!({
                "strapline": { "runs": [{ "text": "MORE FROM" }] },
                "title": { "runs": [{ "text": "An album" }] },
                "thumbnail": { "musicThumbnailRenderer": {
                    "thumbnail": { "thumbnails": [{ "url": "cover.jpg" }] }
                } }
            })),
            shelf(json!({ "title": { "runs": [{ "text": "Plain" }] } }))
        ] });
        let home = parse_home(&root);
        let got: Vec<_> = home
            .sections
            .iter()
            .map(|s| (s.strapline.as_deref(), s.seed.as_deref(), s.seed_round))
            .collect();
        assert_eq!(
            got,
            [
                (Some("SIMILAR TO"), Some("big.jpg"), true),
                (Some("MORE FROM"), Some("cover.jpg"), false),
                (None, None, false)
            ]
        );
    }

    /// A song *card* (`musicTwoRowItemRenderer`, used by home shelves and the artist page's
    /// "Videos"/"Live performances" carousels) puts its whole display subtitle where the artist
    /// goes. Playing it scrobbled "Aqua • 1.7B views" as the artist. Cards that navigate keep the
    /// full subtitle: there it is only ever text under a cover.
    #[test]
    fn song_card_subtitle_is_the_artist_alone() {
        let card = |sub_runs: Value, nav: Value| {
            json!({ "musicCarouselShelfRenderer": {
                "header": { "musicCarouselShelfBasicHeaderRenderer": { "title": { "runs": [{ "text": "Videos" }] } } },
                "contents": [{ "musicTwoRowItemRenderer": {
                    "title": { "runs": [{ "text": "Barbie Girl" }] },
                    "subtitle": { "runs": sub_runs },
                    "navigationEndpoint": nav
                } }]
            } })
        };
        let song_nav = json!({ "watchEndpoint": { "videoId": "vidbarbie" } });
        let items = |root: &Value| parse_home(root).sections[0].items.clone();

        // "Artist • 1.7B views" (an artist page's Videos carousel).
        let root = card(
            json!([{ "text": "Aqua" }, { "text": " • " }, { "text": "1.7B views" }]),
            song_nav.clone(),
        );
        assert_eq!(items(&root)[0].subtitle.as_deref(), Some("Aqua"));

        // "Artist • Album • Year" (a home shelf card).
        let root = card(
            json!([
                { "text": "Miley Cyrus", "navigationEndpoint": { "browseEndpoint": { "browseId": "UCmiley" } } },
                { "text": " • " }, { "text": "Plastic Hearts" }, { "text": " • " }, { "text": "2020" }
            ]),
            song_nav,
        );
        assert_eq!(items(&root)[0].subtitle.as_deref(), Some("Miley Cyrus"));

        // An album card is not a queue entry, so its subtitle stays whole.
        let root = card(
            json!([{ "text": "Album" }, { "text": " • " }, { "text": "Miley Cyrus" }]),
            json!({ "browseEndpoint": { "browseId": "MPREb_hearts" } }),
        );
        let card = &items(&root)[0];
        assert_eq!(card.kind, "album");
        assert_eq!(card.subtitle.as_deref(), Some("Album • Miley Cyrus"));
    }

    #[test]
    fn home_continuation_absent_when_no_token() {
        let root = json!({
            "contents": { "sectionListRenderer": { "contents": [
                { "musicCarouselShelfRenderer": {
                    "header": { "musicCarouselShelfBasicHeaderRenderer": {
                        "title": { "runs": [{ "text": "Mixed for you" }] }
                    } },
                    "contents": [
                        { "musicTwoRowItemRenderer": {
                            "title": { "runs": [{ "text": "My Mix" }] },
                            "navigationEndpoint": { "browseEndpoint": { "browseId": "VLPL123" } }
                        } }
                    ]
                } }
            ] } }
        });
        let home = parse_home(&root);
        assert_eq!(home.continuation, None);
    }

    #[test]
    fn parses_library_grid() {
        let root = json!({
            "gridRenderer": { "items": [
                { "musicTwoRowItemRenderer": {
                    "title": { "runs": [{ "text": "Chill" }] },
                    "subtitle": { "runs": [{ "text": "12 songs" }] },
                    "navigationEndpoint": { "browseEndpoint": { "browseId": "VLPLchill" } }
                } },
                { "musicTwoRowItemRenderer": {
                    "title": { "runs": [{ "text": "Focus" }] },
                    "navigationEndpoint": { "browseEndpoint": { "browseId": "VLPLfocus" } }
                } }
            ] }
        });
        let items = parse_library(&root);
        assert_eq!(items.len(), 2);
        assert!(items.iter().all(|i| i.kind == "playlist"));
        assert_eq!(items[0].id, "VLPLchill");
        assert_eq!(items[0].subtitle.as_deref(), Some("12 songs"));
    }

    /// Library artists come back as a shelf of list rows (no grid), and each links `MPLA` + the
    /// channelId — which has to become a plain `UC…` artist card.
    #[test]
    fn parses_library_artists_shelf() {
        let root = json!({
            "musicShelfRenderer": { "contents": [
                { "musicResponsiveListItemRenderer": {
                    "flexColumns": [
                        { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Yuki Kajiura" }] } } },
                        { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "181 songs" }] } } }
                    ],
                    "navigationEndpoint": { "browseEndpoint": { "browseId": "MPLAUCkajiura" } }
                } }
            ] }
        });
        let items = parse_library(&root);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].kind, "artist");
        assert_eq!(items[0].id, "UCkajiura");
        assert_eq!(items[0].subtitle.as_deref(), Some("181 songs"));
    }

    #[test]
    fn parses_playlist_page() {
        let root = json!({
            "header": { "musicResponsiveHeaderRenderer": {
                "title": { "runs": [{ "text": "Road Trip" }] },
                "secondSubtitle": { "runs": [{ "text": "2 songs • 7 min" }] },
                "thumbnail": { "musicThumbnailRenderer": { "thumbnail": { "thumbnails": [
                    { "url": "cover.jpg" }
                ] } } }
            } },
            "contents": { "singleColumnBrowseResultsRenderer": { "tabs": [{ "tabRenderer": { "content": {
                "sectionListRenderer": { "contents": [{ "musicPlaylistShelfRenderer": { "contents": [
                    { "musicResponsiveListItemRenderer": {
                        "playlistItemData": { "videoId": "vid1" },
                        "flexColumns": [
                            { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Track One" }] } } },
                            { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Artist X" }] } } }
                        ],
                        "fixedColumns": [
                            { "musicResponsiveListItemFixedColumnRenderer": { "text": { "runs": [{ "text": "3:47" }] } } }
                        ]
                    } },
                    { "musicResponsiveListItemRenderer": {
                        "playlistItemData": { "videoId": "vid2" },
                        "flexColumns": [
                            { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Track Two" }] } } },
                            { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Artist Y" }] } } }
                        ]
                    } }
                ], "continuations": [{ "nextContinuationData": { "continuation": "MORE_TOKEN" } }] } }] }
            } } }] } }
        });
        let p = parse_playlist(&root);
        assert_eq!(p.title.as_deref(), Some("Road Trip"));
        assert_eq!(p.subtitle.as_deref(), Some("2 songs • 7 min"));
        assert_eq!(p.thumbnail.as_deref(), Some("cover.jpg"));
        assert_eq!(p.items.len(), 2);
        assert_eq!(p.items[0].video_id, "vid1");
        // Length lives in the row's fixed column, not the subtitle.
        assert_eq!(p.items[0].duration.as_deref(), Some("3:47"));
        assert_eq!(p.items[1].title, "Track Two");
        assert_eq!(p.continuation.as_deref(), Some("MORE_TOKEN"));
        // A plain header (someone else's playlist) is not editable.
        assert!(!p.owned);
        assert!(!p.collaborative);
    }

    /// An uploaded album is a playlist as far as its browseId goes, and its rows carry no art of
    /// their own. Without the cover filled in, playing one leaves the player bar blank (#160).
    #[test]
    fn playlist_rows_with_no_art_of_their_own_inherit_the_cover() {
        let root = json!({
            "header": { "musicDetailHeaderRenderer": {
                "title": { "runs": [{ "text": "18 Months" }] },
                "straplineThumbnail": { "musicThumbnailRenderer": { "thumbnail": { "thumbnails": [
                    { "url": "artist_avatar.jpg" }
                ] } } },
                "thumbnail": { "croppedSquareThumbnailRenderer": { "thumbnail": { "thumbnails": [
                    { "url": "cover.jpg" }
                ] } } }
            } },
            "contents": { "singleColumnBrowseResultsRenderer": { "tabs": [{ "tabRenderer": { "content": {
                "sectionListRenderer": { "contents": [{ "musicShelfRenderer": { "contents": [
                    { "musicResponsiveListItemRenderer": {
                        "playlistItemData": { "videoId": "up1" },
                        "flexColumns": [
                            { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Feel So Close" }] } } }
                        ]
                    } },
                    { "musicResponsiveListItemRenderer": {
                        "playlistItemData": { "videoId": "up2" },
                        "thumbnail": { "musicThumbnailRenderer": { "thumbnail": { "thumbnails": [
                            { "url": "row.jpg" }
                        ] } } },
                        "flexColumns": [
                            { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Bounce" }] } } }
                        ]
                    } }
                ] } }] }
            } } }] } }
        });
        let p = parse_playlist(&root);
        assert_eq!(p.items[0].thumbnail.as_deref(), Some("cover.jpg"), "no art of its own");
        assert_eq!(p.items[1].thumbnail.as_deref(), Some("row.jpg"), "its own art wins");

        // Drop the cover and the avatar is the only thumbnail left in the header. A row keeps
        // nothing rather than inheriting a face.
        let mut no_cover = root.clone();
        no_cover["header"]["musicDetailHeaderRenderer"]
            .as_object_mut()
            .unwrap()
            .remove("thumbnail");
        let p = parse_playlist(&no_cover);
        assert_eq!(p.items[0].thumbnail, None, "never the artist avatar");
    }

    /// Every playlist header has a facepile (the owner's avatar). Only a collaborative one makes it
    /// the button for the Collaborate panel, and that is the one signal for the badge: a
    /// collaborative playlist you own carries no editable header, so `owned` cannot stand in.
    #[test]
    fn a_facepile_that_opens_the_collaborate_panel_marks_the_playlist_collaborative() {
        let page = |facepile: serde_json::Value| {
            json!({ "contents": { "sectionListRenderer": { "contents": [
                { "musicResponsiveHeaderRenderer": { "facepile": facepile } }
            ] } } })
        };
        let owner_only =
            json!({ "avatarStackViewModel": { "avatars": [{ "avatarViewModel": {} }] } });
        let collab = json!({ "avatarStackViewModel": { "rendererContext": { "commandContext": {
            "onTap": { "innertubeCommand": { "showEngagementPanelEndpoint": {
                "identifier": { "tag": "PAplaylist_collaborate" } } } } } } } });
        assert!(!parse_playlist(&page(owner_only)).collaborative);
        assert!(parse_playlist(&page(collab)).collaborative);
    }

    /// The header names its maker in the facepile (the channel it opens, the avatar's largest
    /// source); an older header keeps it in the strapline.
    #[test]
    fn a_playlist_header_names_its_owner() {
        let page = |header: serde_json::Value| {
            json!({ "contents": { "sectionListRenderer": { "contents": [
                { "musicResponsiveHeaderRenderer": header }
            ] } } })
        };
        let p = parse_playlist(&page(json!({
            "subtitle": { "runs": [{ "text": "Playlist" }, { "text": " • " }, { "text": "Public" },
                { "text": " • " }, { "text": "2024" }] },
            "facepile": { "avatarStackViewModel": {
                "text": { "content": "Some Maker" },
                "avatars": [{ "avatarViewModel": { "image": { "sources": [
                    { "url": "https://yt3/small" }, { "url": "https://yt3/big" }] } } }],
                "rendererContext": { "commandContext": { "onTap": { "innertubeCommand": {
                    "browseEndpoint": { "browseId": "UCmaker" } } } } } } }
        })));
        let owner = p.owner.unwrap();
        assert_eq!((owner.text.as_str(), owner.id.as_deref()), ("Some Maker", Some("UCmaker")));
        assert_eq!(p.owner_thumbnail.as_deref(), Some("https://yt3/big"));

        let old = parse_playlist(&page(json!({
            "subtitle": { "runs": [{ "text": "Playlist" }] },
            "straplineTextOne": { "runs": [{ "text": "Old Maker", "navigationEndpoint": {
                "browseEndpoint": { "browseId": "UCold" } } }] }
        })));
        assert_eq!(old.owner.and_then(|o| o.id).as_deref(), Some("UCold"));
    }

    /// A collaborative playlist someone only saved keeps the Collaborate facepile, so only the
    /// member's "You have permission to add" banner says songs can go in (#546).
    #[test]
    fn only_a_member_of_a_collaborative_playlist_is_a_contributor() {
        let facepile = json!({ "avatarStackViewModel": { "rendererContext": { "commandContext": {
            "onTap": { "innertubeCommand": { "showEngagementPanelEndpoint": {
                "identifier": { "tag": "PAplaylist_collaborate" } } } } } } } });
        let page = |banner: Option<serde_json::Value>| {
            let mut list = json!({ "contents": [] });
            if let Some(b) = banner {
                list["header"] = json!({ "alertWithActionsRenderer": b });
            }
            json!({ "contents": { "twoColumnBrowseResultsRenderer": {
                "tabs": [{ "tabRenderer": { "content": { "sectionListRenderer": { "contents": [
                    { "musicResponsiveHeaderRenderer": { "facepile": facepile } }
                ] } } } }],
                "secondaryContents": { "sectionListRenderer": list }
            } } })
        };
        let banner = json!({
            "alertMessage": { "runs": [{ "text": "You have permission to add songs and videos" }] },
            "icon": { "iconType": "PEOPLE" }
        });
        let saved = parse_playlist(&page(None));
        assert!(saved.collaborative && !saved.contributor);
        let member = parse_playlist(&page(Some(banner.clone())));
        assert!(member.collaborative && member.contributor);
        // Only where YouTube puts it: the same banner anywhere else on the page doesn't count.
        let mut elsewhere = page(None);
        elsewhere["contents"]["twoColumnBrowseResultsRenderer"]["tabs"][0]["tabRenderer"]
            ["content"]["sectionListRenderer"]["header"] =
            json!({ "alertWithActionsRenderer": banner });
        assert!(!parse_playlist(&elsewhere).contributor);
        // No banner, but the rows carry the members' votes.
        let mut voted = page(None);
        voted["contents"]["twoColumnBrowseResultsRenderer"]["secondaryContents"]
            ["sectionListRenderer"]["contents"] = json!([{ "musicPlaylistShelfRenderer": {
                "contents": [{ "musicResponsiveListItemRenderer": { "engagementBar": {
                    "engagementBarViewModel": { "actions": [{ "votingViewModel": {} }] } } } }]
            } }]);
        assert!(parse_playlist(&voted).contributor);
    }

    /// An owned playlist's page carries a suggestions section ("add more to this playlist") with a
    /// continuation of its own. Paging that appended recommended songs to the track list — a
    /// 6-track playlist showed 13. Only the track shelf's own token counts.
    #[test]
    fn short_playlist_ignores_the_suggestion_shelf_token() {
        let root = json!({
            "header": { "musicResponsiveHeaderRenderer": {
                "title": { "runs": [{ "text": "Vibesss" }] }
            } },
            "contents": { "singleColumnBrowseResultsRenderer": { "tabs": [{ "tabRenderer": { "content": {
                "sectionListRenderer": { "contents": [
                    // The tracks: no continuation, the playlist fits on one page.
                    { "musicPlaylistShelfRenderer": { "contents": [
                        { "musicResponsiveListItemRenderer": {
                            "playlistItemData": { "videoId": "mine1" },
                            "flexColumns": [
                                { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "End Of The Road" }] } } }
                            ]
                        } }
                    ] } },
                    // "Suggestions" shelf — its token must never be treated as more tracks.
                    { "musicShelfRenderer": {
                        "title": { "runs": [{ "text": "Suggestions" }] },
                        "contents": [],
                        "continuations": [{ "nextContinuationData": { "continuation": "SUGGEST_TOKEN" } }]
                    } }
                ] }
            } } }] } }
        });
        let p = parse_playlist(&root);
        assert_eq!(p.items.len(), 1);
        assert_eq!(p.continuation, None, "the suggestions token is not a track continuation");
    }

    /// #395: the suggestions shelf is the section list's own token, never the track shelf's, and
    /// only on a playlist you own (on anyone else's it pages to related playlists).
    #[test]
    fn owned_playlist_offers_its_suggestions_token() {
        let page = |header: &str| {
            json!({
                "header": { header: { "header": { "musicResponsiveHeaderRenderer": {
                    "title": { "runs": [{ "text": "Hip Hop" }] }
                } } } },
                "contents": { "twoColumnBrowseResultsRenderer": { "secondaryContents": {
                    "sectionListRenderer": {
                        "contents": [{ "musicPlaylistShelfRenderer": {
                            "contents": [],
                            "continuations": [{ "nextContinuationData": { "continuation": "MORE_TRACKS" } }]
                        } }],
                        "continuations": [{ "nextContinuationData": { "continuation": "SUGGEST" } }]
                    }
                } } }
            })
        };
        let mine = parse_playlist(&page("musicEditablePlaylistDetailHeaderRenderer"));
        assert_eq!(mine.continuation.as_deref(), Some("MORE_TRACKS"));
        assert_eq!(mine.suggestions.as_deref(), Some("SUGGEST"));
        assert_eq!(parse_playlist(&page("someoneElsesHeader")).suggestions, None);
    }

    /// The first batch arrives inside a section list continuation, a Refresh as a bare shelf
    /// continuation. Each row embeds a copy of itself in its add button's command, which must not
    /// count as a second suggestion.
    #[test]
    fn parses_both_shapes_of_the_suggestions_shelf() {
        let row = |id: &str, title: &str| {
            json!({ "musicResponsiveListItemRenderer": {
                "playlistItemData": { "videoId": id },
                "flexColumns": [
                    { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": title }] } } }
                ],
                "fixedColumns": [{ "musicResponsiveListItemFixedColumnRenderer": { "button": {
                    "buttonRenderer": { "command": { "playlistEditEndpoint": { "clientActions": [
                        { "musicAddSuggestionToPlaylistCommand": { "addToPlaylistCommand": {
                            "insertShelfItemCommand": { "item": {
                                "musicResponsiveListItemRenderer": { "playlistItemData": { "videoId": id } }
                            } }
                        } } }
                    ] } } }
                } } }]
            } })
        };
        let first = json!({ "continuationContents": { "sectionListContinuation": {
            "contents": [{ "musicShelfRenderer": {
                "title": { "runs": [{ "text": "Suggestions" }] },
                "contents": [row("aaaaaaaaaaa", "BAND4BAND"), row("bbbbbbbbbbb", "No Pole")],
                "continuations": [{ "reloadContinuationData": { "continuation": "AGAIN" } }]
            } }],
            "continuations": [{ "nextContinuationData": { "continuation": "RELATED" } }]
        } } });
        let batch = parse_playlist_suggestions(&first);
        let ids: Vec<_> = batch.items.iter().map(|s| s.video_id.as_str()).collect();
        assert_eq!(ids, ["aaaaaaaaaaa", "bbbbbbbbbbb"]);
        assert_eq!(batch.refresh.as_deref(), Some("AGAIN"), "not the related-playlists token");

        let refresh = json!({ "continuationContents": { "musicShelfContinuation": {
            "contents": [row("ccccccccccc", "Often")],
            "continuations": [{ "reloadContinuationData": { "continuation": "AGAIN2" } }]
        } } });
        let batch = parse_playlist_suggestions(&refresh);
        assert_eq!(batch.items.len(), 1);
        assert_eq!(batch.refresh.as_deref(), Some("AGAIN2"));

        // A playlist YouTube has nothing to suggest for: no shelf, no rows, no refresh.
        assert!(parse_playlist_suggestions(&json!({})).items.is_empty());
    }

    /// A signed-in home's From the community shelf (captured 2026-12-11, two cards, scrubbed): the
    /// owner's round picture rides in `thumbnailCornerOverlay`, after the cover in the item.
    #[test]
    fn a_community_playlist_card_carries_its_owners_picture() {
        let root: Value =
            serde_json::from_str(include_str!("../../tests/fixtures/home_community_shelf.json"))
                .unwrap();
        let home = parse_home(&root);
        let items = &home.sections[0].items;
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].kind, "playlist");
        assert_eq!(items[0].thumbnail.as_deref(), Some("https://i.ytimg.com/vi/cover0/hq544.jpg"));
        assert_eq!(
            items[0].avatar.as_deref(),
            Some("https://yt3.ggpht.com/owner0=s96-c-k-c0x00000000-no-cc-rj-rp")
        );
        assert_eq!(items[1].subtitle.as_deref(), Some("Owner Two • 11k views"));
    }

    /// A real first batch (captured 2026-10-11 off a 49-track playlist, trimmed to two rows and
    /// scrubbed): each row's add button carries a copy of the row, and the shelf's Refresh is a
    /// `reloadContinuationData`.
    #[test]
    fn parses_a_captured_suggestions_shelf() {
        let root: Value = serde_json::from_str(include_str!(
            "../../tests/fixtures/playlist_suggestions_shelf.json"
        ))
        .unwrap();
        let batch = parse_playlist_suggestions(&root);
        assert_eq!(batch.items.len(), 2);
        assert!(batch.items.iter().all(|s| !s.title.is_empty() && !s.artists.is_empty()));
        assert_eq!(batch.refresh.as_deref(), Some("CONTINUATION_SCRUBBED"));
    }

    /// Date added (the track list's column) reads `voteSortValue` off each row. Captured from an
    /// owned playlist sorted Newest: one track added on its own, then two of a bulk add.
    #[test]
    fn playlist_rows_carry_when_they_were_added() {
        let root: Value =
            serde_json::from_str(include_str!("../../tests/fixtures/playlist_rows_added.json"))
                .unwrap();
        let added: Vec<_> = parse_playlist(&root).items.iter().map(|s| s.added_at).collect();
        assert_eq!(added, [Some(1_755_417_934), Some(1_754_910_197), Some(1_754_910_196)]);
    }

    /// What the "Edit playlist" dialog prefills from. Both fields have to survive the round trip:
    /// a description read back as `None` is one the dialog would offer to overwrite with nothing.
    #[test]
    fn an_owned_playlist_reports_its_description_and_privacy() {
        let root = json!({
            "header": { "musicEditablePlaylistDetailHeaderRenderer": {
                "header": { "musicResponsiveHeaderRenderer": {
                    "title": { "runs": [{ "text": "Late night" }] },
                    "description": { "runs": [{ "text": "for the drive home" }] }
                } },
                "editHeader": { "musicPlaylistEditHeaderRenderer": {
                    "title": { "runs": [{ "text": "Late night" }] },
                    "privacy": "PUBLIC"
                } }
            } }
        });
        let p = parse_playlist(&root);
        assert!(p.owned);
        assert_eq!(p.description.as_deref(), Some("for the drive home"));
        assert_eq!(p.privacy.as_deref(), Some("PUBLIC"));

        // Someone else's playlist has no edit header, so there is no visibility to report.
        let theirs = json!({
            "header": { "musicResponsiveHeaderRenderer": {
                "title": { "runs": [{ "text": "Late night" }] }
            } }
        });
        assert_eq!(parse_playlist(&theirs).privacy, None);
    }

    #[test]
    fn continuation_ignores_nested_edit_renderer() {
        // An owned/editable playlist's continuation embeds, inside each track row, a NESTED copy of
        // the same `musicResponsiveListItemRenderer` (an add-suggestion edit command). A deep sweep
        // would count every track twice — the real "load more" duplication bug.
        let editable_row = |vid: &str, title: &str| {
            json!({ "musicResponsiveListItemRenderer": {
                "playlistItemData": { "videoId": vid },
                "flexColumns": [
                    { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": title }] } } }
                ],
                // The edit affordance carries a nested duplicate renderer with the SAME videoId.
                "fixedColumns": [{ "musicResponsiveListItemFixedColumnRenderer": { "button": {
                    "buttonRenderer": { "command": { "playlistEditEndpoint": { "clientActions": [
                        { "musicAddSuggestionToPlaylistCommand": { "addToPlaylistCommand": {
                            "insertShelfItemCommand": { "item": {
                                "musicResponsiveListItemRenderer": { "playlistItemData": { "videoId": vid } }
                            } }
                        } } }
                    ] } } }
                } } }]
            } })
        };
        let root = json!({ "continuationContents": { "sectionListContinuation": {
            "contents": [{ "musicShelfRenderer": {
                "contents": [editable_row("a1", "Alpha"), editable_row("b2", "Beta")],
                "continuations": [{ "nextContinuationData": { "continuation": "NEXT" } }]
            } }]
        } } });
        let c = parse_playlist_continuation(&root);
        assert_eq!(c.items.len(), 2, "each track must appear once, not twice");
        assert_eq!(c.items[0].video_id, "a1");
        assert_eq!(c.items[1].video_id, "b2");
        assert_eq!(c.continuation.as_deref(), Some("NEXT"));
    }

    #[test]
    fn detects_owned_playlist() {
        // YouTube wraps an owned playlist's header in `musicEditablePlaylistDetailHeaderRenderer`.
        let root = json!({
            "header": { "musicEditablePlaylistDetailHeaderRenderer": {
                "header": { "musicResponsiveHeaderRenderer": {
                    "title": { "runs": [{ "text": "My Playlist" }] }
                } }
            } }
        });
        let p = parse_playlist(&root);
        assert_eq!(p.title.as_deref(), Some("My Playlist"));
        assert!(p.owned);
    }

    #[test]
    fn detects_signed_out_state() {
        let signed_out = json!({
            "contents": { "sectionListRenderer": { "contents": [{ "itemSectionRenderer": { "contents": [
                { "messageRenderer": {
                    "text": { "runs": [{ "text": "Looking for what you've liked?" }] },
                    "button": { "buttonRenderer": { "navigationEndpoint": { "signInEndpoint": { "hack": true } } } }
                } }
            ] } }] } }
        });
        assert!(is_signed_out(&signed_out));
        // A normal playlist response has no signInEndpoint.
        let ok = json!({ "contents": { "musicPlaylistShelfRenderer": { "contents": [] } } });
        assert!(!is_signed_out(&ok));
    }

    #[test]
    fn parses_search_suggestions() {
        // A real signed-out response for "la vien rose".
        let root: Value =
            serde_json::from_str(include_str!("../../tests/fixtures/search_suggestions.json"))
                .unwrap();
        let s = parse_search_suggestions(&root);
        let q: Vec<&str> = s.queries.iter().map(|q| q.text.as_str()).collect();
        assert_eq!(q[0], "la vie en rose karaoke");
        assert_eq!(q.len(), 6);
        assert!(s.queries.iter().all(|q| !q.history));
        let first = &s.items[0];
        assert_eq!((first.kind, first.id.as_str()), ("song", "y7fN6YNFnJ4"));
        assert_eq!(
            (first.title.as_str(), first.subtitle.as_deref()),
            ("La Vie En Rose", Some("Emily Watts"))
        );
        assert_eq!(s.items.len(), 3);

        let signed_in = json!({ "contents": [{ "searchSuggestionsSectionRenderer": { "contents": [
            { "historySuggestionRenderer": {
                "suggestion": { "runs": [{ "text": "la vie" }, { "text": " en rose", "bold": true }] },
                "navigationEndpoint": { "searchEndpoint": { "query": "la vie en rose" } }
            } }
        ] } }] });
        let s = parse_search_suggestions(&signed_in);
        assert_eq!(s.queries[0].text, "la vie en rose");
        assert!(s.queries[0].history);
    }

    #[test]
    fn parses_search_all_sections() {
        // Helper to build a search list row.
        let song_row = json!({ "musicResponsiveListItemRenderer": {
            "playlistItemData": { "videoId": "svid" },
            "flexColumns": [
                { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "A Song" }] } } },
                { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [
                    { "text": "Song" },
                    { "text": " • " },
                    { "text": "An Artist", "navigationEndpoint": { "browseEndpoint": { "browseId": "UCart" } } },
                    { "text": " & " },
                    { "text": "Another", "navigationEndpoint": { "browseEndpoint": { "browseId": "UCtwo" } } },
                    { "text": " • " },
                    { "text": "3:02" }
                ] } } }
            ]
        } });
        let album_row = json!({ "musicResponsiveListItemRenderer": {
            "navigationEndpoint": { "browseEndpoint": { "browseId": "MPREalb" } },
            "flexColumns": [
                { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "An Album" }] } } },
                { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "2026" }] } } }
            ]
        } });
        let artist_row = json!({ "musicResponsiveListItemRenderer": {
            "navigationEndpoint": { "browseEndpoint": { "browseId": "UCart" } },
            "flexColumns": [
                { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "The Artist" }] } } }
            ]
        } });
        // The real (WEB_REMIX) shape: a top-result card + flat itemSectionRenderer rows.
        let root = json!({ "contents": { "tabbedSearchResultsRenderer": { "tabs": [{ "tabRenderer": { "content": {
            "sectionListRenderer": { "contents": [
                { "musicCardShelfRenderer": {
                    "title": { "runs": [{ "text": "The Artist", "navigationEndpoint": { "browseEndpoint": { "browseId": "UCart" } } }] },
                    "subtitle": { "runs": [{ "text": "Artist" }] },
                    "thumbnail": { "musicThumbnailRenderer": { "thumbnail": { "thumbnails": [{ "url": "top.jpg" }] } } },
                    "contents": []
                } },
                { "itemSectionRenderer": { "contents": [song_row] } },
                { "itemSectionRenderer": { "contents": [album_row] } },
                { "itemSectionRenderer": { "contents": [artist_row] } }
            ] }
        } } }] } } });

        let r = parse_search_all(&root);
        assert_eq!(r.top.len(), 1);
        assert_eq!(r.top[0].kind, "artist");
        assert_eq!(r.top[0].id, "UCart");
        assert_eq!(r.songs.len(), 1);
        assert_eq!(r.songs[0].kind, "song");
        assert_eq!(r.songs[0].id, "svid");
        // A song card keeps its artist links: played from search, the player bar navigates.
        assert_eq!(
            r.songs[0]
                .artist_runs
                .iter()
                .map(|x| (x.text.as_str(), x.id.as_deref()))
                .collect::<Vec<_>>(),
            [("An Artist", Some("UCart")), (" & ", None), ("Another", Some("UCtwo"))]
        );
        // Nothing in this album row's subtitle links a channel ("2026"), so it carries no artist
        // runs: only a linked run ever becomes one.
        assert!(r.albums.is_empty() || r.albums[0].artist_runs.is_empty());
        assert_eq!(r.albums.len(), 1);
        assert_eq!(r.albums[0].kind, "album");
        assert_eq!(r.albums[0].id, "MPREalb");
        assert_eq!(r.artists.len(), 1);
        assert_eq!(r.artists[0].kind, "artist");
        assert_eq!(r.artists[0].title, "The Artist");
    }

    #[test]
    fn parses_album_page() {
        let root = json!({
            "header": { "musicResponsiveHeaderRenderer": {
                "title": { "runs": [{ "text": "ICEMAN" }] },
                "subtitle": { "runs": [{ "text": "Album • 2026" }] },
                "secondSubtitle": { "runs": [{ "text": "18 songs • 1 hour, 8 minutes" }] },
                "straplineTextOne": { "runs": [
                    { "text": "Drake", "navigationEndpoint": { "browseEndpoint": { "browseId": "UCdrake" } } },
                    { "text": " & " },
                    { "text": "Metro", "navigationEndpoint": { "browseEndpoint": { "browseId": "UCmetro" } } }
                ] },
                "straplineThumbnail": { "musicThumbnailRenderer": { "thumbnail": { "thumbnails": [
                    { "url": "artist_avatar.jpg" }
                ] } } },
                "thumbnail": { "musicThumbnailRenderer": { "thumbnail": { "thumbnails": [
                    { "url": "cover_small.jpg" }, { "url": "cover_big.jpg" }
                ] } } },
                "description": { "runs": [{ "text": "Iceman is one of three studio albums." }] }
            } },
            "contents": { "singleColumnBrowseResultsRenderer": { "tabs": [{ "tabRenderer": { "content": {
                "sectionListRenderer": { "contents": [
                    { "musicShelfRenderer": { "contents": [
                        { "musicResponsiveListItemRenderer": {
                            "playlistItemData": { "videoId": "trk1" },
                            "flexColumns": [
                                { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{
                                    "text": "Make Them Cry",
                                    "navigationEndpoint": { "watchEndpoint": { "videoId": "trk1", "playlistId": "OLAK5uy_iceman" } }
                                }] } } },
                                { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Drake" }] } } }
                            ]
                        } }
                    ] } },
                    // "More from artist" carousel: a DIFFERENT album's OLAK id that must not win.
                    { "musicCarouselShelfRenderer": {
                      "header": { "musicCarouselShelfBasicHeaderRenderer": {
                          "title": { "runs": [{ "text": "Other versions" }] }
                      } },
                      "contents": [
                        { "musicTwoRowItemRenderer": {
                            "title": { "runs": [{ "text": "Other Album" }] },
                            "navigationEndpoint": { "browseEndpoint": { "browseId": "MPREother" } },
                            "thumbnailOverlay": { "musicItemThumbnailOverlayRenderer": { "content": {
                                "musicPlayButtonRenderer": { "playNavigationEndpoint": {
                                    "watchPlaylistEndpoint": { "playlistId": "OLAK5uy_other" }
                                } }
                            } } }
                        } }
                    ] } }
                ] }
            } } }] } }
        });
        let a = parse_album(&root);
        assert_eq!(a.title.as_deref(), Some("ICEMAN"));
        assert_eq!(a.subtitle.as_deref(), Some("Album • 2026"));
        assert_eq!(a.second_subtitle.as_deref(), Some("18 songs • 1 hour, 8 minutes"));
        assert_eq!(a.artist.as_deref(), Some("Drake & Metro"));
        assert_eq!(a.artist_id.as_deref(), Some("UCdrake"));
        // A collab links each artist to its own page, separator run kept unlinked.
        assert_eq!(
            a.artist_runs.iter().map(|r| (r.text.as_str(), r.id.as_deref())).collect::<Vec<_>>(),
            vec![("Drake", Some("UCdrake")), (" & ", None), ("Metro", Some("UCmetro"))]
        );
        assert_eq!(a.artist_thumbnail.as_deref(), Some("artist_avatar.jpg"));
        assert_eq!(a.thumbnail.as_deref(), Some("cover_big.jpg"));
        assert_eq!(a.description.as_deref(), Some("Iceman is one of three studio albums."));
        assert_eq!(a.items.len(), 1);
        assert_eq!(a.items[0].video_id, "trk1");
        // #664: the header's year rides on every track, for the player.
        assert_eq!(a.items[0].year.as_deref(), Some("2026"));
        // Track row has no thumbnail of its own → falls back to the album cover (for the player bar).
        assert_eq!(a.items[0].thumbnail.as_deref(), Some("cover_big.jpg"));
        // The album's own OLAK id from the track rows — never the carousel's other-album id.
        assert_eq!(a.playlist_id.as_deref(), Some("OLAK5uy_iceman"));
        assert!(!a.in_library); // no save button in this fixture

        // The carousel becomes a shelf under the tracks; its card stays out of the track list.
        assert_eq!(a.sections.len(), 1);
        assert_eq!(a.sections[0].title, "Other versions");
        assert_eq!(a.sections[0].items.len(), 1);
        assert_eq!(a.sections[0].items[0].title, "Other Album");
    }

    /// On a single-artist album YouTube ships the per-track artist column *empty* (`"text": {}`,
    /// live-verified 2026-08 on Rumours / SOS / Nevermind / IGOR / Midnights / RENAISSANCE), because
    /// the header already names the artist. Left as-is those tracks play with no artist at all: the
    /// player bar shows a bare title and Last.fm drops the scrobble. A compilation fills the column
    /// per row, and those differ from the header, so they must survive untouched.
    #[test]
    fn album_tracks_inherit_the_header_artist_only_when_they_have_none() {
        let row = |id: &str, title: &str, artist: Option<&str>| {
            let col = match artist {
                Some(a) => json!({ "text": { "runs": [{ "text": a }] } }),
                None => json!({ "text": {} }), // YouTube's empty artist column, verbatim
            };
            json!({ "musicResponsiveListItemRenderer": {
                "playlistItemData": { "videoId": id },
                "flexColumns": [
                    { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": title }] } } },
                    { "musicResponsiveListItemFlexColumnRenderer": col },
                    { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "11K plays" }] } } }
                ]
            } })
        };
        let root = json!({
            "header": { "musicResponsiveHeaderRenderer": {
                "title": { "runs": [{ "text": "Sjelen" }] },
                "straplineTextOne": { "runs": [
                    { "text": "Delara", "navigationEndpoint": { "browseEndpoint": { "browseId": "UCdelara" } } },
                    { "text": " & " },
                    { "text": "Guest", "navigationEndpoint": { "browseEndpoint": { "browseId": "UCguest" } } }
                ] },
                "thumbnail": { "musicThumbnailRenderer": { "thumbnail": { "thumbnails": [{ "url": "cover.jpg" }] } } }
            } },
            "contents": { "musicShelfRenderer": { "contents": [
                row("t1", "Hele uka", None),
                row("t2", "Feature Track", Some("Someone Else"))
            ] } }
        });

        let a = parse_album(&root);
        assert_eq!(a.items.len(), 2);
        // Empty column → the header's artist, links and all, so the row behaves like a search row.
        assert_eq!(a.items[0].artists, "Delara & Guest");
        assert_eq!(a.items[0].artist_id.as_deref(), Some("UCdelara"));
        assert_eq!(
            a.items[0].artist_runs.iter().map(|r| r.text.as_str()).collect::<Vec<_>>(),
            vec!["Delara", " & ", "Guest"]
        );
        // A row that names its own artist keeps it (compilations, features).
        assert_eq!(a.items[1].artists, "Someone Else");
        assert!(
            a.items[1].artist_runs.is_empty(),
            "an unlinked row artist must not borrow the header's links"
        );
        // Every track on an album page is on *this* album; Last.fm takes the album too.
        assert_eq!(a.items[0].album.as_deref(), Some("Sjelen"));
        assert_eq!(a.items[1].album.as_deref(), Some("Sjelen"));
    }

    /// An album row has nothing to link in its play-count column, so `album_column` guesses, and the
    /// header stamp used to stand behind that guess. It only filled an album that was still
    /// empty, and by then the count had filled it, so the page title never arrived.
    #[test]
    fn an_album_page_stamps_its_title_over_a_localized_play_count() {
        let root = json!({
            "header": { "musicResponsiveHeaderRenderer": {
                "title": { "runs": [{ "text": "Even In Arcadia" }] }
            } },
            "contents": { "musicShelfRenderer": { "contents": [
                { "musicResponsiveListItemRenderer": {
                    "playlistItemData": { "videoId": "vid1" },
                    "flexColumns": [
                        { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Dangerous" }] } } },
                        { "musicResponsiveListItemFlexColumnRenderer": { "text": {} } },
                        { "musicResponsiveListItemFlexColumnRenderer": {
                            "text": { "runs": [{ "text": "Tocou 25\u{a0}mi vezes" }] } } }
                    ]
                } }
            ] } }
        });
        let a = parse_album(&root);
        assert_eq!(a.items[0].title, "Dangerous");
        assert_eq!(a.items[0].album.as_deref(), Some("Even In Arcadia"));
    }

    /// The header's save-to-library toggle: `isToggled` is the state, and its like target carries
    /// the OLAK id even when no track row does (an album with nothing playable).
    #[test]
    fn reads_album_library_toggle() {
        let header = |toggled: bool| {
            json!({ "header": { "musicResponsiveHeaderRenderer": {
                "title": { "runs": [{ "text": "Saved" }] },
                "buttons": [{ "toggleButtonRenderer": {
                    "isToggled": toggled,
                    "defaultServiceEndpoint": { "likeEndpoint": {
                        "status": "LIKE", "target": { "playlistId": "OLAK5uy_saved" }
                    } }
                } }]
            } } })
        };
        let a = parse_album(&header(true));
        assert!(a.in_library);
        assert_eq!(a.playlist_id.as_deref(), Some("OLAK5uy_saved"));
        assert!(!parse_album(&header(false)).in_library);
    }

    #[test]
    fn album_video_flags_align_with_parsed_items() {
        let row = |id: &str, title: &str, vtype: Option<&str>| {
            let mut nav = json!({ "watchEndpoint": { "videoId": id } });
            if let Some(t) = vtype {
                nav["watchEndpoint"]["watchEndpointMusicSupportedConfigs"] =
                    json!({ "watchEndpointMusicConfig": { "musicVideoType": t } });
            }
            json!({ "musicResponsiveListItemRenderer": {
                "playlistItemData": { "videoId": id },
                "flexColumns": [
                    { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{
                        "text": title, "navigationEndpoint": nav
                    }] } } },
                    { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Drake" }] } } }
                ]
            } })
        };
        let root = json!({ "contents": [
            row("t1", "Audio Track", Some("MUSIC_VIDEO_TYPE_ATV")),
            row("t2", "MV Track", Some("MUSIC_VIDEO_TYPE_OMV")),
            // Unparseable row (no title) — dropped by parse_album, so flags must skip it too.
            row("t3", "", Some("MUSIC_VIDEO_TYPE_OMV")),
            row("t4", "Untyped Track", None),
        ] });
        assert_eq!(album_video_flags(&root), [false, true, false]);
        // Alignment invariant: one flag per parsed item.
        assert_eq!(parse_album(&root).items.len(), album_video_flags(&root).len());
    }

    #[test]
    fn parses_artist_page() {
        let root = json!({
            "header": { "musicImmersiveHeaderRenderer": {
                "title": { "runs": [{ "text": "Drake" }] },
                "description": { "runs": [{ "text": "Aubrey Drake Graham is a Canadian rapper." }] },
                "thumbnail": { "musicThumbnailRenderer": { "thumbnail": { "thumbnails": [
                    { "url": "small.jpg" }, { "url": "hero.jpg" }
                ] } } },
                "subscriptionButton": { "subscribeButtonRenderer": {
                    "channelId": "UCdrake",
                    "subscribed": true,
                    "subscriberCountText": { "runs": [{ "text": "32.7M" }] },
                    "longSubscriberCountText": { "runs": [{ "text": "32.7M subscribers" }] }
                } },
                "monthlyListenerCount": { "runs": [{ "text": "137M monthly audience" }] }
            } },
            "contents": { "singleColumnBrowseResultsRenderer": { "tabs": [{ "tabRenderer": { "content": {
                "sectionListRenderer": { "contents": [
                    { "musicShelfRenderer": { "title": { "runs": [{ "text": "Songs" }] }, "contents": [
                        { "musicResponsiveListItemRenderer": {
                            "playlistItemData": { "videoId": "song1" },
                            "flexColumns": [
                                { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "God's Plan" }] } } },
                                { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Drake" }] } } }
                            ]
                        } }
                    ],
                    "bottomEndpoint": { "browseEndpoint": { "browseId": "VLOLAK5uy_drake" } } } },
                    { "musicCarouselShelfRenderer": {
                        "header": { "musicCarouselShelfBasicHeaderRenderer": {
                            "title": { "runs": [{ "text": "Albums" }] },
                            "moreContentButton": { "buttonRenderer": { "navigationEndpoint": {
                                "browseEndpoint": { "browseId": "UCdrake", "params": "ALBUMS_PARAMS" }
                            } } }
                        } },
                        "contents": [
                            { "musicTwoRowItemRenderer": {
                                "title": { "runs": [{ "text": "ICEMAN" }] },
                                "subtitle": { "runs": [{ "text": "Album • 2026" }] },
                                "navigationEndpoint": { "browseEndpoint": { "browseId": "MPREiceman" } }
                            } }
                        ]
                    } },
                    { "musicDescriptionShelfRenderer": {
                        "header": { "runs": [{ "text": "About" }] },
                        "subheader": { "runs": [{ "text": "5,725,360,113 views" }] },
                        "description": { "runs": [{ "text": "Aubrey Drake Graham is a Canadian rapper." }] }
                    } }
                ] }
            } } }] } }
        });
        let a = parse_artist(&root, "UCdrake");
        assert_eq!(a.name.as_deref(), Some("Drake"));
        assert_eq!(a.thumbnail.as_deref(), Some("hero.jpg"));
        assert_eq!(a.channel_id, "UCdrake");
        assert!(a.subscribed);
        assert_eq!(a.subscribers.as_deref(), Some("32.7M subscribers"));
        assert_eq!(a.monthly_listeners.as_deref(), Some("137M monthly audience"));
        assert_eq!(a.views.as_deref(), Some("5,725,360,113 views"), "the About shelf's subheading");
        assert_eq!(a.top_songs.len(), 1);
        assert_eq!(a.top_songs[0].video_id, "song1");
        assert_eq!(a.top_songs_id.as_deref(), Some("VLOLAK5uy_drake"));
        assert_eq!(a.sections.len(), 1);
        assert_eq!(a.sections[0].title, "Albums");
        assert_eq!(a.sections[0].items[0].kind, "album");
        assert_eq!(a.sections[0].more_browse_id.as_deref(), Some("UCdrake"));
        assert_eq!(a.sections[0].more_params.as_deref(), Some("ALBUMS_PARAMS"));
    }

    #[test]
    fn continuation_prefers_modern_token() {
        let root = json!({
            "continuationItemRenderer": { "continuationEndpoint": {
                "continuationCommand": { "token": "MODERN" }
            } }
        });
        assert_eq!(continuation_token(&root).as_deref(), Some("MODERN"));
    }

    /// The exact params YouTube's own menu hands out, so a typo in the table cannot pass. Only the
    /// ascending side of title/artist/album is ever sent by YouTube; the descending ones are the
    /// same message with the order byte flipped, which the server accepts (verified live).
    #[test]
    fn sort_params_match_the_menu_youtube_sends() {
        use PlaylistSort::*;
        assert_eq!(Default.params(false), "2ggA");
        assert_eq!(Default.params(true), "2ggA"); // no reversed manual order exists server-side
        assert_eq!(Newest.params(false), "2ggECAIQAw==");
        assert_eq!(Oldest.params(false), "2ggECAEQAw==");
        assert_eq!(Top.params(false), "2ggECAIQBA==");
        assert_eq!(Title.params(false), "2ggECAEQBQ==");
        assert_eq!(Artist.params(false), "2ggECAEQBg==");
        assert_eq!(Album.params(false), "2ggECAEQBw==");
        // Date is already directional, so reversing one date sort has to land on the other.
        assert_eq!(Newest.params(true), Oldest.params(false));
        assert_eq!(Oldest.params(true), Newest.params(false));
        // Everything else keeps its kind and only flips the order byte.
        for s in [Title, Artist, Album, Top] {
            assert_ne!(s.params(true), s.params(false), "{s:?} must have a reversed form");
            assert_eq!(PlaylistSort::from_params(s.params(true)), Some(s));
        }
    }

    /// 4/5/6 answer HTTP 500 *and* wedge the playlist into an order its own menu then reports as
    /// manual, so `playlistDynamicSortPreference` must never leave 1..3.
    #[test]
    fn edit_actions_stay_inside_the_enums_youtube_accepts() {
        for s in PlaylistSort::ALL {
            let a = s.edit_action();
            if let Some(n) = a.get("playlistDynamicSortPreference").and_then(Value::as_i64) {
                assert!((1..=3).contains(&n), "{s:?} would 500 with pref {n}");
            } else {
                let n = a.get("playlistVideoOrder").and_then(Value::as_i64).unwrap();
                assert!([0, 1, 2, 6].contains(&n), "{s:?} sends an unknown video order {n}");
            }
            assert_eq!(PlaylistSort::from_edit_action(&a), Some(s));
        }
    }

    fn shelf(menu: Value) -> Value {
        json!({ "musicPlaylistShelfRenderer": { "contents": [], "header": {
            "musicSideAlignedItemRenderer": { "startItems": [{ "sortFilterSubMenuRenderer": menu }] }
        } } })
    }

    /// A playlist you own: the options are writes, so the choice carries to every other client.
    #[test]
    fn reads_the_selected_sort_off_an_owned_playlists_menu() {
        let root = shelf(json!({ "subMenuItems": [
            { "title": "Manual ordering", "selected": false, "serviceEndpoint": {
                "playlistEditEndpoint": { "playlistId": "PLx", "actions": [
                    { "action": "ACTION_SET_PLAYLIST_VIDEO_ORDER", "playlistVideoOrder": 0 }
                ] } } },
            { "title": "Artist", "selected": true, "serviceEndpoint": {
                "playlistEditEndpoint": { "playlistId": "PLx", "actions": [
                    { "action": "ACTION_SET_PLAYLIST_DYNAMIC_SORT_PREFERENCE",
                      "playlistDynamicSortPreference": 2 }
                ] } } }
        ] }));
        let m = sort_menu(&root).expect("menu");
        assert_eq!(m.selected, Some(PlaylistSort::Artist));
        assert!(m.editable);
    }

    /// Liked Music and other people's playlists: view-only endpoints, and the params come back
    /// percent-encoded, which the plain table lookup would miss.
    #[test]
    fn reads_the_selected_sort_off_a_view_only_menu() {
        let root = shelf(json!({ "subMenuItems": [
            { "title": "Default ordering", "selected": false, "serviceEndpoint": {
                "browseEndpoint": { "browseId": "VLLM", "params": "2ggA" } } },
            { "title": "Title", "selected": true, "serviceEndpoint": {
                "browseEndpoint": { "browseId": "VLLM", "params": "2ggECAEQBQ%3D%3D" } } }
        ] }));
        let m = sort_menu(&root).expect("menu");
        assert_eq!(m.selected, Some(PlaylistSort::Title));
        assert!(!m.editable, "a browseEndpoint menu cannot be written back");
    }

    /// Albums and YouTube's radio mixes carry no menu at all — the UI falls back to sorting the
    /// rows it has rather than asking for an order the server will not give.
    #[test]
    fn no_menu_on_a_list_youtube_will_not_reorder() {
        let root = json!({ "musicPlaylistShelfRenderer": { "contents": [] } });
        assert!(sort_menu(&root).is_none());
        assert!(parse_playlist(&root).sort_menu.is_none());
    }

    // A podcast show page (`MPSP…`) lists its episodes as multi-row items, not track rows; reading
    // only the latter left every show empty (#286). Shape trimmed from a live response 2026-09-22.
    #[test]
    fn parses_podcast_episodes_on_a_show_page() {
        let play = |id: &str| {
            json!({ "watchEndpoint": { "videoId": id, "watchEndpointMusicSupportedConfigs": {
                "watchEndpointMusicConfig": { "musicVideoType": "MUSIC_VIDEO_TYPE_PODCAST_EPISODE" } } } })
        };
        let episode = |id: &str, title: &str, length: &str| {
            json!({ "musicMultiRowListItemRenderer": {
                "thumbnail": { "musicThumbnailRenderer": { "thumbnail": { "thumbnails": [
                    { "url": format!("https://i.ytimg.com/vi/{id}/hq720.jpg") } ] } } },
                "overlay": { "musicItemThumbnailOverlayRenderer": { "content": {
                    "musicPlayButtonRenderer": { "playNavigationEndpoint": play(id) } } } },
                "onTap": play(id),
                "title": { "runs": [{ "text": title }] },
                "subtitle": { "runs": [{ "text": "48 views" }, { "text": " \u{2022} " }, { "text": "Apr 23, 2021" }] },
                "playbackProgress": { "musicPlaybackProgressRenderer": {
                    "durationText": { "runs": [{ "text": " \u{2022} " }, { "text": length }] } } }
            } })
        };
        let root = json!({
            "header": { "musicResponsiveHeaderRenderer": { "title": { "runs": [{ "text": "Lemonade Stand" }] } } },
            "contents": { "musicShelfRenderer": { "contents": [
                episode("xOXghljqUGw", "Ep. 5 We're Live!", "55 min"),
                episode("LWEIDnrEl0A", "Ep. 4 Would You Rather", "1 hr 4 min"),
            ] } }
        });
        let page = parse_playlist(&root);
        let rows: Vec<_> =
            page.items.iter().map(|s| (s.video_id.as_str(), s.duration.as_deref())).collect();
        assert_eq!(rows, [("xOXghljqUGw", Some("55:00")), ("LWEIDnrEl0A", Some("1:04:00"))]);
        let first = &page.items[0];
        assert_eq!(first.title, "Ep. 5 We're Live!");
        assert_eq!(first.artists, "Lemonade Stand");
        assert!(!first.is_video, "\"hide music videos\" would drop every episode");
        assert!(first.is_episode, "the player shows the podcast controls off this");
        assert!(first.thumbnail.as_deref().unwrap().contains("xOXghljqUGw"));
        // A continuation has no header, so no show name, but the rows still come through.
        assert_eq!(parse_playlist_continuation(&root).items.len(), 2);
    }

    // A show opened as `VLPL…` has episode rows but no header; the `MPSP` page has one (#294).
    #[test]
    fn a_headerless_podcast_playlist_points_at_its_show_page() {
        let row = json!({ "musicResponsiveListItemRenderer": { "overlay": { "musicItemThumbnailOverlayRenderer": {
            "content": { "musicPlayButtonRenderer": { "playNavigationEndpoint": { "watchEndpoint": {
                "videoId": "kNmVirXA1po",
                "watchEndpointMusicSupportedConfigs": { "watchEndpointMusicConfig": {
                    "musicVideoType": "MUSIC_VIDEO_TYPE_PODCAST_EPISODE" } } } } } } } } } });
        let bare = json!({ "contents": { "musicPlaylistShelfRenderer": { "contents": [row] } } });
        assert_eq!(podcast_show_id("VLPLabc", &bare).as_deref(), Some("MPSPPLabc"));
        assert_eq!(podcast_show_id("MPSPPLabc", &bare), None, "already the show page");

        let mut headed = bare.clone();
        headed["header"] = json!({ "musicResponsiveHeaderRenderer": { "title": { "runs": [{ "text": "Show" }] } } });
        assert_eq!(podcast_show_id("VLPLabc", &headed), None);

        let music = json!({ "contents": { "musicPlaylistShelfRenderer": { "contents": [] } } });
        assert_eq!(podcast_show_id("VLPLabc", &music), None, "an ordinary headerless list");
    }

    // The home feed's Podcasts chip returns carousels of the same episode rows, which name their
    // show in `secondTitle`. Before #286 they parsed to nothing and every shelf was dropped.
    #[test]
    fn parses_podcast_episodes_on_the_home_feed() {
        let root = json!({ "musicCarouselShelfRenderer": {
            "header": { "musicCarouselShelfBasicHeaderRenderer": { "title": { "runs": [{ "text": "Business" }] } } },
            "contents": [{ "musicMultiRowListItemRenderer": {
                "thumbnail": { "musicThumbnailRenderer": { "thumbnail": { "thumbnails": [{ "url": "https://i.ytimg.com/vi/abc/hq720.jpg" }] } } },
                "onTap": { "watchEndpoint": { "videoId": "abc" } },
                "title": { "runs": [{ "text": "Episode 12" }] },
                "secondTitle": { "runs": [{ "text": "The Show", "navigationEndpoint": { "browseEndpoint": { "browseId": "MPSPPLxyz" } } }] }
            } }]
        } });
        let home = parse_home(&root);
        let card = &home.sections[0].items[0];
        assert_eq!(
            (card.kind, card.id.as_str(), card.title.as_str()),
            ("song", "abc", "Episode 12")
        );
        assert_eq!(card.subtitle.as_deref(), Some("The Show"));
    }

    #[test]
    fn parses_moods_grid() {
        let tile = |text: &str, color: u64, params: &str| {
            json!({ "musicNavigationButtonRenderer": {
                "buttonText": { "runs": [{ "text": text }] },
                "solid": { "leftStripeColor": color },
                "clickCommand": { "browseEndpoint": {
                    "browseId": "FEmusic_moods_and_genres_category", "params": params
                } }
            } })
        };
        let root = json!({ "contents": { "sectionListRenderer": { "contents": [
            { "gridRenderer": {
                "header": { "gridHeaderRenderer": { "title": { "runs": [{ "text": "Moods & moments" }] } } },
                "items": [tile("Chill", 4288988671, "P_CHILL"), tile("Gaming", 4284506208, "P_GAME")]
            } },
            { "gridRenderer": {
                "header": { "gridHeaderRenderer": { "title": { "runs": [{ "text": "Genres" }] } } },
                // No colour → dropped rather than drawn in a guessed one.
                "items": [tile("Jazz", 4288988671, "P_JAZZ"), json!({ "musicNavigationButtonRenderer": {
                    "buttonText": { "runs": [{ "text": "Bare" }] },
                    "clickCommand": { "browseEndpoint": { "params": "P_BARE" } }
                } })]
            } }
        ] } } });
        let s = parse_moods(&root);
        assert_eq!(s.len(), 2);
        assert_eq!(s[0].title, "Moods & moments");
        assert_eq!(
            (
                s[0].items[0].title.as_str(),
                s[0].items[0].params.as_str(),
                s[0].items[0].color.as_str()
            ),
            ("Chill", "P_CHILL", "#a4c5ff")
        );
        assert_eq!(s[0].items[1].color, "#606060");
        assert_eq!(s[1].items.len(), 1);
        assert_eq!(s[1].items[0].title, "Jazz");
    }

    /// A WEB search with the Live filter (query "music", 2026-11-06, trimmed to four rows): two
    /// official artist channels, two of the re-upload channels that make up the rest.
    #[test]
    fn live_search_keeps_the_on_air_rows_and_flags_official_artists() {
        let root: Value =
            serde_json::from_str(include_str!("../../tests/fixtures/search_web_live_now.json"))
                .unwrap();
        let live = parse_live_search(&root);
        assert_eq!(live.len(), 4);
        let official: Vec<_> =
            live.iter().filter(|l| l.official).map(|l| l.item.subtitle.as_deref()).collect();
        assert_eq!(official, [Some("Cafe Music BGM channel"), Some("Lofi Girl")]);
        let lofi = live.iter().find(|l| l.item.subtitle.as_deref() == Some("Lofi Girl")).unwrap();
        assert_eq!(lofi.watching, 522);
        assert_eq!(lofi.item.kind, "song");
        assert!(lofi.item.thumbnail.as_deref().unwrap().contains("/vi/0sfDth4lMLc/"));
        assert!(lofi.item.artist_runs[0].id.as_deref().unwrap().starts_with("UC"));
        // Thousands separators are not digits of their own.
        assert!(live.iter().any(|l| l.watching == 1822));
    }
}
