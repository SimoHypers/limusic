//! The engine's playback and queue state as the window sees it, kept current from the same events
//! the web UI listens to. Each is its own entity, so a position tick re-renders the player bar and
//! leaves the queue alone.

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::Arc;
use std::time::Instant;

use innertube::SongItem;
use limusic_core::lyrics::Lyrics;
use limusic_core::state::{is_local_playlist as is_local, Rest, ON_REPEAT_ID};
use serde_json::Value;

use crate::i18n::{t, tf};

/// What the library's own queues are called. English in every language: the engine saves the name
/// with the queue and sends it to linked devices. [`Queue::source_label`] is what the window shows.
pub const YOUR_SONGS: &str = "Your songs";
pub const YOUR_UPLOADS: &str = "Your uploads";
pub const LOCAL_MUSIC: &str = "Local music";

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
    /// Pitch in semitones and the reverb (`playback-params`), for the effects dialog.
    pub semitones: i32,
    pub reverb: player::Reverb,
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
            semitones: 0,
            reverb: player::Reverb::default(),
            error: None,
        }
    }
}

/// mpv's position, about four times a second. The dispatch emits it instead of notifying: a view
/// reading `Playback` in render is drawn again for what it notifies (gpui-fast), so a notify per
/// tick rebuilt every such view, the whole window's root included, four times a second. A view
/// that follows the clock subscribes to this (`on_tick`).
pub struct Tick;

impl gpui::EventEmitter<Tick> for Playback {}

/// The seek bar moves with the song: its clock's step, about ten a second (Material You's wave has
/// a quicker one). Every frame repaints the window, so what else moves slowly while music plays
/// (Home's light) steps on this, not on a clock of its own that asks for frames in between (D199).
pub struct Beat;

impl gpui::EventEmitter<Beat> for Playback {}

