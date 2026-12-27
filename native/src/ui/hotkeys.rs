//! Global hotkeys, the window's half (D104): the actions, the bindings (core's `global_hotkeys`,
//! shared with the Tauri app, plus `native_hotkeys` for the actions only this app has), where each
//! stands with the system, and what a press does. The platform half is `crate::hotkeys`; the
//! settings are `settings/hotkeys.rs`; what a press shows while no Limusic window has focus is
//! `osd.rs`.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

use gpui::{App, AppContext as _, Entity, Global};
use limusic_core::hotkeys::{self as core, HotkeyAction, HotkeysConfig, ToggleError};
use limusic_core::rt;
use limusic_core::state::AppState;

use super::{bar, keys, nav, rating, toast};
use crate::hotkeys::{self as platform, Binding, News, Route, Status};
use crate::i18n::{t, tf};

/// The actions only this app binds, kept apart from `global_hotkeys` (see core's note).
const EXTRA_KEY: &str = "native_hotkeys";
/// Whether a press shows the on-screen card (on unless turned off).
pub(super) const OSD_KEY: &str = "native_hotkey_osd";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Action {
    PlayPause,
    Next,
    Prev,
    SeekForward,
    SeekBackward,
    Shuffle,
    Repeat,
    VolumeUp,
    VolumeDown,
    Mute,
    Like,
    TogglePlaylist,
    ShowApp,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    Playback,
    Audio,
    Library,
    Window,
}

impl Action {
    pub const ALL: [Action; 13] = [
        Action::PlayPause,
        Action::Next,
        Action::Prev,
        Action::SeekForward,
        Action::SeekBackward,
        Action::Shuffle,
        Action::Repeat,
        Action::VolumeUp,
        Action::VolumeDown,
        Action::Mute,
        Action::Like,
        Action::TogglePlaylist,
        Action::ShowApp,
    ];

    /// Core's action, for the ones both apps have.
    pub fn shared(self) -> Option<HotkeyAction> {
        use HotkeyAction as H;
        Some(match self {
            Action::PlayPause => H::PlayPause,
            Action::Next => H::NextTrack,
            Action::Prev => H::PrevTrack,
            Action::SeekForward => H::SeekForward,
            Action::SeekBackward => H::SeekBackward,
            Action::Shuffle => H::ToggleShuffle,
            Action::Repeat => H::ToggleRepeat,
            Action::VolumeUp => H::VolumeUp,
            Action::VolumeDown => H::VolumeDown,
            Action::Mute => H::MuteToggle,
            Action::TogglePlaylist => H::TogglePlaylist,
            Action::ShowApp => H::ShowApp,
            Action::Like => return None,
        })
    }

    /// The stored name, also the portal's shortcut id and `--hotkey`'s argument.
    pub fn name(self) -> &'static str {
        match self.shared() {
            Some(a) => a.name(),
            None => "like_song",
        }
    }

    pub fn from_name(name: &str) -> Option<Action> {
        Action::ALL.into_iter().find(|a| a.name() == name)
    }

    pub fn section(self) -> Section {
        match self {
            Action::VolumeUp | Action::VolumeDown | Action::Mute => Section::Audio,
            Action::Like | Action::TogglePlaylist => Section::Library,
            Action::ShowApp => Section::Window,
            _ => Section::Playback,
        }
    }

    pub fn title(self) -> String {
        t(&format!("settings.hotkeys.action_{}", self.name()))
    }

    pub fn hint(self) -> String {
        t(&format!("settings.hotkeys.action_{}_hint", self.name()))
    }

    /// Its icon, in the settings row and the on-screen card.
    pub fn icon(self) -> &'static str {
        match self {
            Action::PlayPause => "PlayIcon",
            Action::Next => "NextIcon",
            Action::Prev => "PreviousIcon",
            Action::SeekForward => "GoForward10SecIcon",
            Action::SeekBackward => "GoBackward10SecIcon",
            Action::Shuffle => "ShuffleIcon",
            Action::Repeat => "RepeatIcon",
            Action::VolumeUp => "VolumeHighIcon",
            Action::VolumeDown => "VolumeLowIcon",
            Action::Mute => "VolumeMute02Icon",
            Action::Like => "FavouriteIcon",
            Action::TogglePlaylist => "PlayListAddIcon",
            Action::ShowApp => "ComputerIcon",
        }
    }
}

