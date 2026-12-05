//! The engine's playback and queue state as the window sees it, kept current from the same events
//! the web UI listens to. Each is its own entity, so a position tick re-renders the player bar and
//! leaves the queue alone.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Instant;

use innertube::SongItem;
use limusic_core::lyrics::Lyrics;
use serde_json::Value;

pub struct Playback {
    pub now: Option<SongItem>,
    /// A broadcast on air: no length, nothing to seek.
    pub live: bool,
    pub playing: bool,
    pub position: f64,
    /// When `position` was heard, so the lyrics can run a clock of their own between ticks.
    pub position_at: Instant,
    pub duration: f64,
    pub volume: i64,
    /// Tempo (`playback-params`): the song moves this many seconds a second.
    pub speed: f64,
    /// The last `playback-error`, until the next track starts.
    pub error: Option<String>,
}

impl Default for Playback {
    fn default() -> Self {
        Playback {
            now: None,
            live: false,
            playing: false,
            position: 0.,
            position_at: Instant::now(),
            duration: 0.,
            volume: 100,
            speed: 1.,
            error: None,
        }
    }
}

impl Playback {
    /// Fold in a UI event. Whether anything changed.
    pub fn apply(&mut self, event: &str, v: &Value) -> bool {
        match event {
            "position" => {
                self.position = v["position"].as_f64().unwrap_or(0.);
                self.position_at = Instant::now();
            }
            "duration" => self.duration = v["duration"].as_f64().unwrap_or(0.),
            "playback-state" => {
                // Rebase on a pause or resume: the clock runs from here, not from the last tick.
                self.position = self.song_secs();
                self.position_at = Instant::now();
                self.playing = v.as_str() == Some("playing");
            }
            "volume" => self.volume = v.as_i64().unwrap_or(self.volume),
            "playback-params" => self.speed = v["speed"].as_f64().unwrap_or(1.),
            "now-playing" => {
                self.now = now_playing(v);
                self.live = v["live"].as_bool() == Some(true);
                self.error = None;
            }
            "playback-error" => self.error = v["message"].as_str().map(str::to_owned),
            "rating" => {
                let Some(now) = self.now.as_mut().filter(|n| v["videoId"] == n.video_id.as_str())
                else {
                    return false;
                };
                now.rating = serde_json::from_value(v["rating"].clone()).ok();
            }
            _ => return false,
        }
        true
    }

    /// From `AppState::playback_snapshot`, for the state before the window was listening.
    pub fn from_snapshot(v: &Value) -> Self {
        Playback {
            now: now_playing(&v["now"]),
            live: v["now"]["live"].as_bool() == Some(true),
            playing: v["paused"].as_bool() == Some(false),
            position: v["position"].as_f64().unwrap_or(0.),
            duration: v["duration"].as_f64().unwrap_or(0.),
            volume: v["volume"].as_i64().unwrap_or(100),
            speed: v["speed"].as_f64().unwrap_or(1.),
            ..Default::default()
        }
    }

    /// Where the song is now, in song seconds: mpv's position arrives about four times a second,
    /// and a word sweep has to move every frame.
    pub fn song_secs(&self) -> f64 {
        if !self.playing {
            return self.position;
        }
        self.position + self.position_at.elapsed().as_secs_f64() * self.speed
    }
}

/// The track in a `now-playing` payload (`AppState::now_playing_json`, camelCase, unlike a queue
/// row, which is a serialized `SongItem`).
fn now_playing(v: &Value) -> Option<SongItem> {
    let text = |k: &str| v[k].as_str().map(str::to_owned);
    Some(SongItem {
        video_id: text("videoId")?,
        title: text("title").unwrap_or_default(),
        artists: text("artists").unwrap_or_default(),
        artist_id: text("artistId"),
        album: text("album"),
        thumbnail: text("thumbnail"),
        duration: text("duration"),
        rating: serde_json::from_value(v["rating"].clone()).ok(),
        is_video: v["isVideo"].as_bool() == Some(true),
        ..Default::default()
    })
}

