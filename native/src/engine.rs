//! YouTube Music: search, and turning a video id into something mpv can play.
//!
//! Signed out, and one stream client only (VISIONOS), which needs no cipher or PoToken and so no
//! webview. The Tauri app's `orchestrator.rs` has the full fallback chain.

use std::collections::HashMap;

use innertube::{
    find_format, AudioQuality, Clients, InnerTube, Live, Session, SongItem, METADATA_CLIENT,
};

const STREAM_CLIENT: &str = "VISIONOS";
// Same targets as `loudness_gain` in the Tauri app's state.rs.
const TARGET_LUFS: f64 = -7.0;
const MAX_BOOST_DB: f64 = 3.0;

pub struct Stream {
    pub url: String,
    pub headers: HashMap<String, String>,
    pub gain_db: Option<f64>,
}

pub struct Engine {
    it: InnerTube,
    clients: Clients,
}

impl Engine {
    pub fn new() -> Result<Self, String> {
        let it = InnerTube::new(Session::default(), None).map_err(|e| e.to_string())?;
        Ok(Self { it, clients: Clients::bundled() })
    }

    /// YouTube wants a visitor id even signed out. Fetched once, on first use.
    async fn ensure_visitor(&self) {
        if self.it.visitor_data().is_some() {
            return;
        }
        match self.it.fetch_visitor_data().await {
            Ok(v) => self.it.set_visitor_data(Some(v)),
            Err(e) => tracing::warn!(error = %e, "no visitor data"),
        }
    }

    pub async fn search(&self, query: &str) -> Result<Vec<SongItem>, String> {
        self.ensure_visitor().await;
        let client = self.clients.get(METADATA_CLIENT).ok_or("metadata client missing")?;
        let found = self.it.search_songs(client, query, false).await.map_err(|e| e.to_string())?;
        Ok(found.items)
    }

    pub async fn resolve(&self, video_id: &str) -> Result<Stream, String> {
        self.ensure_visitor().await;
        let client = self.clients.get(STREAM_CLIENT).ok_or("stream client missing")?;
        let response =
            self.it.player(client, video_id, None, None, None).await.map_err(|e| e.to_string())?;
        let status = &response.playability_status;
        if !status.is_ok() {
            return Err(status.reason.clone().unwrap_or_else(|| status.status.clone()));
        }
        if response.live() != Live::No {
            return Err("Live streams aren't supported in the native app yet".into());
        }
        let data = response.streaming_data.as_ref().ok_or("No stream for this track")?;
        let format = find_format(data, AudioQuality::High).ok_or("No audio for this track")?;
        let url = format.url.clone().ok_or("This stream needs deciphering, not ported yet")?;
        let loudness = format
            .loudness_db
            .or_else(|| response.player_config.as_ref()?.audio_config.as_ref()?.loudness_db);
        let headers = HashMap::from([("User-Agent".to_owned(), client.user_agent.clone())]);
        Ok(Stream { url, headers, gain_db: loudness_gain(loudness) })
    }
}

fn loudness_gain(loudness_db: Option<f64>) -> Option<f64> {
    let gain = (TARGET_LUFS - (loudness_db? - 14.0)).clamp(-24.0, MAX_BOOST_DB);
    (gain.abs() >= 0.05).then_some(gain)
}
