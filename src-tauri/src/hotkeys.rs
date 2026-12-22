//! System-wide global hotkeys management for Limusic.
//!
//! Uses `tauri-plugin-global-shortcut` to listen for keyboard events at the OS level
//! (e.g. Windows `RegisterHotKey`), allowing users to control playback even when
//! Limusic is minimized to the system tray or running in the background.

use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager};
use tauri_plugin_global_shortcut::{Code, GlobalShortcutExt, Modifiers, Shortcut, ShortcutState};

use crate::state::{AppState, LAST_NONZERO_VOLUME};

// The actions, the stored config and the playlist toggle are shared with the native app.
pub use limusic_core::hotkeys::{
    action_from_args, load_config, save_config, track_label, HotkeyAction, HotkeysConfig,
};

/// Result returned to frontend after registering hotkeys.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HotkeyRegisterResult {
    pub success: bool,
    pub config: HotkeysConfig,
    pub errors: HashMap<HotkeyAction, String>,
}

/// Parse a stored binding ("Ctrl+Alt+Space") with the plugin's own parser. A bare key is refused:
/// a global grab on Space or a letter would take that key from every app on the desktop. F-keys
/// are the exception, nothing types with them.
pub fn parse_shortcut(input: &str) -> Result<Shortcut, String> {
    let shortcut: Shortcut = input.trim().parse().map_err(|e| format!("{e}"))?;
    let modified = shortcut.mods.intersects(Modifiers::CONTROL | Modifiers::ALT | Modifiers::SUPER);
    use Code::*;
    #[rustfmt::skip]
    let fkey = matches!(shortcut.key, F1 | F2 | F3 | F4 | F5 | F6 | F7 | F8 | F9 | F10 | F11 | F12
        | F13 | F14 | F15 | F16 | F17 | F18 | F19 | F20 | F21 | F22 | F23 | F24);
    if !modified && !fkey {
        return Err(format!("'{input}' needs Ctrl, Alt or Super"));
    }
    Ok(shortcut)
}

/// Manages hotkey registration state and event dispatching.
pub struct HotkeysManager {
    pub config: Mutex<HotkeysConfig>,
    pub registered: Mutex<HashMap<Shortcut, HotkeyAction>>,
}

impl HotkeysManager {
    pub fn new(config: HotkeysConfig) -> Self {
        Self { config: Mutex::new(config), registered: Mutex::new(HashMap::new()) }
    }

    /// Register all shortcuts from `new_config`, unregistering previous ones.
    pub fn apply_config(&self, app: &AppHandle, new_config: HotkeysConfig) -> HotkeyRegisterResult {
        let mut errors = HashMap::new();
        let mut new_registered = HashMap::new();

        // Clear existing system registrations
        if let Err(e) = app.global_shortcut().unregister_all() {
            tracing::error!(error = ?e, "failed to unregister existing global hotkeys");
            let config = self.config.lock().unwrap().clone();
            return HotkeyRegisterResult { success: false, config, errors: HashMap::new() };
        }

        if new_config.enabled {
            for (&action, shortcut_str) in &new_config.bindings {
                let s = shortcut_str.trim();
                if s.is_empty() {
                    continue;
                }

                match parse_shortcut(s) {
                    Ok(shortcut) => match app.global_shortcut().register(shortcut) {
                        Ok(_) => {
                            new_registered.insert(shortcut, action);
                        }
                        Err(e) => {
                            tracing::warn!(
                                error = ?e,
                                action = ?action,
                                shortcut = %s,
                                "failed to register global hotkey"
                            );
                            errors.insert(action, format!("{e}"));
                        }
                    },
                    Err(e) => {
                        tracing::warn!(
                            error = %e,
                            action = ?action,
                            shortcut = %s,
                            "invalid shortcut string"
                        );
                        errors.insert(action, e);
                    }
                }
            }
        }

        // Swap in the new map at the end without holding the lock across register()
        {
            let mut registered_map = self.registered.lock().unwrap();
            *registered_map = new_registered;
        }

        let success = errors.is_empty();
        *self.config.lock().unwrap() = new_config.clone();

        HotkeyRegisterResult { success, config: new_config, errors }
    }