#[derive(Default)]
pub struct Queue {
    pub items: Vec<SongItem>,
    pub current: usize,
    pub shuffle: bool,
    /// Shuffle is dynamic: it keeps adding songs like the playing ones.
    pub dynamic: bool,
    /// "off" | "all" | "one"
    pub repeat: String,
    /// The playlist, album or radio the queue was started from ("Playing from").
    pub source_name: Option<String>,
    /// The panel's Autoplay switch, as the engine last said.
    pub autoplay: bool,
    /// The title "Back to" names while the queue a song click replaced can still come back.
    pub prev_track: Option<String>,
}

impl Queue {
    pub fn apply(&mut self, event: &str, v: &Value) -> bool {
        match event {
            // `queue-changed` carries every row, `queue-index` only what moved (`emit_queue`).
            "queue-changed" | "queue-index" => {
                if let Some(items) = v.get("items") {
                    self.items = serde_json::from_value(items.clone()).unwrap_or_default();
                }
                self.header(v);
                // The playing row, so a backfilled duration or artist reaches the panel.
                if let Some(row) =
                    v.get("current").and_then(|r| serde_json::from_value(r.clone()).ok())
                {
                    if let Some(slot) = self.items.get_mut(self.current) {
                        *slot = row;
                    }
                }
            }
            "queue-appended" => {
                let rows: Vec<SongItem> =
                    serde_json::from_value(v["items"].clone()).unwrap_or_default();
                self.items.extend(rows);
                self.current = v["currentIndex"].as_u64().map_or(self.current, |i| i as usize);
            }
            _ => return false,
        }
        true
    }

    fn header(&mut self, v: &Value) {
        self.current = v["currentIndex"].as_u64().map_or(self.current, |i| i as usize);
        self.shuffle = v["shuffle"].as_bool().unwrap_or(self.shuffle);
        self.dynamic = v["dynamic"].as_bool().unwrap_or(self.dynamic);
        if let Some(r) = v["repeat"].as_str() {
            self.repeat = r.to_owned();
        }
        if v.get("sourceName").is_some() {
            self.source_name =
                v["sourceName"].as_str().filter(|s| !s.is_empty()).map(str::to_owned);
        }
        self.autoplay = v["autoplay"].as_bool().unwrap_or(self.autoplay);
        if v.get("prevTrack").is_some() {
            self.prev_track = v["prevTrack"].as_str().filter(|s| !s.is_empty()).map(str::to_owned);
        }
    }

    /// Upcoming rows added by hand (Play next, Add to queue): what Clear queue takes out.
    pub fn queued(&self) -> usize {
        let upcoming = self.items.get(self.current + 1..).unwrap_or_default();
        upcoming.iter().filter(|r| r.queued || r.queued_end).count()
    }

    /// Where autoplay's rows start (`queueView` in the web UI): the first upcoming row it added,
    /// and everything after it, so a row dragged in among its tracks is drawn where it will play.
    pub fn autoplay_from(&self) -> Option<usize> {
        (self.current + 1..self.items.len()).find(|&i| self.items[i].autoplay)
    }

    /// What plays before the queue ends or autoplay takes over: how many tracks, how many seconds.
    pub fn left(&self) -> (usize, f64) {
        let end = self.autoplay_from().unwrap_or(self.items.len());
        let rows = self.items.get(self.current + 1..end).unwrap_or_default();
        (rows.len(), rows.iter().filter_map(|r| r.duration.as_deref().and_then(clock_secs)).sum())
    }

    /// From `AppState::queue_snapshot`.
    pub fn from_snapshot(v: &Value) -> Self {
        let mut q = Queue {
            items: serde_json::from_value(v["items"].clone()).unwrap_or_default(),
            repeat: "off".into(),
            ..Default::default()
        };
        q.header(v);
        q
    }
}

/// "3:45" or "1:02:03" in seconds (`clockSecs` in the web UI); None for anything else.
pub fn clock_secs(s: &str) -> Option<f64> {
    let parts: Vec<&str> = s.split(':').collect();
    let ok = (2..=3).contains(&parts.len())
        && parts.iter().all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
        && parts[1..].iter().all(|p| p.len() <= 2);
    ok.then(|| parts.iter().fold(0., |acc, p| acc * 60. + p.parse::<f64>().unwrap_or(0.)))
}

/// What a set of lyrics turned out to be (`lyricsKind` in lyricsSources.ts): the source picker
/// names it with `KIND_LABEL` and colours it with `KIND_CLASS`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Words,
    Synced,
    Plain,
    Instrumental,
}

