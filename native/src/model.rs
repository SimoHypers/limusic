//! The engine's playback and queue state as the window sees it, kept current from the same events
//! the web UI listens to. Each is its own entity, so a position tick re-renders the player bar and
//! leaves the queue alone.

use innertube::SongItem;
use serde_json::Value;

#[derive(Default)]
pub struct Playback {
    pub now: Option<SongItem>,
    pub playing: bool,
    pub position: f64,
    pub duration: f64,
    pub volume: i64,
    /// The last `playback-error`, until the next track starts.
    pub error: Option<String>,
}

impl Playback {
    /// Fold in a UI event. Whether anything changed.
    pub fn apply(&mut self, event: &str, v: &Value) -> bool {
        match event {
            "position" => self.position = v["position"].as_f64().unwrap_or(0.),
            "duration" => self.duration = v["duration"].as_f64().unwrap_or(0.),
            "playback-state" => self.playing = v.as_str() == Some("playing"),
            "volume" => self.volume = v.as_i64().unwrap_or(self.volume),
            "now-playing" => {
                self.now = now_playing(v);
                self.error = None;
            }
            "playback-error" => self.error = v["message"].as_str().map(str::to_owned),
            _ => return false,
        }
        true
    }

    /// From `AppState::playback_snapshot`, for the state before the window was listening.
    pub fn from_snapshot(v: &Value) -> Self {
        Playback {
            now: now_playing(&v["now"]),
            playing: v["paused"].as_bool() == Some(false),
            position: v["position"].as_f64().unwrap_or(0.),
            duration: v["duration"].as_f64().unwrap_or(0.),
            volume: v["volume"].as_i64().unwrap_or(100),
            error: None,
        }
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
        ..Default::default()
    })
}

#[derive(Default)]
pub struct Queue {
    pub items: Vec<SongItem>,
    pub current: usize,
    pub shuffle: bool,
    /// "off" | "all" | "one"
    pub repeat: String,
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
        if let Some(r) = v["repeat"].as_str() {
            self.repeat = r.to_owned();
        }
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