    /// Dispatch triggered shortcut to its bound action.
    pub fn handle_event(&self, app: &AppHandle, shortcut: &Shortcut, state: ShortcutState) {
        if state != ShortcutState::Pressed {
            return;
        }

        let registered_map = self.registered.lock().unwrap();
        if let Some(action) = registered_map.get(shortcut) {
            execute_action(app, *action);
        }
    }

    pub fn get_config(&self) -> HotkeysConfig {
        self.config.lock().unwrap().clone()
    }
}

/// Execute a hotkey action on `AppState`.
pub fn execute_action(app: &AppHandle, action: HotkeyAction) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let Some(state) = app.try_state::<Arc<AppState>>() else { return };
        let state = state.inner().clone();
        match action {
            HotkeyAction::PlayPause => {
                state.resume_or_toggle().await;
            }
            HotkeyAction::NextTrack => {
                state.next_in_queue().await;
            }
            HotkeyAction::PrevTrack => {
                state.prev_in_queue().await;
            }
            HotkeyAction::VolumeUp => state.change_volume(|v| v + 5),
            HotkeyAction::VolumeDown => state.change_volume(|v| v - 5),
            HotkeyAction::MuteToggle => state.change_volume(|v| {
                if v > 0 {
                    LAST_NONZERO_VOLUME.store(v, Ordering::Relaxed);
                    0
                } else {
                    LAST_NONZERO_VOLUME.load(Ordering::Relaxed)
                }
            }),
            HotkeyAction::SeekForward => {
                let pos = state.current_position();
                let _ = state.user_seek((pos + 10.0).max(0.0)).await;
            }
            HotkeyAction::SeekBackward => {
                let pos = state.current_position();
                let _ = state.user_seek((pos - 10.0).max(0.0)).await;
            }
            HotkeyAction::ToggleShuffle => {
                state.toggle_shuffle().await;
            }
            HotkeyAction::ToggleRepeat => {
                state.cycle_repeat().await;
            }
            HotkeyAction::TogglePlaylist => {
                toggle_current_in_playlist(&app, &state).await;
            }
            HotkeyAction::ShowApp => {
                crate::tray::show_main(&app);
            }
        }
    });
}

async fn toggle_current_in_playlist(app: &AppHandle, state: &Arc<AppState>) {
    let Some(mgr) = app.try_state::<Arc<HotkeysManager>>() else { return };
    let cfg = mgr.get_config();
    let (song, res) = limusic_core::hotkeys::toggle_playlist(state, &cfg).await;
    if !cfg.notify_playlist_toggle {
        return;
    }
    match res {
        Ok(t) => {
            let title = &t.title;
            let summary =
                if t.added { format!("Added to {title}") } else { format!("Removed from {title}") };
            let body = song.as_ref().map(track_label).unwrap_or_default();
            crate::notify::action(app, &summary, &body);
        }
        Err(e) => {
            let (title, body) = e.english();
            crate::notify::action(app, &title, &body);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_shortcut_valid() {
        assert!(parse_shortcut("Ctrl+Alt+Space").is_ok());
        assert!(parse_shortcut("Ctrl+Shift+F1").is_ok());
        assert!(parse_shortcut("Alt+PageUp").is_ok());
        assert!(parse_shortcut("Ctrl+Alt+M").is_ok());
        assert!(parse_shortcut("Ctrl+Shift+=").is_ok());
        assert!(parse_shortcut("Super+Numpad5").is_ok());
        assert!(parse_shortcut("F12").is_ok());
        assert!(parse_shortcut("F13").is_ok());
        for combo in HotkeysConfig::default().bindings.values() {
            assert!(parse_shortcut(combo).is_ok(), "{combo}");
        }
    }

    #[test]
    fn test_parse_shortcut_invalid() {
        assert!(parse_shortcut("").is_err());
        assert!(parse_shortcut("Ctrl+Alt").is_err());
        assert!(parse_shortcut("NonexistentKey").is_err());
        // Bare keys would be grabbed from every app on the desktop.
        assert!(parse_shortcut("Space").is_err());
        assert!(parse_shortcut("A").is_err());
        assert!(parse_shortcut("Shift+Enter").is_err());
        assert!(parse_shortcut("MediaPlayPause").is_err());
    }
}