impl Kind {
    pub fn of(ly: &Lyrics) -> Self {
        if ly.instrumental {
            Kind::Instrumental
        } else if !ly.synced {
            Kind::Plain
        } else if ly.lines.iter().any(|l| l.words.as_ref().is_some_and(|w| !w.is_empty())) {
            Kind::Words
        } else {
            Kind::Synced
        }
    }
}

/// One provider's answer for the song, as the source picker's rows badge it (`results` in
/// LyricsSourcePicker.svelte).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Answer {
    /// On its way: the row shows the spinner it shows for a pick.
    Asking,
    /// What the provider has for this song.
    Kind(Kind),
    /// It answered with nothing (or couldn't be reached): the row shows no pill.
    None,
}

/// The playing song's lyrics, one fetch per song, shared by the lyrics view and the line under the
/// now-playing cover (`nowlyrics.svelte.ts`).
#[derive(Default)]
pub struct NowLyrics {
    /// The song these are for, or are being fetched for.
    pub id: String,
    pub loading: bool,
    /// `None`: none found (or the fetch failed).
    pub lyrics: Option<Arc<Lyrics>>,
    /// The source picker's row being stored: a provider id, or `"auto"`. Its rows do nothing
    /// while one is on its way (`busy` in LyricsSourcePicker.svelte).
    pub choosing: Option<String>,
    /// Each provider's answer for this song, asked once when the source picker opens, so the
    /// rows carry a kind and reopening is instant. Emptied when the song moves on.
    pub answers: BTreeMap<&'static str, Answer>,
}

impl NowLyrics {
    /// Lyrics for `song`, unless they are here or on their way.
    pub fn want(
        &mut self,
        state: &Arc<limusic_core::state::AppState>,
        song: &SongItem,
        cx: &mut gpui::Context<Self>,
    ) {
        if self.id == song.video_id {
            return;
        }
        self.id = song.video_id.clone();
        self.loading = true;
        self.lyrics = None;
        self.choosing = None;
        self.answers.clear();
        cx.notify();
        self.fetch(state, song, cx);
    }

    /// Every provider's answer for this song, asked once per song and provider when the source
    /// picker opens (`refresh` in LyricsSourcePicker.svelte). The lyrics on screen are their
    /// provider's answer already; a provider switched off in Settings isn't asked, as there.
    pub fn probe(
        &mut self,
        state: &Arc<limusic_core::state::AppState>,
        song: &SongItem,
        cx: &mut gpui::Context<Self>,
    ) {
        if self.id != song.video_id {
            return;
        }
        if let Some(ly) = self.lyrics.as_deref() {
            if let Some(&p) = limusic_core::lyrics::PROVIDERS.iter().find(|p| ly.provider == **p) {
                self.answers.entry(p).or_insert(Answer::Kind(Kind::of(ly)));
            }
        }
        let mut asked = Vec::new();
        for p in limusic_core::lyrics::providers(state) {
            if !p.on || self.answers.contains_key(p.id) {
                continue;
            }
            self.answers.insert(p.id, Answer::Asking);
            asked.push(p.id);
        }
        if asked.is_empty() {
            return;
        }
        cx.notify();
        for provider in asked {
            let req = Self::request(song);
            let id = req.video_id.clone();
            let st = state.clone();
            let job = limusic_core::rt::spawn(async move {
                limusic_core::lyrics::get_lyrics(&st, req, Some(provider.to_owned())).await
            });
            cx.spawn(async move |this, cx| {
                let kind = job.await.ok().and_then(Result::ok).flatten().map(|l| Kind::of(&l));
                let _ = this.update(cx, |this, cx| {
                    // The song moved on, and its answers went with it.
                    if this.id != id {
                        return;
                    }
                    this.answers.insert(provider, kind.map_or(Answer::None, Answer::Kind));
                    cx.notify();
                });
            })
            .detach();
        }
    }

    /// The timing nudge the footer's stepper just made, applied at once: every view reads it off
    /// the lyrics it draws. `set_offset` stores it (and pins it) behind this.
    pub fn set_offset(&mut self, offset_ms: i64, cx: &mut gpui::Context<Self>) {
        let Some(ly) = self.lyrics.as_mut() else { return };
        let ly = Arc::make_mut(ly);
        ly.offset_ms = offset_ms;
        ly.pinned = true;
        cx.notify();
    }