/// `f` on each position tick of `pb`, for the life of the view.
pub fn on_tick<V: 'static>(
    pb: &gpui::Entity<Playback>,
    cx: &mut gpui::Context<V>,
    f: impl Fn(&mut V, &mut gpui::Context<V>) + 'static,
) -> gpui::Subscription {
    cx.subscribe(pb, move |this, _, _: &Tick, cx| f(this, cx))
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
            "playback-params" => {
                self.speed = v["speed"].as_f64().unwrap_or(1.);
                self.semitones = v["semitones"].as_i64().unwrap_or(0) as i32;
                self.reverb = serde_json::from_value(v["reverb"].clone()).unwrap_or_default();
            }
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
            semitones: v["semitones"].as_i64().unwrap_or(0) as i32,
            reverb: serde_json::from_value(v["reverb"].clone()).unwrap_or_default(),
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
        album_id: text("albumId"),
        thumbnail: text("thumbnail"),
        duration: text("duration"),
        rating: serde_json::from_value(v["rating"].clone()).ok(),
        is_video: v["isVideo"].as_bool() == Some(true),
        // The player trades shuffle for the speed and adds the skips round play (`episode.rs`).
        is_episode: v["isEpisode"].as_bool() == Some(true),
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
    /// Its id: the sidebar marks the playlist the queue plays from (#646).
    pub source_id: Option<String>,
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
        if v.get("sourceId").is_some() {
            self.source_id = v["sourceId"].as_str().filter(|s| !s.is_empty()).map(str::to_owned);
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

    /// `source_name` in the window's language: a name made here is reworded, a title is not.
    pub fn source_label(&self) -> Option<String> {
        let name = self.source_name.as_deref()?;
        Some(match own_name(name, self.source_id.as_deref()) {
            Some((key, seed)) => tf(key, &[("name", seed)]),
            None => name.to_owned(),
        })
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

/// The playing song's lyrics, one fetch per song, shared by the lyrics view and the line under the
/// now-playing cover (`nowlyrics.svelte.ts`).
#[derive(Default)]
pub struct NowLyrics {
    /// The song these are for, or are being fetched for.
    pub id: String,
    pub loading: bool,
    /// `None`: none found (or the fetch failed).
    pub lyrics: Option<Arc<Lyrics>>,
    /// Where a translation of them is.
    pub translating: Translating,
    /// The one on its way. Dropped with its song, so a song skipped past is never sent.
    job: Option<gpui::Task<()>>,
}

/// A translation of the lyrics on screen ([`limusic_core::lyrics::translate`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Translating {
    /// Not looked at yet: these lyrics just came.
    #[default]
    Unknown,
    /// Nothing left to ask for: on the lines, or none needed.
    Done,
    /// The song could have one, and translating is switched off.
    Off,
    /// The same with it on, but translations are hidden.
    Hidden,
    Working,
    Failed(limusic_core::lyrics::translate::Error),
}

impl NowLyrics {
    /// The playing song's lyrics, as they are.
    pub fn of(id: String, lyrics: Option<Lyrics>) -> Self {
        NowLyrics { id, lyrics: lyrics.map(Arc::new), ..Default::default() }
    }

    /// Whether [`Self::translate`] has anything to do, for a view that shows the lyrics.
    pub fn untranslated(&self, show: bool) -> bool {
        self.lyrics.is_some()
            && match self.translating {
                Translating::Unknown => true,
                Translating::Hidden => show,
                _ => false,
            }
    }

    /// Get the lyrics on screen translated, when they need it and the listener has it on. `show`:
    /// translations are not hidden. `again`: Try again was pressed.
    pub fn translate(
        &mut self,
        state: &Arc<limusic_core::state::AppState>,
        show: bool,
        again: bool,
        cx: &mut gpui::Context<Self>,
    ) {
        use limusic_core::lyrics::translate;
        let Some(ly) = self.lyrics.clone() else { return };
        self.job = None;
        self.translating = if !translate::wanted(&state.db, &self.id, &ly) {
            // Kept from before: on lyrics that came past the cache (a file) it is not on yet.
            self.fill_translation(state);
            Translating::Done
        } else if !translate::on(&state.db) {
            Translating::Off
        } else if !show {
            Translating::Hidden
        } else {
            Translating::Working
        };
        cx.notify();
        if self.translating != Translating::Working {
            return;
        }
        let (st, id) = (state.clone(), self.id.clone());
        self.job = Some(cx.spawn(async move |this, cx| {
            if !again {
                cx.background_executor().timer(std::time::Duration::from_millis(800)).await;
            }
            let engine = st.clone();
            let job =
                limusic_core::rt::spawn(
                    async move { translate::run(&engine, &id, &ly, again).await },
                );
            let got = job.await.unwrap_or(Err(translate::Error::Refused));
            let _ = this.update(cx, |this, cx| {
                this.translating = match got {
                    Ok(()) => {
                        this.fill_translation(&st);
                        Translating::Done
                    }
                    Err(e) => Translating::Failed(e),
                };
                cx.notify();
            });
        }));
    }

    fn fill_translation(&mut self, state: &limusic_core::state::AppState) {
        let Some(ly) = &self.lyrics else { return };
        let mut new = (**ly).clone();
        limusic_core::lyrics::translate::fill(&state.db, &mut new);
        if new.lines != ly.lines {
            self.lyrics = Some(Arc::new(new));
        }
    }

    /// Other lyrics on screen, or none: what was known of the last ones' translation goes.
    fn replace(&mut self, lyrics: Option<Lyrics>) {
        self.loading = false;
        self.lyrics = lyrics.map(Arc::new);
        self.translating = Translating::Unknown;
        self.job = None;
    }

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
        self.replace(None);
        self.loading = true;
        cx.notify();
        self.fetch(state, song, cx);
    }

    /// What the providers are asked about `song`.
    pub fn request(song: &SongItem) -> limusic_core::lyrics::LyricsRequest {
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

    /// Lyrics the source picker chose or nudged for `id`, shown at once. Dropped when the song
    /// has moved on.
    pub fn set(&mut self, id: &str, lyrics: Option<Lyrics>, cx: &mut gpui::Context<Self>) {
        if self.id != id {
            return;
        }
        self.replace(lyrics);
        cx.notify();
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
                this.replace(got);
                cx.notify();
            });
        })
        .detach();
    }
}

