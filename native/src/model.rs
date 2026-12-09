//! The engine's playback and queue state as the window sees it, kept current from the same events
//! the web UI listens to. Each is its own entity, so a position tick re-renders the player bar and
//! leaves the queue alone.

use std::sync::Arc;
use std::time::Instant;

use innertube::SongItem;
use limusic_core::lyrics::Lyrics;
use limusic_core::state::{is_local_playlist as is_local, ON_REPEAT_ID};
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

/// The playing song's lyrics, one fetch per song, shared by the lyrics view and the line under the
/// now-playing cover (`nowlyrics.svelte.ts`).
#[derive(Default)]
pub struct NowLyrics {
    /// The song these are for, or are being fetched for.
    pub id: String,
    pub loading: bool,
    /// `None`: none found (or the fetch failed).
    pub lyrics: Option<Arc<Lyrics>>,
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
        cx.notify();
        self.fetch(state, song, cx);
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
        let req = limusic_core::lyrics::LyricsRequest {
            video_id: song.video_id.clone(),
            title: song.title.clone(),
            artists: song.artists.clone(),
            // From now-playing, not the queue row: on a gapless advance the queue event lands
            // after this one, and the previous song's album makes the providers miss.
            album: song.album.clone(),
            // The track's own length, not mpv's, which still holds the previous track's.
            duration: song.duration.as_deref().and_then(clock_secs),
            searched: false,
        };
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
/// (`library` in player.svelte.ts).
#[derive(Default)]
pub struct Library {
    /// On Repeat, this machine's playlists, then the account's (Liked Music among them).
    pub playlists: Vec<innertube::BrowseItem>,
    pub albums: Vec<innertube::BrowseItem>,
    pub artists: Vec<innertube::BrowseItem>,
    pub loading: bool,
    pub loaded: bool,
    pub error: Option<String>,
}

impl Library {
    pub fn load(
        &mut self,
        state: &Arc<limusic_core::state::AppState>,
        cx: &mut gpui::Context<Self>,
    ) {
        if self.loading {
            return;
        }
        self.loading = true;
        cx.notify();
        let st = state.clone();
        let job = limusic_core::rt::spawn(async move {
            let client = limusic_core::pages::metadata_client(&st)?;
            // Signed out there is no album or artist list to ask for, only what this machine keeps.
            let signed_in = st.it.is_logged_in();
            let (playlists, albums, artists) = tokio::join!(
                limusic_core::pages::library(&st),
                async {
                    if signed_in {
                        st.it.library_albums(client).await.map_err(|e| e.to_string())
                    } else {
                        Ok(Vec::new())
                    }
                },
                async {
                    if signed_in {
                        st.it.library_artists(client).await.map_err(|e| e.to_string())
                    } else {
                        Ok(Vec::new())
                    }
                },
            );
            Ok::<_, String>((playlists?, albums.unwrap_or_default(), artists.unwrap_or_default()))
        });
        cx.spawn(async move |this, cx| {
            let got = job.await.unwrap_or_else(|e| Err(e.to_string()));
            let _ = this.update(cx, |this, cx| {
                this.loading = false;
                match got {
                    Ok((playlists, albums, artists)) => {
                        (this.playlists, this.albums, this.artists) = (playlists, albums, artists);
                        this.loaded = true;
                        this.error = None;
                    }
                    Err(e) => this.error = Some(e),
                }
                cx.notify();
            });
        })
        .detach();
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
        self.playlists.splice(at..at, fresh);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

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
}