    /// The source picker's choice (`choose_source`): a provider id, or `None` for Automatic. A
    /// pick lands as soon as the engine answers; a miss leaves what was on screen, and an
    /// Automatic that finds nothing leaves nothing.
    pub fn choose(
        &mut self,
        state: &Arc<limusic_core::state::AppState>,
        song: &SongItem,
        source: Option<String>,
        cx: &mut gpui::Context<Self>,
    ) {
        if self.choosing.is_some() {
            return;
        }
        self.choosing = Some(source.clone().unwrap_or_else(|| "auto".to_owned()));
        cx.notify();
        let req = Self::request(song);
        let id = req.video_id.clone();
        let auto = source.is_none();
        let picked = source
            .as_deref()
            .and_then(|s| limusic_core::lyrics::PROVIDERS.iter().copied().find(|p| *p == s));
        let st = state.clone();
        let job = limusic_core::rt::spawn(async move {
            limusic_core::lyrics::choose_source(&st, req, source).await
        });
        cx.spawn(async move |this, cx| {
            let got = job.await.ok().flatten();
            let kind = got.as_ref().map(Kind::of);
            let _ = this.update(cx, |this, cx| {
                if this.id != id {
                    return;
                }
                this.choosing = None;
                if let (Some(provider), Some(kind)) = (picked, kind) {
                    this.answers.insert(provider, Answer::Kind(kind));
                }
                match got {
                    Some(l) => this.lyrics = Some(Arc::new(l)),
                    None if auto => this.lyrics = None,
                    None => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The cache brought this song's lyrics up to date (`lyrics-updated`): swap them in where they
    /// are, with no loading state.
    pub fn refresh(
        &mut self,
        state: &Arc<limusic_core::state::AppState>,
        song: &SongItem,
        cx: &mut gpui::Context<Self>,
    ) {
        if self.id == song.video_id && !self.loading {
            self.fetch(state, song, cx);
        }
    }

    /// What the engine is asked for this song, by a fetch and by the source picker alike.
    fn request(song: &SongItem) -> limusic_core::lyrics::LyricsRequest {
        limusic_core::lyrics::LyricsRequest {
            video_id: song.video_id.clone(),
            title: song.title.clone(),
            artists: song.artists.clone(),
            // From now-playing, not the queue row: on a gapless advance the queue event lands
            // after this one, and the previous song's album makes the providers miss.
            album: song.album.clone(),
            // The track's own length, not mpv's, which still holds the previous track's.
            duration: song.duration.as_deref().and_then(clock_secs),
            searched: false,
        }
    }

    fn fetch(
        &mut self,
        state: &Arc<limusic_core::state::AppState>,
        song: &SongItem,
        cx: &mut gpui::Context<Self>,
    ) {
        let req = Self::request(song);
        let id = req.video_id.clone();
        let st = state.clone();
        let job = limusic_core::rt::spawn(async move {
            limusic_core::lyrics::get_lyrics(&st, req, None).await
        });
        cx.spawn(async move |this, cx| {
            let got = job.await.ok().and_then(Result::ok).flatten();
            let _ = this.update(cx, |this, cx| {
                // The song moved on while this was fetched.
                if this.id != id {
                    return;
                }
                this.loading = false;
                this.lyrics = got.map(Arc::new);
                cx.notify();
            });
        })
        .detach();
    }
}

/// The account's library, shared by the sidebar's playlists and the Library page
/// (`library` in player.svelte.ts). The playlists and the albums-and-artists are two loads with
/// their own errors, so one failing never wipes the other.
#[derive(Default)]
pub struct Library {
    /// On Repeat, this machine's playlists, then the account's (Liked Music among them).
    pub playlists: Vec<innertube::BrowseItem>,
    pub albums: Vec<innertube::BrowseItem>,
    pub artists: Vec<innertube::BrowseItem>,
    pub loading: bool,
    pub loaded: bool,
    /// Why the account's half of the playlists isn't here (`library.error`). What this machine
    /// keeps stays on screen beside it.
    pub error: Option<String>,
    pub extras_loading: bool,
    pub extras_loaded: bool,
    /// Why the albums and artists aren't fresh (`library.extrasError`). The last lists that
    /// arrived stay on screen.
    pub extras_error: Option<String>,
}

impl Library {
    /// One song went into a playlist in this list: move its count (`bumpLibraryTrackCount`), which
    /// the sidebar and the Library cards both read. A playlist of this machine is counted again
    /// from the database; YouTube writes its count in the UI's language, so only the number in it
    /// moves and the words stay. Answers whether the list held that playlist.
    pub fn bump_track_count(
        &mut self,
        state: &Arc<limusic_core::state::AppState>,
        id: &str,
    ) -> bool {
        let Some(item) = self.playlists.iter_mut().find(|p| p.id == id) else { return false };
        if let Some(n) = id
            .strip_prefix(limusic_core::state::LOCAL_PLAYLIST_PREFIX)
            .and_then(|n| n.parse::<i64>().ok())
        {
            if let Some(p) = state.db.local_playlist(n) {
                *item = limusic_core::pages::local_playlist_card(state, &p);
            }
            return true;
        }
        if let Some(next) = item.subtitle.as_deref().and_then(one_more_track) {
            item.subtitle = Some(next);
        }
        true
    }

    pub fn load(
        &mut self,
        state: &Arc<limusic_core::state::AppState>,
        cx: &mut gpui::Context<Self>,
    ) {
        if self.loading {
            return;
        }
        self.loading = true;
        self.error = None;
        cx.notify();
        let st = state.clone();
        let job_st = st.clone();
        let job = limusic_core::rt::spawn(async move {
            match limusic_core::pages::library(&job_st).await {
                Ok(playlists) => Ok(playlists),
                Err(e) => Err((e, local_playlists(&job_st))),
            }
        });
        cx.spawn(async move |this, cx| {
            let got = job.await.unwrap_or_else(|e| Err((e.to_string(), local_playlists(&st))));
            let _ = this.update(cx, |this, cx| {
                this.loading = false;
                this.apply_playlists(got);
                cx.notify();
            });
        })
        .detach();
    }

    /// Saved albums and artists, a load of their own so a failure here leaves the playlists (and
    /// the other way round) alone (`loadLibraryExtras`).
    pub fn load_extras(
        &mut self,
        state: &Arc<limusic_core::state::AppState>,
        cx: &mut gpui::Context<Self>,
    ) {
        if self.extras_loading {
            return;
        }
        self.extras_loading = true;
        self.extras_error = None;
        cx.notify();
        let st = state.clone();
        let job = limusic_core::rt::spawn(async move {
            let client = limusic_core::pages::metadata_client(&st)?;
            // Signed out there is no album or artist list to ask for.
            if !st.it.is_logged_in() {
                return Ok::<_, String>((Vec::new(), Vec::new()));
            }
            // Both asked at once and both replaced or both kept, as the web's `Promise.all`.
            let (albums, artists) =
                tokio::join!(st.it.library_albums(client), st.it.library_artists(client),);
            Ok((albums.map_err(|e| e.to_string())?, artists.map_err(|e| e.to_string())?))
        });
        cx.spawn(async move |this, cx| {
            let got = job.await.unwrap_or_else(|e| Err(e.to_string()));
            let _ = this.update(cx, |this, cx| {
                this.extras_loading = false;
                this.apply_extras(got);
                cx.notify();
            });
        })
        .detach();
    }

    /// What a playlists refresh leaves: new playlists replace the old, and a failure keeps the
    /// account's half as it was with the playlists on this machine back in their place
    /// (`loadLibrary` and `refreshLocalPlaylists`).
    fn apply_playlists(
        &mut self,
        got: Result<Vec<innertube::BrowseItem>, (String, Vec<innertube::BrowseItem>)>,
    ) {
        match got {
            Ok(playlists) => {
                self.playlists = playlists;
                self.loaded = true;
                self.error = None;
            }
            Err((e, local)) => {
                self.playlists = with_local(local, std::mem::take(&mut self.playlists));
                self.error = Some(e);
            }
        }
    }

    /// What an albums-and-artists refresh leaves: a success replaces both, a failure keeps the
    /// last ones that arrived and carries its own error (`loadLibraryExtras`).
    fn apply_extras(
        &mut self,
        got: Result<(Vec<innertube::BrowseItem>, Vec<innertube::BrowseItem>), String>,
    ) {
        match got {
            Ok((albums, artists)) => {
                (self.albums, self.artists) = (albums, artists);
                self.extras_loaded = true;
                self.extras_error = None;
            }
            Err(e) => self.extras_error = Some(e),
        }
    }
}

/// The playlists kept on this machine, straight from SQLite: no network, so a library load that
/// failed still has something real to show (`refreshLocalPlaylists`).
fn local_playlists(state: &Arc<limusic_core::state::AppState>) -> Vec<innertube::BrowseItem> {
    state
        .db
        .local_playlists()
        .iter()
        .map(|p| limusic_core::pages::local_playlist_card(state, p))
        .collect()
}

/// A failed refresh's playlists: the ones on this machine where they belong (after On Repeat,
/// ahead of the account's), and the account's as they were.
fn with_local(
    local: Vec<innertube::BrowseItem>,
    shown: Vec<innertube::BrowseItem>,
) -> Vec<innertube::BrowseItem> {
    let mut rest: Vec<innertube::BrowseItem> =
        shown.into_iter().filter(|i| !limusic_core::state::is_local_playlist(&i.id)).collect();
    let at = usize::from(rest.first().is_some_and(|i| i.id == limusic_core::state::ON_REPEAT_ID));
    rest.splice(at..at, local);
    rest
}

/// A card subtitle with the last number in it one higher: "6 tracks" -> "7 tracks". The number
/// can carry thousands separators ("1,234 tracks"), and English's singular follows the new count.
/// None when the subtitle has no number to read.
fn one_more_track(text: &str) -> Option<String> {
    let end = text.rfind(|c: char| c.is_ascii_digit())? + 1;
    let start = text[..end]
        .char_indices()
        .rev()
        .take_while(|&(_, c)| c.is_ascii_digit() || matches!(c, ',' | '.' | ' '))
        .last()
        .map(|(i, _)| i)
        .unwrap_or(0);
    let span = &text[start..end];
    let digits: String = span.chars().filter(|c| c.is_ascii_digit()).collect();
    let n = digits.parse::<u64>().ok()? + 1;
    let start = start + (span.len() - span.trim_start().len());
    let tail = &text[end..];
    let mut out = format!("{}{}{}", &text[..start], grouped(n), tail);
    if tail == " track" && n != 1 {
        out.push('s');
    } else if tail == " tracks" && n == 1 {
        out.pop();
    }
    Some(out)
}

/// A count the way `toLocaleString` writes it: 1234 -> "1,234".
fn grouped(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn queue_follows_changed_index_and_appended() {
        let row = |id: &str| json!({ "video_id": id, "title": id, "artists": "a" });
        let mut q = Queue::default();
        assert!(q.apply(
            "queue-changed",
            &json!({ "items": [row("a"), row("b")], "currentIndex": 0, "shuffle": false, "repeat": "all" })
        ));
        assert_eq!((q.items.len(), q.current, q.repeat.as_str()), (2, 0, "all"));
        q.apply("queue-index", &json!({ "currentIndex": 1, "current": row("B") }));
        assert_eq!((q.current, q.items[1].video_id.as_str()), (1, "B"));
        q.apply("queue-appended", &json!({ "items": [row("c")], "len": 3, "currentIndex": 1 }));
        assert_eq!(q.items.len(), 3);
        assert!(!q.apply("position", &json!({ "position": 1.0 })));
    }

    #[test]
    fn autoplay_rows_and_what_is_left() {
        let row = |id: &str, d: &str, auto: bool| json!({ "video_id": id, "title": id, "artists": "a", "duration": d, "autoplay": auto });
        let mut q = Queue::default();
        q.apply(
            "queue-changed",
            &json!({ "items": [row("a", "1:00", false), row("b", "2:30", false), row("c", "x", false),
                               row("d", "3:00", true), row("e", "1:00", false)],
                     "currentIndex": 0, "sourceName": "Mix" }),
        );
        assert_eq!(q.autoplay_from(), Some(3));
        assert_eq!(q.left(), (2, 150.));
        assert_eq!(q.source_name.as_deref(), Some("Mix"));
        assert_eq!(clock_secs("1:02:03"), Some(3723.));
        assert_eq!(clock_secs("3:5"), Some(185.));
        assert_eq!(clock_secs("abc"), None);
        assert_eq!(clock_secs("1:234"), None);
    }

    #[test]
    fn track_count_moves_by_one() {
        assert_eq!(one_more_track("6 tracks").as_deref(), Some("7 tracks"));
        assert_eq!(one_more_track("0 tracks").as_deref(), Some("1 track"));
        assert_eq!(one_more_track("1 track").as_deref(), Some("2 tracks"));
        assert_eq!(one_more_track("1,234 tracks").as_deref(), Some("1,235 tracks"));
        assert_eq!(one_more_track("999 tracks").as_deref(), Some("1,000 tracks"));
        assert_eq!(one_more_track("12 композицій").as_deref(), Some("13 композицій"));
        assert_eq!(one_more_track("nothing to count"), None);
        assert_eq!(grouped(1234567), "1,234,567");
    }

    #[test]
    fn playback_reads_events_and_snapshot() {
        let mut p = Playback::from_snapshot(&json!({
            "now": { "videoId": "x", "title": "t", "artists": "a" },
            "paused": false, "position": 3.0, "duration": 200.0, "volume": 40
        }));
        assert!(p.playing && p.volume == 40 && p.now.is_some());
        p.apply("playback-state", &json!("paused"));
        assert!(!p.playing);
        p.apply("now-playing", &Value::Null);
        assert!(p.now.is_none());
    }

    fn card(id: &str) -> innertube::BrowseItem {
        innertube::BrowseItem {
            kind: "playlist",
            id: id.into(),
            title: id.into(),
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

    fn ids(items: &[innertube::BrowseItem]) -> Vec<String> {
        items.iter().map(|i| i.id.clone()).collect()
    }

    #[test]
    fn a_failed_library_load_keeps_the_account_half_and_refreshes_the_local_one() {
        let on_repeat = limusic_core::state::ON_REPEAT_ID;
        let local = |n: &str| format!("{}{n}", limusic_core::state::LOCAL_PLAYLIST_PREFIX);
        let mut lib = Library {
            playlists: vec![card(on_repeat), card(&local("1")), card("VLliked")],
            loaded: true,
            ..Default::default()
        };
        lib.apply_playlists(Err(("offline".into(), vec![card(&local("2"))])));
        let want = vec![on_repeat.to_string(), local("2"), "VLliked".to_string()];
        assert_eq!(ids(&lib.playlists), want);
        assert_eq!(lib.error.as_deref(), Some("offline"));
        assert!(lib.loaded && !lib.loading);
    }

    #[test]
    fn a_failed_first_library_load_still_has_the_local_playlists() {
        let local = format!("{}1", limusic_core::state::LOCAL_PLAYLIST_PREFIX);
        let mut lib = Library::default();
        lib.apply_playlists(Err(("offline".into(), vec![card(&local)])));
        assert_eq!(ids(&lib.playlists), [local]);
        assert!(!lib.loaded);
    }

    #[test]
    fn a_library_load_that_lands_replaces_everything_and_clears_the_error() {
        let mut lib = Library {
            playlists: vec![card("VLold")],
            error: Some("offline".into()),
            ..Default::default()
        };
        lib.apply_playlists(Ok(vec![card("VLnew")]));
        assert_eq!(ids(&lib.playlists), ["VLnew"]);
        assert!(lib.loaded && lib.error.is_none());
    }

    #[test]
    fn a_failed_extras_load_keeps_the_albums_and_artists_it_had() {
        let mut lib = Library::default();
        lib.apply_extras(Ok((vec![card("MPREa")], vec![card("UCb")])));
        assert!(lib.extras_loaded && lib.extras_error.is_none());
        lib.apply_extras(Err("offline".into()));
        assert_eq!(ids(&lib.albums), ["MPREa"]);
        assert_eq!(ids(&lib.artists), ["UCb"]);
        assert_eq!(lib.extras_error.as_deref(), Some("offline"));
        lib.apply_extras(Ok((vec![card("MPREc")], Vec::new())));
        assert_eq!(ids(&lib.albums), ["MPREc"]);
        assert!(lib.artists.is_empty() && lib.extras_error.is_none());
    }
}