/// A press the window should show: which action, what came of it (for the playlist toggle), and
/// when, so the card and the settings row can light and fade.
#[derive(Clone, Debug)]
pub struct Fired {
    pub action: Action,
    pub at: Instant,
    pub outcome: Option<Result<String, String>>,
    /// The song the playlist toggle worked on: the card names it even if the next one has started
    /// by the time the answer comes. Other presses show what plays.
    pub song: Option<innertube::SongItem>,
}

/// The bindings and where each stands. One entity, which Settings and the card observe.
pub struct Hotkeys {
    pub cfg: HotkeysConfig,
    /// `native_hotkeys`: the combinations of the actions core does not know.
    pub extra: HashMap<String, String>,
    pub osd: bool,
    pub route: Route,
    pub status: HashMap<String, Status>,
    /// The row recording a new combination, while Settings is open.
    pub recording: Option<Action>,
    pub fired: Option<Fired>,
    /// What the last change of a row has to say under it.
    pub note: Option<(Action, Note)>,
}

/// A word under a row after it changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Note {
    /// The combination needs Ctrl, Alt or Super (`platform::Refusal::NeedsModifier`).
    NeedsModifier,
    /// It was on this other action, which lost it.
    MovedFrom(Action),
}

struct Global_(Entity<Hotkeys>);
impl Global for Global_ {}

pub fn entity(cx: &App) -> Entity<Hotkeys> {
    cx.global::<Global_>().0.clone()
}

pub(super) fn init(state: &Arc<AppState>, cx: &mut App) {
    let db = &state.db;
    let extra = db
        .get_setting(EXTRA_KEY)
        .and_then(|v| serde_json::from_str::<serde_json::Value>(&v).ok())
        .and_then(|v| v.as_object().cloned())
        .map(|m| {
            m.into_iter()
                .filter_map(|(k, v)| Some((k, v.as_str()?.to_owned())))
                .filter(|(k, _)| Action::from_name(k).is_some())
                .collect()
        })
        .unwrap_or_default();
    let hk = Hotkeys {
        cfg: core::load_config(db),
        extra,
        osd: db.get_setting(OSD_KEY).as_deref() != Some("false"),
        route: platform::route(),
        status: HashMap::new(),
        recording: None,
        fired: None,
        note: None,
    };
    let e = cx.new(|_| hk);
    cx.set_global(Global_(e.clone()));
    e.update(cx, |h, cx| h.register(cx));
}

impl Hotkeys {
    pub fn combo(&self, a: Action) -> Option<&str> {
        let c = match a.shared() {
            Some(s) => self.cfg.bindings.get(&s),
            None => self.extra.get(a.name()),
        };
        c.map(String::as_str).filter(|c| !c.trim().is_empty())
    }

    /// The action already on `combo`, other than `except`.
    pub fn holder(&self, combo: &str, except: Action) -> Option<Action> {
        let same = |c: &str| c.trim().eq_ignore_ascii_case(combo.trim());
        Action::ALL.into_iter().find(|&a| a != except && self.combo(a).is_some_and(same))
    }

    /// Start recording `a`'s combination. Every key is let go meanwhile, so one already bound
    /// reaches the window instead of firing.
    pub fn record(&mut self, a: Action, cx: &mut gpui::Context<Self>) {
        self.recording = Some(a);
        self.note = None;
        self.status = platform::apply(Vec::new(), self.route);
        cx.notify();
    }

    /// Stop recording, keeping what was bound.
    pub fn stop_recording(&mut self, cx: &mut gpui::Context<Self>) {
        if self.recording.take().is_some() {
            self.register(cx);
        }
    }

    /// A key pressed while recording: Escape alone cancels, Backspace or Delete alone clears the
    /// row, anything else becomes its combination if the system could hold it. Another action on
    /// the same combination gives it up, and the row says so.
    pub fn recorded(&mut self, k: &gpui::Keystroke, cx: &mut gpui::Context<Self>) {
        let Some(a) = self.recording else { return };
        let bare = !k.modifiers.modified();
        match k.key.as_str() {
            "escape" if bare => return self.stop_recording(cx),
            "backspace" | "delete" if bare => {
                self.recording = None;
                return self.set(a, None, cx);
            }
            _ => {}
        }
        let Some(combo) = combo_of(k) else { return };
        if platform::check(&combo).is_err() {
            self.note = Some((a, Note::NeedsModifier));
            cx.notify();
            return;
        }
        self.recording = None;
        if let Some(other) = self.holder(&combo, a) {
            self.note = Some((a, Note::MovedFrom(other)));
            self.unbind(other);
        }
        self.set(a, Some(combo), cx);
    }

