//! What the engine needs from the window it runs under, and nothing else.
//!
//! The engine talks to its front-end through [`App`]: UI events by name with a JSON payload, plus
//! the few things only a window can do. The Tauri app forwards each event to `app.emit_str` under
//! the same name, so the Svelte UI sees exactly the bytes it always did.

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use innertube::SongItem;

use crate::state::AppState;

pub type BoxFuture = std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>;

/// Implemented by each front-end. Everything but [`Frontend::emit_json`] defaults to doing nothing,
/// for a window that has no such thing.
pub trait Frontend: Send + Sync + 'static {
    /// A UI event. `json` is its payload, already serialized.
    fn emit_json(&self, event: &str, json: String);
    /// Show and focus the main window (an MPRIS Raise).
    fn raise(&self) {}
    /// The current track changed, `None` when nothing is current: the window title follows it.
    fn now_playing(&self, _item: Option<&SongItem>) {}
    /// The opt-in desktop notification for a new track.
    fn notify_track(&self, _title: &str, _artists: &str, _even_focused: bool) {}
    /// Playback started or stopped (the Windows taskbar buttons).
    fn set_playing(&self, _playing: bool) {}
    /// mpv started or stopped playing, from the event pump only (the tray's toggle label).
    fn tray_playing(&self, _playing: bool) {}
    /// YouTube turned the signed-in session down: re-mint it if this front-end can (the Tauri app
    /// reloads YouTube Music in a hidden webview). Requests parked on the heal wait until it ends.
    fn heal_session(&self, _state: Arc<AppState>) -> BoxFuture {
        Box::pin(async {})
    }
    /// This window draws music videos with mpv rather than a `<video>` element.
    fn native_video(&self) -> bool {
        false
    }
    /// Let the window load this file, and this folder with everything under it (Tauri's asset
    /// protocol scope).
    fn allow_file(&self, _path: &Path) {}
    fn allow_dir(&self, _path: &Path) {}
    /// Where the installed app keeps its bundled resources.
    fn resource_dir(&self) -> Option<PathBuf> {
        None
    }
}

/// The engine's handle on its front-end. Cheap to clone.
#[derive(Clone)]
pub struct App {
    front: Arc<dyn Frontend>,
    // ponytail: a strong ref, so AppState and this hold each other for the life of the process,
    // which is what Tauri's `manage` did too.
    state: Arc<OnceLock<Arc<AppState>>>,
}

impl App {
    pub fn new(front: impl Frontend) -> Self {
        App { front: Arc::new(front), state: Arc::default() }
    }

    /// Send a UI event. Fails only when `payload` does not serialize, and then sends nothing.
    pub fn emit<S: serde::Serialize>(&self, event: &str, payload: S) -> serde_json::Result<()> {
        self.front.emit_json(event, serde_json::to_string(&payload)?);
        Ok(())
    }

    /// Make the app's state reachable from every clone of this handle. Once; later calls are
    /// ignored.
    pub fn manage(&self, state: Arc<AppState>) {
        let _ = self.state.set(state);
    }

    /// The state, once [`Self::manage`] has run.
    pub fn try_state(&self) -> Option<Arc<AppState>> {
        self.state.get().cloned()
    }
}

impl std::ops::Deref for App {
    type Target = dyn Frontend;
    fn deref(&self) -> &Self::Target {
        &*self.front
    }
}