/// Liked Music and On Repeat kept out of the sidebar, Library and Home (Settings › Appearance).
pub const HIDE_LIKED_KEY: &str = "native_hide_liked";
pub const HIDE_REPEAT_KEY: &str = "native_hide_on_repeat";
static HIDE_LIKED: AtomicBool = AtomicBool::new(false);
static HIDE_REPEAT: AtomicBool = AtomicBool::new(false);

/// Read once at launch; Settings changes them through [`set_hidden`].
pub fn load_hidden(db: &limusic_core::db::Db) {
    HIDE_LIKED.store(db.get_setting(HIDE_LIKED_KEY).as_deref() == Some("1"), Relaxed);
    HIDE_REPEAT.store(db.get_setting(HIDE_REPEAT_KEY).as_deref() == Some("1"), Relaxed);
}

/// Settings' switch for `key`. The caller notifies the library: every list of it lays out again.
pub fn set_hidden(key: &str, on: bool) {
    let flag = if key == HIDE_LIKED_KEY { &HIDE_LIKED } else { &HIDE_REPEAT };
    flag.store(on, Relaxed);
}

/// Both switches, for a view that keeps a list read under them.
pub fn hiding() -> (bool, bool) {
    (HIDE_LIKED.load(Relaxed), HIDE_REPEAT.load(Relaxed))
}

/// A card the switches keep out of sight. Liked Music by its bare id: a feed card may say `LM`.
pub fn hidden(id: &str) -> bool {
    let (liked, repeat) = hiding();
    (liked && id.strip_prefix("VL").unwrap_or(id) == "LM") || (repeat && id == ON_REPEAT_ID)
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
    /// The artists the account subscribes to (Library ▸ Artists ▸ Subscriptions), loaded with the
    /// albums and artists.
    pub subscriptions: Vec<innertube::BrowseItem>,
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
    /// What was saved on this machine (`limusic_core::saved`), newest first: kept in the lists
    /// above by [`Library::merge_saved`], so every list of the library draws it.
    pub saved: Vec<innertube::BrowseItem>,
    /// Goes up with every change of account: a load that began before it answers for someone else.
    turn: u32,
}

impl Library {
    /// The library of whoever is signed in now, empty until it loads but for `saved`, which belongs
    /// to this machine. What an earlier account still has on its way is dropped when it lands.
    pub fn start_over(&mut self, saved: Vec<innertube::BrowseItem>) {
        *self = Library { saved, turn: self.turn + 1, ..Default::default() };
        self.merge_saved();
    }

    /// The list a card of this kind sits in.
    pub fn list_mut(&mut self, kind: &str) -> &mut Vec<innertube::BrowseItem> {
        match kind {
            "album" => &mut self.albums,
            "artist" => &mut self.artists,
            _ => &mut self.playlists,
        }
    }

    /// Whether this card is in the account's library (`inLibrary`). Albums and artists only answer
    /// once `load_extras` has run.
    pub fn has(&self, item: &innertube::BrowseItem) -> bool {
        let list = match item.kind {
            "album" => &self.albums,
            "artist" => &self.artists,
            _ => &self.playlists,
        };
        list.iter().any(|i| i.id == item.id)
    }