    fn unbind(&mut self, a: Action) {
        match a.shared() {
            Some(s) => drop(self.cfg.bindings.remove(&s)),
            None => drop(self.extra.remove(a.name())),
        }
    }

    /// Put `combo` on `a` (none clears it), save, register again.
    pub fn set(&mut self, a: Action, combo: Option<String>, cx: &mut gpui::Context<Self>) {
        if combo.is_none() {
            self.unbind(a);
            return self.save_and_register(cx);
        }
        match (a.shared(), combo) {
            (Some(s), Some(c)) => drop(self.cfg.bindings.insert(s, c)),
            (Some(s), None) => drop(self.cfg.bindings.remove(&s)),
            (None, Some(c)) => drop(self.extra.insert(a.name().to_owned(), c)),
            (None, None) => drop(self.extra.remove(a.name())),
        }
        self.save_and_register(cx);
    }

    pub fn set_enabled(&mut self, on: bool, cx: &mut gpui::Context<Self>) {
        self.cfg.enabled = on;
        // Off hides the rows, the recorder among them.
        self.recording = None;
        self.save_and_register(cx);
    }

    pub fn set_target(
        &mut self,
        id: Option<String>,
        name: Option<String>,
        cx: &mut gpui::Context<Self>,
    ) {
        self.cfg.target_playlist_id = id;
        self.cfg.target_playlist_name = name;
        self.save(cx);
        cx.notify();
    }

    pub fn set_osd(&mut self, on: bool, cx: &mut gpui::Context<Self>) {
        self.osd = on;
        nav::state(cx).db.set_setting(OSD_KEY, if on { "true" } else { "false" });
        cx.notify();
    }

    /// Back to the defaults both apps start from; the target playlist stays.
    pub fn reset(&mut self, cx: &mut gpui::Context<Self>) {
        self.cfg.bindings = HotkeysConfig::default().bindings;
        self.extra.clear();
        self.note = None;
        self.save_and_register(cx);
    }

    fn save(&self, cx: &App) {
        let db = &nav::state(cx).db;
        core::save_config(db, &self.cfg);
        let extra: serde_json::Map<String, serde_json::Value> =
            self.extra.iter().map(|(k, v)| (k.clone(), v.clone().into())).collect();
        db.set_setting(EXTRA_KEY, &serde_json::Value::Object(extra).to_string());
    }

    fn save_and_register(&mut self, cx: &mut gpui::Context<Self>) {
        self.save(cx);
        self.register(cx);
    }

    /// Hand the bindings to the system (none while turned off or recording).
    fn register(&mut self, cx: &mut gpui::Context<Self>) {
        let bindings: Vec<Binding> = if self.cfg.enabled && self.recording.is_none() {
            Action::ALL
                .into_iter()
                .filter_map(|a| {
                    let combo = self.combo(a)?.to_owned();
                    Some(Binding { id: a.name(), combo, description: a.title() })
                })
                .collect()
        } else {
            Vec::new()
        };
        self.status = platform::apply(bindings, self.route);
        cx.notify();
    }
}

/// A GPUI keystroke as core stores a combination: `Ctrl+Alt+Space`, the modifiers in the order
/// the Tauri app writes them, the key as `global-hotkey` reads it. None for a key it has no name
/// for (a dead key, a character only one layout has).
pub fn combo_of(k: &gpui::Keystroke) -> Option<String> {
    let m = &k.modifiers;
    let key = match k.key.as_str() {
        "space" => "Space".to_owned(),
        "left" | "right" | "up" | "down" | "home" | "end" | "insert" | "delete" | "enter"
        | "tab" | "backspace" => capital(&k.key),
        "pageup" => "PageUp".to_owned(),
        "pagedown" => "PageDown".to_owned(),
        f if f.starts_with('f') && f.len() > 1 && f[1..].parse::<u8>().is_ok() => f.to_uppercase(),
        c if c.chars().count() == 1 => {
            let c = c.chars().next()?;
            if c.is_ascii_alphanumeric() {
                c.to_ascii_uppercase().to_string()
            } else if "-=[]\\;',./`".contains(c) {
                c.to_string()
            } else {
                return None;
            }
        }
        _ => return None,
    };
    let mut parts = Vec::new();
    if m.control {
        parts.push("Ctrl");
    }
    if m.alt {
        parts.push("Alt");
    }
    if m.shift {
        parts.push("Shift");
    }
    if m.platform {
        parts.push("Super");
    }
    let mut out = parts.join("+");
    if !out.is_empty() {
        out.push('+');
    }
    out.push_str(&key);
    // Only what the system half can read back.
    out.parse::<global_hotkey::hotkey::HotKey>().ok().map(|_| out)
}

pub(super) fn capital(s: &str) -> String {
    let mut c = s.chars();
    c.next().map_or_else(String::new, |f| f.to_uppercase().chain(c).collect())
}

/// How a stored combination reads on this machine: the Mac's glyphs there, words elsewhere, the
/// arrows as arrows.
pub fn keycaps(combo: &str) -> Vec<String> {
    let mac = cfg!(target_os = "macos");
    combo
        .split('+')
        .map(|t| {
            match (t.trim(), mac) {
                ("Ctrl" | "Control", true) => "⌃",
                ("Alt" | "Option", true) => "⌥",
                ("Shift", true) => "⇧",
                ("Super" | "Cmd" | "Command", true) => "⌘",
                ("Super", false) => {
                    if cfg!(windows) {
                        "Win"
                    } else {
                        "Super"
                    }
                }
                ("Left", _) => "←",
                ("Right", _) => "→",
                ("Up", _) => "↑",
                ("Down", _) => "↓",
                (other, _) => other,
            }
            .to_owned()
        })
        .collect()
}

/// What the platform half reported.
pub(super) fn on_news(news: News, cx: &mut App) {
    let e = entity(cx);
    match news {
        News::Pressed(name) => {
            if let Some(a) = Action::from_name(&name) {
                // A press is proof the desktop holds a key for it, even one that never says which
                // (Hyprland's portal).
                e.update(cx, |h, cx| {
                    if matches!(h.status.get(a.name()), Some(Status::Unassigned)) {
                        h.status.insert(a.name().into(), Status::Live);
                        cx.notify();
                    }
                });
                fire(a, cx);
            }
        }
        News::Statuses(list) => e.update(cx, |h, cx| {
            h.status.extend(list);
            cx.notify();
        }),
        News::NoPortal => e.update(cx, |h, cx| {
            h.route = Route::Command;
            h.status.clear();
            cx.notify();
        }),
    }
}

/// Run `a`, as the in-app shortcut for it does, then say so: the settings row lights while Settings
/// is open, and the card shows it while no Limusic window has focus.
pub fn fire(a: Action, cx: &mut App) {
    // The shortcuts' list waits for keys, and the system took these before the window saw them.
    if keys::heard_global(a, cx) {
        return;
    }
    let e = entity(cx);
    // A key held in Settings' recorder is a new combination, not a press.
    if e.read(cx).recording.is_some() {
        return;
    }
    let st = nav::state(cx);
    let pb = cx.global::<nav::Ui>().playback.clone();
    match a {
        Action::PlayPause => {
            nav::run(cx, |st| Box::pin(async move { st.resume_or_toggle().await }))
        }
        Action::Next => nav::run(cx, |st| Box::pin(async move { st.next_in_queue().await })),
        Action::Prev => nav::run(cx, |st| Box::pin(async move { st.prev_in_queue().await })),
        Action::Shuffle => nav::run(cx, |st| Box::pin(async move { st.toggle_shuffle().await })),
        Action::Repeat => nav::run(cx, |st| Box::pin(async move { st.cycle_repeat().await })),
        Action::SeekForward => keys::seek(&st, &pb, keys::SEEK_SECS, cx),
        Action::SeekBackward => keys::seek(&st, &pb, -keys::SEEK_SECS, cx),
        Action::VolumeUp | Action::VolumeDown => {
            let by = if a == Action::VolumeUp { keys::VOLUME_STEP } else { -keys::VOLUME_STEP };
            // At once on the card, before mpv answers with the event.
            pb.update(cx, |p, cx| {
                p.volume = (p.volume + by).clamp(0, 100);
                cx.notify();
            });
            rt::spawn_blocking(move || st.change_volume(|v| v + by));
        }
        Action::Mute => bar::toggle_mute(&st),
        Action::Like => {
            let song = pb.read(cx).now.clone();
            // A file on this machine has no YouTube identity to rate, as in the bar (#621).
            match song.filter(|s| !limusic_core::local::is_local_song(&s.video_id)) {
                Some(song) => rating::toggle_like(&song, cx),
                None => {
                    return shown(a, Some(Err(t("settings.hotkeys.nothing_to_like"))), None, cx)
                }
            }
        }
        Action::TogglePlaylist => {
            let cfg = e.read(cx).cfg.clone();
            let job = rt::spawn(async move { core::toggle_playlist(&st, &cfg).await });
            cx.spawn(async move |cx| {
                if let Ok((song, res)) = job.await {
                    let _ = cx.update(|cx| shown(a, Some(toggled(res)), song, cx));
                }
            })
            .detach();
            return;
        }
        Action::ShowApp => super::show_main(cx),
    }
    shown(a, None, None, cx);
}