    /// Songs went into or out of a playlist in this list: move its count by `delta`
    /// (`bumpLibraryTrackCount`), which
    /// the sidebar and the Library cards both read. A playlist of this machine is counted again
    /// from the database; YouTube writes its count in the UI's language, so only the number in it
    /// moves and the words stay. Answers whether the list held that playlist.
    pub fn bump_track_count(
        &mut self,
        state: &Arc<limusic_core::state::AppState>,
        id: &str,
        delta: i64,
    ) -> bool {
        let Some(item) = self.playlists.iter_mut().find(|p| p.id == id) else { return false };
        if let Some(n) = id
            .strip_prefix(limusic_core::state::LOCAL_PLAYLIST_PREFIX)
            .and_then(|n| n.parse::<i64>().ok())
        {
            if let Some(p) = state.db.local_playlist(n) {
                *item = relabel(limusic_core::pages::local_playlist_card(state, &p));
            }
            return true;
        }
        if let Some(next) = item.subtitle.as_deref().and_then(|s| track_count_by(s, delta)) {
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
        let turn = self.turn;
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
                if this.turn != turn {
                    return;
                }
                this.loading = false;
                this.apply_playlists(got);
                cx.notify();
            });
        })
        .detach();
    }

    /// The cards saved on this machine in their lists, each once (`mergeSaved`): ahead of the
    /// account's, the playlists after On Repeat and the ones made here.
    pub fn merge_saved(&mut self) {
        let saved = self.saved.clone();
        for kind in ["playlist", "album", "artist"] {
            let list = self.list_mut(kind);
            let fresh: Vec<_> = saved
                .iter()
                .filter(|s| s.kind == kind && !list.iter().any(|i| i.id == s.id))
                .cloned()
                .collect();
            let at = list.iter().take_while(|p| p.id == ON_REPEAT_ID || is_local(&p.id)).count();
            list.splice(at..at, fresh);
        }
    }

    /// A playlist made on the account, before a reload says so: YouTube's library list takes a
    /// few seconds to include a new one. It goes where the account's playlists start.
    pub fn add_made(&mut self, item: innertube::BrowseItem) {
        let at = self.playlists.iter().take_while(|p| p.id == ON_REPEAT_ID || is_local(&p.id));
        self.playlists.insert(at.count(), item);
    }

    /// This machine's playlists read again (a new one, a name, a count), in their place after On
    /// Repeat. One SQLite read, no network.
    pub fn set_local(&mut self, fresh: Vec<innertube::BrowseItem>) {
        self.playlists.retain(|p| !is_local(&p.id));
        let at = usize::from(self.playlists.first().is_some_and(|p| p.id == ON_REPEAT_ID));
        self.playlists.splice(at..at, fresh.into_iter().map(relabel));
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
        let turn = self.turn;
        let st = state.clone();
        let job = limusic_core::rt::spawn(async move {
            let client = limusic_core::pages::metadata_client(&st)?;
            // Signed out there is no album or artist list to ask for.
            if !st.it.is_logged_in() {
                return Ok::<_, String>((Vec::new(), Vec::new(), Vec::new()));
            }
            // All asked at once and all replaced or all kept, as the web's `Promise.all`.
            let (albums, artists, subs) = tokio::join!(
                st.it.library_albums(client),
                st.it.library_artists(client),
                st.it.library_subscriptions(client),
            );
            let err = |e: innertube::transport::Error| e.to_string();
            Ok((albums.map_err(err)?, artists.map_err(err)?, subs.map_err(err)?))
        });
        cx.spawn(async move |this, cx| {
            let got = job.await.unwrap_or_else(|e| Err(e.to_string()));
            let _ = this.update(cx, |this, cx| {
                if this.turn != turn {
                    return;
                }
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
                self.playlists = playlists.into_iter().map(relabel).collect();
                self.loaded = true;
                self.error = None;
            }
            Err((e, local)) => {
                let local = local.into_iter().map(relabel).collect();
                self.playlists = with_local(local, std::mem::take(&mut self.playlists));
                self.error = Some(e);
            }
        }
        self.merge_saved();
    }

    /// What an albums-and-artists refresh leaves: a success replaces both, a failure keeps the
    /// last ones that arrived and carries its own error (`loadLibraryExtras`).
    fn apply_extras(
        &mut self,
        got: Result<
            (Vec<innertube::BrowseItem>, Vec<innertube::BrowseItem>, Vec<innertube::BrowseItem>),
            String,
        >,
    ) {
        match got {
            Ok((albums, artists, subs)) => {
                (self.albums, self.artists, self.subscriptions) = (albums, artists, subs);
                self.extras_loaded = true;
                self.extras_error = None;
            }
            Err(e) => self.extras_error = Some(e),
        }
        self.merge_saved();
    }
}

/// The playlists kept on this machine, straight from SQLite: no network, so a library load that
/// failed still has something real to show (`refreshLocalPlaylists`).
pub fn local_playlists(state: &Arc<limusic_core::state::AppState>) -> Vec<innertube::BrowseItem> {
    state
        .db
        .local_playlists()
        .iter()
        .map(|p| limusic_core::pages::local_playlist_card(state, p))
        .collect()
}

/// The catalog key for a queue name made here (the library's own, or "<song> Radio" and its song).
/// A source with a page of its own carries its title, whatever that says.
fn own_name<'a>(name: &'a str, id: Option<&str>) -> Option<(&'static str, &'a str)> {
    // A radio's id is a YouTube mix, and the radio behind a single song has none.
    if id.is_some_and(|id| !id.starts_with("RD")) {
        return None;
    }
    match name {
        YOUR_SONGS => Some(("library.your_songs", "")),
        YOUR_UPLOADS => Some(("library.your_uploads", "")),
        LOCAL_MUSIC => Some(("library.local_music", "")),
        _ => name.strip_suffix(" Radio").map(|seed| ("artist.radio_of", seed)),
    }
}