/// The playlist toggle's outcome, worded in the app's language.
fn toggled(res: Result<core::Toggled, ToggleError>) -> Result<String, String> {
    match res {
        Ok(tg) => {
            let name = tg.title;
            let key = if tg.added {
                "settings.hotkeys.added_to"
            } else {
                "settings.hotkeys.removed_from"
            };
            Ok(tf(key, &[("name", &name)]))
        }
        Err(e) => Err(match e {
            ToggleError::NoTarget => t("settings.hotkeys.no_target"),
            ToggleError::NothingPlaying => t("settings.hotkeys.nothing_playing"),
            ToggleError::LocalFile => t("settings.hotkeys.local_file"),
            ToggleError::NotEditable(name) => {
                tf("settings.hotkeys.not_editable", &[("name", &name)])
            }
            ToggleError::NotFound(name) => tf("settings.hotkeys.not_found", &[("name", &name)]),
            ToggleError::Other(e) => e,
        }),
    }
}

/// Record the press for the views that show it. The playlist toggle also toasts in the window when
/// one has focus: the card is for when none has.
fn shown(
    a: Action,
    outcome: Option<Result<String, String>>,
    song: Option<innertube::SongItem>,
    cx: &mut App,
) {
    let focused = cx.active_window().is_some();
    if focused {
        match &outcome {
            Some(Ok(msg)) => toast::success(cx, msg.clone()),
            Some(Err(msg)) => toast::error(cx, msg),
            None => {}
        }
    }
    let fired = Fired { action: a, at: Instant::now(), outcome, song };
    let e = entity(cx);
    let osd = e.read(cx).osd && !focused;
    e.update(cx, |h, cx| {
        h.fired = Some(fired.clone());
        cx.notify();
    });
    if osd && a != Action::ShowApp {
        super::osd::show(fired, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(s: &str) -> gpui::Keystroke {
        gpui::Keystroke::parse(Box::leak(s.to_owned().into_boxed_str())).unwrap()
    }

    #[test]
    fn keystrokes_store_as_the_tauri_app_writes_them() {
        assert_eq!(combo_of(&key("ctrl-alt-space")).as_deref(), Some("Ctrl+Alt+Space"));
        assert_eq!(combo_of(&key("ctrl-alt-pageup")).as_deref(), Some("Ctrl+Alt+PageUp"));
        assert_eq!(combo_of(&key("alt-shift-k")).as_deref(), Some("Alt+Shift+K"));
        assert_eq!(combo_of(&key("ctrl-f13")).as_deref(), Some("Ctrl+F13"));
        assert_eq!(combo_of(&key("ctrl-=")).as_deref(), Some("Ctrl+="));
        assert_eq!(combo_of(&key("f12")).as_deref(), Some("F12"));
        // Every default reads back as the keystroke that makes it.
        assert_eq!(combo_of(&key("ctrl-alt-right")).as_deref(), Some("Ctrl+Alt+Right"));
    }

    #[test]
    fn every_shared_action_is_one_of_ours_once() {
        for h in HotkeyAction::ALL {
            assert_eq!(Action::ALL.iter().filter(|a| a.shared() == Some(h)).count(), 1, "{h:?}");
        }
        for a in Action::ALL {
            assert_eq!(Action::from_name(a.name()), Some(a));
        }
    }
}