/// On Repeat and this machine's playlists in the UI's words. The engine never learns the language,
/// so it names them in English ("On Repeat", "12 songs"); reworded as they come in (`api.ts`'s
/// `relabelLocal`), every list that draws them (sidebar, Library, the pickers) reads them right.
/// Only the engine's own "<n> songs" is reworded, so a card already in the UI's words stays.
pub fn relabel(mut item: innertube::BrowseItem) -> innertube::BrowseItem {
    let local = is_local(&item.id);
    if !local && item.id != ON_REPEAT_ID {
        return item;
    }
    if !local {
        item.title = t("library.on_repeat");
    }
    let count =
        item.subtitle.as_deref().and_then(|s| s.strip_suffix(" songs")?.parse::<u64>().ok());
    if let Some(n) = count {
        let n = n.to_string();
        item.subtitle = Some(match (local, n.as_str()) {
            (true, "1") => t("library.local_playlist_subtitle_one"),
            (true, _) => tf("library.local_playlist_subtitle", &[("count", &n)]),
            (false, "1") => t("library.songs_count_one"),
            (false, _) => tf("library.songs_count", &[("count", &n)]),
        });
    }
    item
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

/// A card subtitle with the last number in it moved by `delta`, never under 0: "6 tracks" -> "7
/// tracks". The number can carry thousands separators ("1,234 tracks"), and English's singular
/// follows the new count. None when the subtitle has no number to read.
fn track_count_by(text: &str, delta: i64) -> Option<String> {
    count_mapped(text, |n| n.saturating_add_signed(delta))
}

/// The track count in a playlist header's subtitle (the web's `subtitleCount`), found the way
/// [`with_subtitle_count`] finds it. YouTube's own number: an upper bound, since it counts rows
/// that never arrive.
pub fn subtitle_count(subtitle: &str) -> Option<u64> {
    let parts: Vec<&str> = subtitle.split(SEP).collect();
    let mut found = None;
    count_mapped(parts[parts.len().saturating_sub(2)], |n| *found.insert(n));
    found
}

/// What the engine is to walk in after the songs a page has: `token` is the page's own, and
/// `subtitle` a playlist header's, which says how long the whole list is.
pub fn rest(token: Option<String>, subtitle: Option<&str>) -> Option<Rest> {
    let total = subtitle.and_then(subtitle_count).unwrap_or(0) as usize;
    token.map(|token| Rest { token, total })
}

/// A playlist header's subtitle with its track count set to `count` (the web's
/// `withSubtitleCount`). The count is found by place, not word, since the text is in the UI's
/// language: the part just before the duration, or the only part ("601 views • 305 tracks • 18+
/// hours", #490). Unchanged when that part has no number.
pub fn with_subtitle_count(subtitle: &str, count: usize) -> String {
    let mut parts: Vec<String> = subtitle.split(SEP).map(str::to_owned).collect();
    let i = parts.len().saturating_sub(2);
    if let Some(part) = count_mapped(&parts[i], |_| count as u64) {
        parts[i] = part;
    }
    parts.join(SEP)
}

/// How YouTube joins a subtitle's parts.
const SEP: &str = " \u{2022} ";

/// `text` with its last number replaced by `f` of it, grouped, and English's "track(s)" agreeing.
fn count_mapped(text: &str, f: impl FnOnce(u64) -> u64) -> Option<String> {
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
    let n = f(digits.parse::<u64>().ok()?);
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
    fn hidden_takes_liked_music_by_its_bare_id() {
        set_hidden(HIDE_LIKED_KEY, true);
        let (vl, bare, repeat) = (hidden("VLLM"), hidden("LM"), hidden(ON_REPEAT_ID));
        set_hidden(HIDE_LIKED_KEY, false);
        assert!(vl && bare && !repeat);
        assert!(!hidden("VLLM") && !hidden("VLPLx"));
    }

    #[test]
    fn made_playlists_land_where_their_kind_starts() {
        let item = |id: &str| innertube::BrowseItem {
            kind: "playlist",
            id: id.into(),
            title: String::new(),
            subtitle: None,
            thumbnail: None,
            duration: None,
            album_id: None,
            artist_runs: Vec::new(),
            play_count: None,
            is_video: false,
            explicit: false,
            is_upload: false,
            avatar: None,
        };
        let ids = |l: &Library| l.playlists.iter().map(|p| p.id.clone()).collect::<Vec<_>>();
        let mut l = Library::default();
        l.playlists = vec![item(ON_REPEAT_ID), item("LOCALPLAYLIST:1"), item("VLa")];
        l.add_made(item("VLnew"));
        assert_eq!(ids(&l), [ON_REPEAT_ID, "LOCALPLAYLIST:1", "VLnew", "VLa"]);
        l.set_local(vec![item("LOCALPLAYLIST:2"), item("LOCALPLAYLIST:1")]);
        assert_eq!(ids(&l), [ON_REPEAT_ID, "LOCALPLAYLIST:2", "LOCALPLAYLIST:1", "VLnew", "VLa"]);
        // Signed out with no On Repeat yet: they go first.
        let mut l = Library::default();
        l.set_local(vec![item("LOCALPLAYLIST:1")]);
        assert_eq!(ids(&l), ["LOCALPLAYLIST:1"]);
    }

    #[test]
    fn the_engines_english_labels_read_in_the_ui_words() {
        let card = |id: &str, title: &str, sub: &str| innertube::BrowseItem {
            kind: "playlist",
            id: id.into(),
            title: title.into(),
            subtitle: Some(sub.into()),
            thumbnail: None,
            duration: None,
            album_id: None,
            artist_runs: Vec::new(),
            play_count: None,
            is_video: false,
            explicit: false,
            is_upload: false,
            avatar: None,
        };
        let sub = |i: innertube::BrowseItem| (i.title, i.subtitle.unwrap_or_default());
        let local = format!("{}3", limusic_core::state::LOCAL_PLAYLIST_PREFIX);
        assert_eq!(sub(relabel(card(&local, "Mine", "12 songs"))).1, "On this device • 12 songs");
        assert_eq!(sub(relabel(card(&local, "Mine", "1 songs"))).1, "On this device • 1 song");
        assert_eq!(
            sub(relabel(card(ON_REPEAT_ID, "x", "1 songs"))),
            ("On Repeat".into(), "1 song".into())
        );
        // A YouTube card and a label already reworded are left as they are.
        assert_eq!(sub(relabel(card("VLx", "Mix", "5 songs"))).1, "5 songs");
        assert_eq!(
            sub(relabel(card(&local, "Mine", "On this device • 2 songs"))).1,
            "On this device • 2 songs"
        );
    }

    #[test]
    fn only_names_made_here_are_reworded() {
        for (name, key) in [
            (YOUR_SONGS, "library.your_songs"),
            (YOUR_UPLOADS, "library.your_uploads"),
            (LOCAL_MUSIC, "library.local_music"),
        ] {
            assert_eq!(own_name(name, None), Some((key, "")));
            // The engine's name and the English string are the same words.
            assert_eq!(crate::i18n::t_en(key), name);
        }
        let radio = Some(("artist.radio_of", "Nova Sky"));
        assert_eq!(own_name("Nova Sky Radio", None), radio);
        assert_eq!(own_name("Nova Sky Radio", Some("RDAMVMx")), radio);
        // Playlists somebody named that way.
        assert_eq!(own_name("Nova Sky Radio", Some("VLPLx")), None);
        assert_eq!(own_name(YOUR_SONGS, Some("PLx")), None);
        assert_eq!(own_name("Mix", None), None);
    }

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
        assert_eq!(q.source_label().as_deref(), Some("Mix"));
        assert_eq!(clock_secs("1:02:03"), Some(3723.));
        assert_eq!(clock_secs("3:5"), Some(185.));
        assert_eq!(clock_secs("abc"), None);
        assert_eq!(clock_secs("1:234"), None);
    }

    #[test]
    fn track_count_moves_by_one() {
        assert_eq!(track_count_by("6 tracks", 1).as_deref(), Some("7 tracks"));
        assert_eq!(track_count_by("0 tracks", 1).as_deref(), Some("1 track"));
        assert_eq!(track_count_by("1 track", 1).as_deref(), Some("2 tracks"));
        assert_eq!(track_count_by("1,234 tracks", 1).as_deref(), Some("1,235 tracks"));
        assert_eq!(track_count_by("999 tracks", 1).as_deref(), Some("1,000 tracks"));
        assert_eq!(track_count_by("12 композицій", 1).as_deref(), Some("13 композицій"));
        assert_eq!(track_count_by("nothing to count", 1), None);
        assert_eq!(track_count_by("7 tracks", -1).as_deref(), Some("6 tracks"));
        assert_eq!(track_count_by("2 tracks", -1).as_deref(), Some("1 track"));
        assert_eq!(track_count_by("1,000 tracks", -1).as_deref(), Some("999 tracks"));
        assert_eq!(track_count_by("0 tracks", -1).as_deref(), Some("0 tracks"));
        assert_eq!(
            with_subtitle_count("190 tracks \u{2022} 9+ hours", 189),
            "189 tracks \u{2022} 9+ hours"
        );
        assert_eq!(
            with_subtitle_count("601 views \u{2022} 2 tracks \u{2022} 7 minutes", 1),
            "601 views \u{2022} 1 track \u{2022} 7 minutes"
        );
        assert_eq!(with_subtitle_count("12 композицій", 11), "11 композицій");
        assert_eq!(with_subtitle_count("Playlist", 3), "Playlist");
        assert_eq!(subtitle_count("190 tracks \u{2022} 9+ hours"), Some(190));
        // #490: the views came first and were offered as the count.
        assert_eq!(
            subtitle_count("601 views \u{2022} 1,305 tracks \u{2022} 18+ hours"),
            Some(1305)
        );
        assert_eq!(subtitle_count("Playlist"), None);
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
            avatar: None,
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
        lib.apply_extras(Ok((vec![card("MPREa")], vec![card("UCb")], Vec::new())));
        assert!(lib.extras_loaded && lib.extras_error.is_none());
        lib.apply_extras(Err("offline".into()));
        assert_eq!(ids(&lib.albums), ["MPREa"]);
        assert_eq!(ids(&lib.artists), ["UCb"]);
        assert_eq!(lib.extras_error.as_deref(), Some("offline"));
        lib.apply_extras(Ok((vec![card("MPREc")], Vec::new(), Vec::new())));
        assert_eq!(ids(&lib.albums), ["MPREc"]);
        assert!(lib.artists.is_empty() && lib.extras_error.is_none());
    }
}
